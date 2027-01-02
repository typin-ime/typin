//! 移除程式時要給使用者看的字數，以及使用者選擇刪除時刪掉所有自己的檔案。

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::{
    UserFiles, glyphs_path_beside, learned_path_beside, load_learned, parse_user_dict_bytes,
    quick_phrases_path_beside,
};

impl UserFiles {
    /// 使用者自己加的和常選的詞共有幾個。只是讀，損毀的檔案也不改名。
    pub fn words(&self) -> usize {
        let mut words = BTreeSet::new();
        let added = fs::read(&self.user_dict)
            .ok()
            .and_then(|bytes| parse_user_dict_bytes(&bytes).ok());
        for (reading, texts) in added.iter().flat_map(|data| data.added()) {
            words.extend(texts.iter().map(|text| (reading.clone(), text.clone())));
        }
        if let Ok(learned) = load_learned(&learned_path_beside(&self.user_dict)) {
            let now = learned.today();
            for (reading, preference) in learned.preferences() {
                if preference.is_alive(now) && !preference.is_rejected(now) {
                    words.insert((reading.to_vec(), preference.word.clone()));
                }
            }
        }
        words.len()
    }

    /// 刪掉使用者層、主題詞庫、匯入的圖片與工作列圖示，回傳刪不掉的位置與原因。
    ///
    /// 使用者選的資料夾可能是同步資料夾，裡面還有別的東西，所以只刪自己寫的檔案，資料夾留著。
    /// 換過資料夾時，預設位置可能還有舊的一份，也一起刪。
    pub fn remove(&self) -> Vec<(PathBuf, io::Error)> {
        let mut problems = Vec::new();
        let default = match self.user_dict.file_name() {
            Some(name) => self.taskbar_icon.with_file_name(name),
            None => return problems,
        };
        if self.user_dict != default
            && let Some(folder) = self.user_dict.parent()
            // 例如隨身碟沒有插著。不說的話，使用者會以為刪掉了。
            && let Err(e) = fs::metadata(folder)
        {
            problems.push((folder.to_path_buf(), e));
        }
        for user_dict in BTreeSet::from([&self.user_dict, &default]) {
            for file in own_files(user_dict) {
                check(&mut problems, &file, fs::remove_file(&file));
            }
        }
        for folder in [&self.packs_dir, &self.pictures_dir] {
            check(&mut problems, folder, fs::remove_dir_all(folder));
        }
        // 後兩個是設定程式畫好、給淺色與深色工作列用的。
        for icon in ["taskbar.ico", "taskbar-light.ico", "taskbar-dark.ico"] {
            let icon = self.taskbar_icon.with_file_name(icon);
            check(&mut problems, &icon, fs::remove_file(&icon));
        }
        if let Some(folder) = self.taskbar_icon.parent() {
            // 裡面沒有別的東西才刪得掉。
            let _ = fs::remove_dir(folder);
        }
        problems
    }
}

fn check(problems: &mut Vec<(PathBuf, io::Error)>, path: &Path, result: io::Result<()>) {
    match result {
        Err(e) if e.kind() != io::ErrorKind::NotFound => problems.push((path.to_path_buf(), e)),
        _ => {}
    }
}

/// `user_dict` 旁邊屬於使用者層的檔案，包括損毀時改名保留的，以及寫到一半留下的。
fn own_files(user_dict: &Path) -> Vec<PathBuf> {
    let ours = [
        user_dict.to_path_buf(),
        learned_path_beside(user_dict),
        quick_phrases_path_beside(user_dict),
        glyphs_path_beside(user_dict),
    ];
    let Some(entries) = user_dict.parent().and_then(|dir| fs::read_dir(dir).ok()) else {
        return Vec::new();
    };
    let paths = entries.filter_map(|entry| Some(entry.ok()?.path()));
    paths
        .filter(|path| ours.iter().any(|ours| belongs_to(path, ours)))
        .collect()
}

/// `path` 是 `file` 本身、它的暫存檔（`a.txt.tmp`）或損毀的備份（`a.corrupt.txt`、`a.corrupt.2.txt`）。
fn belongs_to(path: &Path, file: &Path) -> bool {
    let name = |path: &Path| path.file_name().map(|n| n.to_string_lossy().to_lowercase());
    let (Some(name), Some(file)) = (name(path), name(file)) else {
        return false;
    };
    let Some(rest) = name.strip_prefix(&file) else {
        let backup = file
            .rsplit_once('.')
            .and_then(|(stem, ext)| name.strip_prefix(stem)?.strip_suffix(ext));
        return backup
            .and_then(|middle| middle.strip_prefix(".corrupt."))
            .is_some_and(|n| n.chars().all(|c| c.is_ascii_digit() || c == '.'));
    };
    rest.is_empty() || rest == ".tmp"
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Env(PathBuf);

    impl Env {
        fn new(tag: &str) -> Self {
            let id = std::process::id();
            Self(std::env::temp_dir().join(format!("typin-removal-{tag}-{id}")))
        }

        fn write(&self, file: &str, text: &str) {
            let path = self.0.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        fn files(&self, folder: &str) -> UserFiles {
            UserFiles {
                user_dict: self.0.join(folder).join("user_dict.txt"),
                packs_dir: self.0.join("Typin/packs"),
                taskbar_icon: self.0.join("Typin/taskbar.ico"),
                pictures_dir: self.0.join("Typin/pictures"),
            }
        }

        fn left(&self, folder: &str) -> Vec<String> {
            let entries = fs::read_dir(self.0.join(folder)).unwrap();
            let names = entries.map(|e| e.unwrap().file_name().into_string().unwrap());
            let mut names: Vec<_> = names.collect();
            names.sort();
            names
        }
    }

    impl Drop for Env {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const OURS: [&str; 9] = [
        "user_dict.txt",
        "user_dict.txt.tmp",
        "user_dict.corrupt.txt",
        "user_dict.corrupt.12.txt",
        "user_dict.learned.txt",
        "user_dict.learned.txt.tmp",
        "user_dict.learned.corrupt.txt",
        "quick_phrases.txt",
        "glyphs.txt",
    ];

    #[test]
    fn everything_in_the_default_folder_goes() {
        let env = Env::new("default");
        for name in OURS {
            env.write(&format!("Typin/{name}"), "x");
        }
        env.write("Typin/packs/slang.txt", "x");
        env.write("Typin/packs/enabled.list", "slang");
        env.write("Typin/taskbar.ico", "x");
        env.write("Typin/taskbar-light.ico", "x");
        env.write("Typin/taskbar-dark.ico", "x");
        env.write("Typin/pictures/1.picture", "x");
        assert!(env.files("Typin").remove().is_empty());
        assert!(!env.0.join("Typin").exists());
        assert!(env.files("Typin").remove().is_empty(), "再刪一次也沒事");
    }

    #[test]
    fn a_folder_the_user_chose_keeps_everything_else() {
        let env = Env::new("chosen");
        for name in OURS {
            env.write(&format!("sync/{name}"), "x");
        }
        let theirs = [
            "my_user_dict.txt",
            "user_dict - 複製.txt",
            "user_dict.corrupt.old.txt",
            "user_dict.learned.txt.bak",
            "照片.jpg",
        ];
        for name in theirs {
            env.write(&format!("sync/{name}"), "x");
        }
        env.write("sync/packs/notes.txt", "x");
        env.write("Typin/user_dict.txt", "換資料夾之前的");
        env.write("Typin/我的備份.txt", "x");
        assert!(env.files("sync").remove().is_empty());
        let mut expected = Vec::from(theirs.map(str::to_owned));
        expected.push("packs".into());
        expected.sort();
        assert_eq!(env.left("sync"), expected);
        assert_eq!(env.left("Typin"), ["我的備份.txt"]);
    }

    #[test]
    fn an_empty_chosen_folder_is_kept() {
        let env = Env::new("empty");
        env.write("sync/user_dict.txt", "x");
        assert!(env.files("sync").remove().is_empty());
        assert!(env.left("sync").is_empty());
    }

    #[test]
    fn a_folder_that_is_not_there_is_reported() {
        let env = Env::new("missing");
        env.write("Typin/user_dict.txt", "x");
        let problems = env.files("unplugged").remove();
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].0, env.0.join("unplugged"));
        assert!(!env.0.join("Typin").exists(), "其他的照樣刪");
    }

    #[test]
    fn words_are_counted_once() {
        let env = Env::new("words");
        let files = env.files("Typin");
        assert_eq!(files.words(), 0);
        env.write(
            "Typin/user_dict.txt",
            "坂本 ㄅㄢˇ ㄅㄣˇ\n信賞 ㄒㄧㄣˋ ㄕㄤˇ\n-版本 ㄅㄢˇ ㄅㄣˇ\n",
        );
        let day = crate::learned::format_day(crate::today());
        let learned = format!(
            "坂本\tㄅㄢˇ ㄅㄣˇ\t*\t3\t0\t{day}\n暈船\tㄩㄣ ㄔㄨㄢˊ\t*\t3\t0\t{day}\n暈船\tㄩㄣ ㄔㄨㄢˊ\t^\t3\t0\t{day}\n"
        );
        env.write("Typin/user_dict.learned.txt", &learned);
        assert_eq!(files.words(), 3, "坂本、信賞、暈船");
        env.write("Typin/user_dict.txt", "壞掉的一行");
        assert_eq!(files.words(), 2);
        assert_eq!(env.left("Typin").len(), 2, "沒有把壞掉的檔案改名");
    }
}
