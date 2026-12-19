//! 中英模式：存在 TSF 的全域 compartment。同一個桌面上的所有程式共用同一個值，
//! 在一個程式切到英文，換到別的程式也是英文；只存在記憶體裡，重新登入就回到中文。
//! 值改變時，每個程式裡的文字服務都會收到 `ITfCompartmentEventSink::OnChange`。

use windows::Win32::System::Variant::{VARIANT, VT_I4};
use windows::Win32::UI::TextServices::{ITfCompartment, ITfThreadMgr};
use windows_core::GUID;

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

/// 目前是不是英文模式；還沒有人設定過（剛登入）時是中文。
pub fn read(compartment: &ITfCompartment) -> bool {
    // SAFETY: 介面指標有效；只讀 VT_I4 對應的欄位。
    unsafe {
        let Ok(value) = compartment.GetValue() else {
            return false;
        };
        let inner = &value.Anonymous.Anonymous;
        inner.vt == VT_I4 && inner.Anonymous.lVal != 0
    }
}

pub fn write(compartment: &ITfCompartment, client_id: u32, english: bool) {
    let mut value = VARIANT::default();
    // SAFETY: 設定 VT_I4 與對應的整數欄位；介面指標有效。
    unsafe {
        let inner = &mut *value.Anonymous.Anonymous;
        inner.vt = VT_I4;
        inner.Anonymous.lVal = i32::from(english);
        let _ = compartment.SetValue(client_id, &value);
    }
}
