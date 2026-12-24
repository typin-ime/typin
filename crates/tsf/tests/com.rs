//! 不需註冊的 COM 冒煙測試：直接向 DLL 的進入點要類別工廠，建立文字服務，確認介面與生命週期。
//! 真正在宿主裡打字要先安裝（scripts/tsf-install.ps1），見 crates/tsf/README.md。
#![cfg(windows)]

use std::ffi::c_void;

use ime_tsf::{CLSID, DllCanUnloadNow, DllGetClassObject};
use windows::Win32::Foundation::{CLASS_E_CLASSNOTAVAILABLE, LPARAM, S_FALSE, S_OK, WPARAM};
use windows::Win32::System::Com::IClassFactory;
use windows::Win32::UI::TextServices::{
    ITfCompositionSink, ITfFnReconversion, ITfFunctionProvider, ITfKeyEventSink,
    ITfTextInputProcessor, ITfTextInputProcessorEx,
};
use windows_core::{GUID, IUnknown, Interface};

fn factory() -> IClassFactory {
    let mut ppv: *mut c_void = std::ptr::null_mut();
    // SAFETY: 參數都指向有效的 GUID 與可寫的指標。
    let hr = unsafe { DllGetClassObject(&CLSID, &IClassFactory::IID, &mut ppv) };
    assert_eq!(hr, S_OK);
    // SAFETY: 成功時 `ppv` 是一個已 AddRef 的 IClassFactory。
    unsafe { IClassFactory::from_raw(ppv) }
}

#[test]
fn unknown_class_is_refused() {
    let mut ppv: *mut c_void = std::ptr::null_mut();
    let other = GUID::from_u128(0x1234);
    // SAFETY: 同上。
    let hr = unsafe { DllGetClassObject(&other, &IClassFactory::IID, &mut ppv) };
    assert_eq!(hr, CLASS_E_CLASSNOTAVAILABLE);
    assert!(ppv.is_null());
}

#[test]
fn text_service_exposes_tsf_interfaces_and_unloads_when_released() {
    // SAFETY: 不聚合；要求 IUnknown。
    let service: IUnknown = unsafe { factory().CreateInstance(None).unwrap() };
    assert_eq!(
        DllCanUnloadNow(),
        S_FALSE,
        "a live object keeps the DLL loaded"
    );

    service.cast::<ITfTextInputProcessor>().unwrap();
    service.cast::<ITfTextInputProcessorEx>().unwrap();
    service.cast::<ITfCompositionSink>().unwrap();
    // TSF 收到 Win+/ 時要這個功能，而且直接把拿到的指標當成 ITfFnReconversion 用。
    // SAFETY: 指標都來自這個物件，離開區塊時全部釋放。
    unsafe {
        let provider: ITfFunctionProvider = service.cast().unwrap();
        let function = provider
            .GetFunction(&GUID::zeroed(), &ITfFnReconversion::IID)
            .unwrap();
        let reconversion = ITfFnReconversion::from_raw(function.into_raw());
        assert_eq!(reconversion.GetDisplayName().unwrap(), "重新轉換");
        assert!(
            provider
                .GetFunction(&GUID::zeroed(), &GUID::zeroed())
                .is_err()
        );
    }
    let keys: ITfKeyEventSink = service.cast().unwrap();

    // 還沒啟用（沒有連上引擎）：所有按鍵都交還宿主。
    // SAFETY: 沒有情境也是合法的呼叫；文字服務不會用到它。
    unsafe {
        let a = WPARAM(0x41);
        assert!(!keys.OnTestKeyDown(None, a, LPARAM(0)).unwrap().as_bool());
        assert!(!keys.OnKeyDown(None, a, LPARAM(0)).unwrap().as_bool());
    }

    drop(keys);
    drop(service);
    assert_eq!(DllCanUnloadNow(), S_OK);
}
