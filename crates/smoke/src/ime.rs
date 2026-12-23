//! 測試期間的輸入法狀態：整個登入工作階段切到 Typin、中文、半形、Caps Lock 關，
//! 結束時還原成使用者原本的樣子。

use std::time::Duration;

use ime_tsf::{CLSID, LANGID_ZH_TW, PROFILE, mode};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Input::KeyboardAndMouse::{HKL, VK_CAPITAL};
use windows::Win32::UI::TextServices::{
    CLSID_TF_InputProcessorProfiles, CLSID_TF_ThreadMgr, GUID_TFCAT_TIP_KEYBOARD, ITfCompartment,
    ITfInputProcessorProfileMgr, ITfThreadMgr, TF_INPUTPROCESSORPROFILE,
    TF_IPPMF_DONTCARECURRENTINPUTLANGUAGE, TF_IPPMF_FORSESSION, TF_PROFILETYPE_INPUTPROCESSOR,
};

use crate::input::{caps_lock, press, settle};

/// 一個全域模式（中英或全半形）與它原本的值。
struct Mode {
    compartment: ITfCompartment,
    original: bool,
}

pub struct ImeSession {
    profiles: ITfInputProcessorProfileMgr,
    previous: TF_INPUTPROCESSORPROFILE,
    thread_mgr: ITfThreadMgr,
    client_id: u32,
    modes: Vec<Mode>,
    caps_was_on: bool,
}

impl ImeSession {
    pub fn start() -> Result<Self, String> {
        Self::activate().map_err(|e| format!("切不到 Typin（有安裝嗎？）：{e}"))
    }

    fn activate() -> windows_core::Result<Self> {
        // SAFETY: 標準的 TSF 系統物件；COM 已在 main 初始化。
        let (profiles, previous, thread_mgr, client_id) = unsafe {
            let profiles: ITfInputProcessorProfileMgr =
                CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER)?;
            let mut previous = TF_INPUTPROCESSORPROFILE::default();
            profiles.GetActiveProfile(&GUID_TFCAT_TIP_KEYBOARD, &mut previous)?;
            let thread_mgr: ITfThreadMgr =
                CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER)?;
            let client_id = thread_mgr.Activate()?;
            (profiles, previous, thread_mgr, client_id)
        };
        // 從這裡開始，中途失敗也會由 Drop 還原。
        let mut session = Self {
            profiles,
            previous,
            thread_mgr,
            client_id,
            modes: Vec::new(),
            caps_was_on: caps_lock(),
        };
        for guid in [mode::GUID_MODE, mode::GUID_FULLWIDTH] {
            if let Some(compartment) = mode::compartment(&session.thread_mgr, &guid) {
                let original = mode::read(&compartment);
                if original {
                    mode::write(&compartment, client_id, false);
                }
                session.modes.push(Mode {
                    compartment,
                    original,
                });
            }
        }
        if session.caps_was_on {
            press(VK_CAPITAL);
        }
        let ours = TF_INPUTPROCESSORPROFILE {
            dwProfileType: TF_PROFILETYPE_INPUTPROCESSOR,
            langid: LANGID_ZH_TW,
            clsid: CLSID,
            guidProfile: PROFILE,
            ..Default::default()
        };
        session.switch_to(&ours)?;
        // 宿主裡的輸入法剛啟用時要先連上引擎，太早按的鍵會直接打進宿主。
        settle(Duration::from_millis(1000));
        Ok(session)
    }

    fn switch_to(&self, p: &TF_INPUTPROCESSORPROFILE) -> windows_core::Result<()> {
        let hkl = if p.dwProfileType == TF_PROFILETYPE_INPUTPROCESSOR {
            HKL::default()
        } else {
            p.hkl
        };
        // SAFETY: GUID 指標在呼叫期間有效。
        unsafe {
            self.profiles.ActivateProfile(
                p.dwProfileType,
                p.langid,
                &p.clsid,
                &p.guidProfile,
                hkl,
                TF_IPPMF_FORSESSION | TF_IPPMF_DONTCARECURRENTINPUTLANGUAGE,
            )
        }
    }
}

impl Drop for ImeSession {
    fn drop(&mut self) {
        for m in &self.modes {
            if mode::read(&m.compartment) != m.original {
                mode::write(&m.compartment, self.client_id, m.original);
            }
        }
        if caps_lock() != self.caps_was_on {
            press(VK_CAPITAL);
        }
        if let Err(e) = self.switch_to(&self.previous) {
            eprintln!("ime-smoke: 還原不了原本的輸入法，請按 Win+Space 切回：{e}");
        }
        settle(Duration::from_millis(300));
        // SAFETY: 對應 activate 裡成功的 Activate。
        unsafe {
            let _ = self.thread_mgr.Deactivate();
        }
    }
}
