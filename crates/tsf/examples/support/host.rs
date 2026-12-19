//! 給範例程式用的測試宿主：一個 RichEdit 視窗（記事本用的同一個元件），只在這個程序裡
//! 啟用 Typin，用 SendInput 模擬真的按鍵。需要已安裝的輸入法。
//!
//! 從終端機啟動的程序受前景鎖限制，`bring_to_front` 會盡量搶；搶不到時 SendInput 打不進去。

#![allow(dead_code)]

use std::time::{Duration, Instant};

use ime_tsf::{CLSID, LANGID_ZH_TW, PROFILE};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::System::LibraryLoader::LoadLibraryW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, HKL, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, SendInput, SetFocus, VIRTUAL_KEY, VK_CAPITAL, VK_DOWN,
    VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_NEXT, VK_OEM_1, VK_OEM_2, VK_OEM_COMMA, VK_OEM_MINUS,
    VK_OEM_PERIOD, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::TextServices::{
    CLSID_TF_InputProcessorProfiles, ITfInputProcessorProfileMgr,
    TF_IPPMF_DONTCARECURRENTINPUTLANGUAGE, TF_IPPMF_FORPROCESS, TF_PROFILETYPE_INPUTPROCESSOR,
    TF_PROFILETYPE_KEYBOARDLAYOUT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    EnumThreadWindows, GetClassNameW, GetClientRect, GetForegroundWindow, GetWindowTextW,
    GetWindowThreadProcessId, IsWindowVisible, MSG, PM_REMOVE, PeekMessageW, RegisterClassW,
    SW_SHOW, SendMessageW, SetForegroundWindow, SetWindowTextW, ShowWindow, TranslateMessage,
    WINDOW_EX_STYLE, WINDOW_STYLE, WNDCLASSW, WS_CHILD, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};
use windows_core::{BOOL, w};

const EM_SETBKGNDCOLOR: u32 = 0x0400 + 67;
const EM_SETCHARFORMAT: u32 = 0x0400 + 68;
const EM_SETEDITSTYLE: u32 = 0x0400 + 204;
const SES_USECTF: usize = 0x0001_0000;
const ES_MULTILINE: u32 = 0x0004;
const SCF_DEFAULT: usize = 0;
const SCF_ALL: usize = 4;
const CFM_SIZE: u32 = 0x8000_0000;
const CFM_COLOR: u32 = 0x4000_0000;
const CFM_FACE: u32 = 0x2000_0000;

/// RichEdit 的 CHARFORMATW。
#[repr(C)]
struct CharFormat {
    size: u32,
    mask: u32,
    effects: u32,
    height: i32,
    offset: i32,
    color: COLORREF,
    charset: u8,
    pitch: u8,
    face: [u16; 32],
}

extern "system" fn host_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: 預設處理。
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

pub struct Host {
    pub window: HWND,
    pub edit: HWND,
    /// 測試開始時 Caps Lock 是開著的、被我們暫時關掉；關視窗前要恢復。
    caps_was_on: std::cell::Cell<Option<bool>>,
}

/// 開測試宿主、啟用輸入法、搶前景；Caps Lock 開著時暫時關掉（開著時輸入法本來就輸出英文），
/// `close` 會恢復。搶不到前景時關掉視窗回傳 `None`。
pub fn start(title: &str, look: Look) -> Option<Host> {
    let host = Host::open(title, look);
    host.activate_ime();
    if !host.bring_to_front() {
        host.close();
        return None;
    }
    // 輸入法剛啟用時要先連上引擎，太早按的鍵會直接打進宿主。
    settle(Duration::from_millis(800));
    if !host.is_foreground() {
        host.close();
        return None;
    }
    let original_caps = caps_lock();
    host.caps_was_on.set(Some(original_caps));
    if original_caps {
        press(VK_CAPITAL);
        settle(Duration::from_millis(100));
    }
    Some(host)
}

/// 字串裡有沒有中文字。
pub fn has_chinese(s: &str) -> bool {
    s.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c))
}

/// 宿主的外觀。
#[derive(Clone, Copy)]
pub struct Look {
    pub dark: bool,
    /// 字級（pt）。
    pub points: i32,
    pub width: i32,
    pub height: i32,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            dark: false,
            points: 11,
            width: 700,
            height: 260,
        }
    }
}

impl Host {
    pub fn open(title: &str, look: Look) -> Host {
        let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
        // SAFETY: 這條執行緒是 STA，所有 COM 與視窗都在這裡用。
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            LoadLibraryW(w!("Msftedit.dll")).expect("載入 RichEdit");
            let class = WNDCLASSW {
                lpfnWndProc: Some(host_proc),
                lpszClassName: w!("TypinTestHost"),
                ..Default::default()
            };
            RegisterClassW(&class);
            let window = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("TypinTestHost"),
                windows_core::PCWSTR(title.as_ptr()),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                200,
                200,
                look.width,
                look.height,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let mut client = RECT::default();
            let _ = GetClientRect(window, &mut client);
            let edit = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("RICHEDIT50W"),
                w!(""),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_MULTILINE),
                0,
                0,
                client.right,
                client.bottom,
                Some(window),
                None,
                None,
                None,
            )
            .unwrap();
            SendMessageW(
                edit,
                EM_SETEDITSTYLE,
                Some(WPARAM(SES_USECTF)),
                Some(LPARAM(SES_USECTF as isize)),
            );
            let (back, text) = if look.dark {
                (COLORREF(0x0020_2020), COLORREF(0x00F0_F0F0))
            } else {
                (COLORREF(0x00FF_FFFF), COLORREF(0x0020_2020))
            };
            SendMessageW(
                edit,
                EM_SETBKGNDCOLOR,
                Some(WPARAM(0)),
                Some(LPARAM(back.0 as isize)),
            );
            let mut face = [0u16; 32];
            for (d, s) in face.iter_mut().zip("Microsoft JhengHei UI".encode_utf16()) {
                *d = s;
            }
            let format = CharFormat {
                size: size_of::<CharFormat>() as u32,
                mask: CFM_SIZE | CFM_COLOR | CFM_FACE,
                effects: 0,
                height: look.points * 20,
                offset: 0,
                color: text,
                charset: 0,
                pitch: 0,
                face,
            };
            for scope in [SCF_DEFAULT, SCF_ALL] {
                SendMessageW(
                    edit,
                    EM_SETCHARFORMAT,
                    Some(WPARAM(scope)),
                    Some(LPARAM(&raw const format as isize)),
                );
            }
            let _ = ShowWindow(window, SW_SHOW);
            let _ = SetFocus(Some(edit));
            Host {
                window,
                edit,
                caps_was_on: std::cell::Cell::new(None),
            }
        }
    }

    /// 只在這個程序裡切到 Typin；引擎沒在跑時輸入法會把它叫起來。
    pub fn activate_ime(&self) {
        // SAFETY: 標準的 TSF 系統物件。
        unsafe {
            let profiles: ITfInputProcessorProfileMgr =
                CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER)
                    .unwrap();
            profiles
                .ActivateProfile(
                    TF_PROFILETYPE_INPUTPROCESSOR,
                    LANGID_ZH_TW,
                    &CLSID,
                    &PROFILE,
                    HKL::default(),
                    TF_IPPMF_FORPROCESS | TF_IPPMF_DONTCARECURRENTINPUTLANGUAGE,
                )
                .expect("啟用 Typin");
        }
        settle(Duration::from_millis(300));
    }

    /// 只在這個程序裡切到美式英文鍵盤（工作列上的 ENG）。
    pub fn activate_english(&self) -> windows_core::Result<()> {
        // SAFETY: 標準的 TSF 系統物件；鍵盤配置以 HKL 指定。
        unsafe {
            let profiles: ITfInputProcessorProfileMgr =
                CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER)?;
            profiles.ActivateProfile(
                TF_PROFILETYPE_KEYBOARDLAYOUT,
                0x0409,
                &windows_core::GUID::zeroed(),
                &windows_core::GUID::zeroed(),
                HKL(0x0409_0409 as *mut core::ffi::c_void),
                TF_IPPMF_FORPROCESS | TF_IPPMF_DONTCARECURRENTINPUTLANGUAGE,
            )
        }
    }

    /// 文字框目前的內容（含組字區）。
    pub fn text(&self) -> String {
        let mut buf = [0u16; 512];
        // SAFETY: 緩衝區有效。
        let n = unsafe { GetWindowTextW(self.edit, &mut buf) } as usize;
        String::from_utf16_lossy(&buf[..n])
    }

    /// 清空文字框。
    pub fn clear(&self) {
        // SAFETY: 自己的視窗。
        unsafe {
            let _ = SetWindowTextW(self.edit, w!(""));
        }
    }

    /// 接上目前前景視窗的輸入佇列再搶前景。不送任何按鍵：搶不到時按鍵會打進使用者的程式。
    pub fn bring_to_front(&self) -> bool {
        for _ in 0..5 {
            // SAFETY: 都是自己的視窗；接上的輸入佇列在同一個區塊內解開。
            unsafe {
                let ours = GetCurrentThreadId();
                let theirs = GetWindowThreadProcessId(GetForegroundWindow(), None);
                let attached = theirs != 0
                    && theirs != ours
                    && AttachThreadInput(ours, theirs, true).as_bool();
                let _ = BringWindowToTop(self.window);
                let _ = SetForegroundWindow(self.window);
                if attached {
                    let _ = AttachThreadInput(ours, theirs, false);
                }
                let _ = SetFocus(Some(self.edit));
            }
            settle(Duration::from_millis(150));
            if self.is_foreground() {
                return true;
            }
        }
        false
    }

    pub fn is_foreground(&self) -> bool {
        // SAFETY: 只查詢。
        unsafe { GetForegroundWindow() == self.window }
    }

    /// 視窗內容區在螢幕上的位置（x, y, 寬, 高）。
    pub fn client_on_screen(&self) -> (i32, i32, i32, i32) {
        let mut r = RECT::default();
        let mut p = POINT::default();
        // SAFETY: 自己的視窗。
        unsafe {
            let _ = GetClientRect(self.window, &mut r);
            let _ = ClientToScreen(self.window, &mut p);
        }
        (p.x, p.y, r.right, r.bottom)
    }

    pub fn close(self) {
        if self.is_foreground() {
            press(VK_ESCAPE);
            settle(Duration::from_millis(100));
        }
        // Caps Lock 是全系統共用的狀態、不會打出字，失去前景也要還原，
        // 不然使用者的 Caps Lock 會一直被關著。
        if self
            .caps_was_on
            .get()
            .is_some_and(|original| original != caps_lock())
        {
            press(VK_CAPITAL);
            settle(Duration::from_millis(100));
        }
        // SAFETY: 自己的視窗。
        unsafe {
            let _ = DestroyWindow(self.window);
        }
    }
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
        // 單按 Shift（切換中英）與 Caps Lock。
        "shift" => VK_SHIFT,
        "caps" => VK_CAPITAL,
        _ => return None,
    })
}

/// 依序按下腳本裡的鍵：一般字元照大千鍵位，`{down}` 這類是功能鍵。
/// 每個鍵之前都確認測試視窗還在前景；被別的視窗搶走就停，免得按鍵打進使用者的程式。
pub fn type_script(host: &Host, script: &str) -> bool {
    let mut chars = script.chars();
    while let Some(ch) = chars.next() {
        if !host.is_foreground() {
            return false;
        }
        let vk = if ch == '{' {
            let name: String = chars.by_ref().take_while(|&c| c != '}').collect();
            named(&name).unwrap_or_else(|| panic!("不認得的鍵 {{{name}}}"))
        } else {
            vk_of(ch)
        };
        press(vk);
        settle(Duration::from_millis(40));
    }
    host.is_foreground()
}

/// 這條執行緒上的候選窗（別的程序也有同類別的窗，所以不用 FindWindow）。
pub fn candidate_window() -> Option<HWND> {
    extern "system" fn each(hwnd: HWND, found: LPARAM) -> BOOL {
        let mut name = [0u16; 64];
        // SAFETY: 緩衝區有效；`found` 指向呼叫端的 Option<HWND>。
        unsafe {
            let n = GetClassNameW(hwnd, &mut name) as usize;
            if String::from_utf16_lossy(&name[..n]) == "TypinCandidateWindow" {
                *(found.0 as *mut Option<HWND>) = Some(hwnd);
                return BOOL(0);
            }
        }
        BOOL(1)
    }
    let mut found: Option<HWND> = None;
    // SAFETY: 回呼只在這次呼叫期間使用 `found`。
    unsafe {
        let _ = EnumThreadWindows(
            GetCurrentThreadId(),
            Some(each),
            LPARAM(&raw mut found as isize),
        );
    }
    found
}

pub fn caps_lock() -> bool {
    // SAFETY: 只查詢；最低位元是切換狀態。
    unsafe { GetKeyState(i32::from(VK_CAPITAL.0)) & 1 != 0 }
}

pub fn candidates_visible() -> bool {
    // SAFETY: 只查詢。
    candidate_window().is_some_and(|h| unsafe { IsWindowVisible(h).as_bool() })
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
