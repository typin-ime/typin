//! 主題詞庫檔與本機的主題詞庫資料夾（ADR 0012）。
//!
//! 詞條格式與使用者詞庫完全相同；中繼資料寫在第一個詞條之前的註解行，
//! 所以只認得使用者詞庫格式的程式也讀得懂：
//!
//! ```text
//! # 名稱：我的動漫清單
//! # 版本：2026.12
//! # 來源：個人匯入
//! # 授權：僅供個人使用
//! 伊拉橋 ㄧ ㄌㄚ ㄑㄧㄠˊ
//! ```
//!
//! 資料夾裡每個 `*.txt` 是一個主題詞庫；`enabled.list` 一行一個，列出開啟中的主題詞庫
//! （檔名去掉 `.txt`），先列的在下面。沒列到的就是關閉。

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ime_core::UserDictData;
use ime_core::user_dict::MAX_LAYERS;

use crate::{FileStamp, UserDictError, format_entries, parse_user_dict_bytes, read_stamp};

/// 開啟中的主題詞庫清單檔。
const ENABLED_FILE: &str = "enabled.list";

/// 移除的主題詞庫改成這個副檔名，復原時再改回來。
const REMOVED_EXTENSION: &str = "removed";

/// 主題詞庫的中繼資料；檔案沒寫的欄位是空字串。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackMeta {
    pub name: String,
    pub version: String,
    pub source: String,
    pub license: String,
}

impl PackMeta {
    /// 欄位名稱與值，依寫進檔案的順序。
    pub fn fields(&self) -> [(&'static str, &str); 4] {
        [
            ("名稱", &self.name),
            ("版本", &self.version),
            ("來源", &self.source),
            ("授權", &self.license),
        ]
    }

    fn field(&mut self, key: &str) -> Option<&mut String> {
        match key {
            "名稱" => Some(&mut self.name),
            "版本" => Some(&mut self.version),
            "來源" => Some(&mut self.source),
            "授權" => Some(&mut self.license),
            _ => None,
        }
    }
}

/// 一個主題詞庫：中繼資料與詞條。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PhrasePack {
    pub meta: PackMeta,
    pub data: Arc<UserDictData>,
}

impl PhrasePack {
    pub fn parse(bytes: &[u8]) -> Result<Self, UserDictError> {
        let data = Arc::new(parse_user_dict_bytes(bytes)?);
        let text = std::str::from_utf8(bytes).map_err(|_| UserDictError::InvalidUtf8)?;
        let mut meta = PackMeta::default();
        let header = text
            .trim_start_matches('\u{FEFF}')
            .lines()
            .map(str::trim)
            .take_while(|l| l.is_empty() || l.starts_with('#'));
        for line in header {
            let comment = line.trim_start_matches('#');
            if let Some((key, value)) = comment.split_once(['：', ':'])
                && let Some(field) = meta.field(key.trim())
            {
                *field = value.trim().to_owned();
            }
        }
        Ok(Self { meta, data })
    }

    /// 寫成主題詞庫檔的內容。
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for (key, value) in self.meta.fields() {
            // 值裡的換行會變成詞條，所以壓成一行。
            let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
            out.push_str(&format!("# {key}：{value}\n"));
        }
        out.push_str(&format_entries(&self.data));
        out
    }
}

/// 資料夾裡的一個主題詞庫。
#[derive(Debug, Clone)]
pub struct PackEntry {
    /// 檔名去掉 `.txt`。
    pub id: String,
    pub enabled: bool,
    /// 讀不進來時是錯誤訊息。
    pub pack: Result<Arc<PhrasePack>, String>,
}

type Loaded = Result<Arc<PhrasePack>, String>;

/// 本機的主題詞庫資料夾。每次查詢都檢查檔案有沒有變，沒變就用上次解析的結果。
#[derive(Debug)]
pub struct PackStore {
    dir: PathBuf,
    cache: Mutex<HashMap<String, (FileStamp, Loaded)>>,
}

impl PackStore {
    pub fn open(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            cache: Mutex::default(),
        }
    }

    /// 主題詞庫 `id` 的檔案路徑。
    pub fn path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.txt"))
    }

    /// 寫入主題詞庫 `id` 的檔案（已存在就取代），資料夾不存在時一併建立。
    pub fn write(&self, id: &str, text: &str) -> io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let path = self.path(id);
        let tmp = path.with_extension("txt.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &path)
    }

    /// 移除一個主題詞庫，回傳移除前是否開啟。檔案先留著，讓 [`restore`](Self::restore)
    /// 可以復原，直到 [`purge_removed`](Self::purge_removed)。
    pub fn remove(&self, id: &str) -> io::Result<bool> {
        let was_enabled = self.enabled_ids()?.iter().any(|x| same_id(x, id));
        // `set_enabled` 會確認 `id` 真的是資料夾裡的主題詞庫。
        self.set_enabled(id, false)?;
        if let Err(e) = std::fs::rename(self.path(id), self.removed_path(id)) {
            if was_enabled {
                let _ = self.set_enabled(id, true);
            }
            return Err(e);
        }
        Ok(was_enabled)
    }

    /// 復原剛移除的主題詞庫。
    pub fn restore(&self, id: &str, enabled: bool) -> io::Result<()> {
        if !self.removed_ids().iter().any(|x| same_id(x, id)) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("找不到移除的主題詞庫 {id}"),
            ));
        }
        if self.path(id).exists() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("已經有另一個主題詞庫叫做 {id}"),
            ));
        }
        std::fs::rename(self.removed_path(id), self.path(id))?;
        if enabled {
            self.set_enabled(id, true)?;
        }
        Ok(())
    }

    /// 真正刪掉移除的主題詞庫，之後不能再復原。
    pub fn purge_removed(&self) {
        for id in self.removed_ids() {
            let _ = std::fs::remove_file(self.removed_path(&id));
        }
    }

    fn removed_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.{REMOVED_EXTENSION}"))
    }

    /// 開啟中的主題詞庫，由下而上，直接交給組字狀態機。讀不進來的略過並印出原因。
    pub fn enabled(&self) -> Vec<Arc<UserDictData>> {
        self.enabled_ids()
            .unwrap_or_default()
            .iter()
            .take(MAX_LAYERS - 1) // 使用者層佔一層
            .filter_map(|id| match self.load(id) {
                Ok(pack) => Some(Arc::clone(&pack.data)),
                Err(e) => {
                    eprintln!("ime-learn: phrase pack {id} skipped: {e}");
                    None
                }
            })
            .collect()
    }

    /// 資料夾裡的所有主題詞庫，依檔名排序。
    pub fn list(&self) -> Vec<PackEntry> {
        let enabled = self.enabled_ids().unwrap_or_default();
        self.ids()
            .into_iter()
            .map(|id| PackEntry {
                enabled: enabled.iter().any(|x| same_id(x, &id)),
                pack: self.load(&id),
                id,
            })
            .collect()
    }

    /// 資料夾裡所有主題詞庫的名稱，已排序。
    fn ids(&self) -> Vec<String> {
        self.stems("txt")
    }

    fn removed_ids(&self) -> Vec<String> {
        self.stems(REMOVED_EXTENSION)
    }

    fn stems(&self, extension: &str) -> Vec<String> {
        let mut ids: Vec<String> = std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case(extension))
            })
            .filter_map(|p| Some(p.file_stem()?.to_str()?.to_owned()))
            .collect();
        ids.sort();
        ids
    }

    /// 開啟（疊在其他開啟中的主題詞庫之上）或關閉一個主題詞庫。
    pub fn set_enabled(&self, id: &str, on: bool) -> io::Result<()> {
        // 讀不到現有清單時不能覆寫，否則會把其他主題詞庫關掉。
        let mut ids = self.enabled_ids()?;
        let listed = ids.iter().any(|x| same_id(x, id));
        // 以資料夾裡的實際檔名為準；檔案已刪掉的仍可以關閉。
        let file = self.ids().into_iter().find(|x| same_id(x, id));
        if file.is_none() && (on || !listed) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("找不到主題詞庫 {id}（{}）", self.dir.display()),
            ));
        }
        if listed == on {
            return Ok(());
        }
        match file {
            Some(_) if on && ids.len() >= MAX_LAYERS - 1 => {
                return Err(io::Error::other(format!(
                    "最多同時開啟 {} 個主題詞庫",
                    MAX_LAYERS - 1
                )));
            }
            Some(file) if on => ids.push(file),
            _ => ids.retain(|x| !same_id(x, id)),
        }
        let mut text = String::new();
        for id in ids {
            text.push_str(&id);
            text.push('\n');
        }
        let path = self.dir.join(ENABLED_FILE);
        let tmp = path.with_extension("list.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &path)
    }

    fn enabled_ids(&self) -> io::Result<Vec<String>> {
        let text = match std::fs::read_to_string(self.dir.join(ENABLED_FILE)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            text => text?,
        };
        let mut ids: Vec<String> = Vec::new();
        for id in text.trim_start_matches('\u{FEFF}').lines().map(str::trim) {
            if !id.is_empty() && !ids.iter().any(|x| same_id(x, id)) {
                ids.push(id.to_owned());
            }
        }
        Ok(ids)
    }

    fn load(&self, id: &str) -> Loaded {
        let path = self.path(id);
        let Some(stamp) = read_stamp(&path) else {
            return Err(format!("找不到 {}", path.display()));
        };
        let mut cache = self.cache.lock().expect("phrase pack cache lock");
        if let Some((cached, loaded)) = cache.get(id)
            && *cached == stamp
        {
            return loaded.clone();
        }
        // 讀檔失敗可能只是暫時被鎖定，不快取。
        let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
        let loaded = PhrasePack::parse(&bytes)
            .map(Arc::new)
            .map_err(|e| e.to_string());
        cache.insert(id.to_owned(), (stamp, loaded.clone()));
        loaded
    }
}

/// Windows 的檔名不分大小寫。
fn same_id(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// 使用者詞庫檔旁的主題詞庫資料夾：預設是 `%APPDATA%\Typin\packs`。
pub fn packs_dir_beside(user_dict: &Path) -> PathBuf {
    user_dict.with_file_name("packs")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{syl, temp_dir};

    const ANIME: &str = "\
# 名稱：動漫與遊戲
# 版本: 2026.12
# 來源：Wikidata
# 授權：CC0 1.0
# 說明：這一行只是註解
伊拉橋 ㄧ ㄌㄚ ㄑㄧㄠˊ
# 名稱：詞條之後的註解不是中繼資料
坂本 ㄅㄢˇ ㄅㄣˇ
";

    #[test]
    fn metadata_and_words_round_trip() {
        let pack = PhrasePack::parse(ANIME.as_bytes()).unwrap();
        assert_eq!(
            pack.meta,
            PackMeta {
                name: "動漫與遊戲".into(),
                version: "2026.12".into(),
                source: "Wikidata".into(),
                license: "CC0 1.0".into(),
            }
        );
        assert_eq!(pack.data.phrases(&syl("ㄅㄢˇ ㄅㄣˇ")), ["坂本"]);
        assert_eq!(PhrasePack::parse(pack.to_text().as_bytes()).unwrap(), pack);
        // 中繼資料只是註解，使用者詞庫的解析器也讀得懂同一個檔。
        assert_eq!(crate::parse_user_dict(ANIME).unwrap(), *pack.data);
    }

    #[test]
    fn missing_metadata_is_empty_and_bad_lines_are_errors() {
        let pack = PhrasePack::parse("坂本 ㄅㄢˇ ㄅㄣˇ\n".as_bytes()).unwrap();
        assert_eq!(pack.meta, PackMeta::default());
        let err = PhrasePack::parse("# 名稱：壞\n坂本 ban3\n".as_bytes()).unwrap_err();
        assert!(err.to_string().contains("line 2"), "{err}");
    }

    #[test]
    fn packs_are_listed_and_switched_independently() {
        let dir = temp_dir("packs");
        std::fs::write(dir.join("anime.txt"), ANIME).unwrap();
        std::fs::write(dir.join("places.txt"), "下營 ㄒㄧㄚˋ ㄧㄥˊ\n").unwrap();
        let store = PackStore::open(&dir);

        // 預設全部關閉，但都列得出來。
        let list = store.list();
        let state = |l: &[PackEntry]| -> Vec<(String, bool)> {
            l.iter().map(|e| (e.id.clone(), e.enabled)).collect()
        };
        assert_eq!(
            state(&list),
            [("anime".into(), false), ("places".into(), false)]
        );
        assert_eq!(list[0].pack.as_ref().unwrap().meta.name, "動漫與遊戲");
        assert!(store.enabled().is_empty());

        // 開啟的順序就是疊放順序；另一個 store（引擎）看得到同樣的狀態。
        store.set_enabled("places", true).unwrap();
        store.set_enabled("anime", true).unwrap();
        store.set_enabled("anime", true).unwrap();
        let engine = PackStore::open(&dir);
        let on = engine.enabled();
        assert_eq!(on.len(), 2);
        assert_eq!(on[0].phrases(&syl("ㄒㄧㄚˋ ㄧㄥˊ")), ["下營"]);
        assert_eq!(on[1].phrases(&syl("ㄅㄢˇ ㄅㄣˇ")), ["坂本"]);

        store.set_enabled("places", false).unwrap();
        assert_eq!(engine.enabled().len(), 1);
        assert_eq!(
            state(&engine.list()),
            [("anime".into(), true), ("places".into(), false)]
        );
        // 打錯名稱要說，不能假裝成功；Windows 檔名不分大小寫，開關也不分。
        assert!(store.set_enabled("nope", true).is_err());
        assert!(store.set_enabled("nope", false).is_err());
        assert!(store.set_enabled("../packs/anime", true).is_err());
        store.set_enabled("PLACES", true).unwrap();
        assert!(store.list().iter().all(|e| e.enabled));
        store.set_enabled("Places", false).unwrap();
        assert_eq!(engine.enabled().len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn removed_pack_can_be_restored_until_purged() {
        let dir = temp_dir("packs-remove");
        let store = PackStore::open(dir.join("new-folder"));
        store.write("a", ANIME).unwrap();
        store.write("b.v2", "下營 ㄒㄧㄚˋ ㄧㄥˊ\n").unwrap();
        store.set_enabled("a", true).unwrap();

        assert!(store.remove("a").unwrap());
        assert!(!store.remove("b.v2").unwrap());
        assert!(store.list().is_empty() && store.enabled().is_empty());
        assert!(store.remove("a").is_err());
        assert!(store.remove("../x").is_err());

        // 復原後內容與開關都和移除前一樣。
        store.restore("a", true).unwrap();
        store.restore("b.v2", false).unwrap();
        let list = store.list();
        assert_eq!(list[0].pack.as_ref().unwrap().meta.name, "動漫與遊戲");
        assert_eq!((list[0].enabled, list[1].enabled), (true, false));

        // 同名的新主題詞庫不會被復原蓋掉。
        store.remove("a").unwrap();
        store.write("a", "坂本 ㄅㄢˇ ㄅㄣˇ\n").unwrap();
        assert!(store.restore("a", true).is_err());
        store.purge_removed();
        store.remove("b.v2").unwrap();
        store.purge_removed();
        assert!(store.restore("b.v2", false).is_err());
        assert_eq!(store.list().len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn edited_pack_is_reloaded_and_broken_pack_does_not_block_others() {
        let dir = temp_dir("packs-reload");
        std::fs::write(dir.join("a.txt"), "坂本 ㄅㄢˇ ㄅㄣˇ\n").unwrap();
        std::fs::write(dir.join("b.txt"), "下營 ㄒㄧㄚˋ ㄧㄥˊ\n").unwrap();
        let store = PackStore::open(&dir);
        store.set_enabled("a", true).unwrap();
        store.set_enabled("b", true).unwrap();
        assert_eq!(store.enabled().len(), 2);

        std::fs::write(dir.join("a.txt"), "壞掉的一行\n").unwrap();
        let on = store.enabled();
        assert_eq!(on.len(), 1);
        assert_eq!(on[0].phrases(&syl("ㄒㄧㄚˋ ㄧㄥˊ")), ["下營"]);
        let list = store.list();
        assert!(list[0].pack.is_err() && list[0].enabled);
        // 主題詞庫檔不是我們寫的，壞了也不改名、不刪除。
        assert!(dir.join("a.txt").exists());

        std::fs::write(dir.join("a.txt"), "阪本 ㄅㄢˇ ㄅㄣˇ\n下營 ㄒㄧㄚˋ ㄧㄥˊ\n").unwrap();
        assert_eq!(store.enabled()[0].phrases(&syl("ㄅㄢˇ ㄅㄣˇ")), ["阪本"]);

        // 資料夾不存在就是沒有主題詞庫。
        let none = PackStore::open(dir.join("missing"));
        assert!(none.enabled().is_empty() && none.list().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
