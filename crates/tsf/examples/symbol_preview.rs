//! 用真的繪圖程式離屏畫出 mockup：符號表（sym-3a 分類層、sym-3b 符號層）與候選窗的
//! 「別再這樣選」（dont-2a 按之前、2b 按之後、2c 刪除自己加的詞、2d 高對比）、讀音列（look-5a
//! 一般、5c 翻到上方、5d 深色、5e 高對比、5f 文字 200%）、特殊輸入（feat-4a 日期、4b 國字大寫、4c 西元與
//! 民國年、4d 表情、4e 快速片語），存成 PNG 給並排比較用（docs/design/mockups/README.md）。
//!
//! ```text
//! cargo run -p ime-tsf --example symbol_preview -- <2a|2b|2c|2d|3a|3b|4a|4b|4c|4d|4e|5a|5c|5d|5e|5f> <out.png>
//! ```

#[cfg(windows)]
fn main() -> windows_core::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(id), Some(out)) = (args.first(), args.get(1)) else {
        eprintln!(
            "用法：symbol_preview <2a|2b|2c|2d|3a|3b|4a|4b|4c|4d|4e|5a|5c|5d|5e|5f> <out.png>"
        );
        std::process::exit(2);
    };
    preview::run(id, out)
}

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
mod preview {
    use ime_protocol::{Candidate, CandidateLayout, CandidateList, Lookup, Reading};
    use ime_tsf::candidate::{self, Style};
    use ime_tsf::canvas::{self, Canvas, Factories};
    use ime_tsf::pill;
    use ime_tsf::present::{Bounds, Orientation};
    use ime_tsf::theme::{Color, Palette};
    use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
    use windows::Win32::Graphics::Direct2D::{D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ROUNDED_RECT};
    use windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT_NORMAL;
    use windows_core::{Result, w};
    use windows_numerics::Vector2;

    const S: f32 = 2.0;

    pub fn run(id: &str, out: &str) -> Result<()> {
        let f = Factories::new()?;
        let base = Board {
            size: (760.0, 210.0),
            label: "記事本",
            text: ["今天", "版本", "更新"],
            popup_left: 41.0,
            notice: None,
            high_contrast: false,
            dark: false,
            text_scale: 1.0,
            above: false,
        };
        let look = Board {
            size: (620.0, 210.0),
            label: "記事本　選取「重」按 Win＋/",
            text: ["我們", "重", "新開始吧"],
            popup_left: 44.6,
            ..base
        };
        let rejected = Some(("不再優先選「坂本」", Some("移回去再按一次復原")));
        let (b, list) = match id {
            "2a" => (
                Board {
                    size: (760.0, 170.0),
                    label: "記事本　學錯了：自動選成「坂本」",
                    text: ["今天", "坂本", "更新"],
                    ..base
                },
                words_list(&HOMOPHONES, 0, None),
            ),
            "2b" => (
                Board {
                    notice: rejected,
                    ..base
                },
                words_list(&HOMOPHONES, 1, Some(0)),
            ),
            "2c" => (
                Board {
                    text: ["我很", "欣", "賞"],
                    popup_left: 41.0,
                    notice: Some(("已刪除你加的詞「信賞」", None)),
                    ..base
                },
                words_list(
                    &[
                        "欣", "新", "心", "信", "辛", "薪", "鋅", "馨", "昕", "芯", "歆",
                    ],
                    0,
                    None,
                ),
            ),
            "2d" => (
                Board {
                    label: "對比佈景主題「水生」",
                    notice: rejected,
                    high_contrast: true,
                    ..base
                },
                words_list(&HOMOPHONES, 1, Some(0)),
            ),
            "3a" => (
                Board {
                    size: (360.0, 540.0),
                    label: "按下 `",
                    text: ["今天", "", ""],
                    ..base
                },
                categories_list(),
            ),
            "3b" => (
                Board {
                    size: (620.0, 230.0),
                    label: "選了「箭頭」",
                    text: ["今天", "", ""],
                    ..base
                },
                arrows_list(),
            ),
            "4a" => (
                Board {
                    size: (960.0, 170.0),
                    text: ["日期：", "今天", ""],
                    popup_left: 59.0,
                    ..base
                },
                words_list(
                    &[
                        "今天",
                        "2026/12/25",
                        "民國115年12月25日",
                        "115/12/25",
                        "金天",
                        "今",
                        "金",
                        "斤",
                        "巾",
                        "津",
                        "筋",
                    ],
                    0,
                    None,
                ),
            ),
            "4b" => (
                Board {
                    size: (760.0, 170.0),
                    label: "選取 1234 按 Win＋/",
                    text: ["金額：", "1234", "元"],
                    popup_left: 59.0,
                    ..base
                },
                words_list(
                    &[
                        "1234",
                        "壹仟貳佰參拾肆",
                        "一千二百三十四",
                        "1,234",
                        "一二三四",
                        "１２３４",
                    ],
                    0,
                    None,
                ),
            ),
            "4c" => (
                Board {
                    size: (560.0, 170.0),
                    label: "選取 2026年 按 Win＋/",
                    text: ["成立於", "2026年", ""],
                    popup_left: 59.0,
                    ..base
                },
                words_list(
                    &["2026年", "民國115年", "二〇二六年", "貳零貳陸年"],
                    0,
                    None,
                ),
            ),
            "4d" => (
                Board {
                    size: (620.0, 240.0),
                    label: "記事本　「笑」的候選窗開著時按 `",
                    text: ["好好", "笑", ""],
                    popup_left: 23.0,
                    ..base
                },
                emoji_list("笑"),
            ),
            "4e" => (
                Board {
                    size: (860.0, 170.0),
                    text: ["寄到", "地址", ""],
                    ..base
                },
                words_list(
                    &[
                        "地址",
                        "110 臺北市信義區市府路 1 號 5 樓",
                        "地支",
                        "地",
                        "第",
                        "弟",
                        "帝",
                        "遞",
                        "締",
                        "蒂",
                        "諦",
                    ],
                    0,
                    None,
                ),
            ),
            "5a" => (look, again_list()),
            "5c" => (
                Board {
                    size: (620.0, 230.0),
                    label: "",
                    text: ["步", "行", "上學"],
                    popup_left: 24.6,
                    above: true,
                    ..look
                },
                walk_list(),
            ),
            "5d" => (
                Board {
                    label: "深色宿主",
                    dark: true,
                    ..look
                },
                again_list(),
            ),
            "5e" => (
                Board {
                    label: "對比佈景主題「水生」",
                    high_contrast: true,
                    ..look
                },
                again_list(),
            ),
            "5f" => (
                Board {
                    size: (620.0, 780.0),
                    label: "文字大小 200%",
                    text: ["步", "行", "上學"],
                    popup_left: 13.2,
                    text_scale: 2.0,
                    ..look
                },
                walk_list(),
            ),
            _ => {
                eprintln!("不認得的 frame：{id}");
                std::process::exit(2);
            }
        };
        let style = Style {
            palette: b.palette(),
            text_scale: b.text_scale,
            // 符號表不看這個設定，自己決定排法。
            orientation: Orientation::Horizontal,
            word_size: candidate::WORD_SIZE,
        };
        let work = Bounds {
            left: 0,
            top: 0,
            right: (b.size.0 * S) as i32,
            bottom: (b.size.1 * S) as i32,
        };
        let popup = candidate::render_offscreen(&list, style, S * b.text_scale, work, b.above)?;
        let scene = board(&f, &b, &popup, work)?;
        write_png(out, &scene)
            .map_err(|e| windows_core::Error::new(windows_core::HRESULT(-1), e.to_string()))?;
        println!("{out}");
        Ok(())
    }

    /// 一塊 mockup 背景板：上面是宿主，下面是候選窗與提示。
    #[derive(Clone, Copy)]
    struct Board {
        size: (f32, f32),
        label: &'static str,
        /// 宿主裡的字：目前段落之前、目前段落、之後。
        text: [&'static str; 3],
        popup_left: f32,
        notice: Option<(&'static str, Option<&'static str>)>,
        high_contrast: bool,
        dark: bool,
        text_scale: f32,
        /// 宿主在底部，候選窗翻到上方。
        above: bool,
    }

    impl Board {
        fn palette(&self) -> Palette {
            if self.high_contrast {
                Palette::contrast(
                    Color::rgb(0x202020),
                    Color::rgb(0xffffff),
                    Color::rgb(0x8ee3f0),
                    Color::rgb(0x263b50),
                )
            } else if self.dark {
                Palette::dark(None)
            } else {
                Palette::light(None)
            }
        }
    }

    const HOMOPHONES: [&str; 11] = [
        "坂本", "版本", "板本", "阪本", "坂", "版", "板", "闆", "阪", "舨", "鈑",
    ];

    fn words_list(words: &[&str], selected: usize, demoted: Option<usize>) -> CandidateList {
        CandidateList {
            items: words
                .iter()
                .enumerate()
                .map(|(i, word)| Candidate {
                    text: (*word).to_owned(),
                    hint: String::new(),
                    start: 0,
                    syllables: word.chars().count() as u32,
                    demoted: demoted == Some(i),
                })
                .collect(),
            selected: selected as u32,
            page_size: 10,
            layout: CandidateLayout::Words,
            lookup: None,
        }
    }

    fn lookup_list(words: &[&str], readings: &[(&str, &str)]) -> CandidateList {
        CandidateList {
            lookup: Some(Lookup {
                text: words[0].to_owned(),
                readings: readings
                    .iter()
                    .map(|(zhuyin, example)| Reading {
                        zhuyin: (*zhuyin).to_owned(),
                        example: (*example).to_owned(),
                    })
                    .collect(),
            }),
            ..words_list(words, 0, None)
        }
    }

    fn again_list() -> CandidateList {
        lookup_list(
            &["重", "蟲", "崇", "种"],
            &[("ㄔㄨㄥˊ", "重新"), ("ㄓㄨㄥˋ", "重要")],
        )
    }

    fn walk_list() -> CandidateList {
        lookup_list(
            &["行", "型", "形", "刑", "邢", "滎"],
            &[
                ("ㄒㄧㄥˊ", "行走"),
                ("ㄏㄤˊ", "銀行"),
                ("ㄒㄧㄥˋ", "品行"),
                ("ㄏㄥˋ", "道行"),
            ],
        )
    }

    fn categories_list() -> CandidateList {
        let raw = include_str!("../../../data/symbols.txt");
        let items = raw
            .lines()
            .filter(|l| !l.trim().is_empty() && !l.trim().starts_with('#'))
            .map(|l| {
                let mut parts = l.split('\t');
                let name = parts.next().unwrap().trim().to_owned();
                let preview = parts.next().unwrap().trim().to_owned();
                Candidate {
                    text: name,
                    hint: preview,
                    start: 0,
                    syllables: 0,
                    demoted: false,
                }
            })
            .collect();
        CandidateList {
            items,
            selected: 0,
            page_size: 10,
            layout: CandidateLayout::SymbolCategories,
            lookup: None,
        }
    }

    fn arrows_list() -> CandidateList {
        let raw = include_str!("../../../data/symbols.txt");
        let line = raw
            .lines()
            .find(|l| l.starts_with("箭頭\t"))
            .expect("arrows category");
        let syms = line.split('\t').nth(2).unwrap();
        let items = syms
            .split_whitespace()
            .map(|s| Candidate {
                text: s.to_owned(),
                hint: String::new(),
                start: 0,
                syllables: 0,
                demoted: false,
            })
            .collect();
        CandidateList {
            items,
            selected: 0,
            page_size: 10,
            layout: CandidateLayout::SymbolGrid {
                title: "箭頭".into(),
            },
            lookup: None,
        }
    }

    fn emoji_list(keyword: &str) -> CandidateList {
        let table = ime_core::EmojiTable::parse(
            include_str!("../../../data/emoji.txt"),
            include_str!("../../../data/emoji-picks.txt"),
        )
        .expect("內附的表情資料");
        let items = table.find(keyword).into_iter().map(|e| Candidate {
            text: e.text,
            hint: e.name,
            start: 0,
            syllables: 1,
            demoted: false,
        });
        CandidateList {
            items: items.collect(),
            selected: 0,
            page_size: 10,
            layout: CandidateLayout::EmojiGrid {
                title: format!("「{keyword}」的表情"),
            },
            lookup: None,
        }
    }

    fn board(f: &Factories, b: &Board, popup: &Canvas, work: Bounds) -> Result<Canvas> {
        let (width, height) = b.size;
        let mut out = Canvas::new(f, (width * S) as i32, (height * S) as i32)?;
        let target = out.target();
        let label_fmt = f.format(
            &[w!("Microsoft JhengHei UI")],
            11.0 * S,
            DWRITE_FONT_WEIGHT_NORMAL,
        )?;
        let text_fmt = f.format(
            &[w!("Microsoft JhengHei UI")],
            20.0 * S * b.text_scale,
            DWRITE_FONT_WEIGHT_NORMAL,
        )?;
        let label_layout = f.layout(b.label, &label_fmt)?;
        let text_layout = f.layout(&b.text.concat(), &text_fmt)?;
        let text_m = canvas::metrics(&text_layout);
        // 每個字一樣寬。
        let ch = text_m.width / b.text.concat().chars().count() as f32;
        let (desk, host, muted, ink) = if b.high_contrast {
            (0x202020, 0x202020, 0xffffff, 0xffffff)
        } else if b.dark {
            (0x121212, 0x1f1f1f, 0xc8c8c8, 0xffffff)
        } else {
            (0xe9eef3, 0xffffff, 0x606060, 0x1b1b1b)
        };
        let (card_top, card_bottom, text_top) = if b.above {
            (height - 92.0, height - 20.0, height - 76.0)
        } else {
            (20.0, 72.0 + 30.0 * b.text_scale, 56.0)
        };
        // SAFETY: 都在 BeginDraw 與 EndDraw 之間。
        unsafe {
            target.BeginDraw();
            target.Clear(Some(&canvas::color(Color::rgb(desk))));
            let card = D2D_RECT_F {
                left: 20.0 * S,
                top: card_top * S,
                right: (width - 20.0) * S,
                bottom: card_bottom * S,
            };
            let white = target.CreateSolidColorBrush(&canvas::color(Color::rgb(host)), None)?;
            let border =
                target.CreateSolidColorBrush(&canvas::color(Color::rgba(0x000000, 0.08)), None)?;
            let muted = target.CreateSolidColorBrush(&canvas::color(Color::rgb(muted)), None)?;
            let ink = target.CreateSolidColorBrush(&canvas::color(Color::rgb(ink)), None)?;
            target.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: card,
                    radiusX: 6.0 * S,
                    radiusY: 6.0 * S,
                },
                &white,
            );
            target.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: card,
                    radiusX: 6.0 * S,
                    radiusY: 6.0 * S,
                },
                &border,
                S,
                None,
            );
            target.DrawTextLayout(
                Vector2 {
                    x: 36.0 * S,
                    y: 34.0 * S,
                },
                &label_layout,
                &muted,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
            let tx = 36.0 * S;
            let ty = text_top * S;
            target.DrawTextLayout(
                Vector2 { x: tx, y: ty },
                &text_layout,
                &ink,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
            // 目前段落的粗底線（示意，真正的組字區由宿主畫）。
            let before = b.text[0].chars().count() as f32 * ch;
            target.FillRectangle(
                &D2D_RECT_F {
                    left: tx + before,
                    top: ty + text_m.height,
                    right: tx + before + b.text[1].chars().count() as f32 * ch,
                    bottom: ty + text_m.height + 3.0 * S,
                },
                &ink,
            );
            // 游標線。
            target.FillRectangle(
                &D2D_RECT_F {
                    left: tx + text_m.width,
                    top: ty + 2.0 * S,
                    right: tx + text_m.width + 1.5 * S,
                    bottom: ty + text_m.height - 2.0 * S,
                },
                &ink,
            );
            target.EndDraw(None, None)?;
        }
        let left = (b.popup_left * S) as i32;
        let top = if b.above {
            (card_top * S) as i32 - popup.height
        } else {
            ((card_bottom + 10.0) * S) as i32
        };
        blit(&mut out, popup, left, top);
        if let Some((text, sub)) = b.notice {
            let notice = pill::render(f, text, sub, b.palette(), S)?;
            let window = Bounds {
                left,
                top,
                right: left + popup.width,
                bottom: top + popup.height,
            };
            // 組字區在候選窗上方。
            let composition = Bounds {
                left,
                top: (56.0 * S) as i32,
                right: left + 1,
                bottom: top,
            };
            let size = (notice.width, notice.height);
            let (x, y) = pill::place_notice(size, S, window, composition, work);
            blit(&mut out, &notice, x, y);
        }
        Ok(out)
    }

    fn blit(dst: &mut Canvas, src: &Canvas, ox: i32, oy: i32) {
        let dw = dst.width;
        let dh = dst.height;
        let dp = dst.pixels_mut();
        let sp = src.pixels();
        for y in 0..src.height {
            let dy = oy + y;
            if dy < 0 || dy >= dh {
                continue;
            }
            for x in 0..src.width {
                let dx = ox + x;
                if dx < 0 || dx >= dw {
                    continue;
                }
                let si = ((y * src.width + x) * 4) as usize;
                let di = ((dy * dw + dx) * 4) as usize;
                let a = u32::from(sp[si + 3]);
                for c in 0..4 {
                    dp[di + c] = (u32::from(sp[si + c]) + u32::from(dp[di + c]) * (255 - a) / 255)
                        .min(255) as u8;
                }
            }
        }
    }

    fn write_png(path: &str, canvas: &Canvas) -> std::io::Result<()> {
        let w = canvas.width as u32;
        let h = canvas.height as u32;
        let mut raw = Vec::with_capacity((w * h * 4 + h) as usize);
        for row in canvas.pixels().chunks_exact((w * 4) as usize) {
            raw.push(0);
            for bgra in row.chunks_exact(4) {
                raw.extend_from_slice(&[bgra[2], bgra[1], bgra[0], bgra[3]]);
            }
        }
        let mut out = Vec::from(*b"\x89PNG\r\n\x1a\n");
        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &ihdr);
        chunk(&mut out, b"IDAT", &zlib_stored(&raw));
        chunk(&mut out, b"IEND", &[]);
        std::fs::write(path, out)
    }

    fn zlib_stored(data: &[u8]) -> Vec<u8> {
        let mut out = vec![0x78, 0x01];
        let mut chunks = data.chunks(65535).peekable();
        while let Some(c) = chunks.next() {
            out.push(u8::from(chunks.peek().is_none()));
            let len = c.len() as u16;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&(!len).to_le_bytes());
            out.extend_from_slice(c);
        }
        let (mut a, mut b) = (1u32, 0u32);
        for &byte in data {
            a = (a + u32::from(byte)) % 65521;
            b = (b + a) % 65521;
        }
        out.extend_from_slice(&((b << 16) | a).to_be_bytes());
        out
    }

    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let mut crc = !0u32;
        for &b in kind.iter().chain(data) {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb8_8320 & (0u32.wrapping_sub(crc & 1)));
            }
        }
        out.extend_from_slice(&(!crc).to_be_bytes());
    }
}
