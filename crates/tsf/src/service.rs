//! TSF 文字服務：把按鍵轉給引擎，把效果寫進宿主的文件。

use std::cell::RefCell;
use std::mem::ManuallyDrop;
use std::ops::Deref;

use std::ops::Range;
use std::sync::atomic::AtomicUsize;
use std::time::Instant;

use ime_protocol::{CandidateList, Effect, Preedit};
use windows::Win32::Foundation::{E_INVALIDARG, FALSE, LPARAM, POINT, RECT, TRUE, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::System::Variant::{VARIANT, VT_I4};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_CAPITAL, VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::TextServices::{
    CLSID_TF_CategoryMgr, GUID_PROP_ATTRIBUTE, IEnumTfDisplayAttributeInfo,
    INSERT_TEXT_AT_SELECTION_FLAGS, ITfCategoryMgr, ITfComposition, ITfCompositionSink,
    ITfCompositionSink_Impl, ITfContext, ITfContextComposition, ITfDisplayAttributeInfo,
    ITfDisplayAttributeProvider, ITfDisplayAttributeProvider_Impl, ITfDocumentMgr, ITfEditSession,
    ITfEditSession_Impl, ITfInsertAtSelection, ITfKeyEventSink, ITfKeyEventSink_Impl,
    ITfKeystrokeMgr, ITfRange, ITfSource, ITfTextInputProcessor_Impl, ITfTextInputProcessorEx,
    ITfTextInputProcessorEx_Impl, ITfThreadFocusSink, ITfThreadFocusSink_Impl, ITfThreadMgr,
    ITfThreadMgrEventSink, ITfThreadMgrEventSink_Impl, TF_AE_NONE, TF_ANCHOR_END, TF_ANCHOR_START,
    TF_CONTEXT_EDIT_CONTEXT_FLAGS, TF_ES_READWRITE, TF_ES_SYNC, TF_IAS_QUERYONLY, TF_SELECTION,
    TF_SELECTIONSTYLE,
};
use windows::Win32::UI::WindowsAndMessaging::{GUITHREADINFO, GetGUIThreadInfo};
use windows_core::{BOOL, ComObject, Error, GUID, IUnknownImpl, Interface, Ref, Result, implement};

use crate::attributes::{ATTRIBUTES, AttributeInfo, EnumAttributes};
use crate::candidate::CandidateWindow;
use crate::keys::{Modifiers, key_event};
use crate::link::Link;
use crate::present::{self, Bounds, Marks};

/// TSF 只在建立文字服務的那條 STA 執行緒上呼叫它，但 `windows` 要求 COM 物件是
/// `Send + Sync`。這個包裝承諾內容只在那條執行緒上使用。
struct Sta<T>(T);

// SAFETY: 文字服務與編輯工作階段只由 TSF 在同一條 STA 執行緒上呼叫（見上）。
unsafe impl<T> Send for Sta<T> {}
// SAFETY: 同上。
unsafe impl<T> Sync for Sta<T> {}

impl<T> Deref for Sta<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

/// 不會 panic 的借用：重入時回傳錯誤，而不是讓宿主程式崩潰。
fn with<T, R>(cell: &RefCell<T>, f: impl FnOnce(&mut T) -> R) -> Result<R> {
    let mut v = cell
        .try_borrow_mut()
        .map_err(|_| Error::from(windows::Win32::Foundation::E_UNEXPECTED))?;
    Ok(f(&mut v))
}

struct State {
    thread_mgr: Option<ITfThreadMgr>,
    client_id: u32,
    link: Link,
    /// 三種底線 attribute 在這個執行緒的 TfGuidAtom（順序同 `ATTRIBUTES`）；0 表示沒拿到。
    atoms: [u32; 3],
    /// 執行緒焦點與文件焦點事件的訂閱。
    cookies: Vec<u32>,
}

#[implement(
    ITfTextInputProcessorEx,
    ITfKeyEventSink,
    ITfCompositionSink,
    ITfDisplayAttributeProvider,
    ITfThreadFocusSink,
    ITfThreadMgrEventSink
)]
pub struct TextService {
    state: Sta<RefCell<State>>,
    /// 宿主文件裡正在進行的組字（組字區所在的範圍）。
    composition: Sta<RefCell<Option<ITfComposition>>>,
    /// 候選窗；第一次有候選時才建立。和 `state` 分開，畫圖時不必借用其他狀態。
    window: Sta<RefCell<Option<CandidateWindow>>>,
}

impl TextService {
    pub fn new() -> Self {
        crate::object_created();
        Self {
            state: Sta(RefCell::new(State {
                thread_mgr: None,
                client_id: 0,
                link: Link::off(),
                atoms: [0; 3],
                cookies: Vec::new(),
            })),
            composition: Sta(RefCell::new(None)),
            window: Sta(RefCell::new(None)),
        }
    }

    /// 關閉候選窗（送出、清除、切換文件、停用時）。
    fn hide_candidates(&self) {
        self.with_window(CandidateWindow::hide);
    }

    /// 候選窗已經建立時對它做 `f`；重入或還沒建立就什麼都不做。
    fn with_window(&self, f: impl FnOnce(&CandidateWindow)) {
        if let Ok(window) = self.window.try_borrow() {
            if let Some(w) = window.as_ref() {
                f(w);
            }
        }
    }
}

impl Drop for TextService {
    fn drop(&mut self) {
        crate::object_destroyed();
    }
}

impl ITfTextInputProcessor_Impl for TextService_Impl {
    fn Activate(&self, ptim: Ref<ITfThreadMgr>, tid: u32) -> Result<()> {
        self.ActivateEx(ptim, tid, 0)
    }

    fn Deactivate(&self) -> Result<()> {
        // 宿主還留著組字區時，結束它（不送出任何文字）。
        let _ = with(&self.composition, |c| c.take()).map(|c| {
            if let Some(c) = c {
                let _ = end_composition_async(self, c);
            }
        });
        // 候選窗屬於這條執行緒，停用時一起收掉；失敗也要繼續取消下面的訂閱。
        let _ = with(&self.window, |w| *w = None);
        let (thread_mgr, client_id, cookies) = with(&self.state, |s| {
            s.link = Link::off();
            (
                s.thread_mgr.take(),
                s.client_id,
                std::mem::take(&mut s.cookies),
            )
        })?;
        if let Some(tm) = thread_mgr {
            if let Ok(source) = tm.cast::<ITfSource>() {
                for cookie in cookies {
                    // SAFETY: cookie 是 ActivateEx 時 AdviseSink 給的。
                    let _ = unsafe { source.UnadviseSink(cookie) };
                }
            }
            let km: ITfKeystrokeMgr = tm.cast()?;
            // SAFETY: `client_id` 是 Activate 時拿到的那個。
            unsafe { km.UnadviseKeyEventSink(client_id)? };
        }
        Ok(())
    }
}

/// 在這條執行緒上登記三種底線，拿到寫進文件屬性用的 atom。
fn register_atoms() -> [u32; 3] {
    // SAFETY: TSF 執行緒上 COM 已初始化；GUID 都是常數。
    unsafe {
        let Ok(categories) = CoCreateInstance::<_, ITfCategoryMgr>(
            &CLSID_TF_CategoryMgr,
            None,
            CLSCTX_INPROC_SERVER,
        ) else {
            return [0; 3];
        };
        std::array::from_fn(|i| categories.RegisterGUID(&ATTRIBUTES[i].guid).unwrap_or(0))
    }
}

impl ITfTextInputProcessorEx_Impl for TextService_Impl {
    fn ActivateEx(&self, ptim: Ref<ITfThreadMgr>, tid: u32, _flags: u32) -> Result<()> {
        let tm = ptim.ok()?.clone();
        let km: ITfKeystrokeMgr = tm.cast()?;
        let sink: ITfKeyEventSink = self.to_interface();
        // SAFETY: 介面指標都是有效的 COM 物件。
        unsafe { km.AdviseKeyEventSink(tid, &sink, true)? };
        // 切換視窗或文件時要關候選窗；訂閱失敗不影響打字。
        let mut cookies = Vec::new();
        if let Ok(source) = tm.cast::<ITfSource>() {
            let focus: ITfThreadFocusSink = self.to_interface();
            let events: ITfThreadMgrEventSink = self.to_interface();
            // SAFETY: 介面指標都是有效的 COM 物件。
            unsafe {
                cookies.extend(source.AdviseSink(&ITfThreadFocusSink::IID, &focus).ok());
                cookies.extend(source.AdviseSink(&ITfThreadMgrEventSink::IID, &events).ok());
            }
        }
        let link = Link::connect(crate::module_dir(), Instant::now());
        let atoms = register_atoms();
        with(&self.state, |s| {
            s.thread_mgr = Some(tm);
            s.client_id = tid;
            s.link = link;
            s.atoms = atoms;
            s.cookies = cookies;
        })
    }
}

impl ITfDisplayAttributeProvider_Impl for TextService_Impl {
    fn EnumDisplayAttributeInfo(&self) -> Result<IEnumTfDisplayAttributeInfo> {
        Ok(EnumAttributes(AtomicUsize::new(0)).into())
    }

    fn GetDisplayAttributeInfo(&self, guid: *const GUID) -> Result<ITfDisplayAttributeInfo> {
        // SAFETY: TSF 給的指標；空指標當成找不到。
        let found = unsafe { guid.as_ref() }.and_then(crate::attributes::find);
        found
            .map(|i| AttributeInfo(i).into())
            .ok_or_else(|| Error::from(E_INVALIDARG))
    }
}

impl ITfThreadFocusSink_Impl for TextService_Impl {
    /// 宿主回到前景：候選窗還開著就照原樣顯示。
    fn OnSetThreadFocus(&self) -> Result<()> {
        self.with_window(CandidateWindow::resume);
        Ok(())
    }

    /// 切到別的程式：候選窗不能留在畫面上。
    fn OnKillThreadFocus(&self) -> Result<()> {
        self.with_window(CandidateWindow::suspend);
        Ok(())
    }
}

impl ITfThreadMgrEventSink_Impl for TextService_Impl {
    fn OnInitDocumentMgr(&self, _pdim: Ref<ITfDocumentMgr>) -> Result<()> {
        Ok(())
    }

    fn OnUninitDocumentMgr(&self, _pdim: Ref<ITfDocumentMgr>) -> Result<()> {
        Ok(())
    }

    /// 同一個程式裡換到別的文件（例如另一個分頁或欄位）：候選窗關閉。
    fn OnSetFocus(&self, _focus: Ref<ITfDocumentMgr>, _prev: Ref<ITfDocumentMgr>) -> Result<()> {
        self.hide_candidates();
        Ok(())
    }

    fn OnPushContext(&self, _pic: Ref<ITfContext>) -> Result<()> {
        Ok(())
    }

    fn OnPopContext(&self, _pic: Ref<ITfContext>) -> Result<()> {
        Ok(())
    }
}

fn modifiers() -> Modifiers {
    // SAFETY: GetKeyState 沒有前置條件。
    let down = |vk: u16| unsafe { GetKeyState(i32::from(vk)) } < 0;
    // SAFETY: 同上；最低位元是切換狀態。
    let caps_lock = unsafe { GetKeyState(i32::from(VK_CAPITAL.0)) } & 1 != 0;
    Modifiers {
        shift: down(VK_SHIFT.0),
        ctrl: down(VK_CONTROL.0),
        alt: down(VK_MENU.0),
        caps_lock,
    }
}

impl ITfKeyEventSink_Impl for TextService_Impl {
    fn OnSetFocus(&self, foreground: BOOL) -> Result<()> {
        // 換成別的輸入法接手按鍵：候選窗關閉。
        if !foreground.as_bool() {
            self.hide_candidates();
        }
        Ok(())
    }

    fn OnTestKeyDown(
        &self,
        _pic: Ref<ITfContext>,
        wparam: WPARAM,
        _lparam: LPARAM,
    ) -> Result<BOOL> {
        let Some(event) = key_event(wparam.0 as u16, modifiers()) else {
            return Ok(FALSE);
        };
        let accepted = with(&self.state, |s| s.link.test_key(event, Instant::now()))?;
        settle_dropped_link(self);
        Ok(accepted.into())
    }

    fn OnKeyDown(&self, pic: Ref<ITfContext>, wparam: WPARAM, _lparam: LPARAM) -> Result<BOOL> {
        let Some(event) = key_event(wparam.0 as u16, modifiers()) else {
            return Ok(FALSE);
        };
        let effects = with(&self.state, |s| s.link.key(event, Instant::now()))?;
        settle_dropped_link(self);
        let Some(effects) = effects else {
            return Ok(FALSE);
        };
        let context = pic.ok()?.clone();
        let client_id = with(&self.state, |s| s.client_id)?;
        let session: ITfEditSession = EditSession {
            inner: Sta(Inner {
                service: self.to_object(),
                context: context.clone(),
                effects,
            }),
        }
        .into();
        let flags = TF_CONTEXT_EDIT_CONTEXT_FLAGS(TF_ES_SYNC.0 | TF_ES_READWRITE.0);
        // SAFETY: 在按鍵回呼裡可以要求同步的編輯工作階段。
        unsafe {
            context
                .RequestEditSession(client_id, &session, flags)?
                .ok()?
        };
        Ok(TRUE)
    }

    fn OnTestKeyUp(&self, _pic: Ref<ITfContext>, _wparam: WPARAM, _lparam: LPARAM) -> Result<BOOL> {
        Ok(FALSE)
    }

    fn OnKeyUp(&self, _pic: Ref<ITfContext>, _wparam: WPARAM, _lparam: LPARAM) -> Result<BOOL> {
        Ok(FALSE)
    }

    fn OnPreservedKey(&self, _pic: Ref<ITfContext>, _rguid: *const GUID) -> Result<BOOL> {
        Ok(FALSE)
    }
}

impl ITfCompositionSink_Impl for TextService_Impl {
    /// 宿主自己結束了組字（例如滑鼠點到別處）：組字區的文字留在文件裡，引擎端清空。
    fn OnCompositionTerminated(
        &self,
        _ecwrite: u32,
        _composition: Ref<ITfComposition>,
    ) -> Result<()> {
        with(&self.composition, |c| *c = None)?;
        self.hide_candidates();
        with(&self.state, |s| s.link.reset(Instant::now()))
    }
}

/// 停用時清掉宿主裡殘留的組字區。拿不到情境就放著，宿主會自己收尾。
fn end_composition_async(service: &TextService_Impl, composition: ITfComposition) -> Result<()> {
    // SAFETY: 介面指標有效。
    let context = unsafe { composition.GetRange()?.GetContext()? };
    let client_id = with(&service.state, |s| s.client_id)?;
    let session: ITfEditSession = EditSession {
        inner: Sta(Inner {
            service: service.to_object(),
            context: context.clone(),
            effects: vec![Effect::Preedit(Default::default())],
        }),
    }
    .into();
    with(&service.composition, |c| *c = Some(composition))?;
    // SAFETY: 非同步要求，由 TSF 在可以編輯時執行。
    unsafe {
        context
            .RequestEditSession(client_id, &session, TF_ES_READWRITE)?
            .ok()
    }
}

/// 和引擎的連線剛斷過：宿主裡的組字區已經和（重連後空白的）引擎對不上。
/// 打好的字留在文件裡、結束組字、關掉候選窗，免得下一個鍵把它悄悄覆蓋掉。
fn settle_dropped_link(service: &TextService_Impl) {
    if with(&service.state, |s| s.link.take_dropped()).unwrap_or(false) {
        service.hide_candidates();
        let _ = keep_composition_async(service);
    }
}

/// 結束宿主裡的組字區，但文字留在文件裡（連線斷掉時用）。沒有組字區就什麼都不做。
fn keep_composition_async(service: &TextService_Impl) -> Result<()> {
    let Some(composition) = with(&service.composition, |c| c.clone())? else {
        return Ok(());
    };
    // SAFETY: 介面指標有效。
    let context = unsafe { composition.GetRange()?.GetContext()? };
    let client_id = with(&service.state, |s| s.client_id)?;
    let session: ITfEditSession = KeepSession {
        inner: Sta(Inner {
            service: service.to_object(),
            context: context.clone(),
            effects: Vec::new(),
        }),
    }
    .into();
    // SAFETY: 非同步要求，由 TSF 在可以編輯時執行。
    unsafe {
        context
            .RequestEditSession(client_id, &session, TF_ES_READWRITE)?
            .ok()
    }
}

/// 結束組字區、保留文字。
#[implement(ITfEditSession)]
struct KeepSession {
    inner: Sta<Inner>,
}

impl ITfEditSession_Impl for KeepSession_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        self.inner.keep(ec)
    }
}

struct Inner {
    service: ComObject<TextService>,
    context: ITfContext,
    effects: Vec<Effect>,
}

/// 把引擎回傳的效果寫進宿主文件。
#[implement(ITfEditSession)]
struct EditSession {
    inner: Sta<Inner>,
}

impl ITfEditSession_Impl for EditSession_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        let inner = &*self.inner;
        // 快照裡的候選窗狀態；組字區的粗實線要知道候選窗正在改哪一段。
        let candidates = inner.effects.iter().rev().find_map(|e| match e {
            Effect::Candidates(c) => Some(c),
            _ => None,
        });
        let mut marks = None;
        for effect in &inner.effects {
            match effect {
                Effect::Commit(text) => inner.commit(ec, text)?,
                Effect::Preedit(p) => marks = inner.show(ec, p, candidates)?,
                Effect::PassThrough | Effect::Candidates(_) | Effect::HideCandidates => {}
            }
        }
        match (candidates, marks) {
            (Some(list), Some(marks)) => inner.show_candidates(ec, list, &marks),
            // 候選窗關閉、送出、組字區清空：一定關掉。
            _ => {
                inner.service.hide_candidates();
                Ok(())
            }
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// `range` 開頭往後 `[r.start, r.end)` 個 UTF-16 單位的範圍。
fn sub_range(ec: u32, range: &ITfRange, r: &Range<usize>) -> Result<ITfRange> {
    // SAFETY: 在編輯工作階段 `ec` 之內。
    unsafe {
        let sub = range.Clone()?;
        sub.Collapse(ec, TF_ANCHOR_START)?;
        let mut moved = 0;
        sub.ShiftEnd(ec, r.end as i32, &mut moved, std::ptr::null())?;
        sub.ShiftStart(ec, r.start as i32, &mut moved, std::ptr::null())?;
        Ok(sub)
    }
}

fn bounds(r: RECT) -> Bounds {
    Bounds {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}

/// 宿主拿不出組字區位置時，退而用系統插入點的位置。
fn caret_bounds() -> Option<Bounds> {
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: 結構大小正確；查詢的是自己的執行緒。
    unsafe {
        GetGUIThreadInfo(GetCurrentThreadId(), &mut info).ok()?;
        if info.hwndCaret.is_invalid() {
            return None;
        }
        let mut top_left = POINT {
            x: info.rcCaret.left,
            y: info.rcCaret.top,
        };
        let mut bottom_right = POINT {
            x: info.rcCaret.right,
            y: info.rcCaret.bottom,
        };
        let _ = ClientToScreen(info.hwndCaret, &mut top_left);
        let _ = ClientToScreen(info.hwndCaret, &mut bottom_right);
        Some(Bounds {
            left: top_left.x,
            top: top_left.y,
            right: bottom_right.x,
            bottom: bottom_right.y,
        })
    }
}

fn attribute_value(atom: u32) -> VARIANT {
    let mut v = VARIANT::default();
    // SAFETY: 設定 VT_I4 與對應的整數欄位。
    unsafe {
        let inner = &mut *v.Anonymous.Anonymous;
        inner.vt = VT_I4;
        inner.Anonymous.lVal = atom as i32;
    }
    v
}

impl Inner {
    fn take_composition(&self) -> Result<Option<ITfComposition>> {
        with(&self.service.composition, |c| c.take())
    }

    /// 結束組字：文字留在文件裡、拿掉底線，插入點放在尾端。
    fn keep(&self, ec: u32) -> Result<()> {
        let Some(composition) = self.take_composition()? else {
            return Ok(());
        };
        // SAFETY: 在 TSF 給的編輯工作階段 `ec` 之內。
        unsafe {
            let range = composition.GetRange()?;
            let _ = self.mark(ec, &range, None);
            self.place_caret(ec, &range, None)?;
            composition.EndComposition(ec)
        }
    }

    /// 清掉 `range` 上的底線，再依 `marks` 標上三種底線（D2）。
    fn mark(&self, ec: u32, range: &ITfRange, marks: Option<&Marks>) -> Result<()> {
        let atoms = with(&self.service.state, |s| s.atoms)?;
        // SAFETY: 在編輯工作階段 `ec` 之內。
        unsafe {
            let property = self.context.GetProperty(&GUID_PROP_ATTRIBUTE)?;
            property.Clear(ec, range)?;
            let Some(marks) = marks else {
                return Ok(());
            };
            for (r, underline) in &marks.underlines {
                let atom = atoms[crate::attributes::index(*underline)];
                if atom != 0 {
                    let sub = sub_range(ec, range, r)?;
                    property.SetValue(ec, &sub, &attribute_value(atom))?;
                }
            }
        }
        Ok(())
    }

    /// 把候選窗放在組字區下方，第一個候選的字對齊游標所在段（D6）。
    fn show_candidates(&self, ec: u32, list: &CandidateList, marks: &Marks) -> Result<()> {
        let Some(composition) = with(&self.service.composition, |c| c.clone())? else {
            self.service.hide_candidates();
            return Ok(());
        };
        // SAFETY: 在編輯工作階段 `ec` 之內。
        let place = unsafe {
            let range = composition.GetRange()?;
            let view = self.context.GetActiveView()?;
            let mut whole = RECT::default();
            let mut clipped = BOOL(0);
            let located = view
                .GetTextExt(ec, &range, &mut whole, &mut clipped)
                .is_ok()
                && whole.bottom > whole.top;
            if located {
                let mut anchor = whole;
                if let Some(sub) = marks
                    .anchor
                    .as_ref()
                    .and_then(|r| sub_range(ec, &range, r).ok())
                {
                    let _ = view.GetTextExt(ec, &sub, &mut anchor, &mut clipped);
                }
                Some((anchor.left, bounds(whole)))
            } else {
                caret_bounds().map(|b| (b.left, b))
            }
        };
        let Some((focus_left, composition)) = place else {
            self.service.hide_candidates();
            return Ok(());
        };
        // 候選窗畫不出來不能讓按鍵失敗：選字照常，只是看不到。
        let _ = with(&self.service.window, |slot| {
            if slot.is_none() {
                *slot = CandidateWindow::new().ok();
            }
            if let Some(window) = slot.as_ref() {
                let _ = window.show(list, focus_left, composition);
            }
        });
        Ok(())
    }

    /// 送出文字：有組字區就把它換成這段文字並結束組字，否則直接插入游標處。
    fn commit(&self, ec: u32, text: &str) -> Result<()> {
        // SAFETY: 都在 TSF 給的編輯工作階段 `ec` 之內。
        unsafe {
            match self.take_composition()? {
                Some(composition) => {
                    let range = composition.GetRange()?;
                    range.SetText(ec, 0, &wide(text))?;
                    // 送出的文字不再帶組字區的底線；宿主不支援文件屬性時照樣送出。
                    let _ = self.mark(ec, &range, None);
                    self.place_caret(ec, &range, None)?;
                    composition.EndComposition(ec)
                }
                None => {
                    let insert: ITfInsertAtSelection = self.context.cast()?;
                    let range = insert.InsertTextAtSelection(
                        ec,
                        INSERT_TEXT_AT_SELECTION_FLAGS(0),
                        &wide(text),
                    )?;
                    self.place_caret(ec, &range, None)
                }
            }
        }
    }

    /// 顯示組字區並標上底線，插入點放在游標處；內容是空的就結束組字。
    /// 回傳這次的標示，空的組字區回傳 `None`。
    fn show(
        &self,
        ec: u32,
        preedit: &Preedit,
        candidates: Option<&CandidateList>,
    ) -> Result<Option<Marks>> {
        let (text, caret) = preedit.layout();
        // SAFETY: 都在 TSF 給的編輯工作階段 `ec` 之內。
        unsafe {
            if text.is_empty() {
                if let Some(composition) = self.take_composition()? {
                    let range = composition.GetRange()?;
                    range.SetText(ec, 0, &[])?;
                    let _ = self.mark(ec, &range, None);
                    composition.EndComposition(ec)?;
                }
                return Ok(None);
            }
            let current = with(&self.service.composition, |c| c.clone())?;
            let composition = match current {
                Some(c) => c,
                None => {
                    let insert: ITfInsertAtSelection = self.context.cast()?;
                    let range = insert.InsertTextAtSelection(ec, TF_IAS_QUERYONLY, &[])?;
                    let contexts: ITfContextComposition = self.context.cast()?;
                    let sink: ITfCompositionSink = self.service.to_interface();
                    let c = contexts.StartComposition(ec, &range, &sink)?;
                    with(&self.service.composition, |slot| *slot = Some(c.clone()))?;
                    c
                }
            };
            let range = composition.GetRange()?;
            range.SetText(ec, 0, &wide(&text))?;
            let marks = present::marks(preedit, candidates);
            // 有些宿主不支援文件屬性；底線失敗不影響打字。
            let _ = self.mark(ec, &range, Some(&marks));
            self.place_caret(ec, &range, Some(caret))?;
            Ok(Some(marks))
        }
    }

    /// 把宿主的插入點放在 `range` 開頭往後 `offset` 個 UTF-16 單位處；`None` 表示放在尾端。
    fn place_caret(&self, ec: u32, range: &ITfRange, offset: Option<usize>) -> Result<()> {
        // SAFETY: 在編輯工作階段 `ec` 之內；選取範圍用完後釋放。
        unsafe {
            let caret = range.Clone()?;
            if let Some(offset) = offset {
                caret.Collapse(ec, TF_ANCHOR_START)?;
                let mut moved = 0;
                caret.ShiftEnd(ec, offset as i32, &mut moved, std::ptr::null())?;
            }
            caret.Collapse(ec, TF_ANCHOR_END)?;
            let selection = TF_SELECTION {
                range: ManuallyDrop::new(Some(caret)),
                style: TF_SELECTIONSTYLE {
                    ase: TF_AE_NONE,
                    fInterimChar: FALSE,
                },
            };
            let result = self
                .context
                .SetSelection(ec, std::slice::from_ref(&selection));
            drop(ManuallyDrop::into_inner(selection.range));
            result
        }
    }
}
