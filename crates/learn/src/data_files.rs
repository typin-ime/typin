//! 詞庫、模型等資料檔在哪裡：隨程式安裝的，或更新程序下載的（ADR 0007）。
//!
//! 更新程序把每次的檔案放進 `%LOCALAPPDATA%\Typin\updates` 底下的新資料夾，全部放好
//! 才在 `current` 寫上它的名稱，所以引擎不會讀到只換一半的資料。資料夾裡只有和安裝時不同的檔案。

use std::io;
use std::path::{Path, PathBuf};

const BASE_DICT: &str = "base.dict";
/// 寫著目前用哪個資料夾的檔案。
const CURRENT: &str = "current";
/// 隨程式安裝的資料是第幾號，放在它們旁邊。
pub const BUNDLED_SERIAL: &str = "data-version";

#[derive(Debug, Clone)]
pub struct DataFiles {
    /// 隨程式安裝的基礎詞庫；其他資料檔在它旁邊。
    dict: PathBuf,
    updates: Option<PathBuf>,
}

/// 某個時刻要用的那一組資料檔。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataSet {
    dict: PathBuf,
    /// 下載的那個資料夾與它的編號。
    updated: Option<(PathBuf, u64)>,
}

/// `%LOCALAPPDATA%\Typin\updates`。不放 `%APPDATA%`：那裡會跟著網域帳號漫遊，資料太大。
fn default_updates_dir() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    Some(Path::new(&local).join("Typin").join("updates"))
}

impl DataFiles {
    /// 引擎、設定介面與更新程序共用的規則。`dict` 與 `updates` 是命令列的 `--dict` 與
    /// `--updates-dir`；預設是執行檔旁的 `base.dict` 與這個使用者的下載資料夾。
    /// 只指定 `dict` 時不用下載的：這是要試那個檔案。
    pub fn locate(dict: Option<PathBuf>, updates: Option<PathBuf>) -> io::Result<Self> {
        Ok(match dict {
            Some(dict) => Self { dict, updates },
            None => Self {
                dict: std::env::current_exe()?.with_file_name(BASE_DICT),
                updates: updates.or_else(default_updates_dir),
            },
        })
    }

    /// 更新程序放檔案的資料夾；`None` 是不用下載的。
    pub fn updates_dir(&self) -> Option<&Path> {
        self.updates.as_deref()
    }

    /// 現在該用的。裝了比下載的還新的程式時，用程式附的。編號相同時用下載的：那是補上程式
    /// 少了或壞了的檔案，不認的話每次檢查都會再補一次。
    pub fn current(&self) -> DataSet {
        let updated = self.updates.as_deref().and_then(|updates| {
            let name = std::fs::read_to_string(updates.join(CURRENT)).ok()?;
            let serial = serial_of(name.trim())?;
            let dir = updates.join(name.trim());
            (serial >= bundled_serial(&self.dict) && dir.is_dir()).then_some((dir, serial))
        });
        DataSet {
            updated,
            ..self.bundled()
        }
    }

    /// 隨程式安裝的，不管有沒有下載過。
    pub fn bundled(&self) -> DataSet {
        DataSet {
            dict: self.dict.clone(),
            updated: None,
        }
    }
}

impl DataSet {
    /// 基礎詞庫。
    pub fn dict(&self) -> PathBuf {
        self.path(BASE_DICT)
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.updated(name).unwrap_or_else(|| match name {
            BASE_DICT => self.dict.clone(),
            name => self.dict.with_file_name(name),
        })
    }

    /// 下載的 `name`；沒下載過，或和安裝時的一樣時是 `None`。
    pub fn updated(&self, name: &str) -> Option<PathBuf> {
        let (dir, _) = self.updated.as_ref()?;
        Some(dir.join(name)).filter(|path| path.exists())
    }

    pub fn serial(&self) -> u64 {
        match self.updated {
            Some((_, serial)) => serial,
            None => bundled_serial(&self.dict),
        }
    }
}

fn bundled_serial(dict: &Path) -> u64 {
    let text = std::fs::read_to_string(dict.with_file_name(BUNDLED_SERIAL)).unwrap_or_default();
    text.trim().parse().unwrap_or(0)
}

/// 資料夾名稱是 `<編號>-<第幾次>`；其他名稱都不認，`current` 才不能指到別的地方去。
fn serial_of(name: &str) -> Option<u64> {
    let (serial, attempt) = name.split_once('-')?;
    attempt.parse::<u32>().ok()?;
    serial.parse().ok()
}

/// 裝好一組新的資料檔。`fill` 把檔案放進給它的空資料夾；成功之後才換過去，
/// 失敗時原本的照用。
pub fn install_data(
    updates: &Path,
    serial: u64,
    fill: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    std::fs::create_dir_all(updates)?;
    // 同一個編號可能裝第二次（檔案壞了、程式換過版本）；舊的可能還開著，不能就地覆寫。
    let (name, dir) = (1u32..)
        .map(|attempt| format!("{serial}-{attempt}"))
        .map(|name| (updates.join(&name), name))
        .find(|(dir, _)| !dir.exists())
        .map(|(dir, name)| (name, dir))
        .expect("there is always another number");
    let filled = std::fs::create_dir(&dir)
        .and_then(|()| fill(&dir))
        .and_then(|()| {
            let tmp = updates.join("current.tmp");
            std::fs::write(&tmp, &name)?;
            std::fs::rename(&tmp, updates.join(CURRENT))
        });
    if filled.is_err() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    filled
}

/// 刪掉不再使用的下載。引擎還開著的刪不掉，留到下次。
pub fn remove_old_data(updates: &Path) {
    let current = std::fs::read_to_string(updates.join(CURRENT)).unwrap_or_default();
    for entry in std::fs::read_dir(updates).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if serial_of(&name).is_some() && name != current.trim() {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::temp_dir;

    struct Env {
        dir: PathBuf,
        files: DataFiles,
    }

    impl Env {
        fn new(tag: &str) -> Self {
            let dir = temp_dir(tag);
            std::fs::create_dir_all(dir.join("bundled")).unwrap();
            std::fs::write(dir.join("bundled/base.dict"), "installed").unwrap();
            let dict = dir.join("bundled/base.dict");
            let files = DataFiles::locate(Some(dict), Some(dir.join("updates"))).unwrap();
            Self { dir, files }
        }

        fn install(&self, serial: u64, dict: &str) {
            install_data(&self.dir.join("updates"), serial, |to| {
                std::fs::write(to.join("base.dict"), dict)
            })
            .unwrap();
        }

        fn dict(&self) -> String {
            std::fs::read_to_string(self.files.current().path("base.dict")).unwrap()
        }

        fn folders(&self) -> usize {
            let entries = std::fs::read_dir(self.dir.join("updates")).unwrap();
            entries
                .filter(|e| e.as_ref().unwrap().path().is_dir())
                .count()
        }
    }

    impl Drop for Env {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn downloaded_files_replace_the_installed_ones() {
        let env = Env::new("data-replace");
        assert_eq!(
            (env.dict().as_str(), env.files.current().serial()),
            ("installed", 0)
        );
        env.install(5, "five");
        let first = env.files.current();
        assert_eq!((env.dict().as_str(), first.serial()), ("five", 5));
        // 沒下載的檔案用安裝時的。
        assert_eq!(
            first.path("symbols.txt"),
            env.dir.join("bundled/symbols.txt")
        );
        assert_eq!(first.updated("symbols.txt"), None);
        // 同一個編號再裝一次也看得出換過。
        env.install(5, "again");
        assert_eq!(env.dict(), "again");
        assert_ne!(env.files.current(), first);
    }

    #[test]
    fn a_chosen_dictionary_is_used_as_it_is() {
        let env = Env::new("data-chosen");
        env.install(5, "five");
        let mine = env.dir.join("mine.dict");
        let files = DataFiles::locate(Some(mine.clone()), None).unwrap();
        assert_eq!(files.current().dict(), mine);
        assert_eq!(files.current().path("emoji.txt"), env.dir.join("emoji.txt"));
        assert!(
            DataFiles::locate(None, None)
                .unwrap()
                .updates_dir()
                .is_some()
        );
    }

    #[test]
    fn a_newer_program_uses_the_files_it_came_with() {
        let env = Env::new("data-newer-program");
        env.install(5, "five");
        std::fs::write(env.dir.join("bundled/data-version"), "6\n").unwrap();
        assert_eq!(
            (env.dict().as_str(), env.files.current().serial()),
            ("installed", 6)
        );
        env.install(7, "seven");
        assert_eq!(env.dict(), "seven");
    }

    #[test]
    fn a_failed_install_changes_nothing() {
        let env = Env::new("data-failed");
        env.install(5, "five");
        let result = install_data(&env.dir.join("updates"), 6, |to| {
            std::fs::write(to.join("base.dict"), "half")?;
            Err(io::Error::other("disk full"))
        });
        assert!(result.is_err());
        assert_eq!(env.dict(), "five");
        assert_eq!(env.folders(), 1);
    }

    #[test]
    fn a_strange_or_missing_folder_is_ignored() {
        let env = Env::new("data-strange");
        env.install(5, "five");
        for current in ["", "../bundled", "5", "9-1", r"5-1\..", "5-x"] {
            std::fs::write(env.dir.join("updates/current"), current).unwrap();
            assert_eq!(env.dict(), "installed", "{current}");
        }
    }

    #[test]
    fn old_downloads_are_removed() {
        let env = Env::new("data-old");
        for serial in 5..8 {
            env.install(serial, "x");
        }
        std::fs::create_dir(env.dir.join("updates/keep me")).unwrap();
        remove_old_data(&env.dir.join("updates"));
        assert_eq!(env.folders(), 2);
        assert_eq!(env.files.current().serial(), 7);
        assert!(env.dir.join("updates/keep me").exists());
    }
}
