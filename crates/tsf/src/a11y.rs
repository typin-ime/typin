//! UI Automation（UIA）無障礙支援，讓 NVDA 等螢幕報讀器能讀出組字區內容、
//! 目前選取的候選與頁次。
//!
//! 實作方式：
//! 1. 候選窗視窗提供 `IRawElementProviderSimple`（透過 `WM_GETOBJECT` 回傳），
//!    讓 UIA 樹能識別候選清單與名稱。
//! 2. 僅在 `UiaClientsAreListening()` 為真（有螢幕報讀器監聽）時，透過
//!    `UiaRaiseNotificationEvent` 送出組字區與候選選取通知；沒有螢幕報讀器時零額外開銷。

use std::sync::Mutex;

use ime_protocol::{CandidateLayout, CandidateList, Lookup, Notice, Preedit};
use windows::Win32::Foundation::{HWND, S_OK, VARIANT_BOOL};
use windows::Win32::System::Variant::{VARIANT, VT_BOOL, VT_BSTR, VT_I4};
use windows::Win32::UI::Accessibility::{
    IRawElementProviderSimple, IRawElementProviderSimple_Impl, NotificationKind_ActionCompleted,
    NotificationProcessing, NotificationProcessing_ImportantAll, NotificationProcessing_MostRecent,
    Polite, ProviderOptions, ProviderOptions_ServerSideProvider, ProviderOptions_UseComThreading,
    UIA_ControlTypePropertyId, UIA_IsContentElementPropertyId, UIA_IsControlElementPropertyId,
    UIA_ListControlTypeId, UIA_LiveSettingPropertyId, UIA_NamePropertyId, UIA_PATTERN_ID,
    UIA_PROPERTY_ID, UiaClientsAreListening, UiaHostProviderFromHwnd, UiaRaiseNotificationEvent,
};
use windows_core::{BSTR, ComObject, Error, IUnknown, Result, implement};

/// 產生螢幕報讀器朗讀候選窗用的文字：包含頁內編號、目前選取項與頁次（多頁時）。
pub fn candidate_announcement(list: &CandidateList) -> Option<String> {
    let item = list.items.get(list.selected as usize)?;
    let page_size = list.page_size.max(1);
    let page = list.selected / page_size + 1;
    let total_pages = (list.items.len() as u32).div_ceil(page_size).max(1);
    let pos = list.selected % page_size + 1;

    let prefix = match &list.layout {
        CandidateLayout::Words => String::new(),
        CandidateLayout::SymbolCategories => "符號分類，".to_owned(),
        CandidateLayout::SymbolGrid { title } | CandidateLayout::EmojiGrid { title } => {
            format!("{title}，")
        }
    };
    let text = if matches!(list.layout, CandidateLayout::SymbolCategories) && !item.hint.is_empty()
    {
        format!("{} {}", item.text, item.hint)
    } else if matches!(list.layout, CandidateLayout::EmojiGrid { .. }) {
        // 顏文字一個個符號唸出來聽不懂，emoji 各家唸法不同：一律唸我們的名稱。
        item.hint.clone()
    } else if item.demoted {
        format!("{}，不再優先選", item.text)
    } else {
        item.text.clone()
    };
    if total_pages > 1 {
        Some(format!(
            "{prefix}第 {pos} 項，{text}，第 {page} 頁，共 {total_pages} 頁"
        ))
    } else {
        Some(format!("{prefix}第 {pos} 項，{text}"))
    }
}

/// 在候選窗按 Shift+Delete 之後，螢幕報讀器朗讀的結果（mockup `dont-2d`）。
pub fn notice_announcement(notice: &Notice) -> String {
    match notice {
        Notice::Rejected(word) => format!("{word}，不再優先選"),
        Notice::RejectedHere(word) => format!("{word}，這一句不選"),
        Notice::Restored(word) => format!("{word}，已復原"),
        Notice::Removed(word) => format!("{word}，已刪除你加的詞"),
    }
}

/// 螢幕報讀器朗讀的讀音列（mockup `look-5a`）。
pub fn lookup_announcement(lookup: &Lookup) -> String {
    let readings = lookup.readings.iter().map(|r| {
        if r.example.is_empty() {
            r.zhuyin.clone()
        } else {
            format!("{}，如{}", r.zhuyin, r.example)
        }
    });
    let readings: Vec<String> = readings.collect();
    format!("{}，讀 {}", lookup.text, readings.join("；也讀 "))
}

/// 產生螢幕報讀器朗讀組字區用的文字；組字區為空時回傳 `None`。
pub fn preedit_announcement(preedit: &Preedit) -> Option<String> {
    let display = preedit.display();
    if display.is_empty() {
        None
    } else if preedit.selected {
        Some(format!("{display}，已選取"))
    } else {
        Some(display)
    }
}

#[implement(IRawElementProviderSimple)]
pub struct CandidateUiaProvider {
    hwnd: isize,
    name: Mutex<String>,
}

impl CandidateUiaProvider {
    pub fn new(hwnd: HWND) -> Self {
        Self {
            hwnd: hwnd.0 as isize,
            name: Mutex::new("候選窗".to_owned()),
        }
    }

    pub fn set_name(&self, text: &str) {
        if let Ok(mut name) = self.name.lock() {
            name.clear();
            name.push_str(text);
        }
    }

    fn hwnd(&self) -> HWND {
        HWND(self.hwnd as *mut std::ffi::c_void)
    }
}

impl IRawElementProviderSimple_Impl for CandidateUiaProvider_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions(
            ProviderOptions_ServerSideProvider.0 | ProviderOptions_UseComThreading.0,
        ))
    }

    fn GetPatternProvider(&self, _patternid: UIA_PATTERN_ID) -> Result<IUnknown> {
        // UIA 規格：不支援的 pattern 回傳 S_OK 且輸出指標為 NULL。
        Err(Error::from(S_OK))
    }

    #[allow(non_upper_case_globals)]
    fn GetPropertyValue(&self, propertyid: UIA_PROPERTY_ID) -> Result<VARIANT> {
        match propertyid {
            UIA_ControlTypePropertyId => Ok(variant_i4(UIA_ListControlTypeId.0)),
            UIA_LiveSettingPropertyId => Ok(variant_i4(Polite.0)),
            UIA_IsContentElementPropertyId | UIA_IsControlElementPropertyId => {
                Ok(variant_bool(true))
            }
            UIA_NamePropertyId => {
                let name = self
                    .name
                    .lock()
                    .map(|s| s.clone())
                    .unwrap_or_else(|_| "候選窗".to_owned());
                Ok(variant_bstr(&name))
            }
            _ => Ok(VARIANT::default()),
        }
    }

    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        // SAFETY: `self.hwnd` 在候選窗存活期間有效；Drop 會先呼叫 UiaDisconnectProvider。
        unsafe { UiaHostProviderFromHwnd(self.hwnd()) }
    }
}

/// 透過 UIA 通知事件播報組字區與候選窗變化，並過濾重複內容。
#[derive(Default)]
pub struct Announcer {
    last_candidate: Option<String>,
    /// 讀音列開著候選窗時只念一次。
    last_lookup: Option<String>,
    last_preedit: Option<String>,
}

impl Announcer {
    pub fn announce_candidate(
        &mut self,
        provider: &ComObject<CandidateUiaProvider>,
        list: &CandidateList,
    ) {
        let Some(text) = candidate_announcement(list) else {
            return;
        };
        let lookup = list.lookup.as_ref().map(lookup_announcement);
        if lookup != self.last_lookup {
            if let Some(text) = &lookup {
                // 緊接著就會朗讀選取的候選；這一句不能被它蓋掉。
                raise_notification(
                    provider,
                    text,
                    "TypinLookup",
                    NotificationProcessing_ImportantAll,
                );
            }
            self.last_lookup = lookup;
        }
        provider.set_name(&text);
        if self.last_candidate.as_deref() == Some(text.as_str()) {
            return;
        }
        self.last_candidate = Some(text.clone());
        raise_notification(
            provider,
            &text,
            "TypinCandidate",
            NotificationProcessing_MostRecent,
        );
    }

    pub fn announce_preedit(
        &mut self,
        provider: &ComObject<CandidateUiaProvider>,
        preedit: &Preedit,
    ) {
        let Some(text) = preedit_announcement(preedit) else {
            self.last_preedit = None;
            return;
        };
        if self.last_preedit.as_deref() == Some(text.as_str()) {
            return;
        }
        self.last_preedit = Some(text.clone());
        raise_notification(
            provider,
            &text,
            "TypinPreedit",
            NotificationProcessing_MostRecent,
        );
    }

    pub fn announce_notice(&self, provider: &ComObject<CandidateUiaProvider>, notice: &Notice) {
        // 緊接著就會朗讀新的選取項；這一句不能被它蓋掉。
        raise_notification(
            provider,
            &notice_announcement(notice),
            "TypinNotice",
            NotificationProcessing_ImportantAll,
        );
    }

    pub fn clear_candidate(&mut self) {
        self.last_candidate = None;
        self.last_lookup = None;
    }

    pub fn clear_preedit(&mut self) {
        self.last_preedit = None;
    }
}

fn raise_notification(
    provider: &ComObject<CandidateUiaProvider>,
    text: &str,
    activity_id: &str,
    processing: NotificationProcessing,
) {
    // SAFETY: 無前置條件；沒有 UIA 用戶端監聽時直接略過以維持零額外延遲。
    if !unsafe { UiaClientsAreListening().as_bool() } {
        return;
    }
    let iface: IRawElementProviderSimple = provider.to_interface();
    // SAFETY: `iface` 為有效的 server-side UIA provider。
    let _ = unsafe {
        UiaRaiseNotificationEvent(
            &iface,
            NotificationKind_ActionCompleted,
            processing,
            &BSTR::from(text),
            &BSTR::from(activity_id),
        )
    };
}

fn variant_i4(val: i32) -> VARIANT {
    let mut v = VARIANT::default();
    // SAFETY: 設定 VT_I4 與 lVal。
    unsafe {
        let inner = &mut *v.Anonymous.Anonymous;
        inner.vt = VT_I4;
        inner.Anonymous.lVal = val;
    }
    v
}

fn variant_bool(val: bool) -> VARIANT {
    let mut v = VARIANT::default();
    // SAFETY: 設定 VT_BOOL 與 boolVal。
    unsafe {
        let inner = &mut *v.Anonymous.Anonymous;
        inner.vt = VT_BOOL;
        inner.Anonymous.boolVal = VARIANT_BOOL::from(val);
    }
    v
}

fn variant_bstr(val: &str) -> VARIANT {
    let mut v = VARIANT::default();
    // SAFETY: 設定 VT_BSTR 與 bstrVal（由 VARIANT::drop 釋放）。
    unsafe {
        let inner = &mut *v.Anonymous.Anonymous;
        inner.vt = VT_BSTR;
        inner.Anonymous.bstrVal = std::mem::ManuallyDrop::new(BSTR::from(val));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use ime_protocol::{Candidate, PreeditSegment, Reading};

    #[test]
    fn formats_candidate_announcement_with_page_info() {
        let items: Vec<Candidate> = (0..12)
            .map(|i| Candidate {
                text: format!("詞{i}"),
                hint: String::new(),
                start: 0,
                syllables: 2,
                demoted: false,
            })
            .collect();
        let list = CandidateList {
            items,
            selected: 10,
            page_size: 10,
            layout: CandidateLayout::Words,
            lookup: None,
        };
        assert_eq!(
            candidate_announcement(&list).as_deref(),
            Some("第 1 項，詞10，第 2 頁，共 2 頁")
        );
    }

    #[test]
    fn formats_symbol_grid_and_single_page_announcements() {
        let list = CandidateList {
            items: vec![Candidate {
                text: "→".into(),
                hint: String::new(),
                start: 0,
                syllables: 0,
                demoted: false,
            }],
            selected: 0,
            page_size: 10,
            layout: CandidateLayout::SymbolGrid {
                title: "箭頭".into(),
            },
            lookup: None,
        };
        assert_eq!(
            candidate_announcement(&list).as_deref(),
            Some("箭頭，第 1 項，→")
        );
        // 表情唸名稱，不唸符號。
        let emoji = |text: &str, hint: &str| {
            let mut list = list.clone();
            list.layout = CandidateLayout::EmojiGrid {
                title: "「笑」的表情".into(),
            };
            list.items[0].text = text.into();
            list.items[0].hint = hint.into();
            candidate_announcement(&list).unwrap()
        };
        assert_eq!(emoji("😄", "呵呵"), "「笑」的表情，第 1 項，呵呵");
        assert_eq!(
            emoji("(≧▽≦)", "顏文字 1"),
            "「笑」的表情，第 1 項，顏文字 1"
        );
    }

    #[test]
    fn rejected_words_are_announced() {
        let word = "坂本".to_owned();
        for (notice, text) in [
            (Notice::Rejected(word.clone()), "坂本，不再優先選"),
            (Notice::RejectedHere(word.clone()), "坂本，這一句不選"),
            (Notice::Restored(word.clone()), "坂本，已復原"),
            (Notice::Removed(word.clone()), "坂本，已刪除你加的詞"),
        ] {
            assert_eq!(notice_announcement(&notice), text);
        }
        // 移回被壓低的候選時也聽得出來。
        let list = CandidateList {
            items: vec![Candidate {
                text: word,
                hint: String::new(),
                start: 0,
                syllables: 2,
                demoted: true,
            }],
            selected: 0,
            page_size: 10,
            layout: CandidateLayout::Words,
            lookup: None,
        };
        assert_eq!(
            candidate_announcement(&list).as_deref(),
            Some("第 1 項，坂本，不再優先選")
        );
    }

    #[test]
    fn every_reading_is_announced_with_its_example() {
        let reading = |zhuyin: &str, example: &str| Reading {
            zhuyin: zhuyin.into(),
            example: example.into(),
        };
        let lookup = |text: &str, readings| Lookup {
            text: text.into(),
            readings,
        };
        let both = vec![reading("ㄔㄨㄥˊ", "重新"), reading("ㄓㄨㄥˋ", "重要")];
        assert_eq!(
            lookup_announcement(&lookup("重", both)),
            "重，讀 ㄔㄨㄥˊ，如重新；也讀 ㄓㄨㄥˋ，如重要"
        );
        assert_eq!(
            lookup_announcement(&lookup("蟲", vec![reading("ㄔㄨㄥˊ", "")])),
            "蟲，讀 ㄔㄨㄥˊ"
        );
    }

    #[test]
    fn formats_preedit_announcement() {
        let p = Preedit {
            segments: vec![
                PreeditSegment {
                    text: "今天".into(),
                    syllables: 2,
                    pinned: false,
                },
                PreeditSegment {
                    text: "版本".into(),
                    syllables: 2,
                    pinned: true,
                },
            ],
            cursor: 4,
            pending: "ㄍㄥ".into(),
            selected: false,
        };
        assert_eq!(preedit_announcement(&p).as_deref(), Some("今天版本ㄍㄥ"));
        assert_eq!(preedit_announcement(&Preedit::default()), None);
        let shown = preedit_announcement(&p).unwrap();
        let selected = Preedit {
            selected: true,
            ..p
        };
        assert_eq!(
            preedit_announcement(&selected),
            Some(format!("{shown}，已選取"))
        );
    }

    #[test]
    fn uia_provider_returns_expected_properties() {
        let provider = windows_core::ComObject::new(CandidateUiaProvider::new(HWND::default()));
        provider.set_name("第 1 項，版本");
        let iface: IRawElementProviderSimple = provider.to_interface();
        // SAFETY: 直接呼叫本執行緒建立的 UIA provider。
        unsafe {
            let opts = iface.ProviderOptions().unwrap();
            assert_ne!(opts.0 & ProviderOptions_ServerSideProvider.0, 0);
            let ct = iface.GetPropertyValue(UIA_ControlTypePropertyId).unwrap();
            assert_eq!(
                (*ct.Anonymous.Anonymous).Anonymous.lVal,
                UIA_ListControlTypeId.0
            );
            let name = iface.GetPropertyValue(UIA_NamePropertyId).unwrap();
            assert_eq!(
                String::from_utf16_lossy(&(*name.Anonymous.Anonymous).Anonymous.bstrVal),
                "第 1 項，版本"
            );
        }
    }
}
