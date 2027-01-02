//! 換了工作列圖示後，讓工作列馬上顯示新的（D25）。
//!
//! 檔案總管只在切換輸入法時重讀圖示檔，所以這裡代為切到英文鍵盤再切回來。切回來時 Windows
//! 會恢復那個語言原本的輸入法，不必知道使用者正在用哪一個。英文鍵盤是借來的：電腦上沒有就
//! 暫時載入，用完移除，使用者的語言清單不會變。

use std::time::Duration;

use tauri::WebviewWindow;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyboardLayout, GetKeyboardLayoutList, HKL, KLF_NOTELLSHELL, LoadKeyboardLayoutW,
    UnloadKeyboardLayout,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

/// 切走與切回之間，讓檔案總管跟上的時間。
const STEP: Duration = Duration::from_millis(80);

/// 切走再切回來。回傳有沒有切成；使用者已經換到別的視窗時就沒有。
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
    let Some(english) = English::borrow() else {
        return false;
    };
    // 正在用英文鍵盤時，工作列上沒有這個圖示；下次切到 Typin 就會重讀。
    if language(current) == language(english.layout) {
        return true;
    }
    switch(focus, english.layout);
    std::thread::sleep(STEP);
    let away = layout_of(focus) == english.layout;
    // 切走沒成功也送：切到正在用的語言不會怎樣，漏掉卻會讓使用者停在英文。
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

/// 低 16 位元是語言，高 16 位元是鍵盤。
fn language(layout: HKL) -> usize {
    layout.0 as usize & 0xffff
}

/// 借用的美式英文鍵盤。
struct English {
    layout: HKL,
    /// 電腦上原本沒有，用完要移除。原本就有的不能移除，那是使用者的。
    added: bool,
}

impl English {
    fn borrow() -> Option<Self> {
        let before = layouts();
        // 不通知系統介面，輸入法選單才不會閃出一個多的語言。
        let layout = unsafe { LoadKeyboardLayoutW(w!("00000409"), KLF_NOTELLSHELL) }.ok()?;
        let added = !before.contains(&layout);
        Some(Self { layout, added })
    }
}

impl Drop for English {
    fn drop(&mut self) {
        if self.added {
            let _ = unsafe { UnloadKeyboardLayout(self.layout) };
        }
    }
}

fn layouts() -> Vec<HKL> {
    let count = unsafe { GetKeyboardLayoutList(None) };
    let mut layouts = vec![HKL::default(); count as usize];
    let count = unsafe { GetKeyboardLayoutList(Some(&mut layouts)) };
    layouts.truncate(count as usize);
    layouts
}

/// 和按 Win＋空白鍵一樣，請視窗換輸入語言。
fn switch(window: HWND, layout: HKL) -> bool {
    let layout = LPARAM(layout.0 as isize);
    unsafe { PostMessageW(Some(window), WM_INPUTLANGCHANGEREQUEST, WPARAM(0), layout) }.is_ok()
}
