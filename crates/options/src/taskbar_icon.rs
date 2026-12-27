//! 工作列的輸入法圖示。註冊時登記的是使用者自己資料夾裡的一個檔案，換圖示就是換檔案，
//! 不需要系統管理員權限，也不影響其他使用者。檔案總管在切換輸入法時重讀它。
//!
//! 檔案不能有不存在的空檔：檔案總管只要一次讀不到，就改顯示「繁體」，補回檔案也要等重新登入
//! （或重新啟動檔案總管）才恢復。所以安裝時先放好，換圖示時直接取代。

use std::io;
use std::path::Path;

use windows_registry::{CURRENT_USER, Key};
use windows_sys::Win32::System::Registry::{REG_NOTIFY_CHANGE_LAST_SET, RegNotifyChangeKeyValue};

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

    /// `dark` 是工作列的底色。圖示檔不會自己跟著深淺色變，所以「ㄅ」有兩個檔案；聲調臉有自己的底色，
    /// 用同一個就好。
    fn ico(self, dark: bool) -> &'static [u8] {
        match self {
            Self::Zhuyin if dark => include_bytes!("../icons/zhuyin-dark.ico"),
            Self::Zhuyin => include_bytes!("../icons/zhuyin-light.ico"),
            Self::ToneFace => include_bytes!("../icons/tone-face.ico"),
        }
    }

    /// 把圖示寫到 `path`。先寫暫存檔再換上，檔案總管不會讀到寫一半的檔案。
    pub fn write(self, path: &Path) -> io::Result<()> {
        self.write_for(path, taskbar_is_dark())
    }

    fn write_for(self, path: &Path, dark: bool) -> io::Result<()> {
        let ico = self.ico(dark);
        if std::fs::read(path).is_ok_and(|now| now == ico) {
            return Ok(());
        }
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let temp = path.with_extension(format!("ico.{}", std::process::id()));
        let written = std::fs::write(&temp, ico).and_then(|()| std::fs::rename(&temp, path));
        if written.is_err() {
            let _ = std::fs::remove_file(&temp);
        }
        written
    }
}

/// 登錄機碼：Windows「選擇您的預設 Windows 模式」。
fn theme() -> io::Result<Key> {
    let key = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
    Ok(CURRENT_USER.open(key)?)
}

/// 工作列是不是深色。
pub fn taskbar_is_dark() -> bool {
    theme().is_ok_and(|key| {
        key.get_u32("SystemUsesLightTheme")
            .is_ok_and(|light| light == 0)
    })
}

/// 等到 Windows 的深淺色改了才回傳。
pub fn wait_for_theme_change() -> io::Result<()> {
    let key = theme()?;
    // SAFETY: `key` 活到呼叫結束；沒有給事件，所以有變動才回來。
    let result = unsafe {
        RegNotifyChangeKeyValue(
            key.as_raw(),
            0,
            REG_NOTIFY_CHANGE_LAST_SET,
            std::ptr::null_mut(),
            0,
        )
    };
    if result != 0 {
        return Err(io::Error::from_raw_os_error(result as i32));
    }
    // 切換時一次改好幾個值，第一個改了就會回來，等其他的也寫完。
    std::thread::sleep(std::time::Duration::from_millis(500));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_the_chosen_icon_for_the_colour_of_the_taskbar() {
        let folder = std::env::temp_dir().join(format!("typin-icon-{}", std::process::id()));
        let path = folder.join("new").join("taskbar.ico");

        let now = || std::fs::read(&path).unwrap();
        TaskbarIcon::Zhuyin.write_for(&path, true).unwrap();
        assert_eq!(now(), TaskbarIcon::Zhuyin.ico(true));
        TaskbarIcon::Zhuyin.write_for(&path, false).unwrap();
        assert_eq!(now(), TaskbarIcon::Zhuyin.ico(false));
        assert_ne!(now(), TaskbarIcon::Zhuyin.ico(true));
        TaskbarIcon::ToneFace.write(&path).unwrap();
        assert_eq!(now(), TaskbarIcon::ToneFace.ico(true));
        let files = std::fs::read_dir(path.parent().unwrap()).unwrap().count();
        assert_eq!(files, 1, "no temporary file is left behind");

        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn every_icon_has_its_own_id_and_file() {
        for icon in TaskbarIcon::ALL {
            assert_eq!(TaskbarIcon::from_id(icon.id()), Some(icon));
            for dark in [true, false] {
                assert!(icon.ico(dark).starts_with(&[0, 0, 1, 0]), "{icon:?}");
            }
        }
        assert_eq!(TaskbarIcon::from_id("nope"), None);
    }
}
