//! 把程式檔裝進電腦的那一步。安裝視窗只認得這個介面，不知道背後是 MSI 還是演練。

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;

/// 沒有裝成或移除成的原因。不管是哪一種，電腦都已經恢復成原本的樣子。
#[derive(Debug, PartialEq, Eq)]
pub enum Stopped {
    /// 使用者按了停止。
    Cancelled,
    /// 給使用者看的一句話，說明發生什麼事。
    Failed(String),
}

pub trait Package: Send + Sync {
    /// 這台電腦已經裝過，這次是更新。
    fn installed(&self) -> bool;

    /// 裝好才回傳。`progress` 是 0 到 1；`stop` 變成 `true` 時停下來並復原。
    fn install(&self, progress: &dyn Fn(f64), stop: &AtomicBool) -> Result<(), Stopped>;
}

/// 裝在這台電腦上的程式。移除的視窗只認得這個介面。
pub trait Program: Send + Sync {
    /// 移除完才回傳；不動使用者的詞和設定。
    fn remove(&self, progress: &dyn Fn(f64)) -> Result<(), Stopped>;
}

/// 安裝檔裡沒有程式檔。
pub struct Missing;

impl Package for Missing {
    fn installed(&self) -> bool {
        false
    }

    fn install(&self, _: &dyn Fn(f64), _: &AtomicBool) -> Result<(), Stopped> {
        Err(Stopped::Failed("這個安裝檔不完整，請重新下載一次。".into()))
    }
}

/// 演練：走過每一步，不裝也不移除任何程式檔。看畫面和測試用。
pub struct Rehearsal {
    pub installed: bool,
    /// 做到一半失敗。
    pub fails: bool,
    /// 每一格進度停多久，總共 20 格。
    pub pace: Duration,
}

impl Package for Rehearsal {
    fn installed(&self) -> bool {
        self.installed
    }

    fn install(&self, progress: &dyn Fn(f64), stop: &AtomicBool) -> Result<(), Stopped> {
        for step in 1..=20 {
            std::thread::sleep(self.pace);
            if stop.load(Relaxed) {
                return Err(Stopped::Cancelled);
            }
            if self.fails && step > 10 {
                return Err(Stopped::Failed("Windows 詢問時沒有按「是」。".into()));
            }
            progress(f64::from(step) / 20.0);
        }
        Ok(())
    }
}

impl Program for Rehearsal {
    fn remove(&self, progress: &dyn Fn(f64)) -> Result<(), Stopped> {
        self.install(progress, &AtomicBool::new(false))
    }
}
