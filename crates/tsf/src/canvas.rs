//! 離屏畫布：Direct2D 畫進 32 位元的 DIB。工作列指示器的圖示與模式切換小膠囊（分層視窗）要帶
//! 透明度的點陣圖；候選窗是不透明的，畫好再貼到視窗上（見 [`Canvas::opaque`]）。

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE, D2D1_ALPHA_MODE_IGNORE, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F,
    D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory,
    ID2D1DCRenderTarget, ID2D1Factory, ID2D1RenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_LINE_METRICS, DWRITE_TEXT_METRICS, DWriteCreateFactory,
    IDWriteFactory, IDWriteFontCollection, IDWriteTextFormat, IDWriteTextLayout,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, GdiFlush, HBITMAP, HDC, HGDIOBJ, SelectObject,
};
use windows_core::{BOOL, PCWSTR, Result, w};

use crate::theme::Color;

/// Direct2D 與 DirectWrite 工廠，一條執行緒建一次。
pub struct Factories {
    pub d2d: ID2D1Factory,
    pub dwrite: IDWriteFactory,
}

impl Factories {
    pub fn new() -> Result<Self> {
        // SAFETY: 單執行緒工廠，只在建立它的執行緒上用。
        unsafe {
            Ok(Self {
                d2d: D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?,
                dwrite: DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?,
            })
        }
    }

    /// 依序找第一個裝了的字型；都沒有時用最後一個（交給 DirectWrite 的備援字型）。
    pub fn format(
        &self,
        families: &[PCWSTR],
        size: f32,
        weight: DWRITE_FONT_WEIGHT,
    ) -> Result<IDWriteTextFormat> {
        // SAFETY: 參數都是有效的字串與常數。
        unsafe {
            let mut fonts: Option<IDWriteFontCollection> = None;
            self.dwrite.GetSystemFontCollection(&mut fonts, false)?;
            let family = fonts
                .and_then(|fonts| {
                    families.iter().copied().find(|f| {
                        let (mut index, mut exists) = (0, BOOL(0));
                        fonts.FindFamilyName(*f, &mut index, &mut exists).is_ok()
                            && exists.as_bool()
                    })
                })
                .unwrap_or(families[families.len() - 1]);
            self.dwrite.CreateTextFormat(
                family,
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("zh-tw"),
            )
        }
    }

    pub fn layout(&self, text: &str, format: &IDWriteTextFormat) -> Result<IDWriteTextLayout> {
        let text: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: 字串與格式有效。
        unsafe {
            self.dwrite
                .CreateTextLayout(&text, format, 10_000.0, 10_000.0)
        }
    }
}

/// 一行文字的寬、高與基線。
pub struct Metrics {
    pub width: f32,
    pub height: f32,
    pub baseline: f32,
}

pub fn metrics(layout: &IDWriteTextLayout) -> Metrics {
    let mut m = DWRITE_TEXT_METRICS::default();
    let mut lines = [DWRITE_LINE_METRICS::default()];
    let mut count = 0;
    // SAFETY: 版面有效；緩衝區放得下一行（這裡只排一行字）。
    unsafe {
        let _ = layout.GetMetrics(&mut m);
        let _ = layout.GetLineMetrics(Some(&mut lines), &mut count);
    }
    Metrics {
        width: m.widthIncludingTrailingWhitespace,
        height: m.height,
        baseline: lines[0].baseline,
    }
}

pub fn color(c: Color) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    }
}

/// 往下偏一點的柔和陰影，單位是像素。
#[derive(Debug, Clone, Copy)]
pub struct Shadow {
    pub drop: f32,
    pub blur: f32,
    /// 最濃的地方有多不透明。
    pub peak: f32,
}

/// 一張 `width × height` 像素的畫布。
pub struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut u8,
    pub width: i32,
    pub height: i32,
    target: ID2D1DCRenderTarget,
}

impl Canvas {
    /// 透明畫布：預乘 alpha。
    pub fn new(factories: &Factories, width: i32, height: i32) -> Result<Self> {
        Self::transparent(&factories.d2d, width, height)
    }

    /// 同 [`Canvas::new`]，只需要 Direct2D 的工廠。
    pub fn transparent(d2d: &ID2D1Factory, width: i32, height: i32) -> Result<Self> {
        let canvas = Self::with_alpha(d2d, width, height, D2D1_ALPHA_MODE_PREMULTIPLIED)?;
        // 透明底上不能用 ClearType。SAFETY: 目標有效。
        unsafe {
            canvas
                .target
                .SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        }
        Ok(canvas)
    }

    /// 不透明的畫布，要貼到視窗上的。不用 Direct2D 的視窗目標（`ID2D1HwndRenderTarget`）：
    /// 在開始選單搜尋這種受限的程序裡，它畫的東西不會出現，只看得到視窗的框。
    pub fn opaque(d2d: &ID2D1Factory, width: i32, height: i32) -> Result<Self> {
        Self::with_alpha(d2d, width, height, D2D1_ALPHA_MODE_IGNORE)
    }

    fn with_alpha(
        d2d: &ID2D1Factory,
        width: i32,
        height: i32,
        alpha: D2D1_ALPHA_MODE,
    ) -> Result<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // 負的高度：由上而下排列，和 Direct2D 一樣。
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: alpha,
            },
            // 以實際像素作畫。
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        // SAFETY: 結構有效；GDI 物件建好之後交給 `Canvas`，失敗時由 Drop 釋放。
        unsafe {
            let target = d2d.CreateDCRenderTarget(&props)?;
            let dc = CreateCompatibleDC(None);
            let mut bits = std::ptr::null_mut();
            let bitmap = match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            {
                Ok(b) => b,
                Err(e) => {
                    let _ = DeleteDC(dc);
                    return Err(e);
                }
            };
            let previous = SelectObject(dc, bitmap.into());
            let canvas = Self {
                dc,
                bitmap,
                previous,
                bits: bits.cast(),
                width,
                height,
                target,
            };
            let rect = RECT {
                left: 0,
                top: 0,
                right: width,
                bottom: height,
            };
            canvas.target.BindDC(dc, &rect)?;
            Ok(canvas)
        }
    }

    pub fn target(&self) -> ID2D1RenderTarget {
        // 轉型不會失敗：DC 目標本來就是一種 render target。
        windows_core::Interface::cast(&self.target).expect("DC render target is a render target")
    }

    pub fn dc(&self) -> HDC {
        self.dc
    }

    pub fn bitmap(&self) -> HBITMAP {
        self.bitmap
    }

    /// 畫好的像素：BGRA、預乘 alpha、由上而下。
    pub fn pixels(&self) -> &[u8] {
        // SAFETY: DIB 的記憶體在畫布存活期間有效，大小是寬 × 高 × 4。
        unsafe { std::slice::from_raw_parts(self.bits, (self.width * self.height * 4) as usize) }
    }

    /// 同 [`Canvas::pixels`]，但 alpha 不預乘。
    pub fn straight(&self) -> Vec<u8> {
        let mut pixels = self.pixels().to_vec();
        for pixel in pixels.chunks_exact_mut(4) {
            let alpha = u32::from(pixel[3]);
            for v in &mut pixel[..3] {
                let whole = (u32::from(*v) * 255 + alpha / 2).checked_div(alpha);
                *v = whole.unwrap_or(0).min(255) as u8;
            }
        }
        pixels
    }

    /// 在畫好的東西底下加陰影。`body` 是外形（像素），圓角 `radius`；外形裡面透明的地方
    /// （郵票的齒孔）也看得到影子。
    pub fn add_shadow(&mut self, body: RECT, radius: f32, shadow: Shadow) {
        // SAFETY: 沒有前置條件；直接碰 DIB 的記憶體前，要等 GDI 做完。
        let _ = unsafe { GdiFlush() };
        let half = |a: i32, b: i32| (b - a) as f32 / 2.0;
        let (hw, hh) = (half(body.left, body.right), half(body.top, body.bottom));
        let cx = body.left as f32 + hw;
        let cy = body.top as f32 + hh + shadow.drop;
        let width = self.width as usize;
        for (y, row) in self.pixels_mut().chunks_exact_mut(width * 4).enumerate() {
            let dy = (y as f32 + 0.5 - cy).abs() - hh + radius;
            for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
                if pixel[3] == 0xff {
                    continue;
                }
                let dx = (x as f32 + 0.5 - cx).abs() - hw + radius;
                // 到圓角方塊邊緣的距離，外面是正的。
                let distance = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius;
                let t = (distance / shadow.blur + 0.5).clamp(0.0, 1.0);
                let alpha = shadow.peak * (1.0 - t * t * (3.0 - 2.0 * t));
                // 影子是黑的，預乘之後只有 alpha 會變。
                let above = f32::from(pixel[3]);
                pixel[3] = (above + alpha * (255.0 - above)).round() as u8;
            }
        }
    }

    /// 把每個像素標成不透明：[`Canvas::opaque`] 畫好後 alpha 沒有意義，但 DWM 可能會看它。
    pub fn make_opaque(&mut self) {
        // SAFETY: 沒有前置條件；直接碰 DIB 的記憶體前，要等 GDI 做完。
        let _ = unsafe { GdiFlush() };
        for pixel in self.pixels_mut().chunks_exact_mut(4) {
            pixel[3] = 0xFF;
        }
    }

    pub fn pixels_mut(&mut self) -> &mut [u8] {
        // SAFETY: 同上；可變借用保證沒有別人在讀。
        unsafe {
            std::slice::from_raw_parts_mut(self.bits, (self.width * self.height * 4) as usize)
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: 都是 `new` 建立的物件；先換回原本的點陣圖再刪。
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}
