//! 讀其他輸入法的使用者詞庫：新酷音、小麥注音、威注音（唯音）、微軟注音。
//!
//! 只讀不寫，不會動到原本的檔案。格式由內容判斷，不看副檔名。讀出來的詞交給
//! [`import_pack`](crate::import_pack) 標音、請使用者確認，再存成個人主題詞庫。
//!
//! 新酷音會把送出過的每個詞都記下來，大多是大家都有的常用詞。這些詞再加分只會讓其他句子變錯，
//! 所以只留基礎詞庫沒有的（[`Words::keep_new`]）；其他三種是使用者自己加的詞，全部留著。

mod sqlite;

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use ime_core::{Syllable, Tone};

use crate::g2p::G2p;
use crate::import_pack::{SourceWord, decode};

/// 音節最多的詞；只用來擋下壞掉的檔案，太長的詞由匯入時回報。
const MAX_SYLLABLES: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ime {
    Chewing,
    McBopomofo,
    /// 小麥注音與威注音的檔案長得一樣，從檔案匯入時分不出來。
    McBopomofoOrVChewing,
    Microsoft,
}

impl Ime {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Chewing => "新酷音",
            Self::McBopomofo => "小麥注音",
            Self::McBopomofoOrVChewing => "小麥注音或威注音",
            Self::Microsoft => "微軟注音",
        }
    }
}

/// 從其他輸入法讀出來的詞，常用的在前面。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Words {
    pub ime: Ime,
    pub words: Vec<SourceWord>,
}

impl Words {
    /// 新酷音自動記下的詞裡，去掉單字與基礎詞庫已經有的詞；回傳去掉幾個。
    pub fn keep_new(&mut self, g2p: &G2p) -> usize {
        let before = self.words.len();
        if self.ime == Ime::Chewing {
            self.words
                .retain(|w| w.text.chars().nth(1).is_some() && !g2p.has_word(&w.text));
        }
        before - self.words.len()
    }
}

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    /// 看得出是哪一種，但內容不完整或不符合格式。
    Corrupt(Ime),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) if e.kind() == io::ErrorKind::NotFound => write!(f, "找不到檔案"),
            Self::Io(e) => write!(f, "讀不到檔案：{e}"),
            Self::Corrupt(ime) => write!(f, "{}的詞庫檔壞了，或是還不支援的版本", ime.name()),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// 這台電腦上的一份使用者詞庫。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub ime: Ime,
    pub path: PathBuf,
}

/// 找出這台電腦上的使用者詞庫。`roaming` 是 `%APPDATA%`，`home` 是使用者資料夾。
/// 威注音只有 macOS 版，不會在這裡找到。
pub fn find(roaming: &Path, home: &Path) -> Vec<Found> {
    // 新酷音換格式時舊檔會留著，所以同一個資料夾只取最新的格式。
    const CHEWING: [&str; 4] = [
        "v4/user_dict.csv",
        "chewing.dat",
        "chewing.sqlite3",
        "uhash.dat",
    ];
    let places: [(Ime, PathBuf, &[&str]); 6] = [
        (Ime::Chewing, roaming.join("Chewing"), &CHEWING),
        (Ime::Chewing, home.join("ChewingTextService"), &CHEWING),
        (Ime::Chewing, roaming.join("PIME/chewing"), &CHEWING),
        (
            Ime::McBopomofo,
            roaming.join("WinMcBopomofo"),
            &["user.txt"],
        ),
        (
            Ime::McBopomofo,
            roaming.join("PIME/mcbopomofo"),
            &["data.txt"],
        ),
        (
            Ime::Microsoft,
            roaming.join("Microsoft/IME/15.0/IMETC"),
            &["TCEUDP.UPT"],
        ),
    ];
    let first = |(ime, dir, names): (Ime, PathBuf, &[&str])| {
        let path = names.iter().map(|n| dir.join(n)).find(|p| p.is_file())?;
        Some(Found { ime, path })
    };
    places.into_iter().filter_map(first).collect()
}

/// 讀一個檔案；不是其他輸入法的詞庫時是 `None`（可能是一般的詞清單）。
pub fn read(path: &Path) -> Result<Option<Words>, Error> {
    let bytes = std::fs::read(path)?;
    if bytes.starts_with(b"SQLite format 3\0") {
        return found(Ime::Chewing, sqlite::read(path)?).map(Some);
    }
    parse(&bytes)
}

fn found(ime: Ime, words: Option<Vec<SourceWord>>) -> Result<Words, Error> {
    let words = words.ok_or(Error::Corrupt(ime))?;
    Ok(Words { ime, words })
}

/// 判斷格式並讀出詞；SQLite 要由 [`read`] 開檔。
pub fn parse(bytes: &[u8]) -> Result<Option<Words>, Error> {
    if bytes.starts_with(b"USERDEFP") {
        return found(Ime::Microsoft, microsoft(bytes)).map(Some);
    }
    if bytes.starts_with(b"CBiH") {
        return found(Ime::Chewing, chewing_hash(bytes)).map(Some);
    }
    if let Some(document) = trie_document(bytes) {
        return found(Ime::Chewing, chewing_trie(document)).map(Some);
    }
    let Some(text) = decode(bytes).ok().or_else(|| from_big5(bytes)) else {
        return Ok(None);
    };
    if let Some(words) = chewing_hash_text(&text).or_else(|| chewing_csv(&text)) {
        return found(Ime::Chewing, Some(words)).map(Some);
    }
    if let Some(words) = hyphenated(&text) {
        return found(Ime::McBopomofoOrVChewing, Some(words)).map(Some);
    }
    match microsoft_text(&text) {
        Some(words) => found(Ime::Microsoft, Some(words)).map(Some),
        None => Ok(None),
    }
}

/// 讀音和字數對不上時不採用，改由我們標音。
fn word(text: &str, reading: Option<Vec<Syllable>>) -> SourceWord {
    let count = text.chars().count();
    SourceWord {
        text: text.to_owned(),
        reading: reading.filter(|r| r.len() == count),
    }
}

/// 依使用次數由多到少，同次數維持原本的順序。
fn by_use(mut words: Vec<(SourceWord, i64)>) -> Vec<SourceWord> {
    words.sort_by_key(|&(_, uses)| std::cmp::Reverse(uses));
    words.into_iter().map(|(w, _)| w).collect()
}

/// 新酷音的 16 位元音節：位元配置和 [`Syllable::to_code`] 相同，只有聲調的編號不同
/// （一聲 0 或 5、輕聲 1、二聲 2、三聲 3、四聲 4）。
fn chewing_syllable(code: u16) -> Option<Syllable> {
    let mut syllable = Syllable::from_code(code & !0b111)?;
    syllable.tone = Some(match code & 0b111 {
        0 | 5 => Tone::First,
        1 => Tone::Neutral,
        2 => Tone::Second,
        3 => Tone::Third,
        4 => Tone::Fourth,
        _ => return None,
    });
    (!syllable.is_empty()).then_some(syllable)
}

fn chewing_syllables(codes: impl IntoIterator<Item = u16>) -> Option<Vec<Syllable>> {
    codes.into_iter().map(chewing_syllable).collect()
}

/// 新酷音 0.14 的 `user_dict.csv`：`詞,注音 注音,偏好`，沒有欄名。偏好 -100 是使用者不要的詞。
fn chewing_csv(text: &str) -> Option<Vec<SourceWord>> {
    let mut words = Vec::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let mut cells = line.split(',').map(str::trim);
        let (text, reading, boost) = (cells.next()?, cells.next()?, cells.next()?);
        let boost: i8 = boost.parse().ok()?;
        if cells.next().is_some() || text.is_empty() {
            return None;
        }
        if boost > -100 {
            words.push((word(text, syllables(reading)), i64::from(boost)));
        }
    }
    (!words.is_empty()).then(|| by_use(words))
}

/// 新酷音 0.3 以前的文字格式：第一行是總次數，之後是 `詞 音節碼... 次數 時間 最大 原始`。
fn chewing_hash_text(text: &str) -> Option<Vec<SourceWord>> {
    let mut lines = text.lines();
    lines.next()?.trim().parse::<u64>().ok()?;
    let mut words = Vec::new();
    for line in lines.filter(|l| !l.trim().is_empty()) {
        let mut cells = line.split_ascii_whitespace();
        let text = cells.next()?;
        let numbers: Vec<i64> = cells.map(str::parse).collect::<Result<_, _>>().ok()?;
        let count = text.chars().count();
        if numbers.len() != count + 4 {
            return None;
        }
        let codes = numbers[..count].iter().map(|&n| u16::try_from(n).ok());
        let codes: Option<Vec<u16>> = codes.collect();
        let reading = codes.and_then(chewing_syllables);
        words.push((word(text, reading), numbers[count]));
    }
    (!words.is_empty()).then(|| by_use(words))
}

/// 新酷音 0.4 以前的二進位格式：`CBiH`、4 位元組總次數，之後每 125 位元組一個詞。
fn chewing_hash(bytes: &[u8]) -> Option<Vec<SourceWord>> {
    let mut words = Vec::new();
    for record in bytes.get(8..)?.chunks_exact(125) {
        let uses = i32::from_le_bytes(record[..4].try_into().ok()?);
        let count = usize::from(record[16]);
        let text_at = 17 + 2 * count;
        let Some(&len) = record.get(text_at) else {
            continue;
        };
        let text = record.get(text_at + 1..text_at + 1 + usize::from(len));
        let Some(text) = text.and_then(|t| std::str::from_utf8(t).ok()) else {
            continue;
        };
        // 次數是負的表示已經刪掉。
        if uses < 0 || text.is_empty() {
            continue;
        }
        let codes = record[17..text_at].chunks_exact(2);
        let reading = chewing_syllables(codes.map(|c| u16::from_le_bytes([c[0], c[1]])));
        words.push((word(text, reading), i64::from(uses)));
    }
    Some(by_use(words))
}

/// 讀一個 DER 欄位：（標籤, 內容, 剩下的）。
fn der(bytes: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = bytes.split_first()?;
    let (&first, rest) = rest.split_first()?;
    let (len, rest) = match first {
        0..=0x7F => (usize::from(first), rest),
        0x81..=0x84 => {
            let (len, rest) = rest.split_at_checked(usize::from(first & 0x7F))?;
            let len = len.iter().fold(0, |n, &b| n << 8 | usize::from(b));
            (len, rest)
        }
        _ => return None,
    };
    let (value, rest) = rest.split_at_checked(len)?;
    Some((tag, value, rest))
}

/// 新酷音 0.6–0.13 的 `chewing.dat` 是 DER，第一欄是字串 `CHEW`。回傳第一欄之後的內容。
fn trie_document(bytes: &[u8]) -> Option<&[u8]> {
    // 只看開頭，被截斷的檔案也認得出是哪一種。
    const MAGIC: &[u8] = b"\x0C\x04CHEW";
    let header = match (bytes.first()?, bytes.get(1)?) {
        (0x30, 0..=0x7F) => 2,
        (0x30, n @ 0x81..=0x84) => 2 + usize::from(n & 0x7F),
        _ => return None,
    };
    bytes.get(header..)?.strip_prefix(MAGIC)
}

/// 欄位依序是版本、說明、索引、詞。索引每 8 位元組一個節點：起點 4、數量 2、音節 2（大端序）；
/// 音節 0 是葉子，起點與數量改指詞的位元組範圍。
fn chewing_trie(document: &[u8]) -> Option<Vec<SourceWord>> {
    let (_, version, rest) = der(document)?;
    let (_, _info, rest) = der(rest)?;
    let (_, index, rest) = der(rest)?;
    let (_, phrases, _) = der(rest)?;
    if version != [0] {
        return None;
    }
    let node = |i: usize| {
        let n = index.get(i.checked_mul(8)?..)?.get(..8)?;
        let begin = u32::from_be_bytes([n[0], n[1], n[2], n[3]]) as usize;
        let end = begin + usize::from(u16::from_be_bytes([n[4], n[5]]));
        Some((begin, end, u16::from_be_bytes([n[6], n[7]])))
    };
    let mut words = Vec::new();
    // 子節點一定在後面，每個節點只會走到一次，所以壞掉的檔案也不會繞圈。
    let mut stack = vec![(0, Vec::new())];
    let mut visited = 0;
    while let Some((i, codes)) = stack.pop() {
        visited += 1;
        let (begin, end, _) = node(i)?;
        if visited > index.len() / 8 || codes.len() > MAX_SYLLABLES || (begin <= i && begin != end)
        {
            return None;
        }
        for child in begin..end {
            let (from, to, code) = node(child)?;
            if code != 0 {
                let codes = codes.iter().copied().chain([code]).collect();
                stack.push((child, codes));
                continue;
            }
            let reading = chewing_syllables(codes.iter().copied());
            let mut rest = phrases.get(from..to)?;
            while !rest.is_empty() {
                let (_, phrase, next) = der(rest)?;
                let (_, text, phrase) = der(phrase)?;
                let (_, uses, _) = der(phrase)?;
                let uses = uses.iter().fold(0, |n: i64, &b| n << 8 | i64::from(b));
                let text = std::str::from_utf8(text).ok()?;
                words.push((word(text, reading.clone()), uses));
                rest = next;
            }
        }
    }
    Some(by_use(words))
}

/// 小麥注音與威注音：`詞 注音-注音`，後面可以有權重與 `#` 註解。
fn hyphenated(text: &str) -> Option<Vec<SourceWord>> {
    let mut words = Vec::new();
    let mut recognized = false;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or_default();
        let mut cells = line.split_whitespace();
        let Some(text) = cells.next() else { continue };
        let reading = cells.next().and_then(|r| syllables(&r.replace('-', " ")));
        recognized |= reading.as_ref().is_some_and(|r| r.len() > 1);
        // 權重只能是一個數字；其他寫法是別種清單。
        if cells.next().is_some_and(|w| w.parse::<f64>().is_err()) || cells.next().is_some() {
            return None;
        }
        words.push(word(text, reading));
    }
    recognized.then_some(words)
}

fn syllables(text: &str) -> Option<Vec<Syllable>> {
    let parsed: Result<Vec<Syllable>, _> = text.split_whitespace().map(str::parse).collect();
    parsed.ok().filter(|s| !s.is_empty())
}

/// 微軟注音「使用者造詞」匯出的文字檔：`詞 注音 注音`，音節以全形空白補齊寬度，一聲寫成 `ˉ`。
fn microsoft_text(text: &str) -> Option<Vec<SourceWord>> {
    // 和我們自己的格式只差在這兩個字元；都沒有時由一般的匯入處理，結果相同。
    if !text.contains(['\u{3000}', 'ˉ']) {
        return None;
    }
    let mut words = Vec::new();
    for line in text.lines() {
        let line = line.replace('ˉ', "");
        let Some((text, rest)) = line.trim().split_once(char::is_whitespace) else {
            continue;
        };
        let count = text.chars().count();
        // 全形空白是補齊用的還是分隔用的，以對得上字數的為準。
        let readings = [rest.replace('\u{3000}', ""), rest.to_owned()];
        let reading = readings
            .iter()
            .filter_map(|r| syllables(r))
            .find(|r| r.len() == count);
        words.push(word(text, Some(reading?)));
    }
    (!words.is_empty()).then_some(words)
}

/// 微軟注音的 `TCEUDP.UPT`（小端序）：檔頭 0x10 是資料起點、0x14 終點、0x1C 詞數。
/// 每筆：2 位元組長度、每字 4 位元組音節碼、4 位元組、每字 2 位元組 UTF-16，再補齊。
fn microsoft(bytes: &[u8]) -> Option<Vec<SourceWord>> {
    let u16_at = |at: usize| Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?));
    let u32_at = |at: usize| {
        let n = u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?);
        usize::try_from(n).ok()
    };
    let (mut at, end, count) = (u32_at(0x10)?, u32_at(0x14)?, u32_at(0x1C)?);
    if at < 0x20 || end > bytes.len() {
        return None;
    }
    let mut words = Vec::new();
    while words.len() < count && at < end {
        let len = usize::from(u16_at(at)?);
        if len == 0 || at + len > end {
            return None;
        }
        words.push(microsoft_record(&bytes[at..at + len])?);
        at += len;
    }
    (words.len() == count).then_some(words)
}

/// 記錄沒有寫字數，只能從長度推：補齊後可能對到兩種字數，所以再看音節與字是不是都合理。
fn microsoft_record(record: &[u8]) -> Option<SourceWord> {
    let units = |from: usize, to: usize| {
        let bytes = record.get(from..to)?;
        Some(
            bytes
                .chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]])),
        )
    };
    (1..=MAX_SYLLABLES).rev().find_map(|n| {
        let text_at = 6 + 4 * n;
        let text: Vec<u16> = units(text_at, text_at + 2 * n)?.collect();
        let text = String::from_utf16(&text).ok()?;
        if !text.chars().all(crate::g2p::is_han) || text.chars().count() != n {
            return None;
        }
        // 位元配置和 `Syllable::to_code` 相同，往左移了 2 位；每個音節後面補兩個 0。
        let codes = units(2, 2 + 4 * n)?.step_by(2);
        let reading: Option<Vec<Syllable>> = codes
            .map(|code| {
                let mut syllable = Syllable::from_code(code >> 2)?;
                syllable.tone.get_or_insert(Tone::First);
                (code & 0b11 == 0 && !syllable.is_empty()).then_some(syllable)
            })
            .collect();
        reading.map(|r| word(&text, Some(r)))
    })
}

/// 舊版微軟注音匯出的是 Big5。
#[cfg(windows)]
fn from_big5(bytes: &[u8]) -> Option<String> {
    #[link(name = "kernel32", kind = "raw-dylib")]
    unsafe extern "system" {
        fn MultiByteToWideChar(
            code_page: u32,
            flags: u32,
            from: *const u8,
            from_len: i32,
            to: *mut u16,
            to_len: i32,
        ) -> i32;
    }
    const BIG5: u32 = 950;
    const ERR_INVALID_CHARS: u32 = 8;
    let len = i32::try_from(bytes.len()).ok()?;
    let convert = |to: &mut [u16]| {
        let to_len = i32::try_from(to.len()).ok()?;
        // SAFETY: 兩個指標與長度都來自有效的切片；`to` 是空的時只回傳需要的長度。
        let written = unsafe {
            MultiByteToWideChar(
                BIG5,
                ERR_INVALID_CHARS,
                bytes.as_ptr(),
                len,
                to.as_mut_ptr(),
                to_len,
            )
        };
        usize::try_from(written).ok().filter(|&n| n > 0)
    };
    let mut wide = vec![0; convert(&mut [])?];
    let written = convert(&mut wide)?;
    String::from_utf16(&wide[..written]).ok()
}

#[cfg(not(windows))]
fn from_big5(_: &[u8]) -> Option<String> {
    None
}
