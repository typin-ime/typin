//! 中英模式：存在 TSF 的全域 compartment。同一個桌面上的所有程式共用同一個值，
//! 在一個程式切到英文，換到別的程式也是英文；只存在記憶體裡，重新登入就回到中文。
//! 值改變時，每個程式裡的文字服務都會收到 `ITfCompartmentEventSink::OnChange`。
//!
//! 同時把狀態單向同步到這個執行緒的標準 TSF compartment（`GUID_COMPARTMENT_KEYBOARD_OPENCLOSE`
//! 與 `GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION`），讓傳統主控台（`conhost`）等
//! IMM32／CUAS 宿主知道輸入法處於開啟狀態並正確轉送按鍵。

use windows::Win32::System::Variant::{VARIANT, VT_I4};
use windows::Win32::UI::TextServices::{
    GUID_COMPARTMENT_EMPTYCONTEXT, GUID_COMPARTMENT_KEYBOARD_DISABLED,
    GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION, GUID_COMPARTMENT_KEYBOARD_OPENCLOSE,
    ITfCompartment, ITfCompartmentMgr, ITfContext, ITfThreadMgr, TF_CONVERSIONMODE_ALPHANUMERIC,
    TF_CONVERSIONMODE_FULLSHAPE, TF_CONVERSIONMODE_NATIVE, TF_CONVERSIONMODE_SYMBOL,
};
use windows_core::{GUID, Interface};

/// 這個輸入法自己的中英模式 compartment；值為非零的 VT_I4 表示英文模式。
pub const GUID_MODE: GUID = GUID::from_u128(0x6f3b2c1e_9a47_4d8b_b2e5_1c7d9e4a8f30);

/// 這個輸入法自己的全半形 compartment；值為非零的 VT_I4 表示全形英數。
pub const GUID_FULLWIDTH: GUID = GUID::from_u128(0x6f3b2c1e_9a47_4d8b_b2e5_1c7d9e4a8f31);

/// 這個執行緒看得到的全域 compartment；拿不到時狀態只存在這個程式裡。
pub fn compartment(thread_mgr: &ITfThreadMgr, guid: &GUID) -> Option<ITfCompartment> {
    // SAFETY: 介面指標有效；GUID 是常數。
    unsafe {
        thread_mgr
            .GetGlobalCompartment()
            .ok()?
            .GetCompartment(guid)
            .ok()
    }
}

/// 這個執行緒自己的標準 compartment（如 `OPENCLOSE` 與 `INPUTMODE_CONVERSION`）。
pub fn thread_compartment(thread_mgr: &ITfThreadMgr, guid: &GUID) -> Option<ITfCompartment> {
    let mgr: ITfCompartmentMgr = thread_mgr.cast().ok()?;
    // SAFETY: 介面指標有效；GUID 是常數。
    unsafe { mgr.GetCompartment(guid).ok() }
}

/// 宿主要求輸入法在 `context` 裡停用。Chrome 與 Electron 的密碼欄位只這樣表示，沒有
/// InputScope；沒有文字欄位取得焦點時也是這樣，所以不能當成一定是密碼欄位。
pub fn keyboard_disabled(context: &ITfContext) -> bool {
    let Ok(mgr) = context.cast::<ITfCompartmentMgr>() else {
        return false;
    };
    [
        GUID_COMPARTMENT_KEYBOARD_DISABLED,
        GUID_COMPARTMENT_EMPTYCONTEXT,
    ]
    .iter()
    // SAFETY: 介面指標有效；GUID 是常數。
    .any(|guid| unsafe { mgr.GetCompartment(guid) }.is_ok_and(|c| read(&c)))
}

/// 讀出 VT_I4 整數值；未設定（VT_EMPTY）或讀取失敗回傳 `None`。
pub fn read_i32(compartment: &ITfCompartment) -> Option<i32> {
    // SAFETY: 介面指標有效；只讀 VT_I4 對應的欄位。
    unsafe {
        let value = compartment.GetValue().ok()?;
        let inner = &value.Anonymous.Anonymous;
        (inner.vt == VT_I4).then_some(inner.Anonymous.lVal)
    }
}

/// 目前是不是英文模式；還沒有人設定過（剛登入）時是中文。
pub fn read(compartment: &ITfCompartment) -> bool {
    read_i32(compartment).is_some_and(|v| v != 0)
}

pub fn write_i32(compartment: &ITfCompartment, client_id: u32, val: i32) {
    let mut value = VARIANT::default();
    // SAFETY: 設定 VT_I4 與對應的整數欄位；介面指標有效。
    unsafe {
        let inner = &mut *value.Anonymous.Anonymous;
        inner.vt = VT_I4;
        inner.Anonymous.lVal = val;
        let _ = compartment.SetValue(client_id, &value);
    }
}

/// 只在目前值與 `val` 不同時寫入，避免無謂觸發通知。
pub fn write_i32_if_changed(compartment: &ITfCompartment, client_id: u32, val: i32) {
    if read_i32(compartment) != Some(val) {
        write_i32(compartment, client_id, val);
    }
}

pub fn write(compartment: &ITfCompartment, client_id: u32, english: bool) {
    write_i32(compartment, client_id, i32::from(english));
}

/// 標準 `GUID_COMPARTMENT_KEYBOARD_OPENCLOSE` 的值：
/// 密碼欄位關閉 IME（0）；一般使用時無論中英模式皆保持開啟（1），
/// 讓 `conhost` 等 CUAS 宿主在英文模式下仍把 `Shift` 交給文字服務切回中文。
pub const fn standard_open_status(password: bool) -> i32 {
    if password { 0 } else { 1 }
}

/// 標準 `GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION` 的位元旗標。
pub const fn standard_conversion_mode(english: bool, fullwidth: bool, password: bool) -> i32 {
    if password {
        return TF_CONVERSIONMODE_ALPHANUMERIC as i32;
    }
    let mut mode = if english {
        TF_CONVERSIONMODE_ALPHANUMERIC
    } else {
        TF_CONVERSIONMODE_NATIVE | TF_CONVERSIONMODE_SYMBOL
    };
    if fullwidth {
        mode |= TF_CONVERSIONMODE_FULLSHAPE;
    }
    mode as i32
}

/// 把目前模式單向同步到這個執行緒的標準 `OPENCLOSE` 與 `INPUTMODE_CONVERSION`。
pub fn sync_standard(
    thread_mgr: &ITfThreadMgr,
    client_id: u32,
    english: bool,
    fullwidth: bool,
    password: bool,
) {
    if let Some(open) = thread_compartment(thread_mgr, &GUID_COMPARTMENT_KEYBOARD_OPENCLOSE) {
        write_i32_if_changed(&open, client_id, standard_open_status(password));
    }
    if let Some(conv) =
        thread_compartment(thread_mgr, &GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION)
    {
        write_i32_if_changed(
            &conv,
            client_id,
            standard_conversion_mode(english, fullwidth, password),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_status_stays_open_outside_password_fields() {
        assert_eq!(standard_open_status(false), 1);
        assert_eq!(standard_open_status(true), 0);
    }

    #[test]
    fn conversion_mode_reflects_english_fullwidth_and_password() {
        let zh = (TF_CONVERSIONMODE_NATIVE | TF_CONVERSIONMODE_SYMBOL) as i32;
        let zh_full = (TF_CONVERSIONMODE_NATIVE
            | TF_CONVERSIONMODE_SYMBOL
            | TF_CONVERSIONMODE_FULLSHAPE) as i32;
        let en = TF_CONVERSIONMODE_ALPHANUMERIC as i32;
        let en_full = (TF_CONVERSIONMODE_ALPHANUMERIC | TF_CONVERSIONMODE_FULLSHAPE) as i32;

        assert_eq!(standard_conversion_mode(false, false, false), zh);
        assert_eq!(standard_conversion_mode(false, true, false), zh_full);
        assert_eq!(standard_conversion_mode(true, false, false), en);
        assert_eq!(standard_conversion_mode(true, true, false), en_full);
        // 密碼欄位強制半形英文，忽略原本的中英與全半形設定。
        assert_eq!(standard_conversion_mode(false, true, true), en);
        assert_eq!(standard_conversion_mode(true, true, true), en);
    }
}
