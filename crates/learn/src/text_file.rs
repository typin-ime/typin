//! 使用者會手改的設定檔：增刪只動那幾行，註解、順序、換行方式與看不懂的列都照原樣留著，
//! 也不會把檔案改名隔離。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::{FileStamp, read_stamp, write_atomic};

/// 舊版記事本會寫在檔案開頭。
const BOM: char = '\u{FEFF}';

/// 對應到磁碟文字檔的內容；檔案不存在就是空的。
#[derive(Debug)]
pub(crate) struct TextFile<T> {
    path: PathBuf,
    /// 新檔案開頭的說明。
    header: &'static str,
    parse: fn(&str) -> T,
    loaded: Mutex<(Option<FileStamp>, Arc<T>)>,
}

impl<T> TextFile<T> {
    pub fn open(path: PathBuf, header: &'static str, parse: fn(&str) -> T) -> Self {
        Self {
            path,
            header,
            parse,
            loaded: Mutex::new((None, Arc::new(parse("")))),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 現在的內容；檔案改過就重新載入，手動編輯後立即生效。暫時讀不到時沿用上次的。
    pub fn snapshot(&self) -> Arc<T> {
        let mut loaded = self.loaded.lock().expect("text file lock");
        let stamp = read_stamp(&self.path);
        if stamp != loaded.0 {
            match self.load() {
                Ok(content) => *loaded = (stamp, Arc::new(content)),
                Err(e) => eprintln!("ime-learn: {}: {e}", self.path.display()),
            }
        }
        Arc::clone(&loaded.1)
    }

    /// 直接讀一次檔案；讀不到或不是 UTF-8 時說明原因。
    pub fn load(&self) -> io::Result<T> {
        Ok((self.parse)(&self.read()?))
    }

    /// 檔案內容；不存在時是空的。
    pub fn read(&self) -> io::Result<String> {
        match fs::read_to_string(&self.path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
            text => text,
        }
    }

    /// 還沒有檔案時建立一個只有說明的，讓使用者打開來編輯。
    pub fn create_if_missing(&self) -> io::Result<()> {
        if self.path.exists() {
            return Ok(());
        }
        write_atomic(&self.path, self.header)
    }

    /// 改 `original`（剛 [`read`](Self::read) 的內容）的幾行再寫回去；空的檔案先放說明。
    /// 檔案開頭的 BOM 與換行方式照原本的。
    pub fn edit<R>(
        &self,
        original: &str,
        change: impl FnOnce(&mut Vec<String>) -> R,
    ) -> io::Result<R> {
        let original = if original.is_empty() {
            self.header
        } else {
            original
        };
        let (bom, body) = match original.strip_prefix(BOM) {
            Some(body) => (Some(BOM), body),
            None => (None, original),
        };
        let mut lines = body.lines().map(str::to_owned).collect();
        let result = change(&mut lines);
        let line_break = if body.contains("\r\n") { "\r\n" } else { "\n" };
        let mut text = String::from_iter(bom);
        for line in &lines {
            text.push_str(line);
            text.push_str(line_break);
        }
        write_atomic(&self.path, &text)?;
        Ok(result)
    }
}
