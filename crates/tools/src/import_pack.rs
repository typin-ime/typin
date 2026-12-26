//! 個人匯入：把任何詞清單（文字檔或 CSV）轉成個人主題詞庫（ADR 0012）。
//!
//! 注音由 [`G2p`] 自動標好；只有破音字與罕用字列出來請使用者確認。查不到讀音的詞
//! 無法收進主題詞庫，和略過的詞一起回報，不會默默消失。
//!
//! 文字檔以空白與標點分隔成詞；`詞彙 音節1 音節2 ...` 這種使用者詞庫格式的行直接採用
//! 寫好的讀音，不再詢問，所以使用者可以自己補上或更正讀音後重新匯入。

use crate::g2p::{Doubt, G2p, Reason, is_han};
use ime_core::decoder::MAX_WORD_SYLLABLES;
use ime_core::{Syllable, UserDictData};
use ime_learn::{PackMeta, PackStore, PhrasePack};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::io;
use std::path::Path;
use std::sync::Arc;

/// 輸入檔裡的一個詞；有寫讀音就照用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceWord {
    pub text: String,
    pub reading: Option<Vec<Syllable>>,
}

/// 收進主題詞庫、但讀音請使用者確認的詞。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub text: String,
    /// 目前採用的讀音。
    pub syllables: Vec<Syllable>,
    pub doubts: Vec<Doubt>,
}

#[derive(Debug, Default)]
pub struct Import {
    pub data: UserDictData,
    /// 收進主題詞庫的詞數。
    pub words: usize,
    pub pending: Vec<Pending>,
    /// 有字查不到讀音、沒有收進去的詞，以及那些字。
    pub unreadable: Vec<(String, String)>,
    /// 太短、太長或夾雜漢字以外的字，沒有收進去的詞。
    pub skipped: Vec<String>,
}

impl Import {
    /// 使用者確認了第 `index` 個待確認的詞該怎麼念。
    pub fn set_reading(&mut self, index: usize, syllables: Vec<Syllable>) {
        let pending = &mut self.pending[index];
        self.data.remove_added(&pending.syllables, &pending.text);
        self.data
            .insert_added(syllables.clone(), pending.text.clone());
        pending.syllables = syllables;
    }
}

/// 主題詞庫的 id 就是檔名：Windows 檔名不能用的字元換成底線。沒有剩下任何字時是空字串。
pub fn pack_id(name: &str) -> String {
    let id: String = name
        .chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    id.trim_matches(['.', ' ']).to_owned()
}

/// 在後面加上數字，直到不和現有的主題詞庫同名。
pub fn unused_name(store: &PackStore, name: &str) -> String {
    std::iter::once(name.to_owned())
        .chain((2..).map(|n| format!("{name} {n}")))
        .find(|name| !store.path(&pack_id(name)).exists())
        .expect("some name is unused")
}

/// 寫成新的主題詞庫並開啟，回傳 id；不覆寫現有的檔案。`comments` 附在檔案最後。
pub fn save(
    store: &PackStore,
    meta: PackMeta,
    data: UserDictData,
    comments: &str,
) -> io::Result<String> {
    let id = pack_id(&meta.name);
    let invalid = |kind, message| Err(io::Error::new(kind, message));
    if id.is_empty() {
        return invalid(io::ErrorKind::InvalidInput, "主題詞庫需要名稱".to_owned());
    }
    let path = store.path(&id);
    if path.exists() {
        // 使用者可能已經在裡面改過讀音，不能覆寫。
        let message = format!("已經有主題詞庫 {}", path.display());
        return invalid(io::ErrorKind::AlreadyExists, message);
    }
    let data = Arc::new(data);
    store.write(&id, &(PhrasePack { meta, data }.to_text() + comments))?;
    if let Err(e) = store.set_enabled(&id, true) {
        // 沒有完整存好就不留下檔案，重試時才不會多一份。
        let _ = std::fs::remove_file(path);
        return Err(e);
    }
    Ok(id)
}

/// 個人匯入的主題詞庫寫進檔案的中繼資料。
pub fn personal_meta(name: &str, input: &Path) -> PackMeta {
    let file_name = input.file_name().unwrap_or_default().to_string_lossy();
    PackMeta {
        name: name.to_owned(),
        version: "1".into(),
        source: format!("個人匯入（{file_name}）"),
        license: "僅供個人使用".into(),
        ..PackMeta::default()
    }
}

/// 副檔名是表格檔時的分隔符號。
pub fn delimiter(input: &Path) -> Option<char> {
    match input.extension()?.to_ascii_lowercase().to_str()? {
        "csv" => Some(','),
        "tsv" => Some('\t'),
        _ => None,
    }
}

/// 重新檢查現有的主題詞庫：讀音沒有把握的詞，以目前寫在檔案裡的讀音為準。
pub fn review(g2p: &G2p, data: &UserDictData) -> Vec<Pending> {
    let mut pending = Vec::new();
    for (syllables, words) in data.added() {
        for text in words {
            let Some((_, mut doubts)) = g2p.annotate(text) else {
                continue;
            };
            if doubts.is_empty() || syllables.len() != text.chars().count() {
                continue;
            }
            for d in &mut doubts {
                let current = syllables[d.index];
                d.readings.retain(|&r| r != current);
                d.readings.insert(0, current);
            }
            pending.push(Pending {
                text: text.clone(),
                syllables: syllables.clone(),
                doubts,
            });
        }
    }
    pending
}

/// 一個詞改了讀音。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Correction {
    pub text: String,
    pub from: Vec<Syllable>,
    pub to: Vec<Syllable>,
}

/// 把更正寫進主題詞庫檔的內容，並拿掉「待確認」註解；其他行原樣保留，包括使用者自己的註解。
pub fn apply_corrections(file: &str, corrections: &[Correction]) -> String {
    let mut out = String::with_capacity(file.len());
    for line in file.lines() {
        if line.starts_with(PENDING_PREFIX) {
            continue;
        }
        let correction = with_reading(line).and_then(|word| {
            corrections
                .iter()
                .find(|c| c.text == word.text && Some(&c.from) == word.reading.as_ref())
        });
        match correction {
            Some(c) => {
                let _ = write!(out, "{} {}", c.text, join(&c.to, " "));
            }
            None => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

/// 還沒確認的詞在主題詞庫檔裡的註解開頭。
const PENDING_PREFIX: &str = "# 待確認：";

/// 把檔案內容解成文字：UTF-8（可有 BOM），或有 BOM 的 UTF-16（記事本的「Unicode」）。
pub fn decode(bytes: &[u8]) -> Result<String, String> {
    let utf16 = |unit: fn([u8; 2]) -> u16| {
        let units = bytes[2..].chunks(2).map(|c| match *c {
            [a, b] => unit([a, b]),
            _ => 0xFFFD,
        });
        char::decode_utf16(units)
            .collect::<Result<String, _>>()
            .map_err(|_| "UTF-16 內容不完整".to_owned())
    };
    match bytes {
        [0xFF, 0xFE, ..] => utf16(u16::from_le_bytes),
        [0xFE, 0xFF, ..] => utf16(u16::from_be_bytes),
        _ => std::str::from_utf8(bytes)
            .map(|s| s.trim_start_matches('\u{FEFF}').to_owned())
            .map_err(|_| {
                "不是 UTF-8 文字檔（可能是 Big5）；請用記事本或 Excel 另存成 UTF-8 再匯入"
                    .to_owned()
            }),
    }
}

/// 讀文字檔。`#` 開頭的行是註解，`-詞彙 音節...`（隱藏詞）不匯入。
pub fn read_text(text: &str) -> Vec<SourceWord> {
    let mut words = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with('#') {
            continue;
        }
        match line.strip_prefix('-') {
            Some(rest) if with_reading(rest).is_some() => {}
            _ => match with_reading(line) {
                Some(word) => words.push(word),
                None => words.extend(split_words(line)),
            },
        }
    }
    words
}

/// 可以匯入的詞：2 到 `MAX_WORD_SYLLABLES` 個漢字。
pub(crate) fn is_word(text: &str) -> bool {
    (2..=MAX_WORD_SYLLABLES).contains(&text.chars().count()) && text.chars().all(is_han)
}

/// `詞彙 音節1 音節2 ...`，一字一音節。
fn with_reading(line: &str) -> Option<SourceWord> {
    let mut parts = line.split_whitespace();
    let text = parts.next()?;
    let reading: Vec<Syllable> = parts.map(str::parse).collect::<Result<_, _>>().ok()?;
    let ok = text.chars().all(is_han) && reading.len() == text.chars().count();
    ok.then(|| SourceWord {
        text: text.to_owned(),
        reading: Some(reading),
    })
}

/// 在空白與標點處切開；不含漢字的片段（英文名、編號）不是詞。
fn split_words(text: &str) -> impl Iterator<Item = SourceWord> {
    text.split(|c: char| !c.is_alphanumeric() && !is_han(c))
        .filter(|s| s.chars().any(is_han))
        .map(|s| SourceWord {
            text: s.to_owned(),
            reading: None,
        })
}

/// 沒有用欄名指定欄位時，第一列有任何一格是這些字就當成標題、不匯入。
const HEADERS: [&str; 11] = [
    "名稱",
    "名字",
    "姓名",
    "詞",
    "詞彙",
    "詞語",
    "詞條",
    "中文名",
    "編號",
    "注音",
    "備註",
];

/// 讀 CSV（或以 Tab 分隔）的一欄。`column` 是標題列的欄名或第幾欄（1 起算），省略時是第一欄；
/// 用欄名指定時第一列視為標題，不匯入。
/// 儲存格也可以寫成 `詞彙 音節1 音節2 ...`，直接採用寫好的讀音。
pub fn read_csv(
    text: &str,
    delimiter: char,
    column: Option<&str>,
) -> Result<Vec<SourceWord>, String> {
    let rows = parse_csv(text, delimiter);
    let (index, header) = match column {
        None => (0, has_known_header(&rows)),
        Some(c) => {
            let header = rows.first().map_or(&[][..], Vec::as_slice);
            match (header.iter().position(|h| h.trim() == c), c.parse()) {
                (Some(i), _) => (i, true),
                (None, Ok(n @ 1usize..)) => (n - 1, has_known_header(&rows)),
                _ => {
                    return Err(format!(
                        "找不到欄位「{c}」；標題列是：{}",
                        header.join("、")
                    ));
                }
            }
        }
    };
    Ok(column_words(&rows, index, header))
}

/// 讀 CSV 的第 `index` 欄（0 起算）；`header` 是第一列是不是欄名，欄名不匯入。
pub fn read_csv_column(text: &str, delimiter: char, index: usize, header: bool) -> Vec<SourceWord> {
    column_words(&parse_csv(text, delimiter), index, header)
}

/// 第一列的每一格，讓使用者選要匯入哪一欄。
pub fn first_row(text: &str, delimiter: char) -> Vec<String> {
    parse_csv(text, delimiter).swap_remove(0)
}

/// 猜使用者要匯入哪一欄（0 起算）：整格剛好是一個詞、又不重複的內容最多的那一欄。
pub fn likely_column(text: &str, delimiter: char) -> usize {
    let rows = parse_csv(text, delimiter);
    let words = |column: usize| {
        let cells = rows.iter().filter_map(|row| row.get(column));
        let words = cells.map(|c| c.trim()).filter(|c| match with_reading(c) {
            Some(word) => is_word(&word.text),
            None => is_word(c),
        });
        words.collect::<HashSet<_>>().len()
    };
    // 一樣多時選前面的欄。
    let columns = rows.first().map_or(0, Vec::len);
    (0..columns)
        .rev()
        .max_by_key(|&c| words(c))
        .unwrap_or_default()
}

fn has_known_header(rows: &[Vec<String>]) -> bool {
    rows.first()
        .is_some_and(|row| row.iter().any(|c| HEADERS.contains(&c.trim())))
}

fn column_words(rows: &[Vec<String>], index: usize, header: bool) -> Vec<SourceWord> {
    let mut words = Vec::new();
    for row in rows.iter().skip(usize::from(header)) {
        let Some(cell) = row.get(index).map(|c| c.trim()) else {
            continue;
        };
        match with_reading(cell) {
            Some(word) => words.push(word),
            None => words.extend(split_words(cell)),
        }
    }
    words
}

/// RFC 4180：欄位可用雙引號包住，裡面可以有分隔符號、換行與 `""`。
fn parse_csv(text: &str, delimiter: char) -> Vec<Vec<String>> {
    let mut rows = vec![vec![String::new()]];
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let row = rows.last_mut().expect("at least one row");
        let cell = row.last_mut().expect("at least one cell");
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                cell.push('"');
            }
            '"' if quoted => quoted = false,
            '"' if cell.is_empty() => quoted = true,
            _ if quoted => cell.push(c),
            '\n' => rows.push(vec![String::new()]),
            '\r' => {}
            _ if c == delimiter => row.push(String::new()),
            _ => cell.push(c),
        }
    }
    rows
}

/// 標注音並分類。同一個詞重複出現時只收一次；單字不收（基礎模型都有，加了只會干擾）。
pub fn import(g2p: &G2p, source: &[SourceWord]) -> Import {
    let mut out = Import::default();
    // 清單裡任何地方寫了讀音的詞，就不再自動標。
    let confirmed: HashSet<&str> = source
        .iter()
        .filter(|w| w.reading.is_some())
        .map(|w| w.text.as_str())
        .collect();
    let mut seen = HashSet::new();
    for word in source {
        let text = &word.text;
        if word.reading.is_none() && confirmed.contains(text.as_str()) {
            continue;
        }
        if !seen.insert((text, &word.reading)) {
            continue;
        }
        if !is_word(text) {
            out.skipped.push(text.clone());
            continue;
        }
        let syllables = match &word.reading {
            Some(reading) => reading.clone(),
            None => {
                let Some((syllables, doubts)) = g2p.annotate(text) else {
                    let unknown = |c: &char| g2p.char_readings(*c).is_empty();
                    let chars = text.chars().filter(unknown).collect();
                    out.unreadable.push((text.clone(), chars));
                    continue;
                };
                if !doubts.is_empty() {
                    out.pending.push(Pending {
                        text: text.clone(),
                        syllables: syllables.clone(),
                        doubts,
                    });
                }
                syllables
            }
        };
        out.words += usize::from(out.data.insert_added(syllables, text.clone()));
    }
    out
}

/// 給人看的匯入結果：請使用者確認的詞、查不到讀音的詞與略過的詞。
pub fn report(import: &Import) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "匯入 {} 個詞，其中 {} 個請確認注音",
        import.words,
        import.pending.len()
    );
    for p in &import.pending {
        let _ = writeln!(out, "  {}", describe(p));
    }
    if !import.unreadable.is_empty() {
        let _ = writeln!(
            out,
            "沒有匯入：{} 個詞有查不到讀音的字，請在清單裡補上讀音（詞彙 音節1 音節2 ...）再匯入",
            import.unreadable.len()
        );
        for (text, chars) in &import.unreadable {
            let _ = writeln!(out, "  {text}  查不到「{chars}」");
        }
    }
    if !import.skipped.is_empty() {
        let _ = writeln!(
            out,
            "沒有匯入：{} 個詞不是 2–{MAX_WORD_SYLLABLES} 個漢字",
            import.skipped.len()
        );
        for text in &import.skipped {
            let _ = writeln!(out, "  {text}");
        }
    }
    out
}

/// 附在主題詞庫檔最後的註解，讓還沒確認的詞事後也找得到。
pub fn pending_comments(pending: &[Pending]) -> String {
    pending
        .iter()
        .map(|p| format!("{PENDING_PREFIX}{}\n", describe(p)))
        .collect()
}

/// `詞  採用的讀音  哪個字有疑問、可能的讀音`。
fn describe(p: &Pending) -> String {
    let mut out = format!("{}  {}", p.text, join(&p.syllables, " "));
    for d in &p.doubts {
        let c = p.text.chars().nth(d.index).unwrap_or_default();
        let _ = match d.reason {
            Reason::Polyphone => write!(out, "  破音字「{c}」：{}", join(&d.readings, "／")),
            Reason::Rare => write!(out, "  罕用字「{c}」"),
        };
    }
    out
}

fn join(syllables: &[Syllable], separator: &str) -> String {
    syllables
        .iter()
        .map(Syllable::to_string)
        .collect::<Vec<_>>()
        .join(separator)
}
