//! TSF 文字服務：把按鍵轉給引擎，把效果寫進宿主的文件。

use std::cell::{Cell, RefCell};
use std::mem::ManuallyDrop;
use std::ops::Deref;

use std::ops::Range;
use std::rc::Rc;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

use ime_options::Options;
use ime_options::shortcuts::{ReconvertKey, UserShortcuts};
use ime_protocol::{CandidateList, CannotReconvert, Effect, Notice, Preedit};
use windows::Win32::Foundation::{
    E_FAIL, E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL, FALSE, HANDLE, HWND, LPARAM, POINT, RECT, TRUE,
    WPARAM,
};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::StationsAndDesktops::{
    GetThreadDesktop, GetUserObjectInformationW, UOI_IO,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::System::Variant::{VARIANT, VT_I4};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetFocus, GetKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS,
    KEYBDINPUT, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput, VIRTUAL_KEY, VK_A,
    VK_CAPITAL, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::TextServices::{
    CLSID_TF_CategoryMgr, GUID_PROP_ATTRIBUTE, IEnumTfDisplayAttributeInfo,
    INSERT_TEXT_AT_SELECTION_FLAGS, ITfCandidateList, ITfCategoryMgr, ITfCompartment,
    ITfCompartmentEventSink, ITfCompartmentEventSink_Impl, ITfComposition, ITfCompositionSink,
    ITfCompositionSink_Impl, ITfContext, ITfContextComposition, ITfDisplayAttributeInfo,
    ITfDisplayAttributeProvider, ITfDisplayAttributeProvider_Impl, ITfDocumentMgr, ITfEditSession,
    ITfEditSession_Impl, ITfFnReconversion, ITfFnReconversion_Impl, ITfFunction_Impl,
    ITfFunctionProvider, ITfFunctionProvider_Impl, ITfInsertAtSelection, ITfKeyEventSink,
    ITfKeyEventSink_Impl, ITfKeystrokeMgr, ITfLangBarItemButton, ITfLangBarItemMgr, ITfRange,
    ITfSource, ITfSourceSingle, ITfTextInputProcessor_Impl, ITfTextInputProcessorEx,
    ITfTextInputProcessorEx_Impl, ITfThreadFocusSink, ITfThreadFocusSink_Impl, ITfThreadMgr,
    ITfThreadMgrEventSink, ITfThreadMgrEventSink_Impl, TF_AE_NONE, TF_ANCHOR_END, TF_ANCHOR_START,
    TF_CONTEXT_EDIT_CONTEXT_FLAGS, TF_DEFAULT_SELECTION, TF_ES_READ, TF_ES_READWRITE, TF_ES_SYNC,
    TF_IAS_QUERYONLY, TF_SELECTION, TF_SELECTIONSTYLE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GUITHREADINFO, GetGUIThreadInfo, PostMessageW, WM_KEYDOWN,
};
use windows_core::{
    BOOL, BSTR, ComObject, Error, GUID, IUnknown, IUnknownImpl, Interface, OutRef, Ref, Result,
    implement,
};

use crate::attributes::{ATTRIBUTES, AttributeInfo, EnumAttributes};
use crate::candidate::CandidateWindow;
use crate::indicator::{Indicator, Look};
use crate::keys::{Mode, Modifiers, ShiftTap, is_chord, is_fullwidth_toggle, key_event};
use crate::link::{Link, Target};
use crate::mode;
use crate::owner;
use crate::password;
use crate::pill::Pill;
use crate::present::{self, Bounds, Marks};
use crate::retry::RetryTimer;
use crate::surrounding;
use crate::theme_watch::ThemeWatch;
use crate::ui_element::UiElementController;

/// 斷線期間多久檢查一次能不能重連；真正嘗試的間隔由 [`Link::restore`] 決定。
const RETRY_TICK: Duration = Duration::from_secs(1);

/// TSF 只在建立文字服務的那條 STA 執行緒上呼叫它，但 `windows` 要求 COM 物件是
/// `Send + Sync`。這個包裝承諾內容只在那條執行緒上使用。
pub(crate) struct Sta<T>(pub(crate) T);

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

struct CompartmentSlot {
    compartment: ITfCompartment,
    cookie: Option<u32>,
}

struct State {
    thread_mgr: Option<ITfThreadMgr>,
    client_id: u32,
    link: Link,
    /// 三種底線 attribute 在這個執行緒的 TfGuidAtom（順序同 `ATTRIBUTES`）；0 表示沒拿到。
    atoms: [u32; 3],
    /// 執行緒焦點與文件焦點事件的訂閱。
    cookies: Vec<u32>,
    /// 單按 Shift 的偵測。
    tap: ShiftTap,
    /// 宿主先問過（OnTestKeyDown）才交來這個按鍵。
    tested: bool,
    /// 目前的中英模式（全域 compartment 的值，變動時由 OnChange 更新）。
    english: bool,
    /// 目前的全半形英數模式（全域 compartment 的值）。
    fullwidth: bool,
    /// 半形標點設定；啟用輸入法與宿主回到前景時重讀。
    halfwidth_punctuation: bool,
    /// 打開了 Ctrl 標點；和半形標點同時重讀。
    ctrl_punctuation: bool,
    /// 關掉了自動補聲調；和半形標點同時重讀。
    strict_tones: bool,
    /// 關掉了鄰鍵容錯；和半形標點同時重讀。
    strict_keys: bool,
    /// 開著的模糊音，一組一個位元；和半形標點同時重讀。
    fuzzy: u8,
    /// 打開了中英混打；和半形標點同時重讀。
    mixed_english: bool,
    /// 使用者選的快捷鍵；和半形標點同時重讀。
    shortcuts: UserShortcuts,
    /// 重新轉換一個字時列出它的讀音；和半形標點同時重讀。
    reading_lookup: bool,
    /// 焦點是否在密碼欄位（強制半形英文，離開後還原原本模式）。
    password: bool,
    /// 宿主要求在有焦點的文件裡停用輸入法（見 [`mode::keyboard_disabled`]）：按鍵都不接手，
    /// 但仍然可以切換模式。
    keyboard_disabled: bool,
    /// 所有程式共用的模式 compartment 與它的變動通知訂閱。
    compartment: Option<CompartmentSlot>,
    /// 所有程式共用的全半形 compartment 與它的變動通知訂閱。
    fullwidth_compartment: Option<CompartmentSlot>,
    /// 工作列指示器。
    indicator: Option<ComObject<Indicator>>,
}

impl State {
    /// 重讀使用者的打字選項；啟用輸入法與宿主回到前景時呼叫。
    fn read_options(&mut self) {
        let options = Options::default();
        self.halfwidth_punctuation = options.halfwidth_punctuation();
        self.ctrl_punctuation = options.ctrl_punctuation();
        self.strict_tones = !options.tone_guessing();
        self.strict_keys = !options.neighbouring_keys();
        self.fuzzy = options.active_fuzzy_pairs();
        self.mixed_english = options.mixed_english();
        self.shortcuts = options.shortcuts();
        self.reading_lookup = options.reading_lookup();
    }

    fn look(&self) -> Look {
        Look {
            english: self.english,
            caps_lock: modifiers().caps_lock,
            fullwidth: self.fullwidth,
            password: self.password,
            degraded: self.link.in_trouble(Instant::now()),
        }
    }
}

#[implement(
    ITfTextInputProcessorEx,
    ITfKeyEventSink,
    ITfCompositionSink,
    ITfDisplayAttributeProvider,
    ITfThreadFocusSink,
    ITfThreadMgrEventSink,
    ITfCompartmentEventSink,
    ITfFunctionProvider,
    ITfFnReconversion
)]
pub struct TextService {
    state: Sta<RefCell<State>>,
    /// 宿主文件裡正在進行的組字（組字區所在的範圍）。
    composition: Sta<RefCell<Option<ITfComposition>>>,
    /// 開始組字時的欄位視窗；宿主沒有提供時是 `None`。
    composing_window: Sta<Cell<Option<HWND>>>,
    /// 候選窗；第一次有候選時才建立。和 `state` 分開，畫圖時不必借用其他狀態。
    window: Sta<RefCell<Option<CandidateWindow>>>,
    /// TSF 候選清單 UI element（給全螢幕遊戲或自繪宿主取用）。
    ui_element: Sta<RefCell<UiElementController>>,
    /// 模式切換小膠囊；第一次切換時才建立。
    pill: Sta<RefCell<Option<Pill>>>,
    /// 深淺色改變時重畫指示器；啟用期間存在。
    theme_watch: Sta<RefCell<Option<ThemeWatch>>>,
    /// 斷線時定時重連；只在斷線、而且這條執行緒有焦點時存在。
    retry_timer: Sta<RefCell<Option<RetryTimer>>>,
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
                tap: ShiftTap::default(),
                tested: false,
                english: false,
                fullwidth: false,
                halfwidth_punctuation: false,
                ctrl_punctuation: false,
                strict_tones: true,
                strict_keys: false,
                fuzzy: 0,
                mixed_english: false,
                shortcuts: UserShortcuts::default(),
                reading_lookup: false,
                password: false,
                keyboard_disabled: false,
                compartment: None,
                fullwidth_compartment: None,
                indicator: None,
            })),
            composition: Sta(RefCell::new(None)),
            composing_window: Sta(Cell::new(None)),
            window: Sta(RefCell::new(None)),
            ui_element: Sta(RefCell::new(UiElementController::default())),
            pill: Sta(RefCell::new(None)),
            theme_watch: Sta(RefCell::new(None)),
            retry_timer: Sta(RefCell::new(None)),
        }
    }

    fn hide_pill(&self) {
        if let Ok(pill) = self.pill.try_borrow() {
            if let Some(p) = pill.as_ref() {
                p.hide();
            }
        }
    }

    /// 在 `anchor` 旁浮出模式小膠囊。
    fn show_pill(&self, context: Option<&ITfContext>, text: &str, anchor: Bounds) {
        self.with_pill(context, |pill| pill.show(text, anchor));
    }

    /// 收起候選窗的提示（候選窗關掉了，或剛復原）；模式小膠囊照常淡出。
    fn hide_notice(&self) {
        if let Ok(pill) = self.pill.try_borrow() {
            if let Some(p) = pill.as_ref() {
                p.hide_notice();
            }
        }
    }

    /// 對 `context` 的小膠囊做 `f`，需要時建立；畫不出來不影響打字。
    fn with_pill(&self, context: Option<&ITfContext>, f: impl FnOnce(&Pill) -> Result<()>) {
        let owner = owner::window_of(context);
        let _ = with(&self.pill, |slot| {
            if !slot.as_ref().is_some_and(|p| p.belongs_to(owner)) {
                // 先摧毀舊的，才能重新註冊視窗類別。
                *slot = None;
                *slot = Pill::new(owner).ok();
            }
            if let Some(pill) = slot.as_ref() {
                let _ = f(pill);
            }
        });
    }

    /// 關閉候選窗與 TSF 候選清單 UI element（送出、清除、切換文件、停用時）。
    fn hide_candidates(&self) {
        if let Ok(mut ui) = self.ui_element.try_borrow_mut() {
            ui.end();
        }
        self.with_window(CandidateWindow::hide);
        self.hide_notice();
    }

    /// 對 `context` 的候選窗做 `f`，需要時建立；畫不出來不影響打字。
    fn with_window_for(&self, context: &ITfContext, f: impl FnOnce(&CandidateWindow)) {
        let owner = owner::window_of(Some(context));
        let _ = with(&self.window, |slot| {
            if !slot.as_ref().is_some_and(|w| w.belongs_to(owner)) {
                // 先摧毀舊的，才能重新註冊視窗類別。
                *slot = None;
                *slot = CandidateWindow::new(owner).ok();
            }
            if let Some(window) = slot.as_ref() {
                f(window);
            }
        });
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
        // 候選窗、TSF UI element 與小膠囊屬於這條執行緒，停用時一起收掉；失敗也要繼續取消下面的訂閱。
        if let Ok(mut ui) = self.ui_element.try_borrow_mut() {
            ui.end();
        }
        let _ = with(&self.window, |w| *w = None);
        let _ = with(&self.pill, |p| *p = None);
        let _ = with(&self.theme_watch, |w| *w = None);
        let _ = with(&self.retry_timer, |t| *t = None);
        let (thread_mgr, client_id, cookies, compartment, fullwidth_compartment, indicator) =
            with(&self.state, |s| {
                s.link = Link::off();
                (
                    s.thread_mgr.take(),
                    s.client_id,
                    std::mem::take(&mut s.cookies),
                    s.compartment.take(),
                    s.fullwidth_compartment.take(),
                    s.indicator.take(),
                )
            })?;
        for entry in [compartment, fullwidth_compartment].into_iter().flatten() {
            if let Some(cookie) = entry.cookie {
                if let Ok(source) = entry.compartment.cast::<ITfSource>() {
                    // SAFETY: cookie 是 ActivateEx 時 AdviseSink 給的。
                    let _ = unsafe { source.UnadviseSink(cookie) };
                }
            }
        }
        if let Some(indicator) = indicator {
            // 指示器持有切換模式的回呼（回呼又持有文字服務），先解開。
            indicator.on_click(None);
            if let Some(items) = thread_mgr
                .as_ref()
                .and_then(|tm| tm.cast::<ITfLangBarItemMgr>().ok())
            {
                let item: ITfLangBarItemButton = indicator.to_interface();
                // SAFETY: 介面指標有效。
                let _ = unsafe { items.RemoveItem(&item) };
            }
        }
        if let Some(tm) = thread_mgr {
            if let Ok(single) = tm.cast::<ITfSourceSingle>() {
                // SAFETY: `client_id` 是 Activate 時拿到的那個；沒登記過時只會回傳錯誤。
                let _ = unsafe { single.UnadviseSingleSink(client_id, &ITfFunctionProvider::IID) };
            }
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
        // Win+/ 由 TSF 攔下，再向這裡要 ITfFnReconversion；登記不了只是不能重新轉換。
        if let Ok(single) = tm.cast::<ITfSourceSingle>() {
            let provider = as_unknown(self.to_interface::<ITfFunctionProvider>());
            // SAFETY: 介面指標都是有效的 COM 物件。
            let _ = unsafe { single.AdviseSingleSink(tid, &ITfFunctionProvider::IID, &provider) };
        }
        let link = Link::connect(crate::module_dir(), Instant::now());
        let atoms = register_atoms();
        // 模式所有程式共用：讀目前的值，並訂閱別的程式切換時的通知。
        // 即使訂閱通知失敗，仍保留 compartment 本身以便讀寫。
        let subscribe = |guid: &GUID| {
            mode::compartment(&tm, guid).map(|compartment| {
                let cookie = compartment.cast::<ITfSource>().ok().and_then(|source| {
                    let sink: ITfCompartmentEventSink = self.to_interface();
                    // SAFETY: 介面指標都是有效的 COM 物件。
                    unsafe { source.AdviseSink(&ITfCompartmentEventSink::IID, &sink) }.ok()
                });
                CompartmentSlot {
                    compartment,
                    cookie,
                }
            })
        };
        let compartment = subscribe(&mode::GUID_MODE);
        let fullwidth_compartment = subscribe(&mode::GUID_FULLWIDTH);
        let english = compartment
            .as_ref()
            .is_some_and(|slot| mode::read(&slot.compartment));
        let fullwidth = fullwidth_compartment
            .as_ref()
            .is_some_and(|slot| mode::read(&slot.compartment));
        let hwnd_password = password::from_focused_hwnd();
        let indicator = with(&self.state, |s| {
            s.thread_mgr = Some(tm.clone());
            s.client_id = tid;
            s.link = link;
            s.atoms = atoms;
            s.cookies = cookies;
            s.english = english;
            s.fullwidth = fullwidth;
            s.read_options();
            s.password = hwnd_password;
            s.compartment = compartment;
            s.fullwidth_compartment = fullwidth_compartment;
            let indicator = ComObject::new(Indicator::new(crate::CLSID, s.look()));
            s.indicator = Some(indicator.clone());
            indicator
        })?;
        // 點工作列指示器等於單按 Shift。指示器加不上去不影響打字。
        let service = self.to_object();
        indicator.on_click(Some(Box::new(move || service.toggle_mode(None))));
        if let Ok(items) = tm.cast::<ITfLangBarItemMgr>() {
            let item: ITfLangBarItemButton = indicator.to_interface();
            // SAFETY: 介面指標有效。
            let _ = unsafe { items.AddItem(&item) };
        }
        let watch = ThemeWatch::new(indicator).ok();
        let _ = with(&self.theme_watch, |w| *w = watch);
        if !hwnd_password {
            self.check_password(self.focused_context(), false);
        }
        self.sync_standard_compartments();
        self.refresh_indicator();
        Ok(())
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

/// 把介面指標原封不動當成 `IUnknown` 交出去。`cast` 會換成物件自己的 IUnknown，而 TSF 直接把
/// `GetFunction` 的結果當成它要的介面使用。
fn as_unknown<T: Interface>(interface: T) -> IUnknown {
    // SAFETY: 每個 COM 介面的 vtable 開頭都是 IUnknown；參考計數跟著移交。
    unsafe { IUnknown::from_raw(interface.into_raw()) }
}

impl ITfFunctionProvider_Impl for TextService_Impl {
    fn GetType(&self) -> Result<GUID> {
        Ok(crate::CLSID)
    }

    fn GetDescription(&self) -> Result<BSTR> {
        Ok(crate::DISPLAY_NAME.into())
    }

    fn GetFunction(&self, _rguid: *const GUID, riid: *const GUID) -> Result<IUnknown> {
        // SAFETY: TSF 給的指標；空指標當成不支援的功能。
        match unsafe { riid.as_ref() } {
            Some(&ITfFnReconversion::IID) => {
                Ok(as_unknown(self.to_interface::<ITfFnReconversion>()))
            }
            _ => Err(E_NOINTERFACE.into()),
        }
    }
}

impl ITfFunction_Impl for TextService_Impl {
    fn GetDisplayName(&self) -> Result<BSTR> {
        Ok("重新轉換".into())
    }
}

impl ITfFnReconversion_Impl for TextService_Impl {
    /// 密碼欄位與停用輸入法的文件以外都答應；有沒有字可以轉由 `Reconvert` 判斷，沒有時會告訴使用者。
    fn QueryRange(
        &self,
        range: Ref<ITfRange>,
        new_range: OutRef<ITfRange>,
        convertable: *mut BOOL,
    ) -> Result<()> {
        let blocked = with(&self.state, |s| s.password || s.keyboard_disabled)?;
        // SAFETY: 介面指標有效。
        let of = range.as_ref().and_then(|r| unsafe { r.GetContext() }.ok());
        trace(&format!(
            "QueryRange context={:?}",
            of.as_ref().map(|c| c.as_raw())
        ));
        // SAFETY: TSF 給的指標；`convertable` 可以是空的。
        unsafe {
            if let Some(convertable) = convertable.as_mut() {
                *convertable = (!blocked).into();
            }
            let sent = (!blocked)
                .then(|| range.as_ref().and_then(|r| self.sent_before(r)))
                .flatten();
            let given = || range.as_ref().map(|r| r.Clone()).transpose();
            new_range.write(sent.map_or_else(given, |sent| Ok(Some(sent)))?)
        }
    }

    fn GetReconversion(&self, _range: Ref<ITfRange>) -> Result<ITfCandidateList> {
        Err(E_NOTIMPL.into())
    }

    /// Win+/，或宿主自己的「重新轉換」選單。使用者換了別的快捷鍵時不理 Win+/；TSF 不說是誰
    /// 要的，只能看 Windows 鍵是不是按著。
    fn Reconvert(&self, range: Ref<ITfRange>) -> Result<()> {
        trace(&format!("Reconvert given={}", range.as_ref().is_some()));
        let chosen = with(&self.state, |s| s.shortcuts.reconvert)?;
        if chosen != ReconvertKey::WinSlash && win_held() {
            return Ok(());
        }
        self.reconvert(None, range.cloned());
        Ok(())
    }
}

impl ITfThreadFocusSink_Impl for TextService_Impl {
    /// 宿主回到前景：離開期間 Caps Lock、模式或焦點欄位可能變了，重新同步狀態與指示器。
    fn OnSetThreadFocus(&self) -> Result<()> {
        trace("OnSetThreadFocus");
        let _ = with(&self.state, |s| {
            if let Some(slot) = &s.compartment {
                s.english = mode::read(&slot.compartment);
            }
            if let Some(slot) = &s.fullwidth_compartment {
                s.fullwidth = mode::read(&slot.compartment);
            }
            s.read_options();
            s.link.restore(Instant::now());
        });
        self.check_password(self.focused_context(), false);
        self.sync_standard_compartments();
        Ok(())
    }

    /// 切到別的程式：未送出的組字留在原文件並結束組字、重置引擎，關閉候選窗與小膠囊。
    fn OnKillThreadFocus(&self) -> Result<()> {
        trace("OnKillThreadFocus");
        self.settle_focus_loss();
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

    /// 同一個程式裡換到別的文件（例如另一個分頁或欄位）：結束原組字區並重檢是否為密碼欄位。
    fn OnSetFocus(&self, focus: Ref<ITfDocumentMgr>, _prev: Ref<ITfDocumentMgr>) -> Result<()> {
        // SAFETY: TSF 傳入的文件管理員指標有效。
        let context = focus.as_ref().and_then(|dm| unsafe { dm.GetTop().ok() });
        trace(&format!(
            "OnSetFocus context={:?} parent={:?} window={:?} composing={} in={} composing_window={:?}",
            context.as_ref().map(|c| c.as_raw()),
            context
                .as_ref()
                .and_then(surrounding::parent)
                .map(|c| c.as_raw()),
            owner::window_of(context.as_ref()),
            with(&self.composition, |c| c.is_some()).unwrap_or(false),
            context.as_ref().is_some_and(|c| self.is_composing_in(c)),
            self.composing_window.get(),
        ));
        if !context.as_ref().is_some_and(|c| self.is_composing_in(c)) {
            self.settle_focus_loss();
        }
        self.check_password(context, false);
        Ok(())
    }

    fn OnPushContext(&self, pic: Ref<ITfContext>) -> Result<()> {
        self.check_password(pic.cloned(), false);
        Ok(())
    }

    fn OnPopContext(&self, _pic: Ref<ITfContext>) -> Result<()> {
        self.check_password(self.focused_context(), false);
        Ok(())
    }
}

/// 只在這個分支：把事件的順序寫進檔案，查 Win+/ 之後組字為什麼結束。
fn trace(what: &str) {
    use std::io::Write;
    let path = std::env::temp_dir().join("typin-trace.txt");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        // SAFETY: 只查詢。
        let (thread, focus) = unsafe { (GetCurrentThreadId(), GetFocus()) };
        let _ = writeln!(
            f,
            "{:?} pid={} tid={thread} focus={focus:?} {what}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default(),
            std::process::id()
        );
    }
}

/// 組字中的 Ctrl+A：引擎送出組字區，之後由宿主全選（D27）。
fn is_select_all(event: ime_protocol::KeyEvent) -> bool {
    event.key == ime_protocol::Key::Char('a') && event.ctrl && !event.alt && !event.shift
}

/// 宿主問過我們要不要接手的 Ctrl+A 已經算我們的了，還給它沒有用，要再交一次。送出的字要先到，
/// 順序反過來的話，全選時還沒有字。傳統的欄位等我們回來之後才收到字，所以替使用者再按一次：
/// 真的按鍵排在所有訊息後面。其他宿主的字已經在文件裡，寄訊息就好，才不會排到使用者接著打的
/// 按鍵後面。
fn pass_select_all_on(context: &ITfContext, wparam: WPARAM, lparam: LPARAM) {
    let classic = surrounding::parent(context).is_some();
    trace(&format!("pass_select_all_on classic={classic}"));
    if classic && receives_input() && send_input(&select_all_keys(ctrl_is_held())) {
        return;
    }
    // SAFETY: 只寄給這條執行緒自己的視窗，沒有傳指標。
    unsafe {
        let window = GetFocus();
        if !window.is_invalid() {
            let _ = PostMessageW(Some(window), WM_KEYDOWN, wparam, lparam);
        }
    }
}

/// 要按下（`true`）與放開的鍵。使用者還按著 Ctrl 時不能替他放開，否則接著按的 C 會變成打字。
fn select_all_keys(ctrl_held: bool) -> Vec<(VIRTUAL_KEY, bool)> {
    let a = [(VK_A, true), (VK_A, false)];
    if ctrl_held {
        a.to_vec()
    } else {
        [&[(VK_CONTROL, true)], &a[..], &[(VK_CONTROL, false)]].concat()
    }
}

/// Ctrl 現在是不是真的按著。不看 `GetKeyState`：那是正在處理的按鍵當時的狀態，可能已經放開了。
fn ctrl_is_held() -> bool {
    // SAFETY: 沒有前置條件。
    unsafe { GetAsyncKeyState(i32::from(VK_CONTROL.0)) < 0 }
}

/// 這條執行緒的桌面就是使用者正在用的那一個。在別的桌面上送出的按鍵不能跑到使用者的畫面。
fn receives_input() -> bool {
    let mut receives = BOOL(0);
    // SAFETY: 桌面代碼不必關閉；緩衝區是一個 BOOL，大小正確。
    unsafe {
        GetThreadDesktop(GetCurrentThreadId()).is_ok_and(|desktop| {
            GetUserObjectInformationW(
                HANDLE(desktop.0),
                UOI_IO,
                Some((&raw mut receives).cast()),
                size_of::<BOOL>() as u32,
                None,
            )
            .is_ok()
        }) && receives.as_bool()
    }
}

/// 送出按鍵；系統不收時回傳 `false`。
fn send_input(keys: &[(VIRTUAL_KEY, bool)]) -> bool {
    let inputs: Vec<INPUT> = keys
        .iter()
        .map(|&(key, down)| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: key,
                    // SAFETY: 沒有前置條件。
                    wScan: unsafe { MapVirtualKeyW(key.0.into(), MAPVK_VK_TO_VSC) } as u16,
                    dwFlags: if down {
                        KEYBD_EVENT_FLAGS(0)
                    } else {
                        KEYEVENTF_KEYUP
                    },
                    ..Default::default()
                },
            },
        })
        .collect();
    // SAFETY: 陣列有效，大小正確。
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) as usize == inputs.len() }
}

fn key_down(vk: u16) -> bool {
    // SAFETY: GetKeyState 沒有前置條件。
    unsafe { GetKeyState(i32::from(vk)) < 0 }
}

fn modifiers() -> Modifiers {
    // SAFETY: GetKeyState 沒有前置條件；最低位元是切換狀態。
    let caps_lock = unsafe { GetKeyState(i32::from(VK_CAPITAL.0)) } & 1 != 0;
    Modifiers {
        shift: key_down(VK_SHIFT.0),
        ctrl: key_down(VK_CONTROL.0),
        alt: key_down(VK_MENU.0),
        caps_lock,
    }
}

/// 按住了 Ctrl、Alt 或 Windows 鍵：這時的 Shift 是組合鍵的一部分，不算單按。
fn chorded(m: Modifiers) -> bool {
    m.ctrl || m.alt || win_held()
}

fn win_held() -> bool {
    key_down(VK_LWIN.0) || key_down(VK_RWIN.0)
}

impl ITfKeyEventSink_Impl for TextService_Impl {
    fn OnSetFocus(&self, foreground: BOOL) -> Result<()> {
        // 換成別的輸入法接手按鍵：未送出的組字留在文件裡並結束組字，關掉候選窗與小膠囊。
        if !foreground.as_bool() {
            self.settle_focus_loss();
        }
        Ok(())
    }

    fn OnTestKeyDown(&self, pic: Ref<ITfContext>, wparam: WPARAM, _lparam: LPARAM) -> Result<BOOL> {
        // 每次按鍵都即時重查密碼欄位，避免同一個 ITfContext 內切換 <input> 或動態切換
        // 顯示密碼樣式時用到舊快取。
        self.check_password(pic.cloned(), true);
        let event = match self.prepare_key_down(wparam)? {
            KeyAction::PassThrough => return Ok(FALSE),
            KeyAction::ToggleFullwidth | KeyAction::Reconvert => return Ok(TRUE),
            KeyAction::Forward(event) => event,
        };
        let accepted = with(&self.state, |s| {
            s.tested = true;
            s.link.test_key(event, Instant::now())
        })?;
        settle_dropped_link(self);
        self.refresh_indicator();
        Ok(accepted.into())
    }

    fn OnKeyDown(&self, pic: Ref<ITfContext>, wparam: WPARAM, lparam: LPARAM) -> Result<BOOL> {
        let event = match self.prepare_key_down(wparam)? {
            KeyAction::PassThrough => return Ok(FALSE),
            KeyAction::ToggleFullwidth => {
                self.toggle_fullwidth();
                return Ok(TRUE);
            }
            KeyAction::Reconvert => {
                self.reconvert(pic.cloned(), None);
                return Ok(TRUE);
            }
            KeyAction::Forward(event) => event,
        };
        // 英文鍵不選字，不必讀宿主的文字。
        if !event.english && !event.caps_lock {
            self.send_surrounding_text(pic.as_ref());
        }
        let (tested, effects) = with(&self.state, |s| {
            let tested = std::mem::take(&mut s.tested);
            (tested, s.link.key(event, Instant::now()))
        })?;
        settle_dropped_link(self);
        self.refresh_indicator();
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
                reclaim: None,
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
        if is_select_all(event) {
            if !tested {
                return Ok(FALSE);
            }
            pass_select_all_on(&context, wparam, lparam);
        }
        Ok(TRUE)
    }

    /// 放開按鍵一律交還宿主；單按 Shift 在這裡切換模式，Caps Lock 在這裡提示。
    fn OnTestKeyUp(&self, pic: Ref<ITfContext>, wparam: WPARAM, _lparam: LPARAM) -> Result<BOOL> {
        self.key_up(pic.cloned(), wparam.0 as u16);
        Ok(FALSE)
    }

    /// 通常不會被呼叫（OnTestKeyUp 都回 FALSE）；萬一被直接呼叫，單按也只算一次。
    fn OnKeyUp(&self, pic: Ref<ITfContext>, wparam: WPARAM, _lparam: LPARAM) -> Result<BOOL> {
        self.key_up(pic.cloned(), wparam.0 as u16);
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
        trace("OnCompositionTerminated");
        with(&self.composition, |c| *c = None)?;
        self.hide_candidates();
        with(&self.state, |s| s.link.reset(Instant::now()))
    }
}

impl ITfCompartmentEventSink_Impl for TextService_Impl {
    /// 別的程式（或自己）切換了中英或全半形模式。
    fn OnChange(&self, rguid: *const GUID) -> Result<()> {
        // SAFETY: TSF 給的指標；空指標當成不相關。
        let guid = unsafe { rguid.as_ref() };
        let changed = with(&self.state, |s| {
            if guid == Some(&mode::GUID_MODE) {
                if let Some(slot) = &s.compartment {
                    s.english = mode::read(&slot.compartment);
                }
                true
            } else if guid == Some(&mode::GUID_FULLWIDTH) {
                if let Some(slot) = &s.fullwidth_compartment {
                    s.fullwidth = mode::read(&slot.compartment);
                }
                true
            } else {
                false
            }
        })?;
        if changed {
            self.sync_standard_compartments();
            self.refresh_indicator();
        }
        Ok(())
    }
}

enum KeyAction {
    PassThrough,
    ToggleFullwidth,
    Reconvert,
    Forward(ime_protocol::KeyEvent),
}

impl TextService_Impl {
    /// 統一處理按鍵按下前的密碼欄位攔截、單按 Shift 追蹤與 Shift+Space 全半形切換。
    fn prepare_key_down(&self, wparam: WPARAM) -> Result<KeyAction> {
        let vk = wparam.0 as u16;
        let m = modifiers();
        with(&self.state, |s| {
            if s.password {
                s.tap = ShiftTap::default();
                return KeyAction::PassThrough;
            }
            s.tap.key_down(vk, chorded(m));
            if s.keyboard_disabled {
                return KeyAction::PassThrough;
            }
            if is_fullwidth_toggle(vk, m) {
                return KeyAction::ToggleFullwidth;
            }
            if let ReconvertKey::Chord(chord) = s.shortcuts.reconvert
                && is_chord(vk, m, chord)
                && !win_held()
            {
                return KeyAction::Reconvert;
            }
            let mode = Mode {
                english: s.english,
                fullwidth: s.fullwidth,
                halfwidth_punctuation: s.halfwidth_punctuation,
                ctrl_punctuation: s.ctrl_punctuation,
                strict_tones: s.strict_tones,
                strict_keys: s.strict_keys,
                fuzzy: s.fuzzy,
                mixed_english: s.mixed_english,
                shortcuts: s.shortcuts.typing,
            };
            match key_event(vk, m, mode) {
                Some(event) => KeyAction::Forward(event),
                None => KeyAction::PassThrough,
            }
        })
    }

    /// 還沒開始組字時，把游標前的文字送給引擎，讓接下來這次組字的重排當作上下文。
    /// 組字中不再讀：組字區之前的文字不會變。讀不到時送空字串，等同沒有周邊文字。
    fn send_surrounding_text(&self, context: Option<&ITfContext>) {
        let Some(context) = context else { return };
        if !with(&self.composition, |c| c.is_none()).unwrap_or(false) {
            return;
        }
        let Ok((client_id, true)) = with(&self.state, |s| (s.client_id, s.link.is_up())) else {
            return;
        };
        let text = Rc::new(RefCell::new(String::new()));
        let session: ITfEditSession = SurroundingSession {
            context: Sta(context.clone()),
            text: Sta(Rc::clone(&text)),
        }
        .into();
        let flags = TF_CONTEXT_EDIT_CONTEXT_FLAGS(TF_ES_SYNC.0 | TF_ES_READ.0);
        // SAFETY: 在按鍵回呼裡可以要求同步的唯讀編輯工作階段；宿主不給時 `text` 維持空的。
        let _ = unsafe { context.RequestEditSession(client_id, &session, flags) };
        let text = text.take();
        let _ = with(&self.state, |s| {
            s.link.surrounding_text(text, Instant::now())
        });
    }

    /// 重新轉換：把選取的文字放回組字區，沒有選取時是游標前剛送出的那一段；不能轉就浮出小膠囊
    /// 說明原因。`given` 是宿主指定的範圍。正在組字、在密碼欄位或宿主停用了輸入法時不做事。
    fn reconvert(&self, context: Option<ITfContext>, given: Option<ITfRange>) {
        let Ok((client_id, false)) = with(&self.state, |s| {
            (s.client_id, s.password || s.keyboard_disabled)
        }) else {
            return;
        };
        if !with(&self.composition, |c| c.is_none()).unwrap_or(false) {
            return;
        }
        // SAFETY: TSF 傳入的範圍有效。
        let of_range = given.as_ref().and_then(|r| unsafe { r.GetContext() }.ok());
        let context = context.or(of_range).or_else(|| self.focused_context());
        let place = context.map(|c| self.locate(c));
        trace(&format!(
            "reconvert typing={:?} parent={:?}",
            place.as_ref().map(|p| p.typing.as_raw()),
            place
                .as_ref()
                .and_then(|p| p.parent.as_ref())
                .map(|p| p.as_raw())
        ));
        let result = place
            .as_ref()
            .ok_or(CannotReconvert::Nothing)
            .and_then(|place| self.restore(place, given, client_id));
        trace(&format!("reconvert done ok={}", result.is_ok()));
        settle_dropped_link(self);
        self.refresh_indicator();
        if let Err(reason) = result {
            self.announce(place.map(|p| p.typing), why_not(reason), Vec::new());
        }
    }

    /// 沒有選取時會轉換的那一段：`range` 前面剛送出的文字。傳統的欄位只讓我們改一開始答應要轉的
    /// 範圍，所以要先算出來。有選取、正在組字或沒有可以轉的字時是 `None`。
    fn sent_before(&self, range: &ITfRange) -> Option<ITfRange> {
        if !with(&self.composition, |c| c.is_none()).unwrap_or(false) {
            return None;
        }
        // SAFETY: 介面指標有效。
        let context = unsafe { range.GetContext() }.ok()?;
        // SAFETY: 同上。
        let status = unsafe { context.GetStatus() };
        trace(&format!(
            "sent_before status={:?} parent={}",
            status.map(|s| (s.dwDynamicFlags, s.dwStaticFlags)),
            surrounding::parent(&context).is_some()
        ));
        let client_id = with(&self.state, |s| s.client_id).ok()?;
        let found = Rc::new(RefCell::new(None));
        let read = TargetSession {
            context: Sta(context.clone()),
            given: Sta(Some(range.clone())),
            found: Sta(Rc::clone(&found)),
        };
        if !run_now(&context, client_id, read, TF_ES_READ) {
            trace("sent_before: no read session");
            return None;
        }
        let (target, None) = found.take()? else {
            return None;
        };
        // 只問引擎會收回哪些字；問完清掉，剛送出的那一段它還記得。
        let effects = with(&self.state, |s| {
            let effects = s.link.reconvert(target, false, Instant::now());
            s.link.reset(Instant::now());
            effects
        })
        .ok()?
        .ok()?;
        let text = effects.into_iter().find_map(|e| match e {
            Effect::Reclaim(text) => Some(text),
            _ => None,
        })?;
        let sent = Rc::new(RefCell::new(None));
        let find = SentSession {
            context: Sta(context.clone()),
            text,
            sent: Sta(Rc::clone(&sent)),
        };
        let ok = run_now(&context, client_id, find, TF_ES_READ);
        trace(&format!("sent_before: found={ok}"));
        sent.take()
    }

    /// `context` 的文字在哪裡、組字區要放在哪裡。
    fn locate(&self, context: ITfContext) -> Place {
        if let Some(parent) = surrounding::parent(&context) {
            return Place {
                typing: context,
                parent: Some(parent),
            };
        }
        // 宿主給的可能就是父文件；組字仍然要在按鍵用的那份暫時文件裡。按 Win+/ 時 Windows 會
        // 暫時把焦點移到父文件，所以不能只看有焦點的那一份。
        let thread_mgr = with(&self.state, |s| s.thread_mgr.clone()).ok().flatten();
        let typing = thread_mgr.and_then(|tm| surrounding::transitory(&tm, &context));
        match typing {
            Some(typing) => Place {
                typing,
                parent: Some(context),
            },
            None => Place {
                typing: context,
                parent: None,
            },
        }
    }

    /// 正在 `context` 的欄位裡組字。不支援 TSF 的欄位有兩份文件，焦點在兩份之間移動不算離開；
    /// 但按鍵用的那一份是所有欄位共用的，所以還要看是不是同一個視窗。
    fn is_composing_in(&self, context: &ITfContext) -> bool {
        let Ok(Some(composition)) = with(&self.composition, |c| c.clone()) else {
            return false;
        };
        // SAFETY: 介面指標有效。
        let Ok(typing) = (unsafe { composition.GetRange().and_then(|r| r.GetContext()) }) else {
            return false;
        };
        let same_document = typing.as_raw() == context.as_raw()
            || surrounding::parent(&typing).is_some_and(|p| p.as_raw() == context.as_raw());
        same_document && crate::owner::window_of(Some(context)) == self.composing_window.get()
    }

    /// 讀要轉換的文字、問引擎、放回組字區。宿主不讓寫時文件不變，當成沒有可以轉的字。
    fn restore(
        &self,
        place: &Place,
        given: Option<ITfRange>,
        client_id: u32,
    ) -> std::result::Result<(), CannotReconvert> {
        let nothing = CannotReconvert::Nothing;
        let document = place.parent.as_ref().unwrap_or(&place.typing);
        // 範圍只能在它自己的文件裡用。SAFETY: 介面指標有效。
        let given = given
            .filter(|r| unsafe { r.GetContext() }.is_ok_and(|c| c.as_raw() == document.as_raw()));
        let found = Rc::new(RefCell::new(None));
        let read = TargetSession {
            context: Sta(document.clone()),
            given: Sta(given),
            found: Sta(Rc::clone(&found)),
        };
        if !run_now(document, client_id, read, TF_ES_READ) {
            return Err(nothing);
        }
        let (target, range) = found.take().ok_or(nothing)?;
        trace(&format!(
            "target before={} selected={} after={}",
            target.before.chars().count(),
            target.selected.chars().count(),
            target.after.chars().count()
        ));
        let effects = with(&self.state, |s| {
            s.link.reconvert(target, s.reading_lookup, Instant::now())
        })
        .unwrap_or(Err(nothing))?;
        let written = match &place.parent {
            Some(parent) => self.move_text(parent, &place.typing, effects, range, client_id),
            None => self.write(&place.typing, effects, range, client_id),
        };
        if !written {
            // 文件沒變，引擎端也要清空才對得上。
            let _ = with(&self.state, |s| s.link.reset(Instant::now()));
            return Err(nothing);
        }
        Ok(())
    }

    /// 當場把 `effects` 寫進宿主；`reclaim` 是要收進組字區的範圍，見 [`Inner::reclaim`]。
    fn write(
        &self,
        context: &ITfContext,
        effects: Vec<Effect>,
        reclaim: Option<ITfRange>,
        client_id: u32,
    ) -> bool {
        let session = EditSession {
            inner: Sta(Inner {
                service: self.to_object(),
                context: context.clone(),
                effects,
                reclaim,
            }),
        };
        run_now(context, client_id, session, TF_ES_READWRITE)
    }

    /// 文字與組字區在不同文件的宿主（見 [`surrounding::parent`]）：在 `document` 刪掉原文，
    /// 再到 `typing` 組字。組不了就把原文放回去。
    fn move_text(
        &self,
        document: &ITfContext,
        typing: &ITfContext,
        mut effects: Vec<Effect>,
        range: Option<ITfRange>,
        client_id: u32,
    ) -> bool {
        let Some(at) = effects.iter().position(|e| matches!(e, Effect::Reclaim(_))) else {
            return false;
        };
        let Effect::Reclaim(text) = effects.remove(at) else {
            return false;
        };
        let taken = Rc::new(RefCell::new(None));
        let take = TakeSession {
            context: Sta(document.clone()),
            range: Sta(range),
            text: text.clone(),
            taken: Sta(Rc::clone(&taken)),
        };
        if !run_now(document, client_id, take, TF_ES_READWRITE) {
            return false;
        }
        if self.write(typing, effects, None, client_id) {
            return true;
        }
        if let Some(range) = taken.take() {
            let session = PutBackSession {
                range: Sta(range),
                text,
            };
            run_now(document, client_id, session, TF_ES_READWRITE);
        }
        false
    }

    /// 焦點離開（切換視窗、分頁、欄位或輸入法）：把未送出的組字保留在原文件並結束組字、
    /// 重置引擎、關掉候選窗與小膠囊，避免組字跑到別的視窗或消失。
    fn settle_focus_loss(&self) {
        trace("settle_focus_loss");
        self.hide_candidates();
        self.hide_pill();
        let _ = keep_composition_async(self);
        let _ = with(&self.state, |s| {
            s.tap = ShiftTap::default();
            // 引擎重新啟動過時，常常是這裡才發現舊連線斷了；馬上重連，不閃一下警示。
            let now = Instant::now();
            s.link.reset(now);
            s.link.restore(now);
        });
        self.refresh_indicator();
    }

    /// 依目前的模式、Caps Lock 與連線狀態更新工作列指示器（有變才重畫）；斷線時開始定時重連。
    fn refresh_indicator(&self) {
        let Ok((Some(indicator), look, down, thread_mgr)) = with(&self.state, |s| {
            let down = !s.link.is_up();
            (s.indicator.clone(), s.look(), down, s.thread_mgr.clone())
        }) else {
            return;
        };
        indicator.set(look);
        // 背景的程式不必重連：回到前景時會先試一次。
        // SAFETY: 介面指標有效。
        let wanted = down
            && thread_mgr
                .is_some_and(|tm| unsafe { tm.IsThreadFocus() }.is_ok_and(|focus| focus.as_bool()));
        let _ = with(&self.retry_timer, |timer| {
            if !wanted {
                *timer = None;
            } else if timer.is_none() {
                let service = self.to_object();
                *timer =
                    RetryTimer::start(RETRY_TICK, Rc::new(move || service.restore_link())).ok();
            }
        });
    }

    /// 斷線期間定時呼叫：沒有按鍵也把連線接回來，警示才會自己消失。
    fn restore_link(&self) {
        let _ = with(&self.state, |s| s.link.restore(Instant::now()));
        settle_dropped_link(self);
        self.refresh_indicator();
    }

    /// 套用密碼欄位狀態；若剛進入密碼欄位，清掉殘留的組字區與候選窗。
    fn set_password(&self, is_pw: bool) {
        let (entered, changed) = with(&self.state, |s| {
            let was = s.password;
            s.password = is_pw;
            let entered = if is_pw && !was {
                s.tap = ShiftTap::default();
                s.link.reset(Instant::now());
                true
            } else {
                false
            };
            (entered, was != is_pw)
        })
        .unwrap_or((false, false));
        if entered {
            self.hide_candidates();
            let _ = keep_composition_async(self);
        }
        if changed {
            self.sync_standard_compartments();
        }
        self.refresh_indicator();
    }

    /// 更新密碼欄位狀態、宿主是否停用輸入法與工作列指示器。先查 Win32 視窗樣式，再視需要透過唯讀編輯工作階段查 InputScope。
    fn check_password(&self, context: Option<ITfContext>, sync: bool) {
        let disabled = context.as_ref().is_some_and(mode::keyboard_disabled);
        let _ = with(&self.state, |s| s.keyboard_disabled = disabled);
        if password::from_focused_hwnd() {
            self.set_password(true);
            return;
        }
        let Some(context) = context else {
            self.set_password(false);
            return;
        };
        let Ok(client_id) = with(&self.state, |s| s.client_id) else {
            return;
        };
        let session: ITfEditSession = PasswordSession {
            service: Sta(self.to_object()),
            context: Sta(context.clone()),
        }
        .into();
        let flags = if sync {
            TF_CONTEXT_EDIT_CONTEXT_FLAGS(TF_ES_SYNC.0 | TF_ES_READ.0)
        } else {
            TF_ES_READ
        };
        // SAFETY: 唯讀編輯工作階段，用來查詢 GUID_PROP_INPUTSCOPE。
        let requested = unsafe { context.RequestEditSession(client_id, &session, flags) }
            .ok()
            .is_some_and(|hr| hr.is_ok());
        if !requested {
            self.set_password(false);
        }
    }

    fn key_up(&self, context: Option<ITfContext>, vk: u16) {
        if with(&self.state, |s| s.password).unwrap_or(false) {
            let _ = with(&self.state, |s| s.tap = ShiftTap::default());
            return;
        }
        let tapped = with(&self.state, |s| s.tap.key_up(vk)).unwrap_or(false);
        if tapped {
            self.toggle_mode(context);
        } else if vk == VK_CAPITAL.0 {
            // Caps Lock 開著等同英文：清掉未完成注音、關候選窗、更新指示器並浮出小膠囊提示。
            let effects =
                with(&self.state, |s| s.link.mode_changed(Instant::now())).unwrap_or_default();
            settle_dropped_link(self);
            self.refresh_indicator();
            let look = with(&self.state, |s| s.look()).unwrap_or_default();
            self.announce(context, look.text(), effects);
        }
    }

    /// 把目前的中英、全半形與密碼欄位狀態同步到 TSF 標準執行緒 compartment，
    /// 讓 `conhost` 等 CUAS／IMM32 宿主知道輸入法保持開啟並正確轉送按鍵。
    fn sync_standard_compartments(&self) {
        let Ok((Some(tm), client_id, english, fullwidth, password)) = with(&self.state, |s| {
            (
                s.thread_mgr.clone(),
                s.client_id,
                s.english,
                s.fullwidth,
                s.password,
            )
        }) else {
            return;
        };
        mode::sync_standard(&tm, client_id, english, fullwidth, password);
    }

    /// 切換中英模式（單按 Shift、點工作列指示器）：所有程式一起切換，候選窗關掉，
    /// 指示器更新，游標旁浮出小膠囊。密碼欄位內不切換。
    fn toggle_mode(&self, context: Option<ITfContext>) {
        if with(&self.state, |s| s.password).unwrap_or(false) {
            return;
        }
        let Ok((english, effects, compartment, client_id)) = with(&self.state, |s| {
            // 翻轉前先讀一次全域值，避免先前若漏接 OnChange 導致寫回相同狀態。
            let current = s
                .compartment
                .as_ref()
                .map_or(s.english, |slot| mode::read(&slot.compartment));
            s.english = !current;
            let effects = s.link.mode_changed(Instant::now());
            (
                s.english,
                effects,
                s.compartment.as_ref().map(|slot| slot.compartment.clone()),
                s.client_id,
            )
        }) else {
            return;
        };
        if let Some(c) = compartment {
            mode::write(&c, client_id, english);
        }
        self.sync_standard_compartments();
        settle_dropped_link(self);
        self.refresh_indicator();
        let look = with(&self.state, |s| s.look()).unwrap_or_default();
        self.announce(context, look.text(), effects);
    }

    /// 切換全形與半形英數（Shift+Space）：所有程式一起切換，並更新工作列提示文字。
    fn toggle_fullwidth(&self) {
        let Ok((fullwidth, compartment, client_id)) = with(&self.state, |s| {
            if s.password {
                return (s.fullwidth, None, s.client_id);
            }
            let current = s
                .fullwidth_compartment
                .as_ref()
                .map_or(s.fullwidth, |slot| mode::read(&slot.compartment));
            s.fullwidth = !current;
            (
                s.fullwidth,
                s.fullwidth_compartment
                    .as_ref()
                    .map(|slot| slot.compartment.clone()),
                s.client_id,
            )
        }) else {
            return;
        };
        if let Some(c) = compartment {
            mode::write(&c, client_id, fullwidth);
        }
        self.sync_standard_compartments();
        self.refresh_indicator();
    }

    /// 套用 `effects`，再在游標旁浮出 `text` 的小膠囊。游標位置要在編輯工作階段裡才問得到；
    /// 拿不到文件時退而用系統插入點。
    fn announce(&self, context: Option<ITfContext>, text: &'static str, effects: Vec<Effect>) {
        let context = context.or_else(|| self.focused_context());
        let requested = context.and_then(|context| {
            let client_id = with(&self.state, |s| s.client_id).ok()?;
            let session: ITfEditSession = ModeSession {
                inner: Sta(Inner {
                    service: self.to_object(),
                    context: context.clone(),
                    effects,
                    reclaim: None,
                }),
                text,
            }
            .into();
            // SAFETY: 非同步要求，由 TSF 在可以編輯時執行。
            unsafe { context.RequestEditSession(client_id, &session, TF_ES_READWRITE) }
                .ok()
                .filter(|hr| hr.is_ok())
        });
        if requested.is_none() {
            if let Some(anchor) = caret_bounds() {
                self.show_pill(None, text, anchor);
            }
        }
    }

    /// 目前有焦點的文件最上層的情境（點工作列指示器時沒有按鍵帶來的情境）。
    fn focused_context(&self) -> Option<ITfContext> {
        let tm = with(&self.state, |s| s.thread_mgr.clone()).ok()??;
        // SAFETY: 介面指標有效。
        unsafe { tm.GetFocus().ok()?.GetTop().ok() }
    }
}

/// 唯讀編輯工作階段：檢查焦點情境的 InputScope 是否為密碼欄位。
#[implement(ITfEditSession)]
struct PasswordSession {
    service: Sta<ComObject<TextService>>,
    context: Sta<ITfContext>,
}

impl ITfEditSession_Impl for PasswordSession_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        let is_pw = password::from_context(ec, &self.context) || password::from_focused_hwnd();
        self.service.set_password(is_pw);
        Ok(())
    }
}

/// 唯讀編輯工作階段：讀取游標前的文字，放進 `text`。
#[implement(ITfEditSession)]
struct SurroundingSession {
    context: Sta<ITfContext>,
    text: Sta<Rc<RefCell<String>>>,
}

impl ITfEditSession_Impl for SurroundingSession_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        let text = surrounding::read(ec, &self.context);
        with(&self.text, |t| *t = text)
    }
}

/// 要重新轉換的文字與它的範圍，見 [`surrounding::target`]。
type Found = Option<(Target, Option<ITfRange>)>;

/// 唯讀編輯工作階段：讀取要重新轉換的文字，放進 `found`。
#[implement(ITfEditSession)]
struct TargetSession {
    context: Sta<ITfContext>,
    given: Sta<Option<ITfRange>>,
    found: Sta<Rc<RefCell<Found>>>,
}

impl ITfEditSession_Impl for TargetSession_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        let found = surrounding::target(ec, &self.context, self.given.as_ref());
        with(&self.found, |f| *f = found)
    }
}

/// 唯讀編輯工作階段：找出插入點之前的 `text`，把它的範圍放進 `sent`。
#[implement(ITfEditSession)]
struct SentSession {
    context: Sta<ITfContext>,
    text: String,
    sent: Sta<Rc<RefCell<Option<ITfRange>>>>,
}

impl ITfEditSession_Impl for SentSession_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        let range = text_range(ec, &self.context, None, &self.text)?;
        with(&self.sent, |s| *s = Some(range))
    }
}

/// 刪掉 `text`（在 `range`，沒給就是插入點之前），把原處的空範圍放進 `taken`。
/// 那裡已經不是這段文字時失敗，文件不變。
#[implement(ITfEditSession)]
struct TakeSession {
    context: Sta<ITfContext>,
    range: Sta<Option<ITfRange>>,
    text: String,
    taken: Sta<Rc<RefCell<Option<ITfRange>>>>,
}

impl ITfEditSession_Impl for TakeSession_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        let range = text_range(ec, &self.context, self.range.as_ref(), &self.text)?;
        // SAFETY: 在 TSF 給的編輯工作階段 `ec` 之內。
        unsafe { range.SetText(ec, 0, &[])? };
        with(&self.taken, |t| *t = Some(range))
    }
}

/// 把 [`TakeSession`] 刪掉的文字放回原處。
#[implement(ITfEditSession)]
struct PutBackSession {
    range: Sta<ITfRange>,
    text: String,
}

impl ITfEditSession_Impl for PutBackSession_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        // SAFETY: 在 TSF 給的編輯工作階段 `ec` 之內。
        unsafe { self.range.SetText(ec, 0, &wide(&self.text)) }
    }
}

/// 涵蓋 `text` 的範圍：`range`，沒給就是插入點之前。那裡不是這段文字時失敗。
fn text_range(
    ec: u32,
    context: &ITfContext,
    range: Option<&ITfRange>,
    text: &str,
) -> Result<ITfRange> {
    match range {
        Some(range) => surrounding::contains_exactly(ec, range, text).then(|| range.clone()),
        None => surrounding::range_before_caret(ec, context, text),
    }
    .ok_or_else(|| Error::from(E_FAIL))
}

/// 當場執行一個編輯工作階段；宿主不答應或工作階段失敗時回傳 `false`。
fn run_now(
    context: &ITfContext,
    client_id: u32,
    session: impl Into<ITfEditSession>,
    access: TF_CONTEXT_EDIT_CONTEXT_FLAGS,
) -> bool {
    let flags = TF_CONTEXT_EDIT_CONTEXT_FLAGS(TF_ES_SYNC.0 | access.0);
    // SAFETY: 在按鍵或重新轉換的回呼裡可以要求同步的編輯工作階段。
    unsafe { context.RequestEditSession(client_id, &session.into(), flags) }
        .is_ok_and(|hr| hr.is_ok())
}

/// 重新轉換時，文字與組字區各在哪個情境。
struct Place {
    /// 組字區放這裡，之後的按鍵也是。
    typing: ITfContext,
    /// 文字不在 `typing` 時，它在這裡；見 [`surrounding::parent`]。
    parent: Option<ITfContext>,
}

/// 不能重新轉換時，小膠囊上的一句話。
fn why_not(reason: CannotReconvert) -> &'static str {
    match reason {
        CannotReconvert::Nothing => "沒有可以重新轉換的字",
        CannotReconvert::TooLong => "一次最多 40 個字",
        CannotReconvert::NoChinese => "選取的文字裡沒有中文",
        CannotReconvert::MultipleLines => "一次只能選一行",
    }
}

/// 模式切換後：套用引擎的效果（關候選窗），再浮出小膠囊。
#[implement(ITfEditSession)]
struct ModeSession {
    inner: Sta<Inner>,
    text: &'static str,
}

impl ITfEditSession_Impl for ModeSession_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        let inner = &*self.inner;
        if !inner.effects.is_empty() {
            inner.apply(ec)?;
        }
        if let Some(anchor) = inner.anchor(ec).or_else(caret_bounds) {
            inner
                .service
                .show_pill(Some(&inner.context), self.text, anchor);
        }
        Ok(())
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
            reclaim: None,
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

/// 結束宿主裡的組字區，但文字留在文件裡（連線斷掉或焦點離開時用）。沒有組字區就什麼都不做。
/// 先把 `self.composition` 取走再排程，避免延遲執行的工作階段誤殺新欄位的組字區。
fn keep_composition_async(service: &TextService_Impl) -> Result<()> {
    let Some(composition) = with(&service.composition, |c| c.take())? else {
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
            reclaim: None,
        }),
        composition: Sta(composition),
    }
    .into();
    // SAFETY: 非同步要求，由 TSF 在可以編輯時執行。
    unsafe {
        context
            .RequestEditSession(client_id, &session, TF_ES_READWRITE)?
            .ok()
    }
}

/// 結束指定的組字區、保留文字。
#[implement(ITfEditSession)]
struct KeepSession {
    inner: Sta<Inner>,
    composition: Sta<ITfComposition>,
}

impl ITfEditSession_Impl for KeepSession_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        self.inner.keep(ec, &self.composition)
    }
}

struct Inner {
    service: ComObject<TextService>,
    context: ITfContext,
    effects: Vec<Effect>,
    /// [`Effect::Reclaim`] 要收進組字區的範圍；`None` 是插入點之前的文字。
    reclaim: Option<ITfRange>,
}

/// 把引擎回傳的效果寫進宿主文件。
#[implement(ITfEditSession)]
struct EditSession {
    inner: Sta<Inner>,
}

impl ITfEditSession_Impl for EditSession_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        let result = self.inner.apply(ec);
        if let Err(e) = &result {
            trace(&format!("apply {e:?}"));
        }
        result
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
    /// 把 `effects` 寫進宿主文件，並開關候選窗。
    fn apply(&self, ec: u32) -> Result<()> {
        // 快照裡的候選窗狀態；組字區的粗實線要知道候選窗正在改哪一段。
        let candidates = self.effects.iter().rev().find_map(|e| match e {
            Effect::Candidates(c) => Some(c),
            _ => None,
        });
        let mut marks = None;
        let mut reclaimed = None;
        for effect in &self.effects {
            match effect {
                Effect::Commit(text) => self.commit(ec, text)?,
                Effect::Reclaim(text) => reclaimed = self.reclaim(ec, text)?,
                Effect::Preedit(p) => marks = self.show(ec, p, candidates)?,
                Effect::PassThrough
                | Effect::Candidates(_)
                | Effect::HideCandidates
                | Effect::Notice(_) => {}
            }
        }
        let notice = self.effects.iter().find_map(|e| match e {
            Effect::Notice(n) => Some(n),
            _ => None,
        });
        if let Some(notice) = notice {
            self.service.with_window(|w| w.announce_notice(notice));
        }
        match candidates {
            Some(list) => self.show_candidates(ec, list, marks.as_ref(), reclaimed)?,
            // 候選窗關閉、送出、組字區清空：一定關掉。
            None => self.service.hide_candidates(),
        }
        if let Some(notice) = notice {
            self.show_notice(ec, notice, candidates.is_some());
        }
        Ok(())
    }

    /// 在候選窗旁用一句話說明剛才按 Shift+Delete 的結果（D10）。復原時刪除線消失就看得出來，
    /// 只把原本的提示收起來。
    fn show_notice(&self, ec: u32, notice: &Notice, open: bool) {
        let (text, sub) = match notice {
            Notice::Rejected(word) => (format!("不再優先選「{word}」"), Some("移回去再按一次復原")),
            Notice::RejectedHere(word) => {
                (format!("這一句不選「{word}」"), Some("移回去再按一次復原"))
            }
            Notice::Removed(word) => (format!("已刪除你加的詞「{word}」"), None),
            Notice::Restored(_) => return self.service.hide_notice(),
        };
        let Some(composition) = self.anchor(ec).or_else(caret_bounds) else {
            return;
        };
        let mut window = None;
        self.service.with_window(|w| window = w.bounds());
        // 宿主自己畫候選時，我們的提示也不該蓋上去。
        if open && window.is_none() {
            return;
        }
        let window = window.unwrap_or(composition);
        self.service.with_pill(Some(&self.context), |pill| {
            pill.show_notice(&text, sub, window, composition)
        });
    }

    /// 小膠囊要靠著的位置：有組字區時是整個組字區（膠囊放在它右邊、不遮字），
    /// 沒有時是插入點。宿主說不出位置時回傳 `None`。
    fn anchor(&self, ec: u32) -> Option<Bounds> {
        let composition = with(&self.service.composition, |c| c.clone()).ok()?;
        // SAFETY: 在編輯工作階段 `ec` 之內；選取範圍用完後釋放。
        unsafe {
            let view = self.context.GetActiveView().ok()?;
            let range = match composition {
                Some(c) => c.GetRange().ok()?,
                None => {
                    let mut selection = [TF_SELECTION::default()];
                    let mut fetched = 0;
                    self.context
                        .GetSelection(ec, TF_DEFAULT_SELECTION, &mut selection, &mut fetched)
                        .ok()?;
                    let [first] = selection;
                    let range = ManuallyDrop::into_inner(first.range);
                    if fetched == 0 {
                        return None;
                    }
                    range?
                }
            };
            let mut rect = RECT::default();
            let mut clipped = BOOL(0);
            view.GetTextExt(ec, &range, &mut rect, &mut clipped).ok()?;
            (rect.bottom > rect.top).then(|| bounds(rect))
        }
    }

    /// 記下剛開始的組字區。
    fn started(&self, composition: ITfComposition) -> Result<()> {
        self.service
            .composing_window
            .set(crate::owner::window_of(Some(&self.context)));
        with(&self.service.composition, |c| *c = Some(composition))
    }

    fn take_composition(&self) -> Result<Option<ITfComposition>> {
        with(&self.service.composition, |c| c.take())
    }

    /// 結束指定的組字區：文字留在文件裡、拿掉底線，插入點放在尾端。
    fn keep(&self, ec: u32, composition: &ITfComposition) -> Result<()> {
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

    /// 把候選窗或符號表放在組字區下方，第一個候選的字對齊游標所在段（D6）；
    /// 空組字區打開符號表時對齊游標插入點。
    fn show_candidates(
        &self,
        ec: u32,
        list: &CandidateList,
        marks: Option<&Marks>,
        fallback: Option<Bounds>,
    ) -> Result<()> {
        let composition = with(&self.service.composition, |c| c.clone())?;
        // SAFETY: 在編輯工作階段 `ec` 之內。
        let place = unsafe {
            if let Some(composition) = composition {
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
                        .and_then(|m| m.anchor.as_ref())
                        .and_then(|r| sub_range(ec, &range, r).ok())
                    {
                        let _ = view.GetTextExt(ec, &sub, &mut anchor, &mut clipped);
                    } else if marks.is_some_and(|m| m.anchor.is_none()) {
                        // 符號表沒有要取代的詞，對齊目前游標插入點；拿不到時退回組字區尾端。
                        let mut selection = [TF_SELECTION::default()];
                        let mut fetched = 0;
                        let caret = self
                            .context
                            .GetSelection(ec, TF_DEFAULT_SELECTION, &mut selection, &mut fetched)
                            .ok()
                            .filter(|_| fetched > 0)
                            .and_then(|_| {
                                let [first] = selection;
                                let sel_range = ManuallyDrop::into_inner(first.range)?;
                                let mut r = RECT::default();
                                view.GetTextExt(ec, &sel_range, &mut r, &mut clipped).ok()?;
                                (r.bottom > r.top).then_some(r.left)
                            });
                        anchor.left = caret.unwrap_or(whole.right);
                    }
                    Some((anchor.left, bounds(whole)))
                } else {
                    fallback.or_else(caret_bounds).map(|b| (b.left, b))
                }
            } else {
                self.anchor(ec)
                    .or(fallback)
                    .or_else(caret_bounds)
                    .map(|b| (b.left, b))
            }
        };
        // 先透過 TSF ITfUIElementMgr 回報候選清單；若宿主選擇自繪候選（bShow = FALSE），
        // 隱藏並不再顯示內建候選窗，但仍送出 UIA 通知給螢幕報讀器。
        let thread_mgr = with(&self.service.state, |s| s.thread_mgr.clone())
            .ok()
            .flatten();
        // SAFETY: `self.context` 在編輯工作階段內有效。
        let doc_mgr = unsafe { self.context.GetDocumentMgr().ok() };
        let show_builtin = with(&self.service.ui_element, |ui| {
            ui.update(thread_mgr.as_ref(), doc_mgr, list)
        })
        .unwrap_or(true);

        if !show_builtin {
            self.service
                .with_window_for(&self.context, |window| window.announce_only(list));
            return Ok(());
        }

        let Some((focus_left, composition)) = place else {
            self.service.hide_candidates();
            return Ok(());
        };
        // 候選窗畫不出來不能讓按鍵失敗：選字照常，只是看不到。
        self.service.with_window_for(&self.context, |window| {
            let _ = window.show(list, focus_left, composition);
            window.announce_candidate(list);
        });
        Ok(())
    }

    /// 把 `text`（在 `self.reclaim`，沒給就是插入點之前）收進組字區。宿主不讓既有的文字變成
    /// 組字區時，刪掉它、在原處開始新的組字區；還是不行就把
    /// 原文放回去。回傳改寫前這段文字的螢幕位置，讓非同步排版的宿主
    /// 在同一個編輯工作階段裡仍能定位候選窗。
    fn reclaim(&self, ec: u32, text: &str) -> Result<Option<Bounds>> {
        trace(&format!("reclaim range={}", self.reclaim.is_some()));
        let range = text_range(ec, &self.context, self.reclaim.as_ref(), text)
            .inspect_err(|e| trace(&format!("text_range {e:?}")))?;
        // SAFETY: 在 TSF 給的編輯工作階段 `ec` 之內。
        let before = unsafe {
            let mut rect = RECT::default();
            let mut clipped = BOOL(0);
            self.context
                .GetActiveView()
                .ok()
                .and_then(|v| v.GetTextExt(ec, &range, &mut rect, &mut clipped).ok())
                .filter(|_| rect.bottom > rect.top)
                .map(|_| bounds(rect))
        }
        .or_else(|| self.anchor(ec));
        // SAFETY: 在 TSF 給的編輯工作階段 `ec` 之內。
        unsafe {
            let sink: ITfCompositionSink = self.service.to_interface();
            let start = || {
                self.context
                    .cast::<ITfContextComposition>()
                    .and_then(|c| c.StartComposition(ec, &range, &sink))
            };
            let composition = match start() {
                Ok(composition) => composition,
                Err(e) => {
                    trace(&format!("StartComposition {e:?}"));
                    range
                        .SetText(ec, 0, &[])
                        .inspect_err(|e| trace(&format!("SetText {e:?}")))?;
                    match self.place_caret(ec, &range, None).and_then(|()| start()) {
                        Ok(composition) => composition,
                        Err(e) => {
                            trace(&format!("second StartComposition {e:?}"));
                            range.SetText(ec, 0, &wide(text))?;
                            return Err(e);
                        }
                    }
                }
            };
            self.started(composition)?;
        }
        Ok(before)
    }

    /// 送出文字：有組字區就把它換成這段文字並結束組字，否則直接插入游標處。
    fn commit(&self, ec: u32, text: &str) -> Result<()> {
        // 快速片語可以有好幾行；Windows 的文字欄位要 CRLF 才會換行。
        let text = &text.replace('\n', "\r\n");
        self.service
            .with_window(CandidateWindow::clear_preedit_a11y);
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
                self.service
                    .with_window(CandidateWindow::clear_preedit_a11y);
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
                    self.started(c.clone())?;
                    c
                }
            };
            let range = composition.GetRange()?;
            range.SetText(ec, 0, &wide(&text))?;
            let marks = present::marks(preedit, candidates);
            // 有些宿主不支援文件屬性；底線失敗不影響打字。
            let _ = self.mark(ec, &range, Some(&marks));
            self.place_caret(ec, &range, Some(caret))?;
            // 有螢幕報讀器監聽時，透過候選窗的 UIA provider 播報組字區變化。
            if windows::Win32::UI::Accessibility::UiaClientsAreListening().as_bool() {
                self.service
                    .with_window_for(&self.context, |window| window.announce_preedit(preedit));
            }
            Ok(Some(marks))
        }
    }

    /// 把宿主的插入點放在 `range` 開頭往後 `offset` 個 UTF-16 單位處；`None` 表示放在尾端。
    fn place_caret(&self, ec: u32, range: &ITfRange, offset: Option<usize>) -> Result<()> {
        // SAFETY: 在編輯工作階段 `ec` 之內。
        unsafe {
            let caret = range.Clone()?;
            if let Some(offset) = offset {
                caret.Collapse(ec, TF_ANCHOR_START)?;
                let mut moved = 0;
                caret.ShiftEnd(ec, offset as i32, &mut moved, std::ptr::null())?;
            }
            caret.Collapse(ec, TF_ANCHOR_END)?;
            self.select(ec, caret)
        }
    }

    /// 把宿主的選取範圍設成 `range`；空的範圍就是插入點。
    fn select(&self, ec: u32, range: ITfRange) -> Result<()> {
        let selection = TF_SELECTION {
            range: ManuallyDrop::new(Some(range)),
            style: TF_SELECTIONSTYLE {
                ase: TF_AE_NONE,
                fInterimChar: FALSE,
            },
        };
        // SAFETY: 在編輯工作階段 `ec` 之內；選取範圍用完後釋放。
        let result = unsafe {
            self.context
                .SetSelection(ec, std::slice::from_ref(&selection))
        };
        drop(ManuallyDrop::into_inner(selection.range));
        result
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::GENERIC_ALL;
    use windows::Win32::System::StationsAndDesktops::{
        CreateDesktopW, DESKTOP_CONTROL_FLAGS, SetThreadDesktop,
    };
    use windows_core::w;

    use super::*;

    #[test]
    fn a_held_ctrl_is_not_released_for_the_user() {
        let a = [(VK_A, true), (VK_A, false)];
        assert_eq!(select_all_keys(true), a);
        assert_eq!(
            select_all_keys(false),
            [(VK_CONTROL, true), a[0], a[1], (VK_CONTROL, false)]
        );
    }

    #[test]
    fn no_keys_are_sent_from_a_desktop_nobody_sees() {
        let receives = std::thread::spawn(|| {
            // SAFETY: 這條執行緒還沒有任何視窗；桌面在程序結束前都開著。
            unsafe {
                let desktop = CreateDesktopW(
                    w!("typin-no-input"),
                    None,
                    None,
                    DESKTOP_CONTROL_FLAGS(0),
                    GENERIC_ALL.0,
                    None,
                )
                .unwrap();
                SetThreadDesktop(desktop).unwrap();
            }
            receives_input()
        });
        assert!(!receives.join().unwrap());
    }
}
