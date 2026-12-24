//! 離屏繪製無障礙視覺驗證截圖：200%／225% 字級、自動換直式（D5）、
//! 符號表折列與高對比佈景主題（水生／沙漠），直接輸出 PNG 供審查與對照。
//!
//! ```text
//! cargo run -p ime-tsf --example a11y_preview -- <輸出資料夾>
//! ```

#[cfg(windows)]
fn main() -> windows_core::Result<()> {
    let dir = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "docs/design/compare/issue-46-a11y".into());
    preview::run(&dir)
}

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
mod preview {
    use std::path::Path;

    use ime_protocol::{Candidate, CandidateLayout, CandidateList};
    use ime_tsf::candidate::{self, Style};
    use ime_tsf::canvas::Canvas;
    use ime_tsf::present::{Bounds, Orientation};
    use ime_tsf::theme::{Color, Palette};
    use windows_core::Result;

    const WORDS: [&str; 23] = [
        "版本", "板本", "坂本", "阪本", "版", "板", "闆", "坂", "阪", "舨", "鈑", "昄", "本", "苯",
        "畚", "笨", "奔", "賁", "犇", "錛", "坌", "体", "夯",
    ];

    pub fn run(dir: &str) -> Result<()> {
        let out_dir = Path::new(dir);
        let _ = std::fs::create_dir_all(out_dir);

        let words = words_list();
        let symbols = arrows_list();

        let cases: [(&str, &CandidateList, Style, f32, Bounds); 5] = [
            (
                "cand-200-horizontal.png",
                &words,
                Style {
                    palette: Palette::light(None),
                    text_scale: 2.0,
                    orientation: Orientation::Horizontal,
                    word_size: candidate::WORD_SIZE,
                },
                2.0,
                Bounds {
                    left: 0,
                    top: 0,
                    right: 1920,
                    bottom: 1040,
                },
            ),
            (
                "cand-225-auto-vertical.png",
                &words,
                Style {
                    palette: Palette::light(None),
                    text_scale: 2.25,
                    orientation: Orientation::Horizontal,
                    word_size: candidate::WORD_SIZE,
                },
                1.5 * 2.25,
                Bounds {
                    left: 0,
                    top: 0,
                    right: 1920,
                    bottom: 1040,
                },
            ),
            (
                "cand-hc-aquatic.png",
                &words,
                Style {
                    palette: Palette::contrast_with_disabled(
                        Color::rgb(0x202020),
                        Color::rgb(0xffffff),
                        Color::rgb(0x8ee3f0),
                        Color::rgb(0x263b50),
                        Color::rgb(0xa6a6a6),
                    ),
                    text_scale: 1.0,
                    orientation: Orientation::Horizontal,
                    word_size: candidate::WORD_SIZE,
                },
                2.0,
                Bounds {
                    left: 0,
                    top: 0,
                    right: 1920,
                    bottom: 1040,
                },
            ),
            (
                "cand-hc-desert.png",
                &words,
                Style {
                    palette: Palette::contrast_with_disabled(
                        Color::rgb(0xfffaef),
                        Color::rgb(0x3d3d3d),
                        Color::rgb(0x903909),
                        Color::rgb(0xfff5e3),
                        Color::rgb(0x676767),
                    ),
                    text_scale: 1.0,
                    orientation: Orientation::Horizontal,
                    word_size: candidate::WORD_SIZE,
                },
                2.0,
                Bounds {
                    left: 0,
                    top: 0,
                    right: 1920,
                    bottom: 1040,
                },
            ),
            (
                "sym-225-wrap.png",
                &symbols,
                Style {
                    palette: Palette::light(None),
                    text_scale: 2.25,
                    orientation: Orientation::Horizontal,
                    word_size: candidate::WORD_SIZE,
                },
                2.0 * 2.25,
                Bounds {
                    left: 0,
                    top: 0,
                    right: 1280,
                    bottom: 720,
                },
            ),
        ];

        for (name, list, style, scale, work) in cases {
            let canvas = candidate::render_offscreen(list, style, scale, work, false)?;
            let path = out_dir.join(name);
            write_png(&path, &canvas)
                .map_err(|e| windows_core::Error::new(windows_core::HRESULT(-1), e.to_string()))?;
            println!("{} ({}x{})", path.display(), canvas.width, canvas.height);
        }
        Ok(())
    }

    fn words_list() -> CandidateList {
        CandidateList {
            items: WORDS
                .iter()
                .map(|&text| Candidate {
                    text: text.into(),
                    hint: String::new(),
                    start: 2,
                    syllables: text.chars().count() as u32,
                    demoted: false,
                })
                .collect(),
            selected: 0,
            page_size: 10,
            layout: CandidateLayout::Words,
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

    fn write_png(path: &Path, canvas: &Canvas) -> std::io::Result<()> {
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
