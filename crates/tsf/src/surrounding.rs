//! 讀取宿主文件裡已經存在的文字：開始組字時游標前的文字（周邊文字），以及重新轉換時選取的文字
//! 與它前後的文字。
//!
//! 讀到的文字只經 IPC 送給引擎，不留在薄殼、不寫入任何檔案或紀錄（GLOSSARY、ADR 0007）。

use windows::Win32::System::Variant::VT_UNKNOWN;
use windows::Win32::UI::TextServices::{
    GUID_COMPARTMENT_TRANSITORYEXTENSION_PARENT, ITfCompartmentMgr, ITfContext, ITfDocumentMgr,
    ITfRange, ITfThreadMgr, TF_ANCHOR_END, TF_ANCHOR_START, TS_SS_TRANSITORY,
};
use windows_core::Interface;

use crate::link::Target;
use crate::password;

/// 往前、往後各最多讀幾個 UTF-16 單位；引擎端另有以字計的上限（`ime_core::rerank`）。
/// 要比一次組字的 40 個字長，選取剛送出那一段的一部分時，引擎才認得出整段。
const MAX_UNITS: usize = 128;

/// 在唯讀編輯工作階段裡讀取插入點（有選取時是選取範圍的開頭）之前的文字。
/// 密碼欄位與不提供文字的宿主回傳空字串。
pub fn read(ec: u32, context: &ITfContext) -> String {
    if password::from_context(ec, context) || password::from_focused_hwnd() {
        return String::new();
    }
    password::query_range(ec, context).map_or_else(String::new, |r| text_before(ec, &r))
}

/// `range` 開頭之前的文字。
fn text_before(ec: u32, range: &ITfRange) -> String {
    // SAFETY: 在編輯工作階段 `ec` 之內；`range` 是複製出來的。
    text_of(ec, range, |range| unsafe {
        range.Collapse(ec, TF_ANCHOR_START)?;
        range.ShiftStart(ec, -(MAX_UNITS as i32), &mut 0, std::ptr::null())
    })
}

/// `range` 結尾之後的文字。
fn text_after(ec: u32, range: &ITfRange) -> String {
    // SAFETY: 同上。
    text_of(ec, range, |range| unsafe {
        range.Collapse(ec, TF_ANCHOR_END)?;
        range.ShiftEnd(ec, MAX_UNITS as i32, &mut 0, std::ptr::null())
    })
}

/// 複製 `range`、以 `shift` 移動後讀出的文字；不動宿主的選取。讀不到時是空的。
fn text_of(
    ec: u32,
    range: &ITfRange,
    shift: impl FnOnce(&ITfRange) -> windows_core::Result<()>,
) -> String {
    let mut buf = [0u16; MAX_UNITS];
    let mut len = 0u32;
    // SAFETY: 在編輯工作階段 `ec` 之內；緩衝區有效。
    let read = unsafe {
        range.Clone().and_then(|range| {
            shift(&range)?;
            range.GetText(ec, 0, &mut buf, &mut len)
        })
    };
    match read {
        Ok(()) => clean(&buf[..(len as usize).min(MAX_UNITS)]),
        Err(_) => String::new(),
    }
}

/// 要重新轉換的文字，以及它在文件裡的範圍；沒有選取時範圍是 `None`，改用插入點之前的文字。
/// `given` 是宿主指定的範圍，空的就看目前的選取。密碼欄位回傳 `None`。
pub fn target(
    ec: u32,
    context: &ITfContext,
    given: Option<&ITfRange>,
) -> Option<(Target, Option<ITfRange>)> {
    if password::from_context(ec, context) || password::from_focused_hwnd() {
        return None;
    }
    let range = match given.filter(|r| !is_empty(ec, r)) {
        // SAFETY: 介面指標有效；複製一份，不動宿主給的範圍。
        Some(range) => unsafe { range.Clone() }.ok()?,
        None => password::query_range(ec, context)?,
    };
    let before = text_before(ec, &range);
    if is_empty(ec, &range) {
        let target = Target {
            before,
            ..Target::default()
        };
        return Some((target, None));
    }
    // 引擎一次最多收 40 個字：讀滿還有剩的一定超過，會被它拒絕，不必整段讀完。
    let mut buf = [0u16; MAX_UNITS];
    let mut len = 0u32;
    // SAFETY: 在編輯工作階段 `ec` 之內；緩衝區有效。
    unsafe { range.GetText(ec, 0, &mut buf, &mut len) }.ok()?;
    let units = &buf[..(len as usize).min(MAX_UNITS)];
    let line_break = trailing_line_break(units);
    if units.len() < MAX_UNITS && line_break > 0 {
        let mut moved = 0;
        // SAFETY: 同上；這是複製出來的範圍。
        unsafe { range.ShiftEnd(ec, -(line_break as i32), &mut moved, std::ptr::null()) }.ok()?;
    }
    let target = Target {
        before,
        selected: String::from_utf16_lossy(&units[..units.len() - line_break]),
        after: text_after(ec, &range),
    };
    Some((target, Some(range)))
}

fn is_empty(ec: u32, range: &ITfRange) -> bool {
    // SAFETY: 在編輯工作階段 `ec` 之內。
    unsafe { range.IsEmpty(ec) }.is_ok_and(|e| e.as_bool())
}

/// 結尾的換行有幾個單位。整行選取（連按三下）常常連著換行，轉換時不必管它；
/// 只選了換行時不算，免得變成沒有選取。
fn trailing_line_break(units: &[u16]) -> usize {
    let is_break = |u: &&u16| [u16::from(b'\r'), u16::from(b'\n')].contains(u);
    let n = units.iter().rev().take_while(is_break).count();
    if n == units.len() { 0 } else { n }
}

/// 範圍裡的文字是不是剛好 `text`；宿主用哪一種換行都算一樣。
pub fn contains_exactly(ec: u32, range: &ITfRange, text: &str) -> bool {
    // 多留一格：宿主給的比要求的多時也看得出來。
    let mut buf = vec![0u16; units_with_crlf(text) + 1];
    let mut len = 0u32;
    // SAFETY: 在編輯工作階段 `ec` 之內；緩衝區有效。
    let read = unsafe { range.GetText(ec, 0, &mut buf, &mut len) };
    let found = buf
        .get(..len as usize)
        .and_then(|b| String::from_utf16(b).ok());
    read.is_ok() && found.is_some_and(|found| unify_line_breaks(&found) == unify_line_breaks(text))
}

/// 換行統一成 `\n`。
fn unify_line_breaks(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// 換行全寫成 CRLF 時有幾個 UTF-16 單位。
fn units_with_crlf(text: &str) -> usize {
    let text = unify_line_breaks(text);
    text.encode_utf16().count() + text.matches('\n').count()
}

/// 傳統的 `EDIT` 之類不支援 TSF 的控制項，按鍵用的是一份只有組字區的暫時文件；真正的文字
/// 在它的父文件。`context` 是暫時文件而且有父文件時，回傳父文件的情境。
pub fn parent(context: &ITfContext) -> Option<ITfContext> {
    // SAFETY: 介面指標有效；VARIANT 的欄位依 `vt` 讀取。
    unsafe {
        let compartments: ITfCompartmentMgr = context.GetDocumentMgr().ok()?.cast().ok()?;
        let value = compartments
            .GetCompartment(&GUID_COMPARTMENT_TRANSITORYEXTENSION_PARENT)
            .ok()?
            .GetValue()
            .ok()?;
        let inner = &value.Anonymous.Anonymous;
        if inner.vt != VT_UNKNOWN {
            return None;
        }
        let parent: ITfDocumentMgr = inner.Anonymous.punkVal.as_ref()?.cast().ok()?;
        parent.GetTop().ok()
    }
}

/// `context` 是 Windows 替不支援 TSF 的控制項開的暫時文件。重新轉換時它的父文件會暫時拿掉，
/// 這時 [`parent`] 看不出來。
pub fn is_transitory(context: &ITfContext) -> bool {
    // SAFETY: 介面指標有效。
    unsafe { context.GetStatus() }.is_ok_and(|s| s.dwStaticFlags & TS_SS_TRANSITORY != 0)
}

/// [`parent`] 反過來：`context` 是父文件時，回傳按鍵用的那份暫時文件的情境。
pub fn transitory(thread_mgr: &ITfThreadMgr, context: &ITfContext) -> Option<ITfContext> {
    // SAFETY: 介面指標有效；列舉完時 `document` 是空的。
    unsafe {
        let documents = thread_mgr.EnumDocumentMgrs().ok()?;
        loop {
            let mut document = [None];
            documents.Next(&mut document, &mut 0).ok()?;
            let [document] = document;
            let Ok(typing) = document?.GetTop() else {
                continue;
            };
            if parent(&typing).is_some_and(|p| p.as_raw() == context.as_raw()) {
                return Some(typing);
            }
        }
    }
}

/// 插入點之前剛好是 `text` 時，回傳涵蓋它的範圍。
pub fn range_before_caret(ec: u32, context: &ITfContext, text: &str) -> Option<ITfRange> {
    let selection = password::query_range(ec, context)?;
    // 宿主可能把一個換行存成一個或兩個單位。
    let lengths = [
        unify_line_breaks(text).encode_utf16().count(),
        units_with_crlf(text),
    ];
    // SAFETY: 在編輯工作階段 `ec` 之內；只移動複製出來的範圍，不動宿主的選取。
    lengths.into_iter().find_map(|units| unsafe {
        let range = selection.Clone().ok()?;
        range.Collapse(ec, TF_ANCHOR_START).ok()?;
        let mut moved = 0;
        range
            .ShiftStart(ec, -(units as i32), &mut moved, std::ptr::null())
            .ok()?;
        contains_exactly(ec, &range, text).then_some(range)
    })
}

/// 轉成 UTF-8：丟掉開頭被切成一半的字元與嵌入物件的佔位字元，換行統一成 `\n`。
fn clean(units: &[u16]) -> String {
    let units = match units {
        [0xDC00..=0xDFFF, rest @ ..] => rest,
        _ => units,
    };
    unify_line_breaks(&String::from_utf16_lossy(units)).replace(['\0', '\u{FFFC}', '\u{FFFD}'], "")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn a_character_cut_in_half_at_the_front_is_dropped() {
        let units = utf16("𠀀版本");
        assert_eq!(clean(&units), "𠀀版本");
        assert_eq!(clean(&units[1..]), "版本");
    }

    #[test]
    fn embedded_objects_are_dropped_and_line_breaks_unified() {
        assert_eq!(clean(&utf16("一\r二\r\n三\u{FFFC}四\0")), "一\n二\n三四");
        assert_eq!(clean(&[]), "");
    }

    #[test]
    fn a_sent_line_break_may_take_one_or_two_units() {
        assert_eq!(unify_line_breaks("一\r\n二\r三\n"), "一\n二\n三\n");
        for text in ["一\n二", "一\r二", "一\r\n二"] {
            assert_eq!(units_with_crlf(text), 4);
        }
    }

    #[test]
    fn a_line_break_at_the_end_of_the_selection_is_left_alone() {
        for (text, expected) in [("版本", 0), ("版本\r\n", 2), ("版\r本\r", 1), ("\r\n", 0)] {
            assert_eq!(trailing_line_break(&utf16(text)), expected, "{text:?}");
        }
    }
}
