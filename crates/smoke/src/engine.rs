//! 測試用的引擎程序：開著 `--trace`、用空的使用者詞庫，紀錄寫到輸出資料夾。
//!
//! 薄殼一律連這個登入工作階段的 pipe，所以先停掉原本的引擎，再搶先啟動自己的。測完結束它，
//! 使用者的程式在下一個按鍵時會自己把正常的引擎叫回來。

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use ime_protocol::client::{Client, Handshake, pipe_name};

pub struct Engine {
    child: Child,
    log: PathBuf,
}

impl Engine {
    /// 每個宿主各用一個新的引擎與空的使用者詞庫，前一個宿主的選字才不會影響下一個。
    pub fn start(exe: &Path, out: &Path, host: &str) -> Result<Self, String> {
        let log_path = out.join(format!("{host}-engine.log"));
        // 別的程式可能搶先把正常的引擎叫回來，這時我們的會立刻正常結束，再試一次。
        for _ in 0..10 {
            // 沒有引擎在跑時 taskkill 會失敗，不要緊。
            let _ = Command::new("taskkill")
                .args(["/IM", "ime-engine.exe", "/F"])
                .output();
            let log =
                File::create(&log_path).map_err(|e| format!("{}: {e}", log_path.display()))?;
            let mut engine = Command::new(exe)
                .arg("--trace")
                .arg("--user-dict")
                .arg(out.join(format!("{host}-user_dict.txt")))
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(log)
                .spawn()
                .map(|child| Self {
                    child,
                    log: log_path.clone(),
                })
                .map_err(|e| format!("{}: {e}", exe.display()))?;
            std::thread::sleep(Duration::from_millis(500));
            match engine.child.try_wait().map_err(|e| e.to_string())? {
                None => {
                    engine.greet()?;
                    return Ok(engine);
                }
                Some(status) if status.success() => continue,
                Some(_) => {
                    let log = std::fs::read_to_string(&log_path).unwrap_or_default();
                    return Err(format!("引擎一啟動就結束：{}", log.trim()));
                }
            }
        }
        Err("別的程式一直搶先啟動引擎".into())
    }

    /// 引擎從啟動到現在都沒出過事。它當掉時薄殼會自己啟動正常的引擎，打字看起來一切正常，
    /// 所以要另外檢查。
    pub fn check(&mut self) -> Result<(), String> {
        if let Some(status) = self.child.try_wait().map_err(|e| e.to_string())? {
            return Err(format!("引擎中途結束了（{status}）"));
        }
        // 一條連線的執行緒 panic 時，引擎程序還活著。
        let log = std::fs::read_to_string(&self.log).map_err(|e| format!("讀不到引擎紀錄：{e}"))?;
        match log.lines().find(|l| l.contains("panicked at")) {
            Some(line) => Err(format!("引擎 panic：{line}")),
            None => Ok(()),
        }
    }

    /// 確認引擎載好詞庫、協定版本相符。
    fn greet(&self) -> Result<(), String> {
        let handshake = Client::connect(&pipe_name(), Duration::from_secs(5))
            .and_then(|mut c| c.handshake())
            .map_err(|e| format!("連不上測試用的引擎：{e}"))?;
        match handshake {
            Handshake::Ready { .. } => Ok(()),
            Handshake::Mismatch { .. } => {
                Err("安裝的引擎和這份原始碼的協定版本不同，請重新安裝".into())
            }
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
