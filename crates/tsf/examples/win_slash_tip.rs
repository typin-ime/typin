//! 技術驗證（D9）：TSF 收到 Win+/ 時，對第三方輸入法做了什麼。
//!
//! 在這個程序裡用 `CoRegisterClassObject` 以 Typin 的 CLSID 提供一個最小的輸入法，讓 msctf 照
//! 正常流程啟用它，印出它收到的每個呼叫。不改登錄檔，也不影響別的程式；需要已註冊的 Typin。
//!
//! 用法：`win_slash_tip`。會開測試視窗並模擬按鍵約 15 秒，期間別操作電腦。

#[cfg(windows)]
#[path = "support/host.rs"]
mod host;

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    probe::run();
}

#[cfg(windows)]
mod probe {
    use std::cell::{Cell, RefCell};
    use std::ffi::c_void;
    use std::time::Duration;

    use ime_tsf::CLSID;
    use windows::Win32::Foundation::{E_NOTIMPL, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoInitializeEx, CoRegisterClassObject,
        CoRevokeClassObject, IClassFactory, IClassFactory_Impl, REGCLS_MULTIPLEUSE,
    };
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
        SendInput, VIRTUAL_KEY, VK_LWIN, VK_OEM_2, VK_OEM_4,
    };
    use windows::Win32::UI::TextServices::*;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, MSG, SendMessageW, SetWindowTextW, SetWindowsHookExW, UnhookWindowsHookEx,
        WH_GETMESSAGE, WM_HOTKEY, WM_KEYDOWN, WM_SYSKEYDOWN,
    };
    use windows_core::{
        BOOL, BSTR, GUID, IUnknown, IUnknownImpl, Interface, OutRef, Ref, Result, implement, w,
    };

    use crate::host::{self, settle};

    const EM_SETSEL: u32 = 0x00B1;

    thread_local! {
        static LOG: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
        static CLIENT: Cell<u32> = const { Cell::new(0) };
    }

    fn log(line: impl Into<String>) {
        LOG.with_borrow_mut(|l| l.push(line.into()));
    }

    #[implement(IClassFactory)]
    struct Factory;

    impl IClassFactory_Impl for Factory_Impl {
        fn CreateInstance(
            &self,
            _outer: Ref<IUnknown>,
            riid: *const GUID,
            ppv: *mut *mut c_void,
        ) -> Result<()> {
            let tip: IUnknown = Tip.into();
            // SAFETY: COM 保證指標有效。
            unsafe { tip.query(riid, ppv).ok() }
        }
        fn LockServer(&self, _lock: BOOL) -> Result<()> {
            Ok(())
        }
    }

    #[implement(
        ITfTextInputProcessorEx,
        ITfKeyEventSink,
        ITfFunctionProvider,
        ITfFnReconversion
    )]
    struct Tip;

    impl ITfTextInputProcessor_Impl for Tip_Impl {
        fn Activate(&self, tm: Ref<ITfThreadMgr>, tid: u32) -> Result<()> {
            self.ActivateEx(tm, tid, 0)
        }
        fn Deactivate(&self) -> Result<()> {
            Ok(())
        }
    }

    impl ITfTextInputProcessorEx_Impl for Tip_Impl {
        fn ActivateEx(&self, tm: Ref<ITfThreadMgr>, tid: u32, _flags: u32) -> Result<()> {
            CLIENT.set(tid);
            let tm = tm.ok()?;
            let keys: ITfKeystrokeMgr = tm.cast()?;
            let sink: ITfKeyEventSink = self.to_interface();
            let single: ITfSourceSingle = tm.cast()?;
            let provider: IUnknown = self.to_interface::<ITfFunctionProvider>().cast()?;
            // SAFETY: 介面指標都有效。
            unsafe {
                keys.AdviseKeyEventSink(tid, &sink, true)?;
                single.AdviseSingleSink(tid, &ITfFunctionProvider::IID, &provider)?;
            }
            log("ActivateEx");
            Ok(())
        }
    }

    impl ITfKeyEventSink_Impl for Tip_Impl {
        fn OnSetFocus(&self, _foreground: BOOL) -> Result<()> {
            Ok(())
        }
        fn OnTestKeyDown(&self, _c: Ref<ITfContext>, w: WPARAM, _l: LPARAM) -> Result<BOOL> {
            log(format!("OnTestKeyDown vk={:#04x}", w.0));
            Ok(false.into())
        }
        fn OnTestKeyUp(&self, _c: Ref<ITfContext>, _w: WPARAM, _l: LPARAM) -> Result<BOOL> {
            Ok(false.into())
        }
        fn OnKeyDown(&self, _c: Ref<ITfContext>, w: WPARAM, _l: LPARAM) -> Result<BOOL> {
            log(format!("OnKeyDown vk={:#04x}", w.0));
            Ok(false.into())
        }
        fn OnKeyUp(&self, _c: Ref<ITfContext>, _w: WPARAM, _l: LPARAM) -> Result<BOOL> {
            Ok(false.into())
        }
        fn OnPreservedKey(&self, _c: Ref<ITfContext>, _g: *const GUID) -> Result<BOOL> {
            log("OnPreservedKey");
            Ok(false.into())
        }
    }

    impl ITfFunctionProvider_Impl for Tip_Impl {
        fn GetType(&self) -> Result<GUID> {
            Ok(CLSID)
        }
        fn GetDescription(&self) -> Result<BSTR> {
            Ok("probe".into())
        }
        fn GetFunction(&self, _group: *const GUID, riid: *const GUID) -> Result<IUnknown> {
            // SAFETY: TSF 給的指標有效。
            let riid = unsafe { *riid };
            log(format!(
                "GetFunction {}",
                if riid == ITfFnReconversion::IID {
                    "ITfFnReconversion".to_owned()
                } else {
                    format!("{riid:?}")
                }
            ));
            if riid == ITfFnReconversion::IID {
                // 要回傳 `riid` 那個介面的指標；`cast` 會換成 IUnknown 自己的 vtable。
                let f: ITfFnReconversion = self.to_interface();
                // SAFETY: 每個 COM 介面指標都能當 IUnknown 用；參考計數原封不動移交。
                Ok(unsafe { IUnknown::from_raw(f.into_raw()) })
            } else {
                Err(windows::Win32::Foundation::E_NOINTERFACE.into())
            }
        }
    }

    impl ITfFunction_Impl for Tip_Impl {
        fn GetDisplayName(&self) -> Result<BSTR> {
            Ok("probe".into())
        }
    }

    impl ITfFnReconversion_Impl for Tip_Impl {
        fn QueryRange(
            &self,
            range: Ref<ITfRange>,
            new_range: OutRef<ITfRange>,
            convertable: *mut BOOL,
        ) -> Result<()> {
            log(format!("QueryRange range={}", describe(range.as_ref())));
            // SAFETY: TSF 給的指標有效；允許為空。
            unsafe {
                if let Some(c) = convertable.as_mut() {
                    *c = true.into();
                }
                new_range.write(range.as_ref().map(|r| r.Clone()).transpose()?)
            }
        }
        fn GetReconversion(&self, _range: Ref<ITfRange>) -> Result<ITfCandidateList> {
            log("GetReconversion");
            Err(E_NOTIMPL.into())
        }
        fn Reconvert(&self, range: Ref<ITfRange>) -> Result<()> {
            log(format!("Reconvert range={}", describe(range.as_ref())));
            Ok(())
        }
    }

    /// 範圍裡的文字，以及當下能不能拿到同步的寫入工作階段（放回組字區要用）。
    fn describe(range: Option<&ITfRange>) -> String {
        let Some(range) = range else {
            return "null".into();
        };
        // SAFETY: 介面指標有效；工作階段同步執行。
        unsafe {
            let Ok(context) = range.GetContext() else {
                return "no context".into();
            };
            let session: ITfEditSession = ReadRange(Sta(range.clone())).into();
            let flags = TF_CONTEXT_EDIT_CONTEXT_FLAGS(TF_ES_SYNC.0 | TF_ES_READWRITE.0);
            let hr = context.RequestEditSession(CLIENT.get(), &session, flags);
            let text = LOG.with_borrow_mut(|l| match l.last() {
                Some(t) if t.starts_with("text:") => l.pop().unwrap_or_default(),
                _ => "unread".into(),
            });
            format!("{text} sync-write={hr:?}")
        }
    }

    /// `windows` 要求 COM 物件是 `Send + Sync`；這裡全在同一條 STA 執行緒上用。
    struct Sta<T>(T);
    // SAFETY: 見上。
    unsafe impl<T> Send for Sta<T> {}
    // SAFETY: 見上。
    unsafe impl<T> Sync for Sta<T> {}

    #[implement(ITfEditSession)]
    struct ReadRange(Sta<ITfRange>);

    impl ITfEditSession_Impl for ReadRange_Impl {
        fn DoEditSession(&self, ec: u32) -> Result<()> {
            let mut buf = [0u16; 64];
            let mut n = 0;
            // SAFETY: 在編輯工作階段裡讀；緩衝區有效。
            unsafe { self.0.0.GetText(ec, 0, &mut buf, &mut n)? };
            log(format!(
                "text:{:?}",
                String::from_utf16_lossy(&buf[..n as usize])
            ));
            Ok(())
        }
    }

    /// 記下執行緒從佇列拿到的按鍵與快捷鍵訊息。
    extern "system" fn on_message(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        if code >= 0 && w.0 == 1 {
            // SAFETY: WH_GETMESSAGE 的 lparam 是 MSG。
            let m = unsafe { &*(l.0 as *const MSG) };
            if [WM_KEYDOWN, WM_SYSKEYDOWN, WM_HOTKEY].contains(&m.message) {
                log(format!("msg {:#06x} vk={:#04x}", m.message, m.wParam.0));
            }
        }
        // SAFETY: 照規定交給下一個。
        unsafe { CallNextHookEx(None, code, w, l) }
    }

    fn send(vk: VIRTUAL_KEY, up: bool) {
        let mut flags = Default::default();
        if vk == VK_LWIN {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        if up {
            flags |= KEYEVENTF_KEYUP;
        }
        let input = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        };
        // SAFETY: 陣列有效。
        unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
        settle(Duration::from_millis(50));
    }

    pub fn run() {
        // SAFETY: 這條執行緒是 STA，物件都在這裡用；登記與掛勾在最後解除。
        let (cookie, hook) = unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let factory: IUnknown = IClassFactory::from(Factory).into();
            (
                CoRegisterClassObject(&CLSID, &factory, CLSCTX_INPROC_SERVER, REGCLS_MULTIPLEUSE)
                    .expect("CoRegisterClassObject"),
                SetWindowsHookExW(WH_GETMESSAGE, Some(on_message), None, GetCurrentThreadId())
                    .expect("SetWindowsHookExW"),
            )
        };
        match host::start("Win+/ 技術驗證", host::Look::default()) {
            Some(h) => {
                println!("startup: {:?}", LOG.take());
                cases(&h);
                h.close();
            }
            None => println!("拿不到前景"),
        }
        // SAFETY: 對應上面的登記與掛勾。
        unsafe {
            let _ = UnhookWindowsHookEx(hook);
            let _ = CoRevokeClassObject(cookie);
        }
    }

    fn cases(h: &host::Host) {
        let select = |from: usize, to: isize| {
            // SAFETY: 自己的視窗。
            unsafe { SendMessageW(h.edit, EM_SETSEL, Some(WPARAM(from)), Some(LPARAM(to))) };
        };
        for (name, vk, win, text, sel) in [
            ("/", VK_OEM_2, false, "", (0, 0)),
            ("Win+[ (control)", VK_OEM_4, true, "", (0, 0)),
            ("Win+/ empty document", VK_OEM_2, true, "", (0, 0)),
            (
                "Win+/ caret after text",
                VK_OEM_2,
                true,
                "我在試一次",
                (5, 5),
            ),
            ("Win+/ text selected", VK_OEM_2, true, "我在試一次", (1, 2)),
        ] {
            if !h.is_foreground() {
                println!("{name}: 失去前景，停止");
                return;
            }
            let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
            // SAFETY: 自己的視窗；字串以 NUL 結尾。
            unsafe {
                let _ = SetWindowTextW(
                    h.edit,
                    if text.is_empty() {
                        w!("")
                    } else {
                        windows_core::PCWSTR(wide.as_ptr())
                    },
                );
            }
            select(sel.0, sel.1);
            settle(Duration::from_millis(200));
            LOG.take();
            if win {
                send(VK_LWIN, false);
            }
            send(vk, false);
            send(vk, true);
            if win {
                send(VK_LWIN, true);
            }
            settle(Duration::from_millis(500));
            println!("{name}:");
            for line in LOG.take() {
                println!("    {line}");
            }
        }
    }
}
