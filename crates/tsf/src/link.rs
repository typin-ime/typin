//! 薄殼與引擎程序之間的連線：找不到引擎就啟動它、握手、轉送按鍵。
//!
//! 任何錯誤（連不上、版本不符、引擎中途結束）都讓連線進入停用狀態：之後的按鍵一律交還宿主，
//! 宿主照常能打英文。自動重啟與逾時屬於後續 ticket。

use std::io;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use ime_protocol::client::{Client, Handshake, pipe_name};
use ime_protocol::{Effect, KeyEvent, Request, Response};

/// 每個文字服務實例只用一個輸入情境。
const CONTEXT: u32 = 1;
const ENGINE_EXE: &str = "ime-engine.exe";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
/// 剛啟動的引擎要載入詞庫，給它一點時間建立 pipe。
const SPAWN_WAIT: Duration = Duration::from_secs(3);

pub enum Link {
    Ready(Client),
    /// 引擎版本不同，或連不上。中文停用，按鍵交還宿主。
    Off,
}

impl Link {
    /// 連上這個工作階段的引擎；還沒有引擎時從 `dir` 啟動一個。
    pub fn connect(dir: &Path) -> Self {
        match open(dir).and_then(greet) {
            Ok(Some(client)) => Self::Ready(client),
            Ok(None) | Err(_) => Self::Off,
        }
    }

    pub fn test_key(&mut self, event: KeyEvent) -> bool {
        let req = Request::TestKey {
            context: CONTEXT,
            event,
        };
        matches!(self.call(&req), Some(Response::TestKey { accepted: true }))
    }

    /// 回傳 `None` 表示這個鍵交還宿主。
    pub fn key(&mut self, event: KeyEvent) -> Option<Vec<Effect>> {
        let req = Request::Key {
            context: CONTEXT,
            event,
        };
        match self.call(&req) {
            Some(Response::Effects(effects)) if !effects.contains(&Effect::PassThrough) => {
                Some(effects)
            }
            _ => None,
        }
    }

    /// 丟掉引擎端的組字區（宿主結束了組字）。
    pub fn reset(&mut self) {
        self.call(&Request::Reset { context: CONTEXT });
    }

    fn call(&mut self, req: &Request) -> Option<Response> {
        let Self::Ready(client) = self else {
            return None;
        };
        match client.call(req) {
            Ok(Response::Error(_)) | Err(_) => {
                *self = Self::Off;
                None
            }
            Ok(resp) => Some(resp),
        }
    }
}

fn open(dir: &Path) -> io::Result<Client> {
    let name = pipe_name();
    if let Ok(client) = Client::connect(&name, Duration::ZERO) {
        return Ok(client);
    }
    spawn(&dir.join(ENGINE_EXE))?;
    Client::connect(&name, SPAWN_WAIT)
}

/// 握手並建立輸入情境；版本不符時回傳 `None`。
fn greet(mut client: Client) -> io::Result<Option<Client>> {
    match client.handshake()? {
        Handshake::Ready { .. } => {}
        Handshake::Mismatch { .. } => return Ok(None),
    }
    match client.call(&Request::CreateContext { context: CONTEXT })? {
        Response::Ok => Ok(Some(client)),
        other => Err(io::Error::other(format!("CreateContext: {other:?}"))),
    }
}

/// 啟動引擎。它要比宿主活得久，所以盡量脫離宿主的 job；不允許脫離時退而求其次。
/// 同一工作階段已有引擎時，新的那個會自己結束。
fn spawn(exe: &Path) -> io::Result<()> {
    let start = |flags: u32| {
        Command::new(exe)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(flags)
            .spawn()
    };
    start(CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB)
        .or_else(|_| start(CREATE_NO_WINDOW))
        .map(drop)
}
