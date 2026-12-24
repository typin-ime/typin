//! 宿主：冒煙測試要在裡面打字的程式。新增宿主就是實作 [`Host`] 並加進 [`HOSTS`]。

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationTextPattern, TreeScope_Descendants,
    UIA_CONTROLTYPE_ID, UIA_ControlTypePropertyId, UIA_TextPatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId,
    IsWindowVisible,
};
use windows_core::BOOL;

use crate::{edit, notepad};

/// 一個開著、游標停在空白文字欄位的宿主程式。
pub trait Host {
    /// 主視窗：判斷前景、截圖用。
    fn window(&self) -> HWND;
    /// 現在按鍵會不會打進我們開的那份文件。每個鍵之前都會問；不確定就回 `false`。
    fn is_ready(&self) -> bool;
    /// 文字欄位目前的內容，包含還沒送出的組字區。
    fn text(&self) -> Result<String, String>;
    /// 清空文字欄位（這時沒有組字區）。
    fn clear(&self) -> Result<(), String>;
    /// 關掉我們開的東西，不留下提示視窗或檔案。只能動自己開的文件。
    fn close(self: Box<Self>) -> Result<(), String>;
}

/// 一種宿主。
pub struct HostKind {
    /// 命令列 `--host` 與截圖檔名用的名稱。
    pub name: &'static str,
    /// 現在能不能測（有沒有安裝、使用者是不是正開著它）；不能開視窗或按鍵。
    pub check: fn() -> Result<(), String>,
    /// 開好就回傳，不必等前景；`Driver::focus` 會帶到前景並確認欄位是空的。
    pub open: fn() -> Result<Box<dyn Host>, String>,
}

pub const HOSTS: &[HostKind] = &[
    // 支援 TSF：重新轉換走宿主的介面。
    HostKind {
        name: "notepad",
        check: notepad::check,
        open: notepad::open,
    },
    // 不支援 TSF：重新轉換走退路。
    HostKind {
        name: "edit",
        check: edit::check,
        open: edit::open,
    },
];

/// 可見的最上層視窗裡第一個符合 `accept` 的。
pub fn find_window(mut accept: impl FnMut(HWND) -> bool) -> Option<HWND> {
    struct Search<'a> {
        accept: &'a mut dyn FnMut(HWND) -> bool,
        found: Option<HWND>,
    }
    extern "system" fn each(hwnd: HWND, search: LPARAM) -> BOOL {
        // SAFETY: `search` 指向下面的 Search，只在 EnumWindows 期間使用。
        let search = unsafe { &mut *(search.0 as *mut Search) };
        // SAFETY: 只查詢。
        if unsafe { IsWindowVisible(hwnd) }.as_bool() && (search.accept)(hwnd) {
            search.found = Some(hwnd);
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut search = Search {
        accept: &mut accept,
        found: None,
    };
    // SAFETY: 回呼只在這次呼叫期間使用 `search`；提早停止時回傳錯誤，不影響結果。
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&raw mut search as isize));
    }
    search.found
}
pub fn title(window: HWND) -> String {
    let mut buf = [0u16; 512];
    // SAFETY: 緩衝區有效。
    let n = unsafe { GetWindowTextW(window, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

pub fn class(window: HWND) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: 緩衝區有效。
    let n = unsafe { GetClassNameW(window, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

pub fn process_of(window: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: `pid` 可寫。
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    pid
}

pub fn is_foreground(window: HWND) -> bool {
    // SAFETY: 只查詢。
    unsafe { GetForegroundWindow() == window }
}

/// UI Automation 用戶端。
pub struct Uia(IUIAutomation);

impl Uia {
    pub fn new() -> Result<Self, String> {
        // SAFETY: COM 已在 main 初始化。
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
            .map(Self)
            .map_err(|e| format!("UI Automation：{e}"))
    }

    /// 視窗本身的 UIA 名稱。
    pub fn name(&self, window: HWND) -> Result<String, String> {
        // SAFETY: 只查詢。
        unsafe {
            self.0
                .ElementFromHandle(window)
                .and_then(|e| e.CurrentName())
        }
        .map(|name| String::from_utf16_lossy(&name))
        .map_err(|e| format!("讀不到 UIA 名稱：{e}"))
    }

    /// 視窗裡第一個 `control_types` 之一（依序找）且支援 TextPattern 的元素的全文。
    pub fn text(
        &self,
        window: HWND,
        control_types: &[UIA_CONTROLTYPE_ID],
    ) -> Result<String, String> {
        // SAFETY: 介面指標有效；只查詢。
        let read = || unsafe {
            let root = self.0.ElementFromHandle(window)?;
            for kind in control_types {
                let condition = self
                    .0
                    .CreatePropertyCondition(UIA_ControlTypePropertyId, &kind.0.into())?;
                let Ok(element) = root.FindFirst(TreeScope_Descendants, &condition) else {
                    continue;
                };
                let Ok(pattern) =
                    element.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
                else {
                    continue;
                };
                return pattern.DocumentRange()?.GetText(-1).map(Some);
            }
            Ok::<_, windows_core::Error>(None)
        };
        match read() {
            Ok(Some(text)) => Ok(String::from_utf16_lossy(&text)),
            Ok(None) => Err("在 UIA 樹裡找不到文字欄位".into()),
            Err(e) => Err(format!("讀不到文字：{e}")),
        }
    }
}
