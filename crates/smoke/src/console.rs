//! Windows Terminal：在新視窗裡跑我們自己的主控台程式（`ime-smoke console-host`）。它自己處理每個
//! 按鍵，所以 Esc、方向鍵不會被殼層拿去用，也不會執行打進去的文字。
//!
//! 文字從 UI Automation 讀終端機的畫面。

use std::io::Write;
use std::process::Command;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Console::{
    CONSOLE_MODE, GetStdHandle, INPUT_RECORD, KEY_EVENT, LEFT_CTRL_PRESSED, RIGHT_CTRL_PRESSED,
    ReadConsoleInputW, STD_INPUT_HANDLE, SetConsoleMode, SetConsoleOutputCP, SetConsoleTitleW,
};
use windows::Win32::UI::Accessibility::UIA_ClassNamePropertyId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VIRTUAL_KEY, VK_A, VK_BACK, VK_DELETE, VK_END, VK_HOME, VK_LEFT, VK_RIGHT,
};
use windows_core::HSTRING;

use crate::app::{App, TempDir, installed, is_running, marker};
use crate::driver::delete_all;
use crate::host::{Host, Traits, Uia, is_foreground, title};

/// 主控台程式的子命令；後面接視窗標題要用的標記。
pub const COMMAND: &str = "console-host";
/// 寫在文字前面，從畫面上找得到那一行。
const PROMPT: &str = "smoke>";

pub fn check() -> Result<(), String> {
    installed("wt.exe")?;
    if is_running("WindowsTerminal.exe")? {
        return Err("Windows Terminal 正開著：它載著舊的輸入法。請先關掉所有終端機視窗。".into());
    }
    Ok(())
}

pub fn open() -> Result<Box<dyn Host>, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut command = Command::new(installed("wt.exe")?);
    command
        .args(["-w", "new"])
        .arg(exe)
        .args([COMMAND, &marker()]);
    Ok(Box::new(Terminal {
        app: App::start(command, TempDir::new("console")?)?,
        uia: Uia::new()?,
    }))
}

struct Terminal {
    app: App,
    uia: Uia,
}

impl Host for Terminal {
    fn window(&self) -> HWND {
        self.app.window
    }

    fn traits(&self) -> Traits {
        Traits {
            // 終端機把組字區畫在畫面上，但沒有放進 UI Automation 的文字。
            shows_composition: false,
            // 也不把畫面上的字給輸入法看，沒有東西可以轉。
            reconverts: false,
            ..Traits::default()
        }
    }

    fn is_ready(&self) -> bool {
        is_foreground(self.app.window) && title(self.app.window).contains(&marker())
    }

    fn text(&self) -> Result<String, String> {
        let screen = self
            .uia
            .text_of(self.app.window, UIA_ClassNamePropertyId, "TermControl")
            .ok_or("讀不到終端機的畫面")?;
        typed(&screen).ok_or_else(|| format!("畫面上找不到輸入的那一行：{screen:?}"))
    }

    fn clear(&self) -> Result<(), String> {
        delete_all(|| self.is_ready())
    }

    fn close(self: Box<Self>) -> Result<(), String> {
        self.app.close()
    }
}

/// 畫面上打在提示後面的文字。
fn typed(screen: &str) -> Option<String> {
    let line = screen.lines().find_map(|l| l.strip_prefix(PROMPT))?;
    Some(line.trim_end().to_owned())
}

/// 主控台程式的本體：收按鍵、畫出目前的文字，直到視窗關掉。
pub fn serve(marker: &str) -> Result<(), String> {
    // SAFETY: 只設定自己的主控台。
    let input = unsafe {
        let input = GetStdHandle(STD_INPUT_HANDLE).map_err(|e| e.to_string())?;
        // 不要整行編輯、回顯與 Ctrl+C。
        SetConsoleMode(input, CONSOLE_MODE(0)).map_err(|e| e.to_string())?;
        SetConsoleOutputCP(65001).map_err(|e| e.to_string())?;
        input
    };
    let mut line = Line::default();
    loop {
        // SAFETY: 字串以 NUL 結尾。
        unsafe { SetConsoleTitleW(&HSTRING::from(marker)) }.map_err(|e| e.to_string())?;
        // 重畫整行，再把游標移回插入點：先印插入點之前的字並記住位置。
        let (before, after) = line.units.split_at(line.caret);
        print!(
            "\r\x1b[2K{PROMPT}{}\x1b7{}\x1b8",
            String::from_utf16_lossy(before),
            String::from_utf16_lossy(after)
        );
        std::io::stdout().flush().map_err(|e| e.to_string())?;
        let mut records = [INPUT_RECORD::default(); 64];
        let mut read = 0;
        // SAFETY: 緩衝區有效；事件種類決定讀哪個欄位。
        unsafe {
            ReadConsoleInputW(input, &mut records, &mut read).map_err(|e| e.to_string())?;
            for record in &records[..read as usize] {
                if u32::from(record.EventType) != KEY_EVENT {
                    continue;
                }
                let key = record.Event.KeyEvent;
                if key.bKeyDown.as_bool() {
                    let ctrl =
                        key.dwControlKeyState & (LEFT_CTRL_PRESSED | RIGHT_CTRL_PRESSED) != 0;
                    line.key(
                        VIRTUAL_KEY(key.wVirtualKeyCode),
                        key.uChar.UnicodeChar,
                        ctrl,
                    );
                }
            }
        }
    }
}

/// 一行可以編輯的文字，以 UTF-16 單位計。
#[derive(Default)]
struct Line {
    units: Vec<u16>,
    caret: usize,
    all_selected: bool,
}

impl Line {
    fn key(&mut self, key: VIRTUAL_KEY, unit: u16, ctrl: bool) {
        let all = std::mem::take(&mut self.all_selected);
        match key {
            VK_A if ctrl => self.all_selected = true,
            VK_BACK | VK_DELETE if all => *self = Self::default(),
            VK_BACK if self.caret > 0 => {
                self.caret -= 1;
                self.units.remove(self.caret);
            }
            VK_DELETE if self.caret < self.units.len() => {
                self.units.remove(self.caret);
            }
            VK_LEFT => self.caret = self.caret.saturating_sub(1),
            VK_RIGHT => self.caret = (self.caret + 1).min(self.units.len()),
            VK_HOME => self.caret = 0,
            VK_END => self.caret = self.units.len(),
            _ if unit >= 0x20 && unit != 0x7F => {
                if all {
                    *self = Self::default();
                }
                self.units.insert(self.caret, unit);
                self.caret += 1;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_typed_text_on_the_screen() {
        assert_eq!(
            typed("smoke>你好 你好   \r\n\r\n").as_deref(),
            Some("你好 你好")
        );
        assert_eq!(typed("smoke>").as_deref(), Some(""));
        assert_eq!(typed("載入中"), None);
    }

    #[test]
    fn edits_the_line() {
        let mut line = Line::default();
        for unit in "你好嗎".encode_utf16() {
            line.key(VIRTUAL_KEY(0), unit, false);
        }
        line.key(VK_LEFT, 0, false);
        line.key(VK_BACK, 8, false);
        assert_eq!(String::from_utf16_lossy(&line.units), "你嗎");
        line.key(VK_A, 1, true);
        line.key(VK_DELETE, 0, false);
        assert!(line.units.is_empty() && line.caret == 0);
    }
}
