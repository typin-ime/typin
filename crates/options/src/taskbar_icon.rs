//! 工作列的輸入法圖示。註冊時登記的是使用者自己資料夾裡的一個檔案，換圖示就是換檔案，
//! 不需要系統管理員權限，也不影響其他使用者。檔案總管在切換輸入法時重讀它。
//!
//! 檔案不能有不存在的空檔：檔案總管只要一次讀不到，就改顯示「繁體」，補回檔案也要等重新登入
//! （或重新啟動檔案總管）才恢復。所以安裝時先放好，換圖示時直接取代。

use std::io;
use std::path::Path;

/// 註冊到 TSF 設定檔的圖示路徑，由檔案總管依使用者展開。
pub const REGISTERED_PATH: &str = r"%APPDATA%\Typin\taskbar.ico";

/// 內建的款式。加一款：在 `icons/` 放檔案，這裡加一項，設定介面的清單也加一項。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TaskbarIcon {
    #[default]
    Zhuyin,
    ToneFace,
}

impl TaskbarIcon {
    pub const ALL: [Self; 2] = [Self::Zhuyin, Self::ToneFace];

    /// 登錄值與設定介面用的名稱。
    pub fn id(self) -> &'static str {
        match self {
            Self::Zhuyin => "zhuyin",
            Self::ToneFace => "tone-face",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|icon| icon.id() == id)
    }

    fn ico(self) -> &'static [u8] {
        match self {
            Self::Zhuyin => include_bytes!("../icons/zhuyin.ico"),
            Self::ToneFace => include_bytes!("../icons/tone-face.ico"),
        }
    }

    /// 把圖示寫到 `path`。先寫暫存檔再換上，檔案總管不會讀到寫一半的檔案。
    pub fn write(self, path: &Path) -> io::Result<()> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let temp = path.with_extension(format!("ico.{}", std::process::id()));
        let written = std::fs::write(&temp, self.ico()).and_then(|()| std::fs::rename(&temp, path));
        if written.is_err() {
            let _ = std::fs::remove_file(&temp);
        }
        written
    }

    /// 檔案不見時補回來；已經有檔案就不動它。
    pub fn restore_missing(self, path: &Path) -> io::Result<()> {
        if path.exists() {
            return Ok(());
        }
        self.write(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_the_chosen_icon_and_restores_only_a_missing_file() {
        let folder = std::env::temp_dir().join(format!("typin-icon-{}", std::process::id()));
        let path = folder.join("new").join("taskbar.ico");

        TaskbarIcon::Zhuyin.restore_missing(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), TaskbarIcon::Zhuyin.ico());
        TaskbarIcon::ToneFace.write(&path).unwrap();
        TaskbarIcon::Zhuyin.restore_missing(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), TaskbarIcon::ToneFace.ico());
        let files = std::fs::read_dir(path.parent().unwrap()).unwrap().count();
        assert_eq!(files, 1, "no temporary file is left behind");

        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn every_icon_has_its_own_id_and_file() {
        for icon in TaskbarIcon::ALL {
            assert_eq!(TaskbarIcon::from_id(icon.id()), Some(icon));
            assert!(icon.ico().starts_with(&[0, 0, 1, 0]), "{icon:?}");
        }
        assert_eq!(TaskbarIcon::from_id("nope"), None);
    }
}
