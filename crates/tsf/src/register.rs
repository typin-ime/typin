//! `regsvr32` 用的註冊與取消註冊：COM 類別、TSF 輸入法設定檔與類別。

use std::path::Path;

use ime_options::taskbar_icon::REGISTERED_PATH;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::Win32::UI::Input::KeyboardAndMouse::HKL;
use windows::Win32::UI::TextServices::{
    CLSID_TF_CategoryMgr, CLSID_TF_InputProcessorProfiles, GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER,
    GUID_TFCAT_TIP_KEYBOARD, GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT, GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT,
    ITfCategoryMgr, ITfInputProcessorProfileMgr,
};
use windows_core::{GUID, Result};

use crate::{CLSID, DISPLAY_NAME, LANGID_ZH_TW, PROFILE};

/// 鍵盤輸入法；可在 Windows 市集 App 與系統匣使用；提供組字區底線（display attribute）。
const CATEGORIES: [GUID; 4] = [
    GUID_TFCAT_TIP_KEYBOARD,
    GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT,
    GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT,
    GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER,
];

fn clsid_key() -> String {
    format!(r"SOFTWARE\Classes\CLSID\{{{CLSID:?}}}")
}

/// TSF 存放這個輸入法的機碼。
fn tip_key() -> String {
    format!(r"SOFTWARE\Microsoft\CTF\TIP\{{{CLSID:?}}}")
}

/// 底下存放設定檔的機碼。
fn profile_key() -> String {
    format!(
        r"{}\LanguageProfile\0x{LANGID_ZH_TW:08x}\{{{PROFILE:?}}}",
        tip_key()
    )
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// 呼叫期間保持 COM 已初始化。宿主（regsvr32）已初始化過時沿用它的設定。
struct Com(bool);

impl Com {
    fn init() -> Self {
        // SAFETY: 與下面的 CoUninitialize 成對。
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: 對應上面成功的 CoInitializeEx。
            unsafe { CoUninitialize() };
        }
    }
}

pub fn register(dll: &Path) -> Result<()> {
    let dll = dll.to_string_lossy();
    let key = windows_registry::LOCAL_MACHINE.create(clsid_key())?;
    key.set_string("", DISPLAY_NAME)?;
    let server = key.create("InprocServer32")?;
    server.set_string("", &*dll)?;
    server.set_string("ThreadingModel", "Apartment")?;

    let _com = Com::init();
    // SAFETY: 標準的 TSF 系統物件，參數都是有效的 GUID 與字串。
    unsafe {
        let profiles: ITfInputProcessorProfileMgr =
            CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER)?;
        profiles.RegisterProfile(
            &CLSID,
            LANGID_ZH_TW,
            &PROFILE,
            &wide(DISPLAY_NAME),
            &wide(REGISTERED_PATH),
            0,
            HKL::default(),
            0,
            true,
            0,
        )?;
        // TSF 存成一般字串；要展開 `%APPDATA%`，值的型別得是 REG_EXPAND_SZ。
        windows_registry::LOCAL_MACHINE
            .create(profile_key())?
            .set_expand_string("IconFile", REGISTERED_PATH)?;
        let categories: ITfCategoryMgr =
            CoCreateInstance(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER)?;
        for category in &CATEGORIES {
            categories.RegisterCategory(&CLSID, category, &CLSID)?;
        }
    }
    Ok(())
}

/// 盡量把每一步都做完：前一步失敗（例如本來就沒註冊）不影響後面的清理。
pub fn unregister() -> Result<()> {
    let _com = Com::init();
    let mut first_error = None;
    let mut note = |r: Result<()>| {
        if let Err(e) = r {
            first_error.get_or_insert(e);
        }
    };
    // SAFETY: 同 register。
    unsafe {
        match CoCreateInstance::<_, ITfCategoryMgr>(
            &CLSID_TF_CategoryMgr,
            None,
            CLSCTX_INPROC_SERVER,
        ) {
            Ok(categories) => {
                for category in &CATEGORIES {
                    let _ = categories.UnregisterCategory(&CLSID, category, &CLSID);
                }
            }
            Err(e) => note(Err(e)),
        }
        match CoCreateInstance::<_, ITfInputProcessorProfileMgr>(
            &CLSID_TF_InputProcessorProfiles,
            None,
            CLSCTX_INPROC_SERVER,
        ) {
            Ok(profiles) => note(profiles.UnregisterProfile(&CLSID, LANGID_ZH_TW, &PROFILE, 0)),
            Err(e) => note(Err(e)),
        }
    }
    // TSF 只清掉裡面的東西，會留下空的機碼。
    let _ = windows_registry::LOCAL_MACHINE.remove_tree(tip_key());
    note(windows_registry::LOCAL_MACHINE.remove_tree(clsid_key()));
    first_error.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_key_matches_where_tsf_stores_it() {
        assert_eq!(
            profile_key().to_uppercase(),
            r"SOFTWARE\MICROSOFT\CTF\TIP\{ACA3C062-7FD5-4018-9366-9AD488F2158E}\LANGUAGEPROFILE\0X00000404\{CBA806E1-1C14-48AB-B35D-5D1584AD0598}"
        );
    }

    #[test]
    fn clsid_key_uses_registry_guid_format() {
        let key = clsid_key();
        assert!(key.starts_with(r"SOFTWARE\Classes\CLSID\{"), "{key}");
        assert!(key.ends_with('}'), "{key}");
        let guid = &key[key.len() - 37..key.len() - 1];
        assert_eq!(guid.len(), 36, "{key}");
        assert_eq!(guid.matches('-').count(), 4, "{key}");
    }
}
