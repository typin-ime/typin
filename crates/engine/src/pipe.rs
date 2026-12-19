//! 引擎端的 named pipe：單一實例、只讓本機同一使用者（含 AppContainer 與低完整性程序）連線。

use std::fs::File;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
    TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

const BUFFER: u32 = 4096;

pub struct PipeServer {
    name: Vec<u16>,
    security: SecurityDescriptor,
    /// 正在等下一個客戶端的實例。永遠有一個，pipe 名稱才不會在兩次連線之間消失。
    listening: OwnedHandle,
}

impl PipeServer {
    /// 建立 pipe。已經有別的程序擁有這個名稱（另一個引擎在跑）時回傳 `None`。
    pub fn bind(name: &str) -> io::Result<Option<Self>> {
        let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        let security = SecurityDescriptor::for_current_user()?;
        match create(&name, &security, true) {
            Ok(listening) => Ok(Some(Self {
                name,
                security,
                listening,
            })),
            Err(e) if e.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// 等下一個客戶端連上，回傳那條連線。
    pub fn accept(&mut self) -> io::Result<File> {
        // SAFETY: `listening` 是有效的 pipe handle；同步模式，不傳 OVERLAPPED。
        let ok =
            unsafe { ConnectNamedPipe(self.listening.as_raw_handle() as HANDLE, ptr::null_mut()) };
        let result = if ok != 0 {
            Ok(())
        } else {
            let e = io::Error::last_os_error();
            // 客戶端在我們呼叫 ConnectNamedPipe 之前就連上了，也算成功。
            if e.raw_os_error() == Some(ERROR_PIPE_CONNECTED as i32) {
                Ok(())
            } else {
                Err(e)
            }
        };
        // 不論成敗都換上新的實例：失敗的實例（例如客戶端連上又立刻斷線）不能再用。
        let next = create(&self.name, &self.security, false)?;
        let connected = std::mem::replace(&mut self.listening, next);
        result.map(|()| File::from(connected))
    }
}

fn create(name: &[u16], security: &SecurityDescriptor, first: bool) -> io::Result<OwnedHandle> {
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: security.0,
        bInheritHandle: 0,
    };
    let open_mode = PIPE_ACCESS_DUPLEX
        | if first {
            FILE_FLAG_FIRST_PIPE_INSTANCE
        } else {
            0
        };
    // SAFETY: `name` 以 0 結尾；`attributes` 與它指向的安全描述元在呼叫期間有效。
    let handle = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            open_mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            BUFFER,
            BUFFER,
            0,
            &attributes,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: 剛建立、尚無擁有者的有效 handle。
    Ok(unsafe { OwnedHandle::from_raw_handle(handle as _) })
}

/// 以 `LocalFree` 釋放的安全描述元。
struct SecurityDescriptor(PSECURITY_DESCRIPTOR);

impl SecurityDescriptor {
    /// 允許 SYSTEM 與目前使用者完整存取、所有 AppContainer 讀寫，完整性標籤設為低，
    /// 讓瀏覽器沙箱之類的低完整性程序也能用輸入法。
    fn for_current_user() -> io::Result<Self> {
        let sid = current_user_sid()?;
        let sddl = format!("D:P(A;;GA;;;SY)(A;;GA;;;{sid})(A;;GRGW;;;AC)S:(ML;;NW;;;LW)");
        let wide: Vec<u16> = sddl.encode_utf16().chain(Some(0)).collect();
        let mut sd: PSECURITY_DESCRIPTOR = ptr::null_mut();
        // SAFETY: `wide` 以 0 結尾；成功時 `sd` 由系統配置，由 Drop 釋放。
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(sd))
    }
}

impl Drop for SecurityDescriptor {
    fn drop(&mut self) {
        // SAFETY: 由 ConvertStringSecurityDescriptorToSecurityDescriptorW 配置。
        unsafe { LocalFree(self.0) };
    }
}

fn current_user_sid() -> io::Result<String> {
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: 目前程序的虛擬 handle 永遠有效；成功時 `token` 由我們關閉。
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let result = token_user_sid(token);
    // SAFETY: `token` 是上面開啟的 handle。
    unsafe { CloseHandle(token) };
    result
}

fn token_user_sid(token: HANDLE) -> io::Result<String> {
    let mut len = 0u32;
    // SAFETY: 只查詢需要的長度。
    unsafe { GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut len) };
    // 用 u64 緩衝區確保 TOKEN_USER 的對齊。
    let mut buf = vec![0u64; (len as usize).div_ceil(8)];
    // SAFETY: `buf` 至少 `len` 位元組。
    if unsafe { GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), len, &mut len) } == 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: 成功時緩衝區開頭是 TOKEN_USER，其中的 SID 指向同一緩衝區。
    let user = unsafe { &*(buf.as_ptr() as *const TOKEN_USER) };
    let mut text: *mut u16 = ptr::null_mut();
    // SAFETY: `user.User.Sid` 是有效的 SID；`text` 由系統配置，下面以 LocalFree 釋放。
    if unsafe { ConvertSidToStringSidW(user.User.Sid, &mut text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `text` 是以 0 結尾的 UTF-16 字串。
    let sid = unsafe {
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(text, len))
    };
    // SAFETY: 由 ConvertSidToStringSidW 配置。
    unsafe { LocalFree(text.cast()) };
    Ok(sid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_sid_looks_like_a_sid() {
        let sid = current_user_sid().unwrap();
        assert!(sid.starts_with("S-1-"), "{sid}");
    }

    #[test]
    fn second_server_on_the_same_name_is_refused() {
        let name = format!(r"\\.\pipe\typin-test-bind-{}", std::process::id());
        let first = PipeServer::bind(&name).unwrap();
        assert!(first.is_some());
        assert!(PipeServer::bind(&name).unwrap().is_none());
    }
}
