//! 工作列輸入指示器：TSF 語言列按鈕（`GUID_LBI_INPUTMODE`），Windows 把它的圖示顯示在
//! 工作列的輸入指示器上。常駐一個字「中」或「英」；狀態變化一律字加形狀，不只靠顏色
//! （mockup `ind-4c`、`ind-4d`）：降級在右下角加警示三角。點一下等於單按 Shift。

use std::cell::RefCell;

use windows::Win32::Foundation::{E_INVALIDARG, E_NOTIMPL, POINT, RECT, TRUE};
use windows::Win32::Graphics::DirectWrite::{DWRITE_FONT_WEIGHT_NORMAL, IDWriteTextLayout};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
    DeleteObject,
};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::TextServices::{
    GUID_LBI_INPUTMODE, ITfLangBarItem_Impl, ITfLangBarItemButton, ITfLangBarItemButton_Impl,
    ITfLangBarItemSink, ITfMenu, ITfSource, ITfSource_Impl, TF_LANGBARITEMINFO, TF_LBI_CLK_LEFT,
    TF_LBI_ICON, TF_LBI_STYLE_BTN_BUTTON, TF_LBI_TEXT, TF_LBI_TOOLTIP, TfLBIClick,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, FindWindowW, HICON, ICONINFO, SM_CXSMICON,
};
use windows_core::{BOOL, BSTR, Error, GUID, IUnknown, Interface, Ref, Result, implement, w};
use windows_numerics::Vector2;
use windows_registry::CURRENT_USER;

use crate::canvas::{self, Canvas, Factories};
use crate::service::Sta;
use crate::theme::Color;

/// 指示器要顯示的狀態。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Look {
    pub english: bool,
    pub caps_lock: bool,
    pub fullwidth: bool,
    /// 焦點在密碼欄位：強制英文，顯示帶鎖頭的「英」。
    pub password: bool,
    /// 沒連上引擎：按鍵交還宿主。
    pub degraded: bool,
}

impl Look {
    /// 密碼欄位或 Caps Lock 開著時等同英文模式。
    pub fn text(self) -> &'static str {
        if self.password || self.english || self.caps_lock {
            "英"
        } else {
            "中"
        }
    }

    pub fn tooltip(self) -> &'static str {
        if self.degraded {
            "輸入法暫時無法使用，正在重新啟動"
        } else if self.password {
            "密碼欄位只能輸入英文"
        } else if self.caps_lock {
            if self.fullwidth {
                "Caps Lock 開著，輸出全形英文"
            } else {
                "Caps Lock 開著，輸出英文"
            }
        } else if self.english {
            if self.fullwidth {
                "英文模式（全形，單按 Shift 切換）"
            } else {
                "英文模式（單按 Shift 切換）"
            }
        } else if self.fullwidth {
            "中文模式（全形英數，單按 Shift 切換）"
        } else {
            "中文模式（單按 Shift 切換）"
        }
    }
}

/// Segoe Fluent Icons 的警示三角（Warning）與鎖頭（Lock）。
const WARNING: &str = "\u{E7BA}";
const LOCK: &str = "\u{E72E}";

/// 工作列是不是深色（Windows「選擇您的預設 Windows 模式」）。
pub fn taskbar_dark() -> bool {
    CURRENT_USER
        .open(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|k| k.get_u32("SystemUsesLightTheme"))
        .is_ok_and(|light| light == 0)
}

/// 這台電腦工作列小圖示的邊長（像素）。
pub fn icon_size() -> i32 {
    // SAFETY: 只查詢工作列的 DPI。宿主可能未感知 DPI，直接問宿主會得到 96。
    unsafe {
        let dpi = FindWindowW(w!("Shell_TrayWnd"), None)
            .ok()
            .map(|hwnd| GetDpiForWindow(hwnd))
            .filter(|&dpi| dpi != 0)
            .unwrap_or_else(|| GetDpiForSystem());
        GetSystemMetricsForDpi(SM_CXSMICON, dpi).max(16)
    }
}

/// 畫出指示器圖示：`size × size` 像素，BGRA、預乘 alpha、由上而下。
///
/// 平常字形置中，比微軟注音的工作列模式圖示略小。降級時 mockup 把警示三角畫在 32 寬按鈕裡、
/// 字的右下外側，但工作列只給一個正方形小圖示：字縮成 11/16 靠左上，三角 9/16 貼右下，
/// 重疊的一角挖空一圈，兩個形狀都認得出來。
pub fn render(factories: &Factories, look: Look, size: i32, dark: bool) -> Result<Canvas> {
    let s = size as f32;
    let (text, warn) = if dark {
        (Color::rgb(0xffffff), Color::rgb(0xfce100))
    } else {
        (Color::rgb(0x1b1b1b), Color::rgb(0x9d5d00))
    };
    let mut glyph = Canvas::new(factories, size, size)?;
    let badge_spec = if look.degraded {
        Some((WARNING, warn))
    } else if look.password {
        Some((LOCK, text))
    } else {
        None
    };
    let word_size = if badge_spec.is_some() { 11.0 } else { 16.0 };
    let word = factories.format(
        &[w!("Microsoft JhengHei UI"), w!("Microsoft JhengHei")],
        s * word_size / 16.0,
        DWRITE_FONT_WEIGHT_NORMAL,
    )?;
    let layout = factories.layout(look.text(), &word)?;
    // 字放在左上 `area` 見方的範圍中央；沒有徽章時就是整個圖示。
    // DirectWrite 的 `DWRITE_TEXT_METRICS.height` 包含字型下方的 descent 留白，
    // 直接照行高置中會讓「中」「英」貼頂偏上；改以實際渲染墨水外接矩形置中。
    let area = s * if badge_spec.is_some() {
        12.0 / 16.0
    } else {
        1.0
    };
    paint_ink_centered(factories, &glyph, &layout, text, area)?;
    if let Some((icon, color)) = badge_spec {
        let badge = Canvas::new(factories, size, size)?;
        let icons = factories.format(
            &[w!("Segoe Fluent Icons"), w!("Segoe MDL2 Assets")],
            s * 9.0 / 16.0,
            DWRITE_FONT_WEIGHT_NORMAL,
        )?;
        let layout = factories.layout(icon, &icons)?;
        paint(&badge, &layout, color, |m| (s - m.width, s - m.height))?;
        knock_out(
            glyph.pixels_mut(),
            badge.pixels(),
            size,
            (s / 16.0).round() as i32,
        );
    }
    Ok(glyph)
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
fn ink_bounds(canvas: &Canvas, threshold: u8) -> Option<(i32, i32, i32, i32)> {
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
fn paint(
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
            windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_NONE,
        );
        target.EndDraw(None, None)
    }
}

/// 把 `badge` 疊在 `base` 上，並把 `base` 在徽章周圍 `gap` 像素內挖空。兩者都是預乘 alpha。
fn knock_out(base: &mut [u8], badge: &[u8], size: i32, gap: i32) {
    let alpha = |x: i32, y: i32| -> u8 {
        if x < 0 || y < 0 || x >= size || y >= size {
            0
        } else {
            badge[((y * size + x) * 4 + 3) as usize]
        }
    };
    let gap = gap.max(1);
    for y in 0..size {
        for x in 0..size {
            // 徽章往外擴 `gap` 像素的範圍。
            let mut cover = 0u8;
            for dy in -gap..=gap {
                for dx in -gap..=gap {
                    cover = cover.max(alpha(x + dx, y + dy));
                }
            }
            let i = ((y * size + x) * 4) as usize;
            let keep = 255 - u32::from(cover);
            let b = u32::from(badge[i + 3]);
            for c in 0..4 {
                let under = u32::from(base[i + c]) * keep / 255;
                let over = u32::from(badge[i + c]);
                // 預乘 alpha 的 source-over。
                base[i + c] = (over + under * (255 - b) / 255).min(255) as u8;
            }
        }
    }
}

/// 把畫好的圖示轉成 HICON（呼叫者負責 DestroyIcon；交給 TSF 時由 TSF 負責）。
pub fn hicon(canvas: &Canvas) -> Result<HICON> {
    let size = canvas.width;
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: 結構有效；點陣圖用完就刪（CreateIconIndirect 會複製一份）。
    unsafe {
        let mut bits = std::ptr::null_mut();
        let color = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
        let out = std::slice::from_raw_parts_mut(bits.cast::<u8>(), (size * size * 4) as usize);
        // 圖示的 alpha 不預乘。
        for (dst, src) in out.chunks_exact_mut(4).zip(canvas.pixels().chunks_exact(4)) {
            let a = u32::from(src[3]);
            for c in 0..3 {
                dst[c] = (u32::from(src[c]) * 255)
                    .checked_div(a)
                    .map_or(0, |v| v.min(255) as u8);
            }
            dst[3] = src[3];
        }
        let mask = CreateBitmap(size, size, 1, 1, None);
        let icon = CreateIconIndirect(&ICONINFO {
            fIcon: TRUE,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        });
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}

struct State {
    look: Look,
    /// 上次交出去的圖示是不是畫給深色工作列的；還沒畫過是 `None`。
    drawn_dark: Option<bool>,
    sinks: Vec<(u32, ITfLangBarItemSink)>,
    next_cookie: u32,
    on_click: Option<Box<dyn Fn()>>,
    factories: Option<Factories>,
}

#[implement(ITfLangBarItemButton, ITfSource)]
pub struct Indicator {
    clsid: GUID,
    state: Sta<RefCell<State>>,
}

impl Indicator {
    pub fn new(clsid: GUID, look: Look) -> Self {
        Self {
            clsid,
            state: Sta(RefCell::new(State {
                look,
                drawn_dark: None,
                sinks: Vec::new(),
                next_cookie: 1,
                on_click: None,
                factories: None,
            })),
        }
    }

    /// 點一下指示器時要做的事；傳 `None` 解除（文字服務停用時，免得互相持有）。
    pub fn on_click(&self, f: Option<Box<dyn Fn()>>) {
        if let Ok(mut s) = self.state.try_borrow_mut() {
            s.on_click = f;
        }
    }

    /// 工作列換成深色（或淺色）；上次的圖示不是這個顏色才通知工作列重畫。
    pub fn taskbar_changed(&self, dark: bool) {
        let sinks: Vec<ITfLangBarItemSink> = match self.state.try_borrow() {
            Ok(s) if s.drawn_dark.is_some_and(|drawn| drawn != dark) => {
                s.sinks.iter().map(|(_, sink)| sink.clone()).collect()
            }
            _ => return,
        };
        for sink in sinks {
            // SAFETY: 介面指標有效。
            let _ = unsafe { sink.OnUpdate(TF_LBI_ICON) };
        }
    }

    #[cfg(test)]
    pub fn pretend_drawn_for(&self, dark: bool) {
        self.state.borrow_mut().drawn_dark = Some(dark);
    }

    /// 換成新的狀態；有變才通知工作列重畫。
    pub fn set(&self, look: Look) {
        let sinks: Vec<ITfLangBarItemSink> = match self.state.try_borrow_mut() {
            Ok(mut s) if s.look != look => {
                s.look = look;
                s.sinks.iter().map(|(_, sink)| sink.clone()).collect()
            }
            _ => return,
        };
        for sink in sinks {
            // SAFETY: 介面指標有效。
            let _ = unsafe { sink.OnUpdate(TF_LBI_ICON | TF_LBI_TEXT | TF_LBI_TOOLTIP) };
        }
    }

    fn look(&self) -> Look {
        self.state.try_borrow().map(|s| s.look).unwrap_or_default()
    }
}

#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "TSF 呼叫的 COM 方法；指標由 TSF 保證，空指標回報錯誤"
)]
impl ITfLangBarItem_Impl for Indicator_Impl {
    fn GetInfo(&self, pinfo: *mut TF_LANGBARITEMINFO) -> Result<()> {
        // SAFETY: TSF 給的輸出指標；空指標回報錯誤。
        let info = unsafe { pinfo.as_mut() }.ok_or_else(|| Error::from(E_INVALIDARG))?;
        let mut description = [0u16; 32];
        for (d, c) in description.iter_mut().zip("中英模式".encode_utf16()) {
            *d = c;
        }
        *info = TF_LANGBARITEMINFO {
            clsidService: self.clsid,
            guidItem: GUID_LBI_INPUTMODE,
            dwStyle: TF_LBI_STYLE_BTN_BUTTON,
            ulSort: 0,
            szDescription: description,
        };
        Ok(())
    }

    fn GetStatus(&self) -> Result<u32> {
        Ok(0)
    }

    fn Show(&self, _fshow: BOOL) -> Result<()> {
        Ok(())
    }

    fn GetTooltipString(&self) -> Result<BSTR> {
        Ok(BSTR::from(self.look().tooltip()))
    }
}

impl ITfLangBarItemButton_Impl for Indicator_Impl {
    fn OnClick(&self, click: TfLBIClick, _pt: &POINT, _area: *const RECT) -> Result<()> {
        if click == TF_LBI_CLK_LEFT {
            // 先放開借用：切換模式時會回頭呼叫 `set`。
            let f = self
                .state
                .try_borrow_mut()
                .ok()
                .and_then(|mut s| s.on_click.take());
            if let Some(f) = f {
                f();
                if let Ok(mut s) = self.state.try_borrow_mut() {
                    if s.on_click.is_none() {
                        s.on_click = Some(f);
                    }
                }
            }
        }
        Ok(())
    }

    fn InitMenu(&self, _pmenu: Ref<ITfMenu>) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn OnMenuSelect(&self, _wid: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetIcon(&self) -> Result<HICON> {
        let look = self.look();
        let mut s = self
            .state
            .try_borrow_mut()
            .map_err(|_| Error::from(windows::Win32::Foundation::E_UNEXPECTED))?;
        if s.factories.is_none() {
            s.factories = Some(Factories::new()?);
        }
        let dark = taskbar_dark();
        let factories = s.factories.as_ref().expect("just created");
        let icon = hicon(&render(factories, look, icon_size(), dark)?)?;
        s.drawn_dark = Some(dark);
        Ok(icon)
    }

    fn GetText(&self) -> Result<BSTR> {
        Ok(BSTR::from(self.look().text()))
    }
}

#[allow(
    clippy::not_unsafe_ptr_arg_deref,
    reason = "TSF 呼叫的 COM 方法；指標由 TSF 保證，空指標回報錯誤"
)]
impl ITfSource_Impl for Indicator_Impl {
    fn AdviseSink(&self, riid: *const GUID, punk: Ref<IUnknown>) -> Result<u32> {
        // SAFETY: TSF 給的指標；空指標回報錯誤。
        let riid = unsafe { riid.as_ref() }.ok_or_else(|| Error::from(E_INVALIDARG))?;
        if *riid != ITfLangBarItemSink::IID {
            return Err(E_INVALIDARG.into());
        }
        let sink: ITfLangBarItemSink = punk.ok()?.cast()?;
        let mut s = self
            .state
            .try_borrow_mut()
            .map_err(|_| Error::from(windows::Win32::Foundation::E_UNEXPECTED))?;
        let cookie = s.next_cookie;
        s.next_cookie += 1;
        s.sinks.push((cookie, sink));
        Ok(cookie)
    }

    fn UnadviseSink(&self, cookie: u32) -> Result<()> {
        if let Ok(mut s) = self.state.try_borrow_mut() {
            s.sinks.retain(|(c, _)| *c != cookie);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_look_forces_english_and_lock_tooltip() {
        let pw = Look {
            password: true,
            ..Look::default()
        };
        assert_eq!(pw.text(), "英");
        assert_eq!(pw.tooltip(), "密碼欄位只能輸入英文");

        let fw_cn = Look {
            fullwidth: true,
            ..Look::default()
        };
        assert_eq!(fw_cn.text(), "中");
        assert!(fw_cn.tooltip().contains("全形"));

        let fw_en = Look {
            english: true,
            fullwidth: true,
            ..Look::default()
        };
        assert_eq!(fw_en.text(), "英");
        assert!(fw_en.tooltip().contains("全形"));
    }

    #[test]
    fn password_icon_renders_distinct_from_plain_english() {
        let factories = Factories::new().unwrap();
        let plain = render(
            &factories,
            Look {
                english: true,
                ..Look::default()
            },
            32,
            false,
        )
        .unwrap();
        let locked = render(
            &factories,
            Look {
                password: true,
                ..Look::default()
            },
            32,
            false,
        )
        .unwrap();
        assert_ne!(plain.pixels(), locked.pixels());
    }

    #[test]
    fn plain_mode_icons_are_vertically_centered_by_ink() {
        let factories = Factories::new().unwrap();
        for size in [16, 20, 24, 32] {
            for english in [false, true] {
                let canvas = render(
                    &factories,
                    Look {
                        english,
                        ..Look::default()
                    },
                    size,
                    false,
                )
                .unwrap();
                let (min_x, min_y, max_x, max_y) =
                    ink_bounds(&canvas, 32).expect("indicator icon should have visible ink");
                let top_margin = min_y;
                let bottom_margin = size - 1 - max_y;
                let left_margin = min_x;
                let right_margin = size - 1 - max_x;
                assert!(
                    (top_margin - bottom_margin).abs() <= 1,
                    "size={size} english={english}: top={top_margin} bottom={bottom_margin} (y={min_y}..={max_y})"
                );
                assert!(
                    (left_margin - right_margin).abs() <= 1,
                    "size={size} english={english}: left={left_margin} right={right_margin} (x={min_x}..={max_x})"
                );
            }
        }
    }
}
