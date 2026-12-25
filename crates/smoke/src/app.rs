//! 各宿主共用：找安裝路徑、暫存資料夾、一定會收掉的程序。

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::WindowsAndMessaging::{IsWindow, PostMessageW, WM_CLOSE};
use windows_core::{HSTRING, PCWSTR};

use crate::driver::wait_until;
use crate::host::{find_window, title};

/// 從「應用程式路徑」登錄找安裝位置；沒有安裝就是錯誤。第一級宿主缺一個就不能發布。
pub fn installed(exe: &str) -> Result<PathBuf, String> {
    let key = HSTRING::from(format!(
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{exe}"
    ));
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        let mut buf = [0u16; 1024];
        let mut bytes = size_of_val(&buf) as u32;
        // SAFETY: 緩衝區有效，大小以位元組計；字串以 NUL 結尾。
        let status = unsafe {
            RegGetValueW(
                root,
                &key,
                PCWSTR::null(),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        if status.is_ok() {
            let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
            let path = PathBuf::from(String::from_utf16_lossy(&buf[..len]).trim_matches('"'));
            if path.exists() {
                return Ok(path);
            }
        }
    }
    Err(format!("沒有安裝 {exe}"))
}

pub fn is_running(exe: &str) -> Result<bool, String> {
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

/// 這個程序是不是以系統管理員身分執行。
pub fn is_elevated() -> Result<bool, String> {
    let mut token = HANDLE::default();
    let mut elevation = TOKEN_ELEVATION::default();
    let mut size = 0;
    // SAFETY: 緩衝區有效、大小正確；權杖用完就關。
    unsafe {
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
            .map_err(|e| e.to_string())?;
        let read = GetTokenInformation(
            token,
            TokenElevation,
            Some((&raw mut elevation).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        );
        let _ = CloseHandle(token);
        read.map_err(|e| e.to_string())?;
    }
    Ok(elevation.TokenIsElevated != 0)
}

pub fn exists(window: HWND) -> bool {
    // SAFETY: 只查詢。
    unsafe { IsWindow(Some(window)) }.as_bool()
}

/// 像按 X 一樣關掉視窗，等它消失。
pub fn close_window(window: HWND) -> Result<(), String> {
    // SAFETY: 只送關閉訊息。
    unsafe {
        let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
    if wait_until(Duration::from_secs(5), || !exists(window)) {
        Ok(())
    } else {
        Err("視窗關不掉".into())
    }
}

/// 這次測試自己的暫存資料夾（設定檔、文件），用完刪掉。
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(name: &str) -> Result<Self, String> {
        let dir = std::env::temp_dir().join(format!("{}-{name}", marker()));
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(Self(dir))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// 寫一個檔案（需要的資料夾一起建），回傳它的路徑。
    pub fn write(&self, name: &str, content: &str) -> Result<PathBuf, String> {
        let path = self.0.join(name);
        path.parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&path, content))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // 程式剛結束時檔案可能還鎖著。
        wait_until(Duration::from_secs(5), || {
            std::fs::remove_dir_all(&self.0).is_ok() || !self.0.exists()
        });
    }
}

/// 出現在測試視窗標題裡的字，用來認出自己開的視窗。
pub fn marker() -> String {
    format!("bc-smoke-{}", std::process::id())
}

/// 用自己的暫存設定檔開的程式：和使用者正開著的同一個程式互不相干。
pub struct App {
    pub window: HWND,
    child: Child,
    _dir: TempDir,
}

impl App {
    /// 啟動並等標題含 [`marker`] 的視窗出現。
    pub fn start(mut command: Command, dir: TempDir) -> Result<Self, String> {
        let mut child = command
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("開不起來：{e}"))?;
        let mut window = None;
        wait_until(Duration::from_secs(30), || {
            window = find_window(|w| title(w).contains(&marker()));
            window.is_some()
        });
        let Some(window) = window else {
            let _ = child.kill();
            return Err("沒有開出測試用的視窗".into());
        };
        Ok(Self {
            window,
            child,
            _dir: dir,
        })
    }

    pub fn close(mut self) -> Result<(), String> {
        close_window(self.window)?;
        wait_until(Duration::from_secs(10), || {
            matches!(self.child.try_wait(), Ok(Some(_)))
        });
        Ok(())
    }
}

impl Drop for App {
    fn drop(&mut self) {
        // 正常關閉時都已經結束了。視窗不一定屬於啟動的那個程序（Windows Terminal）。
        if exists(self.window) {
            let _ = close_window(self.window);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
