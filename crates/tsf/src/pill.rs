//! 模式切換小膠囊（mockup ind-4f、4g）：單按 Shift、點指示器或按 Caps Lock 時，在游標右上方
//! 浮出「中」或「英」，約 0.6 秒後減速淡出；開啟「減少動態效果」時不淡出、直接消失。
//! 在候選窗按 Shift+Delete 的結果也用它（mockup dont-2b、2c），放在候選窗遠離組字區的那一側（通常是下方）、停久一點。
//! 沒有按鈕、點不到（滑鼠穿透）、不搶焦點，也不遮組字區。
//!
//! 分層視窗：畫進帶 alpha 的點陣圖再交給 UpdateLayeredWindow，淡出只改整體透明度。

use std::cell::RefCell;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ROUNDED_RECT};
use windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT_NORMAL;
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST,
    MONITORINFO, MonitorFromRect,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetWindowLongPtrW,
    HTTRANSPARENT, HWND_TOPMOST, KillTimer, MA_NOACTIVATE, RegisterClassExW,
    SPI_GETCLIENTAREAANIMATION, SW_HIDE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    SystemParametersInfoW, ULW_ALPHA, UnregisterClassW, UpdateLayeredWindow, WM_DPICHANGED,
    WM_MOUSEACTIVATE, WM_NCHITTEST, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows_core::{BOOL, PCWSTR, Result, w};
use windows_numerics::Vector2;

use crate::canvas::{self, Canvas, Factories};
use crate::owner::Owner;
use crate::present::Bounds;
use crate::theme::{self, Color, Palette};

const CLASS: PCWSTR = w!("TypinModePill");
const TIMER: usize = 1;
const TICK_MS: u32 = 15;

/// 完全不透明的時間，之後淡出；合起來約 0.6 秒。
const HOLD: Duration = Duration::from_millis(450);
const FADE: Duration = Duration::from_millis(200);
/// 減少動態效果時：停留這麼久後直接消失。
const STILL: Duration = Duration::from_millis(600);
/// 提示有一句話要讀，停久一點才淡出。
const NOTICE_HOLD: Duration = Duration::from_millis(1500);

/// mockup `.pill`：字 15、上下 6、左右 12、邊框 1、全圓角（DIP）。
const TEXT_SIZE: f32 = 15.0;
const PAD_X: f32 = 12.0;
const PAD_Y: f32 = 6.0;
/// mockup `.pill .sub`：次要說明的字級，以及和主要文字的距離。
const SUB_SIZE: f32 = 13.0;
const SUB_GAP: f32 = 12.0;
/// 提示和候選窗的距離。
const NOTICE_GAP: f32 = 8.0;
/// mockup 的陰影 `0 8px 16px`：往下 8、模糊 16（邊緣前後各 8）。畫陰影要留的邊是兩者相加。
const SHADOW_Y: f32 = 8.0;
const SHADOW_BLUR: f32 = 16.0;
const SHADOW: f32 = SHADOW_Y + SHADOW_BLUR / 2.0;
/// 膠囊和游標的距離（mockup `ind-4f`）：左緣在游標右邊這麼遠，底邊在游標頂端上方這麼遠。
const GAP_X: f32 = 18.0;
const GAP_Y: f32 = 12.0;

struct State {
    factories: Factories,
    shown: Option<Instant>,
    reduce_motion: bool,
    /// 目前顯示的是候選窗的提示，不是中英模式。
    notice: bool,
}

/// 膠囊放在哪裡。
#[derive(Debug, Clone, Copy)]
enum Spot {
    /// 游標（有組字區時是整個組字區）的右上方。
    Caret(Bounds),
    /// 候選窗遠離組字區的那一側。
    Window { window: Bounds, composition: Bounds },
}

pub struct Pill {
    hwnd: HWND,
    instance: HINSTANCE,
    /// 視窗程序經由 GWLP_USERDATA 讀它，所以放在固定位址。
    state: Box<RefCell<State>>,
    owner: Owner,
}

impl Pill {
    /// `owner` 是正在輸入的視窗，見 [`Owner`]。
    pub fn new(owner: Option<HWND>) -> Result<Self> {
        let instance = crate::candidate::this_module();
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: CLASS,
            ..Default::default()
        };
        // SAFETY: 結構有效；同一個類別已經註冊過時會失敗，沿用即可。
        unsafe { RegisterClassExW(&class) };
        // SAFETY: 類別剛註冊；擁有者無效時建立失敗。
        let (hwnd, owner) = Owner::create(owner, |owner| unsafe {
            CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TOPMOST
                    | WS_EX_NOACTIVATE,
                CLASS,
                w!(""),
                WS_POPUP,
                0,
                0,
                1,
                1,
                owner,
                None,
                Some(instance),
                None,
            )
        })?;
        let state = Box::new(RefCell::new(State {
            factories: Factories::new()?,
            shown: None,
            reduce_motion: false,
            notice: false,
        }));
        // SAFETY: `state` 的位址在視窗存活期間不變（Drop 先摧毀視窗）。
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, &raw const *state as isize) };
        Ok(Self {
            hwnd,
            instance,
            state,
            owner,
        })
    }

    /// 還能不能給正在 `owner` 輸入的人用；不能就要重新建立。
    pub fn belongs_to(&self, owner: Option<HWND>) -> bool {
        self.owner.is(self.hwnd, owner)
    }

    /// 以系統外觀浮出 `text`。`anchor` 是游標（有組字區時是整個組字區）的螢幕座標。
    pub fn show(&self, text: &str, anchor: Bounds) -> Result<()> {
        self.show_at(text, None, Spot::Caret(anchor))
    }

    /// 在候選窗 `window` 旁浮出一句提示，`sub` 是次要說明；不蓋住候選窗與組字區。
    pub fn show_notice(
        &self,
        text: &str,
        sub: Option<&str>,
        window: Bounds,
        composition: Bounds,
    ) -> Result<()> {
        self.show_at(
            text,
            sub,
            Spot::Window {
                window,
                composition,
            },
        )
    }

    fn show_at(&self, text: &str, sub: Option<&str>, spot: Spot) -> Result<()> {
        let (palette, text_scale) = (Palette::system(), theme::text_scale());
        let reduce_motion = !client_area_animation();
        let anchor = match spot {
            Spot::Caret(anchor) => anchor,
            Spot::Window { window, .. } => window,
        };
        let rect = RECT {
            left: anchor.left,
            top: anchor.top,
            right: anchor.right,
            bottom: anchor.bottom,
        };
        // SAFETY: 矩形有效；找不到時取最近的螢幕。
        let monitor = unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST) };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: 結構大小正確。
        unsafe { GetMonitorInfoW(monitor, &mut info).ok()? };
        let work = info.rcWork;
        let scale = theme::effective_dpi(self.hwnd, monitor) as f32 / 96.0 * text_scale;

        // 不會 panic 的借用：這裡由 COM 回呼叫到，重入時放棄這次。
        let Ok(mut state) = self.state.try_borrow_mut() else {
            return Ok(());
        };
        let canvas = render(&state.factories, text, sub, palette, scale)?;
        let (w, h) = (canvas.width, canvas.height);
        let work = Bounds {
            left: work.left,
            top: work.top,
            right: work.right,
            bottom: work.bottom,
        };
        let (x, y) = match spot {
            Spot::Caret(anchor) => place((w, h), scale, anchor, work),
            Spot::Window {
                window,
                composition,
            } => place_notice((w, h), scale, window, composition, work),
        };

        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // SAFETY: 視窗與畫布都有效；不搶焦點。
        unsafe {
            UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&POINT { x, y }),
                Some(&SIZE { cx: w, cy: h }),
                Some(canvas.dc()),
                Some(&POINT { x: 0, y: 0 }),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )?;
            SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )?;
            SetTimer(Some(self.hwnd), TIMER, TICK_MS, None);
        }
        state.shown = Some(Instant::now());
        state.reduce_motion = reduce_motion;
        state.notice = matches!(spot, Spot::Window { .. });
        Ok(())
    }

    /// 收起候選窗的提示；顯示的是中英模式時不動它。
    pub fn hide_notice(&self) {
        if self.state.try_borrow().is_ok_and(|s| s.notice) {
            self.hide();
        }
    }

    /// 馬上收起來（例如切到別的程式）。
    pub fn hide(&self) {
        hide(self.hwnd);
        if let Ok(mut state) = self.state.try_borrow_mut() {
            state.shown = None;
            state.notice = false;
        }
    }
}

impl Drop for Pill {
    fn drop(&mut self) {
        // SAFETY: 先摧毀視窗，視窗程序就不會再讀 `state`。
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            let _ = UnregisterClassW(CLASS, Some(self.instance));
        }
    }
}

/// 系統的「動畫效果」設定；關掉時視為使用者要減少動態效果。
fn client_area_animation() -> bool {
    let mut on = BOOL(1);
    // SAFETY: 輸出參數是 BOOL。
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut on).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    ok.is_err() || on.as_bool()
}

/// 膠囊（`render` 畫的、含陰影邊的大小）左上角的螢幕座標：在 `anchor` 的右上方、
/// 整顆在那一行之上，不遮字（mockup `ind-4f`）；上面沒空間時放到下方，並留在工作區內。
pub fn place(size: (i32, i32), scale: f32, anchor: Bounds, work: Bounds) -> (i32, i32) {
    let margin = (SHADOW * scale).round() as i32;
    let gap_y = (GAP_Y * scale).round() as i32;
    let (w, h) = size;
    let body_h = h - 2 * margin;
    let mut x = anchor.right + (GAP_X * scale).round() as i32 - margin;
    let mut y = anchor.top - gap_y - body_h - margin;
    if y + margin < work.top {
        y = anchor.bottom + gap_y - margin;
    }
    x = x.min(work.right - w + margin).max(work.left - margin);
    y = y.min(work.bottom - h + margin);
    (x, y)
}

/// 提示左上角的螢幕座標：左緣對齊候選窗，放在候選窗遠離組字區的那一側；那一側放不下時，
/// 放到組字區的另一側。
pub fn place_notice(
    size: (i32, i32),
    scale: f32,
    window: Bounds,
    composition: Bounds,
    work: Bounds,
) -> (i32, i32) {
    let margin = (SHADOW * scale).round() as i32;
    let gap = (NOTICE_GAP * scale).round() as i32;
    let (w, h) = size;
    let body_h = h - 2 * margin;
    let above = |b: Bounds| b.top - gap - body_h;
    let below = |b: Bounds| b.bottom + gap;
    let y = if window.top < composition.top {
        let y = above(window);
        if y >= work.top { y } else { below(composition) }
    } else {
        let y = below(window);
        if y + body_h <= work.bottom {
            y
        } else {
            above(composition)
        }
    };
    let x = window
        .left
        .min(work.right - (w - 2 * margin))
        .max(work.left);
    (x - margin, y - margin)
}

/// 畫出整顆膠囊（含陰影的邊），預乘 alpha。`sub` 是接在後面、字較小的次要說明。
pub fn render(
    factories: &Factories,
    text: &str,
    sub: Option<&str>,
    palette: Palette,
    scale: f32,
) -> Result<Canvas> {
    let line = |text: &str, size: f32| {
        let format = factories.format(
            &[w!("Microsoft JhengHei UI"), w!("Microsoft JhengHei")],
            size * scale,
            DWRITE_FONT_WEIGHT_NORMAL,
        )?;
        factories.layout(text, &format)
    };
    let layout = line(text, TEXT_SIZE)?;
    let m = canvas::metrics(&layout);
    let sub = sub.map(|sub| line(sub, SUB_SIZE)).transpose()?;
    let sub_width = sub
        .as_ref()
        .map_or(0.0, |sub| SUB_GAP * scale + canvas::metrics(sub).width);
    let text_w = m.width + sub_width;
    let margin = (SHADOW * scale).round();
    let border = palette.border * scale;
    // mockup 的 line-height 是 1：內容高度至少等於字級與實測高度（避免 200%–225% 裁切）；邊框在內距之外。
    let body_w = (text_w + 2.0 * (PAD_X * scale + border)).round();
    let body_h = (m.height.max(TEXT_SIZE * scale) + 2.0 * (PAD_Y * scale + border)).round();
    let canvas = Canvas::new(
        factories,
        (body_w + 2.0 * margin) as i32,
        (body_h + 2.0 * margin) as i32,
    )?;
    let target = canvas.target();
    let radius = body_h / 2.0;
    let body = D2D_RECT_F {
        left: margin,
        top: margin,
        right: margin + body_w,
        bottom: margin + body_h,
    };
    // mockup 的陰影濃度：淺色 .14、深色 .40。
    let peak: f32 = if palette.surface.r < 0.5 { 0.40 } else { 0.14 };
    // SAFETY: 都在 BeginDraw 與 EndDraw 之間，資源屬於這個目標。
    unsafe {
        let brush = |c: Color| target.CreateSolidColorBrush(&canvas::color(c), None);
        target.BeginDraw();
        target.Clear(Some(&canvas::color(Color::rgba(0, 0.0))));
        // 對比佈景主題不畫半透明陰影，只保留清晰的 2 DIP 系統色邊框。
        if !palette.high_contrast {
            // 模糊陰影的近似：從邊緣內縮 blur/2 到外擴 blur/2，一圈一圈疊上很淡的黑，
            // 中間疊滿時剛好是 mockup 的濃度。
            let steps = (SHADOW_BLUR * scale).round().max(1.0) as i32;
            let ring = 1.0 - (1.0 - peak).powf(1.0 / steps as f32);
            let shadow = brush(Color::rgba(0x000000, ring))?;
            let offset = SHADOW_Y * scale;
            for i in 0..steps {
                let grow = (i as f32 + 0.5) / steps as f32 * SHADOW_BLUR * scale
                    - SHADOW_BLUR * scale / 2.0;
                let r = D2D_RECT_F {
                    left: body.left - grow,
                    top: body.top - grow + offset,
                    right: body.right + grow,
                    bottom: body.bottom + grow + offset,
                };
                target.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: r,
                        radiusX: radius + grow,
                        radiusY: radius + grow,
                    },
                    &shadow,
                );
            }
        }
        let rounded = D2D1_ROUNDED_RECT {
            rect: body,
            radiusX: radius,
            radiusY: radius,
        };
        target.FillRoundedRectangle(&rounded, &brush(palette.surface)?);
        let half = border / 2.0;
        target.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: body.left + half,
                    top: body.top + half,
                    right: body.right - half,
                    bottom: body.bottom - half,
                },
                radiusX: radius - half,
                radiusY: radius - half,
            },
            &brush(palette.stroke)?,
            border,
            None,
        );
        let x = (body.left + (body_w - text_w) / 2.0).round();
        let y = (body.top + (body_h - m.height) / 2.0).round();
        target.DrawTextLayout(
            Vector2 { x, y },
            &layout,
            &brush(palette.text)?,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
        );
        if let Some(sub) = &sub {
            // 兩種字級對齊基線。
            target.DrawTextLayout(
                Vector2 {
                    x: x + m.width + SUB_GAP * scale,
                    y: y + m.baseline - canvas::metrics(sub).baseline,
                },
                sub,
                &brush(palette.text_secondary)?,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
        }
        target.EndDraw(None, None)?;
    }
    Ok(canvas)
}

fn hide(hwnd: HWND) {
    // SAFETY: 視窗是我們建立的。
    unsafe {
        let _ = KillTimer(Some(hwnd), TIMER);
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

/// 淡出曲線：先快後慢（減速）。`t` 是淡出經過的比例 0–1，回傳不透明度。
fn fade_opacity(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    (1.0 - t) * (1.0 - t)
}

fn tick(hwnd: HWND, state: &RefCell<State>) {
    let Ok(mut s) = state.try_borrow_mut() else {
        return;
    };
    let Some(shown) = s.shown else {
        hide(hwnd);
        return;
    };
    let elapsed = shown.elapsed();
    let (hold, still) = if s.notice {
        (NOTICE_HOLD, NOTICE_HOLD)
    } else {
        (HOLD, STILL)
    };
    let opacity = if s.reduce_motion {
        if elapsed < still { 1.0 } else { 0.0 }
    } else if elapsed < hold {
        1.0
    } else {
        fade_opacity((elapsed - hold).as_secs_f32() / FADE.as_secs_f32())
    };
    if opacity <= 0.0 {
        s.shown = None;
        s.notice = false;
        hide(hwnd);
        return;
    }
    if opacity < 1.0 {
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: (opacity * 255.0).round() as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // SAFETY: 只改整體透明度，沿用上次的點陣圖。
        unsafe {
            let _ = UpdateLayeredWindow(
                hwnd,
                None,
                None,
                None,
                None,
                None,
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
    }
}

extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_DPICHANGED => LRESULT(0),
        WM_TIMER if wparam.0 == TIMER => {
            // SAFETY: GWLP_USERDATA 是 `Pill::new` 放的狀態，視窗摧毀前都有效。
            unsafe {
                let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<State>;
                if let Some(state) = state.as_ref() {
                    tick(hwnd, state);
                }
            }
            LRESULT(0)
        }
        // SAFETY: 其他訊息交給預設處理。
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Bounds = Bounds {
        left: 0,
        top: 0,
        right: 1000,
        bottom: 800,
    };
    /// 膠囊本體 200 × 30，四周各留 16 給陰影。
    const SIZE: (i32, i32) = (232, 62);

    fn at(left: i32, top: i32, w: i32, h: i32) -> Bounds {
        Bounds {
            left,
            top,
            right: left + w,
            bottom: top + h,
        }
    }

    /// 膠囊本體的左上角。
    fn body(window: Bounds, composition: Bounds) -> (i32, i32) {
        let (x, y) = place_notice(SIZE, 1.0, window, composition, WORK);
        (x + 16, y + 16)
    }

    #[test]
    fn notices_sit_on_the_far_side_of_the_candidate_window() {
        let composition = at(100, 100, 120, 24);
        assert_eq!(body(at(90, 124, 600, 38), composition), (90, 170));
        // 候選窗翻到上方時，提示也放在它的上方，不蓋住組字區。
        let composition = at(100, 770, 120, 24);
        assert_eq!(body(at(90, 732, 600, 38), composition), (90, 694));
    }

    #[test]
    fn notices_never_cover_the_window_or_leave_the_screen() {
        // 候選窗下面沒有空間：放到組字區上方。
        let composition = at(100, 730, 120, 24);
        assert_eq!(body(at(90, 754, 600, 38), composition), (90, 692));
        // 候選窗上面沒有空間：放到組字區下方。
        let composition = at(100, 50, 120, 24);
        assert_eq!(body(at(90, 12, 600, 38), composition), (90, 82));
        // 靠右時往內推。
        let composition = at(900, 100, 60, 24);
        assert_eq!(body(at(890, 124, 100, 38), composition), (800, 170));
    }
}
