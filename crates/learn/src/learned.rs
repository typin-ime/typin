//! 學到的偏好存成的文字檔（[`LearnedFile`]），以及合起來的使用者層（[`UserLayer`]）。
//!
//! ```text
//! 坂本	ㄅㄢˇ ㄅㄣˇ	*	1	0	2026-12-24
//! 市	ㄕˋ	>你	2	0.5	2026-12-24
//! 版本	ㄅㄢˇ ㄅㄣˇ	^	0	0	2026-12-24	1
//! ```
//!
//! 欄位以 Tab 分隔：詞、音節、前文、手動選字次數、未退格送出次數、最後更新的日期。前文是 `*`
//! （不管前面是什麼）、`^`（最前面）或 `>` 加上前一個詞。按過「別再這樣選」的詞多一欄：按了幾次。
#![allow(clippy::tabs_in_doc_comments, reason = "Tab 就是檔案格式")]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ime_core::decoder::MAX_WORD_SYLLABLES;
use ime_core::learned::{Context, MAX_PICKS, MAX_REJECTIONS, MAX_USES, Preference};
use ime_core::{Learned, Observation, Syllable, UserDict, UserDictData};

use crate::{
    FileStamp, UserDictError, UserDictFile, format_syllables, load_or_quarantine, read_stamp,
    write_atomic,
};

const FILE_HEADER: &str = "\
# Typin 學習紀錄（UTF-8 純文字，可直接編輯與備份）\n\
# 詞、音節、前文（* 不限、^ 最前面、>詞）、手動選字次數、未退格送出次數、最後更新日期，以 Tab 分隔\n\
# 按過「別再這樣選」的詞在最後多一欄：按了幾次\n";

/// 送出之後過多久才寫檔：連續送出合併成一次，也不讓磁碟卡住按鍵。
const SAVE_DELAY: Duration = Duration::from_secs(2);
/// 多久檢查一次檔案有沒有被別的程式改過。
const CHECK_INTERVAL: Duration = Duration::from_secs(1);

/// 今天是 1970-01-01 起算的第幾天（UTC）。
pub fn today() -> u32 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| (d.as_secs() / 86_400) as u32)
}

/// 天數轉成西元年月日（Howard Hinnant 的 `civil_from_days`）。
pub(crate) fn format_day(day: u32) -> String {
    let z = i64::from(day) + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, (mp + 2) % 12 + 1);
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

fn parse_day(text: &str) -> Option<u32> {
    let mut parts = text.splitn(3, '-').map(|p| p.parse::<i64>().ok());
    let (y, m, d) = (parts.next()??, parts.next()??, parts.next()??);
    if !(1970..=9999).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y = y - i64::from(m <= 2);
    let (era, yoe) = (y / 400, y % 400);
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    u32::try_from(era * 146_097 + doe - 719_468).ok()
}

/// 解析學習紀錄檔。「今天」是檔案裡最後一次更新的日子，由呼叫者決定要不要改成真正的今天。
pub fn parse_learned(bytes: &[u8]) -> Result<Learned, UserDictError> {
    let text = std::str::from_utf8(bytes).map_err(|_| UserDictError::InvalidUtf8)?;
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut rows = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let row = parse_row(line).map_err(|reason| UserDictError::Corrupt {
            line: idx + 1,
            reason,
        })?;
        rows.push(row);
    }
    let mut learned = Learned::new(rows.iter().map(|(_, p)| p.day).max().unwrap_or(0));
    for (reading, preference) in rows {
        learned.insert(reading, preference);
    }
    Ok(learned)
}

fn parse_row(line: &str) -> Result<(Vec<Syllable>, Preference), String> {
    let fields: Vec<&str> = line.trim_end().split('\t').collect();
    let (fields, rejections) = match fields[..] {
        [ref fields @ .., rejections] if fields.len() == 6 => (fields, rejections),
        _ => (&fields[..], "0"),
    };
    let [word, reading, context, picks, uses, day] = fields[..] else {
        return Err(format!("expected 6 or 7 fields, got {}", fields.len()));
    };
    let reading = reading
        .split_whitespace()
        .map(|s| s.parse().map_err(|_| format!("invalid syllable '{s}'")))
        .collect::<Result<Vec<Syllable>, _>>()?;
    if word.is_empty() || !(1..=MAX_WORD_SYLLABLES).contains(&reading.len()) {
        return Err("expected a word and its syllables".into());
    }
    let context = match context {
        "*" => Context::Anywhere,
        "^" => Context::Start,
        _ => match context.strip_prefix('>') {
            Some(before) if !before.is_empty() => Context::After(before.to_owned()),
            _ => return Err(format!("invalid context '{context}'")),
        },
    };
    let count = |text: &str, max: f32| {
        let n: Option<f32> = text.parse().ok().filter(|n: &f32| *n >= 0.0);
        n.map(|n| n.min(max))
            .ok_or_else(|| format!("invalid count '{text}'"))
    };
    let preference = Preference {
        context,
        word: word.to_owned(),
        picks: count(picks, MAX_PICKS)?,
        uses: count(uses, MAX_USES)?,
        rejections: count(rejections, MAX_REJECTIONS)?,
        day: parse_day(day).ok_or_else(|| format!("invalid date '{day}'"))?,
    };
    Ok((reading, preference))
}

/// 讀取學習紀錄檔並換算到今天；檔案不存在時回傳空的紀錄。
pub fn load_learned(path: &Path) -> std::io::Result<Learned> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Learned::new(today())),
        Err(e) => return Err(e),
    };
    let learned = parse_learned(&bytes)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    Ok(up_to_date(learned))
}

/// 將學習紀錄以原子方式寫入檔案。
pub fn write_learned(path: &Path, learned: &Learned) -> std::io::Result<()> {
    write_atomic(path, &format_learned(learned))
}

/// 序列化成人可讀的文字格式。
pub fn format_learned(learned: &Learned) -> String {
    use std::fmt::Write as _;
    let mut out = String::from(FILE_HEADER);
    for (reading, p) in learned.preferences() {
        let context = match &p.context {
            Context::Anywhere => "*".to_owned(),
            Context::Start => "^".to_owned(),
            Context::After(before) => format!(">{before}"),
        };
        let _ = write!(
            out,
            "{}\t{}\t{context}\t{}\t{}\t{}",
            p.word,
            format_syllables(reading),
            p.picks,
            p.uses,
            format_day(p.day),
        );
        if p.rejections > 0.0 {
            let _ = write!(out, "\t{}", p.rejections);
        }
        out.push('\n');
    }
    out
}

/// 還沒寫進檔案的改動；檔案同時被別的程式改過時，重新套在新的內容上。
#[derive(Debug)]
enum Change {
    Learn(Vec<Observation>),
    Forget(Vec<Syllable>, String),
    Reject(Vec<Syllable>, String, Vec<Context>),
    Restore(Vec<Syllable>, String, Vec<Context>),
}

impl Change {
    fn apply(&self, learned: &mut Learned) -> bool {
        match self {
            Self::Learn(observations) => learned.learn(observations),
            Self::Forget(reading, word) => learned.forget(reading, word),
            Self::Reject(reading, word, contexts) => learned.reject(reading, word, contexts),
            Self::Restore(reading, word, contexts) => learned.restore(reading, word, contexts),
        }
    }
}

#[derive(Debug)]
struct State {
    data: Arc<Learned>,
    stamp: Option<FileStamp>,
    checked: Instant,
    unsaved: Vec<Change>,
    /// 有改動等著寫檔。
    dirty: bool,
    /// 背景執行緒正在寫檔（沒拿著鎖）。這時檔案的變動是自己造成的，不重新載入。
    writing: bool,
    closing: bool,
}

#[derive(Debug)]
struct Shared {
    path: PathBuf,
    state: Mutex<State>,
    wake: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("learned file lock")
    }

    /// 檔案被別的程式改過就重新載入，再把還沒寫進去的改動套上去。`false` 是現在讀不到，
    /// 這時不能寫檔，否則會蓋掉沒讀到的內容。
    fn sync(&self, state: &mut State) -> bool {
        state.checked = Instant::now();
        if state.writing || read_stamp(&self.path) == state.stamp {
            return true;
        }
        let Some(loaded) = load_or_quarantine(&self.path, parse_learned) else {
            return false;
        };
        state.stamp = loaded.stamp;
        if loaded.corrupt {
            // 記憶體裡的還是好的，再寫一份出來。
            state.dirty = true;
            self.wake.notify_all();
            return true;
        }
        let mut data = up_to_date(loaded.data);
        for change in &state.unsaved {
            change.apply(&mut data);
        }
        state.data = Arc::new(data);
        true
    }

    /// 寫檔。寫的時候放開鎖，磁碟或同步資料夾再慢也不擋按鍵；寫不成就留著 `dirty` 之後再試。
    fn save<'a>(&'a self, mut state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        if !self.sync(&mut state) {
            return state;
        }
        state.dirty = false;
        state.writing = true;
        let data = Arc::clone(&state.data);
        let written = state.unsaved.len();
        drop(state);

        let saved = write_atomic(&self.path, &format_learned(&data)).is_ok();
        let stamp = read_stamp(&self.path);

        let mut state = self.lock();
        state.writing = false;
        if saved {
            state.stamp = stamp;
            // 寫檔途中的新改動不在檔案裡，留到下一次。
            state.unsaved.drain(..written);
        } else {
            state.dirty = true;
        }
        self.wake.notify_all();
        state
    }

    fn sync_and_refresh(&self, state: &mut State) {
        self.sync(state);
        let now = today();
        if state.data.today() != now {
            Arc::make_mut(&mut state.data).set_today(now);
        }
    }
}

fn up_to_date(mut learned: Learned) -> Learned {
    learned.set_today(today());
    learned
}

/// 對應到磁碟文字檔的學習紀錄。
///
/// 改動立刻生效，幾秒內由背景執行緒寫進檔案；被丟掉（drop）時寫完才結束。
#[derive(Debug)]
pub struct LearnedFile {
    shared: Arc<Shared>,
    saver: Option<JoinHandle<()>>,
}

impl LearnedFile {
    pub fn open(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let loaded = load_or_quarantine(&path, parse_learned).unwrap_or_default();
        let shared = Arc::new(Shared {
            path,
            state: Mutex::new(State {
                data: Arc::new(up_to_date(loaded.data)),
                stamp: loaded.stamp,
                checked: Instant::now(),
                unsaved: Vec::new(),
                dirty: false,
                writing: false,
                closing: false,
            }),
            wake: Condvar::new(),
        });
        let saver = {
            let shared = Arc::clone(&shared);
            std::thread::spawn(move || save_changes(&shared))
        };
        Self {
            shared,
            saver: Some(saver),
        }
    }

    pub fn path(&self) -> &Path {
        &self.shared.path
    }

    pub fn snapshot(&self) -> Arc<Learned> {
        let mut state = self.shared.lock();
        if state.checked.elapsed() >= CHECK_INTERVAL {
            self.shared.sync_and_refresh(&mut state);
        }
        Arc::clone(&state.data)
    }

    /// 立刻重新載入磁碟上的學習紀錄（設定介面修改後呼叫）：若背景執行緒正在寫檔則等它寫完，
    /// 並放棄尚未落盤的舊改動，以磁碟上的內容為準，避免剛被刪除的紀錄又被重播回來。
    pub fn reload(&self) {
        let mut state = self
            .shared
            .wake
            .wait_while(self.shared.lock(), |s| s.writing)
            .expect("learned file lock");
        state.unsaved.clear();
        state.dirty = false;
        self.shared.sync_and_refresh(&mut state);
    }

    pub fn learn(&self, observations: &[Observation]) {
        self.change(Change::Learn(observations.to_vec()));
    }

    pub fn forget(&self, reading: &[Syllable], word: &str) {
        self.change(Change::Forget(reading.to_vec(), word.to_owned()));
    }

    pub fn reject(&self, reading: &[Syllable], word: &str, contexts: &[Context]) {
        let (reading, contexts) = (reading.to_vec(), contexts.to_vec());
        self.change(Change::Reject(reading, word.to_owned(), contexts));
    }

    pub fn restore(&self, reading: &[Syllable], word: &str, contexts: &[Context]) {
        let (reading, contexts) = (reading.to_vec(), contexts.to_vec());
        self.change(Change::Restore(reading, word.to_owned(), contexts));
    }

    fn change(&self, change: Change) {
        let mut state = self.shared.lock();
        if change.apply(Arc::make_mut(&mut state.data)) {
            state.unsaved.push(change);
            state.dirty = true;
            self.shared.wake.notify_all();
        }
    }
}

impl Drop for LearnedFile {
    fn drop(&mut self) {
        self.shared.lock().closing = true;
        self.shared.wake.notify_all();
        if let Some(saver) = self.saver.take() {
            let _ = saver.join();
        }
    }
}

/// 背景執行緒：等到有改動，再等 [`SAVE_DELAY`] 合併後面的改動，然後寫檔。
fn save_changes(shared: &Shared) {
    let poisoned = "learned file lock";
    let mut state = shared.lock();
    loop {
        state = shared
            .wake
            .wait_while(state, |s| !s.dirty && !s.closing)
            .expect(poisoned);
        if !state.closing {
            let waited = shared
                .wake
                .wait_timeout_while(state, SAVE_DELAY, |s| !s.closing);
            state = waited.expect(poisoned).0;
        }
        if state.dirty {
            state = shared.save(state);
        }
        if state.closing {
            return;
        }
    }
}

/// 學習紀錄檔放在使用者詞庫旁邊：`user_dict.txt` → `user_dict.learned.txt`。
pub fn learned_path_beside(user_dict: &Path) -> PathBuf {
    user_dict.with_extension("learned.txt")
}

/// 完整的使用者層：自訂詞與學習紀錄，兩個檔案放在同一個資料夾。
#[derive(Debug)]
pub struct UserLayer {
    dict: UserDictFile,
    learned: LearnedFile,
}

impl UserLayer {
    /// `user_dict` 是使用者詞庫檔；學習紀錄在 [`learned_path_beside`]。
    pub fn open(user_dict: impl Into<PathBuf>) -> Self {
        let user_dict = user_dict.into();
        Self {
            learned: LearnedFile::open(learned_path_beside(&user_dict)),
            dict: UserDictFile::open(user_dict),
        }
    }
}

impl UserDict for UserLayer {
    fn snapshot(&self) -> Arc<UserDictData> {
        self.dict.snapshot()
    }

    fn add_phrase(&self, syllables: &[Syllable], text: &str) -> bool {
        self.dict.add_phrase(syllables, text)
    }

    fn remove_phrase(&self, syllables: &[Syllable], text: &str) -> bool {
        self.learned.forget(syllables, text);
        self.dict.remove_phrase(syllables, text)
    }

    fn hide_phrase(&self, syllables: &[Syllable], text: &str) -> bool {
        self.learned.forget(syllables, text);
        self.dict.hide_phrase(syllables, text)
    }

    fn learned(&self) -> Arc<Learned> {
        self.learned.snapshot()
    }

    fn learn(&self, observations: &[Observation]) {
        self.learned.learn(observations);
    }

    fn reject(&self, reading: &[Syllable], word: &str, contexts: &[Context]) {
        self.learned.reject(reading, word, contexts);
    }

    fn restore(&self, reading: &[Syllable], word: &str, contexts: &[Context]) {
        self.learned.restore(reading, word, contexts);
    }

    fn reload(&self) {
        self.dict.reload();
        self.learned.reload();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{syl, temp_dir};
    use std::fs;

    fn picked(word: &str, reading: &str, before: Option<&str>) -> Observation {
        Observation {
            reading: syl(reading),
            word: word.into(),
            before: before.map(str::to_owned),
            picked: true,
        }
    }

    #[test]
    fn dates_are_calendar_dates() {
        for (day, text) in [
            (0, "1970-01-01"),
            (11_016, "2000-02-29"),
            (20_811, "2026-12-24"),
        ] {
            assert_eq!(format_day(day), text);
            assert_eq!(parse_day(text), Some(day));
        }
        for bad in ["", "2026-13-01", "2026-12", "昨天", "1969-12-31"] {
            assert_eq!(parse_day(bad), None, "{bad}");
        }
    }

    #[test]
    fn choices_are_saved_in_a_readable_file_and_survive_reopening() {
        let dir = temp_dir("learned");
        let path = dir.join("sync").join("user_dict.txt");
        let layer = UserLayer::open(&path);
        layer.learn(&[
            picked("你", "ㄋㄧˇ", None),
            picked("坂本", "ㄅㄢˇ ㄅㄣˇ", Some("你")),
        ]);
        let before = layer.learned();
        drop(layer);

        let file = dir.join("sync").join("user_dict.learned.txt");
        let text = fs::read_to_string(&file).unwrap();
        let today_str = format_day(today());
        assert!(
            text.contains(&format!("坂本\tㄅㄢˇ ㄅㄣˇ\t>你\t1\t0\t{today_str}\n")),
            "{text}"
        );
        assert!(text.contains("你\tㄋㄧˇ\t^\t"), "{text}");
        assert_eq!(UserLayer::open(&path).learned(), before);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn rejections_are_saved_and_survive_reopening_until_restored() {
        let dir = temp_dir("learned-rejected");
        let path = dir.join("user_dict.txt");
        let (reading, contexts) = (syl("ㄅㄢˇ ㄅㄣˇ"), [Context::Anywhere, Context::Start]);
        let layer = UserLayer::open(&path);
        layer.learn(&[picked("坂本", "ㄅㄢˇ ㄅㄣˇ", None)]);
        let chosen = layer.learned();
        layer.reject(&reading, "坂本", &contexts);
        let rejected = layer.learned();
        drop(layer);

        let text = fs::read_to_string(learned_path_beside(&path)).unwrap();
        let today_str = format_day(today());
        let line = format!("坂本\tㄅㄢˇ ㄅㄣˇ\t^\t1\t0\t{today_str}\t1\n");
        assert!(text.contains(&line), "{text}");
        let layer = UserLayer::open(&path);
        assert_eq!(layer.learned(), rejected);

        layer.restore(&reading, "坂本", &contexts);
        drop(layer);
        assert_eq!(UserLayer::open(&path).learned(), chosen);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn old_choices_have_faded_by_the_time_the_file_is_read_again() {
        let dir = temp_dir("learned-old");
        let path = dir.join("user_dict.txt");
        let old = "坂本\tㄅㄢˇ ㄅㄣˇ\t*\t1\t0\t2020-01-01\n";
        fs::write(learned_path_beside(&path), old).unwrap();
        assert!(UserLayer::open(&path).learned().is_empty());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_corrupt_file_is_kept_aside() {
        let dir = temp_dir("learned-corrupt");
        let path = dir.join("user_dict.learned.txt");
        for bad in [
            "坂本\tban3\t*\t1\t0\t2026-12-24\n",
            "坂本\tㄅㄢˇ ㄅㄣˇ\t?\t1\t0\t2026-12-24\n",
            "坂本\tㄅㄢˇ ㄅㄣˇ\t*\tNaN\t0\t2026-12-24\n",
            "坂本\tㄅㄢˇ ㄅㄣˇ\t*\t1\t0\t2026-12-24\t-1\n",
            "坂本\tㄅㄢˇ ㄅㄣˇ\t*\t1\t0\t2026-12-24\t1\t1\n",
            "坂本\n",
        ] {
            fs::write(&path, bad).unwrap();
            assert!(LearnedFile::open(&path).snapshot().is_empty());
            assert!(!path.exists());
        }
        let first = fs::read_to_string(dir.join("user_dict.learned.corrupt.txt")).unwrap();
        assert!(first.contains("ban3"));
        let _ = fs::remove_dir_all(dir);
    }

    /// 開檔又不准別人讀：同步軟體寫到一半、或只在雲端的檔案離線時，讀取都會這樣失敗。
    #[cfg(windows)]
    fn block_reading(path: &Path) -> fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_DELETE: u32 = 4;
        let mut options = fs::OpenOptions::new();
        options.read(true).share_mode(FILE_SHARE_DELETE);
        options.open(path).unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn a_file_that_cannot_be_read_right_now_is_never_overwritten() {
        let dir = temp_dir("learned-unreadable");
        let path = dir.join("user_dict.learned.txt");
        let today_str = format_day(today());
        let old = format!("市\tㄕˋ\t^\t2\t0\t{today_str}\n");
        fs::write(&path, &old).unwrap();

        let blocked = block_reading(&path);
        let file = LearnedFile::open(&path);
        file.learn(&[picked("坂本", "ㄅㄢˇ ㄅㄣˇ", None)]);
        drop(file);
        drop(blocked);
        assert_eq!(fs::read_to_string(&path).unwrap(), old);

        // 之後讀得到了，就和還沒寫入的合併。
        let blocked = block_reading(&path);
        let file = LearnedFile::open(&path);
        file.learn(&[picked("坂本", "ㄅㄢˇ ㄅㄣˇ", None)]);
        drop(blocked);
        drop(file);
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("坂本") && text.contains("市"), "{text}");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_damaged_while_running_does_not_erase_what_is_in_memory() {
        let dir = temp_dir("learned-damaged");
        let path = dir.join("user_dict.learned.txt");
        let today_str = format_day(today());
        fs::write(&path, format!("市\tㄕˋ\t^\t2\t0\t{today_str}\n")).unwrap();
        let file = LearnedFile::open(&path);
        fs::write(&path, "市\tㄕˋ\t^").unwrap();
        file.learn(&[picked("坂本", "ㄅㄢˇ ㄅㄣˇ", None)]);
        drop(file);
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("坂本") && text.contains("市"), "{text}");
        assert!(dir.join("user_dict.learned.corrupt.txt").exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn an_edit_by_another_program_is_merged_with_unsaved_choices() {
        let dir = temp_dir("learned-merge");
        let path = dir.join("user_dict.learned.txt");
        let file = LearnedFile::open(&path);
        file.learn(&[picked("坂本", "ㄅㄢˇ ㄅㄣˇ", None)]);
        // 還沒寫檔時，檔案從別台電腦同步過來。
        let today_str = format_day(today());
        fs::write(&path, format!("市\tㄕˋ\t^\t2\t0\t{today_str}\n")).unwrap();
        drop(file);
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("坂本") && text.contains("市\tㄕˋ\t^\t2"),
            "{text}"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn reload_discards_unsaved_changes_so_deleted_records_do_not_return() {
        let dir = temp_dir("learned-reload-clear");
        let path = dir.join("user_dict.learned.txt");
        let file = LearnedFile::open(&path);
        file.learn(&[picked("坂本", "ㄅㄢˇ ㄅㄣˇ", None)]);
        // 模擬設定介面清空檔案並通知引擎立刻重載。
        write_learned(&path, &Learned::new(today())).unwrap();
        file.reload();
        assert!(file.snapshot().is_empty());
        drop(file);
        assert!(load_learned(&path).unwrap().is_empty());
        let _ = fs::remove_dir_all(dir);
    }
}
