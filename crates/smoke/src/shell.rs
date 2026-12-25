//! Windows 內建的 UWP 與 WinUI 介面：開始選單的搜尋、設定的搜尋方塊。都只在搜尋方塊裡打字，
//! 不執行搜尋結果，關掉之前清空。

use std::process::Command;
use std::time::Duration;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_LWIN};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

use crate::app::close_window;
use crate::driver::{delete_all, wait_until};
use crate::host::{Host, Probe, Traits, Uia, class, find_window, is_foreground, process_of, title};
use crate::input::{press, settle};

/// 搜尋方塊的 AutomationId，不隨語言改變。
const START_BOX: &str = "SearchTextBox";
const SETTINGS_BOX: &str = "CommandSearchTextBox";

struct SearchBox {
    window: HWND,
    id: &'static str,
    uia: Uia,
}

pub fn check_start() -> Result<(), String> {
    Ok(())
}

pub fn open_start() -> Result<Box<dyn Host>, String> {
    let uia = Uia::new()?;
    press(VK_LWIN);
    // 開始選單一打開，焦點就在搜尋方塊上。
    // SAFETY: 只查詢。
    let foreground = || unsafe { GetForegroundWindow() };
    // 別的程式也可能有同名的欄位，所以視窗要是系統的，欄位要屬於它。
    let opened = wait_until(Duration::from_secs(5), || {
        let window = foreground();
        class(window) == "Windows.UI.Core.CoreWindow"
            && uia.focused_id() == START_BOX
            && uia.focused_process() == process_of(window)
    });
    if !opened {
        return Err("開始選單沒有打開".into());
    }
    let window = foreground();
    Ok(Box::new(SearchBox {
        window,
        id: START_BOX,
        uia,
    }))
}

fn settings_window() -> Option<HWND> {
    find_window(|w| {
        class(w) == "ApplicationFrameWindow" && matches!(title(w).as_str(), "設定" | "Settings")
    })
}

pub fn check_settings() -> Result<(), String> {
    if settings_window().is_some() {
        return Err("Windows 設定正開著，請先關掉。".into());
    }
    Ok(())
}

pub fn open_settings() -> Result<Box<dyn Host>, String> {
    let uia = Uia::new()?;
    Command::new("explorer.exe")
        .arg("ms-settings:about")
        .spawn()
        .map_err(|e| format!("開不了設定：{e}"))?;
    let mut window = None;
    let ready = wait_until(Duration::from_secs(15), || {
        window = settings_window();
        window.is_some_and(|w| uia.focus(w, SETTINGS_BOX).is_ok())
    });
    match window {
        Some(window) if ready => Ok(Box::new(SearchBox {
            window,
            id: SETTINGS_BOX,
            uia,
        })),
        Some(window) => {
            let _ = close_window(window);
            Err("設定裡找不到搜尋方塊".into())
        }
        None => Err("設定沒有打開".into()),
    }
}

impl Host for SearchBox {
    fn window(&self) -> HWND {
        self.window
    }

    fn process(&self) -> u32 {
        // 設定的視窗屬於 ApplicationFrameHost，輸入法在真正有欄位的程序裡。
        self.uia.focused_process()
    }

    fn traits(&self) -> Traits {
        Traits {
            // Esc 會清空搜尋或關掉開始選單；開始選單的 ↓ 還會把焦點移到搜尋結果。
            probe: if self.id == START_BOX {
                Probe::Nothing
            } else {
                Probe::Down
            },
            ..Traits::default()
        }
    }

    fn is_ready(&self) -> bool {
        is_foreground(self.window) && self.uia.focused_id() == self.id
    }

    fn text(&self) -> Result<String, String> {
        self.uia.focused_text()
    }

    fn clear(&self) -> Result<(), String> {
        if self.id == SETTINGS_BOX {
            self.uia.focus(self.window, self.id)?;
        }
        delete_all(|| self.is_ready())
    }

    fn close(self: Box<Self>) -> Result<(), String> {
        if self.id == SETTINGS_BOX {
            return close_window(self.window);
        }
        for _ in 0..3 {
            if !is_foreground(self.window) {
                break;
            }
            press(VK_ESCAPE);
            settle(Duration::from_millis(300));
        }
        if is_foreground(self.window) {
            return Err("開始選單關不掉".into());
        }
        Ok(())
    }
}
