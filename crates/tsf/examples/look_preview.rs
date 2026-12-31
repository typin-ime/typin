//! 把自訂外觀的候選窗畫成 PNG，和 `docs/design/mockups/2026-12-customize.html` 並排比較。
//!
//! ```text
//! cargo run -p ime-tsf --example look_preview -- <輸出.png> <外觀> [倍率]
//! ```
//!
//! 外觀的寫法同登錄值 `CandidateLook`，例如 `background=tung;border=stamp;selection=fill`。
//! 排法同 mockup 的 `style-*`：左邊橫式的淺色與深色，右邊直式的淺色與深色。

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    preview::run()
}

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
#[path = "support/png.rs"]
mod png;

#[cfg(windows)]
mod preview {
    use ime_options::look::Look;
    use ime_protocol::{Candidate, CandidateLayout, CandidateList};
    use ime_tsf::candidate::{Style, render_offscreen};
    use ime_tsf::canvas::{Canvas, Factories};
    use ime_tsf::present::{Bounds, Orientation};
    use ime_tsf::theme::Palette;

    const WORDS: [&str; 10] = [
        "版本", "坂本", "版", "板", "闆", "阪", "坂", "舨", "鈑", "粄",
    ];
    /// 左、上、寬、高（DIP）。
    type Board = (i32, i32, i32, i32);

    /// 白底或深底的四塊、是不是深色、是不是直式。
    const BOARDS: [(Board, bool, bool); 4] = [
        ((0, 0, 620, 170), false, false),
        ((0, 170, 620, 170), true, false),
        ((620, 0, 190, 340), false, true),
        ((810, 0, 190, 340), true, true),
    ];

    pub fn run() -> Result<(), Box<dyn std::error::Error>> {
        let mut args = std::env::args().skip(1);
        let out = args.next().ok_or("少了輸出的檔名")?;
        let look = Look::parse(&args.next().unwrap_or_default());
        let scale: f32 = args.next().map_or(Ok(1.0), |s| s.parse())?;
        let items = WORDS.iter().map(|text| Candidate {
            text: (*text).into(),
            hint: String::new(),
            start: 0,
            syllables: 1,
            demoted: false,
        });
        let list = CandidateList {
            items: items.collect(),
            selected: 0,
            page_size: 10,
            layout: CandidateLayout::Words,
            lookup: None,
        };
        let px = |dip: i32| (dip as f32 * scale) as i32;
        let mut board = Canvas::new(&Factories::new()?, px(1000), px(340))?;
        for ((left, top, width, height), dark, tall) in BOARDS {
            let style = Style {
                palette: if dark {
                    Palette::dark(None)
                } else {
                    Palette::light(None)
                },
                text_scale: 1.0,
                orientation: if tall {
                    Orientation::Vertical
                } else {
                    Orientation::Horizontal
                },
                look: look.clone(),
            };
            let work = Bounds {
                left: 0,
                top: 0,
                right: 10_000,
                bottom: 10_000,
            };
            let window = render_offscreen(&list, style, scale, work, false)?.canvas;
            let ground = if dark { 0x1d } else { 0xff };
            let (left, top, width, height) = (px(left), px(top), px(width), px(height));
            let x = left + (width - window.width) / 2;
            let y = top + (height - window.height) / 2;
            let pitch = board.width;
            let pixels = board.pixels_mut();
            for at_y in top..top + height {
                for at_x in left..left + width {
                    let to = ((at_y * pitch + at_x) * 4) as usize;
                    let (from_x, from_y) = (at_x - x, at_y - y);
                    let inside =
                        (0..window.width).contains(&from_x) && (0..window.height).contains(&from_y);
                    let from = ((from_y * window.width + from_x) * 4) as usize;
                    let over = match inside {
                        true => &window.pixels()[from..from + 4],
                        false => &[0; 4],
                    };
                    let below = |v: u32| v * (255 - u32::from(over[3])) / 255;
                    for i in 0..3 {
                        pixels[to + i] = (u32::from(over[i]) + below(ground)).min(255) as u8;
                    }
                    pixels[to + 3] = 0xff;
                }
            }
        }
        super::png::write_png(&out, &board)?;
        println!("{out}");
        Ok(())
    }
}
