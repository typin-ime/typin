//! 啟動真的引擎程序、經 named pipe 打字的測試工具，`seam_b` 與 `resources` 共用。
#![allow(dead_code)] // 每個測試檔各編一份，用不到的部分不同。

use std::path::Path;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use ime_protocol::client::{Client, Handshake};
use ime_protocol::{Effect, Key, KeyEvent, Request, Response};

pub const CONTEXT: u32 = 1;

pub fn unique(kind: &str) -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    format!(
        "typin-test-{kind}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// 測試結束時一定收掉的引擎程序。
pub struct Engine {
    pub child: Child,
    pub pipe: String,
}

impl Engine {
    pub fn start(dict: &Path) -> Self {
        let user_dict = std::env::temp_dir().join(format!("{}.txt", unique("user-dict")));
        Self::start_with_user_dict(dict, &user_dict)
    }

    pub fn start_with_user_dict(dict: &Path, user_dict: &Path) -> Self {
        let pipe = format!(r"\\.\pipe\{}", unique("engine"));
        let child = spawn(dict, user_dict, &pipe);
        Self { child, pipe }
    }

    pub fn connect(&self) -> Client {
        Client::connect(&self.pipe, Duration::from_secs(10)).expect("engine did not come up")
    }

    /// 連上、握手、建立一個輸入情境。
    pub fn session(&self) -> Client {
        let mut c = self.connect();
        assert!(matches!(c.handshake().unwrap(), Handshake::Ready { .. }));
        assert_eq!(
            c.call(&Request::CreateContext { context: CONTEXT })
                .unwrap(),
            Response::Ok
        );
        c
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn spawn(dict: &Path, user_dict: &Path, pipe: &str) -> Child {
    command(dict, user_dict, pipe).spawn().unwrap()
}

pub fn command(dict: &Path, user_dict: &Path, pipe: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ime-engine"));
    command
        .arg("--dict")
        .arg(dict)
        .arg("--user-dict")
        .arg(user_dict)
        .arg("--pipe")
        .arg(pipe);
    command
}

pub fn key(c: &mut Client, key: Key) -> Vec<Effect> {
    key_event(c, KeyEvent::plain(key))
}

pub fn key_event(c: &mut Client, event: KeyEvent) -> Vec<Effect> {
    match c
        .call(&Request::Key {
            context: CONTEXT,
            event,
        })
        .unwrap()
    {
        Response::Effects(e) => e,
        other => panic!("unexpected response {other:?}"),
    }
}

/// 按鍵字串裡的一個字元是哪個鍵：空白是一聲，換行是 Enter。
pub fn char_key(c: char) -> Key {
    match c {
        ' ' => Key::Space,
        '\n' => Key::Enter,
        c => Key::Char(c),
    }
}

/// 打一串大千按鍵再按 Enter，回傳送出的文字。
pub fn type_sentence(c: &mut Client, keys: &str) -> String {
    for ch in keys.chars() {
        key(c, char_key(ch));
    }
    key(c, Key::Enter)
        .into_iter()
        .filter_map(|e| match e {
            Effect::Commit(t) => Some(t),
            _ => None,
        })
        .collect()
}

pub fn percentile(sorted: &[Duration], p: f64) -> Duration {
    sorted[((sorted.len() - 1) as f64 * p).round() as usize]
}

/// 程序的工作集最高值與私有記憶體（bytes）。
pub fn memory(child: &Child) -> (usize, usize) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    // SAFETY: 全零是合法的計數結構；控制代碼在 `child` 存活期間有效，大小與結構一致。
    unsafe {
        let mut counters: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
        let ok = GetProcessMemoryInfo(
            child.as_raw_handle(),
            (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
            size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        );
        assert_ne!(ok, 0, "GetProcessMemoryInfo 失敗");
        (counters.PeakWorkingSetSize, counters.PrivateUsage)
    }
}
