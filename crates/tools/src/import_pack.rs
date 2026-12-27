//! 個人匯入：把任何詞清單（文字檔或 CSV）轉成個人主題詞庫（ADR 0012）。
//!
//! 注音由 [`G2p`] 自動標好；破音字的每種念法都收，不必確認。查不到讀音的詞
//! 無法收進主題詞庫，和略過的詞一起回報，不會默默消失。
//!
//! 文字檔以空白與標點分隔成詞；`詞彙 音節1 音節2 ...` 這種使用者詞庫格式的行直接採用
//! 寫好的讀音，不再詢問，所以使用者可以自己補上或更正讀音後重新匯入。
//!
//! 文字檔可以用 `## 名稱` 分成幾段，每一段匯入成一個小詞庫；格式見 `docs/phrase-packs.md`。

use crate::g2p::{Doubt, G2p, Reason, is_han};
use ime_core::decoder::MAX_WORD_SYLLABLES;
use ime_core::{Syllable, UserDictData};
use ime_learn::{PackMeta, PackStore, PhrasePack};
use std::collections::{HashMap, HashSet};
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

/// 清單裡的一段；沒有分段的清單只有一段，沒有名稱。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Section {
    pub name: String,
    /// 清單指定的代表詞。
    pub samples: Vec<String>,
    pub words: Vec<SourceWord>,
}

/// 一份詞清單。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct List {
    /// 檔頭寫的名稱、版本、來源與授權；沒寫的是空字串。
    pub meta: PackMeta,
    pub sections: Vec<Section>,
}

impl From<Vec<SourceWord>> for List {
    fn from(words: Vec<SourceWord>) -> Self {
        let section = Section {
            words,
            ..Section::default()
        };
        Self {
            meta: PackMeta::default(),
            sections: vec![section],
        }
    }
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
    /// 沒有人可以問時，破音字的每種念法都收，照哪個音打都打得出來。
    /// 只有破音字的詞因此不必再確認；`pending` 留下含罕用字的。
    pub fn accept_every_reading(&mut self) {
        for word in &self.pending {
            for syllables in readings(word) {
                self.data.insert_added(syllables, word.text.clone());
            }
        }
        self.pending
            .retain(|p| p.doubts.iter().any(|d| d.reason == Reason::Rare));
    }
}

/// 一個詞最多收幾種念法。
const MAX_READINGS: usize = 16;

/// 這個詞可能的念法：採用的排第一，和它差越少字的越前面。
fn readings(word: &Pending) -> Vec<Vec<Syllable>> {
    // 每一種念法，以及下一個可以換的疑問字；後面的只換更後面的字，才不會重複。
    let mut found = vec![(word.syllables.clone(), 0)];
    let mut next = 0;
    while let Some((syllables, from)) = found.get(next).cloned() {
        next += 1;
        for (i, doubt) in word.doubts.iter().enumerate().skip(from) {
            for &reading in &doubt.readings {
                if reading == word.syllables[doubt.index] {
                    continue;
                }
                if found.len() == MAX_READINGS {
                    return found.into_iter().map(|(s, _)| s).collect();
                }
                let mut other = syllables.clone();
                other[doubt.index] = reading;
                found.push((other, i + 1));
            }
        }
    }
    found.into_iter().map(|(s, _)| s).collect()
}

/// 主題詞庫裡的詞，依注音排序；有好幾種念法的只算一次。
pub fn distinct_words(data: &UserDictData) -> Vec<&str> {
    let mut seen = HashSet::new();
    let words = data.added().values().flatten().map(String::as_str);
    words.filter(|w| seen.insert(*w)).collect()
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

/// 群組 `id` 的第 `n` 個小詞庫。
fn part_id(id: &str, n: usize) -> String {
    format!("{id}-{n}")
}

/// 在後面加上數字，直到不和現有的主題詞庫或匯入的群組同名。`parts` 是要分成幾個小詞庫。
pub fn unused_name(store: &PackStore, name: &str, parts: usize) -> String {
    let groups: HashSet<String> = store
        .list()
        .into_iter()
        .filter_map(|entry| Some(entry.pack.ok()?.meta.clone()))
        .filter(|meta| meta.imported)
        .map(|meta| meta.group)
        .collect();
    let unused = |name: &String| {
        let id = pack_id(name);
        let taken = |id: &str| store.path(id).exists();
        let split = if parts > 1 { parts } else { 0 };
        !groups.contains(name) && !taken(&id) && !(1..=split).any(|n| taken(&part_id(&id, n)))
    };
    std::iter::once(name.to_owned())
        .chain((2..).map(|n| format!("{name} {n}")))
        .find(unused)
        .expect("some name is unused")
}

/// 匯入好的一段。
pub struct Part {
    pub name: String,
    pub samples: Vec<String>,
    pub import: Import,
}

/// 存好的主題詞庫。
#[derive(Debug, PartialEq, Eq)]
pub enum Saved {
    /// 一個主題詞庫的 id。
    Pack(String),
    /// 一個群組，[`PackMeta::group_id`]。
    Group(String),
}

/// 存成新的主題詞庫並開啟；分成好幾段的存成一個群組，一段一個小詞庫。
/// `meta` 的名稱是整份清單的，要是沒有用過的（見 [`unused_name`]）。
pub fn save_parts(store: &PackStore, meta: &PackMeta, parts: Vec<Part>) -> io::Result<Saved> {
    if parts.len() == 1 {
        let part = parts.into_iter().next().expect("one part");
        let meta = PackMeta {
            samples: part.samples.join(" "),
            ..meta.clone()
        };
        let comments = import_comments(&part.import);
        return save(store, meta, part.import.data, &comments).map(Saved::Pack);
    }
    let id = pack_id(&meta.name);
    if id.is_empty() {
        let message = "主題詞庫需要名稱";
        return Err(io::Error::new(io::ErrorKind::InvalidInput, message));
    }
    let mut written = Vec::new();
    let write = || {
        for (i, part) in parts.into_iter().enumerate() {
            let id = part_id(&id, i + 1);
            if store.path(&id).exists() {
                let message = format!("已經有主題詞庫 {}", store.path(&id).display());
                return Err(io::Error::new(io::ErrorKind::AlreadyExists, message));
            }
            let comments = import_comments(&part.import);
            let pack = PhrasePack {
                meta: PackMeta {
                    name: part.name,
                    group: meta.name.clone(),
                    order: (i + 1).to_string(),
                    samples: part.samples.join(" "),
                    imported: true,
                    ..meta.clone()
                },
                data: Arc::new(part.import.data),
            };
            store.write(&id, &(pack.to_text() + &comments))?;
            written.push(id);
        }
        let group = PackMeta {
            group: meta.name.clone(),
            imported: true,
            ..PackMeta::default()
        };
        let group = group.group_id().expect("the name is not empty");
        store.enable_whole_group(&group)?;
        Ok(Saved::Group(group))
    };
    let saved = write();
    if saved.is_err() {
        // 沒有完整存好就不留下檔案，重試時才不會多一份。
        for id in &written {
            let _ = std::fs::remove_file(store.path(id));
        }
    }
    saved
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

/// 個人匯入的主題詞庫寫進檔案的中繼資料：清單的檔頭寫了的照用。
pub fn list_meta(name: &str, input: &Path, header: &PackMeta) -> PackMeta {
    let mut meta = personal_meta(name, input);
    for (field, written) in [
        (&mut meta.version, &header.version),
        (&mut meta.source, &header.source),
        (&mut meta.license, &header.license),
    ] {
        if !written.is_empty() {
            field.clone_from(written);
        }
    }
    meta
}

/// 沒有檔頭的清單用的中繼資料。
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

/// 分了段的清單裡，寫在第一個 `## 名稱` 之前的詞放在這一段。
const UNNAMED_SECTION: &str = "其他";

/// 讀文字檔。`## 名稱` 開始新的一段，同名的合在一起；其他 `#` 開頭的行是註解，
/// `-詞彙 音節...`（隱藏詞）不匯入。
pub fn read_text(text: &str) -> List {
    let text = text.trim_start_matches('\u{FEFF}');
    let header = text.lines().take_while(|l| heading(l.trim()).is_none());
    let meta = PackMeta::parse(&header.collect::<Vec<_>>().join("\n"));
    let mut unnamed = Section {
        samples: meta.samples.split_whitespace().map(str::to_owned).collect(),
        ..Section::default()
    };
    let mut sections: Vec<Section> = Vec::new();
    let mut current = None;
    for line in text.lines().map(str::trim) {
        if let Some(name) = heading(line) {
            let found = sections.iter().position(|s| s.name == name);
            current = found.or_else(|| {
                sections.push(Section {
                    name: name.to_owned(),
                    ..Section::default()
                });
                Some(sections.len() - 1)
            });
            continue;
        }
        let section = match current {
            Some(i) => &mut sections[i],
            None => &mut unnamed,
        };
        if line.starts_with('#') {
            if current.is_some() {
                let samples = PackMeta::parse(line).samples;
                let samples = samples.split_whitespace().map(str::to_owned);
                section.samples.extend(samples);
            }
            continue;
        }
        match line.strip_prefix('-') {
            Some(rest) if with_reading(rest).is_some() => {}
            _ => match with_reading(line) {
                Some(word) => section.words.push(word),
                None => section.words.extend(split_words(line)),
            },
        }
    }
    if sections.is_empty() {
        sections.push(unnamed);
    } else if !unnamed.words.is_empty() {
        match sections.iter_mut().find(|s| s.name == UNNAMED_SECTION) {
            Some(other) => other.words.append(&mut unnamed.words),
            None => sections.push(Section {
                name: UNNAMED_SECTION.to_owned(),
                words: unnamed.words,
                samples: Vec::new(),
            }),
        }
    }
    List { meta, sections }
}

/// `## 名稱` 的名稱。只有符號的是分隔線，三個以上的 `#` 是註解。
fn heading(line: &str) -> Option<&str> {
    let name = line.strip_prefix("##")?.trim();
    (!name.starts_with('#') && name.contains(char::is_alphanumeric)).then_some(name)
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

/// 讀 CSV（或以 Tab 分隔）的一欄。`column` 是標題列的欄名或第幾欄（1 起算），省略時用猜的；
/// 用欄名指定時第一列視為標題，不匯入。
/// 儲存格也可以寫成 `詞彙 音節1 音節2 ...`，直接採用寫好的讀音。
pub fn read_csv(
    text: &str,
    delimiter: char,
    column: Option<&str>,
) -> Result<Vec<SourceWord>, String> {
    let rows = parse_csv(text, delimiter);
    let (index, header) = match column {
        None => (likely_column(&rows), has_known_header(&rows)),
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

/// 猜使用者要匯入哪一欄（0 起算）：整格剛好是一個詞、又不重複的內容最多的那一欄。
fn likely_column(rows: &[Vec<String>]) -> usize {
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

/// 第 `index` 欄（0 起算）的詞；`header` 是第一列是不是欄名，欄名不匯入。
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

/// 一段一段標注音。一段裡寫了讀音的詞，其他段也照用。
///
/// 沒有任何詞可以匯入的段不列，它沒收進去的詞併到前一段回報；全部都沒有時只剩一段空的。
pub fn import_sections(g2p: &G2p, sections: Vec<Section>) -> Vec<Part> {
    let mut written: HashMap<String, Vec<Vec<Syllable>>> = HashMap::new();
    for word in sections.iter().flat_map(|s| &s.words) {
        if let Some(reading) = &word.reading {
            let readings = written.entry(word.text.clone()).or_default();
            if !readings.contains(reading) {
                readings.push(reading.clone());
            }
        }
    }
    let import_section = |section: Section| {
        let mut words = Vec::with_capacity(section.words.len());
        for word in section.words {
            match written.get(&word.text) {
                Some(readings) if word.reading.is_none() => {
                    words.extend(readings.iter().map(|reading| SourceWord {
                        text: word.text.clone(),
                        reading: Some(reading.clone()),
                    }));
                }
                _ => words.push(word),
            }
        }
        let mut import = import(g2p, &words);
        import.accept_every_reading();
        let known = distinct_words(&import.data);
        let mut samples = section.samples;
        samples.retain(|s| known.contains(&s.as_str()));
        Part {
            name: section.name,
            samples,
            import,
        }
    };
    let mut parts: Vec<Part> = Vec::new();
    for mut part in sections.into_iter().map(import_section) {
        match parts.last_mut() {
            Some(last) if part.import.words == 0 || last.import.words == 0 => {
                // 有詞的那一段留下來。
                if last.import.words == 0 {
                    std::mem::swap(last, &mut part);
                }
                last.import.unreadable.append(&mut part.import.unreadable);
                last.import.skipped.append(&mut part.import.skipped);
            }
            _ => parts.push(part),
        }
    }
    parts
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

/// 給人看的匯入結果：含罕用字的詞、查不到讀音的詞與略過的詞。
pub fn report(import: &Import) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "匯入 {} 個詞", distinct_words(&import.data).len());
    if !import.pending.is_empty() {
        let _ = writeln!(
            out,
            "其中 {} 個有罕用字，注音可能不對",
            import.pending.len()
        );
    }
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

/// 附在個人匯入的檔案最後：注音可能不對的詞，以及沒有匯入的詞。
pub fn import_comments(import: &Import) -> String {
    let mut out = pending_comments(&import.pending);
    for (text, chars) in &import.unreadable {
        let _ = writeln!(out, "# 沒有匯入：{text}  查不到「{chars}」的讀音");
    }
    for text in &import.skipped {
        // 其他輸入法的詞裡什麼字都可能有，換行會變成壞掉的一行。
        let text = text.replace(char::is_control, " ");
        let _ = writeln!(out, "# 沒有匯入：{text}");
    }
    out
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
