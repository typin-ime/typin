//! 使用者匯入的背景圖片。設定程式先縮小、淡化好再存檔；薄殼在每個打字的程式裡，只照著畫，
//! 不解任何圖片格式。

use std::path::Path;

use crate::look::PICTURE_NUMBER;
use crate::theme::{Color, contrast};

/// 檔案的副檔名與開頭；格式改變時換一個開頭，舊檔案就當作讀不到。
pub const EXTENSION: &str = "picture";
const MAGIC: &[u8; 8] = b"TypinPi1";
const HEADER: usize = MAGIC.len() + 12;
/// 長邊最多幾個像素：候選窗在 200% 縮放時大約這麼寬。
pub const MAX_SIDE: u32 = 1000;
/// 量深淺的方格，長邊切成幾格；一格大約是四分之一個字。
const CELLS: usize = 128;
/// 數字疊在圖片上至少要有的對比；比 4.5 多一點，留給縮放的誤差。
const READABLE: f32 = 4.7;

/// 已經淡化到看得清楚字的圖片。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// 圖片偏深，上面用白字。
    pub dark: bool,
    /// BGRA，不透明，由上而下。
    pub pixels: Vec<u8>,
}

impl Picture {
    /// `pixels` 是 BGRA、不透明；長邊超過 [`MAX_SIDE`] 或大小不對時是 `None`。
    pub fn new(width: u32, height: u32, mut pixels: Vec<u8>) -> Option<Self> {
        if !valid_size(width, height, pixels.len()) {
            return None;
        }
        let cells = cells(width as usize, height as usize, &pixels);
        let mean = cells.iter().map(|c| luma(*c)).sum::<f32>() / cells.len() as f32;
        let dark = mean < 0.5;
        let veil = veil(&cells, dark);
        let toward = if dark { 0.0 } else { 255.0 };
        for pixel in pixels.chunks_exact_mut(4) {
            for v in &mut pixel[..3] {
                *v = (f32::from(*v) + (toward - f32::from(*v)) * veil).round() as u8;
            }
            pixel[3] = 0xff;
        }
        Some(Self {
            width,
            height,
            dark,
            pixels,
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(HEADER + self.pixels.len());
        bytes.extend(MAGIC);
        for value in [self.width, self.height, self.dark.into()] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(&self.pixels);
        bytes
    }

    pub fn from_bytes(mut bytes: Vec<u8>) -> Option<Self> {
        if bytes.len() < HEADER || !bytes.starts_with(MAGIC) {
            return None;
        }
        let number = |i: usize| {
            let at = MAGIC.len() + i * 4;
            u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
        };
        let (width, height, dark) = (number(0), number(1), number(2) != 0);
        if !valid_size(width, height, bytes.len() - HEADER) {
            return None;
        }
        bytes.drain(..HEADER);
        Some(Self {
            width,
            height,
            dark,
            pixels: bytes,
        })
    }

    pub fn load(path: &Path) -> Option<Self> {
        // 路徑來自登錄檔，先看大小，不把不相干的大檔案整個讀進別人的程式。
        let len = std::fs::metadata(path).ok()?.len();
        let most = HEADER as u64 + u64::from(MAX_SIDE).pow(2) * 4;
        if len > most {
            return None;
        }
        Self::from_bytes(std::fs::read(path).ok()?)
    }
}

fn valid_size(width: u32, height: u32, len: usize) -> bool {
    let sides = 1..=MAX_SIDE;
    sides.contains(&width) && sides.contains(&height) && len == width as usize * height as usize * 4
}

/// 每一格的平均顏色。
fn cells(width: usize, height: usize, pixels: &[u8]) -> Vec<Color> {
    let side = width.max(height).div_ceil(CELLS);
    let mut cells = Vec::new();
    for top in (0..height).step_by(side) {
        for left in (0..width).step_by(side) {
            let (right, bottom) = ((left + side).min(width), (top + side).min(height));
            let mut sum = [0u32; 3];
            for y in top..bottom {
                let row = &pixels[(y * width + left) * 4..(y * width + right) * 4];
                for pixel in row.chunks_exact(4) {
                    for (sum, v) in sum.iter_mut().zip(pixel) {
                        *sum += u32::from(*v);
                    }
                }
            }
            let count = ((right - left) * (bottom - top) * 255) as f32;
            let [b, g, r] = sum.map(|v| v as f32 / count);
            cells.push(Color { r, g, b, a: 1.0 });
        }
    }
    cells
}

fn luma(c: Color) -> f32 {
    0.299 * c.r + 0.587 * c.g + 0.114 * c.b
}

/// 要往白（深色的圖往黑）淡化多少，每一格上的數字才都看得清楚；本來就清楚的圖是 0。
fn veil(cells: &[Color], dark: bool) -> f32 {
    let number = PICTURE_NUMBER[usize::from(dark)];
    let toward = Color::rgb(if dark { 0x000000 } else { 0xffffff });
    let mut veil = 0.0f32;
    for cell in cells {
        while veil < 1.0 && contrast(number, cell.mix(toward, veil)) < READABLE {
            veil += 0.01;
        }
    }
    veil.min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(width: u32, height: u32, color: impl Fn(u32, u32) -> [u8; 3]) -> Picture {
        let mut pixels = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let [r, g, b] = color(x, y);
                pixels.extend([b, g, r, 0xff]);
            }
        }
        Picture::new(width, height, pixels).unwrap()
    }

    fn lowest_contrast(p: &Picture) -> f32 {
        let number = PICTURE_NUMBER[usize::from(p.dark)];
        let cells = cells(p.width as usize, p.height as usize, &p.pixels);
        let ratios = cells.iter().map(|cell| contrast(number, *cell));
        ratios.fold(f32::MAX, f32::min)
    }

    #[test]
    fn a_busy_picture_fades_until_the_numbers_are_clear() {
        let checks = |x: u32, y: u32| [if (x / 20 + y / 20) % 2 == 0 { 0 } else { 255 }; 3];
        let busy = picture(400, 200, checks);
        assert!(lowest_contrast(&busy) >= 4.5, "{}", lowest_contrast(&busy));
        let mostly_dark = picture(
            400,
            200,
            |x, _| if x < 60 { [255, 240, 90] } else { [20, 10, 40] },
        );
        assert!(mostly_dark.dark);
        assert!(lowest_contrast(&mostly_dark) >= 4.5);
        let mid = picture(64, 64, |_, _| [128, 128, 128]);
        assert!(lowest_contrast(&mid) >= 4.5);
    }

    #[test]
    fn a_calm_picture_is_left_alone() {
        let calm = picture(300, 100, |_, _| [250, 240, 230]);
        assert!(!calm.dark);
        assert_eq!(calm.pixels[..4], [230, 240, 250, 255]);
        let night = picture(300, 100, |_, _| [10, 20, 30]);
        assert!(night.dark);
        assert_eq!(night.pixels[..4], [30, 20, 10, 255]);
    }

    #[test]
    fn a_file_is_read_back_or_refused() {
        let p = picture(30, 20, |x, y| [x as u8, y as u8, 200]);
        let bytes = p.to_bytes();
        assert_eq!(Picture::from_bytes(bytes.clone()), Some(p));
        assert_eq!(Picture::from_bytes(bytes[..bytes.len() - 1].to_vec()), None);
        assert_eq!(Picture::from_bytes(b"TypinPi1".to_vec()), None);
        assert_eq!(
            Picture::from_bytes(b"\x89PNG and the rest of it".to_vec()),
            None
        );
        assert_eq!(Picture::new(MAX_SIDE + 1, 1, vec![0; 4004]), None);
        assert_eq!(Picture::new(0, 0, Vec::new()), None);
        assert_eq!(Picture::load(Path::new(r"C:\沒有這個檔案.picture")), None);
    }
}
