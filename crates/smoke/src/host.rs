//! 宿主：冒煙測試要在裡面打字的程式。新增宿主就是實作 [`Host`] 並加進 [`HOSTS`]。

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationTextPattern, IUIAutomationTextRange,
    TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start, TreeScope_Descendants,
    UIA_AutomationIdPropertyId, UIA_CONTROLTYPE_ID, UIA_ControlTypePropertyId,
    UIA_ForegroundColorAttributeId, UIA_PROPERTY_ID, UIA_TextPatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GetClassNameW, GetForegroundWindow, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, IsWindowVisible, WindowFromPoint,
};
use windows_core::{BOOL, BSTR, PCWSTR};

use crate::{browser, console, edit, notepad, office, shell, vscode};

/// 送出之後按哪個鍵確認真的不在組字：沒有組字區時宿主不受影響、有的話看得出來。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    /// 組字區會被清掉。
    Esc,
    /// Esc 會動到宿主時用：候選窗會打開。
    Down,
    /// 兩個鍵都會動到宿主。「空白與全選」仍然會發現沒送出：全選刪除會連它一起刪掉。
    Nothing,
}

/// 宿主和一般文字欄位不同的地方。
#[derive(Clone, Copy)]
pub struct Traits {
    pub probe: Probe,
    /// `text` 讀得到還沒送出的組字區。讀不到的宿主只能確認按鍵沒有漏進去。
    pub shows_composition: bool,
    /// 重新轉換完整可用。宿主不把前後文給輸入法時做不到，見 docs/smoke-tests.md。
    pub reconverts: bool,
    /// 有密碼欄位可以測，見 [`Host::focus_password`]。
    pub password: bool,
}

impl Default for Traits {
    fn default() -> Self {
        Self {
            probe: Probe::Esc,
            shows_composition: true,
            reconverts: true,
            password: false,
        }
    }
}

/// 一個開著、游標停在空白文字欄位的宿主程式。
pub trait Host {
    /// 主視窗：判斷前景、截圖用。
    fn window(&self) -> HWND;
    /// 載著輸入法的程序，候選窗屬於它。
    fn process(&self) -> u32 {
        process_of(self.window())
    }
    fn traits(&self) -> Traits {
        Traits::default()
    }
    /// 現在按鍵會不會打進我們開的那份文件。每個鍵之前都會問；不確定就回 `false`。
    fn is_ready(&self) -> bool;
    /// 文字欄位目前的內容，包含還沒送出的組字區（例外見 [`Traits::shows_composition`]）。
    fn text(&self) -> Result<String, String>;
    /// 清空文字欄位（這時沒有組字區）。
    fn clear(&self) -> Result<(), String>;
    /// 把焦點移到密碼欄位，或移回文字欄位；之後 `text`、`clear` 都是指有焦點的那個。
    fn focus_password(&self, _on: bool) -> Result<(), String> {
        Err("這個宿主沒有密碼欄位".into())
    }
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
    /// 以系統管理員身分開啟（會跳 UAC）。
    pub elevated: bool,
}

pub const HOSTS: &[HostKind] = &[
    // 支援 TSF：重新轉換走宿主的介面。
    HostKind {
        name: "notepad",
        check: notepad::check,
        open: notepad::open,
        elevated: false,
    },
    // 不支援 TSF：重新轉換走退路。
    HostKind {
        name: "edit",
        check: edit::check,
        open: edit::open,
        elevated: false,
    },
    HostKind {
        name: "word",
        check: office::check_word,
        open: office::open_word,
        elevated: false,
    },
    HostKind {
        name: "powerpoint",
        check: office::check_powerpoint,
        open: office::open_powerpoint,
        elevated: false,
    },
    HostKind {
        name: "excel",
        check: office::check_excel,
        open: office::open_excel,
        elevated: false,
    },
    HostKind {
        name: "chrome",
        check: browser::check_chrome,
        open: browser::open_chrome,
        elevated: false,
    },
    HostKind {
        name: "edge",
        check: browser::check_edge,
        open: browser::open_edge,
        elevated: false,
    },
    HostKind {
        name: "firefox",
        check: browser::check_firefox,
        open: browser::open_firefox,
        elevated: false,
    },
    HostKind {
        name: "vscode",
        check: vscode::check,
        open: vscode::open,
        elevated: false,
    },
    HostKind {
        name: "terminal",
        check: console::check,
        open: console::open,
        elevated: false,
    },
    HostKind {
        name: "start",
        check: shell::check_start,
        open: shell::open_start,
        elevated: false,
    },
    HostKind {
        name: "settings",
        check: shell::check_settings,
        open: shell::open_settings,
        elevated: false,
    },
    // 提權的程式：文字服務要連得上一般權限的引擎。
    HostKind {
        name: "admin",
        check: edit::check_elevated,
        open: edit::open,
        elevated: true,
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

/// 看得見、類別是 `class` 而且 `accept` 的最上層視窗。`EnumWindows` 只列傳統桌面程式的視窗，
/// 找開始選單這類宿主裡的視窗要用這個。
pub fn find_window_of_class(class: PCWSTR, accept: impl Fn(HWND) -> bool) -> Option<HWND> {
    let mut last = None;
    loop {
        // SAFETY: 類別名稱以 NUL 結尾；`last` 關掉了就會失敗，下次再找。
        let window = unsafe { FindWindowExW(None, last, class, None) }.ok()?;
        // SAFETY: 只查詢。
        if unsafe { IsWindowVisible(window) }.as_bool() && accept(window) {
            return Some(window);
        }
        last = Some(window);
    }
}

/// `window` 的正中央沒有被別的視窗蓋住。
pub fn is_uncovered(window: HWND) -> bool {
    let mut r = RECT::default();
    // SAFETY: `r` 可寫；其餘只查詢。
    unsafe {
        GetWindowRect(window, &mut r).is_ok()
            && WindowFromPoint(POINT {
                x: (r.left + r.right) / 2,
                y: (r.top + r.bottom) / 2,
            }) == window
    }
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

    /// 有焦點的元素的 AutomationId；讀不到時是空的。
    pub fn focused_id(&self) -> String {
        // SAFETY: 只查詢。
        unsafe {
            self.0
                .GetFocusedElement()
                .and_then(|e| e.CurrentAutomationId())
        }
        .map(|id| String::from_utf16_lossy(&id))
        .unwrap_or_default()
    }

    /// 有焦點的元素屬於哪個程序；讀不到時是 0。
    pub fn focused_process(&self) -> u32 {
        // SAFETY: 只查詢。
        unsafe {
            self.0
                .GetFocusedElement()
                .and_then(|e| e.CurrentProcessId())
        }
        .map_or(0, |pid| pid as u32)
    }

    /// `window` 裡 `property`（AutomationId 或類別名稱）是 `value` 的元素的全文；沒有這個元素時
    /// 是 `None`。
    pub fn text_of(&self, window: HWND, property: UIA_PROPERTY_ID, value: &str) -> Option<String> {
        // SAFETY: 介面指標有效；只查詢。
        unsafe {
            let value = VARIANT::from(BSTR::from(value));
            let condition = self.0.CreatePropertyCondition(property, &value).ok()?;
            self.0
                .ElementFromHandle(window)
                .and_then(|root| root.FindFirst(TreeScope_Descendants, &condition))
                .and_then(|e| e.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId))
                .and_then(|p| p.DocumentRange())
                .and_then(|r| r.GetText(-1))
                .ok()
        }
        .map(|text| String::from_utf16_lossy(&text))
    }

    /// 有焦點的元素的全文，不含搜尋方塊自動補完的字：它是游標後面顏色不同的字，不是打進去的。
    pub fn focused_text(&self) -> Result<String, String> {
        // SAFETY: 只查詢；範圍都來自同一個元素。
        let read = || unsafe {
            let pattern = self
                .0
                .GetFocusedElement()?
                .GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)?;
            let all = pattern.DocumentRange()?;
            let color = |range: &IUIAutomationTextRange| {
                let value = range
                    .GetAttributeValue(UIA_ForegroundColorAttributeId)
                    .ok()?;
                i32::try_from(&value).ok()
            };
            if let Ok(caret) = pattern.GetSelection().and_then(|s| s.GetElement(0)) {
                let (typed, rest) = (all.Clone()?, all.Clone()?);
                typed.MoveEndpointByRange(
                    TextPatternRangeEndpoint_End,
                    &caret,
                    TextPatternRangeEndpoint_End,
                )?;
                rest.MoveEndpointByRange(
                    TextPatternRangeEndpoint_Start,
                    &caret,
                    TextPatternRangeEndpoint_End,
                )?;
                let empty = |range: &IUIAutomationTextRange| {
                    range.GetText(-1).is_ok_and(|text| text.is_empty())
                };
                if !empty(&typed) && !empty(&rest) && color(&typed) != color(&rest) {
                    return typed.GetText(-1);
                }
            }
            all.GetText(-1)
        };
        read()
            .map(|text| {
                String::from_utf16_lossy(&text)
                    .trim_end_matches('\r')
                    .to_owned()
            })
            .map_err(|e| format!("讀不到有焦點的欄位：{e}"))
    }

    /// 把焦點移到 `window` 裡 AutomationId 是 `id` 的元素。
    pub fn focus(&self, window: HWND, id: &str) -> Result<(), String> {
        // SAFETY: 介面指標有效；只移動焦點。
        unsafe {
            let id = VARIANT::from(BSTR::from(id));
            let condition = self
                .0
                .CreatePropertyCondition(UIA_AutomationIdPropertyId, &id);
            self.0
                .ElementFromHandle(window)
                .and_then(|root| root.FindFirst(TreeScope_Descendants, &condition?))
                .and_then(|e| e.SetFocus())
        }
        .map_err(|e| format!("移不了焦點：{e}"))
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
