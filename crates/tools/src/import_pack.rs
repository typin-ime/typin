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
use std::collections::HashSet;
use std::fmt::Write as _;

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

/// 沒有用欄名指定欄位時，第一列是這些字就當成標題、不匯入。
const HEADERS: [&str; 8] = [
    "名稱",
    "名字",
    "姓名",
    "詞",
    "詞彙",
    "詞語",
    "詞條",
    "中文名",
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
    let (index, skip) = match column {
        None => (0, 0),
        Some(c) => {
            let header = rows.first().map_or(&[][..], Vec::as_slice);
            match (header.iter().position(|h| h.trim() == c), c.parse()) {
                (Some(i), _) => (i, 1),
                (None, Ok(n @ 1usize..)) => (n - 1, 0),
                _ => {
                    return Err(format!(
                        "找不到欄位「{c}」；標題列是：{}",
                        header.join("、")
                    ));
                }
            }
        }
    };
    let mut words = Vec::new();
    for (i, row) in rows.iter().enumerate().skip(skip) {
        let Some(cell) = row.get(index).map(|c| c.trim()) else {
            continue;
        };
        if i == 0 && HEADERS.contains(&cell) {
            continue;
        }
        match with_reading(cell) {
            Some(word) => words.push(word),
            None => words.extend(split_words(cell)),
        }
    }
    Ok(words)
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
        let chars = text.chars().count();
        if !(2..=MAX_WORD_SYLLABLES).contains(&chars) || !text.chars().all(is_han) {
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
        .map(|p| format!("# 待確認：{}\n", describe(p)))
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
