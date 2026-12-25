//! 使用者的快速片語檔（格式見 [`ime_core::QuickPhrase`]）。

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ime_core::{MAX_PHRASES_PER_KEYWORD, QuickPhrase, QuickPhrases};

use crate::text_file::TextFile;

const FILE_HEADER: &str = "\
# Typin 注音快速片語（UTF-8 純文字，可直接編輯與備份）
# 一行一個：關鍵詞、空格或 Tab、內容。內容裡的 \\n 是換行，\\\\ 是反斜線。
# 例如（去掉最前面的 # 就會生效）：
# 地址 臺北市信義區市府路 1 號
";

/// 快速片語檔放在使用者詞庫旁邊，跟著使用者選的資料夾走。
pub fn quick_phrases_path_beside(user_dict: &Path) -> PathBuf {
    user_dict.with_file_name("quick_phrases.txt")
}

/// 為什麼加不進去。
#[derive(Debug)]
pub enum AddPhraseError {
    /// 已經有一樣的。
    Exists,
    /// 這個關鍵詞已經有 [`MAX_PHRASES_PER_KEYWORD`] 個，再加也不會出現在候選裡。
    TooMany,
    /// 檔案讀不到或寫不進去，內容沒有動。
    Io(io::Error),
}

impl fmt::Display for AddPhraseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exists => write!(f, "the phrase already exists"),
            Self::TooMany => write!(f, "too many phrases for this keyword"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for AddPhraseError {}

impl From<io::Error> for AddPhraseError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// 對應到磁碟文字檔的快速片語；檔案不存在就是一個都沒有。
#[derive(Debug)]
pub struct QuickPhraseFile(TextFile<QuickPhrases>);

impl QuickPhraseFile {
    pub fn open(path: impl Into<PathBuf>) -> Self {
        Self(TextFile::open(
            path.into(),
            FILE_HEADER,
            QuickPhrases::parse,
        ))
    }

    pub fn path(&self) -> &Path {
        self.0.path()
    }

    /// 現在的內容；檔案改過就重新載入。暫時讀不到時沿用上次的。
    pub fn snapshot(&self) -> Arc<QuickPhrases> {
        self.0.snapshot()
    }

    /// 直接讀一次檔案；讀不到或不是 UTF-8 時說明原因。
    pub fn load(&self) -> io::Result<QuickPhrases> {
        self.0.load()
    }

    /// 還沒有檔案時建立一個只有說明的，讓使用者打開來編輯。
    pub fn create_if_missing(&self) -> io::Result<()> {
        self.0.create_if_missing()
    }

    /// 加一個。`line` 是把剛刪掉的放回第幾行（0 起算），這時不檢查重複與上限，否則手改過的檔案
    /// 會救不回來；`None` 是新增，放在最後。
    pub fn add(&self, phrase: &QuickPhrase, line: Option<usize>) -> Result<(), AddPhraseError> {
        let text = self.0.read()?;
        let phrases = QuickPhrases::parse(&text);
        if line.is_none() && phrases.iter().any(|p| p == phrase) {
            return Err(AddPhraseError::Exists);
        }
        if line.is_none() && phrases.find(&phrase.keyword).count() >= MAX_PHRASES_PER_KEYWORD {
            return Err(AddPhraseError::TooMany);
        }
        Ok(self.0.edit(&text, |lines| {
            let at = line.unwrap_or(lines.len()).min(lines.len());
            lines.insert(at, phrase.to_line());
        })?)
    }

    /// 刪掉一個，回傳它原本在第幾行（給 [`add`](Self::add) 放回去）；本來就沒有時是 `None`。
    pub fn remove(&self, phrase: &QuickPhrase) -> io::Result<Option<usize>> {
        let text = self.0.read()?;
        let same = |line: &str| QuickPhrase::parse_line(line).as_ref() == Some(phrase);
        let body = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
        let Some(at) = body.lines().position(same) else {
            return Ok(None);
        };
        self.0.edit(&text, |lines| lines.remove(at))?;
        Ok(Some(at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::temp_dir;
    use std::fs;

    fn phrase(keyword: &str, content: &str) -> QuickPhrase {
        QuickPhrase::new(keyword, content).unwrap()
    }

    fn contents(file: &QuickPhraseFile) -> Vec<String> {
        let all = file.snapshot();
        all.iter().map(|p| p.content.clone()).collect()
    }

    #[test]
    fn editing_one_phrase_leaves_the_rest_of_the_file_alone() {
        let dir = temp_dir("quick-phrases");
        let path = dir.join("quick_phrases.txt");
        let file = QuickPhraseFile::open(&path);
        assert!(file.snapshot().is_empty());

        // 使用者自己寫的檔案：馬上生效。
        let written = "# 我的\n地址 第一個\n看不懂\n電話 0912\n";
        fs::write(&path, written).unwrap();
        assert_eq!(contents(&file), ["第一個", "0912"]);

        file.add(&phrase("簽名", "王小明\n敬上"), None).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "# 我的\n地址 第一個\n看不懂\n電話 0912\n簽名\t王小明\\n敬上\n"
        );
        // 刪掉再放回去，順序不變。
        let first = phrase("地址", "第一個");
        let at = file.remove(&first).unwrap();
        assert_eq!(contents(&file), ["0912", "王小明\n敬上"]);
        file.add(&first, at).unwrap();
        assert_eq!(contents(&file), ["第一個", "0912", "王小明\n敬上"]);
        assert_eq!(file.remove(&phrase("地址", "沒有")).unwrap(), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn phrases_that_would_never_be_offered_are_refused() {
        let dir = temp_dir("quick-phrases-limit");
        let file = QuickPhraseFile::open(dir.join("sync").join("quick_phrases.txt"));
        for content in ["一", "二", "三"] {
            file.add(&phrase("地址", content), None).unwrap();
        }
        let add = |content| file.add(&phrase("地址", content), None);
        assert!(matches!(add("二"), Err(AddPhraseError::Exists)));
        assert!(matches!(add("四"), Err(AddPhraseError::TooMany)));
        // 新檔案附說明，說明本身不是片語。
        let text = fs::read_to_string(file.path()).unwrap();
        assert!(text.starts_with(FILE_HEADER));
        assert_eq!(contents(&file), ["一", "二", "三"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_removed_phrase_can_always_be_put_back() {
        let dir = temp_dir("quick-phrases-undo");
        let path = dir.join("quick_phrases.txt");
        let file = QuickPhraseFile::open(&path);
        // 手改的檔案可以超過上限，也可以重複。
        let written = "地址 一\n地址 一\n地址 二\n地址 三\n";
        fs::write(&path, written).unwrap();
        let first = phrase("地址", "一");
        let at = file.remove(&first).unwrap();
        file.add(&first, at).unwrap();
        assert_eq!(contents(&file), ["一", "一", "二", "三"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_notepad_file_keeps_its_bom_and_line_endings() {
        let dir = temp_dir("quick-phrases-bom");
        let path = dir.join("quick_phrases.txt");
        let file = QuickPhraseFile::open(&path);
        fs::write(&path, "\u{FEFF}地址 一\r\n電話 二\r\n").unwrap();
        assert_eq!(file.remove(&phrase("地址", "一")).unwrap(), Some(0));
        file.add(&phrase("簽名", "三"), None).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "\u{FEFF}電話 二\r\n簽名\t三\r\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_is_not_utf8_is_never_overwritten() {
        let dir = temp_dir("quick-phrases-encoding");
        let path = dir.join("quick_phrases.txt");
        let big5 = [0xa6, 0x61, 0xa7, 0x7d, b' ', b'1', b'\n'];
        fs::write(&path, big5).unwrap();
        let file = QuickPhraseFile::open(&path);
        assert!(file.snapshot().is_empty());
        let added = file.add(&phrase("地址", "1"), None);
        assert!(matches!(added, Err(AddPhraseError::Io(_))));
        assert_eq!(fs::read(&path).unwrap(), big5);
        let _ = fs::remove_dir_all(&dir);
    }
}
