//! 找出並結束從某個資料夾啟動的程式。

use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
};

/// 等一個程式結束的上限。
const WAIT_MS: u32 = 5000;

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: 只包有效而且歸我們的 handle。
        unsafe { CloseHandle(self.0) };
    }
}

/// 移除的視窗也在安裝資料夾裡，但移除就是它叫的，要留著說結果。它的檔案還開著，
/// Windows Installer 會先移到別的地方，重新開機時刪掉。
const UNINSTALLER: &str = "ime-uninstaller.exe";

/// 只比對路徑：開發用的同名程式在別的資料夾，不能一起關掉。
pub fn stop_in(folder: &Path) {
    for id in process_ids() {
        // SAFETY: 參數都是一般的值；失敗時回傳 null。
        let process = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE,
                0,
                id,
            )
        };
        if process.is_null() {
            continue;
        }
        let process = Handle(process);
        if image_path(&process).is_some_and(|path| should_stop(&path, folder)) {
            // SAFETY: handle 有這兩個動作要的權限。
            unsafe {
                TerminateProcess(process.0, 0);
                WaitForSingleObject(process.0, WAIT_MS);
            }
        }
    }
}

/// 是不是直接放在 `folder` 裡、該停下來的程式。
fn should_stop(path: &Path, folder: &Path) -> bool {
    // MSI 給的資料夾結尾有 `\`；重新組過就沒有了。
    let folder: PathBuf = folder.components().collect();
    let is_uninstaller = path
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(UNINSTALLER));
    !is_uninstaller
        && path
            .parent()
            .is_some_and(|parent| parent.as_os_str().eq_ignore_ascii_case(&folder))
}

fn process_ids() -> Vec<u32> {
    let mut ids = Vec::new();
    // SAFETY: `entry` 依規定填好大小；snapshot 用完就關。
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return ids;
        }
        let snapshot = Handle(snapshot);
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snapshot.0, &mut entry);
        while more != 0 {
            ids.push(entry.th32ProcessID);
            more = Process32NextW(snapshot.0, &mut entry);
        }
    }
    ids
}

fn image_path(process: &Handle) -> Option<PathBuf> {
    let mut buffer = vec![0u16; 32768];
    let mut len = buffer.len() as u32;
    // SAFETY: `len` 是緩衝區的長度。
    let ok = unsafe { QueryFullProcessImageNameW(process.0, 0, buffer.as_mut_ptr(), &mut len) };
    (ok != 0).then(|| String::from_utf16_lossy(&buffer[..len as usize]).into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn only_programs_directly_in_the_folder_match() {
        let folder = Path::new(r"C:\Program Files\Typin\");
        let is = |path: &str| should_stop(Path::new(path), folder);
        assert!(is(r"C:\Program Files\Typin\ime-engine.exe"));
        assert!(is(r"c:\program files\TYPIN\ime-engine.exe"));
        assert!(!is(r"C:\Program Files\Typin2\ime-engine.exe"));
        assert!(!is(r"C:\dev\typin\ime-engine.exe"));
        assert!(!is(r"C:\Program Files\Typin\IME-Uninstaller.exe"));
    }

    #[test]
    fn a_program_in_the_folder_is_stopped_and_others_are_not() {
        let root = std::env::temp_dir().join(format!("typin-stop-{}", std::process::id()));
        let ping = Path::new(&std::env::var_os("SystemRoot").unwrap()).join("System32/ping.exe");
        let start = |folder: &str| {
            let folder = root.join(folder);
            std::fs::create_dir_all(&folder).unwrap();
            let exe = folder.join("ime-engine.exe");
            std::fs::copy(&ping, &exe).unwrap();
            let mut command = Command::new(exe);
            command.args(["-n", "30", "127.0.0.1"]);
            command.stdout(std::process::Stdio::null()).spawn().unwrap()
        };
        let (mut installed, mut other) = (start("installed"), start("other"));
        stop_in(&root.join("installed"));
        let others_run = other.try_wait().unwrap().is_none();
        let _ = other.kill();
        let _ = other.wait();
        assert!(installed.try_wait().unwrap().is_some());
        assert!(others_run);
        std::fs::remove_dir_all(root).unwrap();
    }
}
