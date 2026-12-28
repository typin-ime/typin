//! 安裝、更新或移除正在進行的記號：安裝程式寫，TSF 薄殼讀。
//!
//! 薄殼一發現引擎不見就把它叫回來。安裝程式關掉引擎之後要是又被叫起來，就換不掉或刪不掉它的檔案，
//! 移除後會留下資料夾與工作列圖示；所以有這個記號時不啟動引擎。

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows_registry::{Key, LOCAL_MACHINE, Result};

const KEY: &str = r"SOFTWARE\Typin Installing";
const SINCE: &str = "Since";

/// 安裝程式中途當掉、來不及拿掉記號時，過這麼久就不算，才不會一直不能打字。
const LIMIT: Duration = Duration::from_secs(300);

/// 開始。需要系統管理員權限。
pub fn begin() -> Result<()> {
    begin_at(LOCAL_MACHINE, KEY, now())
}

/// 結束；本來就沒有記號也算成功。需要系統管理員權限。
pub fn end() -> Result<()> {
    end_at(LOCAL_MACHINE, KEY)
}

pub fn in_progress() -> bool {
    in_progress_at(LOCAL_MACHINE, KEY, now())
}

fn begin_at(root: &Key, key: &str, now: u64) -> Result<()> {
    // volatile：電腦重新開機後就不見了。
    let key = root.options().write().create().volatile().open(key)?;
    key.set_u64(SINCE, now)
}

fn end_at(root: &Key, key: &str) -> Result<()> {
    if root.open(key).is_err() {
        return Ok(());
    }
    root.remove_tree(key)
}

fn in_progress_at(root: &Key, key: &str, now: u64) -> bool {
    let since = root.open(key).and_then(|key| key.get_u64(SINCE));
    // 時鐘被往回調時，記號會在未來，也不算。
    since.is_ok_and(|since| (since..since + LIMIT.as_secs()).contains(&now))
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.unwrap_or_default().as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_registry::CURRENT_USER;

    #[test]
    fn the_mark_lasts_until_the_end_or_the_limit() {
        let key = format!(r"Software\typin-test-installing-{}", std::process::id());
        let during = |now| in_progress_at(CURRENT_USER, &key, now);
        assert!(!during(1000));
        begin_at(CURRENT_USER, &key, 1000).unwrap();
        assert!(during(1000));
        assert!(during(1299));
        assert!(!during(1300), "安裝程式當掉了");
        assert!(!during(999), "時鐘往回調");
        begin_at(CURRENT_USER, &key, 2000).unwrap();
        assert!(during(2000), "再開始一次");
        end_at(CURRENT_USER, &key).unwrap();
        assert!(!during(2000));
        end_at(CURRENT_USER, &key).unwrap();
    }
}
