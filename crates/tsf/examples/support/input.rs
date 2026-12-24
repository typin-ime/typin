//! 用 SendInput 模擬真的按鍵、搶前景。測試宿主範例與宿主冒煙測試（`ime-smoke`，Seam C）共用。

#![allow(dead_code)]

use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, SendInput, VIRTUAL_KEY, VK_A,
    VK_BACK, VK_CAPITAL, VK_CONTROL, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_LWIN,
    VK_NEXT, VK_OEM_1, VK_OEM_2, VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_PERIOD, VK_PRIOR, VK_RETURN,
    VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, DispatchMessageW, GetForegroundWindow, GetWindowThreadProcessId, MSG,
    PM_REMOVE, PeekMessageW, SetForegroundWindow, TranslateMessage,
};
/// 字串裡有沒有中文字。
pub fn has_chinese(s: &str) -> bool {
    s.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c))
}

fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    let extended = [
        VK_DOWN, VK_UP, VK_LEFT, VK_RIGHT, VK_HOME, VK_END, VK_NEXT, VK_PRIOR,
    ];
    if extended.contains(&vk) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

pub fn press(vk: VIRTUAL_KEY) {
    let inputs = [key(vk, false), key(vk, true)];
    // SAFETY: 陣列有效。
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
}

/// 大千鍵位上的一個字元對應的虛擬鍵。
pub fn vk_of(ch: char) -> VIRTUAL_KEY {
    match ch {
        ' ' => VK_SPACE,
        ',' => VK_OEM_COMMA,
        '.' => VK_OEM_PERIOD,
        '/' => VK_OEM_2,
        ';' => VK_OEM_1,
        '-' => VK_OEM_MINUS,
        c => VIRTUAL_KEY(c.to_ascii_uppercase() as u16),
    }
}

/// `{down}` 這類名稱對應的虛擬鍵。
pub fn named(name: &str) -> Option<VIRTUAL_KEY> {
    Some(match name {
        "down" => VK_DOWN,
        "up" => VK_UP,
        "left" => VK_LEFT,
        "right" => VK_RIGHT,
        "home" => VK_HOME,
        "end" => VK_END,
        "pgdn" => VK_NEXT,
        "pgup" => VK_PRIOR,
        "enter" => VK_RETURN,
        "esc" => VK_ESCAPE,
        "tab" => VK_TAB,
        "back" => VK_BACK,
        // 單按 Shift（切換中英）與 Caps Lock。
        "shift" => VK_SHIFT,
        "caps" => VK_CAPITAL,
        _ => return None,
    })
}

/// 按住 Ctrl 再按一個鍵。四個事件一次送出，中間插不進別的按鍵。
pub fn press_ctrl(vk: VIRTUAL_KEY) {
    let inputs = [
        key(VK_CONTROL, false),
        key(vk, false),
        key(vk, true),
        key(VK_CONTROL, true),
    ];
    // SAFETY: 陣列有效。
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
}

/// 按住 Shift 再按一個方向鍵（選取文字）。四個事件一次送出。
pub fn press_shift(vk: VIRTUAL_KEY) {
    let inputs = [
        key(VK_SHIFT, false),
        key(vk, false),
        key(vk, true),
        key(VK_SHIFT, true),
    ];
    // SAFETY: 陣列有效。
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
}

/// 直接打進 `text`，不經輸入法：等同貼上別人寫的文字，但不動使用者的剪貼簿。
pub fn insert_text(text: &str) {
    let inputs: Vec<INPUT> = text
        .encode_utf16()
        .flat_map(|unit| {
            [KEYBD_EVENT_FLAGS(0), KEYEVENTF_KEYUP].map(|up| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wScan: unit,
                        dwFlags: KEYEVENTF_UNICODE | up,
                        ..Default::default()
                    },
                },
            })
        })
        .collect();
    // SAFETY: 陣列有效。
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
}

/// 按 Win+/（重新轉換）。四個事件一次送出，Win 一定會放開。
pub fn press_win_slash() {
    let mut inputs = [
        key(VK_LWIN, false),
        key(VK_OEM_2, false),
        key(VK_OEM_2, true),
        key(VK_LWIN, true),
    ];
    for i in [0, 3] {
        // SAFETY: 都是鍵盤事件。
        unsafe { inputs[i].Anonymous.ki.dwFlags |= KEYEVENTF_EXTENDEDKEY };
    }
    // SAFETY: 陣列有效。
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
}

/// 依序按下腳本裡的鍵：一般字元照大千鍵位，`{down}` 這類是功能鍵，`{reconvert}` 是 Win+/，
/// `{selectall}` 是 Ctrl+A。
/// 每個鍵之前都確認目標視窗還在前景；被別的視窗搶走就停並回傳 `false`，免得按鍵打進使用者的程式。
pub fn type_keys(script: &str, is_foreground: impl Fn() -> bool) -> bool {
    let mut chars = script.chars();
    while let Some(ch) = chars.next() {
        if !is_foreground() {
            return false;
        }
        let vk = if ch == '{' {
            let name: String = chars.by_ref().take_while(|&c| c != '}').collect();
            if name == "reconvert" {
                press_win_slash();
                settle(Duration::from_millis(300));
                continue;
            }
            if name == "selectall" {
                press_ctrl(VK_A);
                settle(Duration::from_millis(100));
                continue;
            }
            named(&name).unwrap_or_else(|| panic!("不認得的鍵 {{{name}}}"))
        } else {
            vk_of(ch)
        };
        press(vk);
        settle(Duration::from_millis(40));
    }
    is_foreground()
}

/// 接上目前前景視窗的輸入佇列再搶前景。不送任何按鍵：搶不到時按鍵會打進使用者的程式。
pub fn steal_foreground(window: HWND) {
    // SAFETY: 只切換前景；接上的輸入佇列在同一個區塊內解開。
    unsafe {
        let ours = GetCurrentThreadId();
        let theirs = GetWindowThreadProcessId(GetForegroundWindow(), None);
        let attached =
            theirs != 0 && theirs != ours && AttachThreadInput(ours, theirs, true).as_bool();
        let _ = BringWindowToTop(window);
        let _ = SetForegroundWindow(window);
        if attached {
            let _ = AttachThreadInput(ours, theirs, false);
        }
    }
}
pub fn caps_lock() -> bool {
    // SAFETY: 只查詢；最低位元是切換狀態。
    unsafe { GetKeyState(i32::from(VK_CAPITAL.0)) & 1 != 0 }
}

/// 處理訊息直到 `done()` 成立；每處理一則訊息就檢查一次，回傳成立的時刻。
pub fn pump_until(timeout: Duration, mut done: impl FnMut() -> bool) -> Option<Instant> {
    let start = Instant::now();
    let mut msg = MSG::default();
    loop {
        // SAFETY: 標準訊息迴圈。
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
                if done() {
                    return Some(Instant::now());
                }
            }
        }
        if done() {
            return Some(Instant::now());
        }
        if start.elapsed() > timeout {
            return None;
        }
        std::hint::spin_loop();
    }
}

/// 處理訊息一段時間。
pub fn settle(d: Duration) {
    pump_until(d, || false);
}
