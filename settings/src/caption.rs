//! 自製標題列的視窗按鈕（D20）。
//!
//! 按鈕由網頁畫，上面蓋一個透明的子視窗回答命中測試：Windows 只在滑鼠底下是 `HTMAXBUTTON`
//! 時顯示「貼齊版面」，而網頁沒辦法這樣回答。滑鼠事件因此到不了網頁，停留與按下由這裡通知。
//! 對話框開著時網頁的按鈕不能按，這裡的仍然可以，和系統標題列一樣。

use std::sync::OnceLock;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering::Relaxed};

use serde::Deserialize;
use tauri::WebviewWindow;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetStockObject, HBRUSH, NULL_BRUSH, ScreenToClient};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

/// 由左到右的三個按鈕。
const BUTTONS: [u32; 3] = [HTMINBUTTON, HTMAXBUTTON, HTCLOSE];
const NONE: u32 = HTNOWHERE;

/// 這個程式只有一個視窗，狀態都只有一份，而且只在主執行緒上改。
static OVERLAY: AtomicIsize = AtomicIsize::new(0);
static PAGE: OnceLock<WebviewWindow> = OnceLock::new();
static HOVERED: AtomicU32 = AtomicU32::new(NONE);
static PRESSED: AtomicU32 = AtomicU32::new(NONE);

/// 把子視窗放到三個按鈕上面，回傳視窗是否已放到最大。單位是實體像素。
///
/// 網頁量好位置就呼叫，所以文字放大、換螢幕縮放時都對得上。不加 `async`：同步指令在主執行緒上跑，
/// 才能建立與移動視窗。
#[tauri::command]
pub fn place_caption_buttons(
    window: WebviewWindow,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) -> Result<bool, String> {
    place(&window, x, y, width, height).map_err(|e| e.to_string())
}

fn place(
    window: &WebviewWindow,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) -> Result<bool, Box<dyn std::error::Error>> {
    let parent = window.hwnd()?;
    unsafe {
        let mut overlay = HWND(OVERLAY.load(Relaxed) as _);
        if overlay.is_invalid() {
            let _ = PAGE.set(window.clone());
            overlay = create(parent)?;
            OVERLAY.store(overlay.0 as isize, Relaxed);
        }
        // 排在 Tauri 調整大小的邊框下面，按鈕的上緣才拉得動視窗。
        let borders = w!("TAURI_DRAG_RESIZE_BORDERS");
        let above = FindWindowExW(Some(parent), None, borders, None).unwrap_or(HWND_TOP);
        let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
        SetWindowPos(overlay, Some(above), x, y, width, height, flags)?;
        let maximized = IsZoomed(parent).as_bool();
        sync_system_menu(parent, maximized);
        Ok(maximized)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Button {
    Minimize,
    Maximize,
    Close,
}

/// 用鍵盤或螢幕報讀器按網頁上的按鈕。
#[tauri::command]
pub fn press_caption_button(window: WebviewWindow, button: Button) -> Result<(), String> {
    let code = match button {
        Button::Minimize => HTMINBUTTON,
        Button::Maximize => HTMAXBUTTON,
        Button::Close => HTCLOSE,
    };
    press(window.hwnd().map_err(|e| e.to_string())?, code);
    Ok(())
}

fn press(window: HWND, button: u32) {
    unsafe {
        let command = match button {
            HTMINBUTTON => SC_MINIMIZE,
            HTCLOSE => SC_CLOSE,
            _ if IsZoomed(window).as_bool() => SC_RESTORE,
            _ => SC_MAXIMIZE,
        };
        let _ = PostMessageW(
            Some(window),
            WM_SYSCOMMAND,
            WPARAM(command as usize),
            LPARAM(0),
        );
    }
}

/// 無框視窗的系統選單（在標題列按右鍵）不會自己更新，放大後「還原」仍是灰的。
unsafe fn sync_system_menu(window: HWND, maximized: bool) {
    unsafe {
        let menu = GetSystemMenu(window, false);
        for (item, enabled) in [
            (SC_RESTORE, maximized),
            (SC_MOVE, !maximized),
            (SC_SIZE, !maximized),
            (SC_MAXIMIZE, !maximized),
        ] {
            let state = if enabled { MF_ENABLED } else { MF_GRAYED };
            let _ = EnableMenuItem(menu, item, MF_BYCOMMAND | state);
        }
    }
}

unsafe fn create(parent: HWND) -> windows::core::Result<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        let class = w!("TypinCaptionButtons");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: class,
            // 不畫東西，底下網頁畫的按鈕就看得到。
            hbrBackground: HBRUSH(GetStockObject(NULL_BRUSH).0),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        });
        let style = WS_CHILD | WS_CLIPSIBLINGS;
        let parent = Some(parent);
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            None,
            style,
            0,
            0,
            0,
            0,
            parent,
            None,
            Some(instance),
            None,
        )
    }
}

/// 記下滑鼠在哪個按鈕上、按著哪個，有變才通知網頁。
fn show(hovered: u32, pressed: u32) {
    let was = (
        HOVERED.swap(hovered, Relaxed),
        PRESSED.swap(pressed, Relaxed),
    );
    if was == (hovered, pressed) {
        return;
    }
    let index = |code| BUTTONS.iter().position(|&b| b == code);
    let detail = serde_json::json!({ "hovered": index(hovered), "pressed": index(pressed) });
    if let Some(page) = PAGE.get() {
        let _ = page.eval(format!(
            "dispatchEvent(new CustomEvent('caption', {{ detail: {detail} }}))"
        ));
    }
}

/// 螢幕座標（`WM_NCHITTEST` 的 `lParam`）落在哪個按鈕上。
unsafe fn button_at(window: HWND, position: LPARAM) -> u32 {
    let mut point = POINT {
        x: (position.0 as i16).into(),
        y: ((position.0 >> 16) as i16).into(),
    };
    let mut area = RECT::default();
    unsafe {
        let _ = ScreenToClient(window, &mut point);
        let _ = GetClientRect(window, &mut area);
    }
    let index = point.x * BUTTONS.len() as i32 / area.right.max(1);
    BUTTONS[index.clamp(0, BUTTONS.len() as i32 - 1) as usize]
}

extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // 非工作區的滑鼠訊息，`wParam` 就是命中測試的結果。
    let button = wparam.0 as u32;
    unsafe {
        match message {
            WM_NCHITTEST => return LRESULT(button_at(window, lparam) as isize),
            WM_NCMOUSEMOVE => {
                if HOVERED.load(Relaxed) == NONE {
                    let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE | TME_NONCLIENT,
                        hwndTrack: window,
                        dwHoverTime: 0,
                    });
                }
                show(button, PRESSED.load(Relaxed));
            }
            WM_NCMOUSELEAVE => show(NONE, NONE),
            // 不交給 DefWindowProc：它會自己畫舊式按鈕，並等到放開才回來。
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => {
                show(button, button);
                return LRESULT(0);
            }
            WM_NCLBUTTONUP => {
                let pressed = PRESSED.load(Relaxed) == button;
                show(NONE, NONE);
                if pressed && let Ok(parent) = GetParent(window) {
                    press(parent, button);
                }
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(window, message, wparam, lparam)
    }
}
