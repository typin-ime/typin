//! 組字狀態機（Seam A）：任意按鍵序列，穿插切換模式、重置與周邊文字。
//!
//! 輸入的格式：前兩個位元組是設定（[`Settings`]），之後每個位元組是一個動作。可見的 ASCII 字元
//! 就是那個鍵，所以種子與找到的輸入大致看得懂；其他見 [`Input::step`]。

use std::sync::{Arc, OnceLock};

use ime_core::composer::MAX_SYLLABLES;
use ime_core::decoder::Hypothesis;
use ime_core::{
    BaseDict, CandidateList, Chord, Composer, Date, DictBuilder, Effect, EmojiTable, FuzzySounds,
    GlyphTable, Key, KeyEvent, MemoryUserDict, Modifiers, Notice, Preedit, QuickPhrases, Reranker,
    Shortcuts, Syllable, SymbolTable, UserDictData, Variant,
};

pub fn composer(data: &[u8]) {
    let mut input = Input {
        bytes: data,
        syllables_left: MAX_SYLLABLES + 4,
    };
    let settings = Settings::read(&mut input);
    let user_dict = Arc::new(MemoryUserDict::new());
    let mut composer = Composer::with_resources(dict(), symbols(), user_dict.clone());
    if settings.rerank {
        composer = composer.with_reranker(Arc::new(AnyChoice));
    }
    if settings.pack {
        composer = composer.with_phrase_pack(pack());
    }
    if settings.special_input {
        composer.set_emoji(emoji());
        composer.set_quick_phrases(Arc::new(QuickPhrases::parse(QUICK_PHRASES)));
        composer.set_numerals(true);
        composer.set_today(Date::new(2026, 12, 31));
        composer.set_glyphs(glyphs(0));
    }
    let mut resets = 0;
    // 宿主裡送出的字。
    let mut document = String::new();
    while let Some(step) = input.step(&settings) {
        match step {
            Step::Key(event) => press(&mut composer, event, &mut document),
            Step::Syllables(count) => {
                for c in SYLLABLES.iter().cycle().take(count).flat_map(|s| s.chars()) {
                    let key = if c == ' ' { Key::Space } else { Key::Char(c) };
                    press(&mut composer, settings.event(key, 0), &mut document);
                }
            }
            Step::ModeChanged => {
                let effects = composer.mode_changed();
                check(&composer, &effects);
            }
            Step::Reset => {
                composer.reset();
                assert!(composer.is_empty());
                // 使用者可以在兩次組字之間改偏好；剛送出的字仍要放得回來。
                resets += 1;
                if settings.special_input {
                    composer.set_glyphs(glyphs(resets));
                }
            }
            Step::Surrounding(text) => composer.set_surrounding_text(&text),
            Step::Reconvert([before, selected, after]) => {
                let was_empty = composer.is_empty();
                match composer.reconvert_selection(&before, &selected, &after) {
                    Ok(effects) => {
                        assert!(was_empty, "組字中不能重新轉換");
                        // 使用者的文字一個字都不能變。
                        assert_eq!(effects[0], Effect::Reclaim(selected.clone()));
                        let Effect::Preedit(p) = &effects[1] else {
                            panic!("收回之後要有組字區：{effects:?}");
                        };
                        assert_eq!(p.text(), selected);
                        check(&composer, &effects);
                        document = before;
                    }
                    Err(_) => assert_eq!(composer.is_empty(), was_empty),
                }
            }
            Step::ReconvertSent => {
                let effects = composer.reconvert(&document);
                if let Some(Effect::Reclaim(sent)) = effects.first() {
                    let Effect::Preedit(p) = &effects[1] else {
                        panic!("收回之後要有組字區：{effects:?}");
                    };
                    // 快速片語的換行在組字區是別的符號。
                    if !sent.contains('\n') {
                        assert_eq!(p.text(), *sent);
                    }
                    let rest = document.strip_suffix(sent.as_str());
                    document = rest.expect("只能收回游標前的字").to_owned();
                    check(&composer, &effects);
                }
            }
            Step::PassDays(days) => user_dict.pass_days(days),
        }
    }
}

/// 送一個按鍵。薄殼先問 `accepts` 再送；兩邊不一致，宿主就會掉字或重複打字。
fn press(composer: &mut Composer<BaseDict<'_>>, event: KeyEvent, document: &mut String) {
    let accepted = composer.accepts(event);
    let effects = composer.key(event);
    assert_eq!(
        accepted,
        !effects.contains(&Effect::PassThrough),
        "{event:?} -> {effects:?}"
    );
    check(composer, &effects);
    for effect in effects {
        if let Effect::Commit(text) = effect {
            document.push_str(&text);
        }
    }
}

/// 每次回傳的效果都要是薄殼畫得出來的狀態。
fn check(composer: &Composer<BaseDict<'_>>, effects: &[Effect]) {
    let mut last = None;
    for effect in effects {
        match effect {
            Effect::Preedit(p) => {
                check_preedit(p);
                last = Some(p);
            }
            Effect::Candidates(list) => {
                let shown = last.expect("候選窗一定跟在組字區之後");
                check_candidates(list, shown);
            }
            Effect::Commit(text) => assert!(!text.is_empty(), "送出空字串"),
            Effect::Reclaim(text) => assert!(!text.is_empty(), "收回空字串"),
            Effect::Notice(
                Notice::Rejected(word)
                | Notice::RejectedHere(word)
                | Notice::Restored(word)
                | Notice::Removed(word),
            ) => assert!(!word.is_empty(), "通知要說是哪個詞"),
            Effect::HideCandidates | Effect::PassThrough => {}
        }
    }
    if let Some(p) = last {
        assert_eq!(p.is_empty(), composer.is_empty(), "{effects:?}");
    }
}

fn syllables(p: &Preedit) -> usize {
    p.segments.iter().map(|s| s.syllables).sum()
}

fn check_preedit(p: &Preedit) {
    let total = syllables(p);
    // 整整一個組字區連同後面的標點送出後，重新轉換會多那一個標點。
    assert!(total <= MAX_SYLLABLES + 1, "組字區有 {total} 個音節");
    assert!(p.cursor <= total, "游標 {} 超出 {total}", p.cursor);
    assert!(!(p.selected && p.is_empty()), "沒有字可以選取");
    for s in &p.segments {
        assert!(s.syllables > 0 && !s.text.is_empty(), "空的段落 {s:?}");
        assert!(!s.text.contains('\n'), "組字區只有一行 {s:?}");
    }
}

fn check_candidates(list: &CandidateList, shown: &Preedit) {
    assert!(list.selected < list.items.len(), "{list:?}");
    assert!(!list.page_items().is_empty());
    for c in &list.items {
        assert!(!c.text.is_empty(), "{c:?}");
        assert!(c.start + c.syllables <= syllables(shown), "{c:?}");
    }
    if let Some(lookup) = &list.lookup {
        assert_eq!(lookup.text.chars().count(), 1, "只查一個字");
        let readings: Vec<_> = lookup.readings.iter().map(|r| r.syllable).collect();
        let first = readings.first().expect("至少有目前的讀音");
        assert!(!readings[1..].contains(first), "{lookup:?}");
    }
}

/// 一次執行裡不變的設定。
struct Settings {
    strict_tones: bool,
    strict_keys: bool,
    halfwidth_punctuation: bool,
    rerank: bool,
    pack: bool,
    mixed_english: bool,
    special_input: bool,
    shortcuts: Shortcuts,
    fuzzy: FuzzySounds,
}

impl Settings {
    fn read(input: &mut Input<'_>) -> Self {
        let bits = input.byte().unwrap_or(0);
        Self {
            strict_tones: bits & 1 != 0,
            strict_keys: bits & 2 != 0,
            halfwidth_punctuation: bits & 4 != 0,
            rerank: bits & 8 != 0,
            pack: bits & 16 != 0,
            mixed_english: bits & 32 != 0,
            special_input: bits & 64 != 0,
            shortcuts: if bits & 128 != 0 {
                OTHER_SHORTCUTS
            } else {
                Shortcuts::DEFAULT
            },
            fuzzy: FuzzySounds(input.byte().unwrap_or(0)),
        }
    }

    /// `bits` 由低到高是 Shift、Ctrl、Alt、Caps Lock、英文模式、全形。
    fn event(&self, key: Key, bits: u8) -> KeyEvent {
        KeyEvent {
            key,
            shift: bits & 1 != 0,
            ctrl: bits & 2 != 0,
            alt: bits & 4 != 0,
            caps_lock: bits & 8 != 0,
            english: bits & 16 != 0,
            fullwidth: bits & 32 != 0,
            halfwidth_punctuation: self.halfwidth_punctuation,
            strict_tones: self.strict_tones,
            strict_keys: self.strict_keys,
            fuzzy: self.fuzzy,
            mixed_english: self.mixed_english,
            shortcuts: self.shortcuts,
        }
    }
}

/// 使用者改過的快捷鍵：Ctrl+Shift+D、Alt+2–9 與 F8。
const OTHER_SHORTCUTS: Shortcuts = Shortcuts {
    reject: Chord {
        key: Key::Char('d'),
        modifiers: Modifiers {
            shift: true,
            ctrl: true,
            alt: false,
        },
    },
    add_phrase: Modifiers {
        shift: false,
        ctrl: false,
        alt: true,
    },
    symbols: Chord {
        key: Key::F(8),
        modifiers: Modifiers {
            shift: false,
            ctrl: false,
            alt: false,
        },
    },
};

enum Step {
    Key(KeyEvent),
    /// 連續打這麼多個 [`SYLLABLES`]。
    Syllables(usize),
    ModeChanged,
    Reset,
    Surrounding(String),
    /// 重新轉換選取的文字：前文、選取的文字、後文。
    Reconvert([String; 3]),
    /// 重新轉換剛送出的那一段。
    ReconvertSent,
    PassDays(u32),
}

/// 一次打很多音節時輪流打的：天、今、市、場。組字區的上限要四十幾個音節才碰得到。
const SYLLABLES: [&str; 4] = ["wu0 ", "rup ", "g4", "t;3"];

/// 別人寫好的文字，重新轉換從中取一段：有同音詞、破音字、擴充區漢字、字數與音節數不同的詞、
/// 查不到的字與標點。
const WRITTEN: &str = "今天天氣你好，西安的市場有一𠀀魚ＯＫ啦！適場事實他得龘abc郝橋";
const WRITTEN_CHARS: usize = 32;

/// 整個會當成數字或日期的選取，以及很像但不是的。
const NUMBERS: [&str; 10] = [
    "1234",
    " 1,234 ",
    "０９１２",
    "7",
    "1234567890123456789012345678901234567890",
    "2026年",
    "民國115年12月25日",
    "2026/12/25",
    "12.5",
    "2026年2月30日",
];

const NAMED_KEYS: [Key; 16] = [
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
    Key::F(5),
    Key::F(8),
];

struct Input<'a> {
    bytes: &'a [u8],
    /// `0xC5` 還能打幾個音節；長句很慢，不設上限的話 fuzzer 會把它當成卡住。
    syllables_left: usize,
}

impl Input<'_> {
    fn byte(&mut self) -> Option<u8> {
        let (&first, rest) = self.bytes.split_first()?;
        self.bytes = rest;
        Some(first)
    }

    /// 一個位元組對應的鍵：`0x00`–`0x0F` 是 [`NAMED_KEYS`]，空白與可見字元是它自己。
    fn plain_key(byte: u8) -> Option<Key> {
        match byte {
            b' ' => Some(Key::Space),
            0x21..=0x7E => Some(Key::Char(byte.into())),
            _ => NAMED_KEYS.get(usize::from(byte)).copied(),
        }
    }

    /// 下一個動作；輸入用完或動作不完整時是 `None`。
    ///
    /// - `0x80`–`0xBF`：低 6 位元是修飾鍵與模式，下一個位元組是鍵。
    /// - `0xC0`：切換中英模式。`0xC1`：重置。`0xC2 n`：過 n 天。
    /// - `0xC3 n …`：接下來 n 個位元組是周邊文字。
    /// - `0xC4 a b c`：碼點是 `abc`（大端序）的字元鍵，薄殼不會送、但協定允許。
    /// - `0xC5 n`：連續打 n 個音節（一次執行合計最多比 [`MAX_SYLLABLES`] 多一點）。
    /// - `0xC6 b s a`：重新轉換 [`WRITTEN`] 中間的一段，前文、選取、後文各有 b、s、a 個字。
    /// - `0xC7 n`：重新轉換 [`NUMBERS`] 的第 n 個。
    /// - `0xC8`：重新轉換剛送出的那一段。
    /// - 其他：略過。
    fn step(&mut self, settings: &Settings) -> Option<Step> {
        loop {
            let byte = self.byte()?;
            let (key, bits) = match byte {
                0x80..=0xBF => (Self::plain_key(self.byte()?), byte & 0x3F),
                0xC0 => return Some(Step::ModeChanged),
                0xC1 => return Some(Step::Reset),
                0xC8 => return Some(Step::ReconvertSent),
                0xC2 => return Some(Step::PassDays(self.byte()?.into())),
                0xC3 => {
                    let len = usize::from(self.byte()?).min(self.bytes.len());
                    let (text, rest) = self.bytes.split_at(len);
                    self.bytes = rest;
                    return Some(Step::Surrounding(String::from_utf8_lossy(text).into()));
                }
                0xC4 => {
                    let code = u32::from_be_bytes([0, self.byte()?, self.byte()?, self.byte()?]);
                    (char::from_u32(code).map(Key::Char), 0)
                }
                0xC5 => {
                    let count = usize::from(self.byte()?).min(self.syllables_left);
                    self.syllables_left -= count;
                    return Some(Step::Syllables(count));
                }
                0xC6 => {
                    let mut chars = WRITTEN.chars().cycle();
                    let mut part = |max: usize| -> Option<String> {
                        let count = usize::from(self.byte()?) % max;
                        Some(chars.by_ref().take(count).collect())
                    };
                    let parts = [part(WRITTEN_CHARS)?, part(MAX_SYLLABLES + 2)?, part(8)?];
                    return Some(Step::Reconvert(parts));
                }
                0xC7 => {
                    let text = NUMBERS[usize::from(self.byte()?) % NUMBERS.len()];
                    return Some(Step::Reconvert([String::new(), text.into(), String::new()]));
                }
                _ => (Self::plain_key(byte), 0),
            };
            let Some(key) = key else { continue };
            return Some(Step::Key(settings.event(key, bits)));
        }
    }
}

/// 什麼都可能挑的重排器，包括超出範圍的索引；同樣的輸入一定挑同一個，找到的問題才能重現。
#[derive(Debug)]
struct AnyChoice;

impl Reranker for AnyChoice {
    fn n_best(&self) -> usize {
        10
    }

    fn rerank(&self, surrounding: &str, candidates: &[Hypothesis]) -> Option<usize> {
        assert!(candidates.len() >= 2, "只有一句就不必重排");
        let sum = candidates
            .iter()
            .flat_map(|h| h.text().into_bytes())
            .chain(surrounding.bytes())
            .fold(0usize, |sum, b| sum.wrapping_mul(31) + usize::from(b) % 31);
        (sum % 13 != 12).then_some(sum % 13)
    }
}

fn reading(zhuyin: &str) -> Vec<Syllable> {
    zhuyin
        .split_whitespace()
        .map(|s| s.parse().expect("固定的音節"))
        .collect()
}

/// 小詞庫：同音字、長短詞重疊、字數與音節數不同的詞、擴充區漢字，以及連接它們的 bigram。
fn dict() -> BaseDict<'static> {
    const WORDS: &[(&str, &str, f32)] = &[
        ("你", "ㄋㄧˇ", -2.5),
        ("擬", "ㄋㄧˇ", -4.5),
        ("好", "ㄏㄠˇ", -2.4),
        ("郝", "ㄏㄠˇ", -5.0),
        ("你好", "ㄋㄧˇ ㄏㄠˇ", -4.0),
        ("是", "ㄕˋ", -1.5),
        ("市", "ㄕˋ", -3.5),
        ("事", "ㄕˋ", -3.0),
        ("試", "ㄕˋ", -3.6),
        ("室", "ㄕˋ", -3.7),
        ("式", "ㄕˋ", -3.8),
        ("世", "ㄕˋ", -3.9),
        ("士", "ㄕˋ", -4.0),
        ("視", "ㄕˋ", -4.1),
        ("示", "ㄕˋ", -4.2),
        ("勢", "ㄕˋ", -4.3),
        ("適", "ㄕˋ", -4.4),
        ("四", "ㄙˋ", -3.0),
        ("詩", "ㄕ", -4.0),
        ("時", "ㄕˊ", -3.0),
        ("場", "ㄔㄤˇ", -3.0),
        ("市場", "ㄕˋ ㄔㄤˇ", -3.8),
        ("事實", "ㄕˋ ㄕˊ", -4.1),
        ("今", "ㄐㄧㄣ", -3.5),
        ("天", "ㄊㄧㄢ", -3.0),
        ("今天", "ㄐㄧㄣ ㄊㄧㄢ", -3.2),
        ("天氣", "ㄊㄧㄢ ㄑㄧˋ", -3.9),
        ("氣", "ㄑㄧˋ", -3.6),
        ("今天天氣", "ㄐㄧㄣ ㄊㄧㄢ ㄊㄧㄢ ㄑㄧˋ", -6.0),
        ("一", "ㄧ", -2.0),
        ("一", "ㄧˋ", -2.6),
        ("以", "ㄧˇ", -2.7),
        ("衣", "ㄧ", -4.0),
        ("他", "ㄊㄚ", -2.2),
        ("她", "ㄊㄚ", -2.6),
        ("的", "ㄉㄜ˙", -1.2),
        ("得", "ㄉㄜˊ", -2.6),
        ("安", "ㄢ", -3.6),
        ("西安", "ㄒㄧ ㄢ", -4.6),
        ("先", "ㄒㄧㄢ", -3.1),
        ("西", "ㄒㄧ", -3.4),
        ("魚", "ㄩˊ", -3.6),
        ("𠀀", "ㄩˊ", -7.0),
        ("ＯＫ啦", "ㄡ ㄎㄟ", -5.0),
        ("歐", "ㄡ", -4.6),
    ];
    static BYTES: OnceLock<Vec<u8>> = OnceLock::new();
    let bytes = BYTES.get_or_init(|| {
        let mut b = DictBuilder::new();
        for &(text, zhuyin, score) in WORDS {
            b.add_phrase(text, &reading(zhuyin), score, Variant::Primary);
        }
        b.add_phrase("的", &reading("ㄉㄧˋ"), -4.0, Variant::Uncommon);
        b.add_bigram("市", "場", -0.3);
        b.add_bigram("今天", "天氣", -0.5);
        b.add_bigram("他", "的", -0.4);
        b.build()
    });
    BaseDict::from_bytes(bytes).expect("剛建好的詞庫")
}

fn symbols() -> Arc<SymbolTable> {
    static TABLE: OnceLock<Arc<SymbolTable>> = OnceLock::new();
    Arc::clone(TABLE.get_or_init(|| {
        let text = include_str!("../../../data/symbols.txt");
        Arc::new(SymbolTable::parse(text).expect("隨附的符號表"))
    }))
}

/// 跨詞的、同一個詞兩個的、多行的、英文的，以及換上的字數剛好等於音節數的。
const QUICK_PHRASES: &str = "\
你好 您好，\\n請問
你好 哈囉
是你 一二
市場 市場街 1 號
abc 縮寫
";

/// 第 `n` 次換上的字形偏好：換成 UTF-8 長度不同的字、只換一種讀音、反過來，以及沒有偏好。
fn glyphs(n: usize) -> Arc<GlyphTable> {
    const TABLES: [&str; 3] = ["事 𠀀\n市 是\n一 壹 ㄧˋ\n好 郝\n", "是 市\n郝 好\n", ""];
    Arc::new(GlyphTable::parse(TABLES[n % TABLES.len()]))
}

fn emoji() -> Arc<EmojiTable> {
    static TABLE: OnceLock<Arc<EmojiTable>> = OnceLock::new();
    Arc::clone(TABLE.get_or_init(|| {
        let table = EmojiTable::parse(
            include_str!("../../../data/emoji.txt"),
            include_str!("../../../data/emoji-picks.txt"),
        );
        Arc::new(table.expect("隨附的表情資料"))
    }))
}

fn pack() -> Arc<UserDictData> {
    static PACK: OnceLock<Arc<UserDictData>> = OnceLock::new();
    Arc::clone(PACK.get_or_init(|| {
        let mut data = UserDictData::new();
        for (text, zhuyin) in [
            ("郝橋", "ㄏㄠˇ ㄑㄧㄠˊ"),
            ("適場", "ㄕˋ ㄔㄤˇ"),
            ("泥好", "ㄋㄧˇ ㄏㄠˇ"),
        ] {
            data.insert_added(reading(zhuyin), text.to_owned());
        }
        data.insert_hidden(reading("ㄕˋ ㄕˊ"), "事實".to_owned());
        Arc::new(data)
    }))
}
