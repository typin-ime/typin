//! 工作列上的三個圖示：中文、英文與輸入法（D52）。中文和英文由薄殼在打字的程式裡畫；輸入法的是檔案。
//!
//! 註冊時登記的是使用者自己資料夾裡的一個檔案，換圖示就是換檔案，
//! 不需要系統管理員權限，也不影響其他使用者。檔案總管在切換輸入法時重讀它。
//!
//! 檔案不能有不存在的空檔：檔案總管只要一次讀不到，就改顯示「繁體」，補回檔案也要等重新登入
//! （或重新啟動檔案總管）才恢復。所以安裝時先放好，換圖示時直接取代。

use std::borrow::Cow;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use windows_registry::{CURRENT_USER, Key};
use windows_sys::Win32::System::Registry::{REG_NOTIFY_CHANGE_LAST_SET, RegNotifyChangeKeyValue};

/// 註冊到 TSF 設定檔的圖示路徑，由檔案總管依使用者展開。
pub const REGISTERED_PATH: &str = r"%APPDATA%\Typin\taskbar.ico";

/// 一張圖示。加一張：這裡加一項，`ime-tsf` 的 `icon` 加畫法，設定介面的清單也加一項。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Icon {
    Chinese,
    English,
    Zhuyin,
    ToneFace,
    Dog,
    SleepyDog,
    Cat,
    SleepingCat,
    Boba,
    EmptyBoba,
    /// 匯入的圖片，格式見 `ime-tsf` 的 `icon`。
    Picture(PathBuf),
}

const PICTURE: &str = "picture:";

impl Icon {
    pub const BUILT_IN: [Self; 10] = [
        Self::Chinese,
        Self::English,
        Self::Zhuyin,
        Self::ToneFace,
        Self::Dog,
        Self::SleepyDog,
        Self::Cat,
        Self::SleepingCat,
        Self::Boba,
        Self::EmptyBoba,
    ];

    /// 登錄值與設定介面用的寫法；認不得時是 `None`。
    pub fn parse(text: &str) -> Option<Self> {
        if let Some(path) = text.strip_prefix(PICTURE) {
            let path = PathBuf::from(path);
            return path.is_absolute().then_some(Self::Picture(path));
        }
        Self::BUILT_IN
            .into_iter()
            .find(|icon| icon.to_string() == text)
    }

    /// 隨程式附上的圖示檔；沒有的由設定程式畫好，見 [`save_drawn`]。`dark` 是工作列的底色：
    /// 圖示檔不會自己跟著深淺色變，所以「ㄅ」有兩個檔案；聲調臉有自己的底色，用同一個就好。
    fn bundled(&self, dark: bool) -> Option<&'static [u8]> {
        match self {
            Self::Zhuyin => Some(zhuyin(dark)),
            Self::ToneFace => Some(include_bytes!("../icons/tone-face.ico")),
            _ => None,
        }
    }

    pub fn is_bundled(&self) -> bool {
        self.bundled(false).is_some()
    }

    /// 把輸入法圖示寫到 `path`，用現在的工作列看得清楚的那一個。
    pub fn write(&self, path: &Path) -> io::Result<()> {
        self.write_for(path, taskbar_is_dark())
    }

    fn write_for(&self, path: &Path, dark: bool) -> io::Result<()> {
        let ico = match self.bundled(dark) {
            Some(ico) => Cow::Borrowed(ico),
            // 畫好的檔案不見時不能沒有圖示，先用預設的。
            None => std::fs::read(drawn(path, dark))
                .map_or_else(|_| Cow::Borrowed(zhuyin(dark)), Cow::Owned),
        };
        replace(path, &ico)
    }
}

impl fmt::Display for Icon {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Chinese => "chinese",
            Self::English => "english",
            Self::Zhuyin => "zhuyin",
            Self::ToneFace => "tone-face",
            Self::Dog => "dog",
            Self::SleepyDog => "sleepy-dog",
            Self::Cat => "cat",
            Self::SleepingCat => "sleeping-cat",
            Self::Boba => "boba",
            Self::EmptyBoba => "empty-boba",
            Self::Picture(path) => return write!(f, "{PICTURE}{}", path.display()),
        })
    }
}

/// 工作列上的三個圖示。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Icons {
    pub chinese: Icon,
    pub english: Icon,
    pub input_method: Icon,
}

impl Default for Icons {
    fn default() -> Self {
        Self {
            chinese: Icon::Chinese,
            english: Icon::English,
            input_method: Icon::Zhuyin,
        }
    }
}

fn zhuyin(dark: bool) -> &'static [u8] {
    if dark {
        include_bytes!("../icons/zhuyin-dark.ico")
    } else {
        include_bytes!("../icons/zhuyin-light.ico")
    }
}

/// `path` 旁邊給淺色或深色工作列用的檔案，Windows 換深淺色時由引擎換上。
fn drawn(path: &Path, dark: bool) -> PathBuf {
    path.with_file_name(if dark {
        "taskbar-dark.ico"
    } else {
        "taskbar-light.ico"
    })
}

/// 存下設定程式畫好的圖示檔，之後 [`Icon::write`] 從這裡拿。
pub fn save_drawn(path: &Path, light: &[u8], dark: &[u8]) -> io::Result<()> {
    replace(&drawn(path, false), light)?;
    replace(&drawn(path, true), dark)
}

/// 先寫暫存檔再換上，檔案總管不會讀到寫一半的檔案。
fn replace(path: &Path, ico: &[u8]) -> io::Result<()> {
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
        Icon::Zhuyin.write_for(&path, true).unwrap();
        assert_eq!(now(), zhuyin(true));
        Icon::Zhuyin.write_for(&path, false).unwrap();
        assert_eq!(now(), zhuyin(false));
        assert_ne!(now(), zhuyin(true));
        Icon::ToneFace.write(&path).unwrap();
        assert_eq!(Some(now().as_slice()), Icon::ToneFace.bundled(true));
        let files = || std::fs::read_dir(path.parent().unwrap()).unwrap().count();
        assert_eq!(files(), 1, "no temporary file is left behind");

        Icon::Dog.write_for(&path, true).unwrap();
        assert_eq!(now(), zhuyin(true), "nothing has been drawn yet");
        save_drawn(&path, b"light", b"dark").unwrap();
        Icon::Dog.write_for(&path, true).unwrap();
        assert_eq!(now(), b"dark");
        Icon::Dog.write_for(&path, false).unwrap();
        assert_eq!(now(), b"light");
        assert_eq!(files(), 3);

        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn every_icon_is_read_back() {
        let picture = Icon::Picture(r"C:\我的 圖\1.icon".into());
        for icon in Icon::BUILT_IN.into_iter().chain([picture]) {
            assert_eq!(Icon::parse(&icon.to_string()), Some(icon.clone()));
            for dark in [true, false] {
                let ico = icon.bundled(dark);
                assert!(ico.is_none_or(|ico| ico.starts_with(&[0, 0, 1, 0])));
            }
        }
        for text in ["", "nope", "picture:", "picture:1.icon"] {
            assert_eq!(Icon::parse(text), None, "{text}");
        }
    }
}
