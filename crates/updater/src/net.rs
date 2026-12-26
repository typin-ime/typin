//! 下載。整個專案只有這個檔案會連網，而且只有一個動作：不帶內容的 GET。
//!
//! 用 Windows 內建的 WinHTTP，憑證與代理伺服器都照系統的設定。不存 cookie、不登入，
//! 除了網址只送出固定的程式名稱，沒有版本，也沒有能認出是誰的東西。

use std::ffi::c_void;
use std::io;
use std::ptr;

use windows_sys::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_DISABLE_AUTHENTICATION, WINHTTP_DISABLE_COOKIES,
    WINHTTP_FLAG_SECURE, WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_QUERY_FLAG_NUMBER,
    WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetTimeouts,
};
use windows_sys::core::BOOL;

const USER_AGENT: &str = "Typin";
/// 連線與等待資料的上限，毫秒。
const TIMEOUT: i32 = 30_000;
const CHUNK: usize = 64 << 10;

/// 拆開的網址。只收 https；http 只能連這台電腦自己，測試用。
#[derive(Debug, PartialEq, Eq)]
struct Url<'a> {
    secure: bool,
    host: &'a str,
    port: u16,
    path: &'a str,
}

impl<'a> Url<'a> {
    fn parse(url: &'a str) -> Option<Self> {
        let (scheme, rest) = url.split_once("://")?;
        let (server, path) = rest.split_at(rest.find('/')?);
        let (host, port) = match server.split_once(':') {
            Some((host, port)) => (host, Some(port.parse().ok()?)),
            None => (server, None),
        };
        let secure = match scheme {
            "https" => true,
            "http" if host == "127.0.0.1" => false,
            _ => return None,
        };
        (!host.is_empty()).then_some(Self {
            secure,
            host,
            port: port.unwrap_or(if secure { 443 } else { 80 }),
            path,
        })
    }
}

/// 下載 `url`，超過 `limit` 就失敗。每收到一塊就用目前的長度問一次 `go_on`，
/// 回答 `false` 就立刻停下來。
pub fn get(url: &str, limit: usize, go_on: &dyn Fn(usize) -> bool) -> io::Result<Vec<u8>> {
    let url = Url::parse(url).ok_or_else(|| io::Error::other(format!("不能用的網址 {url}")))?;
    let (agent, host) = (wide(USER_AGENT), wide(url.host));
    let (verb, path) = (wide("GET"), wide(url.path));
    // SAFETY（以下的 WinHTTP 呼叫）：字串都以 0 結尾，並且活過使用它的呼叫；控制代碼由 `Handle`
    // 檢查與關閉，關閉的順序和開啟相反；緩衝區的長度照實傳入。
    let session = Handle::new(unsafe {
        WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            ptr::null(),
            ptr::null(),
            0,
        )
    })?;
    check(unsafe { WinHttpSetTimeouts(session.0, TIMEOUT, TIMEOUT, TIMEOUT, TIMEOUT) })?;
    let server = Handle::new(unsafe { WinHttpConnect(session.0, host.as_ptr(), url.port, 0) })?;
    let request = Handle::new(unsafe {
        WinHttpOpenRequest(
            server.0,
            verb.as_ptr(),
            path.as_ptr(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            if url.secure { WINHTTP_FLAG_SECURE } else { 0 },
        )
    })?;
    let off = WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION;
    check(unsafe {
        WinHttpSetOption(
            request.0,
            WINHTTP_OPTION_DISABLE_FEATURE,
            (&raw const off).cast(),
            size_of_val(&off) as u32,
        )
    })?;
    check(unsafe { WinHttpSendRequest(request.0, ptr::null(), 0, ptr::null(), 0, 0, 0) })?;
    check(unsafe { WinHttpReceiveResponse(request.0, ptr::null_mut()) })?;
    let mut status = 0u32;
    let mut len = size_of_val(&status) as u32;
    check(unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            ptr::null(),
            (&raw mut status).cast(),
            &mut len,
            ptr::null_mut(),
        )
    })?;
    if status != 200 {
        return Err(io::Error::other(format!("伺服器回應 {status}")));
    }

    let mut body = Vec::new();
    let mut chunk = vec![0u8; CHUNK];
    loop {
        if !go_on(body.len()) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let mut read = 0;
        check(unsafe {
            WinHttpReadData(
                request.0,
                chunk.as_mut_ptr().cast(),
                CHUNK as u32,
                &mut read,
            )
        })?;
        if read == 0 {
            return Ok(body);
        }
        body.extend_from_slice(&chunk[..read as usize]);
        if body.len() > limit {
            return Err(io::Error::other("檔案比預期的大"));
        }
    }
}

struct Handle(*mut c_void);

impl Handle {
    fn new(handle: *mut c_void) -> io::Result<Self> {
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(handle))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: 由 WinHTTP 建立、只在這裡關閉一次。
        unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn check(ok: BOOL) -> io::Result<()> {
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_or_this_computer() {
        let url = Url::parse("https://example.com/a/b.txt").unwrap();
        assert_eq!(
            (url.secure, url.host, url.port, url.path),
            (true, "example.com", 443, "/a/b.txt")
        );
        let url = Url::parse("http://127.0.0.1:8080/x").unwrap();
        assert_eq!((url.secure, url.port), (false, 8080));
        for bad in [
            "http://example.com/x",
            "http://127.0.0.1.example.com/x",
            "ftp://example.com/x",
            "file:///C:/x",
            "https://example.com",
            "https:///x",
            "example.com/x",
        ] {
            assert_eq!(Url::parse(bad), None, "{bad}");
        }
    }
}
