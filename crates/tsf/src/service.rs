//! TSF 文字服務：把按鍵轉給引擎，把效果寫進宿主的文件。

use std::cell::RefCell;
use std::mem::ManuallyDrop;
use std::ops::Deref;

use ime_protocol::{Effect, Preedit};
use windows::Win32::Foundation::{FALSE, LPARAM, TRUE, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_CAPITAL, VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::TextServices::{
    INSERT_TEXT_AT_SELECTION_FLAGS, ITfComposition, ITfCompositionSink, ITfCompositionSink_Impl,
    ITfContext, ITfContextComposition, ITfEditSession, ITfEditSession_Impl, ITfInsertAtSelection,
    ITfKeyEventSink, ITfKeyEventSink_Impl, ITfKeystrokeMgr, ITfRange, ITfTextInputProcessor_Impl,
    ITfTextInputProcessorEx, ITfTextInputProcessorEx_Impl, ITfThreadMgr, TF_AE_NONE, TF_ANCHOR_END,
    TF_ANCHOR_START, TF_CONTEXT_EDIT_CONTEXT_FLAGS, TF_ES_READWRITE, TF_ES_SYNC, TF_IAS_QUERYONLY,
    TF_SELECTION, TF_SELECTIONSTYLE,
};
use windows_core::{BOOL, ComObject, Error, GUID, IUnknownImpl, Interface, Ref, Result, implement};

use crate::keys::{Modifiers, key_event};
use crate::link::Link;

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
}

#[implement(ITfTextInputProcessorEx, ITfKeyEventSink, ITfCompositionSink)]
pub struct TextService {
    state: Sta<RefCell<State>>,
    /// 宿主文件裡正在進行的組字（組字區所在的範圍）。
    composition: Sta<RefCell<Option<ITfComposition>>>,
}

impl TextService {
    pub fn new() -> Self {
        crate::object_created();
        Self {
            state: Sta(RefCell::new(State {
                thread_mgr: None,
                client_id: 0,
                link: Link::Off,
            })),
            composition: Sta(RefCell::new(None)),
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
        let (thread_mgr, client_id) = with(&self.state, |s| {
            s.link = Link::Off;
            (s.thread_mgr.take(), s.client_id)
        })?;
        if let Some(tm) = thread_mgr {
            let km: ITfKeystrokeMgr = tm.cast()?;
            // SAFETY: `client_id` 是 Activate 時拿到的那個。
            unsafe { km.UnadviseKeyEventSink(client_id)? };
        }
        Ok(())
    }
}

impl ITfTextInputProcessorEx_Impl for TextService_Impl {
    fn ActivateEx(&self, ptim: Ref<ITfThreadMgr>, tid: u32, _flags: u32) -> Result<()> {
        let tm = ptim.ok()?.clone();
        let km: ITfKeystrokeMgr = tm.cast()?;
        let sink: ITfKeyEventSink = self.to_interface();
        // SAFETY: 介面指標都是有效的 COM 物件。
        unsafe { km.AdviseKeyEventSink(tid, &sink, true)? };
        let link = Link::connect(&crate::module_dir());
        with(&self.state, |s| {
            s.thread_mgr = Some(tm);
            s.client_id = tid;
            s.link = link;
        })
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
    fn OnSetFocus(&self, _foreground: BOOL) -> Result<()> {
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
        let accepted = with(&self.state, |s| s.link.test_key(event))?;
        Ok(accepted.into())
    }

    fn OnKeyDown(&self, pic: Ref<ITfContext>, wparam: WPARAM, _lparam: LPARAM) -> Result<BOOL> {
        let Some(event) = key_event(wparam.0 as u16, modifiers()) else {
            return Ok(FALSE);
        };
        let Some(effects) = with(&self.state, |s| s.link.key(event))? else {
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
        with(&self.state, |s| s.link.reset())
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
        for effect in &inner.effects {
            match effect {
                Effect::Commit(text) => inner.commit(ec, text)?,
                Effect::Preedit(p) => inner.show(ec, p)?,
                // 候選窗還沒畫出來；選字照常運作，只是看不到候選。
                Effect::PassThrough | Effect::Candidates(_) | Effect::HideCandidates => {}
            }
        }
        Ok(())
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl Inner {
    fn take_composition(&self) -> Result<Option<ITfComposition>> {
        with(&self.service.composition, |c| c.take())
    }

    /// 送出文字：有組字區就把它換成這段文字並結束組字，否則直接插入游標處。
    fn commit(&self, ec: u32, text: &str) -> Result<()> {
        // SAFETY: 都在 TSF 給的編輯工作階段 `ec` 之內。
        unsafe {
            match self.take_composition()? {
                Some(composition) => {
                    let range = composition.GetRange()?;
                    range.SetText(ec, 0, &wide(text))?;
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

    /// 顯示組字區，插入點放在游標處；內容是空的就結束組字。
    fn show(&self, ec: u32, preedit: &Preedit) -> Result<()> {
        let (text, caret) = preedit.layout();
        // SAFETY: 都在 TSF 給的編輯工作階段 `ec` 之內。
        unsafe {
            if text.is_empty() {
                if let Some(composition) = self.take_composition()? {
                    composition.GetRange()?.SetText(ec, 0, &[])?;
                    composition.EndComposition(ec)?;
                }
                return Ok(());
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
            self.place_caret(ec, &range, Some(caret))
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
