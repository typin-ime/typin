//! 屬於使用者、不屬於整台電腦的那幾步。以使用者本人的身分執行：授權安裝的可能是另一個
//! 系統管理員帳號，寫到那邊就沒有用了。

use std::io;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use ime_learn::{DataFiles, PackStore};
use ime_options::Options;
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

/// 和 `crates/tsf/src/lib.rs` 的 `LANGID_ZH_TW`、`CLSID`、`PROFILE` 一致。
const PROFILE: &str =
    "0404:{ACA3C062-7FD5-4018-9366-9AD488F2158E}{CBA806E1-1C14-48AB-B35D-5D1584AD0598}";
/// 設定介面的 WebView2 放暫存檔的資料夾，在 `%LOCALAPPDATA%` 底下；名稱是 `settings/tauri.conf.json`
/// 的 `identifier`。
const SETTINGS_WEBVIEW: &str = "io.github.typin-ime.settings";
const ILOT_UNINSTALL: u32 = 1;

windows_link::link!("input.dll" "system" fn InstallLayoutOrTip(profile: *const u16, flags: u32) -> i32);

/// 使用者的資料夾，都以 `Typin` 結尾。
pub struct User {
    /// `%APPDATA%` 底下：使用者的詞、紀錄、主題詞庫與工作列圖示。
    pub roaming: PathBuf,
    /// `%LOCALAPPDATA%` 底下：更新程序下載的資料。
    pub local: PathBuf,
}

impl User {
    /// 執行這個程式的人。
    pub fn current() -> Option<Self> {
        let folder = |name| Some(PathBuf::from(std::env::var_os(name)?).join("Typin"));
        Some(Self {
            roaming: folder("APPDATA")?,
            local: folder("LOCALAPPDATA")?,
        })
    }

    fn icon(&self) -> PathBuf {
        self.roaming.join("taskbar.ico")
    }

    fn updates(&self) -> PathBuf {
        self.local.join("updates")
    }

    pub fn write_icon(&self) -> io::Result<()> {
        let icon = Options::default().icons().input_method;
        icon.write(&self.icon())
    }

    /// `official` 底下一個資料夾是一包。第一次安裝時全部打開；之後已經有的維持原本的開關，
    /// 新的一包是關著的。
    /// 下載過比 `dict` 旁邊更新的資料時不動，免得換回舊的。
    pub fn install_packs(&self, official: &Path, dict: &Path) -> io::Result<()> {
        let bundled = DataFiles::locate(Some(dict.into()), None)?.current();
        let files = DataFiles::locate(Some(dict.into()), Some(self.updates()))?;
        if files.current().serial() > bundled.serial() {
            return Ok(());
        }
        let packs = self.roaming.join("packs");
        let first = !packs.try_exists()?;
        let store = PackStore::open(packs);
        for entry in std::fs::read_dir(official)? {
            let from = entry?.path();
            if from.is_dir() {
                store.install_group(&from)?;
            }
        }
        if first {
            for entry in store.list() {
                store.set_enabled(&entry.id, true)?;
            }
        }
        Ok(())
    }

    /// 每天檢查的排程工作會跟著移除，選項也要關掉，重新安裝後才不會看起來開著卻沒有在檢查。
    pub fn turn_off_updates(&self) -> io::Result<()> {
        let options = Options::default();
        if options.auto_update() {
            options.set_auto_update(false)?;
        }
        Ok(())
    }

    /// 刪掉下載的資料、設定介面的暫存檔與工作列圖示。
    pub fn remove_program_files(&self) -> io::Result<()> {
        let updates = std::fs::remove_dir_all(self.updates());
        let webview = std::fs::remove_dir_all(self.local.with_file_name(SETTINGS_WEBVIEW));
        let icon = std::fs::remove_file(self.icon());
        // 裡面沒有別的東西才刪得掉。
        let _ = std::fs::remove_dir(&self.local);
        let _ = std::fs::remove_dir(&self.roaming);
        missing_is_fine(updates)
            .and(missing_is_fine(webview))
            .and(missing_is_fine(icon))
    }
}

fn missing_is_fine(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// 加進目前使用者的輸入法清單；已經在裡面也算成功。
///
/// 英文等其他語言的 Windows 不一定有中文（台灣）；沒有的話 Windows 不會列出它的輸入法，所以先加上。
pub fn add_to_list() -> io::Result<()> {
    let language = if has_chinese() { Ok(()) } else { add_chinese() };
    language.and(change_list(0))
}

fn has_chinese() -> bool {
    let key = r"Control Panel\International\User Profile";
    let languages = windows_registry::CURRENT_USER
        .open(key)
        .and_then(|key| key.get_multi_string("Languages"));
    languages.is_ok_and(|all| all.iter().any(|tag| is_taiwanese(tag)))
}

fn is_taiwanese(tag: &str) -> bool {
    ["zh-Hant-TW", "zh-TW"]
        .iter()
        .any(|ours| ours.eq_ignore_ascii_case(tag))
}

/// Windows 只有 PowerShell 提供公開的做法。
fn add_chinese() -> io::Result<()> {
    const SCRIPT: &str = "$ErrorActionPreference = 'Stop'; $all = Get-WinUserLanguageList; \
                          $all.Add('zh-Hant-TW'); Set-WinUserLanguageList $all -Force";
    let system = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let powershell = r"System32\WindowsPowerShell\v1.0\powershell.exe";
    let output = Command::new(Path::new(&system).join(powershell))
        .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .output()?;
    if output.status.success() {
        return Ok(());
    }
    let error = String::from_utf8_lossy(&output.stderr);
    Err(io::Error::other(format!(
        "Set-WinUserLanguageList: {error}"
    )))
}

pub fn remove_from_list() -> io::Result<()> {
    change_list(ILOT_UNINSTALL)
}

fn change_list(flags: u32) -> io::Result<()> {
    let profile: Vec<u16> = PROFILE.encode_utf16().chain([0]).collect();
    // SAFETY: 字串以 0 結尾，呼叫期間有效。
    if unsafe { InstallLayoutOrTip(profile.as_ptr(), flags) } == 0 {
        return Err(io::Error::other("InstallLayoutOrTip failed"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Env {
        dir: PathBuf,
        user: User,
    }

    impl Env {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("typin-user-{tag}-{}", std::process::id()));
            let user = User {
                roaming: dir.join("roaming/Typin"),
                local: dir.join("local/Typin"),
            };
            let env = Self { dir, user };
            env.write("program/base.dict", "");
            env.write("program/data-version", "2026122601");
            env.pack("ㄇㄨˇ ㄊㄤ");
            env
        }

        fn write(&self, file: &str, text: &str) {
            let path = self.dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        fn pack(&self, reading: &str) {
            let text = format!("# 名稱：流行語\n# 群組：流行語\n母湯 {reading}\n");
            self.write("program/packs/slang/slang.txt", &text);
        }

        fn install(&self) {
            let program = self.dir.join("program");
            let result = self
                .user
                .install_packs(&program.join("packs"), &program.join("base.dict"));
            result.unwrap();
        }

        fn mine(&self) -> String {
            std::fs::read_to_string(self.user.roaming.join("packs/slang.txt")).unwrap()
        }

        fn enabled(&self) -> bool {
            PackStore::open(self.user.roaming.join("packs")).list()[0].enabled
        }
    }

    impl Drop for Env {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn a_first_install_turns_packs_on_and_an_update_keeps_the_choice() {
        let env = Env::new("packs");
        env.install();
        assert!(env.enabled(), "第一次安裝就打開");
        env.pack("ㄇㄨˊ ㄊㄤ");
        env.install();
        assert!(env.mine().contains("ㄇㄨˊ"));
        assert!(env.enabled());
        let store = PackStore::open(env.user.roaming.join("packs"));
        store.set_group_enabled("流行語", false).unwrap();
        env.install();
        assert!(!env.enabled(), "關掉的更新之後還是關著");
    }

    #[test]
    fn an_update_leaves_a_new_pack_off() {
        let env = Env::new("new-pack");
        env.install();
        let text = "# 名稱：動漫\n# 群組：動漫\n坂本 ㄅㄢˇ ㄅㄣˇ\n";
        env.write("program/packs/anime/anime.txt", text);
        env.install();
        let list = PackStore::open(env.user.roaming.join("packs")).list();
        let on: Vec<_> = list.iter().map(|e| (e.id.as_str(), e.enabled)).collect();
        assert_eq!(on, [("anime", false), ("slang", true)]);
    }

    #[test]
    fn downloaded_packs_are_not_replaced_with_older_ones() {
        let env = Env::new("newer");
        env.install();
        env.write("local/Typin/updates/2026122701-1/x", "");
        env.write("local/Typin/updates/current", "2026122701-1");
        env.pack("ㄇㄨˊ ㄊㄤ");
        env.install();
        assert!(!env.mine().contains("ㄇㄨˊ"));
    }

    #[test]
    fn removal_keeps_what_belongs_to_the_user() {
        let env = Env::new("remove");
        env.install();
        env.write("roaming/Typin/user_dict.txt", "我的詞");
        env.write("roaming/Typin/taskbar.ico", "");
        env.write("local/Typin/updates/current", "");
        let webview = format!("local/{SETTINGS_WEBVIEW}");
        env.write(&format!("{webview}/EBWebView/x"), "");
        env.user.remove_program_files().unwrap();
        env.user.remove_program_files().unwrap();
        assert!(env.user.roaming.join("user_dict.txt").exists());
        assert!(env.user.roaming.join("packs/slang.txt").exists());
        assert!(!env.user.roaming.join("taskbar.ico").exists());
        assert!(!env.user.local.exists());
        assert!(!env.dir.join(webview).exists());
    }

    #[test]
    fn the_webview_folder_is_the_one_the_settings_use() {
        let config = include_str!("../../../settings/tauri.conf.json");
        assert!(config.contains(&format!("\"identifier\": \"{SETTINGS_WEBVIEW}\"")));
    }
}
