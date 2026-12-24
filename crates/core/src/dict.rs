//! 詞庫：依音節序列查詞與 unigram 分數、查 bigram 分數。
//!
//! 這裡定義解碼器使用的 [`Dictionary`] 介面，以及基礎模型詞庫檔的二進位格式
//! （[`DictBuilder`] 寫出、[`BaseDict`] 讀取）。格式為小端序、固定長度記錄，
//! 可以直接對 mmap 的位元組做二分搜尋，不需要先解析成記憶體中的結構。
//!
//! 分數一律是以 10 為底的對數機率，與 ARPA 檔相同。
//!
//! # 檔案格式（版本 1）
//!
//! ```text
//! header     64 bytes   magic "IMEDICT1"、版本、各區段的數量與位移
//! words      8 × N      每個詞：文字池位移 u32、長度 u32
//! strings    bytes      所有詞的 UTF-8 文字
//! entries    16 × M     依音節序列排序：音節池位移 u32、詞 u32、unigram f32、
//!                       音節數 u8、讀音類別 u8、保留 u16
//! syllables  2 × K      音節代碼（見 `Syllable::to_code`）
//! bigrams    12 × B     依（前詞、後詞）排序：前詞 u32、後詞 u32、分數 f32
//! ```

use crate::syllable::Syllable;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fmt;

/// 詞庫中一個詞（文字形式）的編號。同一個詞的不同讀音共用同一個編號。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WordId(pub u32);

/// 同一個詞在某個讀音下的常用程度，取自詞庫來源資料的 `V` 欄位。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Variant {
    Primary,
    Secondary,
    Uncommon,
}

impl Variant {
    const fn to_byte(self) -> u8 {
        match self {
            Variant::Primary => 0,
            Variant::Secondary => 1,
            Variant::Uncommon => 2,
        }
    }

    const fn from_byte(b: u8) -> Option<Self> {
        match b {
            0 => Some(Variant::Primary),
            1 => Some(Variant::Secondary),
            2 => Some(Variant::Uncommon),
            _ => None,
        }
    }
}

/// 某段音節序列可以轉成的一個詞。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Phrase<'a> {
    pub word: WordId,
    pub text: &'a str,
    /// unigram 對數機率（log10）。
    pub log_prob: f32,
    pub variant: Variant,
}

/// 查讀音時，一個位置可以接受的一個音節。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Choice {
    /// 沒有聲調的可以是任何聲調，否則必須完全相同。
    pub syllable: Syllable,
    /// 採用時的扣分（log10）；詞庫不看，由解碼器計算。
    pub penalty: f64,
    /// 當成按到鄰鍵；一個讀音最多用一次。
    pub slip: bool,
}

impl Choice {
    /// 照使用者打的，不扣分。
    pub const fn typed(syllable: Syllable) -> Self {
        Self {
            syllable,
            penalty: 0.0,
            slip: false,
        }
    }
}

/// 詞庫裡前詞相同的一段 bigram，見 [`Dictionary::bigrams_after`]。預設值是空的。
#[derive(Debug, Clone, Copy, Default)]
pub struct BigramRange {
    start: usize,
    end: usize,
}

/// 解碼器看到的詞庫。
pub trait Dictionary {
    /// 這段音節序列完全對應的詞，依 unigram 分數由高到低排列；查不到時為空。
    fn phrases(&self, syllables: &[Syllable]) -> Vec<Phrase<'_>>;

    /// 詞庫裡有詞的讀音中，符合 `pattern` 的全部讀音，不重複。每個位置的音節必須符合
    /// `pattern` 在那個位置列出的其中一個；回傳的每個音節都有聲調。
    fn readings(&self, pattern: &[Vec<Choice>]) -> Vec<Vec<Syllable>>;

    /// 前詞是 `prev` 的所有 bigram。同一個前詞要接很多後詞時，先取一次再重複給
    /// [`bigram_in`](Self::bigram_in) 用，省下重找前詞的時間。
    fn bigrams_after(&self, prev: WordId) -> BigramRange;

    /// `after` 裡後詞是 `next` 的 bigram 對數機率（log10）；沒有資料時回傳 `None`，由解碼器退回
    /// unigram。
    fn bigram_in(&self, after: BigramRange, next: WordId) -> Option<f32>;

    /// `prev` 之後接 `next` 的 bigram 對數機率（log10）。
    fn bigram(&self, prev: WordId, next: WordId) -> Option<f32> {
        self.bigram_in(self.bigrams_after(prev), next)
    }

    /// 詞的文字。
    fn word(&self, id: WordId) -> &str;

    /// 含有 `chars` 任何一個字的所有詞條與讀音，順序不拘。分數是詞本身的，不含學到的偏好；
    /// 隱藏的詞也在內，因為別人寫的文字裡一樣會有。
    ///
    /// 詞庫依讀音排序，由文字找讀音要掃過全部的詞；只給重新轉換這種偶爾才做一次的事用。
    fn entries_with(&self, chars: &HashSet<char>) -> Vec<(Vec<Syllable>, Phrase<'_>)>;

    /// 讀成 `reading` 的 `word` 有沒有可能因為前文而加分；沒有時解碼器不必逐一問
    /// [`context_bonus`](Self::context_bonus)。
    fn may_have_context_bonus(&self, _reading: &[Syllable], _word: WordId) -> bool {
        false
    }

    /// 讀成 `reading` 的 `word` 接在 `prev` 之後的加分（log10）；`prev` 為 `None` 是句首，
    /// 或緊接在原樣字元之後。只有使用者層會給（ADR 0006）。
    fn context_bonus(&self, _prev: Option<WordId>, _reading: &[Syllable], _word: WordId) -> f64 {
        0.0
    }
}

const MAGIC: &[u8; 8] = b"IMEDICT1";
const VERSION: u32 = 1;
const HEADER_LEN: usize = 64;
const WORD_LEN: usize = 8;
const ENTRY_LEN: usize = 16;
const BIGRAM_LEN: usize = 12;
/// 音節代碼中聲調的位元（見 [`Syllable::to_code`]）。
const TONE_MASK: u16 = 0b111;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DictError {
    BadMagic,
    UnsupportedVersion(u32),
    /// 區段位移或長度超出檔案範圍，或內容不一致。
    Corrupt(&'static str),
}

impl fmt::Display for DictError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadMagic => write!(f, "not a dictionary file"),
            Self::UnsupportedVersion(v) => write!(f, "unsupported dictionary version {v}"),
            Self::Corrupt(what) => write!(f, "corrupt dictionary: {what}"),
        }
    }
}

impl std::error::Error for DictError {}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn u16_at(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}

fn f32_at(bytes: &[u8], offset: usize) -> f32 {
    f32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

/// 唯讀的基礎模型詞庫，直接建立在檔案位元組（通常是 mmap）之上。
#[derive(Debug, Clone, Copy)]
pub struct BaseDict<'a> {
    words: &'a [u8],
    strings: &'a [u8],
    entries: &'a [u8],
    syllables: &'a [u8],
    bigrams: &'a [u8],
}

impl<'a> BaseDict<'a> {
    /// 驗證檔頭與區段範圍。詞的文字在這裡一次驗證為 UTF-8，之後查詢不必再檢查。
    pub fn from_bytes(bytes: &'a [u8]) -> Result<Self, DictError> {
        if bytes.len() < HEADER_LEN || &bytes[..8] != MAGIC {
            return Err(DictError::BadMagic);
        }
        let field = |i: usize| u32_at(bytes, 8 + 4 * i) as usize;
        let version = field(0) as u32;
        if version != VERSION {
            return Err(DictError::UnsupportedVersion(version));
        }
        let (word_count, entry_count, bigram_count) = (field(1), field(2), field(3));
        let (syllable_count, string_len) = (field(4), field(5));
        let section = |offset: usize, len: usize, what| {
            offset
                .checked_add(len)
                .filter(|&end| offset >= HEADER_LEN && end <= bytes.len())
                .map(|end| &bytes[offset..end])
                .ok_or(DictError::Corrupt(what))
        };
        let dict = BaseDict {
            words: section(field(6), word_count * WORD_LEN, "words")?,
            strings: section(field(7), string_len, "strings")?,
            entries: section(field(8), entry_count * ENTRY_LEN, "entries")?,
            syllables: section(field(9), syllable_count * 2, "syllables")?,
            bigrams: section(field(10), bigram_count * BIGRAM_LEN, "bigrams")?,
        };
        std::str::from_utf8(dict.strings).map_err(|_| DictError::Corrupt("strings"))?;
        for i in 0..word_count {
            let (start, len) = dict.word_span(i);
            let ok = start
                .checked_add(len)
                .is_some_and(|end| end <= dict.strings.len() && dict.word_text_checked(start, end));
            if !ok {
                return Err(DictError::Corrupt("word span"));
            }
        }
        for i in 0..entry_count {
            let base = i * ENTRY_LEN;
            let (offset, len) = (
                u32_at(dict.entries, base) as usize,
                dict.entries[base + 12] as usize,
            );
            if u32_at(dict.entries, base + 4) as usize >= word_count
                || offset + len > syllable_count
                || Variant::from_byte(dict.entries[base + 13]).is_none()
            {
                return Err(DictError::Corrupt("entry"));
            }
        }
        Ok(dict)
    }

    pub fn word_count(&self) -> usize {
        self.words.len() / WORD_LEN
    }

    pub fn entry_count(&self) -> usize {
        self.entries.len() / ENTRY_LEN
    }

    pub fn bigram_count(&self) -> usize {
        self.bigrams.len() / BIGRAM_LEN
    }

    /// 所有詞條（音節序列與詞），依音節序列排序。
    pub fn entries(&self) -> impl Iterator<Item = (Vec<Syllable>, Phrase<'a>)> + '_ {
        (0..self.entry_count()).map(|i| {
            let syllables = self
                .entry_syllables(i)
                .filter_map(Syllable::from_code)
                .collect();
            (syllables, self.entry(i))
        })
    }

    fn entry_word(&self, i: usize) -> WordId {
        WordId(u32_at(self.entries, i * ENTRY_LEN + 4))
    }

    fn word_span(&self, i: usize) -> (usize, usize) {
        let base = i * WORD_LEN;
        (
            u32_at(self.words, base) as usize,
            u32_at(self.words, base + 4) as usize,
        )
    }

    fn word_text_checked(&self, start: usize, end: usize) -> bool {
        std::str::from_utf8(&self.strings[start..end]).is_ok()
    }

    /// 第 `i` 筆詞條的音節代碼序列與排序用的比較。
    fn entry_syllables(&self, i: usize) -> impl Iterator<Item = u16> + '_ {
        let base = i * ENTRY_LEN;
        let offset = u32_at(self.entries, base) as usize;
        let len = self.entries[base + 12] as usize;
        (offset..offset + len).map(|j| u16_at(self.syllables, j * 2))
    }

    /// 第 `i` 筆詞條的第 `depth` 個音節代碼；詞條沒有這麼長時是 `None`，排在所有代碼之前。
    fn entry_code(&self, i: usize, depth: usize) -> Option<u16> {
        let base = i * ENTRY_LEN;
        let offset = u32_at(self.entries, base) as usize;
        let len = self.entries[base + 12] as usize;
        (depth < len).then(|| u16_at(self.syllables, (offset + depth) * 2))
    }

    /// `[lo, hi)` 的詞條前 `prefix.len()` 個音節都等於 `prefix`；往下找符合 `pattern` 的讀音。
    fn collect_readings(
        &self,
        pattern: &[Vec<Choice>],
        (lo, hi): (usize, usize),
        slipped: bool,
        prefix: &mut Vec<Syllable>,
        out: &mut Vec<Vec<Syllable>>,
    ) {
        let depth = prefix.len();
        let Some(choices) = pattern.get(depth) else {
            // 長度剛好的詞條排在同樣開頭的詞條最前面。
            if lo < hi && self.entry_code(lo, depth).is_none() {
                out.push(prefix.clone());
            }
            return;
        };
        for choice in choices.iter().filter(|c| !(slipped && c.slip)) {
            // 聲調在代碼的最低位，同一個音節的所有聲調是連續的一段。
            let first = choice.syllable.to_code();
            let last = match choice.syllable.tone {
                Some(_) => first,
                None => first | TONE_MASK,
            };
            let mut at =
                lo + partition_point(hi - lo, |i| self.entry_code(lo + i, depth) < Some(first));
            while at < hi {
                let Some(code) = self.entry_code(at, depth).filter(|&c| c <= last) else {
                    break;
                };
                let end =
                    at + partition_point(hi - at, |i| self.entry_code(at + i, depth) <= Some(code));
                if let Some(s) = Syllable::from_code(code) {
                    prefix.push(s);
                    self.collect_readings(pattern, (at, end), slipped || choice.slip, prefix, out);
                    prefix.pop();
                }
                at = end;
            }
        }
    }

    fn entry(&self, i: usize) -> Phrase<'a> {
        let base = i * ENTRY_LEN;
        let word = self.entry_word(i);
        Phrase {
            word,
            text: self.text(word),
            log_prob: f32_at(self.entries, base + 8),
            variant: Variant::from_byte(self.entries[base + 13]).expect("validated in from_bytes"),
        }
    }

    fn text(&self, id: WordId) -> &'a str {
        let (start, len) = self.word_span(id.0 as usize);
        std::str::from_utf8(&self.strings[start..start + len]).expect("validated in from_bytes")
    }
}

impl Dictionary for BaseDict<'_> {
    fn phrases(&self, syllables: &[Syllable]) -> Vec<Phrase<'_>> {
        let key: Vec<u16> = syllables.iter().map(Syllable::to_code).collect();
        let cmp = |i: usize| self.entry_syllables(i).cmp(key.iter().copied());
        let n = self.entry_count();
        let first = partition_point(n, |i| cmp(i) == Ordering::Less);
        let last = first + partition_point(n - first, |i| cmp(first + i) == Ordering::Equal);
        let mut phrases: Vec<_> = (first..last).map(|i| self.entry(i)).collect();
        phrases.sort_by(|a, b| b.log_prob.total_cmp(&a.log_prob));
        phrases
    }

    fn readings(&self, pattern: &[Vec<Choice>]) -> Vec<Vec<Syllable>> {
        let mut out = Vec::new();
        if !pattern.is_empty() {
            let all = (0, self.entry_count());
            self.collect_readings(pattern, all, false, &mut Vec::new(), &mut out);
            out.sort_unstable();
            out.dedup();
        }
        out
    }

    fn bigrams_after(&self, prev: WordId) -> BigramRange {
        let at = |i: usize| u32_at(self.bigrams, i * BIGRAM_LEN);
        let n = self.bigram_count();
        let start = partition_point(n, |i| at(i) < prev.0);
        let end = start + partition_point(n - start, |i| at(start + i) == prev.0);
        BigramRange { start, end }
    }

    fn bigram_in(&self, after: BigramRange, next: WordId) -> Option<f32> {
        let BigramRange { start, end } = after;
        let at = |i: usize| u32_at(self.bigrams, i * BIGRAM_LEN + 4);
        let i = start + partition_point(end - start, |i| at(start + i) < next.0);
        (i < end && at(i) == next.0).then(|| f32_at(self.bigrams, i * BIGRAM_LEN + 8))
    }

    fn word(&self, id: WordId) -> &str {
        self.text(id)
    }

    fn entries_with(&self, chars: &HashSet<char>) -> Vec<(Vec<Syllable>, Phrase<'_>)> {
        // 要掃過十幾萬個詞：常用平面的字查表，比逐字算雜湊快得多。
        let mut common = vec![false; 0x1_0000];
        for &c in chars {
            if let Some(slot) = common.get_mut(c as usize) {
                *slot = true;
            }
        }
        let has = |c: char| match common.get(c as usize) {
            Some(&found) => found,
            None => chars.contains(&c),
        };
        let wanted: Vec<bool> = (0..self.word_count() as u32)
            .map(|i| self.text(WordId(i)).chars().any(has))
            .collect();
        (0..self.entry_count())
            .filter(|&i| wanted[self.entry_word(i).0 as usize])
            .map(|i| {
                let codes = self.entry_syllables(i);
                (
                    codes.filter_map(Syllable::from_code).collect(),
                    self.entry(i),
                )
            })
            .collect()
    }
}

/// `[0, n)` 中第一個使 `pred` 為假的索引；`pred` 必須先真後假。
fn partition_point(n: usize, pred: impl Fn(usize) -> bool) -> usize {
    let (mut lo, mut hi) = (0, n);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if pred(mid) {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}

/// 在記憶體中收集詞條與 bigram，寫出詞庫檔。
#[derive(Debug, Default)]
pub struct DictBuilder {
    words: Vec<String>,
    ids: HashMap<String, WordId>,
    /// (音節序列, 詞) → (unigram, 讀音類別)
    entries: HashMap<(Vec<u16>, WordId), (f32, Variant)>,
    bigrams: HashMap<(WordId, WordId), f32>,
}

impl DictBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    fn intern(&mut self, text: &str) -> WordId {
        if let Some(&id) = self.ids.get(text) {
            return id;
        }
        let id = WordId(u32::try_from(self.words.len()).expect("too many words"));
        self.words.push(text.to_owned());
        self.ids.insert(text.to_owned(), id);
        id
    }

    /// 加入一個讀音下的詞。同一詞同一讀音重複加入時，保留分數較高的一筆。
    pub fn add_phrase(
        &mut self,
        text: &str,
        syllables: &[Syllable],
        log_prob: f32,
        variant: Variant,
    ) {
        assert!(!syllables.is_empty() && syllables.len() <= usize::from(u8::MAX));
        let word = self.intern(text);
        let key = (syllables.iter().map(Syllable::to_code).collect(), word);
        let value = (log_prob, variant);
        self.entries
            .entry(key)
            .and_modify(|old| {
                if log_prob > old.0 {
                    *old = value;
                }
            })
            .or_insert(value);
    }

    /// 加入一組 bigram。重複時保留後加入的分數。
    pub fn add_bigram(&mut self, prev: &str, next: &str, log_prob: f32) {
        let key = (self.intern(prev), self.intern(next));
        self.bigrams.insert(key, log_prob);
    }

    pub fn build(self) -> Vec<u8> {
        let mut strings = Vec::new();
        let mut words = Vec::with_capacity(self.words.len() * WORD_LEN);
        for w in &self.words {
            words.extend_from_slice(&len_u32(strings.len()).to_le_bytes());
            words.extend_from_slice(&len_u32(w.len()).to_le_bytes());
            strings.extend_from_slice(w.as_bytes());
        }

        let mut sorted: Vec<_> = self.entries.into_iter().collect();
        sorted.sort_by(|a, b| a.0.cmp(&b.0));
        let mut syllables = Vec::new();
        let mut entries = Vec::with_capacity(sorted.len() * ENTRY_LEN);
        let mut syllable_count = 0usize;
        for ((codes, word), (log_prob, variant)) in &sorted {
            entries.extend_from_slice(&len_u32(syllable_count).to_le_bytes());
            entries.extend_from_slice(&word.0.to_le_bytes());
            entries.extend_from_slice(&log_prob.to_le_bytes());
            entries.push(codes.len() as u8);
            entries.push(variant.to_byte());
            entries.extend_from_slice(&[0, 0]);
            for c in codes {
                syllables.extend_from_slice(&c.to_le_bytes());
            }
            syllable_count += codes.len();
        }

        let mut bigram_list: Vec<_> = self.bigrams.into_iter().collect();
        bigram_list.sort_by_key(|&(key, _)| key);
        let mut bigrams = Vec::with_capacity(bigram_list.len() * BIGRAM_LEN);
        for ((prev, next), log_prob) in &bigram_list {
            bigrams.extend_from_slice(&prev.0.to_le_bytes());
            bigrams.extend_from_slice(&next.0.to_le_bytes());
            bigrams.extend_from_slice(&log_prob.to_le_bytes());
        }

        let sections = [&words, &strings, &entries, &syllables, &bigrams];
        let mut offsets = [0usize; 5];
        let mut at = HEADER_LEN;
        for (offset, section) in offsets.iter_mut().zip(sections) {
            *offset = at;
            at += section.len();
        }

        let mut out = Vec::with_capacity(at);
        out.extend_from_slice(MAGIC);
        let fields = [
            VERSION as usize,
            self.words.len(),
            sorted.len(),
            bigram_list.len(),
            syllable_count,
            strings.len(),
        ];
        for v in fields.into_iter().chain(offsets) {
            out.extend_from_slice(&len_u32(v).to_le_bytes());
        }
        out.resize(HEADER_LEN, 0);
        for section in sections {
            out.extend_from_slice(section);
        }
        out
    }
}

fn len_u32(n: usize) -> u32 {
    u32::try_from(n).expect("dictionary section exceeds 4 GiB")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn syl(s: &str) -> Vec<Syllable> {
        s.split_whitespace().map(|x| x.parse().unwrap()).collect()
    }

    fn sample() -> Vec<u8> {
        let mut b = DictBuilder::new();
        b.add_phrase("你好", &syl("ㄋㄧˇ ㄏㄠˇ"), -4.7, Variant::Primary);
        b.add_phrase("妳好", &syl("ㄋㄧˇ ㄏㄠˇ"), -6.1, Variant::Primary);
        b.add_phrase("你", &syl("ㄋㄧˇ"), -2.5, Variant::Primary);
        b.add_phrase("擬", &syl("ㄋㄧˇ"), -5.0, Variant::Primary);
        b.add_phrase("好", &syl("ㄏㄠˇ"), -2.4, Variant::Primary);
        b.add_phrase("好", &syl("ㄏㄠˋ"), -2.4, Variant::Secondary);
        b.add_phrase("一個", &syl("ㄧ ㄍㄜ˙"), -3.0, Variant::Primary);
        b.add_phrase("一個", &syl("ㄧˊ ㄍㄜ˙"), -3.0, Variant::Primary);
        b.add_bigram("你", "好", -0.3);
        b.build()
    }

    fn texts(phrases: &[Phrase<'_>]) -> Vec<String> {
        phrases.iter().map(|p| p.text.to_owned()).collect()
    }

    #[test]
    fn looks_up_phrases_by_syllables_best_first() {
        let bytes = sample();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        assert_eq!(texts(&dict.phrases(&syl("ㄋㄧˇ ㄏㄠˇ"))), ["你好", "妳好"]);
        assert_eq!(texts(&dict.phrases(&syl("ㄋㄧˇ"))), ["你", "擬"]);
    }

    #[test]
    fn unknown_syllables_give_no_phrases() {
        let bytes = sample();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        assert!(dict.phrases(&syl("ㄅㄚ")).is_empty());
        assert!(dict.phrases(&syl("ㄋㄧˇ ㄏㄠˇ ㄏㄠˇ")).is_empty());
        assert!(dict.phrases(&[]).is_empty());
    }

    #[test]
    fn every_reading_of_a_polyphone_is_found() {
        let bytes = sample();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let a = dict.phrases(&syl("ㄧ ㄍㄜ˙"));
        let b = dict.phrases(&syl("ㄧˊ ㄍㄜ˙"));
        assert_eq!(texts(&a), ["一個"]);
        assert_eq!(texts(&b), ["一個"]);
        assert_eq!(a[0].word, b[0].word, "readings share one word id");
        assert_eq!(dict.phrases(&syl("ㄏㄠˋ"))[0].variant, Variant::Secondary);
    }

    #[test]
    fn bigram_is_found_or_absent() {
        let bytes = sample();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let ni = dict.phrases(&syl("ㄋㄧˇ"))[0].word;
        let hao = dict.phrases(&syl("ㄏㄠˇ"))[0].word;
        assert_eq!(dict.bigram(ni, hao), Some(-0.3));
        assert_eq!(dict.bigram(hao, ni), None);
        assert_eq!(dict.word(ni), "你");
    }

    #[test]
    fn duplicate_reading_keeps_the_better_score() {
        let mut b = DictBuilder::new();
        b.add_phrase("好", &syl("ㄏㄠˇ"), -5.0, Variant::Primary);
        b.add_phrase("好", &syl("ㄏㄠˇ"), -2.0, Variant::Primary);
        let bytes = b.build();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let phrases = dict.phrases(&syl("ㄏㄠˇ"));
        assert_eq!(phrases.len(), 1);
        assert_eq!(phrases[0].log_prob, -2.0);
    }

    #[test]
    fn rejects_garbage() {
        assert_eq!(
            BaseDict::from_bytes(b"nope").unwrap_err(),
            DictError::BadMagic
        );
        let mut bytes = sample();
        bytes[8] = 9;
        assert_eq!(
            BaseDict::from_bytes(&bytes).unwrap_err(),
            DictError::UnsupportedVersion(9)
        );
        let bytes = sample();
        assert!(BaseDict::from_bytes(&bytes[..bytes.len() - 1]).is_err());
    }
}
