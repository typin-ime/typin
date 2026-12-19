//! 組字區的 display attribute（D2）：TSF 只讓輸入法指定底線形狀，由宿主畫出來。
//! 三種底線各是一個 attribute；顏色全部交給宿主（跟隨宿主文字色）。

use std::sync::atomic::{AtomicUsize, Ordering};

use windows::Win32::Foundation::{E_INVALIDARG, E_NOTIMPL, FALSE, S_FALSE, TRUE};
use windows::Win32::UI::TextServices::{
    IEnumTfDisplayAttributeInfo, IEnumTfDisplayAttributeInfo_Impl, ITfDisplayAttributeInfo,
    ITfDisplayAttributeInfo_Impl, TF_ATTR_CONVERTED, TF_ATTR_INPUT, TF_ATTR_TARGET_CONVERTED,
    TF_CT_NONE, TF_DA_COLOR, TF_DISPLAYATTRIBUTE, TF_LS_DOT, TF_LS_SOLID,
};
use windows_core::{BSTR, Error, GUID, Result, implement};

use crate::present::Underline;

pub struct Attribute {
    pub guid: GUID,
    pub underline: Underline,
    description: &'static str,
}

/// 順序同 `index`。
pub const ATTRIBUTES: [Attribute; 3] = [
    Attribute {
        guid: GUID::from_u128(0x800d008a_c76f_4aa3_a78b_55bdc59eb845),
        underline: Underline::Dotted,
        description: "自動段落",
    },
    Attribute {
        guid: GUID::from_u128(0x17a543cd_211e_4d92_a03b_83e8126e4709),
        underline: Underline::Solid,
        description: "固定的段落",
    },
    Attribute {
        guid: GUID::from_u128(0xafd9efcb_47d4_415a_8e00_218df743624c),
        underline: Underline::Bold,
        description: "游標所在段",
    },
];

pub fn index(underline: Underline) -> usize {
    ATTRIBUTES
        .iter()
        .position(|a| a.underline == underline)
        .unwrap_or(0)
}

fn display_attribute(underline: Underline) -> TF_DISPLAYATTRIBUTE {
    let none = TF_DA_COLOR {
        r#type: TF_CT_NONE,
        ..Default::default()
    };
    let (style, bold, attr) = match underline {
        Underline::Dotted => (TF_LS_DOT, FALSE, TF_ATTR_INPUT),
        Underline::Solid => (TF_LS_SOLID, FALSE, TF_ATTR_CONVERTED),
        Underline::Bold => (TF_LS_SOLID, TRUE, TF_ATTR_TARGET_CONVERTED),
    };
    TF_DISPLAYATTRIBUTE {
        crText: none,
        crBk: none,
        lsStyle: style,
        fBoldLine: bold,
        crLine: none,
        bAttr: attr,
    }
}

pub fn find(guid: &GUID) -> Option<usize> {
    ATTRIBUTES.iter().position(|a| a.guid == *guid)
}

#[implement(ITfDisplayAttributeInfo)]
pub struct AttributeInfo(pub usize);

impl ITfDisplayAttributeInfo_Impl for AttributeInfo_Impl {
    fn GetGUID(&self) -> Result<GUID> {
        Ok(ATTRIBUTES[self.0].guid)
    }

    fn GetDescription(&self) -> Result<BSTR> {
        Ok(BSTR::from(ATTRIBUTES[self.0].description))
    }

    fn GetAttributeInfo(&self, pda: *mut TF_DISPLAYATTRIBUTE) -> Result<()> {
        if pda.is_null() {
            return Err(Error::from(E_INVALIDARG));
        }
        // SAFETY: 上面檢查過；TSF 給的是可寫的結構。
        unsafe { *pda = display_attribute(ATTRIBUTES[self.0].underline) };
        Ok(())
    }

    fn SetAttributeInfo(&self, _pda: *const TF_DISPLAYATTRIBUTE) -> Result<()> {
        Err(Error::from(E_NOTIMPL))
    }

    fn Reset(&self) -> Result<()> {
        Ok(())
    }
}

/// 列舉三個 attribute。`windows` 要求 COM 物件是 `Sync`，所以位置用原子變數。
#[implement(IEnumTfDisplayAttributeInfo)]
pub struct EnumAttributes(pub AtomicUsize);

impl IEnumTfDisplayAttributeInfo_Impl for EnumAttributes_Impl {
    fn Clone(&self) -> Result<IEnumTfDisplayAttributeInfo> {
        Ok(EnumAttributes(AtomicUsize::new(self.0.load(Ordering::Relaxed))).into())
    }

    fn Next(
        &self,
        count: u32,
        out: *mut Option<ITfDisplayAttributeInfo>,
        fetched: *mut u32,
    ) -> Result<()> {
        if out.is_null() {
            return Err(Error::from(E_INVALIDARG));
        }
        let mut n = 0;
        while n < count as usize {
            let i = self.0.fetch_add(1, Ordering::Relaxed);
            if i >= ATTRIBUTES.len() {
                self.0.store(ATTRIBUTES.len(), Ordering::Relaxed);
                break;
            }
            // SAFETY: 呼叫端保證 `out` 至少有 `count` 格。
            unsafe { out.add(n).write(Some(AttributeInfo(i).into())) };
            n += 1;
        }
        if !fetched.is_null() {
            // SAFETY: 不是空指標。
            unsafe { *fetched = n as u32 };
        }
        if n == count as usize {
            Ok(())
        } else {
            Err(Error::from(S_FALSE))
        }
    }

    fn Reset(&self) -> Result<()> {
        self.0.store(0, Ordering::Relaxed);
        Ok(())
    }

    fn Skip(&self, count: u32) -> Result<()> {
        let i = self.0.fetch_add(count as usize, Ordering::Relaxed);
        if i + count as usize <= ATTRIBUTES.len() {
            Ok(())
        } else {
            self.0.store(ATTRIBUTES.len(), Ordering::Relaxed);
            Err(Error::from(S_FALSE))
        }
    }
}
