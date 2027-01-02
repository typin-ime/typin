//! 工作列圖示的畫法（mockup `icons-1a`）。指示器、設定介面的預覽與輸入法的圖示檔都從這裡來。
//!
//! 內建的圖是 32 × 32 的向量圖，數字和 mockup 的 SVG 對得起來。

use std::path::Path;

use ime_options::taskbar_icon::Icon;
use windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_NONE;
use windows::Win32::Graphics::DirectWrite::{DWRITE_FONT_WEIGHT_NORMAL, IDWriteTextLayout};
use windows_core::{Result, w};
use windows_numerics::{Matrix3x2, Vector2};

use crate::canvas::{self, Canvas, Factories};
use crate::pattern::Pen;
use crate::theme::Color;

/// 向量圖的邊長。
const GRID: f32 = 32.0;

/// 可以直接畫的圖示。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Artwork {
    /// 內建的。
    Drawn(Icon),
    Picture(Picture),
}

impl Artwork {
    /// 匯入的圖片讀不到時是 `None`。
    pub fn load(icon: &Icon) -> Option<Self> {
        match icon {
            Icon::Picture(path) => Picture::load(path).map(Self::Picture),
            icon => Some(Self::Drawn(icon.clone())),
        }
    }
}

/// 畫一張 `size × size` 像素的圖示。`dark` 是工作列的底色；`badged`：右下角還要放徽章，所以縮小靠左上。
pub fn draw(
    factories: &Factories,
    artwork: &Artwork,
    size: i32,
    dark: bool,
    badged: bool,
) -> Result<Canvas> {
    let mut canvas = Canvas::new(factories, size, size)?;
    let icon = match artwork {
        Artwork::Drawn(Icon::Chinese) => return word(factories, canvas, "中", dark, badged),
        Artwork::Drawn(Icon::English) => return word(factories, canvas, "英", dark, badged),
        Artwork::Drawn(icon) => icon,
        Artwork::Picture(picture) => {
            let side = if badged { size * 13 / 16 } else { size };
            picture.paint(canvas.pixels_mut(), size, side);
            return Ok(canvas);
        }
    };
    let shrink = match (badged, icon) {
        (false, _) => 1.0,
        // 「ㄅ」是線條，被徽章蓋掉一段就認不出來。
        (true, Icon::Zhuyin) => 0.68,
        (true, _) => 0.82,
    };
    let k = size as f32 / GRID * shrink;
    let target = canvas.target();
    let sketch = Sketch {
        pen: Pen::new(&factories.d2d, &target, Matrix3x2::scale(k, k))?,
        dark,
    };
    // SAFETY: 目標有效；中間都在同一個目標上畫。
    unsafe {
        target.BeginDraw();
        target.Clear(Some(&canvas::color(Color::rgba(0, 0.0))));
    }
    let drawn = sketch.icon(icon);
    // SAFETY: 和 `BeginDraw` 成對，畫到一半失敗也要結束。
    unsafe { target.EndDraw(None, None)? };
    drawn.map(|()| canvas)
}

struct Sketch<'a> {
    pen: Pen<'a>,
    dark: bool,
}

impl Sketch<'_> {
    fn icon(&self, icon: &Icon) -> Result<()> {
        self.pen.place(Matrix3x2::identity());
        match icon {
            Icon::Zhuyin => self.zhuyin(),
            Icon::ToneFace => self.tone_face(),
            // 前兩個是字，最後一個是使用者的圖片，都不在這裡畫。
            Icon::Chinese | Icon::English | Icon::Picture(_) => Ok(()),
        }
    }

    fn fill(&self, path: &str, color: u32) -> Result<()> {
        self.pen.fill(&self.pen.shape(path)?, Color::rgb(color))
    }

    fn line(&self, path: &str, color: u32, width: f32) -> Result<()> {
        let shape = self.pen.shape(path)?;
        self.pen.stroke(&shape, Color::rgb(color), width)
    }

    fn zhuyin(&self) -> Result<()> {
        // 和工作列上的字同一個顏色。
        let color = if self.dark { 0xffffff } else { 0x1b1b1b };
        self.line(ZHUYIN, color, 2.56)
    }

    fn tone_face(&self) -> Result<()> {
        self.fill(
            "M10.5 0H21.5C29 0 32 3 32 10.5V21.5C32 29 29 32 21.5 32H10.5C3 32 0 29 0 21.5V10.5C0 3 3 0 10.5 0Z",
            0xffc53d,
        )?;
        let marks = "M5 15 9.5 10.5M22.5 10.5 27 15M11.5 18 16 22.5 20.5 18";
        self.line(marks, 0x2b2118, 4.0)
    }
}

/// 「ㄅ」一筆畫完，和 `scripts/design/draw-zhuyin-icon.py` 的比例相同。
const ZHUYIN: &str =
    "M11.84 3.68 5.6 12.32H26.56L26.08 20.48C25.6 27.2 24.64 28.32 19.84 28.32H14.72";

/// 比微軟注音的工作列模式圖示略小。
fn word(
    factories: &Factories,
    canvas: Canvas,
    text: &str,
    dark: bool,
    badged: bool,
) -> Result<Canvas> {
    let s = canvas.width as f32 / 16.0;
    let color = Color::rgb(if dark { 0xffffff } else { 0x1b1b1b });
    let format = factories.format(
        &[w!("Microsoft JhengHei UI"), w!("Microsoft JhengHei")],
        s * if badged { 11.0 } else { 16.0 },
        DWRITE_FONT_WEIGHT_NORMAL,
    )?;
    let layout = factories.layout(text, &format)?;
    // 字放在左上 `area` 見方的範圍中央；沒有徽章時就是整個圖示。
    // DirectWrite 的 `DWRITE_TEXT_METRICS.height` 包含字型下方的 descent 留白，
    // 直接照行高置中會讓「中」「英」貼頂偏上；改以實際渲染墨水外接矩形置中。
    let area = s * if badged { 12.0 } else { 16.0 };
    paint_ink_centered(factories, &canvas, &layout, color, area)?;
    Ok(canvas)
}

/// 依實際渲染出的可見筆畫外接矩形，把 `layout` 水平與垂直置中在 `0..area` 見方的區域內。
fn paint_ink_centered(
    factories: &Factories,
    canvas: &Canvas,
    layout: &IDWriteTextLayout,
    color: Color,
    area: f32,
) -> Result<()> {
    let m = canvas::metrics(layout);
    let base_x = ((area - m.width) / 2.0).round();
    let base_y = ((area - m.height) / 2.0).round();
    let pad = (canvas.width / 2).max(8);
    let probe = Canvas::new(factories, canvas.width + pad * 2, canvas.height + pad * 2)?;
    paint(&probe, layout, color, |_| {
        (base_x + pad as f32, base_y + pad as f32)
    })?;
    let (dx, dy) = if let Some((min_x, min_y, max_x, max_y)) = ink_bounds(&probe, 32) {
        let ink_cx = (min_x + max_x + 1) as f32 / 2.0 - pad as f32;
        let ink_cy = (min_y + max_y + 1) as f32 / 2.0 - pad as f32;
        let target = area / 2.0;
        ((target - ink_cx).round(), (target - ink_cy).round())
    } else {
        (0.0, 0.0)
    };
    paint(canvas, layout, color, |_| (base_x + dx, base_y + dy))
}

/// 找出畫布中不透明度達到 `threshold` 的像素外接矩形 `(min_x, min_y, max_x, max_y)`。
pub(crate) fn ink_bounds(canvas: &Canvas, threshold: u8) -> Option<(i32, i32, i32, i32)> {
    let (w, h) = (canvas.width, canvas.height);
    let px = canvas.pixels();
    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = -1;
    let mut max_y = -1;
    for y in 0..h {
        for x in 0..w {
            let a = px[((y * w + x) * 4 + 3) as usize];
            if a >= threshold {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    (max_x >= min_x).then_some((min_x, min_y, max_x, max_y))
}

/// 清空畫布，把 `layout` 以 `color` 畫在 `at` 算出的位置。
pub(crate) fn paint(
    canvas: &Canvas,
    layout: &IDWriteTextLayout,
    color: Color,
    at: impl Fn(&canvas::Metrics) -> (f32, f32),
) -> Result<()> {
    let target = canvas.target();
    let (x, y) = at(&canvas::metrics(layout));
    // SAFETY: 都在 BeginDraw 與 EndDraw 之間，資源屬於這個目標。
    unsafe {
        let brush = target.CreateSolidColorBrush(&canvas::color(color), None)?;
        target.BeginDraw();
        target.Clear(Some(&canvas::color(Color::rgba(0, 0.0))));
        target.DrawTextLayout(
            Vector2 {
                x: x.round(),
                y: y.round(),
            },
            layout,
            &brush,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
        );
        target.EndDraw(None, None)
    }
}

/// 使用者匯入的圖示。設定程式先解碼、縮小再存檔；薄殼只照著畫，不解任何圖片格式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    width: u32,
    height: u32,
    /// BGRA、預乘 alpha、由上而下。
    pixels: Vec<u8>,
}

/// 檔案的副檔名與開頭；格式改變時換一個開頭，舊檔案就當作讀不到。
pub const EXTENSION: &str = "icon";
const MAGIC: &[u8; 8] = b"TypinIc1";
const HEADER: usize = MAGIC.len() + 8;

impl Picture {
    /// 長邊最多幾個像素；縮放 400% 時工作列圖示是 64。
    pub const MAX_SIDE: u32 = 128;

    /// `pixels` 是 BGRA、預乘 alpha；太大或大小不對時是 `None`。
    pub fn new(width: u32, height: u32, pixels: Vec<u8>) -> Option<Self> {
        let sides = 1..=Self::MAX_SIDE;
        let valid = sides.contains(&width)
            && sides.contains(&height)
            && pixels.len() == (width * height * 4) as usize;
        valid.then_some(Self {
            width,
            height,
            pixels,
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(HEADER + self.pixels.len());
        bytes.extend(MAGIC);
        bytes.extend(self.width.to_le_bytes());
        bytes.extend(self.height.to_le_bytes());
        bytes.extend(&self.pixels);
        bytes
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (header, pixels) = bytes.split_at_checked(HEADER)?;
        let size = header.strip_prefix(MAGIC)?;
        let number = |at: usize| size[at..at + 4].try_into().ok().map(u32::from_le_bytes);
        Self::new(number(0)?, number(4)?, pixels.to_vec())
    }

    pub fn load(path: &Path) -> Option<Self> {
        // 路徑來自登錄檔，先看大小，不把不相干的大檔案整個讀進別人的程式。
        let len = std::fs::metadata(path).ok()?.len();
        if len > HEADER as u64 + u64::from(Self::MAX_SIDE).pow(2) * 4 {
            return None;
        }
        Self::from_bytes(&std::fs::read(path).ok()?)
    }

    /// 縮放到放得進左上 `side` 見方、置中，寫進邊長 `size` 的畫布。每個像素取它蓋到的那一塊的平均，
    /// 從 128 縮到 16 才不會有鋸齒。
    fn paint(&self, canvas: &mut [u8], size: i32, side: i32) {
        let (width, height) = (self.width as f32, self.height as f32);
        let scale = side as f32 / width.max(height);
        let fit = |v: f32| ((v * scale).round() as usize).max(1);
        let (w, h) = (fit(width), fit(height));
        let (left, top) = ((side as usize - w) / 2, (side as usize - h) / 2);
        let columns: Vec<_> = (0..w).map(|x| spans(x, w, self.width)).collect();
        for y in 0..h {
            let rows = spans(y, h, self.height);
            for (x, columns) in columns.iter().enumerate() {
                let mut sum = [0.0f32; 4];
                for &(row, tall) in &rows {
                    for &(column, wide) in columns {
                        let at = (row * self.width as usize + column) * 4;
                        for (sum, v) in sum.iter_mut().zip(&self.pixels[at..at + 4]) {
                            *sum += f32::from(*v) * tall * wide;
                        }
                    }
                }
                let at = ((top + y) * size as usize + left + x) * 4;
                for (v, sum) in canvas[at..at + 4].iter_mut().zip(sum) {
                    *v = sum.round() as u8;
                }
            }
        }
    }
}

/// `count` 格裡的第 `i` 格蓋到原圖的哪幾個像素，各佔多少；加起來是 1。
fn spans(i: usize, count: usize, length: u32) -> Vec<(usize, f32)> {
    let step = length as f32 / count as f32;
    let (from, to) = (i as f32 * step, (i + 1) as f32 * step);
    let last = (to.ceil() as usize).min(length as usize);
    (from as usize..last)
        .map(|p| {
            let covered = to.min((p + 1) as f32) - from.max(p as f32);
            (p, covered.max(0.0) / step)
        })
        .collect()
}

/// 圖示檔裡的大小：縮放 100% 到 400% 的工作列，以及切換輸入法的選單。
const ICO_SIZES: [u32; 7] = [16, 20, 24, 32, 40, 48, 64];

/// 畫成 `.ico`，給輸入法的圖示用。
pub fn ico(factories: &Factories, artwork: &Artwork, dark: bool) -> Result<Vec<u8>> {
    const ENTRY: usize = 16;
    let mut entries = vec![0, 0, 1, 0, ICO_SIZES.len() as u8, 0];
    let mut images: Vec<u8> = Vec::new();
    let start = entries.len() + ENTRY * ICO_SIZES.len();
    for size in ICO_SIZES {
        let pixels = draw(factories, artwork, size as i32, dark, false)?.straight();
        let offset = start + images.len();
        // BITMAPINFOHEADER：高度是兩倍，後半是遮罩。
        for value in [40, size, size * 2, 1 | (32 << 16), 0, 0, 0, 0, 0, 0] {
            images.extend(value.to_le_bytes());
        }
        // 由下而上。
        for row in pixels.chunks_exact(size as usize * 4).rev() {
            images.extend(row);
        }
        // 有 alpha 時不看遮罩，但格式上要有；每列補滿 4 位元組。
        images.resize(images.len() + (size.div_ceil(32) * 4 * size) as usize, 0);
        entries.extend([size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
        entries.extend(((start + images.len() - offset) as u32).to_le_bytes());
        entries.extend((offset as u32).to_le_bytes());
    }
    entries.extend(images);
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateIconFromResourceEx, DestroyIcon, LR_DEFAULTCOLOR,
    };

    use super::*;

    fn drawn(icon: Icon, size: i32, dark: bool) -> Vec<u8> {
        let factories = Factories::new().unwrap();
        let canvas = draw(&factories, &Artwork::Drawn(icon), size, dark, false).unwrap();
        canvas.pixels().to_vec()
    }

    #[test]
    fn every_built_in_icon_is_drawn_differently() {
        for (size, dark) in [(16, false), (16, true), (32, false), (32, true)] {
            let all: Vec<_> = Icon::BUILT_IN.map(|icon| drawn(icon, size, dark)).into();
            for (i, one) in all.iter().enumerate() {
                let solid = one.chunks_exact(4).filter(|p| p[3] > 128).count();
                let name = &Icon::BUILT_IN[i];
                assert!(solid > size as usize, "{name} at {size}: {solid}");
                assert!(!all[..i].contains(one), "{name} at {size}");
            }
        }
    }

    #[test]
    fn a_picture_keeps_its_shape_and_transparency() {
        // 寬是高的兩倍，左半紅、右半透明。
        let red = [0, 0, 255, 255];
        let row: Vec<u8> = (0..128)
            .flat_map(|x| if x < 64 { red } else { [0; 4] })
            .collect();
        let picture = Picture::new(128, 64, row.repeat(64)).unwrap();
        assert_eq!(
            Picture::from_bytes(&picture.to_bytes()),
            Some(picture.clone())
        );
        let factories = Factories::new().unwrap();
        let canvas = draw(&factories, &Artwork::Picture(picture), 16, true, false).unwrap();
        let at = |x: usize, y: usize| &canvas.pixels()[(y * 16 + x) * 4..][..4];
        assert_eq!(at(0, 4), red);
        assert_eq!(at(7, 11), red);
        for (x, y) in [(8, 8), (0, 3), (0, 12)] {
            assert_eq!(at(x, y), [0; 4], "{x}, {y}");
        }
    }

    #[test]
    fn a_picture_file_is_checked() {
        assert_eq!(Picture::new(129, 1, vec![0; 516]), None);
        assert_eq!(Picture::new(0, 0, Vec::new()), None);
        assert_eq!(Picture::from_bytes(b"TypinIc1"), None);
        let bytes = Picture::new(2, 2, vec![9; 16]).unwrap().to_bytes();
        assert_eq!(Picture::from_bytes(&bytes[..bytes.len() - 1]), None);
        assert_eq!(Picture::load(Path::new(r"C:\沒有\這張.icon")), None);
    }

    #[test]
    fn windows_reads_the_icon_file() {
        let factories = Factories::new().unwrap();
        let ico = ico(&factories, &Artwork::Drawn(Icon::ToneFace), false).unwrap();
        let number = |at: usize| u32::from_le_bytes(ico[at..at + 4].try_into().unwrap()) as usize;
        let mut end = 6 + 16 * ICO_SIZES.len();
        for (i, size) in ICO_SIZES.into_iter().enumerate() {
            let entry = 6 + 16 * i;
            assert_eq!(u32::from(ico[entry]), size);
            let (length, offset) = (number(entry + 8), number(entry + 12));
            assert_eq!(offset, end);
            end += length;
            let image = &ico[offset..end];
            // SAFETY: `image` 是一張完整的圖示；用完就刪。
            unsafe {
                let side = size as i32;
                let icon =
                    CreateIconFromResourceEx(image, true, 0x30000, side, side, LR_DEFAULTCOLOR)
                        .unwrap();
                DestroyIcon(icon).unwrap();
            }
        }
        assert_eq!(end, ico.len());
    }
}
