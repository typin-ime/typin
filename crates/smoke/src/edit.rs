//! 傳統的 `EDIT` 控制項：不支援 TSF 的宿主代表（很多老程式與系統對話框都用它）。
//!
//! 視窗由另一個 `ime-smoke edit-host` 程序開，輸入法才會像在別人的程式裡一樣被載入。文字透過
//! 視窗標題交回來：組字中的文字不一定在 `EDIT` 裡，只有開視窗的那條執行緒問得到。

use std::ops::Range;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering};
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::Ime::{
    GCS_COMPSTR, ImmGetCompositionStringW, ImmGetContext, ImmReleaseContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, ES_PASSWORD, GetMessageW, MSG, PostMessageW,
    PostQuitMessage, RegisterClassW, SMTO_ABORTIFHUNG, SW_SHOW, SendMessageTimeoutW, SendMessageW,
    SetWindowTextW, ShowWindow, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE,
    WM_DESTROY, WM_SETFOCUS, WNDCLASSW, WS_BORDER, WS_CHILD, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};
use windows_core::{HSTRING, w};

use crate::app::is_elevated;
use crate::driver::wait_until;
use crate::host::{Host, Traits, find_window, is_foreground, process_of, title};

/// 開這個視窗的子命令。
pub const COMMAND: &str = "edit-host";
/// 要視窗把目前的文字寫到標題上。
const PUBLISH: u32 = WM_APP + 1;
/// 要視窗清空欄位。
const CLEAR: u32 = WM_APP + 2;
/// 要視窗把焦點移到密碼欄位（WPARAM 是 1）或文字欄位（0）。
const FOCUS: u32 = WM_APP + 3;
const EM_GETSEL: u32 = 0xB0;

struct Edit {
    window: HWND,
    process: Process,
}

/// 一定會收掉的視窗程序。
struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// 提權的版本：引擎與 `ime-smoke` 要是一般權限，才測得到跨權限連線。
pub fn check_elevated() -> Result<(), String> {
    if is_elevated()? {
        return Err("要用一般權限的視窗執行，admin 宿主會自己跳 UAC。".into());
    }
    Ok(())
}

pub fn check() -> Result<(), String> {
    Ok(())
}

pub fn open() -> Result<Box<dyn Host>, String> {
    let process = std::env::current_exe()
        .and_then(|exe| Command::new(exe).arg(COMMAND).spawn())
        .map(Process)
        .map_err(|e| format!("開不了 EDIT 視窗：{e}"))?;
    let mut window = None;
    wait_until(Duration::from_secs(5), || {
        window = find_window(|w| process_of(w) == process.0.id());
        window.is_some()
    });
    let window = window.ok_or("EDIT 視窗沒有出現")?;
    Ok(Box::new(Edit { window, process }))
}

impl Edit {
    fn ask(&self, message: u32, argument: usize) -> Result<(), String> {
        // SAFETY: 只送訊息給自己開的視窗。
        let answered = unsafe {
            SendMessageTimeoutW(
                self.window,
                message,
                WPARAM(argument),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                2000,
                None,
            )
        };
        if answered.0 == 0 {
            return Err("EDIT 視窗沒有回應".into());
        }
        Ok(())
    }
}

impl Host for Edit {
    fn window(&self) -> HWND {
        self.window
    }

    /// 視窗裡只有這個欄位，在前景時焦點就在它上面。
    fn is_ready(&self) -> bool {
        is_foreground(self.window)
    }

    fn text(&self) -> Result<String, String> {
        self.ask(PUBLISH, 0)?;
        Ok(title(self.window))
    }

    fn clear(&self) -> Result<(), String> {
        self.ask(CLEAR, 0)
    }

    fn traits(&self) -> Traits {
        Traits {
            password: true,
            ..Traits::default()
        }
    }

    fn focus_password(&self, on: bool) -> Result<(), String> {
        self.ask(FOCUS, on.into())
    }

    fn close(mut self: Box<Self>) -> Result<(), String> {
        // SAFETY: 只送關閉訊息給自己開的視窗。
        unsafe {
            let _ = PostMessageW(Some(self.window), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        if wait_until(Duration::from_secs(3), || {
            matches!(self.process.0.try_wait(), Ok(Some(_)))
        }) {
            Ok(())
        } else {
            Err("EDIT 視窗關不掉，已強制結束".into())
        }
    }
}

/// 視窗裡的兩個 `EDIT`：文字欄位、密碼欄位。
static FIELDS: [AtomicIsize; 2] = [const { AtomicIsize::new(0) }; 2];
/// 用的是 [`FIELDS`] 裡的哪一個。
static ACTIVE: AtomicUsize = AtomicUsize::new(0);

fn field() -> HWND {
    HWND(FIELDS[ACTIVE.load(Ordering::Relaxed)].load(Ordering::Relaxed) as *mut _)
}

/// 子程序的本體：開視窗、處理訊息，直到視窗關掉。
pub fn serve() -> Result<(), String> {
    let class = WNDCLASSW {
        lpfnWndProc: Some(window_proc),
        lpszClassName: w!("TypinSmokeEdit"),
        ..Default::default()
    };
    // SAFETY: 標準的視窗建立與訊息迴圈；字串都是以 NUL 結尾的常數。
    unsafe {
        RegisterClassW(&class);
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class.lpszClassName,
            w!(""),
            WS_OVERLAPPEDWINDOW,
            200,
            200,
            900,
            200,
            None,
            None,
            None,
            None,
        )
        .map_err(|e| e.to_string())?;
        for (i, style) in [0, ES_PASSWORD as u32].into_iter().enumerate() {
            let field = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                w!(""),
                WS_CHILD | WS_VISIBLE | WS_BORDER | WINDOW_STYLE(style),
                10,
                10 + 50 * i as i32,
                860,
                40,
                Some(window),
                None,
                None,
                None,
            )
            .map_err(|e| e.to_string())?;
            FIELDS[i].store(field.0 as isize, Ordering::Relaxed);
        }
        // 欄位建好才顯示：測試一看到視窗就會開始用。
        let _ = ShowWindow(window, SW_SHOW);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

extern "system" fn window_proc(window: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: 都在開視窗的那條執行緒上。
    unsafe {
        match msg {
            WM_SETFOCUS => {
                let _ = SetFocus(Some(field()));
            }
            PUBLISH => {
                let _ = SetWindowTextW(window, &HSTRING::from(current_text()));
            }
            CLEAR => {
                let _ = SetWindowTextW(field(), w!(""));
            }
            FOCUS => {
                ACTIVE.store(w.0, Ordering::Relaxed);
                let _ = SetFocus(Some(field()));
            }
            WM_DESTROY => PostQuitMessage(0),
            _ => return DefWindowProcW(window, msg, w, l),
        }
    }
    LRESULT(0)
}

/// 欄位的文字。組字中的文字還沒寫進欄位，補在插入點；有選取時，送出後會取代選取的字。
fn current_text() -> String {
    let field = field();
    let text = title(field);
    let composition = composition(field);
    // SAFETY: 只查詢自己的欄位；回傳值的低、高 16 位元是選取的頭尾。
    let selection = unsafe { SendMessageW(field, EM_GETSEL, None, None) }.0 as usize;
    with_composition(&text, &composition, selection & 0xFFFF..selection >> 16)
}

/// `selection` 以 UTF-16 單位計。
fn with_composition(text: &str, composition: &str, selection: Range<usize>) -> String {
    if composition.is_empty() {
        return text.to_owned();
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    let composition: Vec<u16> = composition.encode_utf16().collect();
    let end = selection.end.min(units.len());
    let start = selection.start.min(end);
    String::from_utf16_lossy(&[&units[..start], &composition, &units[end..]].concat())
}

fn composition(field: HWND) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: 情境用完就釋放；緩衝區有效，大小以位元組計。
    let bytes = unsafe {
        let context = ImmGetContext(field);
        let bytes = ImmGetCompositionStringW(
            context,
            GCS_COMPSTR,
            Some(buf.as_mut_ptr().cast()),
            size_of_val(&buf) as u32,
        );
        let _ = ImmReleaseContext(field, context);
        bytes
    };
    String::from_utf16_lossy(&buf[..bytes.max(0) as usize / 2])
}

#[cfg(test)]
mod tests {
    use super::with_composition;

    #[test]
    fn a_composition_is_shown_at_the_caret() {
        assert_eq!(with_composition("銀帳戶", "行", 1..1), "銀行帳戶");
        assert_eq!(with_composition("", "你好", 0..0), "你好");
        assert_eq!(with_composition("很好", "好", 2..2), "很好好");
        assert_eq!(with_composition("銀行", "", 0..2), "銀行");
    }

    #[test]
    fn a_composition_replaces_the_selection() {
        assert_eq!(with_composition("銀行帳戶", "行", 1..2), "銀行帳戶");
        assert_eq!(with_composition("你好 你好", "好", 0..5), "好");
    }
}
