//! 換了工作列圖示後，讓工作列馬上顯示新的（D25）。
//!
//! 檔案總管只在切換輸入法時重讀圖示檔，所以這裡代為切到別的語言再切回來。切回來時 Windows
//! 會恢復那個語言原本的輸入法，不必知道使用者正在用哪一個。

use std::time::Duration;

use tauri::WebviewWindow;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardLayout, GetKeyboardLayoutList, HKL};
use windows::Win32::UI::WindowsAndMessaging::*;

/// 切走與切回之間，讓檔案總管跟上的時間。
const STEP: Duration = Duration::from_millis(80);

/// 切走再切回來。回傳有沒有切成；電腦上只有一種語言，或使用者已經換到別的視窗時就沒有。
/// 在背景執行緒呼叫，會等一下子。
pub fn refresh(window: &WebviewWindow) -> bool {
    let Ok(host) = window.hwnd() else {
        return false;
    };
    // 檔案總管看的是有焦點的視窗，而網頁的焦點在 WebView2 的行程裡，不是這個行程的視窗。
    let Some(focus) = focus_inside(host) else {
        return false;
    };
    let current = layout_of(focus);
    let Some(other) = other_language(current) else {
        return false;
    };
    let away = switch(focus, other);
    std::thread::sleep(STEP);
    // 切走沒成功也送：切到正在用的語言不會怎樣，漏掉卻會讓使用者停在別的語言。
    let back = switch(focus, current);
    std::thread::sleep(STEP);
    away && back
}

/// 有焦點的視窗；不在 `host` 裡面就是 `None`。
fn focus_inside(host: HWND) -> Option<HWND> {
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        GetGUIThreadInfo(0, &mut info).ok()?;
        (GetAncestor(info.hwndFocus, GA_ROOT) == host).then_some(info.hwndFocus)
    }
}

fn layout_of(window: HWND) -> HKL {
    unsafe { GetKeyboardLayout(GetWindowThreadProcessId(window, None)) }
}

fn other_language(current: HKL) -> Option<HKL> {
    // 低 16 位元是語言，高 16 位元是鍵盤。
    let language = |layout: HKL| layout.0 as usize & 0xffff;
    let mut layouts = [HKL::default(); 32];
    let count = unsafe { GetKeyboardLayoutList(Some(&mut layouts)) };
    let mut layouts = layouts.into_iter().take(count as usize);
    layouts.find(|&layout| language(layout) != language(current))
}

/// 和按 Win＋空白鍵一樣，請視窗換輸入語言。
fn switch(window: HWND, layout: HKL) -> bool {
    let layout = LPARAM(layout.0 as isize);
    unsafe { PostMessageW(Some(window), WM_INPUTLANGCHANGEREQUEST, WPARAM(0), layout) }.is_ok()
}
