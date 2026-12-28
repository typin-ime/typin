//! 重新轉換選取的文字：真的文字服務接上真的引擎，宿主是這個測試自己開的。一個是支援 TSF 的
//! 文件，文字直接變成組字區；一個是不支援的傳統 `EDIT`，要先刪掉原文、再到暫時文件裡組字。
//!
//! 視窗開在另一個看不見的桌面，文字服務直接建立、不必安裝，所以不會碰到使用者的畫面、
//! 鍵盤與輸入法。安裝後在真的程式裡打字由 `ime-smoke` 測。
#![cfg(windows)]

mod support;

use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::path::PathBuf;
use std::rc::Rc;
use std::thread;
use std::time::{Duration, Instant};

use ime_core::{DictBuilder, Syllable, Variant};
use ime_tsf::candidate::CLASS;
use ime_tsf::{CLSID, DllGetClassObject, mode};
use windows::Win32::Foundation::{E_FAIL, E_NOTIMPL, GENERIC_ALL, HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IClassFactory,
};
use windows::Win32::System::StationsAndDesktops::{
    CreateDesktopW, DESKTOP_CONTROL_FLAGS, SetThreadDesktop,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, SetKeyboardState, VIRTUAL_KEY, VK_2, VK_A, VK_BACK, VK_CONTROL, VK_DOWN,
    VK_ESCAPE, VK_RETURN, VK_S, VK_SHIFT, VK_SPACE,
};
use windows::Win32::UI::TextServices::{
    CLSID_TF_ThreadMgr, GUID_COMPARTMENT_EMPTYCONTEXT, GUID_COMPARTMENT_KEYBOARD_DISABLED,
    GUID_COMPARTMENT_TRANSITORYEXTENSION_PARENT, IEnumTfDocumentMgrs, IEnumTfFunctionProviders,
    ITfCompartmentMgr, ITfContext, ITfDocumentMgr, ITfEditSession, ITfEditSession_Impl,
    ITfFnReconversion, ITfFunctionProvider, ITfKeyEventSink, ITfKeystrokeMgr, ITfKeystrokeMgr_Impl,
    ITfRange, ITfSource, ITfSource_Impl, ITfTextInputProcessorEx, ITfThreadMgr, ITfThreadMgr_Impl,
    ITfThreadMgrEventSink, TF_ANCHOR_END, TF_CONTEXT_EDIT_CONTEXT_FLAGS, TF_DEFAULT_SELECTION,
    TF_ES_READWRITE, TF_ES_SYNC, TF_PRESERVEDKEY, TF_SELECTION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, FindWindowW, GW_OWNER, GetWindow,
    GetWindowTextW, MSG, PM_REMOVE, PeekMessageW, SendMessageW, TranslateMessage, WINDOW_EX_STYLE,
    WM_KEYDOWN, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};
use windows_core::{BOOL, BSTR, GUID, IUnknown, Interface, PCWSTR, Ref, Result, implement, w};

use support::{Engine, unique};

const EM_SETSEL: u32 = 0xB1;

fn test_dict() -> PathBuf {
    let mut b = DictBuilder::new();
    for (word, reading, score) in [
        ("你", "ㄋㄧˇ", -2.5),
        ("是", "ㄕˋ", -1.5),
        ("市", "ㄕˋ", -3.5),
        ("場", "ㄔㄤˇ", -3.0),
    ] {
        let syllable: Syllable = reading.parse().unwrap();
        b.add_phrase(word, &[syllable], score, Variant::Primary);
    }
    let path = std::env::temp_dir().join(format!("{}.dict", unique("hosts-dict")));
    std::fs::write(&path, b.build()).unwrap();
    path
}

thread_local! {
    /// 宿主收到的按鍵：哪個鍵、有沒有按著 Ctrl。
    static KEYS_SEEN: RefCell<Vec<(u16, bool)>> = const { RefCell::new(Vec::new()) };
}

fn window_text(window: HWND) -> String {
    let mut buf = [0u16; 128];
    // SAFETY: 緩衝區有效。
    let len = unsafe { GetWindowTextW(window, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..len])
}

/// 讓 TSF 與控制項處理完排隊的訊息。
fn settle() {
    let until = Instant::now() + Duration::from_millis(30);
    let mut msg = MSG::default();
    while Instant::now() < until {
        // SAFETY: `msg` 可寫；只處理這條執行緒的訊息。
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_KEYDOWN {
                    let ctrl = GetKeyState(VK_CONTROL.0.into()) < 0;
                    KEYS_SEEN.with_borrow_mut(|keys| keys.push((msg.wParam.0 as u16, ctrl)));
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        thread::sleep(Duration::from_millis(5));
    }
}

struct Sta<T>(T);
// SAFETY: 只在建立它的那條執行緒上使用；`implement` 要求 COM 物件是 `Send + Sync`。
unsafe impl<T> Send for Sta<T> {}
// SAFETY: 同上。
unsafe impl<T> Sync for Sta<T> {}

/// 給文字服務用的執行緒管理員：TSF 只讓安裝好的輸入法接收按鍵，所以按鍵由測試直接交給它。
/// 所有程式共用的中英模式也不給，測試才不受使用者目前的模式影響、也不會改到它。
/// 焦點、文件與通知都是真的。
#[implement(ITfThreadMgr, ITfKeystrokeMgr, ITfSource)]
struct Uninstalled(Sta<ITfThreadMgr>);

#[rustfmt::skip]
impl ITfThreadMgr_Impl for Uninstalled_Impl {
    fn EnumDocumentMgrs(&self) -> Result<IEnumTfDocumentMgrs> {
        // SAFETY: 介面指標有效。
        unsafe { self.0.0.EnumDocumentMgrs() }
    }
    fn GetFocus(&self) -> Result<ITfDocumentMgr> {
        focused_document(&self.0.0)
    }
    fn Activate(&self) -> Result<u32> { Err(E_NOTIMPL.into()) }
    fn Deactivate(&self) -> Result<()> { Err(E_NOTIMPL.into()) }
    fn CreateDocumentMgr(&self) -> Result<ITfDocumentMgr> { Err(E_NOTIMPL.into()) }
    fn SetFocus(&self, _: Ref<ITfDocumentMgr>) -> Result<()> { Err(E_NOTIMPL.into()) }
    fn AssociateFocus(&self, _: HWND, _: Ref<ITfDocumentMgr>) -> Result<ITfDocumentMgr> { Err(E_NOTIMPL.into()) }
    fn IsThreadFocus(&self) -> Result<BOOL> { Err(E_NOTIMPL.into()) }
    fn GetFunctionProvider(&self, _: *const GUID) -> Result<ITfFunctionProvider> { Err(E_NOTIMPL.into()) }
    fn EnumFunctionProviders(&self) -> Result<IEnumTfFunctionProviders> { Err(E_NOTIMPL.into()) }
    fn GetGlobalCompartment(&self) -> Result<ITfCompartmentMgr> { Err(E_NOTIMPL.into()) }
}

#[rustfmt::skip]
impl ITfKeystrokeMgr_Impl for Uninstalled_Impl {
    fn AdviseKeyEventSink(&self, _: u32, _: Ref<ITfKeyEventSink>, _: BOOL) -> Result<()> { Ok(()) }
    fn UnadviseKeyEventSink(&self, _: u32) -> Result<()> { Ok(()) }
    fn GetForeground(&self) -> Result<GUID> { Err(E_NOTIMPL.into()) }
    fn TestKeyDown(&self, _: WPARAM, _: LPARAM) -> Result<BOOL> { Err(E_NOTIMPL.into()) }
    fn TestKeyUp(&self, _: WPARAM, _: LPARAM) -> Result<BOOL> { Err(E_NOTIMPL.into()) }
    fn KeyDown(&self, _: WPARAM, _: LPARAM) -> Result<BOOL> { Err(E_NOTIMPL.into()) }
    fn KeyUp(&self, _: WPARAM, _: LPARAM) -> Result<BOOL> { Err(E_NOTIMPL.into()) }
    fn GetPreservedKey(&self, _: Ref<ITfContext>, _: *const TF_PRESERVEDKEY) -> Result<GUID> { Err(E_NOTIMPL.into()) }
    fn IsPreservedKey(&self, _: *const GUID, _: *const TF_PRESERVEDKEY) -> Result<BOOL> { Err(E_NOTIMPL.into()) }
    fn PreserveKey(&self, _: u32, _: *const GUID, _: *const TF_PRESERVEDKEY, _: &PCWSTR, _: u32) -> Result<()> { Err(E_NOTIMPL.into()) }
    fn UnpreserveKey(&self, _: *const GUID, _: *const TF_PRESERVEDKEY) -> Result<()> { Err(E_NOTIMPL.into()) }
    fn SetPreservedKeyDescription(&self, _: *const GUID, _: &PCWSTR, _: u32) -> Result<()> { Err(E_NOTIMPL.into()) }
    fn GetPreservedKeyDescription(&self, _: *const GUID) -> Result<BSTR> { Err(E_NOTIMPL.into()) }
    fn SimulatePreservedKey(&self, _: Ref<ITfContext>, _: *const GUID) -> Result<BOOL> { Err(E_NOTIMPL.into()) }
}

impl ITfSource_Impl for Uninstalled_Impl {
    fn AdviseSink(&self, riid: *const GUID, sink: Ref<IUnknown>) -> Result<u32> {
        let source: ITfSource = self.0.0.cast()?;
        // SAFETY: 參數原封不動轉給真的管理員。
        unsafe { source.AdviseSink(riid, sink.ok()?) }
    }

    fn UnadviseSink(&self, cookie: u32) -> Result<()> {
        let source: ITfSource = self.0.0.cast()?;
        // SAFETY: cookie 來自上面的 AdviseSink。
        unsafe { source.UnadviseSink(cookie) }
    }
}

/// 這條執行緒上有焦點的文件。看不見的桌面永遠不在前景，不支援 TSF 的控制項因此拿不到焦點，
/// 要自己找出它按鍵用的那份暫時文件。
fn focused_document(thread_mgr: &ITfThreadMgr) -> Result<ITfDocumentMgr> {
    // SAFETY: 介面指標有效。
    unsafe {
        if let Ok(document) = thread_mgr.GetFocus() {
            return Ok(document);
        }
        let documents = thread_mgr.EnumDocumentMgrs()?;
        loop {
            let mut next = [None];
            let mut n = 0;
            documents.Next(&mut next, &mut n)?;
            let [document] = next;
            let document = document.ok_or(E_FAIL)?;
            let parent = document
                .cast::<ITfCompartmentMgr>()?
                .GetCompartment(&GUID_COMPARTMENT_TRANSITORYEXTENSION_PARENT)?
                .GetValue();
            if parent.is_ok_and(|v| !v.is_empty()) {
                return Ok(document);
            }
        }
    }
}

type Work = Box<dyn FnOnce(u32) -> Result<()>>;

/// 在編輯工作階段裡做一件事。
#[implement(ITfEditSession)]
struct Session(Sta<RefCell<Option<Work>>>);

impl ITfEditSession_Impl for Session_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        let work = self.0.0.borrow_mut().take();
        work.map_or(Ok(()), |work| work(ec))
    }
}

fn select(ec: u32, context: &ITfContext, range: ITfRange) -> Result<()> {
    let selection = TF_SELECTION {
        range: ManuallyDrop::new(Some(range)),
        style: Default::default(),
    };
    // SAFETY: 在編輯工作階段 `ec` 之內；選取範圍用完後釋放。
    let result = unsafe { context.SetSelection(ec, std::slice::from_ref(&selection)) };
    drop(ManuallyDrop::into_inner(selection.range));
    result
}

/// 一份有焦點的文件，與在它上面啟用的文字服務。
struct Host {
    /// 不支援 TSF 的宿主才有自己的視窗。
    window: Option<HWND>,
    client_id: u32,
    thread_mgr: ITfThreadMgr,
    service: ITfTextInputProcessorEx,
}

impl Host {
    /// 支援 TSF 的宿主：文字就在按鍵用的那份文件裡。用 TSF 內建的文字儲存，不必有視窗。
    fn native(text: &str) -> Self {
        let host = Self::activate(None, |thread_mgr, client_id| {
            // SAFETY: 介面指標有效。
            unsafe {
                let document = thread_mgr.CreateDocumentMgr().unwrap();
                let mut context = None;
                let mut cookie = 0;
                document
                    .CreateContext(client_id, 0, None, &mut context, &mut cookie)
                    .unwrap();
                document.Push(context.as_ref()).unwrap();
                thread_mgr.SetFocus(&document).unwrap();
            }
        });
        let text: Vec<u16> = text.encode_utf16().collect();
        let context = host.context();
        // SAFETY: 在編輯工作階段 `ec` 之內。
        host.edit(move |ec| unsafe { context.GetStart(ec)?.SetText(ec, 0, &text) });
        host
    }

    /// 不支援 TSF 的宿主：傳統的 `EDIT`。
    fn classic(text: &str) -> Self {
        let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
        // SAFETY: 字串以 NUL 結尾。
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                PCWSTR(text.as_ptr()),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                0,
                0,
                500,
                200,
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        Self::activate(Some(window), |_, _| {
            // SAFETY: 這條執行緒自己的視窗。
            unsafe { SetFocus(Some(window)) }.unwrap();
        })
    }

    fn activate(window: Option<HWND>, focus: impl FnOnce(&ITfThreadMgr, u32)) -> Self {
        // SAFETY: 介面指標都來自成功的呼叫。
        unsafe {
            let thread_mgr: ITfThreadMgr =
                CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER).unwrap();
            let client_id = thread_mgr.Activate().unwrap();
            focus(&thread_mgr, client_id);
            settle();

            let mut factory: *mut c_void = std::ptr::null_mut();
            DllGetClassObject(&CLSID, &IClassFactory::IID, &mut factory).unwrap();
            let factory = IClassFactory::from_raw(factory);
            let service: ITfTextInputProcessorEx = factory.CreateInstance(None).unwrap();
            let uninstalled: ITfThreadMgr = Uninstalled(Sta(thread_mgr.clone())).into();
            service.ActivateEx(&uninstalled, client_id, 0).unwrap();
            settle();
            Self {
                window,
                client_id,
                thread_mgr,
                service,
            }
        }
    }

    /// 按鍵用的情境。
    fn context(&self) -> ITfContext {
        // SAFETY: 介面指標有效。
        unsafe {
            focused_document(&self.thread_mgr)
                .unwrap()
                .GetTop()
                .unwrap()
        }
    }

    /// 在按鍵用的文件裡做 `work`。
    fn edit<T: 'static>(&self, work: impl FnOnce(u32) -> Result<T> + 'static) -> T {
        let result = Rc::new(RefCell::new(None));
        let slot = Rc::clone(&result);
        let work: Work = Box::new(move |ec| {
            *slot.borrow_mut() = Some(work(ec)?);
            Ok(())
        });
        let session: ITfEditSession = Session(Sta(RefCell::new(Some(work)))).into();
        let flags = TF_CONTEXT_EDIT_CONTEXT_FLAGS(TF_ES_SYNC.0 | TF_ES_READWRITE.0);
        // SAFETY: 介面指標有效。
        unsafe {
            self.context()
                .RequestEditSession(self.client_id, &session, flags)
                .unwrap()
                .unwrap();
        }
        result.take().unwrap()
    }

    /// 按鍵用的那份文件的內容，包含組字區。
    fn typing(&self) -> String {
        let context = self.context();
        self.edit(move |ec| {
            let mut buf = [0u16; 128];
            let mut len = 0;
            // SAFETY: 在編輯工作階段 `ec` 之內；緩衝區有效。
            unsafe {
                let range = context.GetStart(ec)?;
                range.ShiftEndToRange(ec, &context.GetEnd(ec)?, TF_ANCHOR_END)?;
                range.GetText(ec, 0, &mut buf, &mut len)?;
            }
            Ok(String::from_utf16_lossy(&buf[..len as usize]))
        })
    }

    /// 不支援的宿主送出 `word` 之後，字剛好在其中一邊。目前的鍵盤是中文時，Windows 馬上把字
    /// 送進欄位，欄位變成 `field`；是英文時，看不見的桌面上不會送，字留在暫時文件裡。
    fn assert_sent(&self, word: &str, field: &str) {
        let rest = field.replacen(word, "", 1);
        let (typing, text) = (self.typing(), self.text());
        assert!(
            (typing.is_empty() && text == field) || (typing == word && text == rest),
            "暫時文件「{typing}」，欄位「{text}」"
        );
    }

    /// 使用者看到的文字欄位內容。
    fn text(&self) -> String {
        let Some(window) = self.window else {
            return self.typing();
        };
        window_text(window)
    }

    /// 選取第 `start` 到 `end` 個字。
    fn select(&self, start: i32, end: i32) {
        if let Some(window) = self.window {
            let (start, end) = (WPARAM(start as usize), LPARAM(end as isize));
            // SAFETY: 只移動這個欄位的選取範圍。
            unsafe { SendMessageW(window, EM_SETSEL, Some(start), Some(end)) };
        } else {
            let context = self.context();
            self.edit(move |ec| {
                let mut moved = 0;
                // SAFETY: 在編輯工作階段 `ec` 之內。
                let range = unsafe {
                    let range = context.GetStart(ec)?;
                    range.ShiftEnd(ec, end, &mut moved, std::ptr::null())?;
                    range.ShiftStart(ec, start, &mut moved, std::ptr::null())?;
                    range
                };
                select(ec, &context, range)
            });
        }
        settle();
    }

    /// 等同在 Windows 的重新轉換快捷鍵之後，TSF 對文字服務做的事：交給它目前選取的範圍。
    fn reconvert(&self) {
        let context = self.context();
        let selected = self.edit(move |ec| {
            let mut selection = [TF_SELECTION::default()];
            let mut n = 0;
            // SAFETY: 在編輯工作階段 `ec` 之內。
            unsafe { context.GetSelection(ec, TF_DEFAULT_SELECTION, &mut selection, &mut n)? };
            let [selection] = selection;
            Ok(ManuallyDrop::into_inner(selection.range))
        });
        let function: ITfFnReconversion = self.service.cast().unwrap();
        // SAFETY: 介面指標有效。
        unsafe { function.Reconvert(selected.as_ref()).unwrap() };
        settle();
    }

    /// 把焦點移到 `document`，`None` 是離開。看不見的桌面不會有焦點通知，由這裡直接告訴文字服務。
    fn focus(&self, document: Option<&ITfDocumentMgr>) {
        let sink: ITfThreadMgrEventSink = self.service.cast().unwrap();
        // SAFETY: 介面指標有效。
        unsafe {
            if let Some(document) = document {
                self.thread_mgr.SetFocus(document).unwrap();
            }
            sink.OnSetFocus(document, None).unwrap();
        }
        settle();
    }

    /// 按一個鍵；回傳輸入法有沒有接手。
    fn press(&self, key: VIRTUAL_KEY) -> bool {
        self.press_with(&[0; 256], key)
    }

    fn press_ctrl(&self, key: VIRTUAL_KEY) -> bool {
        let mut state = [0; 256];
        state[usize::from(VK_CONTROL.0)] = 0x80;
        self.press_with(&state, key)
    }

    /// 打大千鍵位上的字母與數字。
    fn type_keys(&self, keys: &str) {
        for c in keys.to_ascii_uppercase().bytes() {
            assert!(self.press(VIRTUAL_KEY(c.into())));
        }
    }

    fn press_with(&self, state: &[u8; 256], key: VIRTUAL_KEY) -> bool {
        let context = self.context();
        let keys: ITfKeyEventSink = self.service.cast().unwrap();
        // SAFETY: 鍵盤狀態只影響這條執行緒，清空才不受使用者正按著的鍵影響。
        let eaten = unsafe {
            SetKeyboardState(state).unwrap();
            let key = WPARAM(key.0.into());
            keys.OnTestKeyDown(&context, key, LPARAM(0))
                .unwrap()
                .as_bool()
                && keys.OnKeyDown(&context, key, LPARAM(0)).unwrap().as_bool()
        };
        settle();
        eaten
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        // SAFETY: 都是這條執行緒自己建立的。
        unsafe {
            let _ = self.service.Deactivate();
            if let Some(window) = self.window {
                let _ = DestroyWindow(window);
            }
        }
    }
}

/// 在看不見的桌面上做 `f`。
fn on_hidden_desktop(f: fn()) {
    let done = thread::spawn(move || {
        // SAFETY: 這條執行緒還沒有任何視窗；桌面在程序結束前都開著。
        unsafe {
            let desktop = CreateDesktopW(
                w!("typin-host-tests"),
                None,
                None,
                DESKTOP_CONTROL_FLAGS(0),
                GENERIC_ALL.0,
                None,
            )
            .unwrap();
            SetThreadDesktop(desktop).unwrap();
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).unwrap();
        }
        f();
    })
    .join();
    if let Err(panic) = done {
        std::panic::resume_unwind(panic);
    }
}

/// 管線名稱一個程序只能設一次，所以所有宿主共用一個引擎、放在同一個測試裡。
#[test]
fn the_composition_works_in_both_kinds_of_hosts() {
    let dict = test_dict();
    let engine = Engine::start(&dict);
    ime_protocol::client::use_pipe_for_tests(engine.pipe.clone());
    on_hidden_desktop(rewrites_in_place);
    on_hidden_desktop(sends_the_composition_before_selecting_all);
    on_hidden_desktop(sends_the_composition_before_selecting_all_in_a_classic_field);
    on_hidden_desktop(stays_out_of_disabled_documents);
    on_hidden_desktop(the_typed_window_owns_the_candidates);
    on_hidden_desktop(moves_the_text_into_the_composition);
    on_hidden_desktop(keeps_composing_while_the_focus_moves_within_a_field);
    drop(engine);
    let _ = std::fs::remove_file(dict);
}

/// 支援的宿主：選取的字就地變成組字區。
fn rewrites_in_place() {
    let host = Host::native("他說你是場的ok");
    host.select(3, 4);
    host.reconvert();
    assert_eq!(host.text(), "他說你是場的ok");
    // 只有一個詞，候選窗已經開著：第二個候選。
    assert!(host.press(VK_2));
    assert_eq!(host.text(), "他說你市場的ok");
    assert!(host.press(VK_RETURN));
    assert_eq!(host.text(), "他說你市場的ok");
    assert!(!host.press(VK_RETURN), "組字區應該已經結束");

    // Esc 原封不動。
    host.select(3, 5);
    host.reconvert();
    while host.press(VK_ESCAPE) {}
    assert_eq!(host.text(), "他說你市場的ok");

    // 沒有中文的選取不能轉。
    host.select(6, 8);
    host.reconvert();
    assert!(!host.press(VK_ESCAPE), "不該開始組字");
    assert_eq!(host.text(), "他說你市場的ok");
}

/// 不支援的宿主：從欄位刪掉選取的字，在按鍵用的暫時文件裡組字。暫時文件的內容由 Windows
/// 轉成訊息送進欄位，和平常打字一樣；看不見的桌面上不一定會送，這一段由 `ime-smoke` 測。
fn moves_the_text_into_the_composition() {
    let host = Host::classic("他說你是場的ok");
    host.select(3, 4);
    host.reconvert();
    assert_eq!(host.text(), "他說你場的ok");
    assert_eq!(host.typing(), "是");
    assert!(host.press(VK_2));
    assert_eq!(host.typing(), "市");
    assert!(host.press(VK_RETURN));
    host.assert_sent("市", "他說你市場的ok");
    assert!(!host.press(VK_RETURN), "組字區應該已經結束");
    drop(host);

    let host = Host::classic("他說你是場的ok");
    host.select(3, 4);
    host.reconvert();
    while host.press(VK_ESCAPE) {}
    host.assert_sent("是", "他說你是場的ok");
    drop(host);

    let host = Host::classic("他說你是場的ok");
    host.select(6, 8);
    host.reconvert();
    assert!(!host.press(VK_ESCAPE), "不該開始組字");
    assert_eq!(host.text(), "他說你是場的ok");
}

/// 不支援的宿主：按 Win+/ 時，Windows 先把焦點移到欄位真正的文件，要求轉換之後才移回按鍵用的
/// 那一份。組字要開在後者，而且焦點移回來時不能結束；真的離開欄位才結束。
fn keeps_composing_while_the_focus_moves_within_a_field() {
    let host = Host::classic("你是");
    host.select(0, 2);
    let typing = focused_document(&host.thread_mgr).unwrap();
    // SAFETY: 暫時文件的這個 compartment 裡一定是父文件的介面指標。
    let parent: ITfDocumentMgr = unsafe {
        let compartments: ITfCompartmentMgr = typing.cast().unwrap();
        let value = compartments
            .GetCompartment(&GUID_COMPARTMENT_TRANSITORYEXTENSION_PARENT)
            .and_then(|c| c.GetValue())
            .unwrap();
        let document = &value.Anonymous.Anonymous.Anonymous.punkVal;
        document.as_ref().unwrap().cast().unwrap()
    };
    host.focus(Some(&parent));
    let function: ITfFnReconversion = host.service.cast().unwrap();
    // SAFETY: 介面指標有效；沒給範圍時看目前的選取。
    unsafe { function.Reconvert(None).unwrap() };
    host.focus(Some(&typing));
    assert_eq!((host.typing(), host.text()), ("你是".into(), "".into()));
    assert!(host.press(VK_DOWN), "應該還在組字");

    host.focus(None);
    assert!(!host.press(VK_ESCAPE), "離開欄位後應該已經結束組字");
    drop(host);

    // 同一條執行緒上的欄位共用一份按鍵用的文件，所以換欄位時通知裡的文件看起來沒變。
    let first = Host::classic("");
    first.type_keys("su3g4");
    let second = Host::classic("");
    first.focus(Some(&focused_document(&first.thread_mgr).unwrap()));
    assert!(!first.press(VK_ESCAPE), "換到別的欄位後應該已經結束組字");
    assert_eq!(second.text(), "", "字不能跟著跑到別的欄位");
}

/// 宿主要求停用輸入法的文件（Chrome 的密碼欄位只這樣表示，不報 InputScope）：按鍵與重新轉換都
/// 不接手，解除後恢復。
fn stays_out_of_disabled_documents() {
    for guid in [
        GUID_COMPARTMENT_KEYBOARD_DISABLED,
        GUID_COMPARTMENT_EMPTYCONTEXT,
    ] {
        let host = Host::native("是");
        let compartments: ITfCompartmentMgr = host.context().cast().unwrap();
        // SAFETY: 介面指標有效；GUID 是常數。
        let disabled = unsafe { compartments.GetCompartment(&guid) }.unwrap();
        mode::write_i32(&disabled, host.client_id, 1);
        assert!(!host.press(VK_S), "{guid:?}");
        let mut shift = [0; 256];
        shift[usize::from(VK_SHIFT.0)] = 0x80;
        assert!(
            !host.press_with(&shift, VK_SPACE),
            "密碼裡的空格不能變成切換全半形：{guid:?}"
        );
        host.select(0, 1);
        host.reconvert();
        assert!(!host.press(VK_ESCAPE), "不該開始組字：{guid:?}");

        mode::write_i32(&disabled, host.client_id, 0);
        assert!(host.press(VK_S), "{guid:?}");
    }
}

/// 候選窗由正在輸入的視窗擁有，在開始選單這類疊在最上面的介面裡才看得到。
fn the_typed_window_owns_the_candidates() {
    let host = Host::classic("");
    host.type_keys("g4");
    assert!(host.press(VK_DOWN));
    // SAFETY: 只查詢這個桌面上的視窗。
    let owner = unsafe {
        let window = FindWindowW(CLASS, None).expect("候選窗應該開著");
        GetWindow(window, GW_OWNER)
    };
    assert_eq!(owner.ok(), host.window);
}

/// 組字中按 Ctrl+A：先送出組字區，再由宿主自己全選；沒有組字時整個交給宿主。
fn sends_the_composition_before_selecting_all() {
    let host = Host::native("他說");
    host.select(2, 2);
    assert!(!host.press_ctrl(VK_A), "沒有組字時是宿主的快捷鍵");
    host.type_keys("su3g4");
    assert!(host.press_ctrl(VK_A));
    assert_eq!(host.text(), "他說你是");
    assert!(!host.press(VK_BACK), "組字區應該已經結束");
}

/// 同上，不支援的宿主。分開測：前一份文件會留著焦點，字就打不進這個欄位。看不見的桌面不收真的
/// 按鍵，這裡測的是改寄訊息的退路，它不保證字比按鍵先到；真的按鍵與順序由 `ime-smoke` 測。
fn sends_the_composition_before_selecting_all_in_a_classic_field() {
    let host = Host::classic("他說");
    host.select(2, 2);
    host.type_keys("su3g4");
    assert!(host.press_ctrl(VK_A));
    host.assert_sent("你是", "他說你是");
    assert_eq!(KEYS_SEEN.take(), [(VK_A.0, true)]);
}
