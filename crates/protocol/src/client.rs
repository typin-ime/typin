//! 引擎的 named pipe 位置與客戶端。

use std::fs::{File, OpenOptions};
use std::io;
use std::thread;
use std::time::{Duration, Instant};

use crate::{Request, Response, VERSION, recv_response, send_request};

const ERROR_FILE_NOT_FOUND: i32 = 2;
const ERROR_PIPE_BUSY: i32 = 231;

/// 目前使用者工作階段的引擎 pipe 名稱。每個工作階段（同一台機器上的每次登入）一個引擎。
pub fn pipe_name() -> String {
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
    pipe: File,
}

impl Client {
    /// 連上 `name` 的引擎。引擎還沒建立 pipe 或所有實例都忙時，在 `timeout` 內重試。
    pub fn connect(name: &str, timeout: Duration) -> io::Result<Self> {
        let deadline = Instant::now() + timeout;
        loop {
            match OpenOptions::new().read(true).write(true).open(name) {
                Ok(pipe) => return Ok(Self { pipe }),
                Err(e)
                    if matches!(
                        e.raw_os_error(),
                        Some(ERROR_FILE_NOT_FOUND | ERROR_PIPE_BUSY)
                    ) && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(1));
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// 送出一個請求並等回應。
    pub fn call(&mut self, req: &Request) -> io::Result<Response> {
        send_request(&mut self.pipe, req)?;
        recv_response(&mut self.pipe)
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
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(err.raw_os_error(), Some(ERROR_FILE_NOT_FOUND));
    }
}
