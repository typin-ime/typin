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
//! 官方主題詞庫切成幾個小詞庫時，每個小詞庫是一個檔，多寫幾個選填的欄位（見
//! [`PackMeta`]），設定介面就把同一個群組的排在一起，可以整組開關。
//!
//! 資料夾裡每個 `*.txt` 是一個主題詞庫；`enabled.list` 一行一個，列出開啟中的主題詞庫
//! （檔名去掉 `.txt`），先列的在下面。沒列到的就是關閉。`paused.list` 格式相同，記著整組
//! 關掉的群組原本開了哪幾個。

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ime_core::UserDictData;
use ime_core::user_dict::{MAX_LAYERS, merge_packs};

use crate::{FileStamp, UserDictError, format_entries, parse_user_dict_bytes, read_stamp};

/// 開啟中的主題詞庫清單檔。
const ENABLED_FILE: &str = "enabled.list";

/// 整組關掉時原本開著的小詞庫，整組打開時恢復。
const PAUSED_FILE: &str = "paused.list";

/// 移除的主題詞庫改成這個副檔名，復原時再改回來。
const REMOVED_EXTENSION: &str = "removed";

/// 主題詞庫的中繼資料；檔案沒寫的欄位是空字串。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackMeta {
    pub name: String,
    pub version: String,
    pub source: String,
    pub license: String,
    /// 屬於哪個群組；空的就是單獨一個主題詞庫，下面三欄也用不到。
    pub group: String,
    /// 在群組裡歸在哪一類，例如「依作品」。
    pub category: String,
    /// 在群組裡排第幾個，從 1 開始。
    pub order: String,
    /// 讓人一眼認出內容的幾個詞，以空白分隔。
    pub samples: String,
    /// 群組是使用者自己匯入的，不是官方的；名稱一樣也不會混在一起。
    pub imported: bool,
}

impl PackMeta {
    /// 欄位名稱與值，依寫進檔案的順序。群組的欄位沒寫就不列。
    pub fn fields(&self) -> Vec<(&'static str, &str)> {
        let always = [
            ("名稱", self.name.as_str()),
            ("版本", &self.version),
            ("來源", &self.source),
            ("授權", &self.license),
        ];
        let grouped = [
            ("群組", self.group.as_str()),
            ("分類", &self.category),
            ("順序", &self.order),
            ("代表詞", &self.samples),
            ("匯入", if self.imported { "是" } else { "" }),
        ];
        let written = grouped.into_iter().filter(|(_, value)| !value.is_empty());
        always.into_iter().chain(written).collect()
    }

    /// 認出群組的字串，沒有群組時是 `None`。官方的就是群組名稱。
    pub fn group_id(&self) -> Option<String> {
        match (self.group.as_str(), self.imported) {
            ("", _) => None,
            (group, false) => Some(group.to_owned()),
            (group, true) => Some(format!("匯入/{group}")),
        }
    }

    /// 讀第一個詞條之前的 `# 欄位：值`；不認得的當成註解。
    pub fn parse(text: &str) -> Self {
        let mut meta = Self::default();
        let header = text
            .trim_start_matches('\u{FEFF}')
            .lines()
            .map(str::trim)
            .take_while(|l| l.is_empty() || l.starts_with('#'));
        for line in header {
            let comment = line.trim_start_matches('#');
            let Some((key, value)) = comment.split_once(['：', ':']) else {
                continue;
            };
            let (key, value) = (key.trim(), value.trim());
            if key == "匯入" {
                meta.imported = value == "是";
            } else if let Some(field) = meta.field(key) {
                *field = value.to_owned();
            }
        }
        meta
    }

    fn field(&mut self, key: &str) -> Option<&mut String> {
        match key {
            "名稱" => Some(&mut self.name),
            "版本" => Some(&mut self.version),
            "來源" => Some(&mut self.source),
            "授權" => Some(&mut self.license),
            "群組" => Some(&mut self.group),
            "分類" => Some(&mut self.category),
            "順序" => Some(&mut self.order),
            "代表詞" => Some(&mut self.samples),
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
        let meta = PackMeta::parse(text);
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
    merged: Mutex<Merged>,
}

/// 上次合併的主題詞庫。每條連線都要用，沒有變就共用同一份。
#[derive(Debug, Default)]
struct Merged {
    from: Vec<Arc<UserDictData>>,
    layers: Vec<Arc<UserDictData>>,
}

impl PackStore {
    pub fn open(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            cache: Mutex::default(),
            merged: Mutex::default(),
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

    /// 移除整個群組，回傳移除的小詞庫與它們原本是否開啟。有一個移不走就全部放回去。
    pub fn remove_group(&self, group: &str) -> io::Result<Vec<(String, bool)>> {
        let mut removed = Vec::new();
        for id in self.members(group) {
            match self.remove(&id) {
                Ok(was_enabled) => removed.push((id, was_enabled)),
                Err(e) => {
                    let _ = self.restore_all(&removed);
                    return Err(e);
                }
            }
        }
        Ok(removed)
    }

    /// 復原 [`remove_group`](Self::remove_group) 移除的。
    pub fn restore_all(&self, removed: &[(String, bool)]) -> io::Result<()> {
        for (id, enabled) in removed {
            self.restore(id, *enabled)?;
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

    /// 開啟中的主題詞庫，由下而上，直接交給組字狀態機；能併成一層的已經併好
    /// （見 [`merge_packs`]）。讀不進來的略過並印出原因。
    pub fn enabled(&self) -> Vec<Arc<UserDictData>> {
        let packs: Vec<_> = self
            .enabled_ids()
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
            .collect();
        let mut merged = self.merged.lock().expect("merged packs lock");
        let same = merged.from.len() == packs.len()
            && std::iter::zip(&merged.from, &packs).all(|(a, b)| Arc::ptr_eq(a, b));
        if !same {
            merged.layers = merge_packs(&packs);
            merged.from = packs;
        }
        merged.layers.clone()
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
        // 另外選過，就不再恢復整組關掉之前的選擇。
        if let Some(group) = file.as_deref().and_then(|file| self.group_of(file)) {
            self.pause(&self.members(&group), &[])?;
        }
        match file {
            Some(file) if on => ids.push(file),
            _ => ids.retain(|x| !same_id(x, id)),
        }
        self.write_enabled(&ids)
    }

    /// 開關整個群組，`group` 是 [`PackMeta::group_id`]，以下都是。關掉時記住開了哪幾個小詞庫，打開時恢復；沒有記住的就全部開啟。
    pub fn set_group_enabled(&self, group: &str, on: bool) -> io::Result<()> {
        let members = self.members(group);
        let mut ids = self.enabled_ids()?;
        if on {
            if members.iter().any(|m| contains_id(&ids, m)) {
                return Ok(());
            }
            let paused = self.read_list(PAUSED_FILE)?;
            let chosen: Vec<String> = members
                .iter()
                .filter(|m| contains_id(&paused, m))
                .cloned()
                .collect();
            return self.enable_all(ids, if chosen.is_empty() { members } else { chosen });
        }
        let chosen: Vec<String> = ids
            .iter()
            .filter(|id| contains_id(&members, id))
            .cloned()
            .collect();
        // 先記住再關，中途失敗時才不會忘了原本的選擇。已經關著就保留上次記住的。
        if chosen.is_empty() {
            return Ok(());
        }
        self.pause(&members, &chosen)?;
        ids.retain(|id| !contains_id(&members, id));
        self.write_enabled(&ids)
    }

    /// 開啟群組裡的每一個小詞庫。
    pub fn enable_whole_group(&self, group: &str) -> io::Result<()> {
        self.enable_all(self.enabled_ids()?, self.members(group))
    }

    /// 安裝或更新 `from` 資料夾裡的一整個群組，回傳小詞庫的數量。
    ///
    /// 已經有的維持原本的開關。原本整組都開著、或開著切開之前的單一詞庫，新增的也開啟；
    /// 新版沒有的小詞庫與切開之前的單一詞庫會移除。
    pub fn install_group(&self, from: &Path) -> io::Result<usize> {
        let source = Self::open(from);
        let new: Vec<(String, Arc<PhrasePack>)> = source
            .ids()
            .into_iter()
            .filter_map(|id| Some((source.load(&id).ok()?, id)))
            .filter(|(pack, _)| !pack.meta.group.is_empty() && !pack.meta.imported)
            .map(|(pack, id)| (id, pack))
            .collect();
        let Some((_, first)) = new.first() else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("{} 裡沒有主題詞庫群組", from.display()),
            ));
        };
        let meta = &first.meta;
        if new.iter().any(|(_, pack)| pack.meta.group != meta.group) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} 裡有不只一個群組", from.display()),
            ));
        }

        let old = self.members(&meta.group);
        let enabled = self.enabled_ids()?;
        // 切開之前的詞庫名稱就是群組名稱；授權不同的是使用者自己做的，不能動。
        let whole: Vec<String> = self
            .list()
            .into_iter()
            .filter(|entry| {
                entry.pack.as_ref().is_ok_and(|p| {
                    p.meta.group.is_empty()
                        && p.meta.name == meta.group
                        && p.meta.license == meta.license
                })
            })
            .map(|entry| entry.id)
            .collect();
        let all_on = !old.is_empty() && old.iter().all(|id| contains_id(&enabled, id));
        let enable_new = all_on || whole.iter().any(|id| contains_id(&enabled, id));

        for (id, _) in &new {
            self.write(id, &std::fs::read_to_string(source.path(id))?)?;
        }
        let ids: Vec<String> = new.into_iter().map(|(id, _)| id).collect();
        if enable_new {
            self.enable_all(enabled, ids.clone())?;
        }
        for id in old.iter().chain(&whole).filter(|id| !contains_id(&ids, id)) {
            self.remove(id)?;
        }
        Ok(ids.len())
    }

    /// 屬於 `group` 的小詞庫，依檔名排序。
    fn members(&self, group: &str) -> Vec<String> {
        let mut ids = self.ids();
        ids.retain(|id| self.group_of(id).as_deref() == Some(group));
        ids
    }

    fn group_of(&self, id: &str) -> Option<String> {
        self.load(id).ok()?.meta.group_id()
    }

    /// 記住 `members` 這個群組關掉之前開了 `chosen`。
    fn pause(&self, members: &[String], chosen: &[String]) -> io::Result<()> {
        let before = self.read_list(PAUSED_FILE)?;
        let mut paused = before.clone();
        paused.retain(|id| !contains_id(members, id));
        paused.extend_from_slice(chosen);
        if paused == before {
            return Ok(());
        }
        self.write_list(PAUSED_FILE, &paused)
    }

    fn enable_all(&self, mut ids: Vec<String>, more: Vec<String>) -> io::Result<()> {
        for id in more {
            if !contains_id(&ids, &id) {
                ids.push(id);
            }
        }
        self.write_enabled(&ids)
    }

    fn enabled_ids(&self) -> io::Result<Vec<String>> {
        self.read_list(ENABLED_FILE)
    }

    fn write_enabled(&self, ids: &[String]) -> io::Result<()> {
        if ids.len() >= MAX_LAYERS && ids.len() > self.enabled_ids()?.len() {
            return Err(io::Error::other(format!(
                "最多同時開啟 {} 個主題詞庫",
                MAX_LAYERS - 1
            )));
        }
        self.write_list(ENABLED_FILE, ids)
    }

    fn write_list(&self, file: &str, ids: &[String]) -> io::Result<()> {
        let mut text = String::new();
        for id in ids {
            text.push_str(id);
            text.push('\n');
        }
        let path = self.dir.join(file);
        let tmp = path.with_extension("list.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &path)
    }

    fn read_list(&self, file: &str) -> io::Result<Vec<String>> {
        let text = match std::fs::read_to_string(self.dir.join(file)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            text => text?,
        };
        let mut ids: Vec<String> = Vec::new();
        for id in text.trim_start_matches('\u{FEFF}').lines().map(str::trim) {
            if !id.is_empty() && !contains_id(&ids, id) {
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

fn contains_id(ids: &[String], id: &str) -> bool {
    ids.iter().any(|x| same_id(x, id))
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
                ..PackMeta::default()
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
        assert_eq!(on.len(), 1, "併成一層，查詢才不會隨詞庫數量變慢");
        assert_eq!(on[0].phrases(&syl("ㄒㄧㄚˋ ㄧㄥˊ")), ["下營"]);
        assert_eq!(on[0].phrases(&syl("ㄅㄢˇ ㄅㄣˇ")), ["坂本"]);
        assert!(Arc::ptr_eq(&on[0], &engine.enabled()[0]), "每條連線共用");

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

    const GROUPED: &str = "# 名稱：{}\n# 版本：2\n# 來源：\n# 授權：CC0 1.0\n# 群組：動漫與遊戲\n# 分類：依作品\n# 順序：2\n# 代表詞：坂本 伊拉橋\n坂本 ㄅㄢˇ ㄅㄣˇ\n";

    fn on(store: &PackStore) -> Vec<String> {
        let list = store.list().into_iter();
        list.filter(|e| e.enabled).map(|e| e.id).collect()
    }

    #[test]
    fn a_group_remembers_its_choices_while_it_is_off() {
        let dir = temp_dir("packs-group");
        let store = PackStore::open(&dir);
        for id in ["g-a", "g-b", "g-c"] {
            store.write(id, GROUPED).unwrap();
        }
        store.write("mine", "下營 ㄒㄧㄚˋ ㄧㄥˊ\n").unwrap();
        store.set_enabled("mine", true).unwrap();
        let pack = store.list().remove(0).pack.unwrap();
        assert_eq!(
            (&*pack.meta.group, &*pack.meta.category, &*pack.meta.order),
            ("動漫與遊戲", "依作品", "2")
        );
        assert_eq!(pack.meta.samples, "坂本 伊拉橋");
        assert_eq!(pack.to_text(), GROUPED);

        // 沒有選過就全開；別的主題詞庫不受影響。
        store.set_group_enabled("動漫與遊戲", true).unwrap();
        assert_eq!(on(&store), ["g-a", "g-b", "g-c", "mine"]);
        store.set_enabled("g-b", false).unwrap();
        store.set_group_enabled("動漫與遊戲", false).unwrap();
        assert_eq!(on(&store), ["mine"]);
        // 重新啟動之後仍記得；重複關掉不會忘記。
        let store = PackStore::open(&dir);
        store.set_group_enabled("動漫與遊戲", false).unwrap();
        store.set_group_enabled("動漫與遊戲", true).unwrap();
        assert_eq!(on(&store), ["g-a", "g-c", "mine"]);

        // 群組關著時打開一個，就只開那一個，之後也以它為準。
        store.set_group_enabled("動漫與遊戲", false).unwrap();
        store.set_enabled("g-b", true).unwrap();
        assert_eq!(on(&store), ["g-b", "mine"]);
        store.set_enabled("g-b", false).unwrap();
        store.set_group_enabled("動漫與遊戲", true).unwrap();
        assert_eq!(on(&store), ["g-a", "g-b", "g-c", "mine"]);

        store.set_enabled("g-a", false).unwrap();
        store.enable_whole_group("動漫與遊戲").unwrap();
        assert_eq!(on(&store).len(), 4);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn installing_a_group_replaces_the_whole_pack_and_keeps_choices() {
        let dir = temp_dir("packs-install");
        let from = PackStore::open(dir.join("new"));
        for id in ["g-a", "g-b"] {
            from.write(id, GROUPED).unwrap();
        }
        // 授權說明也放在同一個資料夾，不是主題詞庫。
        from.write("g.NOTICE", "授權：CC0 1.0\n").unwrap();
        let store = PackStore::open(dir.join("packs"));
        store.write("old", ANIME).unwrap();
        // 使用者自己取了一樣的名稱。
        let mine = ANIME.replace("CC0 1.0", "僅供個人使用");
        store.write("mine", &mine).unwrap();
        store.set_enabled("old", true).unwrap();

        assert_eq!(store.install_group(&from.dir).unwrap(), 2);
        assert_eq!(on(&store), ["g-a", "g-b"]);
        let ids: Vec<String> = store.list().into_iter().map(|e| e.id).collect();
        assert_eq!(ids, ["g-a", "g-b", "mine"]);

        // 更新：整組開著時新增的也開，不再有的移除。
        from.write("g-c", GROUPED).unwrap();
        std::fs::remove_file(from.path("g-b")).unwrap();
        store.install_group(&from.dir).unwrap();
        assert_eq!(on(&store), ["g-a", "g-c"]);
        // 只開一部分時，新增的不會自己打開。
        store.set_enabled("g-a", false).unwrap();
        from.write("g-d", GROUPED).unwrap();
        store.install_group(&from.dir).unwrap();
        assert_eq!(on(&store), ["g-c"]);

        assert!(store.install_group(&dir.join("missing")).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_imported_group_never_mixes_with_an_official_one_of_the_same_name() {
        let dir = temp_dir("packs-imported");
        let from = PackStore::open(dir.join("new"));
        from.write("g-a", GROUPED).unwrap();
        let store = PackStore::open(dir.join("packs"));
        let mine = GROUPED.replace("# 代表詞", "# 匯入：是\n# 代表詞");
        store.write("mine-1", &mine).unwrap();
        store.write("mine-2", &mine).unwrap();
        let pack = store.list().remove(0).pack.unwrap();
        assert!(pack.meta.imported);
        assert_eq!(PhrasePack::parse(pack.to_text().as_bytes()).unwrap(), *pack);

        // 安裝同名的官方群組，不會動到自己匯入的。
        store.set_enabled("mine-1", true).unwrap();
        store.install_group(&from.dir).unwrap();
        assert_eq!(store.list().len(), 3);
        store.set_group_enabled("動漫與遊戲", true).unwrap();
        assert_eq!(on(&store), ["g-a", "mine-1"]);

        // 整組移除再復原，開關和原本一樣。
        let removed = store.remove_group("匯入/動漫與遊戲").unwrap();
        assert_eq!(removed, [("mine-1".into(), true), ("mine-2".into(), false)]);
        assert_eq!(store.list().len(), 1);
        store.restore_all(&removed).unwrap();
        assert_eq!(on(&store), ["g-a", "mine-1"]);
        assert_eq!(store.list().len(), 3);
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
        assert_eq!(store.enabled()[0].added().len(), 2);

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
