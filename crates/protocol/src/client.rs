//! 引擎的 named pipe 位置與客戶端。
//!
//! 以 `FILE_FLAG_OVERLAPPED` 開啟管線，讓每次請求都能設上限（預設由呼叫端決定，薄殼用
//! 50 ms）；引擎卡住時在上限內取消 I/O 並回傳 `TimedOut`，不拖垮宿主。

use std::io::{self, Read, Write};
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_PIPE_BUSY, GENERIC_READ,
    GENERIC_WRITE, GetLastError, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, OPEN_EXISTING, ReadFile, WriteFile,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Threading::{
    CreateEventW, INFINITE, ResetEvent, WaitForSingleObject,
};

use crate::{ModelState, Request, Response, VERSION, recv_response, send_request};

static TEST_PIPE: OnceLock<String> = OnceLock::new();

/// 測試用：這個程序的 [`pipe_name`] 從此改成 `name`，不會連上使用者正在用的引擎。
#[doc(hidden)]
pub fn use_pipe_for_tests(name: String) {
    TEST_PIPE.set(name).expect("只能設一次");
}

/// 目前使用者工作階段的引擎 pipe 名稱。每個工作階段（同一台機器上的每次登入）一個引擎。
pub fn pipe_name() -> String {
    if let Some(name) = TEST_PIPE.get() {
        return name.clone();
    }
    format!(r"\\.\pipe\typin-engine-{}", session_id())
}

fn session_id() -> u32 {
    use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    let mut session = 0u32;
    // SAFETY: 只寫入 `session` 這個區域變數。
    let ok = unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) };
    if ok == 0 { 0 } else { session }
}

fn wide_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 握手結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Handshake {
    /// 版本相同，可以開始送按鍵。
    Ready { engine: String },
    /// 版本不同；引擎會關閉連線，客戶端應停用中文並把按鍵交還宿主。
    Mismatch { engine_version: u32 },
}

/// 與引擎的一條連線。請求與回應一問一答，同一時間只能有一個請求在路上。
#[derive(Debug)]
pub struct Client {
    pipe: HANDLE,
    event: HANDLE,
    timeout: Option<Duration>,
}

// SAFETY: `Client` 獨佔這兩個 Win32 handle，只在 `&mut self` 呼叫期間使用，Drop 時關閉。
unsafe impl Send for Client {}

impl Drop for Client {
    fn drop(&mut self) {
        // SAFETY: 兩個 handle 都是建構時成功取得的，且只關閉一次。
        unsafe {
            CloseHandle(self.event);
            CloseHandle(self.pipe);
        }
    }
}

impl Client {
    /// 連上 `name` 的引擎。引擎還沒建立 pipe 或所有實例都忙時，在 `timeout` 內重試。
    pub fn connect(name: &str, timeout: Duration) -> io::Result<Self> {
        let wide = wide_z(name);
        let deadline = Instant::now() + timeout;
        let pipe = loop {
            // SAFETY: `wide` 以 NUL 結尾，只開啟既有 named pipe。
            let handle = unsafe {
                CreateFileW(
                    wide.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED,
                    null_mut(),
                )
            };
            if handle != INVALID_HANDLE_VALUE {
                break handle;
            }
            let err = io::Error::last_os_error();
            let code = err.raw_os_error().map(|c| c as u32);
            if matches!(code, Some(ERROR_FILE_NOT_FOUND | ERROR_PIPE_BUSY))
                && Instant::now() < deadline
            {
                thread::sleep(Duration::from_millis(1));
                continue;
            }
            return Err(err);
        };
        // SAFETY: 建立給 overlapped I/O 使用的 manual-reset event。
        let event = unsafe { CreateEventW(null(), 1, 0, null()) };
        if event.is_null() {
            let err = io::Error::last_os_error();
            // SAFETY: `pipe` 是上面剛開啟的有效 handle。
            unsafe { CloseHandle(pipe) };
            return Err(err);
        }
        Ok(Self {
            pipe,
            event,
            timeout: None,
        })
    }

    /// 設定每次請求（送出加等候回應）的時間上限；`None` 表示不限時間。
    pub fn with_timeout(mut self, timeout: Option<Duration>) -> Self {
        self.set_timeout(timeout);
        self
    }

    /// 同 [`with_timeout`](Self::with_timeout)，從下一個請求開始。
    pub fn set_timeout(&mut self, timeout: Option<Duration>) {
        self.timeout = timeout;
    }

    /// 送出一個請求並等回應；若設了時間上限且超時，取消未完成的 I/O 並回傳 `TimedOut`。
    /// 逾時後管線可能殘留未讀完的位元組，呼叫端應關閉並重連，不要繼續重用同一條連線。
    pub fn call(&mut self, req: &Request) -> io::Result<Response> {
        let deadline = self.timeout.map(|t| Instant::now() + t);
        let mut io = DeadlineIo {
            client: self,
            deadline,
        };
        send_request(&mut io, req)?;
        recv_response(&mut io)
    }

    /// 交換協定版本。每條連線的第一個請求必須是這個。
    pub fn handshake(&mut self) -> io::Result<Handshake> {
        match self.call(&Request::Hello { version: VERSION })? {
            Response::Hello { version, engine } if version == VERSION => {
                Ok(Handshake::Ready { engine })
            }
            Response::Hello { version, .. } => Ok(Handshake::Mismatch {
                engine_version: version,
            }),
            other => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unexpected handshake response: {other:?}"),
            )),
        }
    }

    fn write_some(&mut self, buf: &[u8], deadline: Option<Instant>) -> io::Result<usize> {
        let chunk = buf.len().min(u32::MAX as usize) as u32;
        let mut ov = self.overlapped();
        // SAFETY: `FILE_FLAG_OVERLAPPED` 傳 `null_mut()`，改由 `GetOverlappedResult` 取回位元組數；
        // `buf` 與 `ov` 在 `wait_overlapped` 結束前都有效。
        let ok = unsafe { WriteFile(self.pipe, buf.as_ptr(), chunk, null_mut(), &mut ov) };
        let n = if ok != 0 {
            self.overlapped_bytes(&mut ov)?
        } else {
            // SAFETY: 剛呼叫完 WriteFile。
            let err = unsafe { GetLastError() };
            if err != ERROR_IO_PENDING {
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            self.wait_overlapped(&mut ov, deadline)?
        };
        Ok(n as usize)
    }

    fn read_some(&mut self, buf: &mut [u8], deadline: Option<Instant>) -> io::Result<usize> {
        let chunk = buf.len().min(u32::MAX as usize) as u32;
        let mut ov = self.overlapped();
        // SAFETY: `FILE_FLAG_OVERLAPPED` 傳 `null_mut()`，改由 `GetOverlappedResult` 取回位元組數；
        // `buf` 與 `ov` 在 `wait_overlapped` 結束前都有效。
        let ok = unsafe { ReadFile(self.pipe, buf.as_mut_ptr(), chunk, null_mut(), &mut ov) };
        let n = if ok != 0 {
            self.overlapped_bytes(&mut ov)?
        } else {
            // SAFETY: 剛呼叫完 ReadFile。
            let err = unsafe { GetLastError() };
            if err != ERROR_IO_PENDING {
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            self.wait_overlapped(&mut ov, deadline)?
        };
        Ok(n as usize)
    }

    fn overlapped(&self) -> OVERLAPPED {
        // SAFETY: 每次重用 manual-reset event 前先重設，避免殘留 signaled 狀態。
        unsafe { ResetEvent(self.event) };
        let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
        ov.hEvent = self.event;
        ov
    }

    fn overlapped_bytes(&self, ov: &mut OVERLAPPED) -> io::Result<u32> {
        let mut transferred = 0u32;
        // SAFETY: 操作已完成或 event 已觸發，取回本次 overlapped I/O 的位元組數。
        let ok = unsafe { GetOverlappedResult(self.pipe, ov, &mut transferred, 0) };
        if ok != 0 {
            Ok(transferred)
        } else {
            Err(io::Error::last_os_error())
        }
    }

    fn wait_overlapped(&self, ov: &mut OVERLAPPED, deadline: Option<Instant>) -> io::Result<u32> {
        let wait_ms = match deadline {
            None => INFINITE,
            Some(d) => d
                .saturating_duration_since(Instant::now())
                .as_millis()
                .min(u32::MAX as u128 - 1) as u32,
        };
        // SAFETY: `self.event` 是有效 event handle。
        let waited = unsafe { WaitForSingleObject(self.event, wait_ms) };
        if waited == WAIT_OBJECT_0 {
            return self.overlapped_bytes(ov);
        }
        // 先保留錯誤碼，避免底下的 CancelIoEx / GetOverlappedResult 覆蓋 GetLastError。
        let wait_err = if waited == WAIT_TIMEOUT {
            io::Error::new(io::ErrorKind::TimedOut, "engine response timed out")
        } else {
            io::Error::last_os_error()
        };
        // 取消這次 I/O 並等到核心真正釋放 `ov` 才能返回，避免返回後核心還在寫入堆疊。
        // SAFETY: `self.pipe` 與 `ov` 有效。
        unsafe {
            CancelIoEx(self.pipe, ov);
            let mut transferred = 0u32;
            let _ = GetOverlappedResult(self.pipe, ov, &mut transferred, 1);
        }
        Err(wait_err)
    }
}

/// 請 `pipe` 上的引擎重新讀取主題詞庫、學習紀錄與更新過的資料。引擎沒在跑時是
/// [`io::ErrorKind::NotFound`]：不必通知，它啟動時會讀到新的。
pub fn reload(pipe: &str) -> io::Result<()> {
    match ask(pipe, &Request::Reload)? {
        Response::Ok => Ok(()),
        other => Err(io::Error::other(format!("{other:?}"))),
    }
}

/// 問 `pipe` 上的引擎選字模型能不能用。引擎沒在跑時是 [`io::ErrorKind::NotFound`]。
pub fn model_state(pipe: &str) -> io::Result<ModelState> {
    match ask(pipe, &Request::Model)? {
        Response::Model(state) => Ok(state),
        other => Err(io::Error::other(format!("{other:?}"))),
    }
}

/// 開一條連線，只問一件不需要輸入情境的事。
fn ask(pipe: &str, request: &Request) -> io::Result<Response> {
    // 重新讀取時，引擎會先讀完檔案才回應，所以等久一點。
    let mut client = Client::connect(pipe, Duration::from_millis(100))?
        .with_timeout(Some(Duration::from_secs(5)));
    match client.handshake()? {
        Handshake::Ready { .. } => client.call(request),
        other => Err(io::Error::other(format!("{other:?}"))),
    }
}

struct DeadlineIo<'a> {
    client: &'a mut Client,
    deadline: Option<Instant>,
}

impl Read for DeadlineIo<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.client.read_some(buf, self.deadline)
    }
}

impl Write for DeadlineIo<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.client.write_some(buf, self.deadline)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
        PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };

    #[test]
    fn pipe_name_is_per_session() {
        let name = pipe_name();
        assert!(name.starts_with(r"\\.\pipe\typin-engine-"), "{name}");
        assert!(
            name.rsplit('-').next().unwrap().parse::<u32>().is_ok(),
            "{name}"
        );
    }

    #[test]
    fn connect_gives_up_after_timeout() {
        let err = Client::connect(
            r"\\.\pipe\typin-test-nobody-listens",
            Duration::from_millis(20),
        )
        .unwrap_err();
        assert_eq!(err.raw_os_error(), Some(ERROR_FILE_NOT_FOUND as i32));
    }

    #[test]
    fn call_times_out_when_engine_stalls() {
        let name = format!(r"\\.\pipe\typin-test-stall-{}", std::process::id());
        let wide = wide_z(&name);
        // SAFETY: 建立測試用 named pipe，接上連線後刻意不回資料模擬引擎卡住。
        let server = unsafe {
            CreateNamedPipeW(
                wide.as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                PIPE_UNLIMITED_INSTANCES,
                4096,
                4096,
                0,
                null(),
            )
        };
        assert_ne!(server, INVALID_HANDLE_VALUE);
        let server_addr = server as usize;
        let accept = thread::spawn(move || {
            let h = server_addr as HANDLE;
            // SAFETY: 測試用 pipe handle。
            unsafe {
                ConnectNamedPipe(h, null_mut());
            }
            // 等客戶端超時結束後再關管線。
            thread::sleep(Duration::from_millis(250));
            unsafe {
                CloseHandle(h);
            }
        });

        let mut client = Client::connect(&name, Duration::from_secs(2))
            .unwrap()
            .with_timeout(Some(Duration::from_millis(50)));
        let start = Instant::now();
        let err = client
            .call(&Request::Hello { version: VERSION })
            .unwrap_err();
        let elapsed = start.elapsed();

        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(
            elapsed < Duration::from_millis(200),
            "timeout took too long: {elapsed:?}"
        );
        drop(client);
        accept.join().unwrap();
    }
}
