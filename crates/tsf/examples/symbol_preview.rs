//! 用真的候選窗繪圖程式畫出 mockup 第 3 節（sym-3a 分類層、sym-3b 符號層），
//! 存成 PNG 給並排比較用（docs/design/mockups/README.md）。
//!
//! ```text
//! cargo run -p ime-tsf --example symbol_preview -- <3a|3b> <out.png>
//! ```

#[cfg(windows)]
fn main() -> windows_core::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(id), Some(out)) = (args.first(), args.get(1)) else {
        eprintln!("用法：symbol_preview <3a|3b> <out.png>");
        std::process::exit(2);
    };
    preview::run(id, out)
}

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
mod preview {
    use ime_protocol::{Candidate, CandidateLayout, CandidateList};
    use ime_tsf::candidate::{self, Style};
    use ime_tsf::canvas::{self, Canvas, Factories};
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
        let (board_w, board_h, label, list) = match id {
            "3a" => (360.0, 540.0, "按下 `", categories_list()),
            "3b" => (620.0, 230.0, "選了「箭頭」", arrows_list()),
            _ => {
                eprintln!("不認得的 frame：{id}");
                std::process::exit(2);
            }
        };
        let style = Style {
            palette: Palette::light(None),
            text_scale: 1.0,
            orientation: Orientation::Vertical,
            word_size: candidate::WORD_SIZE,
        };
        let work = Bounds {
            left: 0,
            top: 0,
            right: (board_w * S) as i32,
            bottom: (board_h * S) as i32,
        };
        let popup = candidate::render_offscreen(&list, style, S, work)?;
        let scene = board(&f, board_w, board_h, label, &popup)?;
        write_png(out, &scene)
            .map_err(|e| windows_core::Error::new(windows_core::HRESULT(-1), e.to_string()))?;
        println!("{out}");
        Ok(())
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
                }
            })
            .collect();
        CandidateList {
            items,
            selected: 0,
            page_size: 10,
            layout: CandidateLayout::SymbolCategories,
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
            })
            .collect();
        CandidateList {
            items,
            selected: 0,
            page_size: 10,
            layout: CandidateLayout::SymbolGrid {
                title: "箭頭".into(),
            },
        }
    }

    fn board(
        f: &Factories,
        width: f32,
        height: f32,
        label: &str,
        popup: &Canvas,
    ) -> Result<Canvas> {
        let mut out = Canvas::new(f, (width * S) as i32, (height * S) as i32)?;
        let target = out.target();
        let label_fmt = f.format(
            &[w!("Microsoft JhengHei UI")],
            11.0 * S,
            DWRITE_FONT_WEIGHT_NORMAL,
        )?;
        let text_fmt = f.format(
            &[w!("Microsoft JhengHei UI")],
            20.0 * S,
            DWRITE_FONT_WEIGHT_NORMAL,
        )?;
        let label_layout = f.layout(label, &label_fmt)?;
        let text_layout = f.layout("今天", &text_fmt)?;
        let text_m = canvas::metrics(&text_layout);
        // SAFETY: 都在 BeginDraw 與 EndDraw 之間。
        unsafe {
            target.BeginDraw();
            target.Clear(Some(&canvas::color(Color::rgb(0xe9eef3))));
            let card = D2D_RECT_F {
                left: 20.0 * S,
                top: 20.0 * S,
                right: (width - 20.0) * S,
                bottom: 102.0 * S,
            };
            let white = target.CreateSolidColorBrush(&canvas::color(Color::rgb(0xffffff)), None)?;
            let border =
                target.CreateSolidColorBrush(&canvas::color(Color::rgba(0x000000, 0.08)), None)?;
            let muted = target.CreateSolidColorBrush(&canvas::color(Color::rgb(0x606060)), None)?;
            let ink = target.CreateSolidColorBrush(&canvas::color(Color::rgb(0x1b1b1b)), None)?;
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
            let ty = 56.0 * S;
            target.DrawTextLayout(
                Vector2 { x: tx, y: ty },
                &text_layout,
                &ink,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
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
        blit(&mut out, popup, (41.0 * S) as i32, (112.0 * S) as i32);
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
