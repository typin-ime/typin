//! 這台電腦上可以拿來顯示候選字的字型；設定介面列出來給使用者選。

use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
    IDWriteFontCollection, IDWriteFontFamily, IDWriteLocalizedStrings,
};
use windows_core::{BOOL, PCWSTR, Result, w};

use crate::canvas::Factories;

/// 這些字都有，才算是繁體中文字型：常用的繁體字、台灣口語用字與注音。
const NEEDED: &str = "臺灣學習讓點體龜麼妳嗎喔囉裡廳檯鬱ㄅㄥ";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Font {
    /// 存在選項裡的名稱，換了 Windows 的顯示語言也找得到。
    pub family: String,
    /// 給人看的名稱。
    pub name: String,
}

/// 沒有選字型時用的，不必再列一次。
const SYSTEM: &str = "Microsoft JhengHei UI";

/// 有繁體中文字的字型，照名稱排；不含系統字型。
pub fn chinese() -> Result<Vec<Font>> {
    let factories = Factories::new()?;
    let mut fonts = Vec::new();
    // SAFETY: 輸出參數有效；索引都在範圍內。
    unsafe {
        let mut all: Option<IDWriteFontCollection> = None;
        factories.dwrite.GetSystemFontCollection(&mut all, false)?;
        let Some(all) = all else {
            return Ok(fonts);
        };
        for i in 0..all.GetFontFamilyCount() {
            // 壞掉的字型略過，其他的照列。
            let Ok(family) = all.GetFontFamily(i) else {
                continue;
            };
            if !has_chinese(&family).unwrap_or(false) {
                continue;
            }
            let Ok(names) = family.GetFamilyNames() else {
                continue;
            };
            let Some(stored) = name_in(&names, w!("en-us")) else {
                continue;
            };
            if stored == SYSTEM {
                continue;
            }
            fonts.push(Font {
                name: name_in(&names, w!("zh-tw")).unwrap_or_else(|| stored.clone()),
                family: stored,
            });
        }
    }
    fonts.sort_by(|a, b| a.name.cmp(&b.name));
    fonts.dedup();
    Ok(fonts)
}

unsafe fn has_chinese(family: &IDWriteFontFamily) -> Result<bool> {
    // SAFETY: 由呼叫端保證 `family` 有效。
    unsafe {
        let font = family.GetFirstMatchingFont(
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
        )?;
        for c in NEEDED.chars() {
            if !font.HasCharacter(c as u32)?.as_bool() {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// `locale` 的名稱；沒有的話用第一個。
unsafe fn name_in(names: &IDWriteLocalizedStrings, locale: PCWSTR) -> Option<String> {
    // SAFETY: 由呼叫端保證 `names` 有效；緩衝區比字串多一格放結尾的 0。
    unsafe {
        let (mut index, mut exists) = (0, BOOL(0));
        let found = names.FindLocaleName(locale, &mut index, &mut exists);
        if found.is_err() || !exists.as_bool() {
            index = 0;
        }
        let length = names.GetStringLength(index).ok()?;
        let mut text = vec![0u16; length as usize + 1];
        names.GetString(index, &mut text).ok()?;
        text.pop();
        String::from_utf16(&text).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_fonts_with_traditional_chinese_are_listed() {
        let fonts = chinese().unwrap();
        let has = |family: &str| fonts.iter().any(|f| f.family == family);
        // Windows 的基本中文字型；精簡過的系統可能沒有。
        if has("Microsoft JhengHei") {
            let jhenghei = fonts.iter().find(|f| f.family == "Microsoft JhengHei");
            assert_eq!(jhenghei.unwrap().name, "微軟正黑體");
        }
        assert!(!has("Segoe UI") && !has("Arial"));
    }
}
