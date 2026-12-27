//! 組字狀態機（Seam A）：按鍵事件進、效果出。
//!
//! 每個按鍵事件都回傳完整的狀態快照，而不是增量差異，讓平台殼與測試都不必追蹤歷史。
//! 詞庫以 [`Dictionary`] 注入，這裡不碰任何平台 API 或 I/O。
//!
//! 目前涵蓋：組音節、整句重算、在游標處插入與刪除音節（左右、Home、End、Backspace、Delete）、
//! Esc、Enter 送出、超過上限時送出最前段、選字（方向鍵下開候選、數字鍵或 Enter 選定、
//! 翻頁、固定段落）、Tab 換整句，以及空組字區時把無關按鍵交還宿主。
//! 全形標點與符號表由後續 ticket 加上。
//!
//! 候選窗開著時按 ` 切到選取的詞的表情符號與顏文字（[`EmojiTable`]，D11）；打出快速片語的關鍵詞時，
//! 內容從第二個候選起列出（[`QuickPhrases`]）。選了之後那幾個音節換成那段文字，在組字區裡
//! 當成一個字：游標不會停在中間，刪除時整個刪掉。
//!
//! 中英模式由平台殼持有、隨按鍵帶進來；Caps Lock 開著等同英文模式。英文時組字區空著就把
//! 按鍵交還宿主，組字區有字時把字元原樣插在游標處，按 Enter 和中文一起送出。
//! Ctrl、Alt 組合鍵交還宿主，組字中也一樣；例外是組字中的 Ctrl+A（選取整個組字區）與
//! Ctrl+2–9（加入使用者詞）。
//!
//! 整個組字區選取著時，Backspace、Delete 全部刪掉，打字會取代它，左右鍵與 Esc 只取消選取。
//!
//! 游標以音節計，未完成的注音符號永遠在游標處。正在組注音時方向鍵不移動游標，
//! 免得組到一半的符號跟著跑到別的位置。
//!
//! 候選的範圍：游標在句中時是「從游標開始的詞」，游標在句尾時是「在句尾結束的詞」，
//! 剛打完字直接按方向鍵下就能改最後一個詞。長詞在前，同長度依分數排序。
//! 候選窗開著時，與選字無關的鍵會先關掉候選窗，再照一般方式處理。
//!
//! 漏調容錯（GLOSSARY）預設開著：沒按聲調鍵就打下一個音節、按 Enter、標點或方向鍵時，那個音節
//! 由解碼器依整句判斷；按空白鍵的音節也可能是漏打聲調，但要明顯比第一聲合理才會改。
//!
//! 鄰鍵容錯也預設開著，模糊音預設關著：打的讀音明顯不合理時，解碼器改用鄰鍵或容易混淆的音。
//! 改過的字，候選裡仍有照打的讀音。
//!
//! 中英混打（預設關著）把一串還沒按聲調的按鍵記下來，拼不成注音時當成英文原樣放進組字區；
//! 判斷的規則在 [`crate::english`]。
//!
//! 整句首選先由 n-gram 決定，再交給 [`Reranker`] 對照周邊文字重排。周邊文字由平台殼在開始
//! 組字之前設定，只活到這次組字結束（送出、清空、刪空或重置）。
//!
//! 最近一次送出的那一段連同當時打的音節留在記憶體，供重新轉換（[`Composer::reconvert`]）放回
//! 組字區；它不寫入任何檔案，跟著這個輸入情境一起消失。

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::Arc;

use crate::annotate::{Piece, annotate, is_han};
use crate::dates::{self, Date};
use crate::decoder::{
    Hypothesis, Lattice, MAX_WORD_SYLLABLES, Pin, Segment, Unit, Word, phrase_score,
};
use crate::dict::Dictionary;
use crate::emoji::EmojiTable;
use crate::english::{self, End, Judge, Reading};
use crate::glyphs::GlyphTable;
use crate::keyboard::{self, KeyResult, Splits, SyllableEditor};
use crate::learned::{Context, Learned, Observation};
use crate::lookup::Lookup;
use crate::numerals;
use crate::quick_phrases::QuickPhrases;
use crate::rerank::{self, NoopReranker, Reranker};
use crate::shortcuts::Shortcuts;
use crate::syllable::{Syllable, Tone};
use crate::symbols::SymbolTable;
use crate::tolerance::{FuzzySounds, Tolerance};
use crate::user_dict::{
    DictLayers, LayeredDict, NoopUserDict, REJECTION_PENALTY, UserDict, UserDictData,
};

/// 組字區最多容納的音節數；超過時自動送出最前面的一段。重新轉換剛送出的字時，可以再多一個標點。
pub const MAX_SYLLABLES: usize = 40;
/// 候選窗每頁的候選數，對應數字鍵 1–9、0（D4）。
pub const PAGE_SIZE: usize = 10;
/// Tab 最多在幾個整句之間輪替。
pub const MAX_ALTERNATIVES: usize = 10;
/// 按過「別再這樣選」的詞被單字拼回來時，試幾個同音詞來換掉它。
const REJECTED_REPLACEMENTS: usize = 3;
/// 組字區裡代表換行的符號。
const LINE_BREAK: &str = "↵";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Space,
    Enter,
    Backspace,
    Delete,
    Esc,
    Tab,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    /// 功能鍵 F1–F12：只拿來當快捷鍵，其他時候都交還宿主。
    F(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: Key,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub caps_lock: bool,
    /// 目前是英文模式。模式由平台殼持有（所有程式共用），隨每個按鍵帶進來。
    pub english: bool,
    /// 目前是全形英數模式。
    pub fullwidth: bool,
    /// 使用者選了半形標點：中文模式的 `？！：；（）` 改出半形。和 `fullwidth` 互不影響。
    pub halfwidth_punctuation: bool,
    /// 使用者關掉了漏調容錯（設定的「自動補聲調」）。組字中途改變時，下一次組字才生效。
    pub strict_tones: bool,
    /// 使用者關掉了鄰鍵容錯。生效時機同 `strict_tones`。
    pub strict_keys: bool,
    /// 使用者開著的模糊音。生效時機同 `strict_tones`。
    pub fuzzy: FuzzySounds,
    /// 使用者打開了中英混打：中文模式下自動判斷一串按鍵是不是英文。生效時機同 `strict_tones`。
    pub mixed_english: bool,
    /// 使用者選的快捷鍵。
    pub shortcuts: Shortcuts,
}

impl KeyEvent {
    /// 沒有任何修飾鍵、中文模式的按鍵。
    pub const fn plain(key: Key) -> Self {
        Self {
            key,
            shift: false,
            ctrl: false,
            alt: false,
            caps_lock: false,
            english: false,
            fullwidth: false,
            halfwidth_punctuation: false,
            strict_tones: false,
            strict_keys: false,
            fuzzy: FuzzySounds::NONE,
            mixed_english: false,
            shortcuts: Shortcuts::DEFAULT,
        }
    }

    /// 這個鍵要打英文：英文模式，或 Caps Lock 開著。
    pub(crate) fn latin(&self) -> bool {
        self.english || self.caps_lock
    }

    /// 英文時這個鍵打出的字元，大小寫照 Caps Lock 與 Shift、符號照美式鍵盤。
    fn typed(&self) -> Option<char> {
        match self.key {
            Key::Space => Some(' '),
            Key::Char(c) if c.is_ascii_alphabetic() => Some(if self.shift != self.caps_lock {
                c.to_ascii_uppercase()
            } else {
                c
            }),
            Key::Char(c) if self.shift => Some(us_shifted(c)),
            Key::Char(c) => Some(c),
            _ => None,
        }
    }
}

/// 美式鍵盤上按住 Shift 打出的符號。
fn us_shifted(c: char) -> char {
    const PAIRS: &[(char, char)] = &[
        ('1', '!'),
        ('2', '@'),
        ('3', '#'),
        ('4', '$'),
        ('5', '%'),
        ('6', '^'),
        ('7', '&'),
        ('8', '*'),
        ('9', '('),
        ('0', ')'),
        ('-', '_'),
        ('=', '+'),
        ('[', '{'),
        (']', '}'),
        ('\\', '|'),
        (';', ':'),
        ('\'', '"'),
        (',', '<'),
        ('.', '>'),
        ('/', '?'),
        ('`', '~'),
    ];
    PAIRS
        .iter()
        .find_map(|&(plain, shifted)| (plain == c).then_some(shifted))
        .unwrap_or(c)
}

impl From<Key> for KeyEvent {
    fn from(key: Key) -> Self {
        Self::plain(key)
    }
}

/// 組字區的一段（一個詞）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreeditSegment {
    /// 只有一行：換上的文字裡的換行顯示成 [`LINE_BREAK`]，送出時才是真的換行。
    pub text: String,
    /// 這段涵蓋的音節數；段與段之間就是斷詞邊界。
    pub syllables: usize,
    /// 使用者是否已固定這段的選字。
    pub pinned: bool,
}

/// 一個候選：選字時取代組字區中 `[start, start + syllables)` 的詞；符號表時 `syllables == 0`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub text: String,
    /// 次要說明文字：符號表分類層的代表符號，表情層給螢幕報讀的名稱，其餘為空。
    pub hint: String,
    pub start: usize,
    pub syllables: usize,
    /// 這個詞採用的讀音；沒有對應的詞（符號、英文、查不到的注音）時是空的。
    pub reading: Vec<Syllable>,
    /// 候選窗開著時按了「別再這樣選」；關掉候選窗之前都標著，再按一次復原。
    pub demoted: bool,
    /// 選了之後 `text` 取代的詞（表情層與快速片語）；一般候選是 `None`。
    pub replaces: Option<String>,
}

/// 候選窗的版面種類。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum CandidateLayout {
    /// 一般選字候選窗（依使用者偏好橫式或直式）。
    #[default]
    Words,
    /// 符號表分類層（直式清單，項目帶代表符號 `hint`）。
    SymbolCategories,
    /// 符號表符號層（每列 10 格，頂端顯示分類名稱）。
    SymbolGrid { title: String },
    /// 一個詞的表情符號與顏文字（每列 10 格，頂端顯示是哪個詞）。
    EmojiGrid { title: String },
}

/// 候選窗的完整狀態。目前頁由選取位置決定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateList {
    /// 全部候選，長詞在前。
    pub items: Vec<Candidate>,
    /// 選取的候選在 `items` 中的索引。
    pub selected: usize,
    pub page_size: usize,
    pub layout: CandidateLayout,
    /// 重新轉換一個字時，候選窗多的一列讀音（D13）；其他時候是 `None`。
    pub lookup: Option<Lookup>,
}

impl CandidateList {
    /// 目前頁（0 起算）。
    pub fn page(&self) -> usize {
        self.selected / self.page_size
    }

    pub fn page_count(&self) -> usize {
        self.items.len().div_ceil(self.page_size)
    }

    /// 目前頁的候選。
    pub fn page_items(&self) -> &[Candidate] {
        let start = self.page() * self.page_size;
        &self.items[start..(start + self.page_size).min(self.items.len())]
    }

    pub fn has_previous_page(&self) -> bool {
        self.page() > 0
    }

    pub fn has_next_page(&self) -> bool {
        self.page() + 1 < self.page_count()
    }
}

/// 組字區的完整快照。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Preedit {
    pub segments: Vec<PreeditSegment>,
    /// 游標位置，以音節計（0 = 最前面）。
    pub cursor: usize,
    /// 游標處尚未完成的注音符號，例如「ㄋㄧ」；中英混打時也可能是還沒打完的英文。
    pub pending: String,
    /// 使用者按 Ctrl+A 選取了整個組字區。
    pub selected: bool,
}

impl Preedit {
    pub fn is_empty(&self) -> bool {
        self.segments.is_empty() && self.pending.is_empty()
    }

    /// 組字區顯示的文字（不含未完成的注音符號）。
    pub fn text(&self) -> String {
        self.segments.iter().map(|s| s.text.as_str()).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// 重新轉換：把選取的（沒有選取時是游標前的）這段文字收回組字區。緊接著的
    /// [`Effect::Preedit`] 取代它。
    Reclaim(String),
    /// 組字區內容。
    Preedit(Preedit),
    /// 候選窗開著：每個被處理的按鍵都附上完整狀態。
    Candidates(CandidateList),
    /// 候選窗在這個按鍵關閉。
    HideCandidates,
    /// 用一句話告訴使用者剛才的按鍵做了什麼。
    Notice(Notice),
    /// 交給宿主插入的文字。
    Commit(String),
    /// 這個按鍵不歸輸入法處理，交還宿主。
    PassThrough,
}

/// 選取的文字為什麼不能重新轉換。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CannotReconvert {
    /// 沒有可以重新轉換的字。
    Nothing,
    /// 超過 [`MAX_SYLLABLES`] 個字。
    TooLong,
    /// 沒有中文字。
    NoChinese,
    /// 選取範圍跨行；組字區只有一行。
    MultipleLines,
}

/// 在候選窗按 Shift+Delete 的結果，附上是哪個詞。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// 別再這樣選，之後的組字也算數。
    Rejected(String),
    /// 別再這樣選，但前文太少，只有這次組字算數；見 [`crate::learned`]。
    RejectedHere(String),
    /// 復原了「別再這樣選」。
    Restored(String),
    /// 刪掉了使用者自己加的詞。
    Removed(String),
}

/// 在這次打開的候選窗裡壓低的詞，以及壓低時的前文（復原要用同一組）。
#[derive(Debug, Clone)]
struct Rejected {
    start: usize,
    text: String,
    /// 一起壓低的詞與讀音：`text` 本身，以及套用字形偏好後看起來一樣的詞。
    words: Vec<(Vec<Syllable>, String)>,
    contexts: Vec<Context>,
    /// 壓低之前使用者固定在這裡的詞；復原時要固定回去。
    pinned: Option<String>,
}

/// 候選窗目前打開的內容：一般選字、符號分類層、符號層。
#[derive(Debug)]
enum Picker {
    Words {
        list: CandidateList,
        rejected: Vec<Rejected>,
    },
    SymbolCategories {
        selected: usize,
    },
    SymbolItems {
        category: usize,
        selected: usize,
    },
    Emoji {
        list: CandidateList,
        /// 按 Esc 回去的一般候選。
        words: Box<Picker>,
    },
}

/// `segments` 中使用者教過的詞：(起始音節, 音節數, 文字)。看字，不看斷詞：教過「怡君」時，由「怡」
/// 「君」兩個單字拼出來的也算。在同樣的前文之後選過的詞也算，不看門檻：門檻管的是要不要加分去改掉
/// 首選，這裡首選本來就是那個詞。
fn taught_spans<D: Dictionary>(
    dict: &LayeredDict<'_, D>,
    segments: &[Segment],
) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    let (mut start, mut before) = (0, None::<&str>);
    for (i, s) in segments.iter().enumerate() {
        if dict.taught(before, s) || dict.chosen_after(before, &s.reading, &s.text) {
            out.push((start, s.syllables, s.text.clone()));
        }
        let (mut reading, mut text) = (s.reading.clone(), s.text.clone());
        for next in &segments[i + 1..] {
            reading.extend_from_slice(&next.reading);
            text.push_str(&next.text);
            if reading.len() > MAX_WORD_SYLLABLES || s.word.is_none() || next.word.is_none() {
                break;
            }
            if dict.taught_text(before, &reading, &text) {
                out.push((start, reading.len(), text.clone()));
            }
        }
        start += s.syllables;
        // 和學習時一樣：原樣字元與查不到的注音不當前文。
        before = s.word.map(|_| s.text.as_str());
    }
    out
}

/// `segments` 中模型不能拆成單字的主題詞庫詞：(起始音節, 音節數)。
fn pack_spans<D: Dictionary>(
    dict: &LayeredDict<'_, D>,
    segments: &[Segment],
) -> Vec<(usize, usize)> {
    let mut start = 0;
    let mut out = Vec::new();
    for s in segments {
        if dict.keeps_whole(s) {
            out.push((start, s.syllables));
        }
        start += s.syllables;
    }
    out
}

/// `segments` 是不是把其中一段原地拆成單字。換成別的詞，或斷在別的地方，都不算。
fn breaks_up(segments: &[Segment], spans: &[(usize, usize)]) -> bool {
    let mut starts = HashSet::new();
    let mut at = 0;
    for s in segments {
        if s.syllables == 1 {
            starts.insert(at);
        }
        at += s.syllables;
    }
    spans
        .iter()
        .any(|&(start, len)| (start..start + len).all(|i| starts.contains(&i)))
}

/// 同一個字在台灣少用與常用的寫法。只收意思完全相同的，不收兩種都常見的（「秘／祕」「台／臺」）。
const RARE_SPELLINGS: &[(char, char)] = &[
    ('荐', '薦'),
    ('証', '證'),
    ('賬', '帳'),
    ('歎', '嘆'),
    ('鎗', '槍'),
    ('閑', '閒'),
    ('脣', '唇'),
    ('晒', '曬'),
    ('彫', '雕'),
    ('絃', '弦'),
    ('裏', '裡'),
    ('羣', '群'),
    ('牀', '床'),
    ('竈', '灶'),
    ('糉', '粽'),
];

/// `text` 是不是把 `best` 裡的常用寫法換成少用寫法。
fn respells_rarely(text: &str, best: &str) -> bool {
    text.chars()
        .zip(best.chars())
        .any(|pair| RARE_SPELLINGS.contains(&pair))
}

/// 排候選時，最多替幾個不在網格裡的長詞重算整句。
const MAX_PINNED_TRIALS: usize = 10;

/// 單獨打一個詞時，首選的分數（log10）比別的詞高出這麼多，模型就不能改掉它。
const LONE_WORD_CLEAR_LEAD: f32 = 1.5;

/// 分數比這個低的詞，來源沒有可靠的次數（「亦然」「酒品」都在這裡），不代表真的少見。
const UNSURE_SCORE: f32 = -7.0;

/// `segments` 是不是全由單字拼成，而且拼出來的不是詞庫裡的詞。
fn spells_no_word<D: Dictionary>(dict: &LayeredDict<'_, D>, segments: &[Segment]) -> bool {
    if segments.iter().any(|s| s.syllables != 1) {
        return false;
    }
    let reading: Vec<Syllable> = segments.iter().flat_map(|s| s.reading.clone()).collect();
    let text = segments_text(segments);
    !dict.phrases(&reading).iter().any(|p| p.text == text)
}

/// `segments` 在每一段教過的詞的位置上，是不是同樣的字。斷詞可以不同。
fn keeps(segments: &[Segment], taught: &[(usize, usize, String)]) -> bool {
    // 每個音節對到的字；一個詞的字數和音節數不同時，整個詞算在它的第一個音節。
    let mut per_syllable: Vec<&str> = Vec::new();
    for s in segments {
        let chars: Vec<(usize, char)> = s.text.char_indices().collect();
        if chars.len() == s.syllables {
            per_syllable.extend(chars.iter().map(|&(i, c)| &s.text[i..i + c.len_utf8()]));
        } else {
            per_syllable.push(&s.text);
            per_syllable.extend(std::iter::repeat_n("", s.syllables.saturating_sub(1)));
        }
    }
    taught.iter().all(|(start, len, text)| {
        per_syllable
            .get(*start..start + len)
            .is_some_and(|span| span.concat() == *text)
    })
}

/// 最近一次送出的那一段：打的音節（網格）與當時的選字。
#[derive(Debug, Clone)]
struct Sent {
    lattice: Lattice,
    segments: Vec<Segment>,
    /// 每一段送出的文字；和 `segments` 的差別是換上的文字與字形偏好。
    outputs: Vec<String>,
    /// `outputs` 接起來。
    text: String,
    /// 送出時緊鄰在前面的字；沒有或宿主沒提供時是 `None`。用來分辨別處同樣的字。
    before: Option<char>,
}

impl Sent {
    /// 前面是 `earlier` 的同樣文字會不會就是送出的那一段。
    fn may_follow(&self, earlier: &str) -> bool {
        match self.before {
            Some(c) => earlier.ends_with(c),
            // 不知道送出時前面是什麼：單獨一個字太容易剛好相同，接在別的字後面就不當成同一個。
            None => self.lattice.len() > 1 || !earlier.ends_with(is_han),
        }
    }
}

/// 組字區裡是重新轉換放回來的字。
#[derive(Debug)]
struct Restored {
    sent: Sent,
    /// Esc 能不能放回原文；組字區溢出、送出了前面一段之後就不能。
    undoable: bool,
}

/// 整句裡使用者說過別再這樣選、卻又出現的一段文字；可能是一個詞，也可能由較短的詞拼成。
struct RejectedRun {
    start: usize,
    reading: Vec<Syllable>,
    text: String,
    /// 前面的文字；見 [`Context::Start`]。
    before: Option<String>,
    /// 網格已經替它扣過分（整個是一個詞，前一個詞也對得上）；還留著表示沒有合理的替代。
    penalized: bool,
    strength: f32,
}

/// 找出 `segments` 裡所有按過「別再這樣選」的文字。碰到固定段落的不算：那是使用者自己選的。
fn rejected_runs<D: Dictionary>(
    dict: &LayeredDict<'_, D>,
    lattice: &Lattice,
    segments: &[Segment],
) -> Vec<RejectedRun> {
    let mut runs = Vec::new();
    let (mut start, mut before) = (0, None::<String>);
    for (i, first) in segments.iter().enumerate() {
        let (mut text, mut reading) = (String::new(), Vec::new());
        for (n, s) in segments[i..].iter().enumerate() {
            if s.word.is_none() || reading.len() + s.syllables > MAX_WORD_SYLLABLES {
                break;
            }
            text.push_str(&s.text);
            reading.extend_from_slice(&s.reading);
            let strength = dict.rejection(before.as_deref(), &reading, &text);
            if strength > 0.0 && !lattice.has_pin(start, start + reading.len()) {
                runs.push(RejectedRun {
                    start,
                    reading: reading.clone(),
                    text: text.clone(),
                    before: before.clone(),
                    penalized: n == 0 && {
                        let prev = i.checked_sub(1).map(|p| &segments[p]);
                        let prev = prev.filter(|p| p.word.is_some());
                        dict.rejection(prev.map(|p| p.text.as_str()), &reading, &text) > 0.0
                    },
                    strength,
                });
            }
        }
        start += first.syllables;
        before = first.word.map(|_| before.unwrap_or_default() + &first.text);
    }
    runs
}

/// 中英混打時還沒確定是注音還是英文的一串按鍵。
#[derive(Debug, Default)]
struct Run {
    /// 照順序打的鍵，大寫是 Shift 加字母。空的表示沒有在判斷。
    keys: String,
    /// 第一個鍵按下時的游標。`english` 為假時，從這裡到游標的音節都是這串鍵打出來的。
    start: usize,
    /// 目前照英文顯示：這串鍵還沒放進網格，也不在 `editor` 裡。
    english: bool,
}

/// 一個輸入情境的組字狀態。
#[derive(Debug)]
pub struct Composer<D> {
    dict: D,
    symbols: Arc<SymbolTable>,
    emoji: Arc<EmojiTable>,
    quick_phrases: Arc<QuickPhrases>,
    /// 字形偏好。只在顯示與送出時套用：網格、選字、學習與重排用的都是詞庫裡的寫法。
    glyphs: Arc<GlyphTable>,
    /// 重新轉換數字時列出國字大寫等寫法。
    numerals: bool,
    /// 今天的日期；`None` 是「日期與民國年」關著。
    today: Option<Date>,
    /// 主題詞庫層，由下而上疊在基礎模型之上（ADR 0012）。
    packs: Vec<Arc<UserDictData>>,
    /// 使用者層，疊在所有主題詞庫之上（ADR 0006）。
    user_dict: Arc<dyn UserDict>,
    reranker: Arc<dyn Reranker>,
    /// 組字區之前已存在的文字；只在記憶體，組字結束就丟掉（GLOSSARY「周邊文字」）。
    surrounding: String,
    editor: SyllableEditor,
    /// 這次組字開著中英混打。
    mixed_english: bool,
    run: Run,
    lattice: Lattice,
    /// 目前顯示的整句，每次網格改變後重設為首選。
    segments: Vec<Segment>,
    /// Tab 輪替中記住的首選；`alternative` 為 0 時沒有意義。
    first_choice: Vec<Segment>,
    /// 游標位置，以音節計（0 = 最前面，`lattice.len()` = 最後面）。
    cursor: usize,
    /// 開著的候選窗（一般選字或符號表）。
    picker: Option<Picker>,
    /// 整個組字區選取著（Ctrl+A）；下一個處理的按鍵就會取消。
    all_selected: bool,
    /// Tab 輪替到第幾個整句（0 = 首選）；網格一改變就歸零。
    alternative: usize,
    /// 這次組字按過退格或 Delete：沒選過的字不算「未退格即送出」，不從它們學習。
    erased: bool,
    /// 最近一次送出的那一段；只在記憶體，清空組字區時保留。
    sent: Option<Sent>,
    /// 這次組字是重新轉換來的。
    restored: Option<Restored>,
    /// 這次組字裡按的「別再這樣選」；見 [`DictLayers::rejected`]。
    rejected: Arc<Learned>,
    /// 重新轉換一個字時列出它的讀音（設定的「讀音查詢」）。
    reading_lookup: bool,
}

impl<D: Dictionary> Composer<D> {
    pub fn new(dict: D) -> Self {
        Self::with_symbols(dict, Arc::new(SymbolTable::default()))
    }

    pub fn with_symbols(dict: D, symbols: Arc<SymbolTable>) -> Self {
        Self::with_resources(dict, symbols, Arc::new(NoopUserDict::default()))
    }

    pub fn with_resources(
        dict: D,
        symbols: Arc<SymbolTable>,
        user_dict: Arc<dyn UserDict>,
    ) -> Self {
        Self {
            dict,
            symbols,
            emoji: Arc::default(),
            quick_phrases: Arc::default(),
            glyphs: Arc::default(),
            numerals: false,
            today: None,
            packs: Vec::new(),
            user_dict,
            reranker: Arc::new(NoopReranker),
            surrounding: String::new(),
            editor: SyllableEditor::new().with_omitted_tones(true),
            mixed_english: false,
            run: Run::default(),
            lattice: Lattice::new().with_tolerance(Tolerance::default()),
            segments: Vec::new(),
            first_choice: Vec::new(),
            cursor: 0,
            picker: None,
            all_selected: false,
            alternative: 0,
            erased: false,
            sent: None,
            restored: None,
            rejected: Arc::default(),
            reading_lookup: true,
        }
    }

    pub fn with_user_dict(mut self, user_dict: Arc<dyn UserDict>) -> Self {
        self.user_dict = user_dict;
        self
    }

    pub fn with_reranker(mut self, reranker: Arc<dyn Reranker>) -> Self {
        self.reranker = reranker;
        self
    }

    /// 換掉重排器。組字區有字時不該呼叫：同一句會前後用不同的模型選字。
    pub fn set_reranker(&mut self, reranker: Arc<dyn Reranker>) {
        debug_assert!(self.is_empty());
        self.reranker = reranker;
    }

    /// 設定游標前已存在的文字，供重排使用。平台殼在開始組字的那個按鍵之前呼叫；
    /// 宿主不提供時給空字串或不呼叫。組字結束就清掉，下一次組字要重新設定。
    pub fn set_surrounding_text(&mut self, text: &str) {
        self.surrounding = rerank::nearest(text).to_owned();
    }

    /// 在目前最上面的主題詞庫之上再掛一層主題詞庫；使用者層永遠在所有主題詞庫之上。
    pub fn with_phrase_pack(mut self, pack: Arc<UserDictData>) -> Self {
        self.packs.push(pack);
        self
    }

    /// 換掉所有主題詞庫，由下而上。組字區有字時不該呼叫：已組好的字不會跟著重算。
    pub fn set_phrase_packs(&mut self, packs: Vec<Arc<UserDictData>>) {
        debug_assert!(self.is_empty());
        self.packs = packs;
    }

    /// 換掉基礎詞庫與符號表。組字區有字時不該呼叫。
    pub fn set_base(&mut self, dict: D, symbols: Arc<SymbolTable>) {
        debug_assert!(self.is_empty());
        self.dict = dict;
        self.symbols = symbols;
        // 送出的那一段記著舊詞庫的詞編號，不能再拿來重新轉換。
        self.sent = None;
    }

    /// 換掉表情資料；空的就是關閉。隨時可以換，下一次按 ` 起生效。
    pub fn set_emoji(&mut self, emoji: Arc<EmojiTable>) {
        self.emoji = emoji;
    }

    /// 換掉快速片語；空的就是關閉。隨時可以換，下一次打開候選窗起生效。
    pub fn set_quick_phrases(&mut self, phrases: Arc<QuickPhrases>) {
        self.quick_phrases = phrases;
    }

    /// 換掉字形偏好；空的（預設）就是照詞庫的寫法。組字區有字時不該呼叫：畫面上的字會跟著變。
    pub fn set_glyphs(&mut self, glyphs: Arc<GlyphTable>) {
        debug_assert!(self.is_empty());
        self.glyphs = glyphs;
    }

    /// 詞 `text` 套用字形偏好後的寫法。使用者自己加的詞照他寫的。
    fn written(&self, text: &str, reading: &[Syllable]) -> String {
        let written = self.glyphs.apply(text, reading);
        if written != text && self.user_dict.snapshot().contains_added(reading, text) {
            return text.to_owned();
        }
        written
    }

    /// 一段顯示與送出的文字。
    fn shown(&self, segment: &Segment) -> String {
        // 原樣字元與查不到的注音不是詞；換上的文字照使用者設定的。
        if segment.replacement.is_some() || segment.word.is_none() {
            segment.output().to_owned()
        } else {
            self.written(&segment.text, &segment.reading)
        }
    }

    /// 目前的整句，詞庫裡的寫法換成畫面上的；換上的文字（表情、快速片語）仍是原本的詞。
    fn spelled_segments(&self) -> Vec<Segment> {
        let mut segments = self.segments.clone();
        for s in &mut segments {
            if s.word.is_some() {
                s.text = self.written(&s.text, &s.reading);
            }
        }
        segments
    }

    fn shown_text(&self, segments: &[Segment]) -> String {
        segments.iter().map(|s| self.shown(s)).collect()
    }

    /// 一般候選顯示的文字。
    fn shown_candidate(&self, c: &Candidate) -> String {
        if c.replaces.is_some() || c.reading.is_empty() {
            c.text.clone()
        } else {
            self.written(&c.text, &c.reading)
        }
    }

    /// 重新轉換數字時，要不要列出國字大寫等其他寫法；預設不要。下一次重新轉換起生效。
    pub fn set_numerals(&mut self, on: bool) {
        self.numerals = on;
    }

    /// 告訴它今天是哪一天：「今天」的候選裡有日期，西元年與民國年可以互換。`None`（預設）是都不要。
    /// 隨時可以換，下一次打開候選窗起生效。
    pub fn set_today(&mut self, today: Option<Date>) {
        self.today = today;
    }

    /// 這一刻要疊在基礎模型上的各層（主題詞庫與使用者層快照），供 [`LayeredDict::stacked`] 使用。
    fn layers(&self) -> DictLayers {
        DictLayers {
            packs: self.packs.clone(),
            user: self.user_dict.snapshot(),
            learned: self.user_dict.learned(),
            rejected: Arc::clone(&self.rejected),
        }
    }

    /// 重新轉換一個字時，候選窗要不要列出它的所有讀音；預設要。下一次重新轉換起生效。
    pub fn set_reading_lookup(&mut self, on: bool) {
        self.reading_lookup = on;
    }

    pub fn dictionary(&self) -> &D {
        &self.dict
    }

    /// 組字區與正在組的音節都是空的。
    pub fn is_empty(&self) -> bool {
        self.lattice.is_empty() && self.editor.pending().is_empty() && !self.run.english
    }

    /// 丟掉組字區，不送出任何文字（例如焦點離開、宿主結束組字）。
    pub fn reset(&mut self) {
        self.clear();
    }

    /// 重新轉換：把最近一次送出的那一段放回組字區。`before` 是游標前的文字，結尾必須就是那一段；
    /// 游標移走了、文字改過了、沒有送出過，或正在組字時回傳空的，什麼都不變。
    ///
    /// 文字原封不動，每個詞都固定住；只有一個詞時直接打開候選窗，原本的字排第一個。
    /// Enter 送出改好的字，Esc 放回原文。
    pub fn reconvert(&mut self, before: &str) -> Vec<Effect> {
        if !self.is_empty() || self.picker.is_some() {
            return Vec::new();
        }
        let Some(sent) = self.sent.clone() else {
            return Vec::new();
        };
        let Some(earlier) = before.strip_suffix(sent.text.as_str()) else {
            return Vec::new();
        };
        let mut start = 0;
        let mut words = Vec::new();
        for s in &sent.segments {
            if s.replacement.is_some() || sent.lattice.literal(start).is_none() {
                words.push(Pin {
                    start,
                    syllables: s.syllables,
                    text: s.text.clone(),
                    replacement: s.replacement.clone(),
                });
            }
            start += s.syllables;
        }
        if words.is_empty() {
            return Vec::new();
        }
        let dict = LayeredDict::stacked(&self.dict, self.layers());
        let mut lattice = sent.lattice.clone();
        lattice.repin(&dict, words);
        self.keep_written(&mut lattice, &sent.text);
        self.restore(lattice, &sent.text, earlier)
    }

    /// 重新轉換選取的文字，可以是別人寫的或貼上的；`before` 與 `after` 是它前後的文字。
    /// 放回來之後和 [`reconvert`](Self::reconvert) 一樣。不能轉時回傳原因，什麼都不變。
    ///
    /// 選取的是最近一次送出的那一段（或其中一部分）時用當時打的音節，否則依上下文標音。
    pub fn reconvert_selection(
        &mut self,
        before: &str,
        selected: &str,
        after: &str,
    ) -> Result<Vec<Effect>, CannotReconvert> {
        if !self.is_empty() || self.picker.is_some() || selected.is_empty() {
            return Err(CannotReconvert::Nothing);
        }
        let number_or_date = !self.other_forms(selected.trim()).is_empty();
        if !number_or_date && !selected.contains(is_han) {
            return Err(CannotReconvert::NoChinese);
        }
        if selected.chars().count() > MAX_SYLLABLES {
            return Err(CannotReconvert::TooLong);
        }
        if selected.contains(is_line_break) {
            return Err(CannotReconvert::MultipleLines);
        }
        if selected.contains(|c: char| c.is_control() || matches!(c, '\u{fffc}' | '\u{fffd}')) {
            // 圖片之類的物件不是文字，放回來就不見了。
            return Err(CannotReconvert::Nothing);
        }
        let lattice = if number_or_date {
            self.whole_lattice(selected)
        } else {
            self.typed_lattice(before, selected, after)
                .unwrap_or_else(|| self.annotated_lattice(before, selected, after))
        };
        if lattice.pins().is_empty() {
            return Err(CannotReconvert::Nothing);
        }
        let effects = self.restore(lattice, selected, before);
        if effects.is_empty() {
            return Err(CannotReconvert::Nothing);
        }
        Ok(effects)
    }

    /// 數字或日期 `text` 的其他寫法；不是，或功能關著時是空的。
    fn other_forms(&self, text: &str) -> Vec<String> {
        let mut forms = Vec::new();
        if self.today.is_some() {
            forms = dates::forms(text);
        }
        if self.numerals && forms.is_empty() {
            forms = numerals::forms(text);
        }
        forms
    }

    /// 選取的整個是一個數字或日期：不標音，前後的空白以外固定成一段，換上的文字就是原樣。
    fn whole_lattice(&self, selected: &str) -> Lattice {
        let text = selected.trim();
        let pin = Pin {
            start: selected.chars().take_while(|c| c.is_whitespace()).count(),
            syllables: text.chars().count(),
            text: text.to_owned(),
            replacement: Some(text.to_owned()),
        };
        let units = selected.chars().map(Unit::Literal).collect();
        let dict = LayeredDict::stacked(&self.dict, self.layers());
        Lattice::from_units(&dict, units, vec![pin], self.lattice.tolerance())
    }

    /// 選取的文字全在最近一次送出的那一段裡時，用當時打的音節組成的網格。
    fn typed_lattice(&self, before: &str, selected: &str, after: &str) -> Option<Lattice> {
        let sent = self.sent.as_ref()?;
        let around = [before, selected, after].concat();
        let (from, to) = (before.len(), before.len() + selected.len());
        let (at, _) = around.char_indices().find(|&(at, _)| {
            at <= from
                && to <= at + sent.text.len()
                && around[at..].starts_with(&sent.text)
                && sent.may_follow(&around[..at])
        })?;
        let (from, to) = (from - at, to - at);
        let typed = sent.lattice.units();
        let (mut units, mut pins) = (Vec::new(), Vec::new());
        let mut pin = |typed: &[Unit], text: &str, replacement: Option<&String>| {
            if replacement.is_some() || !matches!(typed, [Unit::Literal(_)]) {
                pins.push(Pin {
                    start: units.len(),
                    syllables: typed.len(),
                    text: text.to_owned(),
                    replacement: replacement.cloned(),
                });
            }
            units.extend_from_slice(typed);
        };
        let (mut byte, mut unit) = (0, 0);
        for (s, output) in sent.segments.iter().zip(&sent.outputs) {
            let typed = &typed[unit..unit + s.syllables];
            let (start, end) = (byte, byte + output.len());
            (byte, unit) = (end, unit + s.syllables);
            if end <= from || start >= to {
                continue;
            }
            if from <= start && end <= to {
                pin(typed, &s.text, s.replacement.as_ref());
                continue;
            }
            // 只選了詞的一部分：拆成單字，一字一音節才知道哪個字是哪個音節。
            if s.replacement.is_some() || s.text.chars().count() != s.syllables {
                return None;
            }
            // 字形偏好一個字換一個字，但位元組數可能不同：位置照送出的算。
            for (((i, _), c), typed) in output.char_indices().zip(s.text.chars()).zip(typed) {
                if (from..to).contains(&(start + i)) {
                    pin(&[*typed], c.encode_utf8(&mut [0; 4]), None);
                }
            }
        }
        let dict = LayeredDict::stacked(&self.dict, self.layers());
        let mut lattice = Lattice::from_units(&dict, units, pins, sent.lattice.tolerance());
        self.keep_written(&mut lattice, selected);
        // 單字不一定能照詞裡的讀音打出來，詞庫也可能在送出之後改過。
        (self.shown_text(&lattice.best()) == selected).then_some(lattice)
    }

    /// 依上下文替選取的文字標音（[`annotate`]）組成的網格。
    fn annotated_lattice(&self, before: &str, selected: &str, after: &str) -> Lattice {
        let dict = LayeredDict::stacked(&self.dict, self.layers());
        let (mut units, mut pins) = (Vec::new(), Vec::new());
        for piece in annotate(&dict, before, selected, after) {
            match piece {
                Piece::Word { text, reading } => {
                    pins.push(Pin {
                        start: units.len(),
                        syllables: reading.len(),
                        text,
                        replacement: None,
                    });
                    units.extend(reading.into_iter().map(Unit::Syllable));
                }
                Piece::Literal(c) => units.push(Unit::Literal(c)),
            }
        }
        let mut lattice = Lattice::from_units(&dict, units, pins, self.lattice.tolerance());
        self.keep_written(&mut lattice, selected);
        lattice
    }

    /// 重新轉換的字一個都不能變：`text` 裡和字形偏好不同的詞，固定成 `text` 的寫法。
    fn keep_written(&self, lattice: &mut Lattice, text: &str) {
        let dict = LayeredDict::stacked(&self.dict, self.layers());
        let (mut rest, mut start) = (text, 0);
        for s in lattice.best() {
            let shown = self.shown(&s);
            // 字形偏好一個字換一個字，所以原本的寫法也是這麼多個字。
            let end = rest.char_indices().nth(shown.chars().count());
            let (original, after) = rest.split_at(end.map_or(rest.len(), |(i, _)| i));
            if original != shown && s.word.is_some() && s.replacement.is_none() {
                let pin = Pin {
                    start,
                    syllables: s.syllables,
                    text: s.text,
                    replacement: Some(original.to_owned()),
                };
                if lattice.pins().iter().any(|p| same_word(p, &pin)) {
                    lattice.replace(&dict, pin);
                }
            }
            rest = after;
            start += s.syllables;
        }
    }

    /// 把每個詞都固定好的 `lattice` 放進組字區，取代宿主裡的 `text`；`earlier` 是它前面的文字。
    /// 拼不出 `text` 時回傳空的，什麼都不變。
    fn restore(&mut self, lattice: Lattice, text: &str, earlier: &str) -> Vec<Effect> {
        let words = lattice.pins().to_vec();
        let only = (words.len() == 1).then(|| words[0].clone());
        self.lattice = lattice;
        self.set_surrounding_text(earlier);
        self.refresh();
        let outputs: Vec<String> = self.segments.iter().map(|s| self.shown(s)).collect();
        if outputs.concat() != text {
            // 詞庫在送出之後改過，拼不回原來的字：不動使用者的文字。
            self.clear();
            return Vec::new();
        }
        let sent = Sent {
            lattice: self.lattice.clone(),
            segments: self.segments.clone(),
            outputs,
            text: text.to_owned(),
            before: self.surrounding.chars().next_back(),
        };
        self.editor = SyllableEditor::new().with_omitted_tones(self.lattice.tolerance().tones);
        self.cursor = self.lattice.len();
        self.reranker.prepare(&self.surrounding);
        if let Some(word) = only {
            if word.start + word.syllables < self.cursor {
                // 後面還有標點：游標放在詞的前面，候選才是這個詞。
                self.cursor = word.start;
            }
            let mut items = self.ranked_items();
            let shown = self.written(
                &word.text,
                &self.shown_reading()[word.start..word.start + word.syllables],
            );
            let original = items.iter().position(|c| {
                (c.start, c.syllables) == (word.start, word.syllables)
                    && self.shown_candidate(c) == shown
            });
            if let Some(at) = original {
                items[..=at].rotate_right(1);
            }
            self.offer_replacements(&mut items);
            let forms = self.form_items();
            if !forms.is_empty() {
                items = forms;
            } else if let Some(text) = word.replacement {
                // 畫面上的是換上的文字：它才是原本的，要能再換回字。
                items.retain(|c| c.replaces.is_none() || c.text != text);
                items.insert(
                    0,
                    Candidate {
                        text,
                        hint: String::new(),
                        start: word.start,
                        syllables: word.syllables,
                        reading: Vec::new(),
                        demoted: false,
                        replaces: Some(word.text),
                    },
                );
            }
            self.picker = words_picker(items, 0, Vec::new());
            let mut chars = text.chars();
            let lookup = match (chars.next(), chars.next()) {
                (Some(c), None) if self.reading_lookup && is_han(c) => {
                    Some(Lookup::new(&self.dict, c, self.shown_reading()[word.start]))
                }
                _ => None,
            };
            if let Some(Picker::Words { list, .. }) = &mut self.picker {
                list.lookup = lookup;
            }
        }
        let mut effects = vec![Effect::Reclaim(sent.text.clone())];
        self.restored = Some(Restored {
            sent,
            undoable: true,
        });
        effects.extend(self.snapshot());
        effects
    }

    /// 記住剛要送出的這一段，`tail` 是跟著送出的標點。組字區空著時單獨打的標點接在上一段後面。
    fn remember(&mut self, tail: Option<char>) {
        let mut sent = if self.segments.is_empty() {
            let Some(sent) = self.sent.take() else { return };
            sent
        } else {
            let outputs: Vec<String> = self.segments.iter().map(|s| self.shown(s)).collect();
            Sent {
                lattice: self.lattice.clone(),
                segments: self.segments.clone(),
                text: outputs.concat(),
                outputs,
                before: self.surrounding.chars().next_back(),
            }
        };
        if let Some(c) = tail {
            let dict = LayeredDict::stacked(&self.dict, self.layers());
            let end = sent.lattice.len();
            sent.lattice.insert_literal(&dict, end, c);
            sent.segments.push(Segment {
                text: c.to_string(),
                word: None,
                syllables: 1,
                reading: vec![Syllable::default()],
                replacement: None,
            });
            sent.outputs.push(c.to_string());
            sent.text.push(c);
        }
        // 整整一個組字區再加一個標點仍然放得回來。
        self.sent = (sent.lattice.len() <= MAX_SYLLABLES + 1).then_some(sent);
    }

    /// 這個按鍵會不會被輸入法處理（不會交還宿主）。不改變任何狀態。
    ///
    /// 平台殼要先回答宿主「這個鍵你要不要」（例如 TSF 的 OnTestKeyDown），才真的送出按鍵；
    /// 答案必須和之後 [`key`](Self::key) 是否回傳 [`Effect::PassThrough`] 一致。
    pub fn accepts(&self, event: impl Into<KeyEvent>) -> bool {
        let event = event.into();
        if is_select_all(event) {
            return !self.is_empty();
        }
        if let Some(n) = event.add_phrase_length() {
            return self.editor.can_finish()
                || self.run.english
                || self.add_phrase_target(n).is_some();
        }
        if event.is_symbols() {
            return !self.is_empty() || self.picker.is_some() || !self.symbols.is_empty();
        }
        if event.is_reject() && self.choosing_words() {
            return true;
        }
        if event.ctrl || event.alt || matches!(event.key, Key::F(_)) {
            return false;
        }
        if !self.is_empty() || self.picker.is_some() {
            return true;
        }
        if event.latin() {
            return event.fullwidth && event.typed().is_some();
        }
        if event.shift {
            return match event.key {
                Key::Char(c) if c.is_ascii_alphabetic() || fullwidth_punctuation(c).is_some() => {
                    true
                }
                Key::Char(_) => false,
                Key::Space => self.editor.clone().key(' ') != KeyResult::Ignored,
                _ => false,
            };
        }
        match event.key {
            Key::Char(c) => self.editor.clone().key(c) != KeyResult::Ignored,
            Key::Space => self.editor.clone().key(' ') != KeyResult::Ignored,
            _ => false,
        }
    }

    /// 處理一個按鍵事件。
    pub fn key(&mut self, event: impl Into<KeyEvent>) -> Vec<Effect> {
        let event = event.into();
        if is_select_all(event) && !self.is_empty() {
            return self.select_all();
        }
        // 交還宿主的快捷鍵（例如 Ctrl+C）不影響選取。
        if !self.all_selected || !self.accepts(event) {
            return self.press(event);
        }
        self.all_selected = false;
        self.key_on_selection(event)
    }

    /// 選取整個組字區。候選窗開著就關掉；正在組的注音也算在內，內容不變。
    fn select_all(&mut self) -> Vec<Effect> {
        let was_open = self.picker.take().is_some();
        self.all_selected = true;
        let mut effects = self.snapshot();
        if was_open {
            effects.push(Effect::HideCandidates);
        }
        effects
    }

    /// 整個組字區選取著時的按鍵；選取已經取消。
    fn key_on_selection(&mut self, event: KeyEvent) -> Vec<Effect> {
        if event.is_symbols() {
            return self.replace_all(event);
        }
        match event.key {
            Key::Esc => self.snapshot(),
            Key::Backspace | Key::Delete => {
                self.clear();
                self.snapshot()
            }
            Key::Left | Key::Right | Key::Home | Key::End => {
                let mut effects = self.finish_pending();
                // 還不成音節的注音符號永遠在游標處，不移動游標。
                if self.editor.pending().is_empty() {
                    self.cursor = match event.key {
                        Key::Left | Key::Home => 0,
                        _ => self.lattice.len(),
                    };
                }
                effects.extend(self.snapshot());
                effects
            }
            Key::Char(_) | Key::Space if !event.ctrl && !event.alt => self.replace_all(event),
            _ => self.press(event),
        }
    }

    /// 用這個鍵打的字取代整個組字區。
    fn replace_all(&mut self, event: KeyEvent) -> Vec<Effect> {
        // 前面的文字沒有變，新的組字仍然要對照它。
        let surrounding = std::mem::take(&mut self.surrounding);
        self.clear();
        self.surrounding = surrounding;
        let mut effects = self.press(event);
        self.end_if_empty();
        if effects == [Effect::PassThrough] {
            // 已經向宿主要了這個鍵，不能再交還：直接送出它打的字。
            effects = event
                .typed()
                .map(|c| Effect::Commit(c.into()))
                .into_iter()
                .collect();
            effects.extend(self.snapshot());
        }
        effects
    }

    fn press(&mut self, event: KeyEvent) -> Vec<Effect> {
        let was_open = self.picker.is_some();
        let was_empty = self.is_empty();
        if was_empty {
            self.set_tolerance(Tolerance {
                tones: !event.strict_tones,
                keys: !event.strict_keys,
                fuzzy: event.fuzzy,
            });
            self.mixed_english = event.mixed_english;
        }
        let mut effects = self.handle(event);
        if was_empty && !self.is_empty() {
            self.reranker.prepare(&self.surrounding);
        }
        if was_open && self.picker.is_none() && effects != [Effect::PassThrough] {
            effects.push(Effect::HideCandidates);
        }
        effects
    }

    /// 設定開哪些容錯；只在組字區空著時呼叫。
    fn set_tolerance(&mut self, tolerance: Tolerance) {
        self.editor = SyllableEditor::new().with_omitted_tones(tolerance.tones);
        self.lattice = Lattice::new().with_tolerance(tolerance);
    }

    /// 切換了中英模式（單按 Shift、點工作列指示器、Caps Lock）：關掉候選窗，清掉還不成音節的
    /// 注音符號，保留組字區文字；只差聲調的音節當作漏打聲調，也留在組字區。沒有東西要重畫時回傳空的。
    pub fn mode_changed(&mut self) -> Vec<Effect> {
        let had_pending = !self.editor.pending().is_empty() || self.run.english;
        let mut effects = self.finish_pending();
        self.editor.clear();
        self.all_selected &= !self.is_empty();
        let hid_candidates = self.picker.take().is_some();
        if !had_pending && !hid_candidates {
            return Vec::new();
        }
        effects.extend(self.snapshot());
        if hid_candidates {
            effects.push(Effect::HideCandidates);
        }
        effects
    }

    fn handle(&mut self, event: KeyEvent) -> Vec<Effect> {
        if let Some(n) = event.add_phrase_length() {
            // 最後一個音節只差聲調時先放進組字區；那時音節不夠也吞下，不讓宿主當成快捷鍵。
            let finished = self.editor.can_finish() || self.run.english;
            let mut effects = self.finish_pending();
            effects.extend(match self.add_phrase_target(n) {
                Some((syllables, text)) => self.add_user_phrase(&syllables, &text),
                None if finished => self.snapshot(),
                None => vec![Effect::PassThrough],
            });
            return effects;
        }
        let empty = self.is_empty() && self.picker.is_none();
        if event.is_symbols() {
            return self.open_symbols(empty);
        }
        if event.is_reject()
            && let Some(Picker::Words { list, .. }) = &self.picker
        {
            let selected = list.selected;
            let notice = self.reject_candidate(selected);
            let mut effects = self.snapshot();
            effects.extend(notice.map(Effect::Notice));
            return effects;
        }
        // 其餘 Ctrl、Alt 組合鍵與功能鍵是宿主的快捷鍵，組字中也照常交給宿主。
        if event.ctrl || event.alt || matches!(event.key, Key::F(_)) {
            return vec![Effect::PassThrough];
        }
        let mixed = self.mixed_english && !event.fullwidth;
        if event.latin() {
            if let Some(c) = event.typed() {
                let c = if event.fullwidth { to_fullwidth(c) } else { c };
                if self.is_empty() {
                    self.picker = None;
                    if event.fullwidth {
                        return self.commit_with(c);
                    }
                    return if empty {
                        vec![Effect::PassThrough]
                    } else {
                        self.snapshot()
                    };
                }
                return self.insert_literal(c);
            }
        } else if event.shift {
            if let Key::Char(c) = event.key {
                if c.is_ascii_alphabetic() {
                    if mixed {
                        return self.latin_key(c.to_ascii_uppercase());
                    }
                    let c = c.to_ascii_lowercase();
                    let c = if event.fullwidth { to_fullwidth(c) } else { c };
                    return self.insert_literal(c);
                }
                // `user@`、`foo_`、`C++`：中文標點裡沒有的符號接在英文後面。破折號不會緊接英文詞。
                let latin_symbol = fullwidth_punctuation(c).is_none() && self.after_english_space();
                let in_word = self.run.english && (c == '-' || fullwidth_punctuation(c).is_none());
                if mixed && (in_word || latin_symbol) {
                    return self.latin_key(us_shifted(c));
                }
                if let Some(punct) = fullwidth_punctuation(c) {
                    let punct = if event.halfwidth_punctuation {
                        to_halfwidth_punctuation(punct)
                    } else {
                        punct
                    };
                    let mut effects = self.finish_pending();
                    effects.extend(self.commit_with(punct));
                    return effects;
                }
                return self.ignore(empty);
            }
        }
        if self.picker.is_some() {
            if let Some(effects) = self.selection_key(event.key) {
                return effects;
            }
            // 與選字或符號表無關的鍵：關掉候選窗，再照一般方式處理。
            self.picker = None;
        }
        match event.key {
            // 沒有注音可以補第一聲，空白鍵就是空格。
            Key::Space if !empty && self.space_is_literal(mixed) => {
                self.insert_literal(if event.fullwidth { '\u{3000}' } else { ' ' })
            }
            Key::Char(c) if mixed => self.mixed_key(c, empty),
            Key::Space if mixed => self.mixed_key(' ', empty),
            Key::Char(c) => self.settle_then_zhuyin_key(c, empty),
            Key::Space => self.settle_then_zhuyin_key(' ', empty),
            // 功能鍵前面已經交還宿主。
            Key::F(_) => self.ignore(empty),
            _ if empty => vec![Effect::PassThrough],
            Key::Enter | Key::Left | Key::Right | Key::Home | Key::End | Key::Down | Key::Tab => {
                // 這些鍵都不會再補聲調：正在組的音節完整的話，先當作漏打聲調放進組字區。
                let mut effects = self.finish_pending();
                effects.extend(self.leave_syllable(event.key));
                effects
            }
            Key::Backspace => {
                self.erased = true;
                if let Some(effects) = self.backspace_in_run() {
                    return effects;
                }
                // 先刪未完成的注音符號，沒有時刪游標前的音節。
                if !self.editor.backspace() && self.cursor > 0 {
                    let end = self.cursor;
                    self.cursor = self.step_left();
                    self.erase(self.cursor, end);
                }
                // 被蓋掉的符號不在畫面上，不能留在記錄裡。
                if self.editor.pending().is_empty() && self.cursor <= self.run.start {
                    self.run = Run::default();
                }
                self.end_if_empty();
                self.snapshot()
            }
            Key::Delete => {
                self.erased = true;
                self.erase(self.cursor, self.step_right());
                self.end_if_empty();
                self.snapshot()
            }
            Key::Esc => {
                // 重新轉換到一半不改了：放回原文，之後還可以再轉一次。
                let original = self.restored.take().filter(|r| r.undoable);
                self.clear();
                let mut effects = Vec::new();
                if let Some(Restored { sent, .. }) = original {
                    effects.push(Effect::Commit(sent.text));
                }
                effects.extend(self.snapshot());
                effects
            }
            _ => self.snapshot(),
        }
    }

    /// 組字區有字、候選窗關著時的 Enter、方向鍵與 Tab。
    fn leave_syllable(&mut self, key: Key) -> Vec<Effect> {
        if key == Key::Enter {
            return self.commit_all();
        }
        // 還不成音節的注音符號永遠在游標處，組到一半時這些鍵沒有作用。
        if self.editor.pending().is_empty() {
            match key {
                Key::Left => self.cursor = self.step_left(),
                Key::Right => self.cursor = self.step_right(),
                Key::Home => self.cursor = 0,
                Key::End => self.cursor = self.lattice.len(),
                Key::Down => self.open_candidates(),
                Key::Tab => self.next_alternative(),
                _ => {}
            }
        }
        self.snapshot()
    }

    /// 游標往左一步的位置；換上的文字一次跨過。
    fn step_left(&self) -> usize {
        match self
            .lattice
            .replaced(|p| p.start + p.syllables == self.cursor)
        {
            Some(p) => p.start,
            None => self.cursor.saturating_sub(1),
        }
    }

    /// 游標往右一步的位置；換上的文字一次跨過。
    fn step_right(&self) -> usize {
        match self.lattice.replaced(|p| p.start == self.cursor) {
            Some(p) => p.start + p.syllables,
            None => (self.cursor + 1).min(self.lattice.len()),
        }
    }

    /// 刪掉 `[start, end)` 這幾格並重算整句。
    fn erase(&mut self, start: usize, end: usize) {
        if start == end {
            return;
        }
        let dict = LayeredDict::stacked(&self.dict, self.layers());
        for _ in start..end {
            self.lattice.remove(&dict, start);
        }
        self.refresh();
    }

    /// 開著的是一般候選。
    fn choosing_words(&self) -> bool {
        matches!(self.picker, Some(Picker::Words { .. }))
    }

    /// 符號表與表情的快捷鍵：候選窗開著時先找選取的詞的表情，沒有就打開符號表。
    fn open_symbols(&mut self, empty: bool) -> Vec<Effect> {
        if self.open_emoji() {
            return self.snapshot();
        }
        self.picker = None;
        let mut effects = self.finish_pending();
        if self.editor.pending().is_empty() && !self.symbols.is_empty() {
            self.picker = Some(Picker::SymbolCategories { selected: 0 });
            effects.extend(self.snapshot());
        } else {
            effects.extend(self.ignore(empty));
        }
        effects
    }

    /// 候選窗或符號表開著時的按鍵；與選擇無關時回傳 `None`。
    fn selection_key(&mut self, key: Key) -> Option<Vec<Effect>> {
        enum Nav {
            Pick(usize),
            Escape,
            Moved,
        }
        fn navigate(selected: &mut usize, len: usize, page_size: usize, key: Key) -> Option<Nav> {
            let page_start = (*selected / page_size) * page_size;
            let last = len.saturating_sub(1);
            match key {
                Key::Char(c @ '0'..='9') => {
                    let slot = digit_slot(c);
                    let index = page_start + slot;
                    if slot < page_size && index < len {
                        Some(Nav::Pick(index))
                    } else {
                        Some(Nav::Moved)
                    }
                }
                Key::Enter => (*selected < len).then_some(Nav::Pick(*selected)),
                Key::Space | Key::PageDown => {
                    if page_start + page_size < len {
                        *selected = page_start + page_size;
                    }
                    Some(Nav::Moved)
                }
                Key::PageUp => {
                    if page_start >= page_size {
                        *selected = page_start - page_size;
                    }
                    Some(Nav::Moved)
                }
                Key::Right | Key::Down => {
                    *selected = (*selected + 1).min(last);
                    Some(Nav::Moved)
                }
                Key::Left | Key::Up => {
                    *selected = selected.saturating_sub(1);
                    Some(Nav::Moved)
                }
                Key::Esc => Some(Nav::Escape),
                _ => None,
            }
        }

        enum Action {
            ChooseWord(usize),
            OpenCategory(usize),
            InsertSymbol(String),
            BackToCategories(usize),
            BackToWords,
            Close,
            Stay,
        }
        let action = match self.picker.as_mut()? {
            Picker::Words { list, .. } => {
                let len = list.items.len();
                let page_size = list.page_size;
                match navigate(&mut list.selected, len, page_size, key)? {
                    Nav::Pick(i) => Action::ChooseWord(i),
                    Nav::Escape => Action::Close,
                    Nav::Moved => Action::Stay,
                }
            }
            Picker::SymbolCategories { selected } => {
                let len = self.symbols.categories().len();
                match navigate(selected, len, PAGE_SIZE, key)? {
                    Nav::Pick(i) => Action::OpenCategory(i),
                    Nav::Escape => Action::Close,
                    Nav::Moved => Action::Stay,
                }
            }
            Picker::SymbolItems { category, selected } => {
                let cat = *category;
                let items = &self.symbols.categories()[cat].symbols;
                match navigate(selected, items.len(), PAGE_SIZE, key)? {
                    Nav::Pick(i) => Action::InsertSymbol(items[i].clone()),
                    Nav::Escape => Action::BackToCategories(cat),
                    Nav::Moved => Action::Stay,
                }
            }
            Picker::Emoji { list, .. } => {
                match navigate(&mut list.selected, list.items.len(), list.page_size, key)? {
                    Nav::Pick(i) => Action::ChooseWord(i),
                    Nav::Escape => Action::BackToWords,
                    Nav::Moved => Action::Stay,
                }
            }
        };
        match action {
            Action::ChooseWord(index) => {
                self.choose(index);
                Some(self.snapshot())
            }
            Action::OpenCategory(category) => {
                self.picker = Some(Picker::SymbolItems {
                    category,
                    selected: 0,
                });
                Some(self.snapshot())
            }
            Action::InsertSymbol(sym) => Some(self.insert_symbol(&sym)),
            Action::BackToCategories(category) => {
                self.picker = Some(Picker::SymbolCategories { selected: category });
                Some(self.snapshot())
            }
            Action::BackToWords => {
                if let Some(Picker::Emoji { words, .. }) = self.picker.take() {
                    self.picker = Some(*words);
                }
                Some(self.snapshot())
            }
            Action::Close => {
                self.picker = None;
                Some(self.snapshot())
            }
            Action::Stay => Some(self.snapshot()),
        }
    }

    /// 取得游標前 `n` 個音節與對應文字；若組字區不足 `n` 格、正在組注音或包含原樣字元則回傳 `None`。
    fn add_phrase_target(&self, n: usize) -> Option<(Vec<Syllable>, String)> {
        if !self.editor.pending().is_empty()
            || !(2..=MAX_WORD_SYLLABLES).contains(&n)
            || self.cursor < n
        {
            return None;
        }
        let start = self.cursor - n;
        let end = self.cursor;
        let replaced = |p: &Pin| p.start < end && start < p.start + p.syllables;
        if self.lattice.has_literal(start, end) || self.lattice.replaced(replaced).is_some() {
            return None;
        }
        // 存成畫面上的樣子。
        let text = slice_segments_text(&self.spelled_segments(), start, end)?;
        let syllables = self.shown_reading()[start..end].to_vec();
        // 查不到詞的音節沒有聲調，不能存進使用者詞庫。
        (syllables.iter().all(|s| s.tone.is_some())).then_some((syllables, text))
    }

    /// 把游標前一段加入使用者詞庫、重算網格並固定該詞。
    fn add_user_phrase(&mut self, syllables: &[Syllable], text: &str) -> Vec<Effect> {
        self.picker = None;
        self.user_dict.add_phrase(syllables, text);
        let start = self.cursor - syllables.len();
        let dict = LayeredDict::stacked(&self.dict, self.layers());
        self.lattice.rebuild(&dict);
        self.lattice.pin(&dict, start, syllables.len(), text);
        self.refresh();
        self.snapshot()
    }

    /// 不要這個候選（D10）：使用者自己加的詞就刪掉；其他的詞「別再這樣選」，留在原位、選取移到
    /// 下一個；這次已經壓低的詞則復原。符號、英文與注音本身沒有別的選擇，不做事。
    fn reject_candidate(&mut self, index: usize) -> Option<Notice> {
        let Some(Picker::Words { list, rejected }) = &self.picker else {
            return None;
        };
        let lookup = list.lookup.clone();
        let c = list.items.get(index)?.clone();
        if c.reading.is_empty() {
            return None;
        }
        let mut items = list.items.clone();
        let mut rejected = rejected.clone();
        let at = rejected
            .iter()
            .position(|r| r.start == c.start && r.text == c.text);
        let own = self.user_dict.snapshot();
        let word = self.shown_candidate(&c);
        let mut repin = None;
        let notice = if let Some(at) = at {
            let r = rejected.remove(at);
            repin = r.pinned;
            for (reading, text) in &r.words {
                self.user_dict.restore(reading, text, &r.contexts);
                Arc::make_mut(&mut self.rejected).restore(reading, text, &r.contexts);
            }
            Notice::Restored(word)
        } else if own.phrases(&c.reading).contains(&c.text) {
            self.user_dict.remove_phrase(&c.reading, &c.text);
            Notice::Removed(word)
        } else {
            let mut contexts = vec![Context::Anywhere];
            contexts.extend(self.context_at(c.start));
            let boosted = self
                .user_dict
                .learned()
                .prefers(&c.reading, &c.text, &contexts);
            let words = self.words_shown_as(&c, &word);
            for (reading, text) in &words {
                self.user_dict.reject(reading, text, &contexts);
            }
            let lasts = boosted
                || self
                    .user_dict
                    .learned()
                    .rejects(&c.reading, &c.text, &contexts);
            for (reading, text) in &words {
                Arc::make_mut(&mut self.rejected).reject(reading, text, &contexts);
            }
            let dict = LayeredDict::stacked(&self.dict, self.layers());
            let texts = words.iter().map(|(_, text)| text);
            let pinned = texts
                .filter(|text| self.lattice.unpin(&dict, c.start, text))
                .last()
                .cloned();
            rejected.push(Rejected {
                start: c.start,
                text: c.text.clone(),
                words,
                contexts,
                pinned,
            });
            if lasts {
                Notice::Rejected(word)
            } else {
                Notice::RejectedHere(word)
            }
        };
        let dict = LayeredDict::stacked(&self.dict, self.layers());
        self.lattice.rebuild(&dict);
        if let Some(text) = repin {
            self.lattice.pin(&dict, c.start, c.syllables, &text);
        }
        self.refresh();
        if matches!(notice, Notice::Removed(_)) {
            items = self.ranked_items();
            self.offer_replacements(&mut items);
        }
        for item in &mut items {
            item.demoted = rejected
                .iter()
                .any(|r| r.start == item.start && r.text == item.text);
        }
        let mut selected = index.min(items.len().saturating_sub(1));
        if matches!(notice, Notice::Rejected(_) | Notice::RejectedHere(_)) {
            let kept = |i: &usize| !items[*i].demoted && items[*i].replaces.is_none();
            selected = (index + 1..items.len())
                .find(kept)
                .or_else(|| (0..index).rev().find(kept))
                .unwrap_or(index);
        }
        self.picker = words_picker(items, selected, rejected);
        if let Some(Picker::Words { list, .. }) = &mut self.picker {
            list.lookup = lookup;
        }
        Some(notice)
    }

    /// 候選 `c` 的詞與讀音，再加上同一個位置、套用字形偏好後也顯示成 `shown` 的詞：候選窗只列其中
    /// 一個，不一起壓低的話，另一個會以同樣的樣子回來。
    fn words_shown_as(&self, c: &Candidate, shown: &str) -> Vec<(Vec<Syllable>, String)> {
        let mut words = vec![(c.reading.clone(), c.text.clone())];
        if !self.glyphs.is_empty() {
            let dict = LayeredDict::stacked(&self.dict, self.layers());
            let end = c.start + c.syllables;
            let same = self
                .lattice
                .candidates(&dict, c.start, end, &self.shown_reading());
            let same = same.into_iter().filter(|w| {
                w.phrase.text != c.text && self.written(w.phrase.text, &w.reading) == shown
            });
            words.extend(same.map(|w| (w.reading, w.phrase.text.to_owned())));
        }
        words
    }

    /// 第 `start` 格的前文：前一個詞，或是最前面。`start` 落在一個詞中間時沒有前文可記。
    fn context_at(&self, start: usize) -> Option<Context> {
        let mut end = 0;
        let mut context = Context::Start;
        for s in &self.segments {
            if end >= start {
                break;
            }
            end += s.syllables;
            context = match s.word {
                Some(_) => Context::After(s.text.clone()),
                None => Context::Start,
            };
        }
        (end == start).then_some(context)
    }

    /// 選定一個候選：固定成段落、關閉候選窗、游標移到這段之後。
    fn choose(&mut self, index: usize) {
        let Some(Picker::Words { list, .. } | Picker::Emoji { list, .. }) = self.picker.take()
        else {
            return;
        };
        let c = &list.items[index];
        let dict = LayeredDict::stacked(&self.dict, self.layers());
        let chosen = match &c.replaces {
            Some(word) => {
                let pin = Pin {
                    start: c.start,
                    syllables: c.syllables,
                    text: word.clone(),
                    replacement: Some(c.text.clone()),
                };
                self.lattice.replace(&dict, pin);
                true
            }
            None => self.lattice.pin(&dict, c.start, c.syllables, &c.text),
        };
        if chosen {
            self.refresh();
            self.cursor = (c.start + c.syllables).min(self.lattice.len());
        }
    }

    fn open_candidates(&mut self) {
        let mut items = self.form_items();
        if items.is_empty() {
            items = self.ranked_items();
            self.offer_replacements(&mut items);
        }
        self.picker = words_picker(items, 0, Vec::new());
    }

    /// 游標處的候選，依使用者最可能要的先後：現在畫面上的詞、選過的詞，再來依整句的分數，不管
    /// 長短。選了畫面不會變的（「市場」裡的「市」）放在第一頁的最後面：很少會選，但要找得到它的表情。
    ///
    /// 打開候選窗多半是因為畫面上的字不對，所以第二個起要是最合這句話的其他寫法。
    fn ranked_items(&self) -> Vec<Candidate> {
        let mut items = self.candidate_items();
        let spelled = self.spelled_segments();
        let on_screen = |c: &Candidate| {
            slice_segments_text(&spelled, c.start, c.start + c.syllables)
                .is_some_and(|text| text == self.shown_candidate(c))
        };
        // 畫面上的那一段；游標在一段中間時沒有整段的候選，取最長的。
        let mut at = 0;
        let spans: HashSet<(usize, usize)> = self
            .segments
            .iter()
            .map(|s| {
                at += s.syllables;
                (at - s.syllables, s.syllables)
            })
            .collect();
        let shown = items
            .iter()
            .position(|c| spans.contains(&(c.start, c.syllables)) && on_screen(c))
            .or_else(|| items.iter().position(&on_screen));
        let shown = shown.map(|at| items.remove(at));
        let (same, others): (Vec<_>, Vec<_>) = items.into_iter().partition(&on_screen);
        let mut others = self.by_sentence(others, shown.as_ref());
        let room = (PAGE_SIZE - 1).saturating_sub(same.len()).min(others.len());
        let next_page = others.split_off(room);
        let first_page = shown.into_iter().chain(others).chain(same);
        first_page.chain(next_page).collect()
    }

    /// 依經過每個候選的整句分數排，前幾名再請重排器排。選過的詞一律在前。
    fn by_sentence(&self, items: Vec<Candidate>, shown: Option<&Candidate>) -> Vec<Candidate> {
        let dict = LayeredDict::stacked(&self.dict, self.layers());
        let mut lattice = Cow::Borrowed(&self.lattice);
        if let Some(c) = shown {
            // 畫面上的詞已經固定時（例如重新轉換），其他寫法不在網格裡。
            if lattice.has_pin(c.start, c.start + c.syllables) {
                let lattice = lattice.to_mut();
                lattice.unpin_between(&dict, c.start, c.start + c.syllables);
            }
        }
        let words: Vec<_> = items
            .iter()
            .map(|c| (c.start, c.start + c.syllables, c.text.as_str()))
            .collect();
        let mut trials = MAX_PINNED_TRIALS;
        let mut ranked: Vec<(usize, Hypothesis)> = Vec::new();
        for (i, through) in lattice.best_through(&dict, &words).into_iter().enumerate() {
            let c = &items[i];
            let through = through.or_else(|| {
                // 長詞跨過另一個固定的詞時不在網格裡，固定住它再算。
                if c.syllables < 2 || trials == 0 {
                    return None;
                }
                trials -= 1;
                let mut trial = lattice.clone().into_owned();
                let pinned = trial.pin(&dict, c.start, c.syllables, &c.text);
                pinned.then(|| trial.n_best(&dict, 1).pop()).flatten()
            });
            ranked.extend(through.map(|h| (i, h)));
        }
        ranked.sort_by(|(_, a), (_, b)| b.score.total_cmp(&a.score));

        let n = self.reranker.n_best();
        if n > 1 && ranked.len() > 1 {
            let mut rest = ranked.split_off(n.min(ranked.len()));
            let top: Vec<Hypothesis> = ranked.iter().map(|(_, h)| h.clone()).collect();
            if let Some(order) = self.reranker.order(&self.surrounding, &top) {
                let mut left: Vec<Option<_>> = ranked.into_iter().map(Some).collect();
                let mut sorted: Vec<_> = order
                    .into_iter()
                    .filter_map(|i| left.get_mut(i)?.take())
                    .collect();
                sorted.extend(left.into_iter().flatten());
                ranked = sorted;
            }
            ranked.append(&mut rest);
        }

        let mut place = vec![usize::MAX; items.len()];
        for (rank, (i, _)) in ranked.iter().enumerate() {
            place[*i] = rank;
        }
        let mut items: Vec<_> = items.into_iter().zip(place).collect();
        // 穩定排序：沒有分數的罕用字維持原本的順序。
        items.sort_by(|(a, x), (b, y)| {
            let favor = |c: &Candidate| dict.favor(&c.reading, &c.text);
            favor(b).total_cmp(&favor(a)).then(x.cmp(y))
        });
        items.into_iter().map(|(c, _)| c).collect()
    }

    /// 游標處是重新轉換的數字或日期時，它的各種寫法：現在的排第一個，再來是原樣。不是時是空的。
    fn form_items(&self) -> Vec<Candidate> {
        let at_end = self.cursor >= self.lattice.len();
        let mut end = 0;
        let found = self.segments.iter().find_map(|s| {
            let start = end;
            end += s.syllables;
            let here = if at_end {
                end == self.lattice.len()
            } else {
                start == self.cursor
            };
            here.then_some((start, s))
        });
        let Some((start, segment)) = found else {
            return Vec::new();
        };
        let Some(shown) = &segment.replacement else {
            return Vec::new();
        };
        let mut texts = self.other_forms(&segment.text);
        if texts.is_empty() {
            return Vec::new();
        }
        texts.retain(|t| t != shown);
        if *shown != segment.text {
            texts.insert(0, segment.text.clone());
        }
        texts.insert(0, shown.clone());
        let items = texts.into_iter();
        items
            .map(|text| Candidate {
                text,
                hint: String::new(),
                start,
                syllables: segment.syllables,
                reading: Vec::new(),
                demoted: false,
                replaces: Some(segment.text.clone()),
            })
            .collect()
    }

    /// 候選作用的範圍，一種長度一個，長的在前：句中從游標開始，句尾在句尾結束。
    fn candidate_spans(&self) -> impl Iterator<Item = (usize, usize)> + use<D> {
        let (cursor, len) = (self.cursor, self.lattice.len());
        let at_end = cursor >= len;
        let room = if at_end { len } else { len - cursor };
        (1..=room.min(MAX_WORD_SYLLABLES)).rev().map(move |n| {
            let start = if at_end { len - n } else { cursor };
            (start, start + n)
        })
    }

    /// 畫面上的一段（或相連的幾段）是快速片語的關鍵詞、或「今天」這類詞時，把內容或日期排在第二個
    /// 候選起；第一個候選永遠不變。同一個詞兩種都有時，使用者自己設定的在前。
    fn offer_replacements(&self, items: &mut Vec<Candidate>) {
        if (self.quick_phrases.is_empty() && self.today.is_none()) || items.is_empty() {
            return;
        }
        let mut at = 0;
        let mut boundaries = vec![0];
        for s in &self.segments {
            at += s.syllables;
            boundaries.push(at);
        }
        let whole = |&(start, end): &(usize, usize)| {
            boundaries.contains(&start) && boundaries.contains(&end)
        };
        let spelled = self.spelled_segments();
        let offered = self
            .candidate_spans()
            .filter(whole)
            .find_map(|(start, end)| {
                let word = slice_segments_text(&self.segments, start, end)?;
                // 關鍵詞可以是畫面上的寫法，也可以是詞庫裡的。
                let shown = slice_segments_text(&spelled, start, end)?;
                let keywords = [&shown, &word];
                let keywords = &keywords[..if shown == word { 1 } else { 2 }];
                let mut texts: Vec<String> = keywords
                    .iter()
                    .flat_map(|word| self.quick_phrases.find(word))
                    .map(|p| p.content.clone())
                    .collect();
                if let Some(today) = self.today {
                    let mut days = dates::named_day(&word, today);
                    days.retain(|day| !texts.contains(day));
                    texts.extend(days);
                }
                let offered = texts.into_iter().map(|text| Candidate {
                    text,
                    hint: String::new(),
                    start,
                    syllables: end - start,
                    reading: Vec::new(),
                    demoted: false,
                    replaces: Some(word.clone()),
                });
                let offered: Vec<Candidate> = offered.collect();
                (!offered.is_empty()).then_some(offered)
            });
        items.splice(1..1, offered.unwrap_or_default());
    }

    /// 從一般候選切到選取的詞的表情（D11）；它沒有表情時，改找畫面上的字，長的詞先。
    /// 都沒有、或開著的不是一般候選時回傳 `false`，什麼都不變。
    fn open_emoji(&mut self) -> bool {
        let Some(Picker::Words { list, .. }) = &self.picker else {
            return false;
        };
        let spelled = self.spelled_segments();
        let on_screen = |c: &&Candidate| {
            let shown = slice_segments_text(&spelled, c.start, c.start + c.syllables);
            shown.is_some_and(|shown| shown == self.shown_candidate(c))
        };
        let selected = list.items.get(list.selected);
        let words = selected
            .into_iter()
            .chain(list.items.iter().filter(on_screen));
        let found = words.filter(|c| c.replaces.is_none()).find_map(|word| {
            // 兩種寫法只有一種有表情時，也找得到。
            let shown = self.shown_candidate(word);
            let mut found = self.emoji.find(&shown);
            if found.is_empty() && shown != word.text {
                found = self.emoji.find(&word.text);
            }
            (!found.is_empty()).then_some((word, shown, found))
        });
        let Some((word, shown, found)) = found else {
            return false;
        };
        let items = found.into_iter().map(|e| Candidate {
            text: e.text,
            hint: e.name,
            start: word.start,
            syllables: word.syllables,
            reading: Vec::new(),
            demoted: false,
            replaces: Some(word.text.clone()),
        });
        let list = CandidateList {
            items: items.collect(),
            selected: 0,
            page_size: PAGE_SIZE,
            layout: CandidateLayout::EmojiGrid {
                title: format!("「{shown}」的表情"),
            },
            lookup: None,
        };
        let words = self.picker.take().expect("一般候選開著");
        self.picker = Some(Picker::Emoji {
            list,
            words: Box::new(words),
        });
        true
    }

    /// 游標處的候選：句中取從游標開始的詞，句尾取在句尾結束的詞；長詞在前。
    fn candidate_items(&self) -> Vec<Candidate> {
        let shown = self.shown_reading();
        let dict = LayeredDict::stacked(&self.dict, self.layers());
        let mut items = Vec::new();
        for (start, end) in self.candidate_spans() {
            let n = end - start;
            if self.lattice.has_literal(start, end) {
                // 英文字母沒有其他寫法，唯一的候選就是它自己。
                if let Some(c) = self.lattice.literal(start).filter(|_| n == 1) {
                    items.push(Candidate {
                        text: c.to_string(),
                        hint: String::new(),
                        start,
                        syllables: 1,
                        reading: Vec::new(),
                        demoted: false,
                        replaces: None,
                    });
                }
                continue;
            }
            let mut words = self.lattice.candidates(&dict, start, end, &shown);
            // 只選過一兩次的詞還不會到處變成首選，但在候選窗裡已經排到前面。
            let favor = |w: &Word<'_>| dict.favor(&w.reading, w.phrase.text);
            words.sort_by(|a, b| favor(b).total_cmp(&favor(a)));
            // 按過「別再這樣選」的詞讓出第一個位置，但仍在後面不遠處。
            if let Some(context) = self.context_at(start) {
                let before = match &context {
                    Context::After(word) => Some(word.as_str()),
                    _ => None,
                };
                let first = words
                    .iter()
                    .position(|w| dict.rejection(before, &w.reading, w.phrase.text) == 0.0);
                if let Some(first) = first {
                    words[..=first].rotate_right(1);
                }
            }
            // 查不到的音節：注音本身也是候選；靠容錯找到的字排在它前面。
            let zhuyin =
                (n == 1 && !self.lattice.spells_a_word(start, &words)).then(|| Candidate {
                    text: self.lattice.syllables()[start].to_string(),
                    hint: String::new(),
                    start,
                    syllables: 1,
                    reading: Vec::new(),
                    demoted: false,
                    replaces: None,
                });
            items.extend(words.into_iter().map(|w| Candidate {
                text: w.phrase.text.to_owned(),
                hint: String::new(),
                start,
                syllables: n,
                reading: w.reading,
                demoted: false,
                replaces: None,
            }));
            items.extend(zhuyin);
        }
        if !self.glyphs.is_empty() {
            // 套用字形偏好後一樣的詞只列一次。
            let mut listed = HashSet::new();
            items.retain(|c| listed.insert((c.start, c.syllables, self.shown_candidate(c))));
        }
        items
    }

    /// 目前顯示的整句每一格採用的讀音；漏打的聲調是猜出來的那個。
    fn shown_reading(&self) -> Vec<Syllable> {
        let segments = self.segments.iter();
        segments.flat_map(|s| s.reading.iter().copied()).collect()
    }

    /// 換成下一個最佳整句；固定段落維持不變（解碼器的硬限制）。
    fn next_alternative(&mut self) {
        if self.alternative == 0 {
            self.first_choice = self.segments.clone();
        }
        let best = self.first_choice.clone();
        let mut texts = vec![self.shown_text(&best)];
        let mut alternatives = vec![best];
        let dict = LayeredDict::stacked(&self.dict, self.layers());
        for h in self.lattice.n_best(&dict, MAX_ALTERNATIVES) {
            if alternatives.len() == MAX_ALTERNATIVES {
                break;
            }
            let text = self.shown_text(&h.segments);
            if !texts.contains(&text) {
                texts.push(text);
                alternatives.push(h.segments);
            }
        }
        if alternatives.len() > 1 {
            self.alternative = (self.alternative + 1) % alternatives.len();
            self.segments = alternatives.swap_remove(self.alternative);
        }
    }

    /// 中英混打的一個鍵：先記進 [`Run`]，看起來是英文就照英文顯示，不然照一般注音處理。
    /// 聲調鍵與空白鍵結束這一串，這時才決定它是什麼。
    fn mixed_key(&mut self, c: char, empty: bool) -> Vec<Effect> {
        let ignored = |editor: &SyllableEditor| editor.clone().key(c) == KeyResult::Ignored;
        let tone = keyboard::tone(c);
        if self.run.keys.is_empty() {
            // `Windows 7`、`x = 3`：空格後面注音用不到的鍵是數字或符號。
            if c.is_ascii_graphic() && ignored(&self.editor) && self.after_english_space() {
                return self.latin_key(c);
            }
            // 正在組的音節有一部分不在記錄裡（例如中途關掉全形）時不判斷。
            if tone.is_some() || !self.editor.pending().is_empty() || ignored(&self.editor) {
                return self.zhuyin_key(c, empty);
            }
            self.run.start = self.cursor;
        } else if tone.is_none()
            && !self.run.english
            && ignored(&self.editor)
            && !(c == '\'' && english::starts_contraction(&self.run.keys))
        {
            return self.zhuyin_key(c, empty);
        }
        if let Some(tone) = tone {
            return self.end_run(c, tone, empty);
        }
        if !c.is_ascii_graphic() {
            return self.ignore(empty);
        }
        self.run.keys.push(c);
        if self.judge().shows_english(&self.run.keys) {
            self.show_english();
            return self.snapshot();
        }
        if !self.run.english {
            return self.zhuyin_key(c, empty);
        }
        let mut effects = self.show_zhuyin();
        effects.extend(self.snapshot());
        effects
    }

    /// 游標前面是英文後的空格，而且還沒開始打下一串。
    fn after_english_space(&self) -> bool {
        self.run.keys.is_empty()
            && self.editor.pending().is_empty()
            && self.space_before(self.cursor)
    }

    fn space_before(&self, at: usize) -> bool {
        at > 0 && self.lattice.literal(at - 1) == Some(' ')
    }

    /// 中英混打時一定是英文的字元（Shift 加字母，或注音用不到的符號）：前面還沒確定的鍵和它是
    /// 同一個詞。
    fn latin_key(&mut self, c: char) -> Vec<Effect> {
        self.picker = None;
        let mut effects = Vec::new();
        // 漏調容錯開著時，前面可能是好幾個完整的音節（「我」後面接大寫），那就不是同一個詞。
        // 只有一個鍵的不算：iPhone 的 i 也是 ㄛ。
        let syllables = self.lattice.tolerance().tones
            && self.run.keys.len() > 1
            && !self.run.english
            && self.judge().read(&self.run.keys, End::Finish) == Reading::Zhuyin;
        if syllables || self.run.keys.is_empty() {
            effects = self.finish_pending();
            self.editor.clear();
            self.run.start = self.cursor;
        }
        self.show_english();
        self.run.keys.push(c);
        effects.extend(self.snapshot());
        effects
    }

    /// 以聲調鍵或空白鍵 `c` 結束這一串。
    fn end_run(&mut self, c: char, tone: Tone, empty: bool) -> Vec<Effect> {
        let end = match tone {
            Tone::First => End::Space,
            tone => End::Tone(tone),
        };
        let mut effects;
        let reading = self.judge().read(&self.run.keys, end);
        match reading {
            Reading::Zhuyin => {
                effects = self.show_zhuyin();
                self.run = Run::default();
                effects.extend(self.zhuyin_key(c, empty));
                return effects;
            }
            Reading::English => {
                self.show_english();
                self.run.keys.push(c);
                // 數字是同一個詞的一部分（iphone16）；空格結束這個詞。
                effects = match end {
                    End::Space => self.insert_run(None),
                    _ => Vec::new(),
                };
            }
            Reading::EnglishThen(at, syllable) => {
                self.show_english();
                effects = self.insert_run(Some((at, syllable)));
            }
        }
        effects.extend(self.snapshot());
        effects
    }

    /// 中英混打開著、正在打一串鍵時的退格：收回最後一個鍵，再重新判斷。
    /// 不必特別處理時回傳 `None`。
    fn backspace_in_run(&mut self) -> Option<Vec<Effect>> {
        if self.run.keys.is_empty() {
            return None;
        }
        if !self.run.english && self.lattice.tolerance().tones {
            // 前面的音節已經放進組字區，照一般方式一個一個刪；只剩音節時就不再判斷。
            if self.editor.pending().is_empty() {
                self.run = Run::default();
            } else {
                self.run.keys.pop();
            }
            return None;
        }
        self.show_english();
        self.run.keys.pop();
        let effects = if self.judge().shows_english(&self.run.keys) {
            Vec::new()
        } else {
            self.show_zhuyin()
        };
        self.end_if_empty();
        Some([effects, self.snapshot()].concat())
    }

    /// 目前的設定與詞庫下，怎麼判斷一串按鍵。
    fn judge(&self) -> Judge<impl Fn(&Syllable) -> Option<f64> + '_> {
        let dict = LayeredDict::stacked(&self.dict, self.layers());
        let best = move |s: Syllable| {
            let phrases = dict.phrases(&[s]);
            phrases.iter().map(phrase_score).max_by(f64::total_cmp)
        };
        Judge {
            omitted_tones: self.lattice.tolerance().tones,
            after_space: self.space_before(self.run.start),
            score: move |s: &Syllable| match s.tone {
                Some(_) => best(*s),
                None => Tone::ALL
                    .iter()
                    .filter_map(|&t| {
                        best(Syllable {
                            tone: Some(t),
                            ..*s
                        })
                    })
                    .max_by(f64::total_cmp),
            },
        }
    }

    /// 這串鍵改照英文顯示：收回已經當成注音放進組字區的音節。
    fn show_english(&mut self) {
        if std::mem::replace(&mut self.run.english, true) {
            return;
        }
        self.editor.clear();
        if self.cursor > self.run.start {
            let dict = LayeredDict::stacked(&self.dict, self.layers());
            while self.cursor > self.run.start {
                self.cursor -= 1;
                self.lattice.remove(&dict, self.cursor);
            }
            self.refresh();
        }
    }

    /// 這串鍵改回注音：重新打一次。回傳因此送出的文字。
    fn show_zhuyin(&mut self) -> Vec<Effect> {
        if !std::mem::take(&mut self.run.english) {
            return Vec::new();
        }
        let mut effects = Vec::new();
        for c in self.run.keys.clone().chars() {
            let before = self.editor.clone();
            if let KeyResult::Completed(s) | KeyResult::ToneOmitted(s) = self.editor.key(c) {
                effects.extend(self.insert_syllable(s, &before.splits(&s)));
            }
        }
        effects
    }

    /// 把照英文顯示的這串鍵放進組字區，結束這一串。`then` 是英文到哪裡為止，以及後面的音節。
    fn insert_run(&mut self, then: Option<(usize, Syllable)>) -> Vec<Effect> {
        let keys = std::mem::take(&mut self.run).keys;
        let english = then.map_or(keys.as_str(), |(at, _)| &keys[..at]);
        let mut effects = Vec::new();
        for c in english.chars() {
            let dict = LayeredDict::stacked(&self.dict, self.layers());
            self.lattice.insert_literal(&dict, self.cursor, c);
            self.cursor += 1;
            if self.lattice.len() > MAX_SYLLABLES {
                self.refresh();
                effects.push(self.commit_first_segment());
            }
        }
        match then {
            Some((_, syllable)) => {
                effects.extend(self.insert_syllable(syllable, &Splits::default()));
            }
            None => self.refresh(),
        }
        effects
    }

    /// 中英混打沒開，或剛切到全形：還照英文顯示的先放進組字區。
    fn settle_then_zhuyin_key(&mut self, c: char, empty: bool) -> Vec<Effect> {
        let mut effects = Vec::new();
        if self.run.english {
            effects = self.insert_run(None);
        }
        self.run = Run::default();
        effects.extend(self.zhuyin_key(c, empty));
        effects
    }

    fn zhuyin_key(&mut self, c: char, empty: bool) -> Vec<Effect> {
        let before = self.editor.clone();
        match self.editor.key(c) {
            KeyResult::Absorbed => self.snapshot(),
            KeyResult::Completed(syllable) | KeyResult::ToneOmitted(syllable) => {
                let mut effects = self.insert_syllable(syllable, &before.splits(&syllable));
                effects.extend(self.snapshot());
                effects
            }
            KeyResult::Ignored => self.ignore(empty),
        }
    }

    /// 在游標處插入一個音節，或 `splits` 中讓整句更通順的切法；回傳因此送出的文字。
    fn insert_syllable(&mut self, syllable: Syllable, splits: &Splits) -> Vec<Effect> {
        let dict = LayeredDict::stacked(&self.dict, self.layers());
        let chosen = self
            .lattice
            .best_split(&dict, self.cursor, syllable, splits);
        let mut effects = Vec::new();
        for syllable in chosen {
            let dict = LayeredDict::stacked(&self.dict, self.layers());
            self.lattice.insert(&dict, self.cursor, syllable);
            effects.extend(self.inserted());
        }
        effects
    }

    /// 不會再補聲調了，正在組的音節卻還沒打聲調：當作漏打聲調放進組字區。
    /// 中英混打時，這一串是英文的話原樣放進組字區。
    fn finish_pending(&mut self) -> Vec<Effect> {
        if !self.run.keys.is_empty() {
            let reading = self.judge().read(&self.run.keys, End::Finish);
            // 已經照英文顯示的，就送出看到的樣子。
            if reading != Reading::Zhuyin || self.run.english {
                self.show_english();
                return self.insert_run(match reading {
                    Reading::EnglishThen(at, syllable) => Some((at, syllable)),
                    Reading::English | Reading::Zhuyin => None,
                });
            }
            self.run = Run::default();
        }
        let before = self.editor.clone();
        match self.editor.finish() {
            Some(syllable) => self.insert_syllable(syllable, &before.splits(&syllable)),
            None => Vec::new(),
        }
    }

    /// 游標處插入一個不參與注音選字的字元（英數或全形英數）。
    fn insert_literal(&mut self, c: char) -> Vec<Effect> {
        self.picker = None;
        let mut effects = self.finish_pending();
        let dict = LayeredDict::stacked(&self.dict, self.layers());
        self.lattice.insert_literal(&dict, self.cursor, c);
        effects.extend(self.inserted());
        effects.extend(self.snapshot());
        effects
    }

    /// 從符號表選定符號：插進組字區並關掉符號表。
    fn insert_symbol(&mut self, symbol: &str) -> Vec<Effect> {
        self.picker = None;
        let layers = self.layers();
        let mut effects = Vec::new();
        for c in symbol.chars() {
            let dict = LayeredDict::stacked(&self.dict, layers.clone());
            self.lattice.insert_literal(&dict, self.cursor, c);
            self.cursor += 1;
            self.refresh();
            if self.lattice.len() > MAX_SYLLABLES {
                effects.push(self.commit_first_segment());
            }
        }
        effects.extend(self.snapshot());
        effects
    }

    /// 游標處剛插入一格：游標後移、重算整句，超過上限就送出最前段（回傳送出的文字）。
    fn inserted(&mut self) -> Vec<Effect> {
        self.cursor += 1;
        self.refresh();
        let mut effects = Vec::new();
        if self.lattice.len() > MAX_SYLLABLES {
            effects.push(self.commit_first_segment());
        }
        effects
    }

    /// 組字區有字時的空白鍵是不是空格：沒有正在組的注音，也沒有中英混打時還沒判斷完的一串鍵。
    fn space_is_literal(&self, mixed: bool) -> bool {
        self.editor.pending().is_empty() && (self.run.keys.is_empty() || !mixed)
    }

    /// 不歸注音處理的按鍵：組字區空著就交還宿主，否則先吞下並回傳目前快照。
    fn ignore(&self, empty: bool) -> Vec<Effect> {
        if empty {
            vec![Effect::PassThrough]
        } else {
            self.snapshot()
        }
    }

    /// 前 `count` 段就要送出：讓使用者層從中學習（ADR 0006）。
    ///
    /// 固定的段落與按 Tab 換出來的段落是手動選字；其他段落只有整次組字都沒按過退格才算數。
    /// 沒送出就清掉、或被退格刪掉的選字走不到這裡，所以不會被學習。
    /// 重新轉換時沒有改的詞，上次送出就學過了，不再算一次。
    ///
    /// 連在一起選的單字另外合成一個詞來學：「佳」「樹」各自的加分贏不了「家數」這種常見的
    /// 組合，要當成「佳樹」一起比。
    fn learn(&self, count: usize) {
        let spans = |segments: &[Segment]| -> Vec<(usize, String)> {
            let mut start = 0;
            let mut out = Vec::new();
            for s in segments {
                out.push((start, s.text.clone()));
                start += s.syllables;
            }
            out
        };
        let first_choice = (self.alternative > 0).then(|| spans(&self.first_choice));
        let pins = self.lattice.pins();
        let mut start = 0;
        let mut before = None;
        let mut observations = Vec::new();
        let dict = LayeredDict::stacked(&self.dict, self.layers());
        let mut run: Option<Observation> = None;
        for s in &self.segments[..count] {
            let picked = pins
                .iter()
                .any(|p| p.start == start && p.syllables == s.syllables)
                || first_choice
                    .as_ref()
                    .is_some_and(|first| !first.contains(&(start, s.text.clone())));
            start += s.syllables;
            let Some(_) = s.word else {
                // 原樣字元與查不到的注音不是詞，也不當前文。
                before = None;
                observations.extend(run.take().and_then(joined));
                continue;
            };
            let unchanged = self.restored.as_ref().is_some_and(|r| {
                let mut sent = r.sent.segments.iter();
                sent.any(|o| o.text == s.text && o.reading == s.reading)
            });
            // 之前學到、這次自動選對的字也算在內；整段至少要有一個是這次選的。
            let picked_now = picked && !unchanged;
            if s.syllables == 1 && (picked_now || dict.taught(before.as_deref(), s)) {
                let run = run.get_or_insert_with(|| Observation {
                    reading: Vec::new(),
                    word: String::new(),
                    before: before.clone(),
                    picked: false,
                });
                run.reading.extend_from_slice(&s.reading);
                run.word.push_str(&s.text);
                run.picked |= picked_now;
            } else {
                observations.extend(run.take().and_then(joined));
            }
            if !unchanged && (picked || !self.erased) {
                observations.push(Observation {
                    reading: s.reading.clone(),
                    word: s.text.clone(),
                    before,
                    picked,
                });
            }
            before = Some(s.text.clone());
        }
        observations.extend(run.take().and_then(joined));
        if !observations.is_empty() {
            self.user_dict.learn(&observations);
        }
    }

    fn commit_all(&mut self) -> Vec<Effect> {
        self.learn(self.segments.len());
        self.remember(None);
        let text = self.shown_text(&self.segments);
        self.clear();
        let mut effects = Vec::new();
        if !text.is_empty() {
            effects.push(Effect::Commit(text));
        }
        effects.extend(self.snapshot());
        effects
    }

    fn commit_with(&mut self, tail: char) -> Vec<Effect> {
        self.learn(self.segments.len());
        self.remember(Some(tail));
        let mut text = self.shown_text(&self.segments);
        text.push(tail);
        self.clear();
        let mut effects = vec![Effect::Commit(text)];
        effects.extend(self.snapshot());
        effects
    }

    fn commit_first_segment(&mut self) -> Effect {
        self.learn(1);
        self.sent = None;
        if let Some(restored) = &mut self.restored {
            restored.undoable = false;
        }
        let first = self.segments.remove(0);
        let text = self.shown(&first);
        // 送出的這段現在就在組字區前面，接著的重排要看得到它。
        let before = std::mem::take(&mut self.surrounding) + &text;
        self.set_surrounding_text(&before);
        // 這次按過「別再這樣選」、前文正是送出的這段：之後它在最前面，照樣算數。
        Arc::make_mut(&mut self.rejected).drop_before(&first.text);
        let dict = LayeredDict::stacked(&self.dict, self.layers());
        self.lattice.drain_front(&dict, first.syllables);
        self.cursor = self.cursor.saturating_sub(first.syllables);
        match self.run.start.checked_sub(first.syllables) {
            Some(start) => self.run.start = start,
            // 這串鍵打的音節送出了一部分，已經收不回來：不再判斷。
            None => self.run = Run::default(),
        }
        self.refresh();
        Effect::Commit(text)
    }

    /// 組字區被逐格刪空也算組字結束。
    fn end_if_empty(&mut self) {
        if self.is_empty() {
            self.surrounding.clear();
            self.erased = false;
            self.restored = None;
            self.rejected = Arc::default();
        }
    }

    fn clear(&mut self) {
        self.editor.clear();
        self.run = Run::default();
        self.lattice.clear();
        self.segments.clear();
        self.first_choice.clear();
        self.surrounding.clear();
        self.erased = false;
        self.restored = None;
        self.rejected = Arc::default();
        self.cursor = 0;
        self.picker = None;
        self.all_selected = false;
        self.alternative = 0;
    }

    fn refresh(&mut self) {
        self.segments = self.best_sentence();
        self.alternative = 0;
    }

    /// 整句首選：n-gram 首選，重排器有意見時改用它挑的那句。
    ///
    /// 使用者教過的詞（自己加的詞、學到的偏好）是明確的意思，模型不能推翻：
    /// 只讓重排器在保留這些詞的候選句之間挑。按過「別再這樣選」的詞同理，模型不能再選回來。
    fn best_sentence(&self) -> Vec<Segment> {
        let dict = LayeredDict::stacked(&self.dict, self.layers());
        let lattice = self.without_rejected(&dict);
        let best = lattice.best();
        let n = self.reranker.n_best();
        if n < 2 || best.is_empty() {
            return best;
        }
        let mut candidates = lattice.n_best(&dict, n);
        // 同分時 N-best 的順序可能和 Viterbi 不同；第一句一律是 n-gram 首選。
        let best_text = segments_text(&best);
        let Some(at) = candidates.iter().position(|h| h.text() == best_text) else {
            return best;
        };
        candidates[..=at].rotate_right(1);
        let taught = taught_spans(&dict, &best);
        if !taught.is_empty() {
            candidates.retain(|h| keeps(&h.segments, &taught));
        }
        // 模型少見主題詞庫的詞，常把它換成同音的單字（「笑鼠」變成「肖鼠」）。
        let from_packs = pack_spans(&dict, &best);
        if !from_packs.is_empty() {
            candidates.retain(|h| !breaks_up(&h.segments, &from_packs));
        }
        // 寫法照詞庫的次數決定，不讓模型猜（「推薦」變成「推荐」）。
        candidates.retain(|h| !respells_rarely(&h.text(), &best_text));
        // 整段就是一個詞時沒有前後文可以參考，模型常挑不成詞的單字（「泛淚」變成「飯類」）。
        // 句子裡不能這樣限制：單字湊巧成詞的太多，要讓模型改得掉。
        if matches!(best.as_slice(), [only] if only.syllables > 1) {
            candidates.retain(|h| !spells_no_word(&dict, &h.segments));
            // 前面也沒有文字時，模型沒有線索推翻詞庫裡明顯更常用的詞（「櫸木」變成「舉目」）。
            if self.surrounding.is_empty() {
                let words = dict.phrases(&best[0].reading);
                let score = |text: &str| words.iter().find(|p| p.text == text).map(|p| p.log_prob);
                if let Some(top) = score(&best_text) {
                    candidates.retain(|h| {
                        score(&h.text())
                            .is_none_or(|s| s <= UNSURE_SCORE || s >= top - LONE_WORD_CLEAR_LEAD)
                    });
                }
            }
        }
        if dict.has_learned() {
            let mut first = true;
            candidates.retain(|h| {
                std::mem::take(&mut first)
                    || rejected_runs(&dict, &self.lattice, &h.segments).is_empty()
            });
        }
        if candidates.len() < 2 {
            return best;
        }
        match self.reranker.rerank(&self.surrounding, &candidates) {
            Some(i) if i > 0 && i < candidates.len() => candidates.swap_remove(i).segments,
            _ => best,
        }
    }

    /// 扣分只擋得住同樣斷詞的整個詞；同樣的字仍可能由較短的詞拼回來（「版本」變成「版／本」），或
    /// 因為前面改了斷詞而回來（「今天」變成「今／天」）。這時把那一段換成分數最高的同音詞。沒有同音詞、或都差太多時維持原樣。
    fn without_rejected<'a>(&'a self, dict: &LayeredDict<'_, D>) -> Cow<'a, Lattice> {
        let mut lattice = Cow::Borrowed(&self.lattice);
        if !dict.has_learned() {
            return lattice;
        }
        // 每一輪換掉一段，換過的不會再出現。
        while let Some(better) = rejected_runs(dict, &lattice, &lattice.best())
            .iter()
            .filter(|run| !run.penalized)
            .find_map(|run| replace_run(dict, &lattice, run))
        {
            lattice = Cow::Owned(better);
        }
        lattice
    }

    fn picker_list(&self) -> Option<CandidateList> {
        match self.picker.as_ref()? {
            Picker::Words { list, .. } => {
                let mut list = list.clone();
                for c in &mut list.items {
                    c.text = self.shown_candidate(c);
                }
                Some(list)
            }
            Picker::Emoji { list, .. } => Some(list.clone()),
            Picker::SymbolCategories { selected } => Some(CandidateList {
                items: self
                    .symbols
                    .categories()
                    .iter()
                    .map(|c| Candidate {
                        text: c.name.clone(),
                        hint: c.preview.clone(),
                        start: 0,
                        syllables: 0,
                        reading: Vec::new(),
                        demoted: false,
                        replaces: None,
                    })
                    .collect(),
                selected: *selected,
                page_size: PAGE_SIZE,
                layout: CandidateLayout::SymbolCategories,
                lookup: None,
            }),
            Picker::SymbolItems { category, selected } => {
                let cat = &self.symbols.categories()[*category];
                Some(CandidateList {
                    items: cat
                        .symbols
                        .iter()
                        .map(|s| Candidate {
                            text: s.clone(),
                            hint: String::new(),
                            start: 0,
                            syllables: 0,
                            reading: Vec::new(),
                            demoted: false,
                            replaces: None,
                        })
                        .collect(),
                    selected: *selected,
                    page_size: PAGE_SIZE,
                    layout: CandidateLayout::SymbolGrid {
                        title: cat.name.clone(),
                    },
                    lookup: None,
                })
            }
        }
    }

    /// 組字區快照，候選窗開著時再附上候選。
    fn snapshot(&self) -> Vec<Effect> {
        let pins = self.lattice.pins();
        let mut start = 0;
        let segments = self
            .segments
            .iter()
            .map(|s| {
                let pinned = pins
                    .iter()
                    .any(|p| p.start == start && p.syllables == s.syllables);
                start += s.syllables;
                PreeditSegment {
                    text: self.shown(s).replace('\n', LINE_BREAK),
                    syllables: s.syllables,
                    pinned,
                }
            })
            .collect();
        let pending = self.editor.pending();
        let mut effects = vec![Effect::Preedit(Preedit {
            segments,
            cursor: self.cursor,
            pending: if self.run.english {
                self.run.keys.clone()
            } else if pending.is_empty() {
                String::new()
            } else {
                pending.to_string()
            },
            selected: self.all_selected,
        })];
        if let Some(list) = self.picker_list() {
            effects.push(Effect::Candidates(list));
        }
        effects
    }
}

/// 連續的單字要不要合成一個詞來學：至少兩個字、有一個是這次手動選的，而且沒有長過一個詞。
fn joined(run: Observation) -> Option<Observation> {
    (run.picked && (2..=MAX_WORD_SYLLABLES).contains(&run.reading.len())).then_some(run)
}

/// 打開一般選字的候選窗；沒有候選時不開。
fn words_picker(items: Vec<Candidate>, selected: usize, rejected: Vec<Rejected>) -> Option<Picker> {
    (!items.is_empty()).then_some(Picker::Words {
        list: CandidateList {
            items,
            selected,
            page_size: PAGE_SIZE,
            layout: CandidateLayout::Words,
            lookup: None,
        },
        rejected,
    })
}

/// 把 `run` 固定成整句分數最高的同音詞。
fn replace_run<D: Dictionary>(
    dict: &LayeredDict<'_, D>,
    lattice: &Lattice,
    run: &RejectedRun,
) -> Option<Lattice> {
    let floor = lattice.best_score() + REJECTION_PENALTY * f64::from(run.strength);
    let mut words = dict.phrases(&run.reading);
    words.retain(|p| {
        p.text != run.text && dict.rejection(run.before.as_deref(), &run.reading, p.text) == 0.0
    });
    words.sort_by(|a, b| phrase_score(b).total_cmp(&phrase_score(a)));
    words
        .iter()
        .take(REJECTED_REPLACEMENTS)
        .filter_map(|p| {
            let mut trial = lattice.clone();
            trial
                .pin(dict, run.start, run.reading.len(), p.text)
                .then_some(trial)
        })
        .filter(|trial| trial.best_score() >= floor)
        .max_by(|a, b| a.best_score().total_cmp(&b.best_score()))
}

fn is_line_break(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}

/// 選字用的文字：換過的詞是原本的關鍵詞。
fn segments_text(segments: &[Segment]) -> String {
    segments.iter().map(|s| s.text.as_str()).collect()
}

/// 兩個固定是同一個位置的同一個詞。
fn same_word(a: &Pin, b: &Pin) -> bool {
    (a.start, a.syllables, &a.text) == (b.start, b.syllables, &b.text)
}

/// Ctrl+A：選取整個組字區。
fn is_select_all(event: KeyEvent) -> bool {
    event.key == Key::Char('a') && event.ctrl && !event.alt && !event.shift
}

/// 從目前顯示的段落擷取音節範圍 `[start, end)` 對應的文字。
fn slice_segments_text(segments: &[Segment], start: usize, end: usize) -> Option<String> {
    if start >= end {
        return None;
    }
    let mut out = String::new();
    let mut pos = 0;
    for seg in segments {
        let seg_end = pos + seg.syllables;
        if seg_end > start && pos < end {
            let from = start.saturating_sub(pos);
            let to = end.min(seg_end) - pos;
            if from == 0 && to == seg.syllables {
                out.push_str(&seg.text);
            } else if seg.text.chars().count() == seg.syllables {
                for ch in seg.text.chars().skip(from).take(to - from) {
                    out.push(ch);
                }
            } else {
                return None;
            }
        }
        pos = seg_end;
    }
    if pos < end || out.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn digit_slot(c: char) -> usize {
    if c == '0' {
        9
    } else {
        c as usize - '1' as usize
    }
}

/// 把半形 ASCII 字元轉成對應的全形字元。
fn to_fullwidth(c: char) -> char {
    match c {
        ' ' => '\u{3000}',
        '!'..='~' => char::from_u32(c as u32 + 0xFEE0).unwrap_or(c),
        _ => c,
    }
}

/// 中文模式下 Shift 加標點鍵對應的全形標點。
fn fullwidth_punctuation(c: char) -> Option<char> {
    match c {
        ',' => Some('，'),
        '.' => Some('。'),
        '/' => Some('？'),
        '1' => Some('！'),
        ';' => Some('：'),
        '\'' => Some('、'),
        '[' => Some('「'),
        ']' => Some('」'),
        '\\' => Some('；'),
        '9' => Some('（'),
        '0' => Some('）'),
        '-' => Some('—'),
        '`' => Some('～'),
        _ => None,
    }
}

/// 半形標點設定開著時，有半形對應的標點改成半形；`，。、「」—～` 維持全形。
fn to_halfwidth_punctuation(c: char) -> char {
    match c {
        '？' => '?',
        '！' => '!',
        '：' => ':',
        '；' => ';',
        '（' => '(',
        '）' => ')',
        _ => c,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dict::{BaseDict, DictBuilder, Variant};
    use crate::syllable::Syllable;

    fn syl(s: &str) -> Vec<Syllable> {
        s.split_whitespace().map(|x| x.parse().unwrap()).collect()
    }

    fn dict_bytes() -> Vec<u8> {
        let mut b = DictBuilder::new();
        let p = Variant::Primary;
        b.add_phrase("你", &syl("ㄋㄧˇ"), -2.5, p);
        b.add_phrase("好", &syl("ㄏㄠˇ"), -2.4, p);
        b.add_phrase("你好", &syl("ㄋㄧˇ ㄏㄠˇ"), -4.0, p);
        b.add_phrase("是", &syl("ㄕˋ"), -1.5, p);
        b.add_phrase("市", &syl("ㄕˋ"), -3.5, p);
        // ㄕˋ 共 14 個字，選字時超過一頁。分數都比「是」「市」低，不影響其他測試的首選。
        for (i, ch) in "事世視試式室勢適釋示士侍".chars().enumerate() {
            b.add_phrase(&ch.to_string(), &syl("ㄕˋ"), -5.0 - i as f32 * 0.1, p);
        }
        b.add_phrase("場", &syl("ㄔㄤˇ"), -3.0, p);
        b.add_bigram("市", "場", -0.3);
        b.build()
    }

    fn candidates(effects: &[Effect]) -> Option<&CandidateList> {
        effects.iter().find_map(|e| match e {
            Effect::Candidates(c) => Some(c),
            _ => None,
        })
    }

    fn texts(list: &CandidateList) -> Vec<&str> {
        list.items.iter().map(|c| c.text.as_str()).collect()
    }

    /// 依序送出按鍵，回傳最後一個事件的效果。
    fn press(composer: &mut Composer<BaseDict<'_>>, keys: &str) -> Vec<Effect> {
        let mut last = Vec::new();
        for c in keys.chars() {
            last = composer.key(Key::Char(c));
        }
        last
    }

    fn preedit(effects: &[Effect]) -> &Preedit {
        effects
            .iter()
            .find_map(|e| match e {
                Effect::Preedit(p) => Some(p),
                _ => None,
            })
            .expect("every handled key returns a preedit snapshot")
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent {
            ctrl: true,
            ..KeyEvent::plain(Key::Char(c))
        }
    }

    /// 假的重排器：記下收到的周邊文字與候選句，挑出文字等於 `pick` 的那句。
    #[derive(Debug, Default)]
    struct FakeReranker {
        pick: &'static str,
        seen: std::sync::Mutex<Vec<(String, Vec<String>)>>,
        prepared: std::sync::Mutex<Vec<String>>,
    }

    impl FakeReranker {
        fn picking(pick: &'static str) -> Arc<Self> {
            Arc::new(Self {
                pick,
                ..Default::default()
            })
        }

        /// 最近一次收到的周邊文字與候選句。
        fn last(&self) -> (String, Vec<String>) {
            self.seen.lock().unwrap().last().cloned().unwrap()
        }
    }

    impl Reranker for FakeReranker {
        fn n_best(&self) -> usize {
            10
        }

        fn prepare(&self, surrounding: &str) {
            self.prepared.lock().unwrap().push(surrounding.to_owned());
        }

        fn rerank(
            &self,
            surrounding: &str,
            candidates: &[crate::decoder::Hypothesis],
        ) -> Option<usize> {
            let texts: Vec<String> = candidates.iter().map(|h| h.text()).collect();
            let picked = texts.iter().position(|t| t == self.pick);
            self.seen
                .lock()
                .unwrap()
                .push((surrounding.to_owned(), texts));
            picked
        }
    }

    #[test]
    fn reranker_reads_surrounding_text_and_picks_the_first_choice() {
        let bytes = dict_bytes();
        let fake = FakeReranker::picking("事");
        let mut c =
            Composer::new(BaseDict::from_bytes(&bytes).unwrap()).with_reranker(fake.clone());
        c.set_surrounding_text("今天沒什麼");
        assert_eq!(preedit(&press(&mut c, "g4")).text(), "事");
        let (surrounding, candidates) = fake.last();
        assert_eq!(surrounding, "今天沒什麼");
        assert_eq!(candidates[..2], ["是", "市"], "n-gram order, best first");
        assert_eq!(c.key(Key::Enter)[0], Effect::Commit("事".into()));
    }

    #[test]
    fn surrounding_text_is_prepared_once_when_composition_starts() {
        let bytes = dict_bytes();
        let fake = FakeReranker::picking("");
        let mut c =
            Composer::new(BaseDict::from_bytes(&bytes).unwrap()).with_reranker(fake.clone());
        c.set_surrounding_text("前文");
        c.key(Key::Left);
        assert!(
            fake.prepared.lock().unwrap().is_empty(),
            "移動游標不是開始組字"
        );
        press(&mut c, "g");
        assert!(fake.seen.lock().unwrap().is_empty(), "還沒打完第一個音節");
        press(&mut c, "4g4");
        assert_eq!(*fake.prepared.lock().unwrap(), ["前文"]);
    }

    #[test]
    fn surrounding_text_lives_for_one_composition() {
        let bytes = dict_bytes();
        let fake = FakeReranker::picking("");
        let mut c =
            Composer::new(BaseDict::from_bytes(&bytes).unwrap()).with_reranker(fake.clone());
        let finish: [fn(&mut Composer<BaseDict<'_>>); 5] = [
            |c| drop(c.key(Key::Enter)),
            |c| drop(c.key(Key::Esc)),
            |c| c.reset(),
            |c| {
                c.key(Key::Backspace);
                c.key(Key::Backspace);
            },
            |c| {
                c.key(Key::Home);
                c.key(Key::Delete);
                c.key(Key::Delete);
            },
        ];
        for end in finish {
            c.set_surrounding_text("前文");
            press(&mut c, "g4g4");
            assert_eq!(fake.last().0, "前文", "kept while composing");
            end(&mut c);
            press(&mut c, "g4");
            assert_eq!(fake.last().0, "", "forgotten afterwards");
            c.reset();
        }
    }

    #[test]
    fn only_the_surrounding_text_nearest_the_cursor_is_kept() {
        let bytes = dict_bytes();
        let fake = FakeReranker::picking("");
        let mut c =
            Composer::new(BaseDict::from_bytes(&bytes).unwrap()).with_reranker(fake.clone());
        c.set_surrounding_text(&format!(
            "遠{}近",
            "𠀀".repeat(rerank::MAX_SURROUNDING_CHARS)
        ));
        press(&mut c, "g4");
        let seen = fake.last().0;
        assert_eq!(seen.chars().count(), rerank::MAX_SURROUNDING_CHARS);
        assert!(seen.ends_with("𠀀近") && !seen.contains('遠'));
    }

    #[test]
    fn overflowing_segments_become_surrounding_text() {
        let bytes = dict_bytes();
        let fake = FakeReranker::picking("");
        let mut c =
            Composer::new(BaseDict::from_bytes(&bytes).unwrap()).with_reranker(fake.clone());
        c.set_surrounding_text("前文");
        press(&mut c, &"g4".repeat(MAX_SYLLABLES + 1));
        assert_eq!(fake.last().0, "前文是");
    }

    #[test]
    fn tab_cycles_from_the_reranked_first_choice_and_back() {
        let bytes = dict_bytes();
        let fake = FakeReranker::picking("市");
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap()).with_reranker(fake);
        assert_eq!(preedit(&press(&mut c, "g4")).text(), "市");
        let mut seen = vec!["市".to_owned()];
        for _ in 1..MAX_ALTERNATIVES {
            seen.push(preedit(&c.key(Key::Tab)).text());
        }
        assert_eq!(seen[1], "是", "the n-gram best is the next alternative");
        let unique: std::collections::HashSet<_> = seen.iter().collect();
        assert_eq!(unique.len(), MAX_ALTERNATIVES, "{seen:?}");
        assert_eq!(preedit(&c.key(Key::Tab)).text(), "市", "wraps around");
    }

    #[test]
    fn reranking_never_overrides_a_pinned_choice() {
        let bytes = dict_bytes();
        let fake = FakeReranker::picking("市場");
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap()).with_reranker(fake);
        press(&mut c, "g4t;3");
        c.key(Key::Home);
        c.key(Key::Down);
        // 候選第一個是畫面上的「市」，第二個是「是」。
        assert_eq!(preedit(&c.key(Key::Char('2'))).text(), "是場");
    }

    #[test]
    fn without_a_reranker_surrounding_text_changes_nothing() {
        let bytes = dict_bytes();
        let mut plain = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        let mut with_text = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        with_text.set_surrounding_text("去菜市場買");
        for k in "g4t;3su3cl3"
            .chars()
            .map(Key::Char)
            .chain([Key::Tab, Key::Enter])
        {
            assert_eq!(plain.key(k), with_text.key(k));
        }
    }

    fn commits(effects: &[Effect]) -> Vec<&str> {
        let texts = effects.iter().filter_map(|e| match e {
            Effect::Commit(t) => Some(t.as_str()),
            _ => None,
        });
        texts.collect()
    }

    #[test]
    fn reconversion_brings_back_the_text_and_the_typed_syllables() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "su3cl3g4");
        assert_eq!(commits(&c.key(Key::Enter)), ["你好是"]);

        let effects = c.reconvert("前文你好是");
        assert_eq!(effects[0], Effect::Reclaim("你好是".into()));
        let p = preedit(&effects);
        assert_eq!((p.text().as_str(), p.cursor), ("你好是", 3));
        assert!(p.segments.iter().all(|s| s.pinned), "{p:?}");
        assert!(candidates(&effects).is_none(), "more than one word");

        // 改最後一個字再送出；候選來自當時打的ㄕˋ。
        c.key(Key::Down);
        press(&mut c, "2");
        assert_eq!(commits(&c.key(Key::Enter)), ["你好市"]);
        // 改過的那一段可以再轉一次。
        let again = c.reconvert("前文你好市");
        assert_eq!(again[0], Effect::Reclaim("你好市".into()));
    }

    #[test]
    fn a_single_word_opens_its_candidates_with_the_original_first() {
        let bytes = dict_bytes();
        let comma = KeyEvent {
            shift: true,
            ..KeyEvent::plain(Key::Char(','))
        };
        for (send, tail) in [(KeyEvent::plain(Key::Enter), ""), (comma, "，")] {
            let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
            press(&mut c, "g4");
            c.key(Key::Down);
            press(&mut c, "4"); // 是、市、事、世
            let text = format!("世{tail}");
            assert_eq!(commits(&c.key(send)), [text.as_str()]);

            let effects = c.reconvert(&text);
            let list = candidates(&effects).expect("candidates open right away");
            assert_eq!(texts(list)[..2], ["世", "是"]);
            assert_eq!(list.selected, 0);
            press(&mut c, "2");
            let changed = format!("是{tail}");
            assert_eq!(commits(&c.key(Key::Enter)), [changed.as_str()]);
        }
    }

    #[test]
    fn punctuation_typed_after_sending_belongs_to_the_same_piece() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "su3cl3");
        c.key(Key::Enter);
        let comma = KeyEvent {
            shift: true,
            ..KeyEvent::plain(Key::Char(','))
        };
        assert_eq!(commits(&c.key(comma)), ["，"]);
        assert_eq!(preedit(&c.reconvert("你好，")).text(), "你好，");
    }

    #[test]
    fn escape_puts_the_original_text_back() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "g4g4");
        c.key(Key::Enter);
        c.reconvert("是是");
        c.key(Key::Down);
        press(&mut c, "3");
        c.key(Key::Backspace);
        assert_eq!(commits(&c.key(Key::Esc)), ["是是"]);
        assert!(c.is_empty());
        assert!(!c.reconvert("是是").is_empty(), "can be done again");
    }

    #[test]
    fn nothing_is_reconverted_unless_the_text_is_right_before_the_caret() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        assert!(c.reconvert("你好").is_empty(), "nothing was sent");
        press(&mut c, "su3cl3");
        c.key(Key::Enter);
        for before in ["", "你", "你好\n", "你好嗎"] {
            assert!(c.reconvert(before).is_empty(), "{before:?}");
            assert!(c.is_empty());
        }
        // 切換視窗會清空組字區，但剛送出的字還在，回來仍然可以轉。
        press(&mut c, "su3");
        assert!(c.reconvert("你好").is_empty(), "already composing");
        c.reset();
        assert!(!c.reconvert("你好").is_empty());
    }

    /// 「重」有兩個同樣常用的讀音，「重新」念 ㄔㄨㄥˊ、「重要」念 ㄓㄨㄥˋ。
    fn polyphone_dict_bytes() -> Vec<u8> {
        let mut b = DictBuilder::new();
        let p = Variant::Primary;
        for (text, zhuyin, score) in [
            ("重", "ㄓㄨㄥˋ", -3.5),
            ("重", "ㄔㄨㄥˊ", -3.5),
            ("眾", "ㄓㄨㄥˋ", -4.0),
            ("蟲", "ㄔㄨㄥˊ", -4.0),
            ("新", "ㄒㄧㄣ", -3.0),
            ("心", "ㄒㄧㄣ", -3.0),
            ("要", "ㄧㄠˋ", -2.5),
            ("藥", "ㄧㄠˋ", -4.0),
            ("重新", "ㄔㄨㄥˊ ㄒㄧㄣ", -3.8),
            ("重要", "ㄓㄨㄥˋ ㄧㄠˋ", -3.6),
            ("很", "ㄏㄣˇ", -2.5),
        ] {
            b.add_phrase(text, &syl(zhuyin), score, p);
        }
        b.build()
    }

    #[test]
    fn a_selected_character_is_read_the_way_its_context_reads_it() {
        let bytes = polyphone_dict_bytes();
        for (before, after, expected) in [("", "新", "蟲"), ("很", "要", "眾")] {
            let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
            let effects = c.reconvert_selection(before, "重", after).unwrap();
            assert_eq!(effects[0], Effect::Reclaim("重".into()));
            let list = candidates(&effects).expect("candidates open right away");
            assert_eq!(texts(list), ["重", expected]);
        }
    }

    /// 讀音列查的字，以及每個讀音與例詞。
    fn lookup(effects: &[Effect]) -> Option<(String, Vec<(String, String)>)> {
        let lookup = candidates(effects)?.lookup.as_ref()?;
        let readings = lookup.readings.iter();
        let readings = readings.map(|r| (r.syllable.to_string(), r.example.clone()));
        Some((lookup.text.clone(), readings.collect()))
    }

    #[test]
    fn a_selected_character_shows_all_its_readings_with_the_one_in_use_first() {
        let bytes = polyphone_dict_bytes();
        let chong = ("ㄔㄨㄥˊ".to_owned(), "重新".to_owned());
        let zhong = ("ㄓㄨㄥˋ".to_owned(), "重要".to_owned());
        for (before, after, expected) in [
            ("", "新", [chong.clone(), zhong.clone()]),
            ("很", "要", [zhong, chong]),
        ] {
            let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
            let effects = c.reconvert_selection(before, "重", after).unwrap();
            let expected = Some(("重".to_owned(), expected.to_vec()));
            assert_eq!(lookup(&effects), expected);
            // 移動選取時還在，關掉候選窗才消失。
            assert_eq!(lookup(&c.key(Key::Down)), expected);
            c.key(Key::Esc);
            assert_eq!(lookup(&c.key(Key::Down)), None);
        }
    }

    #[test]
    fn a_reading_no_word_uses_is_shown_without_an_example() {
        let bytes = polyphone_dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        let effects = c.reconvert_selection("", "蟲", "").unwrap();
        let only = ("ㄔㄨㄥˊ".to_owned(), String::new());
        assert_eq!(lookup(&effects), Some(("蟲".to_owned(), vec![only])));
    }

    #[test]
    fn a_reading_found_only_inside_words_is_listed_last() {
        let mut b = DictBuilder::new();
        for (text, zhuyin, score, variant) in [
            ("咖", "ㄎㄚ", -4.0, Variant::Primary),
            ("咖", "ㄐㄧㄚ", -4.0, Variant::Uncommon),
            ("咖啡", "ㄎㄚ ㄈㄟ", -3.0, Variant::Primary),
            ("咖喱", "ㄍㄚ ㄌㄧˊ", -2.0, Variant::Primary),
            // 罕用讀音的詞不算數。
            ("咖哩", "ㄎㄚˇ ㄌㄧˇ", -2.0, Variant::Uncommon),
        ] {
            b.add_phrase(text, &syl(zhuyin), score, variant);
        }
        let bytes = b.build();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        let effects = c.reconvert_selection("", "咖", "啡").unwrap();
        let (_, readings) = lookup(&effects).unwrap();
        let expected = [("ㄎㄚ", "咖啡"), ("ㄐㄧㄚ", ""), ("ㄍㄚ", "咖喱")];
        assert_eq!(readings, expected.map(|(r, w)| (r.into(), w.into())));
    }

    #[test]
    fn examples_are_words_with_only_one_way_to_read_the_character() {
        let mut b = DictBuilder::new();
        for (text, zhuyin, score) in [
            ("處", "ㄔㄨˇ", -3.5),
            ("處", "ㄔㄨˋ", -3.5),
            // 最常用，但看不出是哪個音。
            ("處理", "ㄔㄨˇ ㄌㄧˇ", -3.0),
            ("處理", "ㄔㄨˋ ㄌㄧˇ", -3.0),
            ("到處", "ㄉㄠˋ ㄔㄨˋ", -4.0),
        ] {
            b.add_phrase(text, &syl(zhuyin), score, Variant::Primary);
        }
        let bytes = b.build();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        let effects = c.reconvert_selection("到", "處", "").unwrap();
        let (_, readings) = lookup(&effects).unwrap();
        let expected = [("ㄔㄨˋ", "到處"), ("ㄔㄨˇ", "處理")];
        assert_eq!(readings, expected.map(|(r, w)| (r.into(), w.into())));
    }

    #[test]
    fn readings_are_shown_only_when_one_character_is_reconverted() {
        let bytes = polyphone_dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        // 一個詞也會直接打開候選窗，但沒有讀音列（D13）。
        for selected in ["重新", "重，"] {
            let effects = c.reconvert_selection("", selected, "").unwrap();
            assert!(candidates(&effects).is_some(), "{selected}");
            assert_eq!(lookup(&effects), None, "{selected}");
            c.reset();
        }
        // 平常打字時按 ↓ 也沒有。
        press(&mut c, "5j/4");
        assert_eq!(lookup(&c.key(Key::Down)), None);
    }

    #[test]
    fn a_character_that_was_just_sent_shows_the_typed_reading_first() {
        let bytes = polyphone_dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "tj/6"); // ㄔㄨㄥˊ
        assert_eq!(commits(&c.key(Key::Enter)), ["重"]);
        let (_, readings) = lookup(&c.reconvert("很重")).expect("one character");
        assert_eq!(readings[0].0, "ㄔㄨㄥˊ");
        assert_eq!(readings.len(), 2);
    }

    #[test]
    fn rejecting_a_candidate_keeps_the_readings() {
        let bytes = polyphone_dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        let before = lookup(&c.reconvert_selection("", "重", "新").unwrap());
        assert!(before.is_some());
        let reject = KeyEvent {
            shift: true,
            ..KeyEvent::plain(Key::Delete)
        };
        assert_eq!(lookup(&c.key(reject)), before);
    }

    #[test]
    fn readings_are_not_shown_when_reading_lookup_is_off() {
        let bytes = polyphone_dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        c.set_reading_lookup(false);
        let effects = c.reconvert_selection("", "重", "新").unwrap();
        assert_eq!(texts(candidates(&effects).unwrap()), ["重", "蟲"]);
        assert_eq!(lookup(&effects), None);
    }

    #[test]
    fn a_selection_of_several_words_comes_back_unchanged() {
        let bytes = polyphone_dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        // 查不到的字、標點與英文原樣放回來。
        let text = "很重要，重新A龘";
        let effects = c.reconvert_selection("前文", text, "。").unwrap();
        assert_eq!(effects[0], Effect::Reclaim(text.into()));
        let p = preedit(&effects);
        assert_eq!((p.text().as_str(), p.cursor), (text, 8));
        let pinned = p.segments.iter().filter(|s| s.pinned);
        let pinned: Vec<_> = pinned.map(|s| s.text.as_str()).collect();
        assert_eq!(pinned, ["很", "重要", "重新"]);
        assert!(candidates(&effects).is_none(), "more than one word");

        c.key(Key::Home);
        c.key(Key::Right);
        c.key(Key::Down);
        c.key(Key::Esc); // 只關候選窗
        assert_eq!(commits(&c.key(Key::Esc)), [text], "puts the original back");
        assert!(c.is_empty());
    }

    #[test]
    fn a_selection_can_cut_through_words() {
        let bytes = polyphone_dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        let effects = c.reconvert_selection("重", "新重", "要").unwrap();
        let p = preedit(&effects);
        let words: Vec<_> = p.segments.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(words, ["新", "重"]);
        assert_eq!(p.cursor, 2);
        let effects = c.key(Key::Down);
        assert_eq!(texts(candidates(&effects).unwrap()), ["重", "眾"]);
    }

    #[test]
    fn a_character_without_its_neutral_tone_entry_still_gets_candidates() {
        let mut b = DictBuilder::new();
        let p = Variant::Primary;
        b.add_phrase("朋友", &syl("ㄆㄥˊ ㄧㄡ˙"), -3.5, p);
        b.add_phrase("友", &syl("ㄧㄡˇ"), -4.0, p);
        b.add_phrase("有", &syl("ㄧㄡˇ"), -2.0, p);
        let bytes = b.build();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        let effects = c.reconvert_selection("朋", "友", "").unwrap();
        assert_eq!(texts(candidates(&effects).unwrap()), ["友", "有"]);
    }

    #[test]
    fn selecting_part_of_what_was_just_sent_uses_the_typed_syllables() {
        let bytes = polyphone_dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "tj/6ul4"); // ㄔㄨㄥˊ ㄧㄠˋ
        assert_eq!(commits(&c.key(Key::Enter)), ["重要"]);
        // 照詞庫「重要」念 ㄓㄨㄥˋ，但剛才打的是 ㄔㄨㄥˊ。
        let effects = c.reconvert_selection("很", "重", "要。").unwrap();
        assert_eq!(texts(candidates(&effects).unwrap()), ["重", "蟲"]);
        c.reset();
        // 別處同樣的字不是剛打的。
        let effects = c.reconvert_selection("很重要。很", "重", "").unwrap();
        assert_eq!(texts(candidates(&effects).unwrap()), ["重", "眾"]);
    }

    #[test]
    fn the_same_text_somewhere_else_is_read_by_its_context() {
        let bytes = polyphone_dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "5j/4"); // ㄓㄨㄥˋ
        assert_eq!(commits(&c.key(Key::Enter)), ["重"]);
        let effects = c.reconvert_selection("很", "重", "新").unwrap();
        assert_eq!(texts(candidates(&effects).unwrap()), ["重", "蟲"]);
        c.reset();

        // 知道送出時前面是什麼，就只認那個地方。
        c.set_surrounding_text("很");
        press(&mut c, "5j/4");
        c.key(Key::Enter);
        let effects = c.reconvert_selection("要", "重", "新").unwrap();
        assert_eq!(texts(candidates(&effects).unwrap()), ["重", "蟲"]);
        c.reset();
        let effects = c.reconvert_selection("很", "重", "新").unwrap();
        assert_eq!(texts(candidates(&effects).unwrap()), ["重", "眾"]);
    }

    #[test]
    fn only_chinese_text_of_one_composition_can_be_reconverted() {
        use CannotReconvert::{MultipleLines, NoChinese, Nothing, TooLong};
        let bytes = polyphone_dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        let (long, full) = ("重".repeat(MAX_SYLLABLES + 1), "重".repeat(MAX_SYLLABLES));
        for (selected, reason) in [
            ("", Nothing),
            (long.as_str(), TooLong),
            ("abc 123，", NoChinese),
            (&"a".repeat(MAX_SYLLABLES + 1), NoChinese),
            ("重新\n重要", MultipleLines),
            ("重\r新", MultipleLines),
            ("龘", Nothing),
            // 圖片之類的物件放進組字區再送出就不見了。
            ("重\u{fffc}新", Nothing),
        ] {
            let result = c.reconvert_selection("", selected, "");
            assert_eq!(result, Err(reason), "{selected:?}");
            assert!(c.is_empty());
        }
        assert!(c.reconvert_selection("", &full, "").is_ok());
        let composing = c.reconvert_selection("", "重", "");
        assert_eq!(composing, Err(Nothing), "already composing");
        assert_eq!(c.lattice.len(), MAX_SYLLABLES);
    }

    #[test]
    fn a_piece_longer_than_the_composition_limit_can_still_be_edited() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, &"g4".repeat(MAX_SYLLABLES));
        let text = commits(&c.key(Key::Enter))[0].to_owned();
        assert!(!c.reconvert(&text).is_empty());
        // 再打一個字就溢出：前面一段送出了，Esc 不能再放回整段原文。
        let sent = commits(&press(&mut c, "g4")).concat();
        assert!(!sent.is_empty());
        assert_eq!(commits(&c.key(Key::Esc)), [""; 0]);
    }

    #[test]
    fn a_full_composition_and_its_punctuation_can_be_edited_together() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, &"g4".repeat(MAX_SYLLABLES));
        let mut text = commits(&c.key(Key::Enter)).concat();
        text += &commits(&c.key(KeyEvent {
            shift: true,
            ..KeyEvent::plain(Key::Char(','))
        }))
        .concat();
        assert!(text.ends_with('，'));
        assert!(!c.reconvert(&text).is_empty());
        assert_eq!(c.lattice.len(), MAX_SYLLABLES + 1);
        // 再打字時照樣送出最前面的一段，不會越來越長。
        press(&mut c, "g4g4g4");
        assert!(c.lattice.len() <= MAX_SYLLABLES + 1);
    }

    #[test]
    fn types_and_commits_a_sentence() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "su3cl3");
        let effects = c.key(Key::Enter);
        assert_eq!(
            effects,
            [
                Effect::Commit("你好".into()),
                Effect::Preedit(Preedit::default())
            ]
        );
        assert!(c.is_empty());
    }

    #[test]
    fn every_key_returns_a_full_snapshot() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());

        let p = preedit(&press(&mut c, "su")).clone();
        assert_eq!(p.pending, "ㄋㄧ");
        assert!(p.segments.is_empty());
        assert_eq!(p.cursor, 0);

        let p = preedit(&press(&mut c, "3")).clone();
        assert_eq!(p.text(), "你");
        assert_eq!(p.pending, "");
        assert_eq!(p.cursor, 1);

        let p = preedit(&press(&mut c, "c")).clone();
        assert_eq!(p.text(), "你");
        assert_eq!(p.pending, "ㄏ");

        let p = preedit(&press(&mut c, "l3")).clone();
        assert_eq!(
            p.segments,
            [PreeditSegment {
                text: "你好".into(),
                syllables: 2,
                pinned: false
            }]
        );
        assert_eq!(p.cursor, 2);
    }

    #[test]
    fn later_syllables_change_earlier_choices() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        assert_eq!(preedit(&press(&mut c, "g4")).text(), "是");
        let p = preedit(&press(&mut c, "t;3")).clone();
        assert_eq!(p.text(), "市場");
        assert_eq!(p.segments.len(), 2, "segment boundary between 市 and 場");
    }

    #[test]
    fn unrelated_keys_pass_through_when_empty() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        for event in [
            KeyEvent::plain(Key::Enter),
            KeyEvent::plain(Key::Backspace),
            KeyEvent::plain(Key::Esc),
            KeyEvent::plain(Key::Left),
            KeyEvent::plain(Key::Right),
            KeyEvent::plain(Key::Home),
            KeyEvent::plain(Key::End),
            KeyEvent::plain(Key::Delete),
            KeyEvent::plain(Key::Char('[')),
            KeyEvent::plain(Key::Char('3')),
            KeyEvent::plain(Key::Space),
            ctrl('c'),
            KeyEvent {
                alt: true,
                ..KeyEvent::plain(Key::Char('s'))
            },
            KeyEvent {
                caps_lock: true,
                ..KeyEvent::plain(Key::Char('s'))
            },
        ] {
            assert_eq!(c.key(event), [Effect::PassThrough], "{event:?}");
        }
    }

    #[test]
    fn accepts_agrees_with_key() {
        // 平台殼先問 accepts 再送 key；兩者對「交不交還宿主」的判斷必須一致。
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let mut keys: Vec<Key> = (' '..='~').map(Key::Char).collect();
        keys.extend([
            Key::Space,
            Key::Enter,
            Key::Backspace,
            Key::Delete,
            Key::Esc,
            Key::Tab,
            Key::Left,
            Key::Right,
            Key::Up,
            Key::Down,
            Key::Home,
            Key::End,
            Key::PageUp,
            Key::PageDown,
        ]);
        // 第二個欄位：先按幾次 Left，讓游標停在組字區中間或最前面。
        let states = [
            ("", 0),
            ("s", 0),
            ("su", 0),
            ("su3", 0),
            ("su3", 1),
            ("su3cl", 0),
            ("su3cl3", 1),
        ];
        for (state, lefts) in states {
            for &key in &keys {
                for mods in 0..=255u8 {
                    let event = KeyEvent {
                        key,
                        shift: mods & 1 != 0,
                        ctrl: mods & 2 != 0,
                        alt: mods & 4 != 0,
                        caps_lock: mods & 8 != 0,
                        english: mods & 16 != 0,
                        fullwidth: mods & 32 != 0,
                        halfwidth_punctuation: mods & 64 != 0,
                        strict_tones: mods & 128 != 0,
                        ..KeyEvent::plain(key)
                    };
                    let mut c = Composer::new(dict);
                    press(&mut c, state);
                    for _ in 0..lefts {
                        c.key(Key::Left);
                    }
                    let accepted = c.accepts(event);
                    let passed = c.key(event) == [Effect::PassThrough];
                    assert_eq!(accepted, !passed, "state {state:?}, {event:?}");
                }
            }
        }
    }

    #[test]
    fn ctrl_and_alt_combinations_pass_through_even_while_composing() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "su3");
        let alt_tab = KeyEvent {
            alt: true,
            ..KeyEvent::plain(Key::Tab)
        };
        for event in [ctrl('c'), ctrl('v'), alt_tab] {
            assert!(!c.accepts(event), "{event:?}");
            assert_eq!(c.key(event), [Effect::PassThrough], "{event:?}");
        }
        // 組字區不受影響。
        assert_eq!(preedit(&c.key(Key::Left)).text(), "你");
    }

    /// 打好「你好」再按 Ctrl+A。
    fn all_selected(bytes: &[u8]) -> Composer<BaseDict<'_>> {
        let mut c = Composer::new(BaseDict::from_bytes(bytes).unwrap());
        press(&mut c, "su3cl3");
        assert!(c.accepts(ctrl('a')));
        let p = preedit(&c.key(ctrl('a'))).clone();
        assert!(p.selected);
        assert_eq!(p.text(), "你好");
        c
    }

    #[test]
    fn ctrl_a_goes_to_the_host_when_nothing_is_composed() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        assert!(!c.accepts(ctrl('a')));
        assert_eq!(c.key(ctrl('a')), [Effect::PassThrough]);
        // Ctrl+Shift+A 是別的快捷鍵。
        press(&mut c, "su3");
        let other = KeyEvent {
            shift: true,
            ..ctrl('a')
        };
        assert_eq!(c.key(other), [Effect::PassThrough]);
    }

    #[test]
    fn deleting_a_selected_preedit_clears_it() {
        let bytes = dict_bytes();
        for key in [Key::Backspace, Key::Delete] {
            let mut c = all_selected(&bytes);
            assert_eq!(c.key(key), [Effect::Preedit(Preedit::default())]);
            assert!(c.is_empty());
            assert_eq!(c.key(key), [Effect::PassThrough]);
        }
        // 還沒打完的注音也一起刪掉。
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "su3c");
        assert_eq!(preedit(&c.key(ctrl('a'))).pending, "ㄏ");
        c.key(Key::Backspace);
        assert!(c.is_empty());
    }

    #[test]
    fn typing_replaces_a_selected_preedit() {
        let bytes = dict_bytes();
        let mut c = all_selected(&bytes);
        let p = preedit(&press(&mut c, "g")).clone();
        assert_eq!((p.text().as_str(), p.pending.as_str()), ("", "ㄕ"));
        assert!(!p.selected);
        assert_eq!(preedit(&press(&mut c, "4")).text(), "是");

        // 空的組字區會交還宿主的字：已經接手了這個鍵，直接送出來取代。
        for (event, typed) in [
            (KeyEvent::plain(Key::Space), " "),
            (KeyEvent::plain(Key::Char('=')), "="),
            (english(Key::Char('x')), "x"),
        ] {
            let mut c = all_selected(&bytes);
            assert!(c.accepts(event));
            assert_eq!(
                c.key(event),
                [
                    Effect::Commit(typed.into()),
                    Effect::Preedit(Preedit::default())
                ]
            );
            assert!(c.is_empty());
        }
    }

    #[test]
    fn replacing_a_selected_preedit_keeps_the_surrounding_text() {
        let bytes = dict_bytes();
        let reranker = FakeReranker::picking("");
        let mut c =
            Composer::new(BaseDict::from_bytes(&bytes).unwrap()).with_reranker(reranker.clone());
        c.set_surrounding_text("他說");
        press(&mut c, "su3");
        c.key(ctrl('a'));
        press(&mut c, "g4");
        assert_eq!(reranker.last().0, "他說");
    }

    #[test]
    fn arrows_and_esc_only_drop_the_selection() {
        let bytes = dict_bytes();
        for (key, cursor) in [
            (Key::Esc, 2),
            (Key::Left, 0),
            (Key::Home, 0),
            (Key::Right, 2),
            (Key::End, 2),
        ] {
            let mut c = all_selected(&bytes);
            let p = preedit(&c.key(key)).clone();
            assert_eq!((p.text().as_str(), p.cursor), ("你好", cursor), "{key:?}");
            assert!(!p.selected, "{key:?}");
        }
        // Enter 照常送出。
        let mut c = all_selected(&bytes);
        assert_eq!(c.key(Key::Enter)[0], Effect::Commit("你好".into()));
    }

    #[test]
    fn host_shortcuts_keep_the_selection() {
        let bytes = dict_bytes();
        let mut c = all_selected(&bytes);
        assert_eq!(c.key(ctrl('c')), [Effect::PassThrough]);
        c.key(Key::Backspace);
        assert!(c.is_empty());
    }

    #[test]
    fn ctrl_a_closes_the_candidate_window() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "g4");
        c.key(Key::Down);
        let effects = c.key(ctrl('a'));
        assert!(preedit(&effects).selected);
        assert_eq!(effects.last(), Some(&Effect::HideCandidates));
        assert!(candidates(&effects).is_none());
    }

    #[test]
    fn space_without_pending_zhuyin_inserts_a_space_at_the_cursor() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "su3");
        assert_eq!(preedit(&c.key(Key::Space)).text(), "你 ");
        assert_eq!(preedit(&press(&mut c, "cl3")).text(), "你 好");
        // 句中也是插在游標處，退格一次刪掉。
        c.key(Key::Home);
        let p = preedit(&c.key(Key::Space)).clone();
        assert_eq!((p.text().as_str(), p.cursor), (" 你 好", 1));
        assert_eq!(preedit(&c.key(Key::Backspace)).text(), "你 好");
        assert_eq!(c.key(Key::Enter)[0], Effect::Commit("你 好".into()));
    }

    #[test]
    fn space_still_ends_a_syllable_and_turns_pages() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "su3cl");
        // 正在組注音：空白鍵是聲調，不是空格。
        let p = preedit(&c.key(Key::Space)).clone();
        assert!(p.pending.is_empty() && !p.text().contains(' '), "{p:?}");
        // 候選窗開著：翻頁。
        press(&mut c, "g4");
        c.key(Key::Down);
        let effects = c.key(Key::Space);
        assert!(candidates(&effects).unwrap().page() == 1);
        assert!(!preedit(&effects).text().contains(' '));
    }

    #[test]
    fn space_is_fullwidth_in_fullwidth_mode() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "su3");
        let space = KeyEvent {
            fullwidth: true,
            ..KeyEvent::plain(Key::Space)
        };
        assert_eq!(preedit(&c.key(space)).text(), "你\u{3000}");
    }

    fn english(key: Key) -> KeyEvent {
        KeyEvent {
            english: true,
            ..KeyEvent::plain(key)
        }
    }

    fn caps(key: Key) -> KeyEvent {
        KeyEvent {
            caps_lock: true,
            ..KeyEvent::plain(key)
        }
    }

    #[test]
    fn english_mode_hands_letters_to_the_host_when_nothing_is_composed() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        for key in [Key::Char('s'), Key::Char('3'), Key::Char(','), Key::Space] {
            assert!(!c.accepts(english(key)), "{key:?}");
            assert_eq!(c.key(english(key)), [Effect::PassThrough], "{key:?}");
        }
        assert!(c.is_empty());
    }

    #[test]
    fn english_mode_types_into_an_open_composition_and_enter_sends_both() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "su3");
        c.key(english(Key::Char('o')));
        c.key(english(Key::Char('k')));
        let shifted = KeyEvent {
            shift: true,
            ..english(Key::Char('1'))
        };
        let p = preedit(&c.key(shifted)).clone();
        assert_eq!((p.text().as_str(), p.cursor), ("你ok!", 4));
        // 空白鍵和字母一樣打進組字區，退格刪掉它。
        assert_eq!(preedit(&c.key(english(Key::Space))).text(), "你ok! ");
        assert_eq!(preedit(&c.key(english(Key::Backspace))).text(), "你ok!");
        assert_eq!(
            c.key(english(Key::Enter))[0],
            Effect::Commit("你ok!".into())
        );
    }

    #[test]
    fn letters_typed_in_english_are_kept_as_they_are() {
        // 英文字母不參與選字：前後的中文照常重算，字母本身沒有其他候選。
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "g4");
        c.key(english(Key::Char('a')));
        let p = preedit(&press(&mut c, "t;3")).clone();
        assert_eq!(p.text(), "是a場");
        c.key(Key::Left);
        c.key(Key::Left);
        let list = candidates(&c.key(Key::Down)).unwrap().clone();
        assert_eq!(texts(&list), ["a"]);
        c.key(Key::Esc);
        // 刪掉字母後，「市場」又連成一個詞。
        c.key(Key::Right);
        c.key(Key::Backspace);
        assert_eq!(preedit(&c.key(Key::End)).text(), "市場");
    }

    #[test]
    fn mode_switch_clears_pending_zhuyin_and_keeps_composed_text() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());

        // 只有未完成注音時切到英文：清掉注音、組字區變空，接著打英文直接交還宿主。
        press(&mut c, "s");
        let effects = c.mode_changed();
        assert!(preedit(&effects).is_empty());
        assert!(c.is_empty());
        assert_eq!(c.key(english(Key::Char('a'))), [Effect::PassThrough]);

        // 已有組字再帶未完成注音時切英文：清掉未完成注音、保留已組好的字。
        press(&mut c, "su3c");
        let effects = c.mode_changed();
        let p = preedit(&effects);
        assert_eq!((p.text().as_str(), p.pending.as_str()), ("你", ""));
        assert_eq!(preedit(&c.key(english(Key::Char('a')))).text(), "你a");
    }

    #[test]
    fn switching_modes_closes_the_candidate_window_and_keeps_the_composition() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "su3cl3");
        c.key(Key::Down);
        let effects = c.mode_changed();
        assert!(candidates(&effects).is_none());
        assert_eq!(effects.last(), Some(&Effect::HideCandidates));
        assert_eq!(preedit(&effects).text(), "你好");
        assert_eq!(c.key(Key::Enter)[0], Effect::Commit("你好".into()));
    }

    #[test]
    fn caps_lock_types_english_with_case_from_caps_and_shift() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        assert_eq!(c.key(caps(Key::Char('a'))), [Effect::PassThrough]);
        press(&mut c, "su3");
        c.key(caps(Key::Char('o')));
        let shifted = KeyEvent {
            shift: true,
            ..caps(Key::Char('k'))
        };
        assert_eq!(preedit(&c.key(shifted)).text(), "你Ok");
    }

    #[test]
    fn backspace_removes_symbols_then_syllables() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "su3c");
        assert_eq!(preedit(&c.key(Key::Backspace)).pending, "");
        let p = preedit(&c.key(Key::Backspace)).clone();
        assert!(p.is_empty());
        assert_eq!(c.key(Key::Backspace), [Effect::PassThrough]);
    }

    #[test]
    fn esc_clears_the_composition() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "su3c");
        assert!(preedit(&c.key(Key::Esc)).is_empty());
        assert!(c.is_empty());
    }

    #[test]
    fn typing_after_moving_the_cursor_inserts_there() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        assert_eq!(preedit(&press(&mut c, "g4cl3")).text(), "是好");
        assert_eq!(preedit(&c.key(Key::Left)).cursor, 1);
        // 插在「是」與「好」之間；整句重算後「是」變成「市」。
        let p = preedit(&press(&mut c, "t;3")).clone();
        assert_eq!(p.text(), "市場好");
        assert_eq!(p.cursor, 2);
        assert_eq!(c.key(Key::Enter)[0], Effect::Commit("市場好".into()));
    }

    #[test]
    fn cursor_moves_within_bounds() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "su3cl3");
        assert_eq!(preedit(&c.key(Key::Right)).cursor, 2, "already at the end");
        assert_eq!(preedit(&c.key(Key::Home)).cursor, 0);
        assert_eq!(preedit(&c.key(Key::Left)).cursor, 0, "already at the start");
        assert_eq!(preedit(&c.key(Key::Right)).cursor, 1);
        assert_eq!(preedit(&c.key(Key::End)).cursor, 2);
    }

    #[test]
    fn arrows_do_not_move_half_typed_symbols() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "su3c");
        for key in [Key::Left, Key::Home] {
            let p = preedit(&c.key(key)).clone();
            assert_eq!((p.cursor, p.pending.as_str()), (1, "ㄏ"), "{key:?}");
        }
    }

    #[test]
    fn backspace_and_delete_work_at_the_cursor() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "g4t;3cl3");
        c.key(Key::Left);
        // 游標在「場」之後：退格刪「場」，「市」回到「是」。
        let p = preedit(&c.key(Key::Backspace)).clone();
        assert_eq!((p.text().as_str(), p.cursor), ("是好", 1));
        // Delete 刪游標後的「好」。
        let p = preedit(&c.key(Key::Delete)).clone();
        assert_eq!((p.text().as_str(), p.cursor), ("是", 1));
        // 游標在尾端時 Delete 沒有作用，但組字區非空，按鍵仍被吞下。
        assert_eq!(preedit(&c.key(Key::Delete)).text(), "是");
        // 游標在最前面時退格沒有作用。
        c.key(Key::Home);
        assert_eq!(preedit(&c.key(Key::Backspace)).text(), "是");
    }

    #[test]
    fn backspace_removes_pending_symbols_before_syllables_mid_sentence() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "su3cl3");
        c.key(Key::Left);
        press(&mut c, "g");
        let p = preedit(&c.key(Key::Backspace)).clone();
        assert_eq!(
            (p.text().as_str(), p.pending.as_str(), p.cursor),
            ("你好", "", 1)
        );
        let p = preedit(&c.key(Key::Backspace)).clone();
        assert_eq!((p.text().as_str(), p.cursor), ("好", 0));
    }

    #[test]
    fn esc_does_not_commit_anything() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "su3cl3");
        c.key(Key::Left);
        assert_eq!(c.key(Key::Esc), [Effect::Preedit(Preedit::default())]);
        // 清空後游標回到起點，再打字從頭開始。
        assert_eq!(preedit(&press(&mut c, "g4")).cursor, 1);
    }

    #[test]
    fn overflow_with_the_cursor_in_the_middle() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        for _ in 0..MAX_SYLLABLES {
            press(&mut c, "g4");
        }
        c.key(Key::Home);
        c.key(Key::Right);
        let effects = press(&mut c, "su3");
        // 最前面的「是」被送出；剛打的「你」仍在游標前。
        assert_eq!(effects[0], Effect::Commit("是".into()));
        let p = preedit(&effects);
        assert_eq!(p.cursor, 1);
        assert_eq!(
            p.segments.iter().map(|s| s.syllables).sum::<usize>(),
            MAX_SYLLABLES
        );
        assert!(p.text().starts_with('你'), "{}", p.text());
    }

    #[test]
    fn down_at_the_end_lists_words_ending_there_longest_first() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "su3cl3");
        let effects = c.key(Key::Down);
        let list = candidates(&effects).expect("candidate window opens");
        assert_eq!(texts(list), ["你好", "好"]);
        assert_eq!((list.items[0].start, list.items[0].syllables), (0, 2));
        assert_eq!((list.items[1].start, list.items[1].syllables), (1, 1));
        assert_eq!(list.selected, 0);
    }

    #[test]
    fn down_mid_sentence_lists_words_starting_at_the_cursor() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "su3cl3");
        c.key(Key::Home);
        let list = candidates(&c.key(Key::Down)).unwrap().clone();
        assert_eq!(texts(&list), ["你好", "你"]);
        assert!(list.items.iter().all(|x| x.start == 0));
    }

    /// 「市場」的候選：畫面上的「市」，再來是接「場」時最合適的，不是單獨最常見的。
    #[test]
    fn candidates_after_the_shown_one_follow_the_sentence() {
        let mut b = DictBuilder::new();
        let p = Variant::Primary;
        for (text, score) in [("是", -1.5), ("市", -3.5), ("試", -3.6), ("事", -2.0)] {
            b.add_phrase(text, &syl("ㄕˋ"), score, p);
        }
        b.add_phrase("場", &syl("ㄔㄤˇ"), -3.0, p);
        b.add_phrase("視場", &syl("ㄕˋ ㄔㄤˇ"), -6.0, p);
        b.add_bigram("市", "場", -0.2);
        b.add_bigram("試", "場", -0.6);
        let bytes = b.build();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "g4t;3");
        c.key(Key::Home);
        let list = candidates(&c.key(Key::Down)).unwrap().clone();
        assert_eq!(texts(&list), ["市", "試", "是", "視場", "事"]);
        // 選了之後再打開，排第一的是剛選的，其他的照樣找得到。
        c.key(Key::Char('2'));
        c.key(Key::Home);
        let list = candidates(&c.key(Key::Down)).unwrap().clone();
        assert_eq!(texts(&list), ["試", "市", "是", "視場", "事"]);
    }

    /// 長詞也照分數排，不一定在前；選了畫面不會變的排在第一頁最後。
    #[test]
    fn a_long_word_is_listed_by_how_well_it_fits() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "su3cl3");
        c.key(Key::Home);
        let list = candidates(&c.key(Key::Down)).unwrap().clone();
        assert_eq!(list.items[0].text, "你好");
        assert_eq!(list.items.last().unwrap().text, "你");
    }

    #[test]
    fn the_reranker_orders_the_candidates_after_the_shown_one() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap())
            .with_reranker(Arc::new(OrderingReranker));
        press(&mut c, "g4");
        let list = candidates(&c.key(Key::Down)).unwrap().clone();
        assert_eq!(&texts(&list)[..4], ["是", "世", "事", "市"]);
    }

    /// 只認得候選窗的重排器：前三名倒過來，其他不提。
    #[derive(Debug)]
    struct OrderingReranker;

    impl Reranker for OrderingReranker {
        fn n_best(&self) -> usize {
            10
        }

        fn rerank(&self, _: &str, _: &[crate::decoder::Hypothesis]) -> Option<usize> {
            None
        }

        fn order(&self, _: &str, _: &[crate::decoder::Hypothesis]) -> Option<Vec<usize>> {
            Some(vec![2, 1, 0])
        }
    }

    #[test]
    fn same_length_candidates_are_ordered_by_score() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "g4");
        let list = candidates(&c.key(Key::Down)).unwrap().clone();
        assert_eq!(&texts(&list)[..4], ["是", "市", "事", "世"]);
        assert_eq!(list.items.len(), 14);
    }

    #[test]
    fn choosing_pins_the_word_and_moves_the_cursor_past_it() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        assert_eq!(preedit(&press(&mut c, "g4t;3")).text(), "市場");
        c.key(Key::Home);
        c.key(Key::Down);
        // 數字鍵 2 選「是」：固定在第一段，即使「市場」的 bigram 較強也不會被改回去。
        let effects = c.key(Key::Char('2'));
        assert!(candidates(&effects).is_none());
        assert!(effects.contains(&Effect::HideCandidates));
        let p = preedit(&effects).clone();
        assert_eq!(p.text(), "是場");
        assert_eq!(p.cursor, 1, "cursor moves to the next segment");
        assert!(p.segments[0].pinned);
        assert!(!p.segments[1].pinned);
        // 之後再打字，固定的段落不變。
        c.key(Key::End);
        let p = preedit(&press(&mut c, "cl3")).clone();
        assert_eq!(p.text(), "是場好");
        assert!(p.segments[0].pinned);
        assert_eq!(c.key(Key::Enter)[0], Effect::Commit("是場好".into()));
    }

    #[test]
    fn space_and_page_keys_turn_pages_without_wrapping() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "g4");
        let list = candidates(&c.key(Key::Down)).unwrap().clone();
        assert_eq!((list.page(), list.page_count()), (0, 2));
        assert_eq!(list.page_items().len(), 10);
        assert!(list.has_next_page() && !list.has_previous_page());

        // 候選窗開著時，空白鍵是翻頁，不是第一聲。
        let list = candidates(&c.key(Key::Space)).unwrap().clone();
        assert_eq!((list.page(), list.selected), (1, 10));
        assert_eq!(list.page_items().len(), 4);
        assert_eq!(
            preedit(&c.key(Key::Space)).text(),
            "是",
            "still one syllable"
        );
        let list = candidates(&c.key(Key::PageDown)).unwrap().clone();
        assert_eq!(list.page(), 1, "no wrap past the last page");
        let list = candidates(&c.key(Key::PageUp)).unwrap().clone();
        assert_eq!((list.page(), list.selected), (0, 0));
        let list = candidates(&c.key(Key::PageUp)).unwrap().clone();
        assert_eq!(list.page(), 0, "no wrap before the first page");
    }

    #[test]
    fn digits_pick_from_the_current_page() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        // 第一頁按 0 選第 10 個；第二頁按 1 選第 11 個。
        let mut c = Composer::new(dict);
        press(&mut c, "g4");
        c.key(Key::Down);
        assert_eq!(preedit(&c.key(Key::Char('0'))).text(), "適");
        let mut c = Composer::new(dict);
        press(&mut c, "g4");
        c.key(Key::Down);
        c.key(Key::Space);
        assert_eq!(preedit(&c.key(Key::Char('1'))).text(), "釋");
        // 這一頁沒有的數字：不做事，候選窗維持開著。
        let mut c = Composer::new(dict);
        press(&mut c, "g4");
        c.key(Key::Down);
        c.key(Key::Space);
        let effects = c.key(Key::Char('9'));
        assert!(candidates(&effects).is_some());
        assert_eq!(preedit(&effects).text(), "是");
    }

    #[test]
    fn arrows_move_the_selection_and_enter_picks_it() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "g4");
        c.key(Key::Down);
        assert_eq!(
            candidates(&c.key(Key::Left)).unwrap().selected,
            0,
            "stays at the first"
        );
        c.key(Key::Right);
        c.key(Key::Down);
        assert_eq!(candidates(&c.key(Key::Up)).unwrap().selected, 1);
        // 跨頁移動：選取到第二頁時目前頁跟著換。
        for _ in 0..10 {
            c.key(Key::Right);
        }
        assert_eq!(candidates(&c.key(Key::Right)).unwrap().page(), 1);
        for _ in 0..10 {
            c.key(Key::Right);
        }
        assert_eq!(
            candidates(&c.key(Key::Right)).unwrap().selected,
            13,
            "stays at the last"
        );
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "g4");
        c.key(Key::Down);
        c.key(Key::Right);
        assert_eq!(preedit(&c.key(Key::Enter)).text(), "市");
    }

    #[test]
    fn esc_closes_the_window_and_keeps_the_composition() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "su3cl3");
        c.key(Key::Down);
        let effects = c.key(Key::Esc);
        assert!(candidates(&effects).is_none());
        assert_eq!(effects.last(), Some(&Effect::HideCandidates));
        assert_eq!(preedit(&effects).text(), "你好");
        // 再按一次 Esc 才清空組字區。
        assert!(preedit(&c.key(Key::Esc)).is_empty());
    }

    #[test]
    fn other_keys_close_the_window_then_act_normally() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "su3cl3");
        c.key(Key::Down);
        let effects = c.key(Key::Char('g'));
        assert!(effects.contains(&Effect::HideCandidates));
        assert_eq!(preedit(&effects).pending, "ㄕ");
        // 候選窗關著時，HideCandidates 不會重複出現。
        assert!(!press(&mut c, "4").contains(&Effect::HideCandidates));
    }

    #[test]
    fn down_while_typing_a_syllable_does_nothing() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "su3c");
        assert!(candidates(&c.key(Key::Down)).is_none());
    }

    #[test]
    fn tab_cycles_whole_sentences_and_keeps_pins() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "g4t;3");
        let mut seen = vec![preedit(&c.key(Key::Tab)).text()];
        assert_ne!(seen[0], "市場", "Tab shows a different sentence");
        for _ in 0..20 {
            seen.push(preedit(&c.key(Key::Tab)).text());
        }
        assert!(
            seen.contains(&"市場".to_string()),
            "cycles back to the best"
        );
        // Enter 送出目前顯示的那一句。
        let shown = preedit(&c.key(Key::Tab)).text();
        assert_eq!(c.key(Key::Enter)[0], Effect::Commit(shown));

        // 固定「是」之後，Tab 只換其他段。
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "g4t;3");
        c.key(Key::Home);
        c.key(Key::Down);
        c.key(Key::Char('2'));
        for _ in 0..5 {
            assert!(preedit(&c.key(Key::Tab)).text().starts_with('是'));
        }
    }

    #[test]
    fn editing_inside_a_pinned_word_releases_it() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "su3cl3");
        c.key(Key::Down);
        c.key(Key::Char('1')); // 固定「你好」
        assert!(preedit(&c.key(Key::Left)).segments[0].pinned);
        // 游標在「你好」中間，插入一個音節：固定解除。
        let p = preedit(&press(&mut c, "g4")).clone();
        assert!(p.segments.iter().all(|s| !s.pinned), "{p:?}");
    }

    #[test]
    fn overflow_commits_the_first_segment() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        for _ in 0..MAX_SYLLABLES {
            press(&mut c, "g4");
        }
        let effects = press(&mut c, "g4");
        assert!(matches!(&effects[0], Effect::Commit(t) if t == "是"));
        assert_eq!(preedit(&effects).cursor, MAX_SYLLABLES);
    }

    fn shift(c: char) -> KeyEvent {
        KeyEvent {
            shift: true,
            ..KeyEvent::plain(Key::Char(c))
        }
    }

    #[test]
    fn shift_letter_in_chinese_mode_inserts_lowercase_into_preedit() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        // 空組字區也會進組字區，插入小寫英文字母。
        assert!(c.accepts(shift('a')));
        let p = preedit(&c.key(shift('a'))).clone();
        assert_eq!((p.text().as_str(), p.cursor), ("a", 1));
        // 接著打中文再插 Shift+字母，Enter 一起送出。
        press(&mut c, "su3");
        let p = preedit(&c.key(shift('z'))).clone();
        assert_eq!((p.text().as_str(), p.cursor), ("a你z", 3));
        assert_eq!(c.key(Key::Enter)[0], Effect::Commit("a你z".into()));
    }

    #[test]
    fn shift_punctuation_commits_preedit_and_fullwidth_punctuation() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());

        // 空組字區直接送出對應的全形標點。
        let expected = [
            (',', '，'),
            ('.', '。'),
            ('/', '？'),
            ('1', '！'),
            (';', '：'),
            ('\'', '、'),
            ('[', '「'),
            (']', '」'),
            ('\\', '；'),
            ('9', '（'),
            ('0', '）'),
            ('-', '—'),
            ('`', '～'),
        ];
        for (key, punct) in expected {
            assert!(c.accepts(shift(key)), "should accept Shift+{key}");
            let effects = c.key(shift(key));
            assert_eq!(effects[0], Effect::Commit(punct.to_string()), "Shift+{key}");
            assert!(c.is_empty());
        }

        // 有組字區時連同組字區一起送出，並清空組字區。
        press(&mut c, "su3cl3");
        let effects = c.key(shift('1'));
        assert_eq!(effects[0], Effect::Commit("你好！".into()));
        assert!(c.is_empty());

        // 候選窗開著時也會關掉並送出。
        press(&mut c, "su3cl3");
        c.key(Key::Down);
        let effects = c.key(shift('.'));
        assert_eq!(effects[0], Effect::Commit("你好。".into()));
        assert!(effects.contains(&Effect::HideCandidates));
        assert!(c.is_empty());
    }

    #[test]
    fn halfwidth_punctuation_setting_only_changes_marks_with_ascii_forms() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        let half = |key| KeyEvent {
            halfwidth_punctuation: true,
            ..shift(key)
        };
        let expected = [
            ('/', '?'),
            ('1', '!'),
            (';', ':'),
            ('\\', ';'),
            ('9', '('),
            ('0', ')'),
            (',', '，'),
            ('.', '。'),
            ('\'', '、'),
            ('[', '「'),
            (']', '」'),
            ('-', '—'),
            ('`', '～'),
        ];
        for (key, punct) in expected {
            // 全形英數不影響標點。
            for fullwidth in [false, true] {
                let event = KeyEvent {
                    fullwidth,
                    ..half(key)
                };
                assert!(c.accepts(event), "should accept Shift+{key}");
                assert_eq!(
                    c.key(event)[0],
                    Effect::Commit(punct.to_string()),
                    "Shift+{key}, fullwidth {fullwidth}"
                );
            }
        }

        // 有組字區時照樣連同組字區一起送出。
        press(&mut c, "su3cl3");
        assert_eq!(c.key(half(';'))[0], Effect::Commit("你好:".into()));
        assert!(c.is_empty());

        // 英文模式不受影響：半形交還宿主，全形英數照樣出全形。
        let english = KeyEvent {
            english: true,
            ..half(';')
        };
        assert_eq!(c.key(english), [Effect::PassThrough]);
        let english_full = KeyEvent {
            fullwidth: true,
            ..english
        };
        assert_eq!(c.key(english_full)[0], Effect::Commit("：".into()));
    }

    #[test]
    fn fullwidth_mode_converts_latin_and_shift_letters() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());

        // 英文模式 + 全形 + 空組字區：直接送出全形字元（不交還宿主）。
        let fw_a = KeyEvent {
            english: true,
            fullwidth: true,
            ..KeyEvent::plain(Key::Char('a'))
        };
        assert!(c.accepts(fw_a));
        assert_eq!(c.key(fw_a)[0], Effect::Commit("ａ".into()));

        let fw_upper = KeyEvent {
            english: true,
            shift: true,
            fullwidth: true,
            ..KeyEvent::plain(Key::Char('a'))
        };
        assert_eq!(c.key(fw_upper)[0], Effect::Commit("Ａ".into()));

        let fw_digit = KeyEvent {
            english: true,
            fullwidth: true,
            ..KeyEvent::plain(Key::Char('5'))
        };
        assert_eq!(c.key(fw_digit)[0], Effect::Commit("５".into()));

        let fw_space = KeyEvent {
            english: true,
            fullwidth: true,
            ..KeyEvent::plain(Key::Space)
        };
        assert_eq!(c.key(fw_space)[0], Effect::Commit("\u{3000}".into()));

        // 有組字區時，英文全形與中文 Shift+字母都插入全形字元。
        press(&mut c, "su3");
        let fw_shift_z = KeyEvent {
            shift: true,
            fullwidth: true,
            ..KeyEvent::plain(Key::Char('z'))
        };
        assert_eq!(preedit(&c.key(fw_shift_z)).text(), "你ｚ");
        let fw_caps_b = KeyEvent {
            caps_lock: true,
            fullwidth: true,
            ..KeyEvent::plain(Key::Char('b'))
        };
        assert_eq!(preedit(&c.key(fw_caps_b)).text(), "你ｚＢ");
        assert_eq!(c.key(Key::Enter)[0], Effect::Commit("你ｚＢ".into()));
    }

    fn bundled_symbols() -> Arc<SymbolTable> {
        Arc::new(SymbolTable::parse(include_str!("../../../data/symbols.txt")).unwrap())
    }

    #[test]
    fn backtick_opens_symbol_categories_and_inserts_into_preedit() {
        let bytes = dict_bytes();
        let mut c =
            Composer::with_symbols(BaseDict::from_bytes(&bytes).unwrap(), bundled_symbols());

        // 空組字區按 ` 開啟分類層。
        assert!(c.accepts(Key::Char('`')));
        let effects = c.key(Key::Char('`'));
        let list = candidates(&effects).unwrap().clone();
        assert_eq!(list.layout, CandidateLayout::SymbolCategories);
        assert_eq!(list.items[2].text, "箭頭");
        assert_eq!(list.items[2].hint, "→←↑");

        // 按 3 進入「箭頭」符號層（每列 10 格）。
        let effects = c.key(Key::Char('3'));
        let list = candidates(&effects).unwrap().clone();
        assert_eq!(
            list.layout,
            CandidateLayout::SymbolGrid {
                title: "箭頭".into()
            }
        );
        assert_eq!(list.items[0].text, "→");
        assert_eq!(list.items[9].text, "⇔");
        assert!(list.has_next_page());

        // 按 0 選第 10 個符號插入組字區並關閉符號表。
        let effects = c.key(Key::Char('0'));
        assert!(effects.contains(&Effect::HideCandidates));
        assert_eq!(preedit(&effects).text(), "⇔");

        // 接著打中文再插一個符號，按 Enter 一起送出。
        press(&mut c, "su3");
        c.key(Key::Char('`'));
        c.key(Key::Char('3'));
        c.key(Key::PageDown);
        let effects = c.key(Key::Char('1'));
        assert_eq!(preedit(&effects).text(), "⇔你⇐");
        assert_eq!(c.key(Key::Enter)[0], Effect::Commit("⇔你⇐".into()));
    }

    #[test]
    fn esc_returns_from_symbol_grid_to_categories_then_closes() {
        let bytes = dict_bytes();
        let mut c =
            Composer::with_symbols(BaseDict::from_bytes(&bytes).unwrap(), bundled_symbols());
        c.key(Key::Char('`'));
        c.key(Key::Char('3')); // 進入「箭頭」

        // 第一次 Esc 回到分類層，維持選取「箭頭」，不關候選窗。
        let effects = c.key(Key::Esc);
        assert!(!effects.contains(&Effect::HideCandidates));
        let list = candidates(&effects).unwrap();
        assert_eq!(list.layout, CandidateLayout::SymbolCategories);
        assert_eq!(list.selected, 2);

        // 第二次 Esc 才關閉符號表。
        let effects = c.key(Key::Esc);
        assert!(effects.contains(&Effect::HideCandidates));
        assert!(candidates(&effects).is_none());
        assert!(c.is_empty());
    }

    #[test]
    fn accepts_agrees_with_key_when_symbol_table_is_loaded() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let symbols = bundled_symbols();
        let keys = [
            Key::Char('`'),
            Key::Char('1'),
            Key::Char('a'),
            Key::Char(','),
            Key::Space,
            Key::Enter,
            Key::Esc,
            Key::PageDown,
        ];
        // 三種符號表狀態：未開、分類層、符號層。
        for setup in ["", "`", "`3"] {
            for &key in &keys {
                for mods in 0..=255u8 {
                    let event = KeyEvent {
                        key,
                        shift: mods & 1 != 0,
                        ctrl: mods & 2 != 0,
                        alt: mods & 4 != 0,
                        caps_lock: mods & 8 != 0,
                        english: mods & 16 != 0,
                        fullwidth: mods & 32 != 0,
                        halfwidth_punctuation: mods & 64 != 0,
                        strict_tones: mods & 128 != 0,
                        ..KeyEvent::plain(key)
                    };
                    let mut c = Composer::with_symbols(dict, Arc::clone(&symbols));
                    for ch in setup.chars() {
                        c.key(Key::Char(ch));
                    }
                    let accepted = c.accepts(event);
                    let passed = c.key(event) == [Effect::PassThrough];
                    assert_eq!(accepted, !passed, "setup {setup:?}, {event:?}");
                }
            }
        }
    }

    fn user_dict_fixture_bytes() -> Vec<u8> {
        let mut b = DictBuilder::new();
        let p = Variant::Primary;
        // 版本 vs 坂本（同音雙字詞）
        b.add_phrase("版", &syl("ㄅㄢˇ"), -3.5, p);
        b.add_phrase("坂", &syl("ㄅㄢˇ"), -5.2, p);
        b.add_phrase("本", &syl("ㄅㄣˇ"), -3.0, p);
        b.add_phrase("版本", &syl("ㄅㄢˇ ㄅㄣˇ"), -3.8, p);
        b.add_phrase("坂本", &syl("ㄅㄢˇ ㄅㄣˇ"), -5.5, p);
        // 基礎詞庫沒有「欣酷音」，只有單字
        b.add_phrase("欣", &syl("ㄒㄧㄣ"), -2.8, p);
        b.add_phrase("心", &syl("ㄒㄧㄣ"), -2.6, p);
        b.add_phrase("酷", &syl("ㄎㄨˋ"), -4.5, p);
        b.add_phrase("庫", &syl("ㄎㄨˋ"), -3.8, p);
        b.add_phrase("音", &syl("ㄧㄣ"), -3.2, p);
        b.add_phrase("因", &syl("ㄧㄣ"), -2.9, p);
        // 不含使用者詞的測試句（含 bigram 與常用詞）
        b.add_phrase("今", &syl("ㄐㄧㄣ"), -3.0, p);
        b.add_phrase("天", &syl("ㄊㄧㄢ"), -2.8, p);
        b.add_phrase("今天", &syl("ㄐㄧㄣ ㄊㄧㄢ"), -3.2, p);
        b.add_phrase("你", &syl("ㄋㄧˇ"), -2.5, p);
        b.add_phrase("好", &syl("ㄏㄠˇ"), -2.4, p);
        b.add_phrase("你好", &syl("ㄋㄧˇ ㄏㄠˇ"), -4.0, p);
        b.add_phrase("是", &syl("ㄕˋ"), -1.5, p);
        b.add_phrase("市", &syl("ㄕˋ"), -3.5, p);
        b.add_phrase("場", &syl("ㄔㄤˇ"), -3.0, p);
        b.add_bigram("市", "場", -0.3);
        b.add_bigram("今天", "版本", -0.8);
        b.build()
    }

    fn ctrl_char(c: char) -> KeyEvent {
        KeyEvent {
            ctrl: true,
            ..KeyEvent::plain(Key::Char(c))
        }
    }

    fn shift_delete() -> KeyEvent {
        KeyEvent {
            shift: true,
            ..KeyEvent::plain(Key::Delete)
        }
    }

    #[test]
    fn added_user_phrase_ranks_ahead_of_homophone_base_phrase() {
        let bytes = user_dict_fixture_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let user = Arc::new(crate::user_dict::MemoryUserDict::new());
        let mut c = Composer::new(dict).with_user_dict(user);

        // ㄅㄢˇ(103) ㄅㄣˇ(1p3)：基礎模型首選為「版本」。
        let eff = press(&mut c, "1031p3");
        assert_eq!(preedit(&eff).text(), "版本");

        // 選第二個候選「坂本」，再用 Ctrl+2 加入使用者詞庫。
        c.key(Key::Down);
        let eff = c.key(Key::Char('2'));
        assert_eq!(preedit(&eff).text(), "坂本");
        let eff = c.key(ctrl_char('2'));
        assert_eq!(preedit(&eff).text(), "坂本");
        c.key(Key::Enter);

        // 重新輸入 ㄅㄢˇ ㄅㄣˇ：「坂本」成為首選且排在候選最前。
        let eff = press(&mut c, "1031p3");
        assert_eq!(preedit(&eff).text(), "坂本");
        let eff = c.key(Key::Down);
        assert_eq!(texts(candidates(&eff).unwrap())[0], "坂本");
    }

    #[test]
    fn adding_novel_user_phrase_does_not_alter_unrelated_sentences() {
        let bytes = user_dict_fixture_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let user = Arc::new(crate::user_dict::MemoryUserDict::new());
        let mut c = Composer::new(dict).with_user_dict(Arc::clone(&user) as Arc<dyn UserDict>);

        // 記錄加詞前的測試句解碼結果（含 bigram 強脈絡「今天版本」）。
        let sentences = ["rup wu0 1031p3", "su3cl3", "g4t;3"];
        let run_all = |c: &mut Composer<BaseDict<'_>>| -> Vec<String> {
            sentences
                .iter()
                .map(|keys| {
                    let mut last = Vec::new();
                    for ch in keys.chars() {
                        last = if ch == ' ' {
                            c.key(Key::Space)
                        } else {
                            c.key(Key::Char(ch))
                        };
                    }
                    let text = preedit(&last).text();
                    c.reset();
                    text
                })
                .collect()
        };
        let before = run_all(&mut c);
        assert_eq!(before, ["今天版本", "你好", "市場"]);

        // 1) 加入同音詞「坂本」與跨詞界重疊音節詞「天版」：
        //    單獨打 ㄅㄢˇ ㄅㄣˇ 會出「坂本」，但因加分有上限（ADR 0006），
        //    在強 bigram 脈絡「今天版本」中不會把常用詞改錯成「今天坂本」或「今／天版／本」。
        user.add_phrase(&syl("ㄅㄢˇ ㄅㄣˇ"), "坂本");
        user.add_phrase(&syl("ㄊㄧㄢ ㄅㄢˇ"), "天版");
        assert_eq!(preedit(&press(&mut c, "1031p3")).text(), "坂本");
        c.reset();

        // 2) 組出基礎詞庫沒有的 3 字詞「欣酷音」（ㄒㄧㄣ vup、ㄎㄨˋ dj4、ㄧㄣ up）並以 Ctrl+3 加入。
        c.key(Key::Char('v'));
        c.key(Key::Char('u'));
        c.key(Key::Char('p'));
        c.key(Key::Space);
        c.key(Key::Down);
        c.key(Key::Char('2')); // 欣
        c.key(Key::Char('d'));
        c.key(Key::Char('j'));
        c.key(Key::Char('4'));
        c.key(Key::Down);
        c.key(Key::Char('2')); // 酷
        c.key(Key::Char('u'));
        c.key(Key::Char('p'));
        c.key(Key::Space);
        c.key(Key::Down);
        c.key(Key::Char('2')); // 音
        let eff = c.key(ctrl_char('3'));
        assert_eq!(preedit(&eff).text(), "欣酷音");
        c.key(Key::Enter);

        // 再次輸入 ㄒㄧㄣ ㄎㄨˋ ㄧㄣ：直接出「欣酷音」。
        let mut last = Vec::new();
        for ch in "vup dj4up ".chars() {
            last = if ch == ' ' {
                c.key(Key::Space)
            } else {
                c.key(Key::Char(ch))
            };
        }
        assert_eq!(preedit(&last).text(), "欣酷音");
        c.reset();

        // 所有測試句結果維持不變（包含重疊音節的強脈絡「今天版本」，上限確實生效）。
        assert_eq!(run_all(&mut c), before);
    }

    #[test]
    fn shift_delete_removes_a_word_the_user_added() {
        let bytes = user_dict_fixture_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let user = Arc::new(crate::user_dict::MemoryUserDict::new());
        let mut c = Composer::new(dict).with_user_dict(user);

        // 加入使用者詞「坂本」，確認成為首選。
        press(&mut c, "1031p3");
        c.key(Key::Down);
        c.key(Key::Char('2'));
        c.key(ctrl_char('2'));
        c.key(Key::Enter);

        let eff = press(&mut c, "1031p3");
        assert_eq!(preedit(&eff).text(), "坂本");

        // 開候選窗按 Shift+Delete 刪除使用者詞「坂本」：恢復基礎首選「版本」。
        c.key(Key::Down);
        let eff = c.key(shift_delete());
        assert_eq!(preedit(&eff).text(), "版本");
        assert_eq!(texts(candidates(&eff).unwrap())[0], "版本");
    }

    #[test]
    fn a_rejected_first_choice_is_not_chosen_again() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, _) = learning_composer(&bytes);
        press(&mut c, "rup wu0 1031p3");
        let before = candidates(&c.key(Key::Down)).unwrap().clone();
        assert_eq!(texts(&before)[..2], ["版本", "坂本"]);
        // 組字區立刻換成新的首選；被壓低的詞留在原位，選取移到下一個。
        let eff = c.key(shift_delete());
        assert_eq!(preedit(&eff).text(), "今天坂本");
        let after = candidates(&eff).unwrap();
        assert_eq!(texts(after), texts(&before));
        assert_eq!(after.selected, 1);
        let demoted: Vec<bool> = after.items.iter().map(|c| c.demoted).collect();
        assert!(demoted[0] && !demoted[1..].contains(&true));
        c.reset();

        // 下次同一句的首選也不同，但詞還在清單裡、選得到。
        let eff = press(&mut c, "rup wu0 1031p3");
        assert_eq!(preedit(&eff).text(), "今天坂本");
        let list = candidates(&c.key(Key::Down)).unwrap().clone();
        assert_eq!(texts(&list)[..2], ["坂本", "版本"]);
    }

    #[test]
    fn rejecting_a_word_with_little_context_takes_two_tries_to_stick() {
        let bytes = user_dict_fixture_bytes();
        // 句首，以及接在單字「你」之後：按的那一句立刻換，之後要按過兩次才算數。
        for (keys, usual, instead) in [
            ("1031p3", "版本", "坂本"),
            ("su31031p3", "你版本", "你坂本"),
        ] {
            let (mut c, _) = learning_composer(&bytes);
            assert_eq!(preedit(&reject_first(&mut c, keys)).text(), instead);
            c.reset();
            assert_eq!(type_text(&mut c, keys), usual);
            assert_eq!(preedit(&reject_first(&mut c, keys)).text(), instead);
            c.reset();
            assert_eq!(type_text(&mut c, keys), instead);
        }
    }

    #[test]
    fn rejecting_a_character_with_little_context_only_changes_this_sentence() {
        let bytes = user_dict_fixture_bytes();
        // 不要「他」的下一句可能就要「他」：按幾次都不影響之後的句子。
        for (keys, usual, instead) in [("g4", "是", "市"), ("su3g4", "你是", "你市")] {
            let (mut c, _) = learning_composer(&bytes);
            for _ in 0..4 {
                assert_eq!(preedit(&reject_first(&mut c, keys)).text(), instead);
                c.reset();
            }
            assert_eq!(type_text(&mut c, keys), usual);
        }
    }

    #[test]
    fn the_notice_says_whether_later_sentences_change_too() {
        let bytes = user_dict_fixture_bytes();
        let version = || "版本".to_owned();
        // 前文夠：按一次就記住。
        let (mut c, _) = learning_composer(&bytes);
        let eff = reject_first(&mut c, "rup wu0 1031p3");
        assert_eq!(notice(&eff), Some(&Notice::Rejected(version())));
        // 句首的詞：第一次只有這一句，第二次才記住。
        let (mut c, _) = learning_composer(&bytes);
        let eff = reject_first(&mut c, "1031p3");
        assert_eq!(notice(&eff), Some(&Notice::RejectedHere(version())));
        c.reset();
        let eff = reject_first(&mut c, "1031p3");
        assert_eq!(notice(&eff), Some(&Notice::Rejected(version())));
        // 句首的單字：永遠只有這一句。
        for _ in 0..3 {
            c.reset();
            let eff = reject_first(&mut c, "g4");
            assert_eq!(notice(&eff), Some(&Notice::RejectedHere("是".into())));
        }
        // 學錯的詞：取消加分就不再是首選，之後也算數。
        let (mut c, _) = learning_composer(&bytes);
        pick(&mut c, "1031p3", '2');
        c.key(Key::Enter);
        let eff = reject_first(&mut c, "1031p3");
        assert_eq!(notice(&eff), Some(&Notice::Rejected("坂本".into())));
    }

    #[test]
    fn rejecting_both_homophones_leaves_the_usual_order() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, _) = learning_composer(&bytes);
        let keys = "rup wu0 1031p3";
        for rejected in ["今天版本", "今天坂本"] {
            assert_eq!(type_text(&mut c, keys), rejected);
            reject_first(&mut c, keys);
            c.reset();
        }
        assert_eq!(
            type_text(&mut c, keys),
            "今天版本",
            "it depends on the sentence"
        );
    }

    #[test]
    fn a_rejection_for_this_sentence_ends_with_the_composition() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, _) = learning_composer(&bytes);
        reject_first(&mut c, "g4");
        c.key(Key::Esc);
        c.key(Key::Backspace);
        assert!(c.is_empty());
        assert_eq!(type_text(&mut c, "g4"), "是");
    }

    #[test]
    fn a_reconverted_word_can_be_rejected() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, _) = learning_composer(&bytes);
        let keys = "rup wu0 1031p3";
        press(&mut c, keys);
        c.key(Key::Enter);
        // 放回來的詞是固定住的，仍然可以說「別再這樣選」。
        assert!(!c.reconvert("今天版本").is_empty());
        c.key(Key::Down);
        let eff = c.key(shift_delete());
        assert_eq!(notice(&eff), Some(&Notice::Rejected("版本".into())));
        assert_eq!(preedit(&eff).text(), "今天坂本");
        c.reset();
        assert_eq!(type_text(&mut c, keys), "今天坂本");
    }

    /// 測試用主題詞庫：格式沿用使用者詞庫（ADR 0012），唯讀。
    fn test_pack(words: &[(&str, &str)]) -> Arc<crate::user_dict::UserDictData> {
        let mut data = crate::user_dict::UserDictData::new();
        for (zhuyin, text) in words {
            data.insert_added(syl(zhuyin), (*text).to_owned());
        }
        Arc::new(data)
    }

    /// 打一串大千按鍵（空白是第一聲），回傳組字區文字並清空。
    fn type_text(c: &mut Composer<BaseDict<'_>>, keys: &str) -> String {
        let mut last = Vec::new();
        for ch in keys.chars() {
            last = if ch == ' ' {
                c.key(Key::Space)
            } else {
                c.key(Key::Char(ch))
            };
        }
        let text = preedit(&last).text();
        c.reset();
        text
    }

    #[test]
    fn phrase_pack_words_type_out_only_while_the_pack_is_on() {
        // 「欣酷音」與「坂今」在基礎模型裡沒有同音詞：開啟主題詞庫後直接是首選，關閉後恢復原狀。
        let bytes = user_dict_fixture_bytes();
        let pack = test_pack(&[("ㄒㄧㄣ ㄎㄨˋ ㄧㄣ", "欣酷音"), ("ㄅㄢˇ ㄐㄧㄣ", "坂今")]);
        let off = || Composer::new(BaseDict::from_bytes(&bytes).unwrap());

        let mut on = off().with_phrase_pack(pack);
        assert_eq!(type_text(&mut on, "vup dj4up "), "欣酷音");
        assert_eq!(type_text(&mut on, "103rup "), "坂今");

        assert_eq!(type_text(&mut off(), "vup dj4up "), "心庫因");
        assert_eq!(type_text(&mut off(), "103rup "), "版今");
    }

    #[test]
    fn phrase_pack_word_yields_to_a_clearly_more_common_homophone() {
        let bytes = user_dict_fixture_bytes();
        // 「坂本」在基礎模型裡有但罕用，「阪本」基礎模型沒有；兩者都不能搶走常用的「版本」。
        let pack = test_pack(&[("ㄅㄢˇ ㄅㄣˇ", "坂本"), ("ㄅㄢˇ ㄅㄣˇ", "阪本")]);
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap()).with_phrase_pack(pack);

        let eff = press(&mut c, "1031p3");
        assert_eq!(preedit(&eff).text(), "版本");
        let eff = c.key(Key::Down);
        let list = texts(candidates(&eff).unwrap());
        assert_eq!(list[0], "版本");
        assert!(list.contains(&"坂本") && list.contains(&"阪本"), "{list:?}");
    }

    #[test]
    fn phrase_pack_word_beats_a_homophone_of_similar_frequency() {
        let mut b = DictBuilder::new();
        let p = Variant::Primary;
        b.add_phrase("版", &syl("ㄅㄢˇ"), -3.5, p);
        b.add_phrase("本", &syl("ㄅㄣˇ"), -3.0, p);
        b.add_phrase("板本", &syl("ㄅㄢˇ ㄅㄣˇ"), -7.2, p);
        b.add_phrase("坂本", &syl("ㄅㄢˇ ㄅㄣˇ"), -7.3, p);
        let bytes = b.build();
        let mut plain = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        assert_eq!(type_text(&mut plain, "1031p3"), "板本");

        // 基礎模型收錄的「坂本」與沒收錄的「阪本」，都勝過同樣少用的「板本」。
        for word in ["坂本", "阪本"] {
            let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap())
                .with_phrase_pack(test_pack(&[("ㄅㄢˇ ㄅㄣˇ", word)]));
            assert_eq!(type_text(&mut c, "1031p3"), word);
        }
    }

    #[test]
    fn the_reranker_never_changes_to_a_rare_spelling() {
        let typed = |common: f32, rare: f32, pick| {
            let mut b = DictBuilder::new();
            for (text, reading, score) in [
                ("你", "ㄋㄧˇ", -3.0),
                ("推薦", "ㄊㄨㄟ ㄐㄧㄢˋ", common),
                ("推荐", "ㄊㄨㄟ ㄐㄧㄢˋ", rare),
            ] {
                b.add_phrase(text, &syl(reading), score, Variant::Primary);
            }
            let bytes = b.build();
            let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap())
                .with_reranker(FakeReranker::picking(pick));
            type_text(&mut c, "su3wjo ru04")
        };
        assert_eq!(typed(-3.4, -5.3, "你推荐"), "你推薦");
        assert_eq!(typed(-5.3, -3.4, "你推薦"), "你推薦", "換成常用的可以");
    }

    #[test]
    fn the_reranker_never_turns_a_word_typed_alone_into_unrelated_characters() {
        let mut b = DictBuilder::new();
        for (text, reading, score) in [
            ("板", "ㄅㄢˇ", -5.0),
            ("本", "ㄅㄣˇ", -5.0),
            ("版本", "ㄅㄢˇ ㄅㄣˇ", -5.0),
            ("坂本", "ㄅㄢˇ ㄅㄣˇ", -6.0),
            ("舨本", "ㄅㄢˇ ㄅㄣˇ", -7.6),
            ("阪本", "ㄅㄢˇ ㄅㄣˇ", -6.8),
            ("你", "ㄋㄧˇ", -3.0),
        ] {
            b.add_phrase(text, &syl(reading), score, Variant::Primary);
        }
        let bytes = b.build();
        let typed = |pick, keys| {
            let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap())
                .with_reranker(FakeReranker::picking(pick));
            type_text(&mut c, keys)
        };
        assert_eq!(typed("板本", "1031p3"), "版本", "不是詞");
        assert_eq!(typed("坂本", "1031p3"), "坂本", "可以換成別的詞");
        assert_eq!(typed("阪本", "1031p3"), "版本", "少見太多");
        assert_eq!(typed("舨本", "1031p3"), "舨本", "分數不可靠");
        assert_eq!(typed("你板本", "su31031p3"), "你板本", "句子裡照模型的");
        assert_eq!(typed("你阪本", "su31031p3"), "你阪本", "句子裡照模型的");
    }

    #[test]
    fn the_reranker_never_breaks_a_phrase_pack_word_into_single_characters() {
        let mut b = DictBuilder::new();
        for (text, reading, score) in [
            ("板", "ㄅㄢˇ", -5.0),
            ("本", "ㄅㄣˇ", -5.0),
            ("版本", "ㄅㄢˇ ㄅㄣˇ", -7.4),
            ("坂本", "ㄅㄢˇ ㄅㄣˇ", -7.6),
            ("你", "ㄋㄧˇ", -3.0),
        ] {
            b.add_phrase(text, &syl(reading), score, Variant::Primary);
        }
        let bytes = b.build();
        let typed = |pick, packs| {
            let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap())
                .with_reranker(FakeReranker::picking(pick));
            c.set_phrase_packs(packs);
            type_text(&mut c, "su31031p3")
        };
        let pack = |text| vec![test_pack(&[("ㄅㄢˇ ㄅㄣˇ", text)])];
        assert_eq!(typed("你板本", vec![]), "你板本", "沒開主題詞庫時照模型的");
        assert_eq!(typed("你板本", pack("坂本")), "你坂本", "不拆成單字");
        assert_eq!(typed("你版本", pack("坂本")), "你版本", "可以換成別的詞");
        assert_eq!(typed("你板本", pack("阪本")), "你板本", "可能只是巧合");
    }

    #[test]
    fn phrase_pack_word_already_first_in_the_base_model_gets_no_bonus() {
        // 「雨水」本來就是這段讀音最常用的詞，但「與水」的單字組合更合理：
        // 主題詞庫剛好也收了「雨水」時，不能因為加分改掉原本的斷詞。
        let mut b = DictBuilder::new();
        let p = Variant::Primary;
        b.add_phrase("與", &syl("ㄩˇ"), -2.3, p);
        b.add_phrase("水", &syl("ㄕㄨㄟˇ"), -2.4, p);
        b.add_phrase("雨水", &syl("ㄩˇ ㄕㄨㄟˇ"), -5.9, p);
        let bytes = b.build();
        let mut plain = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        assert_eq!(type_text(&mut plain, "m3gjo3"), "與水");
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap())
            .with_phrase_pack(test_pack(&[("ㄩˇ ㄕㄨㄟˇ", "雨水")]));
        assert_eq!(type_text(&mut c, "m3gjo3"), "與水");
    }

    #[test]
    fn phrase_pack_word_yields_to_a_clearly_more_common_combination_of_words() {
        // ㄨㄛˇ ㄧㄠˋ ㄔ 沒有同音的基礎「詞」，但「我要吃」是極常見的組合，不能變成「沃耀蚩」。
        let mut b = DictBuilder::new();
        let p = Variant::Primary;
        b.add_phrase("我", &syl("ㄨㄛˇ"), -2.0, p);
        b.add_phrase("要", &syl("ㄧㄠˋ"), -2.4, p);
        b.add_phrase("吃", &syl("ㄔ"), -3.2, p);
        b.add_bigram("我", "要", -1.3);
        b.add_bigram("要", "吃", -1.8);
        let bytes = b.build();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap())
            .with_phrase_pack(test_pack(&[("ㄨㄛˇ ㄧㄠˋ ㄔ", "沃耀蚩")]));
        for k in ['j', 'i', '3', 'u', 'l', '4', 't'] {
            c.key(Key::Char(k));
        }
        let eff = c.key(Key::Space);
        assert_eq!(preedit(&eff).text(), "我要吃");
        let eff = c.key(Key::Down);
        assert!(texts(candidates(&eff).unwrap()).contains(&"沃耀蚩"));
    }

    #[test]
    fn context_can_still_promote_a_phrase_pack_word() {
        // 基礎模型的 bigram「市→坂本」支持「坂本」：掛上主題詞庫後這個上下文不能失效。
        let mut b = DictBuilder::new();
        let p = Variant::Primary;
        b.add_phrase("市", &syl("ㄕˋ"), -3.5, p);
        b.add_phrase("版本", &syl("ㄅㄢˇ ㄅㄣˇ"), -3.8, p);
        b.add_phrase("坂本", &syl("ㄅㄢˇ ㄅㄣˇ"), -6.5, p);
        b.add_bigram("市", "坂本", -0.5);
        let bytes = b.build();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap())
            .with_phrase_pack(test_pack(&[("ㄅㄢˇ ㄅㄣˇ", "坂本")]));
        assert_eq!(type_text(&mut c, "g41031p3"), "市坂本");
        assert_eq!(type_text(&mut c, "1031p3"), "版本");
    }

    #[test]
    fn merged_packs_give_the_same_result_as_stacked_packs() {
        use crate::user_dict::{LayeredDict, UserDictData, merge_packs};
        let bytes = user_dict_fixture_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let mut hiding = UserDictData::new();
        hiding.insert_hidden(syl("ㄅㄢˇ ㄐㄧㄣ"), "坂今".into());
        hiding.insert_added(syl("ㄅㄢˇ ㄅㄣˇ"), "阪本".into());
        let packs = [
            test_pack(&[("ㄅㄢˇ ㄐㄧㄣ", "坂今"), ("ㄅㄢˇ ㄅㄣˇ", "坂本")]),
            test_pack(&[("ㄅㄢˇ ㄐㄧㄣ", "版金"), ("ㄅㄢˇ ㄐㄧㄣ", "半金")]),
            Arc::new(hiding),
            test_pack(&[("ㄅㄢˇ ㄐㄧㄣ", "版金"), ("ㄅㄢˇ ㄅㄣˇ", "版本")]),
            test_pack(&[("ㄅㄢˇ ㄐㄧㄣ", "板金"), ("ㄅㄢˇ ㄅㄣˇ", "坂本")]),
        ];
        let merged = merge_packs(&packs);
        assert_eq!(merged.len(), 3, "有隱藏詞的那層自成一層");
        let phrases = |packs: &[Arc<UserDictData>], reading| -> Vec<(String, f32)> {
            let layers = DictLayers {
                packs: packs.to_vec(),
                ..DictLayers::default()
            };
            LayeredDict::stacked(&dict, layers)
                .phrases(&syl(reading))
                .iter()
                .map(|p| (p.text.to_owned(), p.log_prob))
                .collect()
        };
        for reading in ["ㄅㄢˇ ㄐㄧㄣ", "ㄅㄢˇ ㄅㄣˇ"] {
            let stacked = phrases(&packs, reading);
            assert!(stacked.len() > 2, "{stacked:?}");
            assert_eq!(phrases(&merged, reading), stacked);
        }
    }

    #[test]
    fn phrase_pack_sits_between_base_model_and_user_layer() {
        let bytes = user_dict_fixture_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let user = Arc::new(crate::user_dict::MemoryUserDict::new());
        // ㄅㄢˇ ㄐㄧㄣ 在基礎模型沒有詞。兩個主題詞庫都有，後掛的在上面。
        let mut c = Composer::new(dict)
            .with_phrase_pack(test_pack(&[("ㄅㄢˇ ㄐㄧㄣ", "坂今")]))
            .with_phrase_pack(test_pack(&[("ㄅㄢˇ ㄐㄧㄣ", "版金")]))
            .with_user_dict(Arc::clone(&user) as Arc<dyn UserDict>);
        let open = |c: &mut Composer<BaseDict<'_>>| {
            for k in ['1', '0', '3', 'r', 'u', 'p'] {
                c.key(Key::Char(k));
            }
            c.key(Key::Space);
            c.key(Key::Down)
        };
        let eff = open(&mut c);
        assert_eq!(texts(candidates(&eff).unwrap())[..2], ["版金", "坂今"]);
        c.reset();

        // 使用者層在最上面，而且不受主題詞庫的相對上限限制：同音的常用詞也壓得過。
        user.add_phrase(&syl("ㄅㄢˇ ㄐㄧㄣ"), "板今");
        let eff = open(&mut c);
        assert_eq!(
            texts(candidates(&eff).unwrap())[..3],
            ["板今", "版金", "坂今"]
        );
        c.reset();
        user.add_phrase(&syl("ㄅㄢˇ ㄅㄣˇ"), "坂本");
        assert_eq!(type_text(&mut c, "1031p3"), "坂本");

        // 使用者層也能壓低主題詞庫的詞。
        open(&mut c);
        c.key(shift_delete()); // 刪掉自己的「板今」
        c.key(shift_delete()); // 別再選「版金」
        let eff = c.key(shift_delete()); // 別再選「坂今」
        assert_eq!(preedit(&eff).text(), "版今");
    }

    #[test]
    fn phrase_pack_bonus_is_capped() {
        let bytes = user_dict_fixture_bytes();
        // 同音詞「坂本」、跨詞界重疊音節詞「天版」與基礎詞庫沒有的「欣酷音」。
        let pack = test_pack(&[
            ("ㄅㄢˇ ㄅㄣˇ", "坂本"),
            ("ㄊㄧㄢ ㄅㄢˇ", "天版"),
            ("ㄒㄧㄣ ㄎㄨˋ ㄧㄣ", "欣酷音"),
        ]);
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap()).with_phrase_pack(pack);
        // 「今天版本」不被改成「今天坂本」或「今／天版／本」，無關的句子也不變（ADR 0006、0012）。
        let typed =
            ["rup wu0 1031p3", "su3cl3", "g4t;3", "vup dj4up "].map(|k| type_text(&mut c, k));
        assert_eq!(typed, ["今天版本", "你好", "市場", "欣酷音"]);
    }

    /// 漏調容錯的測試詞庫：「我們明天去台北」，加上聲調不同、讀音相同的競爭詞。
    fn omitted_tone_dict_bytes() -> Vec<u8> {
        let mut b = DictBuilder::new();
        let p = Variant::Primary;
        for (text, zhuyin, score) in [
            ("我", "ㄨㄛˇ", -2.0),
            ("窩", "ㄨㄛ", -5.0),
            ("們", "ㄇㄣ˙", -2.6),
            ("門", "ㄇㄣˊ", -3.4),
            ("悶", "ㄇㄣ", -5.0),
            ("我們", "ㄨㄛˇ ㄇㄣ˙", -2.6),
            ("明", "ㄇㄧㄥˊ", -3.4),
            ("命", "ㄇㄧㄥˋ", -3.6),
            ("天", "ㄊㄧㄢ", -3.0),
            ("田", "ㄊㄧㄢˊ", -3.8),
            ("明天", "ㄇㄧㄥˊ ㄊㄧㄢ", -3.6),
            ("去", "ㄑㄩˋ", -2.6),
            ("區", "ㄑㄩ", -3.4),
            ("台", "ㄊㄞˊ", -3.4),
            ("太", "ㄊㄞˋ", -3.0),
            ("北", "ㄅㄟˇ", -3.6),
            ("杯", "ㄅㄟ", -3.7),
            ("台北", "ㄊㄞˊ ㄅㄟˇ", -3.8),
            ("一", "ㄧ", -2.4),
            ("個", "ㄍㄜ˙", -2.6),
            ("一個", "ㄧ ㄍㄜ˙", -2.9),
            ("的", "ㄉㄜ˙", -1.5),
            ("多", "ㄉㄨㄛ", -2.9),
            ("奪", "ㄉㄨㄛˊ", -4.4),
            ("這", "ㄓㄜˋ", -2.3),
            ("是", "ㄕˋ", -1.7),
            ("說", "ㄕㄨㄛ", -2.7),
            ("碩", "ㄕㄨㄛˋ", -4.8),
            ("知道", "ㄓ ㄉㄠˋ", -2.8),
            ("之", "ㄓ", -2.6),
            ("捉", "ㄓㄨㄛ", -6.0),
        ] {
            b.add_phrase(text, &syl(zhuyin), score, p);
        }
        b.add_bigram("是", "我", -0.8);
        b.add_bigram("我", "是", -0.2);
        b.add_bigram("這", "是", -0.6);
        b.build()
    }

    fn omitted_tone_composer(bytes: &[u8]) -> Composer<BaseDict<'_>> {
        Composer::new(BaseDict::from_bytes(bytes).unwrap())
    }

    /// 打一串按鍵（空白是空白鍵），按 Enter，回傳送出的文字。
    fn commit_keys(c: &mut Composer<BaseDict<'_>>, keys: &str) -> String {
        for ch in keys.chars() {
            c.key(if ch == ' ' { Key::Space } else { Key::Char(ch) });
        }
        c.key(Key::Enter)
            .into_iter()
            .find_map(|e| match e {
                Effect::Commit(t) => Some(t),
                _ => None,
            })
            .unwrap_or_default()
    }

    #[test]
    fn a_sentence_typed_without_tones_still_comes_out_right() {
        let bytes = omitted_tone_dict_bytes();
        let mut c = omitted_tone_composer(&bytes);
        // ㄨㄛ ㄇㄣ ㄇㄧㄥ ㄊㄧㄢ ㄑㄩ ㄊㄞ ㄅㄟ：完全不按聲調鍵。
        assert_eq!(commit_keys(&mut c, "jiapau/wu0fmw91o"), "我們明天去台北");
        // 有的打、有的沒打。
        assert_eq!(
            commit_keys(&mut c, "ji3apau/6wu0fm4w91o3"),
            "我們明天去台北"
        );
    }

    #[test]
    fn a_syllable_finished_with_space_changes_tone_only_when_first_tone_makes_no_sense() {
        let bytes = omitted_tone_dict_bytes();
        let mut c = omitted_tone_composer(&bytes);
        // ㄍㄜ 沒有第一聲的字：空白鍵只是漏打聲調。
        assert_eq!(commit_keys(&mut c, "ek "), "個");
        // 第一聲說得通就不動，即使別的聲調更常用。
        assert_eq!(commit_keys(&mut c, "ji "), "窩");
        assert_eq!(commit_keys(&mut c, "fm "), "區");
        assert_eq!(commit_keys(&mut c, "au/6wu0 "), "明天");
    }

    #[test]
    fn punctuation_also_keeps_the_last_syllable_typed_without_a_tone() {
        let bytes = omitted_tone_dict_bytes();
        let mut c = omitted_tone_composer(&bytes);
        press(&mut c, "w91o");
        assert_eq!(c.key(shift('.'))[0], Effect::Commit("台北。".into()));
        // 還不成音節的符號照舊丟掉。
        press(&mut c, "w961o31");
        assert_eq!(c.key(Key::Enter)[0], Effect::Commit("台北".into()));
    }

    #[test]
    fn symbols_typed_out_of_order_still_make_one_syllable() {
        let bytes = omitted_tone_dict_bytes();
        let mut c = omitted_tone_composer(&bytes);
        // ㄨㄛ 再按 ㄉ：接著打聲調就是 ㄉㄨㄛ，接著打 ㄜ 則是「我的」。
        assert_eq!(commit_keys(&mut c, "ji2 "), "多");
        assert_eq!(commit_keys(&mut c, "ji2k"), "我的");
        // ㄍㄧ 不成音，「一個」不必等到下一個鍵。
        assert_eq!(preedit(&press(&mut c, "ue")).pending, "ㄍ");
        assert_eq!(commit_keys(&mut c, "k"), "一個");
        // ㄉㄧㄜ 不成音：ㄧ 之後的 ㄉ 屬於下一個音節。
        assert_eq!(commit_keys(&mut c, "u2k"), "一的");
    }

    #[test]
    fn the_sentence_decides_whether_symbols_make_one_syllable_or_two() {
        let bytes = omitted_tone_dict_bytes();
        let mut c = omitted_tone_composer(&bytes);
        // ㄨㄛ ㄕ 也可以合成 ㄕㄨㄛ，不管最後有沒有打聲調。
        assert_eq!(commit_keys(&mut c, "jig4"), "我是");
        assert_eq!(commit_keys(&mut c, "jig"), "我是");
        assert_eq!(commit_keys(&mut c, "ji52l4"), "我知道");
        assert_eq!(commit_keys(&mut c, "5kgji2k"), "這是我的");
        // 單獨一個 ㄕㄨㄛ 還是「說」；照順序打、又打了聲調的音節不會拆開。
        assert_eq!(commit_keys(&mut c, "gji"), "說");
        assert_eq!(commit_keys(&mut c, "gji4"), "碩");
    }

    #[test]
    fn letters_and_mode_switches_keep_the_last_syllable_typed_without_a_tone() {
        let bytes = omitted_tone_dict_bytes();
        let mut c = omitted_tone_composer(&bytes);
        press(&mut c, "ji");
        assert_eq!(preedit(&c.key(shift('A'))).text(), "我a");
        c.reset();
        press(&mut c, "ji");
        assert_eq!(preedit(&c.mode_changed()).text(), "我");
        assert_eq!(preedit(&c.key(english(Key::Char('a')))).text(), "我a");
    }

    #[test]
    fn backspace_after_an_out_of_order_key_removes_that_key() {
        let bytes = omitted_tone_dict_bytes();
        let mut c = omitted_tone_composer(&bytes);
        press(&mut c, "ji2");
        assert_eq!(preedit(&c.key(Key::Backspace)).pending, "ㄨㄛ");
        assert_eq!(c.key(Key::Enter)[0], Effect::Commit("我".into()));
    }

    #[test]
    fn shortcuts_work_right_after_a_syllable_typed_without_a_tone() {
        let bytes = omitted_tone_dict_bytes();
        let user = Arc::new(crate::user_dict::MemoryUserDict::new());
        let mut c =
            Composer::with_symbols(BaseDict::from_bytes(&bytes).unwrap(), bundled_symbols())
                .with_user_dict(Arc::clone(&user) as Arc<dyn UserDict>);
        press(&mut c, "w91o");
        assert!(c.accepts(ctrl_char('2')));
        c.key(ctrl_char('2'));
        assert_eq!(user.snapshot().phrases(&syl("ㄊㄞˊ ㄅㄟˇ")), ["台北"]);
        c.reset();
        // 音節不夠時吞下，不會變成宿主的快捷鍵。
        press(&mut c, "w9");
        assert!(c.accepts(ctrl_char('2')));
        assert_ne!(c.key(ctrl_char('2')), [Effect::PassThrough]);
        c.reset();
        press(&mut c, "ji");
        let effects = c.key(Key::Char('`'));
        assert!(candidates(&effects).is_some());
        assert_eq!(preedit(&effects).text(), "我");
    }

    #[test]
    fn retyping_a_symbol_still_corrects_an_unfinished_syllable() {
        let bytes = omitted_tone_dict_bytes();
        let mut c = omitted_tone_composer(&bytes);
        // 還沒有韻母時換聲母；音節完整後換韻母。
        assert_eq!(preedit(&press(&mut c, "aq")).pending, "ㄆ");
        c.reset();
        let p = preedit(&press(&mut c, "vup/")).clone();
        assert_eq!((p.text().as_str(), p.pending.as_str()), ("", "ㄒㄧㄥ"));
    }

    #[test]
    fn candidates_cover_every_tone_only_where_the_tone_was_guessed() {
        let bytes = omitted_tone_dict_bytes();
        let mut c = omitted_tone_composer(&bytes);
        // ㄊㄞ 沒打聲調，接著打 ㄅ：候選有所有聲調的字，選了就固定。
        press(&mut c, "w91o3");
        c.key(Key::Home);
        let list = candidates(&c.key(Key::Down)).unwrap().clone();
        assert_eq!(texts(&list), ["台北", "太", "台"]);
        assert_eq!(preedit(&c.key(Key::Char('2'))).text(), "太北");
        c.reset();

        // 最後一個音節還沒打聲調就按 ↓：直接選字。
        press(&mut c, "w9");
        let list = candidates(&c.key(Key::Down)).unwrap().clone();
        assert_eq!(texts(&list), ["太", "台"]);
        c.reset();

        // 打第一聲、選字也照第一聲：候選不變多。
        press(&mut c, "ji ");
        let list = candidates(&c.key(Key::Down)).unwrap().clone();
        assert_eq!(texts(&list), ["窩"]);
        c.reset();
        // 空白鍵被當成漏打聲調時，候選也要有猜到的聲調。
        press(&mut c, "ek ");
        let list = candidates(&c.key(Key::Down)).unwrap().clone();
        assert_eq!(texts(&list), ["個"]);
    }

    #[test]
    fn words_saved_or_rejected_without_tones_keep_the_guessed_reading() {
        let bytes = omitted_tone_dict_bytes();
        let user = Arc::new(crate::user_dict::MemoryUserDict::new());
        let mut c =
            omitted_tone_composer(&bytes).with_user_dict(Arc::clone(&user) as Arc<dyn UserDict>);
        press(&mut c, "w91o3");
        c.key(Key::Home);
        c.key(Key::Down);
        c.key(Key::Char('2')); // 固定「太」
        c.key(Key::End);
        assert_eq!(preedit(&c.key(ctrl_char('2'))).text(), "太北");
        assert_eq!(user.snapshot().phrases(&syl("ㄊㄞˋ ㄅㄟˇ")), ["太北"]);
        c.reset();
        // 自訂詞也能不打聲調；聲調不同、更常用的「台北」仍排在前面。
        press(&mut c, "w91o3");
        let list = candidates(&c.key(Key::Down)).unwrap().clone();
        assert_eq!(texts(&list)[..2], ["台北", "太北"]);
        c.reset();

        // 別再這樣選時也用猜到的讀音。
        press(&mut c, "ji2k");
        c.key(Key::Home);
        c.key(Key::Down);
        c.key(shift_delete());
        c.reset();
        let learned = user.learned();
        let rejected: Vec<_> = learned
            .preferences()
            .into_iter()
            .filter(|(_, p)| p.rejections > 0.0)
            .map(|(reading, p)| (reading.to_vec(), p.word.clone()))
            .collect();
        assert!(
            rejected.contains(&(syl("ㄨㄛˇ"), "我".into())),
            "{rejected:?}"
        );
    }

    #[test]
    fn with_tone_guessing_off_missing_tones_are_not_filled_in() {
        let bytes = omitted_tone_dict_bytes();
        let mut c = omitted_tone_composer(&bytes);
        let strict = |c: &mut Composer<BaseDict<'_>>, keys: &str| {
            let mut last = Vec::new();
            for ch in keys.chars() {
                let key = if ch == ' ' { Key::Space } else { Key::Char(ch) };
                last = c.key(KeyEvent {
                    strict_tones: true,
                    ..KeyEvent::plain(key)
                });
            }
            preedit(&last).clone()
        };
        // 同一類的鍵一律取代，空白鍵就是第一聲。
        assert_eq!(strict(&mut c, "jia").pending, "ㄇㄨㄛ");
        c.reset();
        assert_eq!(strict(&mut c, "w91").pending, "ㄅㄞ");
        c.reset();
        assert_eq!(strict(&mut c, "ek ").text(), "ㄍㄜ");
        c.reset();
        // 重新打開後，下一次組字就生效。
        assert_eq!(commit_keys(&mut c, "ek "), "個");
    }

    #[test]
    fn a_sentence_with_one_neighbouring_key_hit_still_comes_out_right() {
        let bytes = omitted_tone_dict_bytes();
        let mut c = omitted_tone_composer(&bytes);
        assert_eq!(
            commit_keys(&mut c, "ji3ap7au/6wu0 fm4w961o3"),
            "我們明天去台北"
        );
        for (slip, keys) in [
            ("ㄅ 按成 ㄆ", "ji3ap7au/6wu0 fm4w96qo3"),
            ("ㄊ 按成 ㄍ，國語沒有 ㄍㄧㄢ", "ji3ap7au/6eu0 fm4w961o3"),
            ("ㄞ 按成 ㄢ", "ji3ap7au/6wu0 fm4w061o3"),
            ("ˇ 按成 ˋ", "ji3ap7au/6wu0 fm4w961o4"),
            ("ㄩ 按成 ㄨ", "ji3ap7au/6wu0 fj4w961o3"),
        ] {
            assert_eq!(commit_keys(&mut c, keys), "我們明天去台北", "{slip}");
        }
    }

    /// 用 `options` 的容錯選項打一串按鍵，按 Enter，回傳送出的文字。
    fn commit_with_options(
        c: &mut Composer<BaseDict<'_>>,
        options: fn(&mut KeyEvent),
        keys: &str,
    ) -> String {
        let keys = keys
            .chars()
            .map(|ch| if ch == ' ' { Key::Space } else { Key::Char(ch) })
            .chain([Key::Enter]);
        let mut committed = String::new();
        for key in keys {
            let mut event = KeyEvent::plain(key);
            options(&mut event);
            for effect in c.key(event) {
                if let Effect::Commit(t) = effect {
                    committed.push_str(&t);
                }
            }
        }
        committed
    }

    #[test]
    fn a_reading_that_makes_sense_is_never_taken_for_a_neighbouring_key() {
        let bytes = omitted_tone_dict_bytes();
        let mut c = omitted_tone_composer(&bytes);
        // 「悶」「命」「杯」旁邊都有更常用的字，但照打的讀音說得通。
        assert_eq!(commit_keys(&mut c, "ap au/41o "), "悶命杯");
    }

    #[test]
    fn a_rare_reading_is_not_taken_for_a_neighbouring_key_either() {
        // 「哈」唸 ㄏㄚˇ 是罕用讀音；旁邊的 ㄎㄚˇ 有更常用的「卡」。
        // 同音的冷僻字不是罕用讀音，不能因此就當成說得通。
        let mut b = DictBuilder::new();
        b.add_phrase("哈", &syl("ㄏㄚˇ"), -3.8, Variant::Uncommon);
        b.add_phrase("奤", &syl("ㄏㄚˇ"), -9.5, Variant::Primary);
        b.add_phrase("卡", &syl("ㄎㄚˇ"), -3.6, Variant::Primary);
        let bytes = b.build();
        let mut c = omitted_tone_composer(&bytes);
        assert_eq!(commit_keys(&mut c, "c83"), "哈");
    }

    #[test]
    fn every_listed_candidate_can_be_chosen_after_two_corrections() {
        // ㄊㄢˊ ㄆㄟˇ：兩格各有一個鍵按到隔壁。「臺北」要一個詞同時改兩格，不能用，所以不列。
        let mut b = DictBuilder::new();
        for (text, zhuyin, score) in [
            ("台", "ㄊㄞˊ", -3.0),
            ("北", "ㄅㄟˇ", -3.0),
            ("臺北", "ㄊㄞˊ ㄅㄟˇ", -9.0),
        ] {
            b.add_phrase(text, &syl(zhuyin), score, Variant::Primary);
        }
        let bytes = b.build();
        let mut c = omitted_tone_composer(&bytes);
        press(&mut c, "w06qo3");
        let list = candidates(&c.key(Key::Down)).unwrap().clone();
        assert_eq!(texts(&list), ["北", "ㄆㄟˇ"]);
        let picked = c.key(Key::Char('1'));
        assert!(preedit(&picked).segments.iter().any(|s| s.pinned));
    }

    #[test]
    fn neighbouring_keys_can_be_turned_off() {
        let bytes = omitted_tone_dict_bytes();
        let mut c = omitted_tone_composer(&bytes);
        let strict = |e: &mut KeyEvent| e.strict_keys = true;
        assert_eq!(commit_with_options(&mut c, strict, "w96qo3"), "台ㄆㄟˇ");
        // 關掉鄰鍵不影響自動補聲調；重新打開後，下一次組字就生效。
        assert_eq!(commit_with_options(&mut c, strict, "ek "), "個");
        assert_eq!(commit_keys(&mut c, "w96qo3"), "台北");
    }

    #[test]
    fn what_was_really_typed_stays_a_candidate_after_a_correction() {
        let bytes = omitted_tone_dict_bytes();
        let user = Arc::new(crate::user_dict::MemoryUserDict::new());
        let mut c =
            omitted_tone_composer(&bytes).with_user_dict(Arc::clone(&user) as Arc<dyn UserDict>);
        // 照打的 ㄆㄟˇ 沒有字：注音本身也是候選，選了就固定。「北」已經在畫面上，排最後。
        press(&mut c, "w96qo3");
        let list = candidates(&c.key(Key::Down)).unwrap().clone();
        assert_eq!(texts(&list), ["台北", "ㄆㄟˇ", "北"]);
        let picked = c.key(Key::Char('2'));
        assert_eq!(preedit(&picked).text(), "台ㄆㄟˇ");
        c.reset();
        // 照打的 ㄅㄟ 有字：和換成鄰鍵的讀音一起列。
        press(&mut c, "w91o4");
        assert_eq!(
            preedit(&c.key(Key::Home)).text(),
            "台北",
            "ˊ 漏打，ˇ 按成 ˋ"
        );
        c.reset();
        // 存成自訂詞時用改正後的讀音。
        press(&mut c, "w96qo3");
        c.key(ctrl_char('2'));
        assert_eq!(user.snapshot().phrases(&syl("ㄊㄞˊ ㄅㄟˇ")), ["台北"]);
        c.reset();
        // 沒有用到容錯時候選不變多。
        press(&mut c, "1o ");
        let list = candidates(&c.key(Key::Down)).unwrap().clone();
        assert_eq!(texts(&list), ["杯"]);
    }

    #[test]
    fn fuzzy_sounds_are_off_until_chosen_and_each_pair_is_separate() {
        let bytes = omitted_tone_dict_bytes();
        let mut c = omitted_tone_composer(&bytes);
        // ㄗㄜˋ ㄙˋ、ㄇㄧㄥˊ ㄊㄧㄤ。
        assert_eq!(commit_keys(&mut c, "yk4n4"), "ㄗㄜˋㄙˋ");
        let all = |e: &mut KeyEvent| e.fuzzy = FuzzySounds::ALL;
        assert_eq!(commit_with_options(&mut c, all, "yk4n4"), "這是");
        assert_eq!(commit_with_options(&mut c, all, "au/6wu; "), "明天");
        // 只開 ㄓ／ㄗ。
        let zh = |e: &mut KeyEvent| e.fuzzy = FuzzySounds(1 << 2);
        assert_eq!(commit_with_options(&mut c, zh, "yk4n4"), "這ㄙˋ");
        // 打對的音不受影響。
        assert_eq!(
            commit_with_options(&mut c, all, "ji3ap7au/6wu0 "),
            "我們明天"
        );
    }

    #[test]
    fn ctrl_digits_pass_through_when_empty_or_too_few_syllables() {
        let bytes = user_dict_fixture_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let user = Arc::new(crate::user_dict::MemoryUserDict::new());
        let mut c = Composer::new(dict).with_user_dict(user);

        // 空組字區：Ctrl+2..9 全數交還宿主（不影響瀏覽器切分頁）。
        for d in '2'..='9' {
            assert!(!c.accepts(ctrl_char(d)));
            assert_eq!(c.key(ctrl_char(d)), [Effect::PassThrough]);
        }

        // 只有 2 個音節時：Ctrl+2 接受、Ctrl+3 交還宿主。
        press(&mut c, "1031p3");
        assert!(c.accepts(ctrl_char('2')));
        assert!(!c.accepts(ctrl_char('3')));
        assert_eq!(c.key(ctrl_char('3')), [Effect::PassThrough]);
    }

    /// 打一串按鍵後打開候選窗、選定第 `n` 個（1 起算），不送出。
    fn pick(c: &mut Composer<BaseDict<'_>>, keys: &str, n: char) {
        press(c, keys);
        c.key(Key::Down);
        c.key(Key::Char(n));
    }

    fn learning_composer(
        bytes: &[u8],
    ) -> (
        Composer<BaseDict<'_>>,
        Arc<crate::user_dict::MemoryUserDict>,
    ) {
        let user = Arc::new(crate::user_dict::MemoryUserDict::new());
        let c = Composer::new(BaseDict::from_bytes(bytes).unwrap())
            .with_user_dict(Arc::clone(&user) as Arc<dyn UserDict>);
        (c, user)
    }

    #[test]
    fn a_word_chosen_once_comes_first_next_time() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, _) = learning_composer(&bytes);
        assert_eq!(type_text(&mut c, "1031p3"), "版本");
        pick(&mut c, "1031p3", '2');
        assert_eq!(c.key(Key::Enter)[0], Effect::Commit("坂本".into()));

        press(&mut c, "1031p3");
        let eff = c.key(Key::Down);
        assert_eq!(preedit(&eff).text(), "坂本");
        assert_eq!(texts(candidates(&eff).unwrap())[0], "坂本");
    }

    #[test]
    fn reconversion_learns_only_the_words_that_were_changed() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, user) = learning_composer(&bytes);
        press(&mut c, "1031p3");
        c.key(Key::Enter);
        c.reconvert("版本");
        c.key(Key::Esc); // 關候選窗
        assert_eq!(c.key(Key::Enter)[0], Effect::Commit("版本".into()));
        assert!(user.learned().is_empty(), "sent back unchanged");

        c.reconvert("版本");
        press(&mut c, "2");
        assert_eq!(c.key(Key::Enter)[0], Effect::Commit("坂本".into()));
        assert_eq!(type_text(&mut c, "1031p3"), "坂本", "a clear signal");
    }

    #[test]
    fn reconverting_a_selection_learns_only_the_words_that_were_changed() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, user) = learning_composer(&bytes);
        c.reconvert_selection("", "今天版本", "").unwrap();
        assert_eq!(commits(&c.key(Key::Enter)), ["今天版本"]);
        assert!(user.learned().is_empty(), "sent back unchanged");

        c.reconvert_selection("今天", "版本", "").unwrap();
        press(&mut c, "2");
        assert_eq!(commits(&c.key(Key::Enter)), ["坂本"]);
        assert_eq!(type_text(&mut c, "1031p3"), "坂本", "a clear signal");
    }

    #[test]
    fn words_the_user_added_or_hid_can_be_reconverted() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, user) = learning_composer(&bytes);
        user.add_phrase(&syl("ㄅㄢˇ ㄅㄣˇ"), "阪本");
        user.hide_phrase(&syl("ㄅㄢˇ ㄅㄣˇ"), "版本");
        for text in ["阪本", "版本"] {
            let effects = c.reconvert_selection("", text, "").unwrap();
            assert_eq!(preedit(&effects).text(), text);
            c.reset();
        }
    }

    #[test]
    fn the_reranker_never_overrides_a_learned_choice() {
        let bytes = user_dict_fixture_bytes();
        let (c, _) = learning_composer(&bytes);
        let fake = FakeReranker::picking("版本");
        let mut c = c.with_reranker(fake.clone());
        assert_eq!(type_text(&mut c, "1031p3"), "版本");
        pick(&mut c, "1031p3", '2');
        c.key(Key::Enter);
        let calls = fake.seen.lock().unwrap().len();
        assert_eq!(type_text(&mut c, "1031p3"), "坂本");
        let seen = fake.seen.lock().unwrap();
        // 只打了「ㄅㄢˇ」時那個字沒教過，照常重排；兩個音節都打完後只交保留「坂本」的句子。
        let whole = seen[calls..]
            .iter()
            .filter(|(_, texts)| texts[0].chars().count() == 2);
        for (_, texts) in whole {
            assert!(texts.iter().all(|t| t == "坂本"), "{seen:?}");
        }
    }

    /// 教過的詞由單字拼出來時也要擋住：「君」常接「說」時，「怡君說」斷成三個單字。
    #[test]
    fn the_reranker_never_overrides_a_learned_word_spelled_by_single_characters() {
        let mut b = DictBuilder::new();
        let mut add = |text: &str, reading: &str, score: f32| {
            b.add_phrase(text, &syl(reading), score, Variant::Primary);
        };
        add("怡", "ㄧˊ", -1.0);
        add("宜", "ㄧˊ", -1.5);
        add("君", "ㄐㄩㄣ", -1.0);
        add("怡君", "ㄧˊ ㄐㄩㄣ", -6.0);
        add("說", "ㄕㄨㄛ", -4.0);
        b.add_bigram("君", "說", -0.1);
        let bytes = b.build();
        let (c, user) = learning_composer(&bytes);
        let mut c = c.with_reranker(FakeReranker::picking("宜君說"));
        assert_eq!(
            type_text(&mut c, "u6rmp gji "),
            "宜君說",
            "nothing learned yet"
        );
        user.learn(&[Observation {
            reading: syl("ㄧˊ ㄐㄩㄣ"),
            word: "怡君".into(),
            before: None,
            picked: true,
        }]);
        press(&mut c, "u6rmp ");
        let shown = preedit(&press(&mut c, "gji ")).clone();
        assert_eq!(shown.text(), "怡君說");
        assert_eq!(shown.segments.len(), 3, "still single characters");
    }

    #[test]
    fn the_reranker_never_overrides_a_character_chosen_in_the_same_place() {
        let bytes = dict_bytes();
        let (c, user) = learning_composer(&bytes);
        let mut c = c.with_reranker(FakeReranker::picking("市"));
        assert_eq!(type_text(&mut c, "g4"), "市");
        user.learn(&[Observation {
            reading: syl("ㄕˋ"),
            word: "是".into(),
            before: None,
            picked: true,
        }]);
        assert_eq!(type_text(&mut c, "g4"), "是");
    }

    #[test]
    fn the_reranker_never_overrides_a_word_the_user_added() {
        let bytes = user_dict_fixture_bytes();
        let (c, user) = learning_composer(&bytes);
        let mut c = c.with_reranker(FakeReranker::picking("版本"));
        user.add_phrase(&syl("ㄅㄢˇ ㄅㄣˇ"), "坂本");
        assert_eq!(type_text(&mut c, "1031p3"), "坂本");
    }

    #[test]
    fn a_learned_choice_fades_when_it_is_not_used() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, user) = learning_composer(&bytes);
        pick(&mut c, "1031p3", '2');
        c.key(Key::Enter);
        user.pass_days(14);
        assert_eq!(type_text(&mut c, "1031p3"), "坂本", "two weeks later");
        user.pass_days(166);
        assert_eq!(type_text(&mut c, "1031p3"), "版本", "half a year later");
        assert!(user.learned().is_empty(), "nothing is kept once it faded");
    }

    #[test]
    fn a_learned_choice_stays_as_long_as_it_is_used() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, user) = learning_composer(&bytes);
        pick(&mut c, "1031p3", '2');
        c.key(Key::Enter);
        for day in 0..400 {
            user.pass_days(1);
            press(&mut c, "1031p3");
            assert_eq!(
                c.key(Key::Enter)[0],
                Effect::Commit("坂本".into()),
                "day {day}"
            );
        }
    }

    #[test]
    fn a_learned_choice_never_outweighs_a_strong_context() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, _) = learning_composer(&bytes);
        // 選再多次，加分也不超過上限：「今天版本」的上下文仍然贏。
        for _ in 0..50 {
            press(&mut c, "1031p3");
            c.key(Key::Down);
            let list = candidates(&c.key(Key::Right)).unwrap().clone();
            let at = texts(&list).iter().position(|t| *t == "坂本").unwrap();
            c.key(Key::Char(char::from(b'1' + at as u8)));
            c.key(Key::Enter);
        }
        assert_eq!(type_text(&mut c, "1031p3"), "坂本");
        assert_eq!(type_text(&mut c, "rup wu0 1031p3"), "今天版本");
    }

    #[test]
    fn choosing_in_one_context_is_remembered_in_that_context() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, _) = learning_composer(&bytes);
        // 在「今天」之後手動選過一次，同樣的前文下次就對，即使基礎模型的 bigram 很強。
        press(&mut c, "rup wu0 1031p3");
        c.key(Key::Left);
        c.key(Key::Left);
        c.key(Key::Down);
        c.key(Key::Char('2'));
        assert_eq!(c.key(Key::Enter)[0], Effect::Commit("今天坂本".into()));
        assert_eq!(type_text(&mut c, "rup wu0 1031p3"), "今天坂本");
    }

    #[test]
    fn a_chosen_character_is_only_preferred_where_it_was_chosen() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, _) = learning_composer(&bytes);
        // 「你」之後選「市」兩次；單獨打 ㄕˋ 或接在別的字之後仍是「是」，但候選窗把選過的字排在畫面上的字後面。
        pick(&mut c, "su3g4", '2');
        assert_eq!(c.key(Key::Enter)[0], Effect::Commit("你市".into()));
        assert_eq!(
            type_text(&mut c, "su3g4"),
            "你是",
            "once is not enough after 你"
        );
        pick(&mut c, "su3g4", '2');
        assert_eq!(c.key(Key::Enter)[0], Effect::Commit("你市".into()));
        assert_eq!(type_text(&mut c, "su3g4"), "你市");
        assert_eq!(type_text(&mut c, "cl3g4"), "好是");
        assert_eq!(preedit(&press(&mut c, "g4")).text(), "是");
        let list = candidates(&c.key(Key::Down)).unwrap().clone();
        assert_eq!(texts(&list), ["是", "市"]);
    }

    /// 「溫水佳樹」：詞庫裡沒有「佳樹」，單字的加分又贏不了「家數」。
    fn name_dict_bytes() -> Vec<u8> {
        let mut b = DictBuilder::new();
        let p = Variant::Primary;
        b.add_phrase("溫水", &syl("ㄨㄣ ㄕㄨㄟˇ"), -5.2, p);
        b.add_phrase("我", &syl("ㄨㄛˇ"), -2.0, p);
        b.add_phrase("家", &syl("ㄐㄧㄚ"), -3.1, p);
        b.add_phrase("佳", &syl("ㄐㄧㄚ"), -4.0, p);
        b.add_phrase("數", &syl("ㄕㄨˋ"), -3.6, p);
        b.add_phrase("樹", &syl("ㄕㄨˋ"), -4.0, p);
        b.add_bigram("家", "數", -1.0);
        b.build()
    }

    /// 把游標移到第 `at` 格，選定候選窗裡的 `word`。
    fn choose_at(c: &mut Composer<BaseDict<'_>>, at: usize, word: &str) {
        c.key(Key::Home);
        for _ in 0..at {
            c.key(Key::Right);
        }
        let list = candidates(&c.key(Key::Down)).unwrap().clone();
        let n = texts(&list).iter().position(|t| *t == word).unwrap();
        c.key(Key::Char(char::from(b'1' + n as u8)));
    }

    #[test]
    fn characters_chosen_side_by_side_are_learned_as_one_word() {
        let bytes = name_dict_bytes();
        let (mut c, user) = learning_composer(&bytes);
        let keys = "jp gjo3ru8 gj4";
        assert_eq!(preedit(&press(&mut c, keys)).text(), "溫水家數");
        choose_at(&mut c, 2, "佳");
        choose_at(&mut c, 3, "樹");
        assert_eq!(c.key(Key::Enter)[0], Effect::Commit("溫水佳樹".into()));
        assert_eq!(type_text(&mut c, keys), "溫水佳樹");
        // 漏打聲調也找得到。
        assert_eq!(type_text(&mut c, "jp gjo3ru8 gj "), "溫水佳樹");
        assert_eq!(
            type_text(&mut c, "ru8 gj4"),
            "家數",
            "not chosen at the start"
        );
        // 只在「溫水」之後選過一次，別的地方還是原本的字，但候選窗裡有這個詞。
        assert_eq!(preedit(&press(&mut c, "ji3ru8 gj4")).text(), "我家數");
        c.key(Key::Home);
        c.key(Key::Right);
        assert_eq!(texts(candidates(&c.key(Key::Down)).unwrap())[1], "佳樹");
        c.reset();
        // 不用之後就忘掉，詞也跟著消失。
        user.pass_days(365);
        assert_eq!(type_text(&mut c, keys), "溫水家數");
    }

    #[test]
    fn a_word_learned_from_characters_can_be_rejected() {
        let bytes = name_dict_bytes();
        let (mut c, _) = learning_composer(&bytes);
        let keys = "jp gjo3ru8 gj4";
        press(&mut c, keys);
        choose_at(&mut c, 2, "佳");
        choose_at(&mut c, 3, "樹");
        c.key(Key::Enter);
        assert_eq!(preedit(&reject_first(&mut c, keys)).text(), "溫水家數");
        c.reset();
        assert_eq!(type_text(&mut c, keys), "溫水家數");
    }

    #[test]
    fn a_character_already_learned_joins_the_one_chosen_next_to_it() {
        let bytes = name_dict_bytes();
        let (mut c, user) = learning_composer(&bytes);
        let tree = Observation {
            reading: syl("ㄕㄨˋ"),
            word: "樹".into(),
            before: Some("佳".into()),
            picked: true,
        };
        user.learn(&[tree.clone(), tree]);
        let keys = "jp gjo3ru8 gj4";
        press(&mut c, keys);
        // 選了「佳」，「樹」就自動對了；下次兩個字都要對。
        choose_at(&mut c, 2, "佳");
        assert_eq!(c.key(Key::Enter)[0], Effect::Commit("溫水佳樹".into()));
        assert_eq!(type_text(&mut c, keys), "溫水佳樹");
    }

    #[test]
    fn a_rare_choice_is_remembered_even_when_its_tone_is_guessed() {
        let mut b = DictBuilder::new();
        let p = Variant::Primary;
        b.add_phrase("你", &syl("ㄋㄧˇ"), -2.5, p);
        // 「柿」是最少用的，排在容錯讀音的名額之外。
        let common = "是事市式世勢室視試示釋士氏逝適飾侍嗜拭誓";
        for (i, ch) in common.chars().enumerate() {
            b.add_phrase(&ch.to_string(), &syl("ㄕˋ"), -2.0 - 0.1 * i as f32, p);
        }
        b.add_phrase("柿", &syl("ㄕˋ"), -6.0, p);
        let bytes = b.build();
        let (mut c, user) = learning_composer(&bytes);
        let picked = Observation {
            reading: syl("ㄕˋ"),
            word: "柿".into(),
            before: Some("你".into()),
            picked: true,
        };
        user.learn(&[picked.clone(), picked]);
        assert_eq!(type_text(&mut c, "su3g4"), "你柿");
        assert_eq!(type_text(&mut c, "su3g "), "你柿", "tone left out");
    }

    #[test]
    fn choices_that_are_abandoned_or_erased_are_not_learned() {
        let bytes = user_dict_fixture_bytes();
        let abandon: [fn(&mut Composer<BaseDict<'_>>); 4] = [
            |c| drop(c.key(Key::Esc)),
            |c| c.reset(),
            // 選了又刪掉重打，再送出。
            |c| {
                c.key(Key::Backspace);
                c.key(Key::Backspace);
                press(c, "1031p3");
                c.key(Key::Enter);
            },
            // 選了又改選回來。
            |c| {
                c.key(Key::Down);
                c.key(Key::Char('2'));
                c.key(Key::Enter);
            },
        ];
        for (i, end) in abandon.into_iter().enumerate() {
            let (mut c, _) = learning_composer(&bytes);
            pick(&mut c, "1031p3", '2');
            end(&mut c);
            assert_eq!(type_text(&mut c, "1031p3"), "版本", "case {i}");
        }
    }

    #[test]
    fn sending_the_other_word_without_erasing_wins_it_back() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, user) = learning_composer(&bytes);
        // 沒選過字的讀音，送出再多次也不留紀錄。
        for _ in 0..20 {
            press(&mut c, "rup wu0 1031p3");
            c.key(Key::Enter);
        }
        assert!(user.learned().is_empty());

        // 在「你」之後選了三次「坂本」，別的地方也跟著優先。
        for n in ['2', '2', '1'] {
            assert_eq!(type_text(&mut c, "1031p3"), "版本");
            pick(&mut c, "su31031p3", n);
            assert_eq!(c.key(Key::Enter)[0], Effect::Commit("你坂本".into()));
        }
        assert_eq!(type_text(&mut c, "1031p3"), "坂本");
        // 按過退格的句子不算「未退格即送出」。
        for _ in 0..20 {
            press(&mut c, "rup wu0 1031p3su3");
            c.key(Key::Backspace);
            c.key(Key::Enter);
        }
        assert_eq!(type_text(&mut c, "1031p3"), "坂本");
        for _ in 0..20 {
            press(&mut c, "rup wu0 1031p3");
            c.key(Key::Enter);
        }
        assert_eq!(type_text(&mut c, "1031p3"), "版本");
        assert_eq!(
            type_text(&mut c, "su31031p3"),
            "你坂本",
            "never contradicted there"
        );
    }

    #[test]
    fn a_sentence_chosen_with_tab_counts_as_a_choice() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, _) = learning_composer(&bytes);
        press(&mut c, "1031p3");
        while preedit(&c.key(Key::Tab)).text() != "坂本" {}
        c.key(Key::Enter);
        assert_eq!(type_text(&mut c, "1031p3"), "坂本");
    }

    #[test]
    fn choosing_a_word_over_a_combination_of_shorter_words_is_remembered() {
        let mut b = DictBuilder::new();
        let p = Variant::Primary;
        b.add_phrase("與", &syl("ㄩˇ"), -2.3, p);
        b.add_phrase("水", &syl("ㄕㄨㄟˇ"), -2.4, p);
        b.add_phrase("雨水", &syl("ㄩˇ ㄕㄨㄟˇ"), -5.9, p);
        let bytes = b.build();
        let (mut c, _) = learning_composer(&bytes);
        assert_eq!(type_text(&mut c, "m3gjo3"), "與水");
        pick(&mut c, "m3gjo3", '2');
        assert_eq!(c.key(Key::Enter)[0], Effect::Commit("雨水".into()));
        assert_eq!(type_text(&mut c, "m3gjo3"), "雨水");
    }

    #[test]
    fn a_new_word_picked_character_by_character_twice_comes_out_whole() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, _) = learning_composer(&bytes);
        assert_eq!(type_text(&mut c, "vup dj4up "), "心庫因");
        for _ in 0..2 {
            for keys in ["vup ", "dj4", "up "] {
                for ch in keys.chars() {
                    c.key(if ch == ' ' { Key::Space } else { Key::Char(ch) });
                }
                c.key(Key::Down);
                c.key(Key::Char('2'));
            }
            assert_eq!(c.key(Key::Enter)[0], Effect::Commit("欣酷音".into()));
        }
        assert_eq!(type_text(&mut c, "vup dj4up "), "欣酷音");
    }

    #[test]
    fn removing_a_word_also_forgets_that_it_was_chosen() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, user) = learning_composer(&bytes);
        pick(&mut c, "1031p3", '2');
        c.key(Key::Enter);
        user.add_phrase(&syl("ㄅㄢˇ ㄅㄣˇ"), "坂本");
        let eff = reject_first(&mut c, "1031p3");
        assert_eq!(notice(&eff), Some(&Notice::Removed("坂本".into())));
        assert_eq!(preedit(&eff).text(), "版本");
        assert!(user.learned().is_empty());
    }

    /// 打一串按鍵後打開候選窗，對第一個候選按「別再這樣選」，不送出。
    fn reject_first(c: &mut Composer<BaseDict<'_>>, keys: &str) -> Vec<Effect> {
        press(c, keys);
        c.key(Key::Down);
        c.key(shift_delete())
    }

    /// 同 [`reject_first`]，連續兩句都按，每句都丟掉不送出。
    fn reject_first_twice(c: &mut Composer<BaseDict<'_>>, keys: &str) {
        for _ in 0..2 {
            reject_first(c, keys);
            c.reset();
        }
    }

    fn notice(effects: &[Effect]) -> Option<&Notice> {
        effects.iter().find_map(|e| match e {
            Effect::Notice(n) => Some(n),
            _ => None,
        })
    }

    #[test]
    fn rejecting_a_wrongly_learned_word_brings_the_usual_one_back() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, _) = learning_composer(&bytes);
        for n in ['2', '1', '1'] {
            pick(&mut c, "1031p3", n);
            assert_eq!(c.key(Key::Enter)[0], Effect::Commit("坂本".into()));
        }
        let eff = reject_first(&mut c, "1031p3");
        assert_eq!(notice(&eff), Some(&Notice::Rejected("坂本".into())));
        assert_eq!(preedit(&eff).text(), "版本");
        c.reset();
        assert_eq!(type_text(&mut c, "1031p3"), "版本");
        // 別的前文裡學到的加分也不再作用。
        assert_eq!(type_text(&mut c, "su31031p3"), "你版本");
    }

    #[test]
    fn pressing_again_on_the_rejected_word_restores_everything() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, _) = learning_composer(&bytes);
        pick(&mut c, "1031p3", '2');
        c.key(Key::Enter);
        reject_first(&mut c, "1031p3");
        c.key(Key::Left);
        let eff = c.key(shift_delete());
        assert_eq!(notice(&eff), Some(&Notice::Restored("坂本".into())));
        assert_eq!(preedit(&eff).text(), "坂本");
        let list = candidates(&eff).unwrap();
        assert_eq!(list.selected, 0);
        assert!(list.items.iter().all(|c| !c.demoted));
        c.reset();
        assert_eq!(type_text(&mut c, "1031p3"), "坂本", "still learned");
    }

    #[test]
    fn restoring_a_word_never_chosen_leaves_no_record() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, user) = learning_composer(&bytes);
        reject_first(&mut c, "1031p3");
        assert!(!user.learned().is_empty());
        c.key(Key::Left);
        c.key(shift_delete());
        assert!(user.learned().is_empty());
    }

    #[test]
    fn a_word_is_only_rejected_where_it_was_rejected() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, _) = learning_composer(&bytes);
        // 在「今天」之後不要「是」；別的地方不受影響。
        assert_eq!(
            preedit(&reject_first(&mut c, "rup wu0 g4")).text(),
            "今天市"
        );
        c.reset();
        assert_eq!(type_text(&mut c, "rup wu0 g4"), "今天市");
        assert_eq!(type_text(&mut c, "cl3g4"), "好是");
        assert_eq!(type_text(&mut c, "g4"), "是");
    }

    #[test]
    fn a_rejected_word_does_not_come_back_through_another_segmentation() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, _) = learning_composer(&bytes);
        // 「今天」之後：不能改斷成「今／天／版本」或「今天／版／本」又冒出同樣的字，
        // 基礎模型的 bigram 再強也一樣。
        let eff = reject_first(&mut c, "rup wu0 1031p3");
        assert_eq!(preedit(&eff).text(), "今天坂本");
        c.reset();
        assert_eq!(type_text(&mut c, "rup wu0 1031p3"), "今天坂本");
        assert_eq!(type_text(&mut c, "1031p3"), "版本");
    }

    #[test]
    fn a_rejected_word_does_not_come_back_as_separate_characters() {
        let mut b = DictBuilder::new();
        let p = Variant::Primary;
        // 「版／本」比「坂本」常用得多：只扣「版本」這個詞的話，畫面上的字不會變。
        b.add_phrase("版", &syl("ㄅㄢˇ"), -2.0, p);
        b.add_phrase("本", &syl("ㄅㄣˇ"), -2.0, p);
        b.add_phrase("版本", &syl("ㄅㄢˇ ㄅㄣˇ"), -3.0, p);
        b.add_phrase("坂本", &syl("ㄅㄢˇ ㄅㄣˇ"), -6.5, p);
        let bytes = b.build();
        let (mut c, _) = learning_composer(&bytes);
        assert_eq!(preedit(&reject_first(&mut c, "1031p3")).text(), "坂本");
        c.reset();
        reject_first(&mut c, "1031p3");
        c.reset();
        assert_eq!(type_text(&mut c, "1031p3"), "坂本");
    }

    #[test]
    fn a_word_without_a_reasonable_alternative_stays() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, _) = learning_composer(&bytes);
        // 「你好」沒有同音詞，拼成別的字只會更糟。
        let eff = reject_first(&mut c, "su3cl3");
        assert_eq!(preedit(&eff).text(), "你好");
    }

    #[test]
    fn choosing_a_rejected_word_again_clears_the_rejection() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, user) = learning_composer(&bytes);
        reject_first_twice(&mut c, "1031p3");
        assert_eq!(type_text(&mut c, "1031p3"), "坂本");
        pick(&mut c, "1031p3", '2');
        assert_eq!(c.key(Key::Enter)[0], Effect::Commit("版本".into()));
        assert_eq!(type_text(&mut c, "1031p3"), "版本");
        let learned = user.learned();
        assert!(
            learned
                .preferences()
                .iter()
                .all(|(_, p)| p.rejections == 0.0)
        );
    }

    #[test]
    fn a_rejection_fades() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, user) = learning_composer(&bytes);
        reject_first(&mut c, "rup wu0 1031p3");
        c.reset();
        user.pass_days(30);
        assert_eq!(
            type_text(&mut c, "rup wu0 1031p3"),
            "今天坂本",
            "a month later"
        );
        user.pass_days(150);
        assert_eq!(
            type_text(&mut c, "rup wu0 1031p3"),
            "今天版本",
            "half a year later"
        );
        assert!(user.learned().is_empty(), "nothing is kept once it faded");
    }

    #[test]
    fn rejecting_a_choice_made_in_this_sentence_undoes_it() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, _) = learning_composer(&bytes);
        pick(&mut c, "1031p3", '2');
        c.key(Key::Home);
        c.key(Key::Down);
        let eff = c.key(shift_delete());
        assert_eq!(notice(&eff), Some(&Notice::RejectedHere("坂本".into())));
        assert_eq!(preedit(&eff).text(), "版本");
    }

    #[test]
    fn the_reranker_never_brings_a_rejected_word_back() {
        let bytes = user_dict_fixture_bytes();
        let (c, _) = learning_composer(&bytes);
        let mut c = c.with_reranker(FakeReranker::picking("今天版本"));
        let eff = reject_first(&mut c, "rup wu0 1031p3");
        assert_eq!(preedit(&eff).text(), "今天坂本");
        c.reset();
        assert_eq!(type_text(&mut c, "rup wu0 1031p3"), "今天坂本");
    }

    #[test]
    fn several_words_can_be_rejected_in_one_go() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, _) = learning_composer(&bytes);
        reject_first(&mut c, "su3g4");
        let eff = c.key(shift_delete());
        let list = candidates(&eff).unwrap();
        let demoted: Vec<bool> = list.items.iter().map(|c| c.demoted).collect();
        assert_eq!((demoted, list.selected), (vec![true, true], 1));
    }

    #[test]
    fn a_rejection_after_a_word_does_not_reach_its_last_character() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, _) = learning_composer(&bytes);
        reject_first(&mut c, "rup wu0 g4");
        c.reset();
        assert_eq!(type_text(&mut c, "rup wu0 g4"), "今天市");
        assert_eq!(type_text(&mut c, "wu0 g4"), "天是");
    }

    #[test]
    fn undoing_a_rejection_keeps_the_earlier_ones() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, _) = learning_composer(&bytes);
        reject_first_twice(&mut c, "1031p3");
        // 「版本」現在排第二；再按一次又復原，前兩句按的仍然算數。
        press(&mut c, "1031p3");
        c.key(Key::Down);
        c.key(Key::Right);
        let eff = c.key(shift_delete());
        assert_eq!(notice(&eff), Some(&Notice::Rejected("版本".into())));
        let list = candidates(&eff).unwrap();
        let back = list.items.iter().position(|c| c.text == "版本").unwrap();
        for _ in back..list.selected {
            c.key(Key::Left);
        }
        let eff = c.key(shift_delete());
        assert_eq!(notice(&eff), Some(&Notice::Restored("版本".into())));
        c.reset();
        assert_eq!(type_text(&mut c, "1031p3"), "坂本");
    }

    #[test]
    fn undoing_a_rejection_brings_back_the_choice_made_in_this_sentence() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, _) = learning_composer(&bytes);
        pick(&mut c, "1031p3", '2');
        c.key(Key::Home);
        let list = candidates(&c.key(Key::Down)).unwrap().clone();
        for _ in 0..list.items.iter().position(|c| c.text == "坂本").unwrap() {
            c.key(Key::Right);
        }
        let eff = c.key(shift_delete());
        assert_eq!(preedit(&eff).text(), "版本");
        let list = candidates(&eff).unwrap();
        let back = list.items.iter().position(|c| c.text == "坂本").unwrap();
        for _ in back..list.selected {
            c.key(Key::Left);
        }
        let eff = c.key(shift_delete());
        assert_eq!(notice(&eff), Some(&Notice::Restored("坂本".into())));
        assert_eq!(preedit(&eff).text(), "坂本");
        assert!(preedit(&eff).segments[0].pinned);
    }

    #[test]
    fn a_rejection_lasts_when_the_word_before_it_is_sent_on_overflow() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, _) = learning_composer(&bytes);
        assert_eq!(preedit(&reject_first(&mut c, "su31031p3")).text(), "你坂本");
        c.key(Key::Esc);
        c.key(Key::End);
        let mut sent = String::new();
        for ch in "g4".repeat(MAX_SYLLABLES - 2).chars() {
            for e in c.key(Key::Char(ch)) {
                match e {
                    Effect::Commit(t) => sent += &t,
                    Effect::Preedit(p) if sent == "你" => {
                        assert!(p.text().starts_with("坂本"), "{}", p.text());
                    }
                    _ => {}
                }
            }
        }
        assert_eq!(sent, "你");
    }

    #[test]
    fn symbols_and_letters_cannot_be_rejected() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, user) = learning_composer(&bytes);
        press(&mut c, "su3");
        c.key(KeyEvent {
            shift: true,
            ..KeyEvent::plain(Key::Char('a'))
        });
        c.key(Key::Down);
        let eff = c.key(shift_delete());
        assert_eq!(notice(&eff), None);
        assert!(candidates(&eff).is_some());
        assert!(user.learned().is_empty());
    }

    #[test]
    fn the_first_segment_sent_on_overflow_is_learned() {
        let bytes = user_dict_fixture_bytes();
        let (mut c, _) = learning_composer(&bytes);
        pick(&mut c, "1031p3", '2');
        press(&mut c, &"g4".repeat(MAX_SYLLABLES - 1));
        c.reset();
        assert_eq!(type_text(&mut c, "1031p3"), "坂本");
    }

    #[test]
    fn n_best_agrees_with_the_first_choice_after_learning() {
        let bytes = user_dict_fixture_bytes();
        let fake = FakeReranker::picking("");
        let (c, _) = learning_composer(&bytes);
        let mut c = c.with_reranker(fake.clone());
        for _ in 0..2 {
            pick(&mut c, "su3g4", '2');
            c.key(Key::Enter);
        }
        let calls = fake.seen.lock().unwrap().len();
        assert_eq!(preedit(&press(&mut c, "su3g4")).text(), "你市");
        // 「市」是學到的，只有保留它的句子會交給重排器；有交的話第一句就是首選。
        for (_, texts) in &fake.seen.lock().unwrap()[calls..] {
            assert_eq!(texts[0], "你市");
        }
    }

    // ---- 中英混打 ----

    /// 常見字的真實讀音；另有「剋」「唷」這種和英文撞鍵的字。
    fn mixed_dict_bytes() -> Vec<u8> {
        let mut b = DictBuilder::new();
        for (text, zhuyin, score) in [
            ("我", "ㄨㄛˇ", -2.0),
            ("的", "ㄉㄜ˙", -1.2),
            ("你", "ㄋㄧˇ", -2.5),
            ("以", "ㄧˇ", -2.9),
            ("好", "ㄏㄠˇ", -2.4),
            ("新", "ㄒㄧㄣ", -3.0),
            ("因", "ㄧㄣ", -3.0),
            ("開", "ㄎㄞ", -3.0),
            ("果", "ㄍㄨㄛˇ", -3.8),
            ("用", "ㄩㄥˋ", -2.6),
            ("壞", "ㄏㄨㄞˋ", -3.5),
            ("了", "ㄌㄜ˙", -1.5),
            ("運", "ㄩㄣˋ", -3.5),
            ("誰", "ㄕㄟˊ", -3.2),
            ("看", "ㄎㄢˋ", -2.8),
            ("今天", "ㄐㄧㄣ ㄊㄧㄢ", -3.2),
            ("天氣", "ㄊㄧㄢ ㄑㄧˋ", -3.9),
            ("很", "ㄏㄣˇ", -2.7),
            ("妮", "ㄋㄧ", -5.0),
        ] {
            b.add_phrase(text, &syl(zhuyin), score, Variant::Primary);
        }
        b.build()
    }

    /// 照使用者按的鍵打：大寫是 Shift 加字母。預設的設定（不自動補聲調），打開中英混打。
    fn mixed_event(c: char) -> KeyEvent {
        KeyEvent {
            shift: c.is_ascii_uppercase(),
            strict_tones: true,
            mixed_english: true,
            ..KeyEvent::plain(match c {
                ' ' => Key::Space,
                '\n' => Key::Enter,
                '\u{8}' => Key::Backspace,
                c => Key::Char(c.to_ascii_lowercase()),
            })
        }
    }

    /// 打 `keys` 再按 Enter，回傳送出的文字；`tones` 是自動補聲調。
    fn type_mixed_with(tones: bool, keys: &str) -> String {
        let bytes = mixed_dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        let mut sent = String::new();
        for key in keys.chars().chain(['\n']) {
            let event = KeyEvent {
                strict_tones: !tones,
                ..mixed_event(key)
            };
            let accepted = c.accepts(event);
            let effects = c.key(event);
            assert_eq!(accepted, !effects.contains(&Effect::PassThrough), "{keys}");
            for e in effects {
                if let Effect::Commit(t) = e {
                    sent.push_str(&t);
                }
            }
        }
        sent
    }

    fn type_mixed(keys: &str) -> String {
        type_mixed_with(false, keys)
    }

    #[test]
    fn common_english_is_kept_as_typed_without_switching_modes() {
        for text in [
            "iPhone",
            "iphone",
            "hello",
            "the",
            "you",
            "is",
            "cat",
            "email",
            "google",
            "NBA",
            "YouTube",
            "Jason",
            "hello world",
            "let me check",
            "don't",
            "hello, world",
            "github.com",
            "README.md",
            "USB3",
            "iphone16",
            "getElementById",
            "kubectl",
            "println",
        ] {
            assert_eq!(type_mixed(text), text);
        }
    }

    #[test]
    fn english_right_before_or_after_chinese_needs_no_space() {
        for (keys, text) in [
            ("iPhoneji3", "iPhone我"),
            ("iphoneji3", "iphone我"),
            ("iphonesu3", "iphone你"),
            ("iPhonecj94xk7", "iPhone壞了"),
            ("appd9 ", "app開"),
            ("googleji3", "google我"),
            ("jobji3", "job我"),
            ("dogji3", "dog我"),
            ("Aji3", "A我"),
            ("NBAcp3", "NBA很"),
            ("kubectlji3", "kubectl我"),
            ("ji3m/4iPhone", "我用iPhone"),
            ("ji32k7iphone cj94xk7", "我的iphone 壞了"),
        ] {
            assert_eq!(type_mixed(keys), text, "{keys}");
        }
    }

    #[test]
    fn zhuyin_stays_zhuyin_with_mixed_english_on() {
        for (keys, text) in [
            ("su3cl3", "你好"),
            ("rup wu0 wu0 fu4cp3cl3", "今天天氣很好"),
            // 和英文撞鍵的音節：up、mp4、go6。
            ("up ", "因"),
            ("mp4", "運"),
            ("go6", "誰"),
            ("vup ", "新"),
            // 改了一個符號、倒著打。
            ("wsu3", "你"),
            ("us3", "你"),
            ("ij3", "我"),
            ("ije3", "果"),
        ] {
            assert_eq!(type_mixed(keys), text, "{keys}");
        }
    }

    #[test]
    fn mixed_english_works_with_tone_guessing_on() {
        for (keys, text) in [
            ("iPhone", "iPhone"),
            ("hello world", "hello world"),
            ("iphoneji3", "iphone我"),
            ("ji3m/4iPhone", "我用iPhone"),
            // 沒打聲調的注音仍是注音，包括剛好拼成英文字的。
            ("sucl", "你好"),
            ("ji2ksucl", "我的你好"),
            ("go", "誰"),
            ("god0", "誰看"),
            // 大寫字母前面是完整的音節，不是同一個詞。
            ("jiA", "我A"),
        ] {
            assert_eq!(type_mixed_with(true, keys), text, "{keys}");
        }
    }

    #[test]
    fn mixed_english_is_off_by_default() {
        let bytes = mixed_dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        let mut plain = |keys: &str| -> Vec<Effect> {
            let events = keys.chars().map(|k| KeyEvent {
                mixed_english: false,
                ..mixed_event(k)
            });
            events.flat_map(|e| c.key(e)).collect()
        };
        let effects = plain("the");
        let Some(Effect::Preedit(p)) = effects.last() else {
            panic!("{effects:?}")
        };
        assert_eq!(p.pending, "ㄍ");
        // Shift 加字母仍是小寫英文。
        let effects = plain("\u{8}A\n");
        assert!(effects.contains(&Effect::Commit("a".into())), "{effects:?}");
    }

    #[test]
    fn english_is_shown_while_typing_and_can_be_erased() {
        let bytes = mixed_dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        let mut pending = |key: char| preedit(&c.key(mixed_event(key))).pending.clone();
        let shown: Vec<String> = "hello".chars().map(&mut pending).collect();
        assert_eq!(shown.last().unwrap(), "hello");
        assert_eq!(pending('\u{8}'), "hell");
        assert_eq!(pending('\u{8}'), "ㄍㄠ", "看不出是英文時照注音顯示");
        for _ in 0..3 {
            pending('\u{8}');
        }
        assert!(c.is_empty());
        // 游標在句中也一樣，前後的字不動。
        for k in "su3cl3".chars() {
            c.key(mixed_event(k));
        }
        c.key(Key::Left);
        for k in "iPhone".chars() {
            c.key(mixed_event(k));
        }
        assert_eq!(
            c.key(mixed_event('\n'))[0],
            Effect::Commit("你iPhone好".into())
        );
    }

    #[test]
    fn unfinished_english_is_kept_by_punctuation_arrows_and_mode_changes() {
        let bytes = mixed_dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        let hello = |c: &mut Composer<BaseDict<'_>>| {
            for k in "hello".chars() {
                c.key(mixed_event(k));
            }
        };
        hello(&mut c);
        let comma = KeyEvent {
            shift: true,
            ..mixed_event(',')
        };
        assert_eq!(c.key(comma)[0], Effect::Commit("hello，".into()));
        hello(&mut c);
        assert_eq!(preedit(&c.key(Key::Left)).text(), "hello");
        c.reset();
        hello(&mut c);
        assert_eq!(preedit(&c.mode_changed()).text(), "hello");
        c.reset();
        hello(&mut c);
        c.key(Key::Esc);
        assert!(c.is_empty());
    }

    #[test]
    fn numbers_after_a_space_stay_numbers() {
        for tones in [false, true] {
            for text in [
                "Windows 7",
                "Windows 11",
                "iPhone 16",
                "iPhone 16 Pro",
                "iPhone 30 ",
                "Python 3.14",
                "x = 3",
            ] {
                let keys = text.replace('x', "X");
                assert_eq!(type_mixed_with(tones, &keys), keys);
            }
        }
        for (keys, text) in [
            ("iPhone 16ji3", "iPhone 16我"),
            ("iPhone 7su3", "iPhone 7你"),
            ("iPhone 30ji3", "iPhone 30我"),
            // 空格後面拼得成字的仍是注音。
            ("iPhone 2k7", "iPhone 的"),
            ("iPhone d9 ", "iPhone 開"),
        ] {
            assert_eq!(type_mixed(keys), text, "{keys}");
        }
        // 前面不是空格時，單獨的聲調鍵照舊沒有作用。
        assert_eq!(type_mixed("ji37"), "我");
    }

    #[test]
    fn shifted_symbols_without_chinese_punctuation_belong_to_the_english_word() {
        let bytes = mixed_dict_bytes();
        for (keys, text) in [
            (&["user", "2", "gmail.com"][..], "user@gmail.com"),
            (&["hello", "-", "world"][..], "hello_world"),
            (&["C", "=", "", "=", ""][..], "C++"),
            (&["ji3", "2", "ji3"][..], "我我"),
        ] {
            let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
            for (i, part) in keys.iter().enumerate() {
                for k in part.chars() {
                    c.key(KeyEvent {
                        shift: i % 2 == 1 || k.is_ascii_uppercase(),
                        ..mixed_event(k)
                    });
                }
            }
            assert_eq!(c.key(mixed_event('\n'))[0], Effect::Commit(text.into()));
        }
    }

    #[test]
    fn erased_symbols_do_not_come_back_as_english() {
        // ㄋ 蓋掉 ㄊ，退格後什麼都不剩。
        assert_eq!(type_mixed_with(true, "ws\u{8}A"), "A");
        assert_eq!(type_mixed_with(true, "ji3ws\u{8}A"), "我A");
        assert_eq!(type_mixed("ws\u{8}\u{8}A"), "A");
    }

    #[test]
    fn long_english_overflows_without_losing_letters() {
        for tones in [false, true] {
            let text = "hello ".repeat(12);
            assert_eq!(type_mixed_with(tones, &text), text);
        }
    }
}
