//! 工作列輸入指示器：TSF 語言列按鈕（`GUID_LBI_INPUTMODE`），Windows 把它的圖示顯示在
//! 工作列的輸入指示器上。常駐一個字「中」或「英」，或使用者選的圖示（D52）；狀態變化一律字加形狀，不只靠顏色
//! （mockup `ind-4c`、`ind-4d`）：降級在右下角加警示三角。點一下等於單按 Shift。

use std::cell::RefCell;

use windows::Win32::Foundation::{E_INVALIDARG, E_NOTIMPL, POINT, RECT, TRUE};
use windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT_NORMAL;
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

use ime_options::taskbar_icon::{Icon, Icons};

use crate::canvas::{Canvas, Factories};
use crate::icon::{self, Artwork};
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
    /// 連不上引擎，而且使用者該知道：按鍵交還宿主。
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

pub use ime_options::taskbar_icon::taskbar_is_dark as taskbar_dark;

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

/// 畫出指示器圖示：`size × size` 像素，BGRA、預乘 alpha、由上而下。`artwork` 是中文與英文各用哪張圖。
///
/// 密碼欄不管選了哪張，都是「英」和鎖頭（D52）。降級時 mockup 把警示三角畫在 32 寬按鈕裡、
/// 字的右下外側，但工作列只給一個正方形小圖示：圖縮小靠左上，三角 9/16 貼右下，
/// 重疊的一角挖空，兩個形狀都認得出來。
pub fn render(
    factories: &Factories,
    look: Look,
    artwork: &[Artwork; 2],
    size: i32,
    dark: bool,
) -> Result<Canvas> {
    let s = size as f32;
    let (text, warn) = if dark {
        (Color::rgb(0xffffff), Color::rgb(0xfce100))
    } else {
        (Color::rgb(0x1b1b1b), Color::rgb(0x9d5d00))
    };
    let artwork = match (look.password, look.text()) {
        (true, _) => &Artwork::Drawn(Icon::English),
        (false, "中") => &artwork[0],
        (false, _) => &artwork[1],
    };
    let badge_spec = if look.degraded {
        Some((WARNING, warn))
    } else if look.password {
        Some((LOCK, text))
    } else {
        None
    };
    let mut glyph = icon::draw(factories, artwork, size, dark, badge_spec.is_some())?;
    if let Some((symbol, color)) = badge_spec {
        let badge = Canvas::new(factories, size, size)?;
        let icons = factories.format(
            &[w!("Segoe Fluent Icons"), w!("Segoe MDL2 Assets")],
            s * 9.0 / 16.0,
            DWRITE_FONT_WEIGHT_NORMAL,
        )?;
        let layout = factories.layout(symbol, &icons)?;
        // 往左上取整，底邊才不會超出圖示。
        icon::paint(&badge, &layout, color, |m| {
            ((s - m.width).floor(), (s - m.height).floor())
        })?;
        knock_out(
            glyph.pixels_mut(),
            badge.pixels(),
            size,
            (s / 16.0).round() as i32,
        );
    }
    Ok(glyph)
}

/// 把 `badge` 疊在 `base` 上，並把 `base` 在徽章裡面與周圍 `gap` 像素內挖空。兩者都是預乘 alpha。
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
        // 徽章往外擴 `gap` 像素的範圍。
        let mut cover: Vec<u8> = (0..size)
            .map(|x| {
                let around = (-gap..=gap).flat_map(|dy| (-gap..=gap).map(move |dx| (dx, dy)));
                around.fold(0, |most, (dx, dy)| most.max(alpha(x + dx, y + dy)))
            })
            .collect();
        // 三角形和鎖頭都是空心的，裡面透出底下的圖就看不清楚。
        let solid = |v: &u8| *v >= 128;
        if let (Some(first), Some(last)) =
            (cover.iter().position(solid), cover.iter().rposition(solid))
        {
            cover[first..=last].fill(255);
        }
        for (x, cover) in cover.into_iter().enumerate() {
            let i = (y * size) as usize * 4 + x * 4;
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
        out.copy_from_slice(&canvas.straight());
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

/// 中文與英文用的圖；讀不到匯入的圖片時用原本的字。
pub fn artwork_of(icons: &Icons) -> [Artwork; 2] {
    [
        Artwork::load(&icons.chinese).unwrap_or(Artwork::Drawn(Icon::Chinese)),
        Artwork::load(&icons.english).unwrap_or(Artwork::Drawn(Icon::English)),
    ]
}

struct State {
    look: Look,
    icons: Icons,
    /// `icons` 的中文與英文；要畫時才載入。
    artwork: Option<[Artwork; 2]>,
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
    pub fn new(clsid: GUID, look: Look, icons: Icons) -> Self {
        Self {
            clsid,
            state: Sta(RefCell::new(State {
                look,
                icons,
                artwork: None,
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

    /// 換成新的狀態與圖示；有變才通知工作列重畫。
    pub fn set(&self, look: Look, icons: &Icons) {
        let sinks: Vec<ITfLangBarItemSink> = match self.state.try_borrow_mut() {
            Ok(mut s) if s.look != look || s.icons != *icons => {
                s.look = look;
                if s.icons != *icons {
                    s.icons = icons.clone();
                    s.artwork = None;
                }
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
        let State {
            factories,
            artwork,
            icons,
            ..
        } = &mut *s;
        let factories = factories.as_ref().expect("just created");
        let artwork = artwork.get_or_insert_with(|| artwork_of(icons));
        let icon = hicon(&render(factories, look, artwork, icon_size(), dark)?)?;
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
    use crate::icon::ink_bounds;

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

    fn pixels(look: Look, icons: &Icons, size: i32) -> Vec<u8> {
        let factories = Factories::new().unwrap();
        let canvas = render(&factories, look, &artwork_of(icons), size, false).unwrap();
        canvas.pixels().to_vec()
    }

    #[test]
    fn a_password_field_shows_the_same_icon_whatever_was_chosen() {
        let password = Look {
            password: true,
            ..Look::default()
        };
        let english = Look {
            english: true,
            ..Look::default()
        };
        let words = Icons::default();
        let chosen = Icons {
            chinese: Icon::Zhuyin,
            english: Icon::ToneFace,
            ..Icons::default()
        };
        assert_ne!(pixels(english, &words, 32), pixels(password, &words, 32));
        assert_ne!(pixels(english, &words, 32), pixels(english, &chosen, 32));
        assert_eq!(pixels(password, &words, 32), pixels(password, &chosen, 32));
    }

    #[test]
    fn a_picture_that_cannot_be_read_becomes_the_word() {
        let lost = Icons {
            chinese: Icon::Picture(r"C:\沒有\這張.icon".into()),
            ..Icons::default()
        };
        let look = Look::default();
        assert_eq!(pixels(look, &lost, 16), pixels(look, &Icons::default(), 16));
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
                    &artwork_of(&Icons::default()),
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
