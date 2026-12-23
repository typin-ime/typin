//! 記事本。Windows 11 的記事本是單一程序、有分頁，還會還原上次沒存的分頁，所以：
//!
//! - 使用者正開著記事本時不測：那個程序載著舊的輸入法 DLL，也可能有使用者的文件。
//! - 開一個檔名獨一無二的暫存檔，每個鍵之前都確認視窗標題是那個檔，不會打進別的分頁。
//! - 結束時先存檔再關分頁，不會跳出「要儲存嗎」，還原出來的分頁也原封不動。

use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::UI::Accessibility::{UIA_DocumentControlTypeId, UIA_EditControlTypeId};
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_DELETE};
use windows::Win32::UI::WindowsAndMessaging::{IsWindow, PostMessageW, WM_CLOSE};

use crate::driver::wait_until;
use crate::host::{Host, Uia, find_window, is_foreground, title};
use crate::input::{press, press_ctrl, settle};

const EXE: &str = "notepad.exe";

struct Notepad {
    window: HWND,
    file: PathBuf,
    /// 檔名（不含副檔名），出現在視窗標題裡。
    stem: String,
    uia: Uia,
}

pub fn check() -> Result<(), String> {
    if is_running(EXE)? {
        return Err(
            "記事本正開著：它載著舊的輸入法，也可能有你的文件。請先關掉所有記事本視窗。".into(),
        );
    }
    Ok(())
}

pub fn open() -> Result<Box<dyn Host>, String> {
    let stem = format!("bc-smoke-{}", std::process::id());
    let file = std::env::temp_dir().join(format!("{stem}.txt"));
    std::fs::write(&file, "").map_err(|e| format!("{}: {e}", file.display()))?;
    let uia = Uia::new()?;
    Command::new(EXE)
        .arg(&file)
        .spawn()
        .map_err(|e| format!("開不了記事本：{e}"))?;
    let mut window = None;
    wait_until(Duration::from_secs(15), || {
        window = find_window(|w| title(w).contains(&stem));
        window.is_some()
    });
    let window = window.ok_or("記事本沒有開出測試檔的視窗")?;
    Ok(Box::new(Notepad {
        window,
        file,
        stem,
        uia,
    }))
}

impl Notepad {
    fn shortcut(&self, key: char) -> Result<(), String> {
        if !self.is_ready() {
            return Err("記事本失去前景".into());
        }
        press_ctrl(VIRTUAL_KEY(key as u16));
        settle(Duration::from_millis(100));
        Ok(())
    }

    /// 測試檔的分頁還在最前面。
    fn shows_file(&self) -> bool {
        title(self.window).contains(&self.stem)
    }

    fn save_and_close_tab(&self) -> Result<(), String> {
        self.shortcut('S')?;
        // 沒存的檔案標題前面有星號。
        if !wait_until(Duration::from_secs(3), || !title(self.window).contains('*')) {
            return Err("測試檔存不了".into());
        }
        self.shortcut('W')?;
        if !wait_until(Duration::from_secs(3), || !self.shows_file()) {
            return Err("測試檔的分頁關不掉".into());
        }
        Ok(())
    }
}

impl Host for Notepad {
    fn window(&self) -> HWND {
        self.window
    }

    fn is_ready(&self) -> bool {
        is_foreground(self.window) && self.shows_file()
    }

    fn text(&self) -> Result<String, String> {
        self.uia.text(
            self.window,
            &[UIA_DocumentControlTypeId, UIA_EditControlTypeId],
        )
    }

    fn clear(&self) -> Result<(), String> {
        self.shortcut('A')?;
        if !self.is_ready() {
            return Err("記事本失去前景".into());
        }
        press(VK_DELETE);
        Ok(())
    }

    fn close(self: Box<Self>) -> Result<(), String> {
        let closed = self.save_and_close_tab();
        // 只有我們的分頁時，關分頁就關了視窗；還有還原出來的分頁時，像按 X 一樣關掉，
        // 記事本會自己記住它們。分頁關不掉時留著視窗，讓人看得到狀況。
        if closed.is_ok() {
            wait_until(Duration::from_secs(1), || !exists(self.window));
            if exists(self.window) {
                // SAFETY: 只送關閉訊息。
                unsafe {
                    let _ = PostMessageW(Some(self.window), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            // 視窗關了之後程序還會留幾秒；等它結束，馬上重跑才不會被 check 擋下。
            if !wait_until(Duration::from_secs(10), || is_running(EXE) == Ok(false)) {
                println!("  （記事本還沒結束，重跑前請先關掉它）");
            }
            let _ = std::fs::remove_file(&self.file);
        }
        closed
    }
}

fn exists(window: HWND) -> bool {
    // SAFETY: 只查詢。
    unsafe { IsWindow(Some(window)) }.as_bool()
}

fn is_running(exe: &str) -> Result<bool, String> {
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: 快照在這個函式裡關閉；結構大小正確。
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)
            .map_err(|e| format!("列不出執行中的程式：{e}"))?;
        let mut found = false;
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more && !found {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
            found = String::from_utf16_lossy(&entry.szExeFile[..len]).eq_ignore_ascii_case(exe);
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
        Ok(found)
    }
}
