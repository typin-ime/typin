//! MSI 從 DLL 呼叫的進入點。每個都做得到多少算多少，出錯只寫進安裝紀錄：
//! 少一個圖示或一包主題詞庫，不值得讓整個安裝失敗。

use std::path::{Path, PathBuf};
use std::time::Duration;

use ime_options::installing;
use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS};
use windows_sys::Win32::System::ApplicationInstallationAndServicing::{
    INSTALLMESSAGE_INFO, MSIHANDLE, MsiCloseHandle, MsiCreateRecord, MsiGetPropertyW,
    MsiProcessMessage, MsiRecordSetStringW,
};
use windows_sys::w;

use crate::processes;
use crate::user::{self, User};

/// `CustomActionData` 帶來的資料夾，以 `|` 分隔。延後執行的動作只讀得到這個屬性。
struct Folders {
    program: PathBuf,
    user: User,
}

impl Folders {
    fn read(install: MSIHANDLE) -> Option<Self> {
        let data = custom_action_data(install)?;
        let mut folders = data.split('|').map(PathBuf::from);
        let program = folders.next()?;
        let user = User {
            roaming: folders.next()?.join("Typin"),
            local: folders.next()?.join("Typin"),
        };
        Some(Self { program, user })
    }
}

fn custom_action_data(install: MSIHANDLE) -> Option<String> {
    let mut buffer = vec![0u16; 1024];
    loop {
        let mut len = buffer.len() as u32;
        // SAFETY: `len` 是緩衝區的長度，寫入不會超過它。
        let result = unsafe {
            MsiGetPropertyW(
                install,
                w!("CustomActionData"),
                buffer.as_mut_ptr(),
                &mut len,
            )
        };
        match result {
            ERROR_SUCCESS => return Some(String::from_utf16_lossy(&buffer[..len as usize])),
            ERROR_MORE_DATA => buffer.resize(len as usize + 1, 0),
            _ => return None,
        }
    }
}

fn log(install: MSIHANDLE, text: &str) {
    let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
    // SAFETY: 字串以 0 結尾；record 用完就關。
    unsafe {
        let record = MsiCreateRecord(0);
        MsiRecordSetStringW(record, 0, text.as_ptr());
        MsiProcessMessage(install, INSTALLMESSAGE_INFO, record);
        MsiCloseHandle(record);
    }
}

fn run(install: MSIHANDLE, what: &str, action: impl FnOnce(&Path, &User) -> Vec<String>) -> u32 {
    match Folders::read(install) {
        Some(folders) => {
            for problem in action(&folders.program, &folders.user) {
                log(install, &format!("{what}: {problem}"));
            }
        }
        None => log(install, &format!("{what}: no CustomActionData")),
    }
    ERROR_SUCCESS
}

/// 停掉從安裝資料夾啟動的引擎、設定介面與更新程序，才換得掉檔案；在 `AllowEngine` 之前，正在用的程式
/// 不會再把引擎叫起來。需要系統管理員權限。
#[unsafe(no_mangle)]
extern "system" fn StopRunning(install: MSIHANDLE) -> u32 {
    run(install, "StopRunning", |program, _| {
        let marked = installing::begin().map_err(Into::into);
        processes::stop_in(program);
        // 剛好在寫記號的那一刻被叫起來的。
        std::thread::sleep(Duration::from_millis(200));
        processes::stop_in(program);
        problems([marked])
    })
}

/// 檔案都換好、刪好或復原了，正在用的程式可以再把引擎叫起來。需要系統管理員權限。
#[unsafe(no_mangle)]
extern "system" fn AllowEngine(install: MSIHANDLE) -> u32 {
    run(install, "AllowEngine", |_, _| {
        problems([installing::end().map_err(Into::into)])
    })
}

/// 註冊之前先放好工作列圖示：檔案總管只要一次讀不到，就要重新登入才會再讀。
#[unsafe(no_mangle)]
extern "system" fn WriteUserIcon(install: MSIHANDLE) -> u32 {
    run(install, "WriteUserIcon", |_, user| {
        problems([user.write_icon()])
    })
}

/// 註冊之後放好官方主題詞庫，並把輸入法加進使用者的清單。
#[unsafe(no_mangle)]
extern "system" fn AddForUser(install: MSIHANDLE) -> u32 {
    run(install, "AddForUser", |program, user| {
        problems([
            user.install_packs(&program.join("packs"), &program.join("base.dict")),
            user::add_to_list(),
        ])
    })
}

/// 移除時清掉只有程式會用的東西；使用者自己的詞、紀錄與選項留著。
#[unsafe(no_mangle)]
extern "system" fn RemoveForUser(install: MSIHANDLE) -> u32 {
    run(install, "RemoveForUser", |_, user| {
        problems([
            user::remove_from_list(),
            user.turn_off_updates(),
            user.remove_program_files(),
        ])
    })
}

fn problems<const N: usize>(results: [std::io::Result<()>; N]) -> Vec<String> {
    let errors = results.into_iter().filter_map(Result::err);
    errors.map(|e| e.to_string()).collect()
}
