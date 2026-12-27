//! 用 Windows Installer 安裝與移除程式檔。這個視窗沒有系統管理員權限：需要權限時由 Windows 自己詢問，
//! 之後仍然知道是誰在安裝，屬於使用者的那幾步才會寫到對的帳號。

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::time::Duration;

use ime_setup::{UPGRADE_CODE, VERSION};
use tauri::WebviewWindow;
use windows_sys::Win32::Foundation::{
    ERROR_INSTALL_ALREADY_RUNNING, ERROR_INSTALL_PACKAGE_REJECTED, ERROR_INSTALL_USEREXIT,
    ERROR_SUCCESS, ERROR_SUCCESS_REBOOT_INITIATED, ERROR_SUCCESS_REBOOT_REQUIRED, HWND,
};
use windows_sys::Win32::System::ApplicationInstallationAndServicing::{
    INSTALLLEVEL_DEFAULT, INSTALLLOGMODE_PROGRESS, INSTALLSTATE_ABSENT, INSTALLUILEVEL_BASIC,
    INSTALLUILEVEL_NOCHANGE, INSTALLUILEVEL_NONE, INSTALLUILEVEL_UACONLY, MsiConfigureProductExW,
    MsiEnumRelatedProductsW, MsiGetProductInfoW, MsiInstallProductW, MsiSetExternalUIW,
    MsiSetInternalUI,
};
use windows_sys::core::PCWSTR;

use crate::package::{Package, Program, Stopped};
use crate::payload::Payload;

/// 讓 Windows 詢問權限的視窗跟著 `window` 跳到最前面。沒有說的話，它不知道是使用者正在看的
/// 視窗要問的，可能只在工作列閃，看起來像卡住了。
pub fn ask_in_front_of(window: &WebviewWindow) {
    if let Ok(window) = window.hwnd() {
        set_owner(window.0);
    }
}

/// 設定之後整個程式都有效；回傳原本的。
fn set_owner(mut window: HWND) -> HWND {
    // SAFETY: 指標在呼叫期間有效，Windows Installer 會把它換成原本的視窗。
    unsafe { MsiSetInternalUI(INSTALLUILEVEL_NOCHANGE, &mut window) };
    window
}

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
                "這台電腦已經有比較新的 Typin，不用再裝一次。".into(),
            ));
        }
        let path = wide(&self.path.to_string_lossy());
        // SAFETY: 字串都以 0 結尾。
        let code = watch(progress, stop, || unsafe {
            MsiInstallProductW(path.as_ptr(), wide("").as_ptr())
        });
        match code {
            code if succeeded(code) => {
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

/// 裝在這台電腦上的那一份。
pub struct Installed;

impl Program for Installed {
    fn remove(&self, progress: &dyn Fn(f64)) -> Result<(), Stopped> {
        let Some(product) = product_code() else {
            return Err(Stopped::Failed("這台電腦上找不到 Typin。".into()));
        };
        match watch(progress, &AtomicBool::new(false), || uninstall(&product)) {
            code if succeeded(code) => {
                progress(1.0);
                Ok(())
            }
            code => Err(Stopped::Failed(explain(code))),
        }
    }
}

fn uninstall(product: &ProductCode) -> u32 {
    // SAFETY: 字串都以 0 結尾。
    unsafe {
        MsiConfigureProductExW(
            product.as_ptr(),
            INSTALLLEVEL_DEFAULT,
            INSTALLSTATE_ABSENT,
            wide("REBOOT=ReallySuppress").as_ptr(),
        )
    }
}

fn succeeded(code: u32) -> bool {
    matches!(
        code,
        ERROR_SUCCESS | ERROR_SUCCESS_REBOOT_REQUIRED | ERROR_SUCCESS_REBOOT_INITIATED
    )
}

/// 在另一個執行緒執行 `work`，這邊一直回報進度；回傳 Windows Installer 的代碼。
fn watch(progress: &dyn Fn(f64), stop: &AtomicBool, work: impl FnOnce() -> u32 + Send) -> u32 {
    let shared = Shared::default();
    std::thread::scope(|scope| {
        // Windows Installer 會一直佔著呼叫它的執行緒，所以進度由這邊看。
        let working = scope.spawn(|| run(work, &shared));
        while !working.is_finished() {
            shared.stop.store(stop.load(Relaxed), Relaxed);
            progress(f64::from(shared.permille.load(Relaxed)) / 1000.0);
            std::thread::sleep(Duration::from_millis(50));
        }
        working.join().unwrap_or(u32::MAX)
    })
}

/// 和執行 Windows Installer 的執行緒共用的狀態。
#[derive(Default)]
struct Shared {
    permille: AtomicU32,
    stop: AtomicBool,
}

struct Watch<'a> {
    shared: &'a Shared,
    meter: Meter,
}

fn run(work: impl FnOnce() -> u32, shared: &Shared) -> u32 {
    let mut watch = Watch {
        shared,
        meter: Meter::default(),
    };
    // SAFETY: `watch` 活到 `work` 結束、handler 拿掉之後。
    unsafe {
        // 不要它的畫面，只留詢問權限的那一個；不給視窗就是維持 `ask_in_front_of` 設定的。
        MsiSetInternalUI(
            INSTALLUILEVEL_NONE | INSTALLUILEVEL_UACONLY,
            std::ptr::null_mut(),
        );
        MsiSetExternalUIW(
            Some(on_message),
            INSTALLLOGMODE_PROGRESS as u32,
            (&raw mut watch).cast(),
        );
        let code = work();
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
        ERROR_INSTALL_PACKAGE_REJECTED => "這台電腦的管理員不允許這麼做。".into(),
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
        succeeded(code)
    };
    payload.remove();
    done
}

/// 同上，移除時用。
pub fn remove_without_window() -> bool {
    product_code().is_some_and(|product| {
        // SAFETY: 沒有傳入指標指向的資料。
        unsafe { MsiSetInternalUI(INSTALLUILEVEL_BASIC, std::ptr::null_mut()) };
        succeeded(uninstall(&product))
    })
}

/// 產品代碼固定是 38 個字，加上結尾的 0。
type ProductCode = [u16; 39];

/// 裝在這台電腦上的那一份；每個版本的代碼都不同。
fn product_code() -> Option<ProductCode> {
    let mut product = [0u16; 39];
    let upgrade_code = wide(UPGRADE_CODE);
    // SAFETY: 字串以 0 結尾，緩衝區是規定的長度。
    let result =
        unsafe { MsiEnumRelatedProductsW(upgrade_code.as_ptr(), 0, 0, product.as_mut_ptr()) };
    (result == ERROR_SUCCESS).then_some(product)
}

fn installed_version() -> Option<String> {
    let product = product_code()?;
    let mut version = [0u16; 64];
    let mut len = version.len() as u32;
    let name = wide("VersionString");
    // SAFETY: 字串以 0 結尾；版本的緩衝區長度照實給。
    unsafe {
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
    fn the_question_keeps_its_owner_until_windows_asks() {
        let window = 0x1234 as HWND;
        set_owner(window);
        let mut seen = std::ptr::null_mut();
        run(
            || {
                seen = set_owner(window);
                0
            },
            &Shared::default(),
        );
        set_owner(std::ptr::null_mut());
        assert_eq!(seen, window);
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

    /// 真的移除，所以平常略過；由 `scripts/test-installer.ps1` 在 CI 執行。
    #[test]
    #[ignore = "removes the program"]
    fn the_window_removes() {
        assert!(std::env::var_os("CI").is_some(), "只能在 CI 執行");
        assert!(product_code().is_some());
        let seen = std::cell::RefCell::new(Vec::new());
        assert_eq!(
            Installed.remove(&|value| seen.borrow_mut().push(value)),
            Ok(())
        );
        assert!(product_code().is_none());
        let seen = seen.into_inner();
        assert!(seen.is_sorted(), "{seen:?}");
        assert!(Installed.remove(&|_| ()).is_err(), "已經沒有了");
    }
}
