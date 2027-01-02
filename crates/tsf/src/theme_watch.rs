//! 切換 Windows 深淺色時請工作列重畫指示器。圖示的顏色是畫的當下決定的，工作列不會自己來要新的，
//! 舊顏色的字留在新底色上就幾乎看不見。
//!
//! 通知是送給每個頂層視窗的廣播（message-only 視窗收不到），所以留一個永遠不顯示的視窗。

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetWindowLongPtrW, PostMessageW,
    RegisterClassExW, SetWindowLongPtrW, UnregisterClassW, WM_APP, WM_SETTINGCHANGE, WNDCLASSEXW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows_core::{ComObject, PCWSTR, Result, w};

use crate::indicator::{Indicator, taskbar_dark};

const CLASS: PCWSTR = w!("TypinThemeWatch");
const COLOR_CHANGE: PCWSTR = w!("ImmersiveColorSet");
const THEME_CHANGED: u32 = WM_APP;

pub struct ThemeWatch {
    hwnd: HWND,
    instance: HINSTANCE,
    /// 視窗程序經由 GWLP_USERDATA 讀它，所以放在固定位址。
    _indicator: Box<ComObject<Indicator>>,
}

impl ThemeWatch {
    pub fn new(indicator: ComObject<Indicator>) -> Result<Self> {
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
        // SAFETY: 類別剛註冊；沒有父視窗，也不顯示。
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                CLASS,
                w!(""),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            )?
        };
        let indicator = Box::new(indicator);
        // SAFETY: 位址在視窗存活期間不變（Drop 先摧毀視窗）。
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, &raw const *indicator as isize) };
        Ok(Self {
            hwnd,
            instance,
            _indicator: indicator,
        })
    }
}

impl Drop for ThemeWatch {
    fn drop(&mut self) {
        // SAFETY: 先摧毀視窗，視窗程序就不會再讀指示器。還有別的視窗在用類別時取消註冊會失敗，無妨。
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            let _ = UnregisterClassW(CLASS, Some(self.instance));
        }
    }
}

/// `WM_SETTINGCHANGE` 的 `lparam` 是不是深淺色或強調色變動。
fn is_color_change(lparam: LPARAM) -> bool {
    let name = PCWSTR(lparam.0 as *const u16);
    // SAFETY: 這個訊息的 lparam 是空的，或是以零結尾的字串。
    !name.is_null() && unsafe { name.as_wide() == COLOR_CHANGE.as_wide() }
}

extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        // 廣播是別的程式同步送來的，這時往外呼叫 COM 會被拒絕；排到之後再做。
        WM_SETTINGCHANGE if is_color_change(lparam) => {
            // SAFETY: 送給自己的視窗。
            let _ = unsafe { PostMessageW(Some(hwnd), THEME_CHANGED, WPARAM(0), LPARAM(0)) };
        }
        THEME_CHANGED => {
            // SAFETY: 指標來自 `new`，視窗存活期間有效；先複製一份，通知途中被停用也不會懸空。
            let indicator = unsafe {
                (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const ComObject<Indicator>).as_ref()
            }
            .cloned();
            if let Some(indicator) = indicator {
                indicator.taskbar_changed(taskbar_dark());
            }
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: 照原樣轉交。
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

    use windows::Win32::UI::TextServices::{
        ITfLangBarItemButton, ITfLangBarItemSink, ITfLangBarItemSink_Impl, ITfSource, TF_LBI_ICON,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        DestroyIcon, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, SendMessageW,
    };
    use windows_core::{GUID, Interface, implement};

    use ime_options::taskbar_icon::Icons;

    use super::*;
    use crate::indicator::Look;

    #[implement(ITfLangBarItemSink)]
    struct CountIconUpdates(Arc<AtomicU32>);

    impl ITfLangBarItemSink_Impl for CountIconUpdates_Impl {
        fn OnUpdate(&self, flags: u32) -> Result<()> {
            if flags & TF_LBI_ICON != 0 {
                self.0.fetch_add(1, Relaxed);
            }
            Ok(())
        }
    }

    fn broadcast(watch: &ThemeWatch, name: PCWSTR) {
        // SAFETY: 視窗屬於這條執行緒；字串以零結尾。
        unsafe {
            SendMessageW(
                watch.hwnd,
                WM_SETTINGCHANGE,
                None,
                Some(LPARAM(name.0 as isize)),
            );
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, Some(watch.hwnd), 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
        }
    }

    #[test]
    fn repaints_only_when_the_icon_has_the_wrong_colour() {
        let updates = Arc::new(AtomicU32::new(0));
        let indicator = ComObject::new(Indicator::new(
            GUID::zeroed(),
            Look::default(),
            Icons::default(),
        ));
        let item: ITfLangBarItemButton = indicator.to_interface();
        let sink: ITfLangBarItemSink = CountIconUpdates(updates.clone()).into();
        // SAFETY: 介面指標有效；圖示用完就刪。
        unsafe {
            let source: ITfSource = item.cast().unwrap();
            source.AdviseSink(&ITfLangBarItemSink::IID, &sink).unwrap();
            DestroyIcon(item.GetIcon().unwrap()).unwrap();
        }
        let watch = ThemeWatch::new(indicator.clone()).unwrap();

        broadcast(&watch, COLOR_CHANGE);
        assert_eq!(
            updates.load(Relaxed),
            0,
            "the icon already matches the taskbar"
        );

        indicator.pretend_drawn_for(!taskbar_dark());
        broadcast(&watch, w!("intl"));
        broadcast(&watch, PCWSTR::null());
        assert_eq!(updates.load(Relaxed), 0, "other settings do not matter");
        broadcast(&watch, COLOR_CHANGE);
        assert_eq!(updates.load(Relaxed), 1);
    }
}
