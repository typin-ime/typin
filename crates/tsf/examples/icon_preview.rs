//! 把內建的工作列圖示畫成一張表，和 mockup `tray-3a`、`tray-3b` 比較，也用來檢查小尺寸看不看得清楚。
//!
//! ```text
//! cargo run -p ime-tsf --example icon_preview -- <out.png>
//! ```
//!
//! 一列是一組圖示（字、狗狗、貓、珍奶、「ㄅ」與聲調臉），每組依序是中文、英文、需要注意、密碼欄；
//! 左半是淺色工作列，右半是深色。由左到右是 100%、125%、150%、200%、300% 縮放的大小，都是實際像素。

#[cfg(windows)]
#[path = "support/png.rs"]
mod png;

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use ime_options::taskbar_icon::{Icon, Icons};
    use ime_tsf::canvas::{Canvas, Factories};
    use ime_tsf::indicator::{Look, artwork_of, render};

    const SIZES: [i32; 5] = [16, 20, 24, 32, 48];
    const GAP: i32 = 8;
    /// mockup 的兩種工作列底色，BGRA。
    const BARS: [[u8; 4]; 2] = [[0xf5, 0xee, 0xe9, 0xff], [0x24, 0x1f, 0x1c, 0xff]];

    let out = std::env::args()
        .nth(1)
        .ok_or("用法：icon_preview <out.png>")?;
    let factories = Factories::new()?;
    let sets = [
        (Icon::Chinese, Icon::English),
        (Icon::Dog, Icon::SleepyDog),
        (Icon::Cat, Icon::SleepingCat),
        (Icon::Boba, Icon::EmptyBoba),
        (Icon::Zhuyin, Icon::ToneFace),
    ];
    let looks = [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ]
    .map(|(english, degraded, password)| Look {
        english,
        degraded,
        password,
        ..Look::default()
    });
    let half = SIZES
        .iter()
        .map(|s| (s + GAP) * looks.len() as i32 + GAP)
        .sum::<i32>();
    let row = SIZES[4] + GAP * 2;
    let mut sheet = Canvas::new(&factories, half * 2, row * sets.len() as i32)?;
    let width = sheet.width as usize;
    for (i, pixel) in sheet.pixels_mut().chunks_exact_mut(4).enumerate() {
        pixel.copy_from_slice(&BARS[i % width / half as usize]);
    }
    for (line, (chinese, english)) in sets.into_iter().enumerate() {
        let artwork = artwork_of(&Icons {
            chinese,
            english,
            ..Icons::default()
        });
        for dark in [false, true] {
            let mut x = GAP + if dark { half } else { 0 };
            for size in SIZES {
                for look in looks {
                    let icon = render(&factories, look, &artwork, size, dark)?;
                    let y = row * line as i32 + (row - size) / 2;
                    blend(&mut sheet, &icon, x, y);
                    x += size + GAP;
                }
                x += GAP;
            }
        }
    }
    png::write_png(&out, &sheet)?;
    println!("{out}");
    Ok(())
}

/// 把預乘 alpha 的 `top` 疊在 `base` 的 (x, y)，不會超出去。
#[cfg(windows)]
fn blend(base: &mut ime_tsf::canvas::Canvas, top: &ime_tsf::canvas::Canvas, x: i32, y: i32) {
    let width = base.width;
    for (i, source) in top.pixels().chunks_exact(4).enumerate() {
        let (tx, ty) = (i as i32 % top.width, i as i32 / top.width);
        let at = (((y + ty) * width + x + tx) * 4) as usize;
        let keep = 255 - u32::from(source[3]);
        for (v, over) in base.pixels_mut()[at..at + 4].iter_mut().zip(source) {
            *v = (u32::from(*over) + u32::from(*v) * keep / 255).min(255) as u8;
        }
    }
}

#[cfg(not(windows))]
fn main() {}
