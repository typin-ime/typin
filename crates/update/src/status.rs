//! 上次檢查更新的結果，由更新程序寫、設定介面讀。

use std::io;
use std::path::Path;

const FILE: &str = "status.txt";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// 已經是最新的。
    UpToDate,
    /// 裝了新的資料。
    Updated,
    /// 連不上，或下載到一半斷了。
    Offline,
    /// 下載到的東西沒通過驗證，沒有使用。
    Rejected,
    /// 新的資料要新版程式才能用。
    NeedsNewerProgram,
    /// 存不進這台電腦。
    NotSaved,
}

impl Outcome {
    const ALL: [(Self, &str); 6] = [
        (Self::UpToDate, "up-to-date"),
        (Self::Updated, "updated"),
        (Self::Offline, "offline"),
        (Self::Rejected, "rejected"),
        (Self::NeedsNewerProgram, "needs-newer-program"),
        (Self::NotSaved, "not-saved"),
    ];

    pub fn id(self) -> &'static str {
        let found = Self::ALL.iter().find(|(outcome, _)| *outcome == self);
        found.expect("every outcome is listed").1
    }

    fn from_id(id: &str) -> Option<Self> {
        let found = Self::ALL.iter().find(|(_, name)| *name == id);
        found.map(|&(outcome, _)| outcome)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    /// 什麼時候檢查的，Unix 秒數。
    pub checked: u64,
    pub outcome: Outcome,
}

impl Status {
    /// 沒檢查過或讀不懂時是 `None`。
    pub fn read(updates: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(updates.join(FILE)).ok()?;
        let (checked, outcome) = text.trim().split_once(' ')?;
        Some(Self {
            checked: checked.parse().ok()?,
            outcome: Outcome::from_id(outcome)?,
        })
    }

    pub fn write(self, updates: &Path) -> io::Result<()> {
        std::fs::create_dir_all(updates)?;
        let text = format!("{} {}\n", self.checked, self.outcome.id());
        std::fs::write(updates.join(FILE), text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_written_is_read_back() {
        let dir = std::env::temp_dir().join(format!("typin-status-{}", std::process::id()));
        assert_eq!(Status::read(&dir), None);
        for (outcome, _) in Outcome::ALL {
            let status = Status {
                checked: 1_798_243_200,
                outcome,
            };
            status.write(&dir).unwrap();
            assert_eq!(Status::read(&dir), Some(status));
        }
        std::fs::write(dir.join(FILE), "昨天 不知道").unwrap();
        assert_eq!(Status::read(&dir), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
