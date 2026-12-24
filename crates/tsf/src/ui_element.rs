//! TSF 候選清單 UI element（`ITfCandidateListUIElement` / `ITfUIElementMgr`）。
//!
//! 讓會自繪候選的宿主（例如全螢幕遊戲或實作 `ITfUIElementSink` 的應用程式）能取得
//! 候選清單、目前頁次、每頁起始索引與選取位置。當宿主在 `BeginUIElement` 回傳
//! `bShow = FALSE` 時，輸入法不得再顯示內建的候選窗，避免重複顯示。

use std::cell::RefCell;

use ime_protocol::{CandidateLayout, CandidateList};
use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG, E_NOTIMPL, E_POINTER};
use windows::Win32::UI::TextServices::{
    ITfCandidateListUIElement, ITfCandidateListUIElement_Impl, ITfDocumentMgr, ITfThreadMgr,
    ITfUIElement, ITfUIElement_Impl, ITfUIElementMgr, TF_CLUIE_COUNT, TF_CLUIE_CURRENTPAGE,
    TF_CLUIE_DOCUMENTMGR, TF_CLUIE_PAGEINDEX, TF_CLUIE_SELECTION, TF_CLUIE_STRING,
};
use windows_core::{BOOL, BSTR, ComObject, Error, GUID, Interface, Result, implement};

/// 這個輸入法候選清單 UI element 的固定識別碼。
pub const CANDIDATE_UI_ELEMENT_GUID: GUID = GUID::from_u128(0x8e4c9c32_5d71_4b16_9f83_32e4a7d6c510);

/// TSF COM 物件皆存活在單執行緒公寓（STA），但 `#[implement]` 要求型別滿足 `Send + Sync`。
struct Sta<T>(T);

// SAFETY: 僅於所屬 TSF STA 執行緒存取。
unsafe impl<T> Send for Sta<T> {}
// SAFETY: 僅於所屬 TSF STA 執行緒存取。
unsafe impl<T> Sync for Sta<T> {}

struct ElementState {
    doc_mgr: Option<ITfDocumentMgr>,
    list: CandidateList,
    updated_flags: u32,
    shown: bool,
}

#[implement(ITfCandidateListUIElement)]
pub struct CandidateListUiElement {
    state: Sta<RefCell<ElementState>>,
}

impl CandidateListUiElement {
    pub fn new(doc_mgr: Option<ITfDocumentMgr>, list: CandidateList, shown: bool) -> Self {
        Self {
            state: Sta(RefCell::new(ElementState {
                doc_mgr,
                list,
                updated_flags: TF_CLUIE_DOCUMENTMGR
                    | TF_CLUIE_COUNT
                    | TF_CLUIE_SELECTION
                    | TF_CLUIE_STRING
                    | TF_CLUIE_PAGEINDEX
                    | TF_CLUIE_CURRENTPAGE,
                shown,
            })),
        }
    }

    /// 更新候選快照並回傳相對於上次的 `TF_CLUIE_*` 變更旗標。
    pub fn update(&self, doc_mgr: Option<ITfDocumentMgr>, list: CandidateList) -> u32 {
        let mut s = self.state.0.borrow_mut();
        let mut flags = 0u32;
        if s.doc_mgr != doc_mgr {
            s.doc_mgr = doc_mgr;
            flags |= TF_CLUIE_DOCUMENTMGR;
        }
        if s.list.items.len() != list.items.len() {
            flags |= TF_CLUIE_COUNT | TF_CLUIE_PAGEINDEX;
        }
        if s.list.page_size != list.page_size {
            flags |= TF_CLUIE_PAGEINDEX | TF_CLUIE_CURRENTPAGE;
        }
        if s.list.items != list.items || s.list.layout != list.layout {
            flags |= TF_CLUIE_STRING;
        }
        if s.list.selected != list.selected {
            flags |= TF_CLUIE_SELECTION;
            let old_page = s.list.selected / s.list.page_size.max(1);
            let new_page = list.selected / list.page_size.max(1);
            if old_page != new_page {
                flags |= TF_CLUIE_CURRENTPAGE;
            }
        }
        s.list = list;
        if flags == 0 {
            flags = TF_CLUIE_SELECTION;
        }
        s.updated_flags = flags;
        flags
    }

    pub fn set_shown(&self, shown: bool) {
        self.state.0.borrow_mut().shown = shown;
    }
}

impl ITfUIElement_Impl for CandidateListUiElement_Impl {
    fn GetDescription(&self) -> Result<BSTR> {
        Ok(BSTR::from("Typin 候選窗"))
    }

    fn GetGUID(&self) -> Result<GUID> {
        Ok(CANDIDATE_UI_ELEMENT_GUID)
    }

    fn Show(&self, bshow: BOOL) -> Result<()> {
        self.state.0.borrow_mut().shown = bshow.as_bool();
        Ok(())
    }

    fn IsShown(&self) -> Result<BOOL> {
        Ok(BOOL::from(self.state.0.borrow().shown))
    }
}

impl ITfCandidateListUIElement_Impl for CandidateListUiElement_Impl {
    fn GetUpdatedFlags(&self) -> Result<u32> {
        Ok(self.state.0.borrow().updated_flags)
    }

    fn GetDocumentMgr(&self) -> Result<ITfDocumentMgr> {
        self.state
            .0
            .borrow()
            .doc_mgr
            .clone()
            .ok_or_else(|| Error::from(E_FAIL))
    }

    fn GetCount(&self) -> Result<u32> {
        Ok(self.state.0.borrow().list.items.len() as u32)
    }

    fn GetSelection(&self) -> Result<u32> {
        Ok(self.state.0.borrow().list.selected)
    }

    fn GetString(&self, uindex: u32) -> Result<BSTR> {
        let s = self.state.0.borrow();
        let item = s
            .list
            .items
            .get(uindex as usize)
            .ok_or_else(|| Error::from(E_INVALIDARG))?;
        if matches!(s.list.layout, CandidateLayout::SymbolCategories) && !item.hint.is_empty() {
            Ok(BSTR::from(format!("{} {}", item.text, item.hint)))
        } else {
            Ok(BSTR::from(item.text.as_str()))
        }
    }

    #[allow(clippy::not_unsafe_ptr_arg_deref)]
    fn GetPageIndex(&self, pindex: *mut u32, usize: u32, pupagecnt: *mut u32) -> Result<()> {
        if pupagecnt.is_null() {
            return Err(Error::from(E_POINTER));
        }
        let s = self.state.0.borrow();
        let page_size = s.list.page_size.max(1);
        let count = s.list.items.len() as u32;
        let pages = count.div_ceil(page_size);
        // SAFETY: 呼叫端保證 pupagecnt 非空且可寫。
        unsafe { *pupagecnt = pages };
        if !pindex.is_null() {
            let to_write = usize.min(pages);
            for i in 0..to_write {
                // SAFETY: 呼叫端保證 pindex 至少可寫 `usize` 個 u32。
                unsafe { *pindex.add(i as usize) = i * page_size };
            }
        }
        Ok(())
    }

    fn SetPageIndex(&self, _pindex: *const u32, _upagecnt: u32) -> Result<()> {
        Err(Error::from(E_NOTIMPL))
    }

    fn GetCurrentPage(&self) -> Result<u32> {
        let s = self.state.0.borrow();
        Ok(s.list.selected / s.list.page_size.max(1))
    }
}

struct ActiveUiElement {
    mgr: ITfUIElementMgr,
    id: u32,
    element: ComObject<CandidateListUiElement>,
    /// `BeginUIElement` 回傳的 `bShow`：`false` 代表宿主自行繪製，輸入法不應再畫內建視窗。
    show_window: bool,
}

/// 管理候選清單 UI element 與 `ITfUIElementMgr` 的生命週期。
#[derive(Default)]
pub struct UiElementController {
    active: Option<ActiveUiElement>,
}

impl UiElementController {
    /// 開始或更新候選清單 UI element。
    /// 回傳 `true` 代表應顯示內建候選窗，`false` 代表宿主自行繪製、應隱藏內建候選窗。
    pub fn update(
        &mut self,
        thread_mgr: Option<&ITfThreadMgr>,
        doc_mgr: Option<ITfDocumentMgr>,
        list: &CandidateList,
    ) -> bool {
        if let Some(act) = self.active.as_ref() {
            act.element.update(doc_mgr, list.clone());
            // SAFETY: `act.id` 是 BeginUIElement 回傳的有效識別碼。
            let _ = unsafe { act.mgr.UpdateUIElement(act.id) };
            return act.show_window;
        }
        let Some(mgr) = thread_mgr.and_then(|tm| tm.cast::<ITfUIElementMgr>().ok()) else {
            return true;
        };
        let element = ComObject::new(CandidateListUiElement::new(doc_mgr, list.clone(), true));
        let cl: ITfCandidateListUIElement = element.to_interface();
        let iface: ITfUIElement = cl.into();
        let mut show = BOOL(1);
        let mut id = 0u32;
        // SAFETY: `iface` 有效，`show` 與 `id` 為輸出參數。
        let ok = unsafe { mgr.BeginUIElement(&iface, &mut show, &mut id) }.is_ok();
        if !ok {
            return true;
        }
        let show_window = show.as_bool();
        element.set_shown(show_window);
        self.active = Some(ActiveUiElement {
            mgr,
            id,
            element,
            show_window,
        });
        show_window
    }

    /// 結束候選清單 UI element（候選窗關閉、焦點離開、停用服務時呼叫）。
    pub fn end(&mut self) {
        if let Some(act) = self.active.take() {
            // SAFETY: `act.id` 是 BeginUIElement 回傳的有效識別碼。
            let _ = unsafe { act.mgr.EndUIElement(act.id) };
        }
    }
}

impl Drop for UiElementController {
    fn drop(&mut self) {
        self.end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ime_protocol::Candidate;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    use windows::Win32::UI::TextServices::{
        CLSID_TF_ThreadMgr, ITfSource, ITfUIElementSink, ITfUIElementSink_Impl,
    };

    fn sample_list(selected: u32) -> CandidateList {
        let words = [
            "版本", "板本", "坂本", "阪本", "版", "板", "闆", "坂", "阪", "舨", "鈑", "昄",
        ];
        CandidateList {
            items: words
                .iter()
                .map(|&w| Candidate {
                    text: w.into(),
                    hint: String::new(),
                    start: 0,
                    syllables: w.chars().count() as u32,
                    demoted: false,
                })
                .collect(),
            selected,
            page_size: 10,
            layout: CandidateLayout::Words,
            lookup: None,
        }
    }

    #[test]
    fn candidate_list_ui_element_exposes_items_pages_and_selection() {
        let elem = ComObject::new(CandidateListUiElement::new(None, sample_list(0), true));
        let iface: ITfCandidateListUIElement = elem.to_interface();
        // SAFETY: 本執行緒建立的 COM 物件。
        unsafe {
            assert_eq!(iface.GetGUID().unwrap(), CANDIDATE_UI_ELEMENT_GUID);
            assert_eq!(
                String::from_utf16_lossy(&iface.GetDescription().unwrap()),
                "Typin 候選窗"
            );
            assert!(iface.IsShown().unwrap().as_bool());
            assert_eq!(iface.GetCount().unwrap(), 12);
            assert_eq!(iface.GetSelection().unwrap(), 0);
            assert_eq!(iface.GetCurrentPage().unwrap(), 0);
            assert_eq!(
                String::from_utf16_lossy(&iface.GetString(0).unwrap()),
                "版本"
            );
            assert_eq!(
                String::from_utf16_lossy(&iface.GetString(11).unwrap()),
                "昄"
            );
            assert!(iface.GetString(12).is_err());

            // 查詢每頁起始索引與總頁數。
            let mut page_count = 0u32;
            let mut indices = [99u32; 2];
            iface.GetPageIndex(&mut indices, &mut page_count).unwrap();
            assert_eq!(page_count, 2);
            assert_eq!(indices, [0, 10]);

            // 切到第二頁第 1 項（index 10）後檢查變更旗標。
            let flags = elem.update(None, sample_list(10));
            assert_ne!(flags & TF_CLUIE_SELECTION, 0);
            assert_ne!(flags & TF_CLUIE_CURRENTPAGE, 0);
            assert_eq!(iface.GetSelection().unwrap(), 10);
            assert_eq!(iface.GetCurrentPage().unwrap(), 1);
        }
    }

    struct SinkState {
        begun: u32,
        updated: u32,
        ended: u32,
        last_selection: Option<u32>,
        last_first_word: Option<String>,
        mgr: ITfUIElementMgr,
    }

    #[implement(ITfUIElementSink)]
    struct SelfDrawingHostSink {
        inner: Sta<RefCell<SinkState>>,
    }

    impl ITfUIElementSink_Impl for SelfDrawingHostSink_Impl {
        fn BeginUIElement(&self, dwuielementid: u32, pbshow: *mut BOOL) -> Result<()> {
            let mut st = self.inner.0.borrow_mut();
            st.begun += 1;
            // 宿主選擇自行繪製候選：把 *pbshow 設成 FALSE。
            if !pbshow.is_null() {
                // SAFETY: TSF 傳入的可寫指標。
                unsafe { *pbshow = BOOL(0) };
            }
            // SAFETY: 從 ITfUIElementMgr 取得我們的候選清單物件並讀取內容。
            unsafe {
                if let Ok(el) = st.mgr.GetUIElement(dwuielementid)
                    && let Ok(cl) = el.cast::<ITfCandidateListUIElement>()
                {
                    st.last_selection = cl.GetSelection().ok();
                    st.last_first_word = cl.GetString(0).ok().map(|b| String::from_utf16_lossy(&b));
                }
            }
            Ok(())
        }

        fn UpdateUIElement(&self, dwuielementid: u32) -> Result<()> {
            let mut st = self.inner.0.borrow_mut();
            st.updated += 1;
            // SAFETY: 同上。
            unsafe {
                if let Ok(el) = st.mgr.GetUIElement(dwuielementid)
                    && let Ok(cl) = el.cast::<ITfCandidateListUIElement>()
                {
                    st.last_selection = cl.GetSelection().ok();
                }
            }
            Ok(())
        }

        fn EndUIElement(&self, _dwuielementid: u32) -> Result<()> {
            self.inner.0.borrow_mut().ended += 1;
            Ok(())
        }
    }

    #[test]
    fn self_drawing_host_receives_candidates_and_suppresses_builtin_window() {
        // SAFETY: STA COM 初始化與 TSF ThreadMgr 互動。
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let tm: ITfThreadMgr =
                CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER).unwrap();
            let ui_mgr: ITfUIElementMgr = tm.cast().unwrap();
            let source: ITfSource = tm.cast().unwrap();

            let sink = ComObject::new(SelfDrawingHostSink {
                inner: Sta(RefCell::new(SinkState {
                    begun: 0,
                    updated: 0,
                    ended: 0,
                    last_selection: None,
                    last_first_word: None,
                    mgr: ui_mgr,
                })),
            });
            let sink_iface: ITfUIElementSink = sink.to_interface();
            let cookie = source
                .AdviseSink(&ITfUIElementSink::IID, &sink_iface)
                .unwrap();

            let mut controller = UiElementController::default();
            // 宿主回報 bShow = FALSE，因此應回傳 false（不顯示內建候選窗）。
            let show_builtin = controller.update(Some(&tm), None, &sample_list(0));
            assert!(!show_builtin, "宿主自繪時不應再顯示內建候選窗");
            {
                let st = sink.inner.0.borrow();
                assert_eq!(st.begun, 1);
                assert_eq!(st.last_first_word.as_deref(), Some("版本"));
                assert_eq!(st.last_selection, Some(0));
            }

            // 更新選取項目。
            let show_builtin = controller.update(Some(&tm), None, &sample_list(10));
            assert!(!show_builtin);
            {
                let st = sink.inner.0.borrow();
                assert_eq!(st.updated, 1);
                assert_eq!(st.last_selection, Some(10));
            }

            // 關閉候選窗。
            controller.end();
            assert_eq!(sink.inner.0.borrow().ended, 1);

            let _ = source.UnadviseSink(cookie);
            CoUninitialize();
        }
    }
}
