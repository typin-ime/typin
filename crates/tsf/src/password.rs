//! 偵測焦點是否在密碼欄位。
//!
//! 兩種來源互補：
//! - 現代程式（Firefox、UWP、WPF、Office）透過 TSF 的 `GUID_PROP_INPUTSCOPE`
//!   宣告 `IS_PASSWORD` 或 PIN 類別。
//! - 傳統 Win32 Edit / RichEdit 密碼欄位不一定帶 InputScope，改查視窗樣式 `ES_PASSWORD`
//!   與 `EM_GETPASSWORDCHAR`。
//!
//! Chrome 與 Electron 的密碼欄位兩種都沒有，只要求停用輸入法，見 `mode::keyboard_disabled`。

use std::mem::ManuallyDrop;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::System::Variant::VT_UNKNOWN;
use windows::Win32::UI::TextServices::{
    GUID_PROP_INPUTSCOPE, IS_ALPHANUMERIC_PIN, IS_ALPHANUMERIC_PIN_SET, IS_NUMERIC_PASSWORD,
    IS_NUMERIC_PIN, IS_PASSWORD, ITfContext, ITfInputScope, ITfRange, ITfReadOnlyProperty,
    InputScope, TF_DEFAULT_SELECTION, TF_SELECTION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GUITHREADINFO, GWL_STYLE, GetClassNameW, GetGUIThreadInfo, GetWindowLongW, SendMessageW,
};
use windows_core::Interface;

const ES_PASSWORD: u32 = 0x0020;
const EM_GETPASSWORDCHAR: u32 = 0x00D2;

/// 這個 InputScope 是不是密碼或 PIN 欄位。
pub fn is_password_scope(scope: InputScope) -> bool {
    matches!(
        scope,
        IS_PASSWORD
            | IS_NUMERIC_PASSWORD
            | IS_NUMERIC_PIN
            | IS_ALPHANUMERIC_PIN
            | IS_ALPHANUMERIC_PIN_SET
    )
}

/// 檢查目前執行緒的焦點視窗是不是 Win32 Edit / RichEdit 密碼欄位。
pub fn from_focused_hwnd() -> bool {
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: 結構大小正確；查詢的是目前執行緒。
    let ok = unsafe { GetGUIThreadInfo(GetCurrentThreadId(), &mut info).is_ok() };
    if !ok || info.hwndFocus.is_invalid() {
        return false;
    }
    is_password_hwnd(info.hwndFocus)
}

fn is_password_hwnd(hwnd: HWND) -> bool {
    let mut buf = [0u16; 64];
    // SAFETY: 緩衝區可寫，hwnd 是同執行緒的有效視窗。
    let len = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    if len == 0 {
        return false;
    }
    let class = String::from_utf16_lossy(&buf[..len]);
    let is_edit =
        class.eq_ignore_ascii_case("edit") || class.to_ascii_lowercase().starts_with("richedit");
    if !is_edit {
        return false;
    }
    // SAFETY: Edit / RichEdit 視窗支援 GWL_STYLE 與 EM_GETPASSWORDCHAR。
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        if style & ES_PASSWORD != 0 {
            return true;
        }
        SendMessageW(hwnd, EM_GETPASSWORDCHAR, Some(WPARAM(0)), Some(LPARAM(0))).0 != 0
    }
}

/// 在唯讀編輯工作階段裡檢查 `context` 的 InputScope 是不是密碼欄位。
pub fn from_context(ec: u32, context: &ITfContext) -> bool {
    let Some(range) = query_range(ec, context) else {
        return false;
    };
    // SAFETY: 在編輯工作階段 `ec` 之內。
    unsafe {
        if let Ok(prop) = context.GetAppProperty(&GUID_PROP_INPUTSCOPE) {
            if property_is_password(ec, &prop, &range) {
                return true;
            }
        }
        if let Ok(prop) = context.GetProperty(&GUID_PROP_INPUTSCOPE) {
            let ro: ITfReadOnlyProperty = prop.into();
            if property_is_password(ec, &ro, &range) {
                return true;
            }
        }
    }
    false
}

/// 目前的選取範圍（沒有選取時是插入點）；宿主說不出來時退而用文件開頭。
pub(crate) fn query_range(ec: u32, context: &ITfContext) -> Option<ITfRange> {
    // SAFETY: 在編輯工作階段 `ec` 之內；選取範圍用完後釋放。
    unsafe {
        let mut selection = [TF_SELECTION::default()];
        let mut fetched = 0;
        if context
            .GetSelection(ec, TF_DEFAULT_SELECTION, &mut selection, &mut fetched)
            .is_ok()
            && fetched > 0
        {
            let [first] = selection;
            if let Some(range) = ManuallyDrop::into_inner(first.range) {
                return Some(range);
            }
        }
        context.GetStart(ec).ok()
    }
}

fn property_is_password(ec: u32, prop: &ITfReadOnlyProperty, range: &ITfRange) -> bool {
    // SAFETY: 在編輯工作階段 `ec` 之內；GetInputScopes 配出的陣列以 CoTaskMemFree 釋放。
    unsafe {
        let Ok(value) = prop.GetValue(ec, range) else {
            return false;
        };
        let inner = &value.Anonymous.Anonymous;
        if inner.vt != VT_UNKNOWN {
            return false;
        }
        let Some(unknown) = inner.Anonymous.punkVal.as_ref() else {
            return false;
        };
        let Ok(scope) = unknown.cast::<ITfInputScope>() else {
            return false;
        };
        let mut ptr = std::ptr::null_mut();
        let mut count = 0u32;
        if scope.GetInputScopes(&mut ptr, &mut count).is_err() || ptr.is_null() {
            return false;
        }
        let scopes = std::slice::from_raw_parts(ptr, count as usize);
        let found = scopes.iter().copied().any(is_password_scope);
        CoTaskMemFree(Some(ptr.cast()));
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::TextServices::{IS_DEFAULT, IS_EMAIL_SMTPEMAILADDRESS};

    #[test]
    fn password_and_pin_input_scopes_are_detected() {
        assert!(is_password_scope(IS_PASSWORD));
        assert!(is_password_scope(IS_NUMERIC_PASSWORD));
        assert!(is_password_scope(IS_NUMERIC_PIN));
        assert!(is_password_scope(IS_ALPHANUMERIC_PIN));
        assert!(is_password_scope(IS_ALPHANUMERIC_PIN_SET));
        assert!(!is_password_scope(IS_DEFAULT));
        assert!(!is_password_scope(IS_EMAIL_SMTPEMAILADDRESS));
    }
}
