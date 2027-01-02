//! Windows TSF 薄殼（ADR 0003）：被載入到每個能打字的程式裡，只負責把按鍵轉給引擎程序、
//! 把引擎回傳的組字區與送出文字寫進宿主的文件。選字邏輯全在引擎，這裡不連結 `ime-core`。
//!
//! 候選窗（ADR 0011）以 Win32 + Direct2D/DirectWrite 自繪；呈現規則在 `present`。

pub mod keys;
pub mod present;

#[cfg(windows)]
pub mod a11y;
#[cfg(windows)]
mod attributes;
#[cfg(windows)]
pub mod candidate;
#[cfg(windows)]
pub mod canvas;
#[cfg(windows)]
pub mod fonts;
#[cfg(windows)]
pub mod icon;
#[cfg(windows)]
pub mod indicator;
#[cfg(windows)]
mod link;
#[cfg(windows)]
pub mod look;
#[cfg(windows)]
pub mod mode;
#[cfg(windows)]
mod owner;
#[cfg(windows)]
mod password;
#[cfg(windows)]
mod pattern;
#[cfg(windows)]
pub mod picture;
#[cfg(windows)]
pub mod pill;
#[cfg(windows)]
mod register;
#[cfg(windows)]
mod retry;
#[cfg(windows)]
mod service;
#[cfg(windows)]
mod surrounding;
#[cfg(windows)]
pub mod theme;
#[cfg(windows)]
mod theme_watch;
#[cfg(windows)]
pub mod ui_element;

#[cfg(windows)]
pub use dll::*;

#[cfg(windows)]
mod dll {
    use std::ffi::c_void;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering};

    use windows::Win32::Foundation::{
        CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_POINTER, HINSTANCE, HMODULE, S_FALSE,
        S_OK,
    };
    use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};
    use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
    use windows_core::{
        BOOL, ComObject, Error, GUID, HRESULT, IUnknown, Interface, Ref, Result, implement,
    };

    use crate::service::TextService;

    /// 這個文字服務的 COM 類別。
    pub const CLSID: GUID = GUID::from_u128(0xaca3c062_7fd5_4018_9366_9ad488f2158e);
    /// 繁體中文（台灣）底下的輸入法設定檔。
    pub const PROFILE: GUID = GUID::from_u128(0xcba806e1_1c14_48ab_b35d_5d1584ad0598);
    pub const LANGID_ZH_TW: u16 = 0x0404;
    pub const DISPLAY_NAME: &str = "Typin";

    static MODULE: AtomicIsize = AtomicIsize::new(0);
    static OBJECTS: AtomicUsize = AtomicUsize::new(0);
    static LOCKS: AtomicUsize = AtomicUsize::new(0);

    pub(crate) fn object_created() {
        OBJECTS.fetch_add(1, Ordering::SeqCst);
    }

    pub(crate) fn object_destroyed() {
        OBJECTS.fetch_sub(1, Ordering::SeqCst);
    }

    fn module_path() -> PathBuf {
        let module = HMODULE(MODULE.load(Ordering::Relaxed) as *mut c_void);
        let mut buf = vec![0u16; 1024];
        // SAFETY: 緩衝區可寫；MODULE 是 DllMain 記下的本 DLL handle。
        let len = unsafe { GetModuleFileNameW(Some(module), &mut buf) } as usize;
        PathBuf::from(String::from_utf16_lossy(&buf[..len]))
    }

    /// DLL 所在的目錄，引擎程序與詞庫也裝在這裡。
    pub(crate) fn module_dir() -> PathBuf {
        let mut p = module_path();
        p.pop();
        p
    }

    fn hresult(r: Result<()>) -> HRESULT {
        match r {
            Ok(()) => S_OK,
            Err(e) => e.code(),
        }
    }

    #[unsafe(no_mangle)]
    extern "system" fn DllMain(module: HINSTANCE, reason: u32, _reserved: *mut c_void) -> BOOL {
        const DLL_PROCESS_ATTACH: u32 = 1;
        if reason == DLL_PROCESS_ATTACH {
            MODULE.store(module.0 as isize, Ordering::Relaxed);
        }
        true.into()
    }

    /// # Safety
    ///
    /// 由 COM 依照 `DllGetClassObject` 的約定呼叫。
    #[unsafe(no_mangle)]
    pub unsafe extern "system" fn DllGetClassObject(
        rclsid: *const GUID,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        if ppv.is_null() || rclsid.is_null() || riid.is_null() {
            return E_POINTER;
        }
        // SAFETY: 上面檢查過指標；COM 保證它們有效。
        unsafe {
            *ppv = std::ptr::null_mut();
            if *rclsid != CLSID {
                return CLASS_E_CLASSNOTAVAILABLE;
            }
            let factory: IClassFactory = ClassFactory.into();
            factory.query(riid, ppv)
        }
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn DllCanUnloadNow() -> HRESULT {
        if OBJECTS.load(Ordering::SeqCst) == 0 && LOCKS.load(Ordering::SeqCst) == 0 {
            S_OK
        } else {
            S_FALSE
        }
    }

    #[unsafe(no_mangle)]
    extern "system" fn DllRegisterServer() -> HRESULT {
        hresult(crate::register::register(&module_path()))
    }

    #[unsafe(no_mangle)]
    extern "system" fn DllUnregisterServer() -> HRESULT {
        hresult(crate::register::unregister())
    }

    #[implement(IClassFactory)]
    struct ClassFactory;

    impl IClassFactory_Impl for ClassFactory_Impl {
        fn CreateInstance(
            &self,
            outer: Ref<IUnknown>,
            riid: *const GUID,
            ppv: *mut *mut c_void,
        ) -> Result<()> {
            if ppv.is_null() {
                return Err(E_POINTER.into());
            }
            // SAFETY: 上面檢查過。
            unsafe { *ppv = std::ptr::null_mut() };
            if outer.is_some() {
                return Err(Error::from(CLASS_E_NOAGGREGATION));
            }
            let service: IUnknown = ComObject::new(TextService::new()).into_interface();
            // SAFETY: COM 保證 `riid` 與 `ppv` 有效。
            unsafe { service.query(riid, ppv).ok() }
        }

        fn LockServer(&self, lock: BOOL) -> Result<()> {
            if lock.as_bool() {
                LOCKS.fetch_add(1, Ordering::SeqCst);
            } else {
                LOCKS.fetch_sub(1, Ordering::SeqCst);
            }
            Ok(())
        }
    }
}
