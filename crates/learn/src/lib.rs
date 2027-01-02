//! 使用者層（[`UserLayer`]：使用者詞庫與學習紀錄），以及和使用者詞庫同一格式的主題詞庫檔（[`PackStore`]）。
//!
//! 設計約束見 `docs/adr/0006-layered-capped-user-learning.md`：基礎模型永不修改；
//! 只從明確信號學習；權重有上限並隨時間衰減。
//!
//! # 使用者詞庫檔格式（UTF-8）
//!
//! ```text
//! # Typin 使用者詞庫
//! # 加入詞彙：詞彙 <空白> 音節...
//! # 隱藏基礎詞：-詞彙 <空白> 音節...（或 - <空白> 詞彙 <空白> 音節...）
//! 欣酷音 ㄒㄧㄣ ㄎㄨˋ ㄧㄣ
//! -坂本 ㄅㄢˇ ㄅㄣˇ
//! ```

mod data_files;
mod glyphs;
mod learned;
mod pack;
mod quick_phrases;
mod removal;
mod text_file;

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use ime_core::decoder::MAX_WORD_SYLLABLES;
use ime_core::{Syllable, UserDict, UserDictData};

pub use data_files::{BUNDLED_SERIAL, DataFiles, DataSet, install_data, remove_old_data};
pub use glyphs::{GlyphFile, glyphs_path_beside};
pub use learned::{
    LearnedFile, UserLayer, format_learned, learned_path_beside, load_learned, parse_learned,
    today, write_learned,
};
pub use pack::{PackEntry, PackMeta, PackStore, PhrasePack, packs_dir_beside};
pub use quick_phrases::{AddPhraseError, QuickPhraseFile, quick_phrases_path_beside};

const FILE_HEADER: &str = "\
# Typin 使用者詞庫（UTF-8 純文字，可直接編輯與備份）\n\
# 加入使用者詞：詞彙 音節1 音節2 ...\n\
# 隱藏基礎詞：-詞彙 音節1 音節2 ...\n";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserDictError {
    InvalidUtf8,
    Corrupt { line: usize, reason: String },
}

impl fmt::Display for UserDictError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUtf8 => write!(f, "user dictionary is not valid UTF-8"),
            Self::Corrupt { line, reason } => {
                write!(f, "corrupt user dictionary at line {line}: {reason}")
            }
        }
    }
}

impl std::error::Error for UserDictError {}

/// 從位元組解析 UTF-8 純文字格式的使用者詞庫。
pub fn parse_user_dict_bytes(bytes: &[u8]) -> Result<UserDictData, UserDictError> {
    let text = std::str::from_utf8(bytes).map_err(|_| UserDictError::InvalidUtf8)?;
    parse_user_dict(text)
}

/// 解析 UTF-8 純文字格式的使用者詞庫。
pub fn parse_user_dict(input: &str) -> Result<UserDictData, UserDictError> {
    let mut data = UserDictData::new();
    let input = input.strip_prefix('\u{FEFF}').unwrap_or(input);
    for (idx, raw) in input.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let first = parts.next().expect("non-empty line");
        let (hidden, word) = if first == "-" {
            let Some(w) = parts.next() else {
                return Err(UserDictError::Corrupt {
                    line: line_no,
                    reason: "missing word after '-'".into(),
                });
            };
            (true, w)
        } else if let Some(rest) = first.strip_prefix('-') {
            if rest.is_empty() {
                return Err(UserDictError::Corrupt {
                    line: line_no,
                    reason: "empty hidden word".into(),
                });
            }
            (true, rest)
        } else {
            (false, first)
        };

        let mut syllables = Vec::new();
        for tok in parts {
            let syl: Syllable = tok.parse().map_err(|_| UserDictError::Corrupt {
                line: line_no,
                reason: format!("invalid syllable '{tok}'"),
            })?;
            syllables.push(syl);
        }
        if syllables.is_empty() || syllables.len() > MAX_WORD_SYLLABLES {
            return Err(UserDictError::Corrupt {
                line: line_no,
                reason: format!(
                    "expected 1..={MAX_WORD_SYLLABLES} syllables, got {}",
                    syllables.len()
                ),
            });
        }
        if hidden {
            data.insert_hidden(syllables, word.to_owned());
        } else {
            data.insert_added(syllables, word.to_owned());
        }
    }
    Ok(data)
}

/// 將使用者詞庫序列化成人可讀的 UTF-8 文字格式。
pub fn format_user_dict(data: &UserDictData) -> String {
    String::from(FILE_HEADER) + &format_entries(data)
}

/// 詞條部分（不含檔頭），使用者詞庫與主題詞庫共用。
fn format_entries(data: &UserDictData) -> String {
    let mut out = String::new();
    for (syllables, words) in data.added() {
        let reading = format_syllables(syllables);
        for word in words {
            out.push_str(word);
            out.push(' ');
            out.push_str(&reading);
            out.push('\n');
        }
    }
    for (syllables, word) in data.hidden() {
        let reading = format_syllables(syllables);
        out.push('-');
        out.push_str(word);
        out.push(' ');
        out.push_str(&reading);
        out.push('\n');
    }
    out
}

fn format_syllables(syllables: &[Syllable]) -> String {
    let mut out = String::new();
    for (i, s) in syllables.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(&s.to_string());
    }
    out
}

/// 預設使用者詞庫路徑：`%APPDATA%\Typin\user_dict.txt`。
pub fn default_user_dict_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|dir| PathBuf::from(dir).join("Typin").join("user_dict.txt"))
}

/// 使用者層的檔案位置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserFiles {
    /// 使用者詞庫；學習紀錄在 [`learned_path_beside`]，快速片語在 [`quick_phrases_path_beside`]，
    /// 字形偏好在 [`glyphs_path_beside`]。
    pub user_dict: PathBuf,
    /// 主題詞庫的資料夾。
    pub packs_dir: PathBuf,
    /// 工作列圖示。註冊時登記的是預設位置，所以和主題詞庫一樣不跟著 `folder` 搬。
    pub taskbar_icon: PathBuf,
    /// 匯入的圖片（候選窗背景與工作列圖示），也不跟著搬。
    pub pictures_dir: PathBuf,
}

impl UserFiles {
    /// 引擎與設定介面共用的規則：`explicit`（命令列的 `--user-dict`）優先，其次是使用者選的
    /// `folder`，最後是預設位置（找不到 `%APPDATA%` 時是 `None`）。
    ///
    /// `folder` 只搬使用者層；主題詞庫留在預設位置，換資料夾時才不會全部不見。
    pub fn locate(explicit: Option<PathBuf>, folder: Option<PathBuf>) -> Option<Self> {
        if let Some(user_dict) = explicit {
            return Some(Self {
                packs_dir: packs_dir_beside(&user_dict),
                taskbar_icon: user_dict.with_file_name("taskbar.ico"),
                pictures_dir: user_dict.with_file_name("pictures"),
                user_dict,
            });
        }
        let default = default_user_dict_path()?;
        Some(Self {
            packs_dir: packs_dir_beside(&default),
            taskbar_icon: default.with_file_name("taskbar.ico"),
            pictures_dir: default.with_file_name("pictures"),
            user_dict: folder.map_or(default, |f| f.join("user_dict.txt")),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    modified: Option<SystemTime>,
    len: u64,
}

fn read_stamp(path: &Path) -> Option<FileStamp> {
    let meta = fs::metadata(path).ok()?;
    Some(FileStamp {
        modified: meta.modified().ok(),
        len: meta.len(),
    })
}

/// 把損毀的詞庫檔改名保留（不覆蓋既有備份），回傳備份路徑。
fn quarantine_corrupt_file(path: &Path) -> Option<PathBuf> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("user_dict");
    let ext = path.extension().and_then(|s| s.to_str());
    for attempt in 0u32..1000 {
        let name = match (attempt, ext) {
            (0, Some(e)) => format!("{stem}.corrupt.{e}"),
            (0, None) => format!("{stem}.corrupt"),
            (n, Some(e)) => format!("{stem}.corrupt.{n}.{e}"),
            (n, None) => format!("{stem}.corrupt.{n}"),
        };
        let target = parent.join(name);
        if !target.exists() {
            if fs::rename(path, &target).is_ok() {
                return Some(target);
            }
            return None;
        }
    }
    None
}

#[derive(Debug)]
struct State {
    data: Arc<UserDictData>,
    stamp: Option<FileStamp>,
}

/// 對應到磁碟文字檔的使用者詞庫。
///
/// - 檔案不存在時以空詞庫啟動。
/// - 檔案損毀時自動改名保留原檔（`*.corrupt.*`），並以空詞庫繼續運作。
/// - 每次 `snapshot()` 檢查檔案中繼資料，手動編輯後立即重新載入生效。
#[derive(Debug)]
pub struct UserDictFile {
    path: PathBuf,
    state: Mutex<State>,
}

impl UserDictFile {
    pub fn open(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let loaded = load_or_quarantine(&path, parse_user_dict_bytes).unwrap_or_default();
        Self {
            path,
            state: Mutex::new(loaded.into()),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 立刻重新讀取磁碟上的使用者詞庫。
    pub fn reload(&self) {
        let mut state = self.state.lock().expect("user dict file lock");
        self.sync_locked(&mut state);
    }

    /// 解除基礎詞的隱藏。回傳是否原本隱藏著。
    pub fn unhide_phrase(&self, syllables: &[Syllable], text: &str) -> bool {
        self.mutate(|d| d.remove_hidden(syllables, text))
    }

    /// 檔案改過就重新載入。`false` 是現在讀不到，這時不能寫檔，否則會蓋掉沒讀到的內容。
    fn sync_locked(&self, state: &mut State) -> bool {
        let current = read_stamp(&self.path);
        if current == state.stamp {
            return true;
        }
        let Some(next) = load_or_quarantine(&self.path, parse_user_dict_bytes) else {
            return false;
        };
        *state = next.into();
        true
    }

    fn mutate(&self, f: impl FnOnce(&mut UserDictData) -> bool) -> bool {
        let mut state = self.state.lock().expect("user dict file lock");
        if !self.sync_locked(&mut state) {
            return false;
        }
        let mut next = (*state.data).clone();
        if !f(&mut next) {
            return false;
        }
        if write_atomic(&self.path, &format_user_dict(&next)).is_ok() {
            state.stamp = read_stamp(&self.path);
        }
        state.data = Arc::new(next);
        true
    }
}

impl UserDict for UserDictFile {
    fn snapshot(&self) -> Arc<UserDictData> {
        let mut state = self.state.lock().expect("user dict file lock");
        self.sync_locked(&mut state);
        Arc::clone(&state.data)
    }

    fn add_phrase(&self, syllables: &[Syllable], text: &str) -> bool {
        self.mutate(|d| d.insert_added(syllables.to_vec(), text.to_owned()))
    }

    fn remove_phrase(&self, syllables: &[Syllable], text: &str) -> bool {
        self.mutate(|d| d.remove_added(syllables, text))
    }

    fn hide_phrase(&self, syllables: &[Syllable], text: &str) -> bool {
        self.mutate(|d| d.insert_hidden(syllables.to_vec(), text.to_owned()))
    }
}

/// 從檔案載入的內容，以及載入當下的檔案狀態（檔案不存在時沒有）。
#[derive(Debug, Default)]
struct Loaded<T> {
    data: T,
    stamp: Option<FileStamp>,
    /// 檔案損毀，已經改名保留；`data` 是空的。
    corrupt: bool,
}

impl From<Loaded<UserDictData>> for State {
    fn from(loaded: Loaded<UserDictData>) -> Self {
        Self {
            data: Arc::new(loaded.data),
            stamp: loaded.stamp,
        }
    }
}

/// 載入使用者層的檔案；若內容損毀則改名保留並回傳空的內容。
/// 若僅為暫時性 I/O 讀取錯誤（例如外部編輯器存檔瞬間鎖定）則回傳 `None`，保留舊快照待下次重試。
fn load_or_quarantine<T: Default>(
    path: &Path,
    parse: impl Fn(&[u8]) -> Result<T, UserDictError>,
) -> Option<Loaded<T>> {
    let Some(stamp) = read_stamp(path) else {
        return Some(Loaded::default());
    };
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(Loaded::default()),
        Err(_) => return None,
    };
    match parse(&bytes) {
        Ok(data) => Some(Loaded {
            data,
            stamp: Some(stamp),
            corrupt: false,
        }),
        Err(_) => {
            // 改不了名就當作暫時讀不到：留在原地的檔案不能被空的內容蓋掉。
            let backup = quarantine_corrupt_file(path)?;
            eprintln!("ime-learn: corrupt file moved to {}", backup.display());
            Some(Loaded {
                corrupt: true,
                ..Loaded::default()
            })
        }
    }
}

fn write_atomic(path: &Path, content: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("txt.tmp");
    fs::write(&tmp, content)?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_ID: AtomicU64 = AtomicU64::new(1);

    pub(crate) fn temp_dir(label: &str) -> PathBuf {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("typin-learn-{label}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    pub(crate) fn syl(s: &str) -> Vec<Syllable> {
        s.split_whitespace().map(|x| x.parse().unwrap()).collect()
    }

    #[test]
    fn parse_and_format_round_trip() {
        let text = "\
# 註解行
欣酷音 ㄒㄧㄣ ㄎㄨˋ ㄧㄣ

-坂本 ㄅㄢˇ ㄅㄣˇ
- 舊詞 ㄐㄧㄡˋ ㄘˊ
";
        let data = parse_user_dict(text).unwrap();
        assert_eq!(data.phrases(&syl("ㄒㄧㄣ ㄎㄨˋ ㄧㄣ")), ["欣酷音"]);
        assert!(data.is_hidden(&syl("ㄅㄢˇ ㄅㄣˇ"), "坂本"));
        assert!(data.is_hidden(&syl("ㄐㄧㄡˋ ㄘˊ"), "舊詞"));

        let written = format_user_dict(&data);
        let reparsed = parse_user_dict(&written).unwrap();
        assert_eq!(reparsed, data);

        // 同一詞先加再隱藏時，隱藏應覆蓋加入而不殘留。
        let override_data = parse_user_dict("坂本 ㄅㄢˇ ㄅㄣˇ\n-坂本 ㄅㄢˇ ㄅㄣˇ\n").unwrap();
        assert!(override_data.is_hidden(&syl("ㄅㄢˇ ㄅㄣˇ"), "坂本"));
        assert!(override_data.phrases(&syl("ㄅㄢˇ ㄅㄣˇ")).is_empty());

        // 非 UTF-8 位元組回傳 InvalidUtf8。
        assert_eq!(
            parse_user_dict_bytes(&[0xFF, 0xFE]),
            Err(UserDictError::InvalidUtf8)
        );
    }

    #[test]
    fn corrupt_file_is_quarantined_and_store_continues_empty() {
        let dir = temp_dir("corrupt");
        let path = dir.join("user_dict.txt");
        let bad = "欣酷音 NOT_ZHUYIN\n";
        fs::write(&path, bad).unwrap();

        let store = UserDictFile::open(&path);
        assert!(store.snapshot().is_empty());
        assert!(!path.exists(), "corrupt original should be renamed aside");

        let backup = dir.join("user_dict.corrupt.txt");
        assert!(backup.exists(), "corrupt backup should exist");
        assert_eq!(fs::read_to_string(&backup).unwrap(), bad);

        // 之後仍可正常加詞並寫入新檔。
        assert!(store.add_phrase(&syl("ㄒㄧㄣ ㄎㄨˋ ㄧㄣ"), "欣酷音"));
        assert!(path.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn manual_edit_reloads_automatically_on_snapshot() {
        let dir = temp_dir("reload");
        let path = dir.join("user_dict.txt");
        let store = UserDictFile::open(&path);
        assert!(store.snapshot().is_empty());

        // 模擬使用者手動建立／編輯詞庫文字檔。
        fs::write(&path, "欣酷音 ㄒㄧㄣ ㄎㄨˋ ㄧㄣ\n-坂本 ㄅㄢˇ ㄅㄣˇ\n").unwrap();
        let snap = store.snapshot();
        assert_eq!(snap.phrases(&syl("ㄒㄧㄣ ㄎㄨˋ ㄧㄣ")), ["欣酷音"]);
        assert!(snap.is_hidden(&syl("ㄅㄢˇ ㄅㄣˇ"), "坂本"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn mutations_persist_across_reopen() {
        let dir = temp_dir("persist");
        let path = dir.join("user_dict.txt");
        {
            let store = UserDictFile::open(&path);
            assert!(store.add_phrase(&syl("ㄒㄧㄣ ㄎㄨˋ ㄧㄣ"), "欣酷音"));
            assert!(store.hide_phrase(&syl("ㄅㄢˇ ㄅㄣˇ"), "坂本"));
            assert!(store.add_phrase(&syl("ㄋㄧˇ ㄏㄠˇ"), "泥好"));
            assert!(store.remove_phrase(&syl("ㄋㄧˇ ㄏㄠˇ"), "泥好"));
        }
        let reopened = UserDictFile::open(&path);
        let snap = reopened.snapshot();
        assert_eq!(snap.phrases(&syl("ㄒㄧㄣ ㄎㄨˋ ㄧㄣ")), ["欣酷音"]);
        assert!(snap.is_hidden(&syl("ㄅㄢˇ ㄅㄣˇ"), "坂本"));
        assert!(snap.phrases(&syl("ㄋㄧˇ ㄏㄠˇ")).is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
