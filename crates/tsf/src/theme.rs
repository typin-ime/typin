//! 讀系統設定：深淺色、強調色、對比佈景主題、文字大小、候選窗的橫直式偏好。
//! 候選窗跟隨系統（context.md「Tokens 與元件」），這裡不寫死任何使用者看得到的顏色，
//! 只有讀不到系統值時才退回 mockup 的 Windows 11 預設值。

use ime_options::{CandidateOrientation, Options};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_WINDOW, COLOR_WINDOWTEXT,
    GetSysColor, HMONITOR, SYS_COLOR_INDEX,
};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_PER_MONITOR_AWARE, GetAwarenessFromDpiAwarenessContext, GetDpiForMonitor,
    GetDpiForWindow, GetThreadDpiAwarenessContext, MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};
use windows_registry::CURRENT_USER;

use crate::present::Orientation;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const fn rgb(hex: u32) -> Self {
        Self::rgba(hex, 1.0)
    }

    pub const fn rgba(hex: u32, a: f32) -> Self {
        Self {
            r: ((hex >> 16) & 0xff) as f32 / 255.0,
            g: ((hex >> 8) & 0xff) as f32 / 255.0,
            b: (hex & 0xff) as f32 / 255.0,
            a,
        }
    }

    pub const fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }

    /// 從 `self` 往 `other` 走 `t`（0–1）。
    pub fn mix(self, other: Color, t: f32) -> Color {
        let mix = |a: f32, b: f32| a + (b - a) * t;
        Color {
            r: mix(self.r, other.r),
            g: mix(self.g, other.g),
            b: mix(self.b, other.b),
            a: mix(self.a, other.a),
        }
    }

    /// 螢幕上真的有的顏色：每個色版取 0–255 的整數。
    pub fn rounded(self) -> Color {
        let round = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() / 255.0;
        Color {
            r: round(self.r),
            g: round(self.g),
            b: round(self.b),
            a: self.a,
        }
    }

    /// 0xRRGGBB，不含透明度。
    pub fn hex(self) -> u32 {
        [self.r, self.g, self.b].into_iter().fold(0, |hex, v| {
            (hex << 8) | (v.clamp(0.0, 1.0) * 255.0).round() as u32
        })
    }

    /// 線性光的紅、綠、藍。
    pub(crate) fn linear(self) -> [f32; 3] {
        [self.r, self.g, self.b].map(|c| {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        })
    }

    pub(crate) fn from_linear(rgb: [f32; 3]) -> Self {
        let [r, g, b] = rgb.map(|c| {
            let c = c.max(0.0);
            if c <= 0.003_130_8 {
                12.92 * c
            } else {
                1.055 * c.powf(1.0 / 2.4) - 0.055
            }
        });
        Self { r, g, b, a: 1.0 }
    }

    /// 把半透明的 `self` 疊在不透明的 `below` 上。
    pub(crate) fn over(self, below: Color) -> Color {
        let mix = |a: f32, b: f32| a * self.a + b * (1.0 - self.a);
        Color {
            r: mix(self.r, below.r),
            g: mix(self.g, below.g),
            b: mix(self.b, below.b),
            a: 1.0,
        }
    }

    /// WCAG 相對亮度。
    pub(crate) fn luminance(self) -> f32 {
        let [r, g, b] = self.linear();
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    /// GDI 的 COLORREF（0x00BBGGRR）。
    fn colorref(c: u32) -> Self {
        Self::rgb(((c & 0xff) << 16) | (c & 0xff00) | ((c >> 16) & 0xff))
    }
}

/// 候選窗用到的顏色（mockup 的 tokens）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub surface: Color,
    pub stroke: Color,
    pub text: Color,
    /// 數字與箭頭。
    pub text_secondary: Color,
    /// 不可用狀態的文字與箭頭（一般為次要色 30% 不透明，高對比改用系統 `COLOR_GRAYTEXT`）。
    pub text_disabled: Color,
    /// 選取條（D3）。
    pub accent: Color,
    pub selected_fill: Color,
    pub selected_text: Color,
    /// 讀音列的淡底（D28）；高對比沒有淡底，改畫分隔線。
    pub band: Color,
    /// 邊框粗細（DIP）。
    pub border: f32,
    /// 是否為 Windows 對比佈景主題。
    pub high_contrast: bool,
}

impl Palette {
    /// mockup `.light`；強調色用系統強調色的深一階。
    pub fn light(accent: Option<Color>) -> Self {
        let text_secondary = Color::rgb(0x616161);
        Self {
            surface: Color::rgb(0xf9f9f9),
            stroke: Color::rgba(0x000000, 0.10),
            text: Color::rgb(0x1b1b1b),
            text_secondary,
            text_disabled: Color {
                a: text_secondary.a * 0.30,
                ..text_secondary
            },
            accent: Color::rgb(0x005fb8),
            selected_fill: Color::rgba(0x000000, 0.06),
            selected_text: Color::rgb(0x1b1b1b),
            band: Color::rgba(0x000000, 0.035),
            border: 1.0,
            high_contrast: false,
        }
        .with_accent(accent)
    }

    /// mockup `.dark`；強調色用系統強調色的淺二階。
    pub fn dark(accent: Option<Color>) -> Self {
        let text_secondary = Color::rgb(0xc8c8c8);
        Self {
            surface: Color::rgb(0x2c2c2c),
            stroke: Color::rgba(0xffffff, 0.10),
            text: Color::rgb(0xffffff),
            text_secondary,
            text_disabled: Color {
                a: text_secondary.a * 0.30,
                ..text_secondary
            },
            accent: Color::rgb(0x60cdff),
            selected_fill: Color::rgba(0xffffff, 0.08),
            selected_text: Color::rgb(0xffffff),
            band: Color::rgba(0xffffff, 0.045),
            border: 1.0,
            high_contrast: false,
        }
        .with_accent(accent)
    }

    /// 換上系統強調色，但選取條對面板與選取底色都要 ≥ 3:1（WCAG 2.2 非文字對比，D3）；
    /// 系統強調色太淡或太深時保留 mockup 的預設強調色。
    fn with_accent(self, accent: Option<Color>) -> Self {
        match accent {
            Some(a) if self.bar_contrast(a) >= 3.0 => Self { accent: a, ..self },
            _ => self,
        }
    }

    pub fn is_dark(&self) -> bool {
        self.text.luminance() > self.surface.luminance()
    }

    /// 選取條對相鄰底色（面板、疊上選取底色的面板）中較低的對比。
    pub(crate) fn bar_contrast(&self, bar: Color) -> f32 {
        let selected = self.selected_fill.over(self.surface);
        contrast(bar, self.surface).min(contrast(bar, selected))
    }

    /// 對比佈景主題（mockup `cand-1f`）：全部用系統色，選取用 Highlight 底加 HighlightText 字與選取條，
    /// 邊框 2 DIP，數字不再用次要色，停用箭頭用 GrayText。
    pub fn high_contrast() -> Self {
        // SAFETY: GetSysColor 沒有前置條件。
        let sys = |i: SYS_COLOR_INDEX| Color::colorref(unsafe { GetSysColor(i) });
        Self::contrast_with_disabled(
            sys(COLOR_WINDOW),
            sys(COLOR_WINDOWTEXT),
            sys(COLOR_HIGHLIGHT),
            sys(COLOR_HIGHLIGHTTEXT),
            sys(COLOR_GRAYTEXT),
        )
    }

    /// 以對比佈景主題的四個系統色（Window、WindowText、Highlight、HighlightText）組成。
    pub fn contrast(window: Color, text: Color, highlight: Color, highlight_text: Color) -> Self {
        Self::contrast_with_disabled(window, text, highlight, highlight_text, text)
    }

    /// 以對比佈景主題的五個系統色（含 GrayText）組成。
    pub fn contrast_with_disabled(
        window: Color,
        text: Color,
        highlight: Color,
        highlight_text: Color,
        gray_text: Color,
    ) -> Self {
        Self {
            surface: window,
            stroke: text,
            text,
            text_secondary: text,
            text_disabled: gray_text,
            accent: highlight_text,
            selected_fill: highlight,
            selected_text: highlight_text,
            band: window,
            border: 2.0,
            high_contrast: true,
        }
    }

    /// 依目前的系統設定挑一組。
    pub fn system() -> Self {
        if high_contrast() {
            return Self::high_contrast();
        }
        Self::for_mode(apps_use_dark())
    }

    /// 淺色或深色模式的顏色，配上系統的強調色；不管高對比。
    pub fn for_mode(dark: bool) -> Self {
        let palette = accent_palette();
        if dark {
            Self::dark(palette.map(|p| p[1]))
        } else {
            Self::light(palette.map(|p| p[4]))
        }
    }
}

/// WCAG 對比值（1–21）。
pub(crate) fn contrast(a: Color, b: Color) -> f32 {
    let (la, lb) = (a.luminance(), b.luminance());
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

fn high_contrast() -> bool {
    let mut hc = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    // SAFETY: 結構大小正確、可寫。
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            hc.cbSize,
            Some((&raw mut hc).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    ok.is_ok() && hc.dwFlags.contains(HCF_HIGHCONTRASTON)
}

pub fn apps_use_dark() -> bool {
    CURRENT_USER
        .open(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|k| k.get_u32("AppsUseLightTheme"))
        .is_ok_and(|light| light == 0)
}

/// 系統強調色的八階（淺三、淺二、淺一、本色、深一、深二、深三、未用），每階 RGBA 四個位元組。
fn accent_palette() -> Option<[Color; 8]> {
    let bytes = CURRENT_USER
        .open(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Accent")
        .and_then(|k| k.get_bytes("AccentPalette"))
        .ok()?;
    if bytes.len() < 32 {
        return None;
    }
    Some(std::array::from_fn(|i| {
        let c = &bytes[i * 4..i * 4 + 3];
        Color::rgb((u32::from(c[0]) << 16) | (u32::from(c[1]) << 8) | u32::from(c[2]))
    }))
}

/// Windows「協助工具 → 文字大小」，1.0–2.25。
pub fn text_scale() -> f32 {
    CURRENT_USER
        .open(r"Software\Microsoft\Accessibility")
        .and_then(|k| k.get_u32("TextScaleFactor"))
        .map_or(1.0, |p| p.clamp(100, 225) as f32 / 100.0)
}

/// 該螢幕的有效 DPI。宿主是 per-monitor 感知（含 Per-Monitor V2）時取目標螢幕 DPI；
/// 否則座標已被 Windows 虛擬化縮放，改用視窗自身的 DPI。
pub fn effective_dpi(hwnd: HWND, monitor: HMONITOR) -> u32 {
    // SAFETY: 都沒有前置條件。
    unsafe {
        let awareness = GetAwarenessFromDpiAwarenessContext(GetThreadDpiAwarenessContext());
        if awareness == DPI_AWARENESS_PER_MONITOR_AWARE {
            let (mut x, mut y) = (0, 0);
            if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y).is_ok() && x >= 96 {
                return x;
            }
        }
        GetDpiForWindow(hwnd).max(96)
    }
}

/// 使用者偏好的候選窗方向。
pub fn preferred_orientation() -> Orientation {
    match Options::default().candidate_layout() {
        CandidateOrientation::Vertical => Orientation::Vertical,
        CandidateOrientation::Horizontal => Orientation::Horizontal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.15
    }

    #[test]
    fn default_accents_match_the_contrast_recorded_in_d3() {
        // D3：直條對面板淺色 6.0:1、深色 7.8:1；對選取底色淺色 5.2:1、深色 6.0:1。
        let light = Palette::light(None);
        assert!(near(contrast(light.accent, light.surface), 6.0));
        assert!(near(light.bar_contrast(light.accent), 5.2));
        let dark = Palette::dark(None);
        assert!(near(contrast(dark.accent, dark.surface), 7.8));
        assert!(near(dark.bar_contrast(dark.accent), 6.0));
    }

    #[test]
    fn system_accent_is_used_when_it_keeps_three_to_one() {
        let green = Color::rgb(0x0f7b0f);
        assert_eq!(Palette::light(Some(green)).accent, green);
    }

    #[test]
    fn too_faint_a_system_accent_falls_back_to_the_default() {
        // 淺色主題配上淡黃色強調色：直條幾乎看不見。
        let yellow = Color::rgb(0xffe680);
        assert_eq!(Palette::light(Some(yellow)).accent, Color::rgb(0x005fb8));
        // 深色主題配上深藍色強調色。
        let navy = Color::rgb(0x001a68);
        assert_eq!(Palette::dark(Some(navy)).accent, Color::rgb(0x60cdff));
    }

    #[test]
    fn high_contrast_uses_system_colors_and_keeps_shape_bar_contrast() {
        // Windows 11「水生（Aquatic）」對比主題色票。
        let aquatic = Palette::contrast_with_disabled(
            Color::rgb(0x202020),
            Color::rgb(0xffffff),
            Color::rgb(0x8ee3f0),
            Color::rgb(0x263b50),
            Color::rgb(0xa6a6a6),
        );
        assert!(aquatic.high_contrast);
        assert_eq!(aquatic.border, 2.0);
        assert_eq!(aquatic.text_secondary, aquatic.text);
        assert_eq!(aquatic.accent, aquatic.selected_text);
        assert_eq!(aquatic.text_disabled, Color::rgb(0xa6a6a6));
        assert!(contrast(aquatic.accent, aquatic.selected_fill) >= 3.0);

        // Windows 11「沙漠（Desert）」淺色對比主題色票。
        let desert = Palette::contrast_with_disabled(
            Color::rgb(0xfffaef),
            Color::rgb(0x3d3d3d),
            Color::rgb(0x903909),
            Color::rgb(0xfff5e3),
            Color::rgb(0x676767),
        );
        assert!(desert.high_contrast);
        assert!(contrast(desert.accent, desert.selected_fill) >= 3.0);
    }
}
