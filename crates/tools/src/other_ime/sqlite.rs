//! 新酷音 0.5–0.13 的 `chewing.sqlite3`。用 Windows 內建的 `winsqlite3.dll` 讀，不必帶一份 SQLite。

use std::io;
use std::path::Path;

use super::{SourceWord, by_use, chewing_syllables, word};

/// 0.6 起的資料表，音節是小端序的 16 位元碼。
const V2: &str = "SELECT phrase, syllables, COALESCE(user_freq, freq) FROM dictionary_v1 \
                  LEFT JOIN userphrase_v2 ON userphrase_id = id";
/// 0.5 的資料表，每個音節一欄。
const V1: &str = "SELECT phrase, NULL, user_freq, phone_0, phone_1, phone_2, phone_3, phone_4, \
                  phone_5, phone_6, phone_7, phone_8, phone_9, phone_10 FROM userphrase_v1";

/// 內容不符合格式時是 `None`。
#[cfg(windows)]
pub fn read(path: &Path) -> io::Result<Option<Vec<SourceWord>>> {
    // 新的內容可能還在 -wal 裡，而打開它 SQLite 會寫檔，所以在副本上讀。
    let dir = TempDir::new()?;
    let copy = dir.0.join("chewing.sqlite3");
    std::fs::copy(path, &copy)?;
    let wal = |p: &Path| {
        let mut name = p.as_os_str().to_owned();
        name.push("-wal");
        std::path::PathBuf::from(name)
    };
    match std::fs::copy(wal(path), wal(&copy)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let Some(db) = ffi::Database::open(&copy) else {
        return Ok(None);
    };
    Ok(rows(&db, V2).or_else(|| rows(&db, V1)).map(by_use))
}

#[cfg(windows)]
fn rows(db: &ffi::Database, sql: &str) -> Option<Vec<(SourceWord, i64)>> {
    let mut words = Vec::new();
    db.query(sql, |row| {
        let codes: Vec<u16> = if row.columns() == 3 {
            let bytes = row.bytes(1);
            let pairs = bytes.chunks_exact(2);
            pairs.map(|b| u16::from_le_bytes([b[0], b[1]])).collect()
        } else {
            // 沒用到的欄位是 0。
            let phones = (3..row.columns()).map(|i| u16::try_from(row.integer(i)).unwrap_or(0));
            phones.take_while(|&code| code != 0).collect()
        };
        let text = String::from_utf8_lossy(row.bytes(0));
        words.push((word(&text, chewing_syllables(codes)), row.integer(2)));
    })?;
    Some(words)
}

#[cfg(not(windows))]
pub fn read(_: &Path) -> io::Result<Option<Vec<SourceWord>>> {
    let _ = (V1, V2, by_use, chewing_syllables, word);
    Err(io::ErrorKind::Unsupported.into())
}

/// 用完就刪掉的資料夾。
#[cfg(windows)]
struct TempDir(std::path::PathBuf);

#[cfg(windows)]
impl TempDir {
    fn new() -> io::Result<Self> {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("typin-import-{}-{n}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        std::fs::create_dir(&dir)?;
        Ok(Self(dir))
    }
}

#[cfg(windows)]
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(windows)]
mod ffi {
    use std::ffi::{CString, c_char, c_int, c_void};
    use std::path::Path;
    use std::ptr;

    #[link(name = "winsqlite3", kind = "raw-dylib")]
    unsafe extern "system" {
        fn sqlite3_open_v2(
            path: *const c_char,
            db: *mut *mut c_void,
            flags: c_int,
            vfs: *const c_char,
        ) -> c_int;
        fn sqlite3_close(db: *mut c_void) -> c_int;
        fn sqlite3_prepare_v2(
            db: *mut c_void,
            sql: *const c_char,
            len: c_int,
            statement: *mut *mut c_void,
            tail: *mut *const c_char,
        ) -> c_int;
        fn sqlite3_step(statement: *mut c_void) -> c_int;
        fn sqlite3_finalize(statement: *mut c_void) -> c_int;
        fn sqlite3_column_count(statement: *mut c_void) -> c_int;
        fn sqlite3_column_int64(statement: *mut c_void, column: c_int) -> i64;
        fn sqlite3_column_blob(statement: *mut c_void, column: c_int) -> *const u8;
        fn sqlite3_column_bytes(statement: *mut c_void, column: c_int) -> c_int;
    }

    const OK: c_int = 0;
    const ROW: c_int = 100;
    const DONE: c_int = 101;
    const OPEN_READWRITE: c_int = 2;

    pub struct Database(*mut c_void);

    impl Database {
        pub fn open(path: &Path) -> Option<Self> {
            let path = CString::new(path.to_str()?).ok()?;
            let mut db = ptr::null_mut();
            // SAFETY: `path` 以 NUL 結尾；失敗時 `db` 也要關閉，由 `Drop` 處理（NULL 可以關）。
            let code =
                unsafe { sqlite3_open_v2(path.as_ptr(), &mut db, OPEN_READWRITE, ptr::null()) };
            let db = Self(db);
            (code == OK).then_some(db)
        }

        /// 逐列呼叫 `each`；查不了（例如沒有這個資料表）或中途出錯時是 `None`。
        pub fn query(&self, sql: &str, mut each: impl FnMut(&Row)) -> Option<()> {
            let sql = CString::new(sql).ok()?;
            let mut statement = ptr::null_mut();
            // SAFETY: 資料庫開著，`sql` 以 NUL 結尾（長度 -1 表示讀到 NUL 為止）。
            let code = unsafe {
                sqlite3_prepare_v2(self.0, sql.as_ptr(), -1, &mut statement, ptr::null_mut())
            };
            let row = Row(statement);
            if code != OK {
                return None;
            }
            loop {
                // SAFETY: `statement` 有效，直到 `row` 離開範圍才釋放。
                match unsafe { sqlite3_step(row.0) } {
                    ROW => each(&row),
                    DONE => return Some(()),
                    _ => return None,
                }
            }
        }
    }

    impl Drop for Database {
        fn drop(&mut self) {
            // SAFETY: 只關一次，敘述都已經釋放。
            unsafe { sqlite3_close(self.0) };
        }
    }

    /// 目前這一列。
    pub struct Row(*mut c_void);

    impl Row {
        pub fn columns(&self) -> c_int {
            // SAFETY: 敘述有效。
            unsafe { sqlite3_column_count(self.0) }
        }

        pub fn integer(&self, column: c_int) -> i64 {
            // SAFETY: 敘述停在一列上；NULL 與其他型別由 SQLite 轉成數字。
            unsafe { sqlite3_column_int64(self.0, column) }
        }

        pub fn bytes(&self, column: c_int) -> &[u8] {
            // SAFETY: 敘述停在一列上；指標在下一步之前有效，而 `each` 只借用到這一列結束。
            unsafe {
                let data = sqlite3_column_blob(self.0, column);
                let len = sqlite3_column_bytes(self.0, column);
                match usize::try_from(len) {
                    Ok(len) if !data.is_null() => std::slice::from_raw_parts(data, len),
                    _ => &[],
                }
            }
        }
    }

    impl Drop for Row {
        fn drop(&mut self) {
            // SAFETY: 只釋放一次；NULL 沒有作用。
            unsafe { sqlite3_finalize(self.0) };
        }
    }
}
