//! 讀取游標前已經存在的文字（周邊文字），開始組字時交給引擎當作重排的上下文。
//!
//! 讀到的文字只經 IPC 送給引擎，不留在薄殼、不寫入任何檔案或紀錄（GLOSSARY、ADR 0007）。

use windows::Win32::UI::TextServices::{ITfContext, ITfRange, TF_ANCHOR_START};

use crate::password;

/// 最多往前讀幾個 UTF-16 單位；引擎端另有以字計的上限（`ime_core::rerank`）。
const MAX_UNITS: usize = 128;

/// 在唯讀編輯工作階段裡讀取插入點（有選取時是選取範圍的開頭）之前的文字。
/// 密碼欄位與不提供文字的宿主回傳空字串。
pub fn read(ec: u32, context: &ITfContext) -> String {
    if password::from_context(ec, context) || password::from_focused_hwnd() {
        return String::new();
    }
    let Some(selection) = password::query_range(ec, context) else {
        return String::new();
    };
    let mut buf = [0u16; MAX_UNITS];
    let mut len = 0u32;
    // SAFETY: 在編輯工作階段 `ec` 之內；只移動複製出來的範圍，不動宿主的選取。
    let read = unsafe {
        selection.Clone().and_then(|range| {
            range.Collapse(ec, TF_ANCHOR_START)?;
            let mut moved = 0;
            range.ShiftStart(ec, -(MAX_UNITS as i32), &mut moved, std::ptr::null())?;
            range.GetText(ec, 0, &mut buf, &mut len)
        })
    };
    match read {
        Ok(()) => clean(&buf[..(len as usize).min(MAX_UNITS)]),
        Err(_) => String::new(),
    }
}

/// 重新轉換用：沒有選取文字時，插入點之前的文字。有選取時回傳 `None`。
pub fn before_caret(ec: u32, context: &ITfContext) -> Option<String> {
    let selection = password::query_range(ec, context)?;
    // SAFETY: 在編輯工作階段 `ec` 之內。
    let empty = unsafe { selection.IsEmpty(ec) }.is_ok_and(|e| e.as_bool());
    empty.then(|| read(ec, context))
}

/// 插入點之前剛好是 `text` 時，回傳涵蓋它的範圍。
pub fn range_before_caret(ec: u32, context: &ITfContext, text: &str) -> Option<ITfRange> {
    let expected: Vec<u16> = text.encode_utf16().collect();
    let selection = password::query_range(ec, context)?;
    // 多留一格：宿主給的比要求的多時也看得出來。
    let mut buf = vec![0u16; expected.len() + 1];
    let mut len = 0u32;
    // SAFETY: 在編輯工作階段 `ec` 之內；只移動複製出來的範圍，不動宿主的選取。
    unsafe {
        let range = selection.Clone().ok()?;
        range.Collapse(ec, TF_ANCHOR_START).ok()?;
        let mut moved = 0;
        range
            .ShiftStart(ec, -(expected.len() as i32), &mut moved, std::ptr::null())
            .ok()?;
        range.GetText(ec, 0, &mut buf, &mut len).ok()?;
        (buf.get(..len as usize) == Some(&expected[..])).then_some(range)
    }
}

/// 轉成 UTF-8：丟掉開頭被切成一半的字元與嵌入物件的佔位字元，換行統一成 `\n`。
fn clean(units: &[u16]) -> String {
    let units = match units {
        [0xDC00..=0xDFFF, rest @ ..] => rest,
        _ => units,
    };
    String::from_utf16_lossy(units)
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace(['\0', '\u{FFFC}', '\u{FFFD}'], "")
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
}
