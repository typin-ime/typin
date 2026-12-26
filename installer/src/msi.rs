//! 用 Windows Installer 安裝程式檔。這個視窗沒有系統管理員權限：需要權限時由 Windows 自己詢問，
//! 之後仍然知道是誰在安裝，屬於使用者的那幾步才會寫到對的帳號。

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::time::Duration;

use ime_setup::{UPGRADE_CODE, VERSION};
use windows_sys::Win32::Foundation::{
    ERROR_INSTALL_ALREADY_RUNNING, ERROR_INSTALL_PACKAGE_REJECTED, ERROR_INSTALL_USEREXIT,
    ERROR_SUCCESS, ERROR_SUCCESS_REBOOT_INITIATED, ERROR_SUCCESS_REBOOT_REQUIRED,
};
use windows_sys::Win32::System::ApplicationInstallationAndServicing::{
    INSTALLLOGMODE_PROGRESS, INSTALLUILEVEL_BASIC, INSTALLUILEVEL_NONE, INSTALLUILEVEL_UACONLY,
    MsiEnumRelatedProductsW, MsiGetProductInfoW, MsiInstallProductW, MsiSetExternalUIW,
    MsiSetInternalUI,
};
use windows_sys::core::PCWSTR;

use crate::package::{Package, Stopped};
use crate::payload::Payload;

pub struct Msi {
    pub path: PathBuf,
}

impl Package for Msi {
    fn installed(&self) -> bool {
        installed_version().is_some()
    }

    fn install(&self, progress: &dyn Fn(f64), stop: &AtomicBool) -> Result<(), Stopped> {
        if installed_version().is_some_and(|theirs| is_newer(&theirs, VERSION)) {
            return Err(Stopped::Failed(
                "這台電腦已經有比較新的 Typin 注音，不用再裝一次。".into(),
            ));
        }
        let shared = Shared::default();
        let code = std::thread::scope(|scope| {
            // Windows Installer 會一直佔著呼叫它的執行緒，所以進度由這邊看。
            let installing = scope.spawn(|| run(&self.path, &shared));
            while !installing.is_finished() {
                shared.stop.store(stop.load(Relaxed), Relaxed);
                progress(f64::from(shared.permille.load(Relaxed)) / 1000.0);
                std::thread::sleep(Duration::from_millis(50));
            }
            installing.join().unwrap_or(u32::MAX)
        });
        match code {
            ERROR_SUCCESS | ERROR_SUCCESS_REBOOT_REQUIRED | ERROR_SUCCESS_REBOOT_INITIATED => {
                // MSI 已經加過；從使用者自己的工作階段再加一次，正在執行的程式馬上就看得到。
                let _ = ime_setup::user::add_to_list();
                progress(1.0);
                Ok(())
            }
            ERROR_INSTALL_USEREXIT if stop.load(Relaxed) => Err(Stopped::Cancelled),
            code => Err(Stopped::Failed(explain(code))),
        }
    }
}

/// 和安裝的執行緒共用的狀態。
#[derive(Default)]
struct Shared {
    permille: AtomicU32,
    stop: AtomicBool,
}

struct Watch<'a> {
    shared: &'a Shared,
    meter: Meter,
}

fn run(msi: &std::path::Path, shared: &Shared) -> u32 {
    let mut watch = Watch {
        shared,
        meter: Meter::default(),
    };
    let path = wide(&msi.to_string_lossy());
    // SAFETY: `watch` 活到安裝結束、handler 拿掉之後；字串都以 0 結尾。
    unsafe {
        // 不要它的畫面，只留詢問權限的那一個。
        MsiSetInternalUI(
            INSTALLUILEVEL_NONE | INSTALLUILEVEL_UACONLY,
            std::ptr::null_mut(),
        );
        MsiSetExternalUIW(
            Some(on_message),
            INSTALLLOGMODE_PROGRESS as u32,
            (&raw mut watch).cast(),
        );
        let code = MsiInstallProductW(path.as_ptr(), wide("").as_ptr());
        MsiSetExternalUIW(None, 0, std::ptr::null());
        code
    }
}

/// 回傳 `IDCANCEL` 會讓它停下來並復原。
unsafe extern "system" fn on_message(watch: *mut c_void, _: u32, message: PCWSTR) -> i32 {
    const IDOK: i32 = 1;
    const IDCANCEL: i32 = 2;
    // SAFETY: `run` 給的指標，安裝期間有效；Windows Installer 一次只呼叫一個。
    let watch = unsafe { &mut *watch.cast::<Watch>() };
    if !message.is_null() {
        // SAFETY: Windows Installer 給的是以 0 結尾的字串。
        let text = unsafe { read(message) };
        watch.meter.read(&text);
        let permille = (watch.meter.value() * 1000.0) as u32;
        watch.shared.permille.fetch_max(permille, Relaxed);
    }
    if watch.shared.stop.load(Relaxed) {
        IDCANCEL
    } else {
        IDOK
    }
}

/// 把進度訊息換成 0 到 1。訊息是「欄位: 值」，意義見
/// <https://learn.microsoft.com/windows/win32/msi/parsing-windows-installer-messages>。
#[derive(Default)]
struct Meter {
    total: i64,
    done: i64,
    /// 復原時數字往回走。
    backward: bool,
    /// 目前的動作每做一次前進多少；`None` 是它自己回報。
    step: Option<i64>,
    /// 第幾個階段。第一個是準備，很快；第二個才是真的在安裝。
    phase: u32,
}

impl Meter {
    fn read(&mut self, message: &str) {
        let mut fields = [0i64; 4];
        let mut words = message.split_whitespace();
        while let (Some(name), Some(value)) = (words.next(), words.next()) {
            let index = name.trim_end_matches(':').parse::<usize>();
            if let (Ok(index @ 1..=4), Ok(value)) = (index, value.parse()) {
                fields[index - 1] = value;
            }
        }
        match fields {
            [0, total, backward, _] => {
                *self = Self {
                    total,
                    done: if backward == 1 { total } else { 0 },
                    backward: backward == 1,
                    step: None,
                    phase: self.phase + 1,
                };
            }
            [1, step, per_action, _] => self.step = (per_action == 1).then_some(step),
            [2, moved, ..] => {
                let moved = self.step.unwrap_or(moved);
                self.done += if self.backward { -moved } else { moved };
            }
            [3, more, ..] => self.total += more,
            _ => {}
        }
    }

    fn value(&self) -> f64 {
        const PREPARING: f64 = 0.05;
        if self.total <= 0 || self.backward {
            return 0.0;
        }
        let part = (self.done as f64 / self.total as f64).clamp(0.0, 1.0);
        match self.phase {
            0 | 1 => part * PREPARING,
            _ => PREPARING + part * (1.0 - PREPARING),
        }
    }
}

fn explain(code: u32) -> String {
    match code {
        // 使用者沒有按我們的停止，那就是在 Windows 詢問權限時拒絕了。
        ERROR_INSTALL_USEREXIT => "Windows 詢問時沒有按「是」。".into(),
        ERROR_INSTALL_ALREADY_RUNNING => "另一個程式正在安裝，等它裝好再試一次。".into(),
        ERROR_INSTALL_PACKAGE_REJECTED => "這台電腦的管理員不允許安裝。".into(),
        code => format!("Windows 回報錯誤 {code}。"),
    }
}

/// 沒有 WebView2 就畫不出我們的視窗，改用 Windows Installer 自己的進度視窗，功能用預設值。
pub fn install_without_window(payload: &Payload) -> bool {
    let done = payload.unpack().is_ok() && {
        let path = wide(&payload.msi().to_string_lossy());
        // SAFETY: 字串都以 0 結尾。
        let code = unsafe {
            MsiSetInternalUI(INSTALLUILEVEL_BASIC, std::ptr::null_mut());
            MsiInstallProductW(path.as_ptr(), wide("").as_ptr())
        };
        matches!(code, ERROR_SUCCESS | ERROR_SUCCESS_REBOOT_REQUIRED)
    };
    payload.remove();
    done
}

fn installed_version() -> Option<String> {
    let mut product = [0u16; 39];
    // SAFETY: 產品代碼固定是 38 個字加上結尾的 0；版本的緩衝區長度照實給。
    unsafe {
        let upgrade_code = wide(UPGRADE_CODE);
        if MsiEnumRelatedProductsW(upgrade_code.as_ptr(), 0, 0, product.as_mut_ptr()) != 0 {
            return None;
        }
        let mut version = [0u16; 64];
        let mut len = version.len() as u32;
        let name = wide("VersionString");
        MsiGetProductInfoW(
            product.as_ptr(),
            name.as_ptr(),
            version.as_mut_ptr(),
            &mut len,
        );
        Some(read(version.as_ptr()))
    }
}

fn is_newer(theirs: &str, ours: &str) -> bool {
    let parts = |version: &str| -> Vec<u32> {
        let parts = version.split('.');
        parts.map(|part| part.parse().unwrap_or(0)).collect()
    };
    parts(theirs) > parts(ours)
}

/// # Safety
///
/// `text` 要指向以 0 結尾的字串。
unsafe fn read(text: PCWSTR) -> String {
    // SAFETY: 由呼叫者保證。
    unsafe {
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(text, len))
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_follows_the_messages() {
        let mut meter = Meter::default();
        let mut after = |message: &str| {
            meter.read(message);
            (meter.value() * 100.0).round()
        };
        assert_eq!(after("1: 0 2: 100 3: 0 4: 1"), 0.0);
        assert_eq!(after("1: 2 2: 100 3: 0 4: 0"), 5.0, "準備好了");
        assert_eq!(after("1: 0 2: 200 3: 0 4: 0"), 5.0);
        assert_eq!(after("1: 2 2: 100 3: 0 4: 0"), 53.0);
        assert_eq!(after("1: 1 2: 50 3: 1 4: 0"), 53.0);
        assert_eq!(after("1: 2 2: 0 3: 0 4: 0"), 76.0, "每個動作固定前進 50");
        assert_eq!(after("1: 0 2: 150 3: 1 4: 0"), 0.0, "復原");
        assert_eq!(after("亂寫的"), 0.0);
    }

    #[test]
    fn versions_compare_by_number() {
        assert!(is_newer("0.10.0", "0.9.0"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.0.9", "0.1.0"));
    }

    /// 真的裝、停止、更新，所以平常略過；由 `scripts/test-installer.ps1` 在 CI 執行。
    #[test]
    #[ignore = "installs the program"]
    fn the_window_installs_stops_and_updates() {
        let path = std::env::var_os("TYPIN_MSI").expect("TYPIN_MSI");
        let msi = Msi { path: path.into() };
        assert!(!msi.installed());
        let stopped = msi.install(&|_| (), &AtomicBool::new(true));
        assert_eq!(stopped, Err(Stopped::Cancelled));
        assert!(!msi.installed(), "停止之後什麼都沒留下");

        let seen = std::cell::RefCell::new(Vec::new());
        let go = AtomicBool::new(false);
        let watch = |value| seen.borrow_mut().push(value);
        assert_eq!(msi.install(&watch, &go), Ok(()));
        assert!(msi.installed());
        let seen = seen.into_inner();
        assert!(seen.is_sorted(), "{seen:?}");
        let moving = seen.iter().any(|value| (0.1..0.9).contains(value));
        assert!(moving, "看得到進度：{seen:?}");
        assert_eq!(msi.install(&|_| (), &go), Ok(()), "更新");
        assert!(msi.installed());
    }
}
