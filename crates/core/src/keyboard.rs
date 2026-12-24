//! 鍵盤配列與單一音節的組字。
//!
//! 目前只有大千配列。配列以表格驅動，之後新增倚天、許氏、漢語拼音時只需加表。

use std::sync::OnceLock;

use crate::syllable::{Final, Initial, Medial, Syllable, Tone};

/// 一個按鍵代表的注音符號。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Symbol {
    Initial(Initial),
    Medial(Medial),
    Final(Final),
    Tone(Tone),
}

/// 大千配列：按鍵 → 注音符號。空白鍵是第一聲。
fn daqian(key: char) -> Option<Symbol> {
    let symbol = match key {
        '1' => Symbol::Initial(Initial::B),
        'q' => Symbol::Initial(Initial::P),
        'a' => Symbol::Initial(Initial::M),
        'z' => Symbol::Initial(Initial::F),
        '2' => Symbol::Initial(Initial::D),
        'w' => Symbol::Initial(Initial::T),
        's' => Symbol::Initial(Initial::N),
        'x' => Symbol::Initial(Initial::L),
        'e' => Symbol::Initial(Initial::G),
        'd' => Symbol::Initial(Initial::K),
        'c' => Symbol::Initial(Initial::H),
        'r' => Symbol::Initial(Initial::J),
        'f' => Symbol::Initial(Initial::Q),
        'v' => Symbol::Initial(Initial::X),
        '5' => Symbol::Initial(Initial::Zh),
        't' => Symbol::Initial(Initial::Ch),
        'g' => Symbol::Initial(Initial::Sh),
        'b' => Symbol::Initial(Initial::R),
        'y' => Symbol::Initial(Initial::Z),
        'h' => Symbol::Initial(Initial::C),
        'n' => Symbol::Initial(Initial::S),
        'u' => Symbol::Medial(Medial::I),
        'j' => Symbol::Medial(Medial::U),
        'm' => Symbol::Medial(Medial::Yu),
        '8' => Symbol::Final(Final::A),
        'i' => Symbol::Final(Final::O),
        'k' => Symbol::Final(Final::E),
        ',' => Symbol::Final(Final::Eh),
        '9' => Symbol::Final(Final::Ai),
        'o' => Symbol::Final(Final::Ei),
        'l' => Symbol::Final(Final::Ao),
        '.' => Symbol::Final(Final::Ou),
        '0' => Symbol::Final(Final::An),
        'p' => Symbol::Final(Final::En),
        ';' => Symbol::Final(Final::Ang),
        '/' => Symbol::Final(Final::Eng),
        '-' => Symbol::Final(Final::Er),
        ' ' => Symbol::Tone(Tone::First),
        '6' => Symbol::Tone(Tone::Second),
        '3' => Symbol::Tone(Tone::Third),
        '4' => Symbol::Tone(Tone::Fourth),
        '7' => Symbol::Tone(Tone::Neutral),
        _ => return None,
    };
    Some(symbol)
}

/// 大千配列的所有按鍵。
const DAQIAN_KEYS: &str = "1qaz2wsxedcrfv5tgbyhnujm8ik,9ol.0p;/- 6347";

/// 打出這個音節的大千按鍵：聲母、介音、韻母、聲調依序排列，第一聲是空白鍵。
pub fn daqian_keys(syllable: &Syllable) -> String {
    let symbols = [
        syllable.initial.map(Symbol::Initial),
        syllable.medial.map(Symbol::Medial),
        syllable.final_.map(Symbol::Final),
        Some(Symbol::Tone(syllable.tone.unwrap_or(Tone::First))),
    ];
    symbols.into_iter().flatten().map(key_for).collect()
}

/// 大千配列的這個鍵打出來的注音符號或聲調；不是注音鍵時是 `None`。
pub fn daqian_symbol(key: char) -> Option<String> {
    let symbol = daqian(key)?;
    Some(put(Syllable::default(), symbol).to_string())
}

/// 這個鍵代表的聲調；不是聲調鍵時是 `None`。
pub(crate) fn tone(key: char) -> Option<Tone> {
    match daqian(key)? {
        Symbol::Tone(t) => Some(t),
        _ => None,
    }
}

/// 把沒有聲調鍵的一串按鍵照聲母、介音、韻母的順序切成一段一段，每段最多一個音節，不管國語有沒有
/// 這個音。有不是注音的鍵或聲調鍵時是 `None`。
pub(crate) fn daqian_pieces(keys: &str) -> Option<Vec<Syllable>> {
    let mut pieces: Vec<Syllable> = Vec::new();
    for key in keys.chars() {
        let symbol = daqian(key).filter(|s| !matches!(s, Symbol::Tone(_)))?;
        match pieces.last_mut() {
            Some(last) if !filled(last)[slot(symbol)..].contains(&true) => {
                *last = put(*last, symbol);
            }
            _ => pieces.push(put(Syllable::default(), symbol)),
        }
    }
    Some(pieces)
}

/// 大千配列的四排按鍵，以及每排第一個鍵的水平位置（單位是一個鍵寬）。
const ROWS: [(&str, f32); 4] = [
    ("1234567890-", 0.0),
    ("qwertyuiop", 0.5),
    ("asdfghjkl;", 0.75),
    ("zxcvbnm,./", 1.25),
];

/// 兩個鍵是不是緊鄰：同一排的左右，或上下排碰得到的鍵。空白鍵沒有鄰鍵。
fn adjacent(a: char, b: char) -> bool {
    let place = |key: char| {
        ROWS.iter().enumerate().find_map(|(row, (keys, x))| {
            let column = keys.chars().position(|k| k == key)?;
            Some((row, x + column as f32))
        })
    };
    let (Some((row_a, xa)), Some((row_b, xb))) = (place(a), place(b)) else {
        return false;
    };
    match row_a.abs_diff(row_b) {
        0 => (xa - xb).abs() == 1.0,
        1 => (xa - xb).abs() < 1.0,
        _ => false,
    }
}

/// 按出 `key` 時可能原本要按的鄰鍵。
pub fn neighbouring_keys(key: char) -> &'static [char] {
    /// 每個 ASCII 按鍵的鄰鍵。打每個音節都要查，所以先算好。
    static TABLE: OnceLock<Vec<Vec<char>>> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let near = |key: u8| {
            let keys = DAQIAN_KEYS.chars();
            keys.filter(|&k| adjacent(key.into(), k)).collect()
        };
        (0..128).map(near).collect()
    });
    table.get(key as usize).map_or(&[], Vec::as_slice)
}

/// 把打出這個音節的其中一個鍵換成鄰鍵，得到的所有音節（不管國語有沒有這個音）。
///
/// 鄰鍵可能是另一類符號（ㄧ 旁邊是 ㄛ）；那一類已經有符號時放不進去，就不列。
/// 沒打聲調的音節換完也沒有聲調。
pub(crate) fn neighbouring_syllables(s: &Syllable) -> Vec<Syllable> {
    let mut out = Vec::new();
    let symbols = [
        s.initial.map(Symbol::Initial),
        s.medial.map(Symbol::Medial),
        s.final_.map(Symbol::Final),
        s.tone.map(Symbol::Tone),
    ];
    for typed in symbols.into_iter().flatten() {
        let mut rest = *s;
        match typed {
            Symbol::Initial(_) => rest.initial = None,
            Symbol::Medial(_) => rest.medial = None,
            Symbol::Final(_) => rest.final_ = None,
            Symbol::Tone(_) => rest.tone = None,
        }
        for symbol in neighbouring_keys(key_for(typed))
            .iter()
            .filter_map(|&k| daqian(k))
        {
            let free = match symbol {
                Symbol::Tone(_) => matches!(typed, Symbol::Tone(_)),
                _ => !filled(&rest)[slot(symbol)],
            };
            let intended = put(rest, symbol);
            if free && intended.tone.is_some() == s.tone.is_some() {
                out.push(intended);
            }
        }
    }
    out
}

/// 打出這個符號的大千按鍵。
fn key_for(symbol: Symbol) -> char {
    DAQIAN_KEYS
        .chars()
        .find(|&k| daqian(k) == Some(symbol))
        .expect("every symbol has a daqian key")
}

/// 按下一個鍵之後的結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyResult {
    /// 按鍵成為正在組的音節的一部分。
    Absorbed,
    /// 按下聲調鍵，音節完成。
    Completed(Syllable),
    /// 前一個音節沒打聲調，這個鍵已經屬於下一個音節（漏調容錯）。
    /// 回傳的音節 `tone` 是 `None`；這個鍵成為正在組的音節的一部分。
    ToneOmitted(Syllable),
    /// 這個鍵與注音無關（或音節還是空的就按了聲調），交給上層處理。
    Ignored,
}

/// 把按鍵組成一個音節。
///
/// 大千配列的每個符號類別各佔一格：同一類的鍵再按一次會取代原本的符號，
/// 所以可以不照順序打（先打韻母再補聲母也行）。
///
/// [`with_omitted_tones`](Self::with_omitted_tones) 開啟漏調容錯：音節已經完整、下一個鍵又放不進去時，
/// 當作聲調漏打、開始下一個音節。原本的打法盡量不變：
///
/// - 音節還不完整時（只打了 ㄋ），同一類的鍵照樣取代。
/// - 換韻母（ㄒㄧㄣ 再按 ㄥ）仍是取代，除非換了之後國語沒有這個音（ㄋㄩ 再按 ㄦ）。
/// - 不照順序打仍會合成一個音節；ㄨㄛ 再按 ㄉ 可能是 ㄉㄨㄛ 也可能是「我ㄉ…」，先合成 ㄉㄨㄛ，
///   等到下一個鍵放不進去（ㄜ）才改切成 ㄨㄛ 與 ㄉㄜ。
///
/// 合成的音節也可能是兩個時（ㄨㄛ ㄕ → ㄕㄨㄛ），[`splits`](Self::splits) 列出其他切法，由上層依整句決定。
#[derive(Debug, Clone, Default)]
pub struct SyllableEditor {
    pending: Syllable,
    omitted_tones: bool,
    /// `pending` 是不照順序合成的時，合成之前就已經完整的那個音節。
    earlier: Option<Syllable>,
}

/// 一個音節的符號也可能屬於兩個音節時的其他切法，見 [`SyllableEditor::splits`]。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Splits {
    pub pairs: Vec<[Syllable; 2]>,
    /// 當成一個音節的話，它的符號不是照順序打的。
    pub out_of_order: bool,
}

/// 這個符號在音節裡的位置：聲母 0、介音 1、韻母 2。聲調不佔 [`filled`] 的位置。
fn slot(symbol: Symbol) -> usize {
    match symbol {
        Symbol::Initial(_) => 0,
        Symbol::Medial(_) => 1,
        Symbol::Final(_) => 2,
        Symbol::Tone(_) => 3,
    }
}

/// 音節的三個位置哪些已經有符號。
fn filled(s: &Syllable) -> [bool; 3] {
    [s.initial.is_some(), s.medial.is_some(), s.final_.is_some()]
}

/// 把聲母、介音或韻母放進音節，取代原本的符號。
fn put(mut s: Syllable, symbol: Symbol) -> Syllable {
    match symbol {
        Symbol::Initial(i) => s.initial = Some(i),
        Symbol::Medial(m) => s.medial = Some(m),
        Symbol::Final(f) => s.final_ = Some(f),
        Symbol::Tone(t) => s.tone = Some(t),
    }
    s
}

impl SyllableEditor {
    pub fn new() -> Self {
        Self::default()
    }

    /// 開關漏調容錯，不影響正在組的音節。
    pub fn with_omitted_tones(mut self, on: bool) -> Self {
        self.omitted_tones = on;
        self
    }

    /// 尚未完成的音節。
    pub fn pending(&self) -> &Syllable {
        &self.pending
    }

    pub fn key(&mut self, key: char) -> KeyResult {
        let Some(symbol) = daqian(key) else {
            return KeyResult::Ignored;
        };
        if let Symbol::Tone(t) = symbol {
            if self.pending.is_empty() {
                return KeyResult::Ignored;
            }
            self.earlier = None;
            let mut syllable = std::mem::take(&mut self.pending);
            syllable.tone = Some(t);
            return KeyResult::Completed(syllable);
        }
        if self.omitted_tones
            && let Some((done, rest)) = self.split(symbol)
        {
            self.earlier = None;
            self.pending = rest;
            return KeyResult::ToneOmitted(done);
        }
        let at = slot(symbol);
        let before = filled(&self.pending);
        if before[at] {
            self.earlier = None;
        } else if before[at..].contains(&true) && self.pending.is_pronounceable() {
            self.earlier = Some(self.pending);
        }
        self.pending = put(self.pending, symbol);
        KeyResult::Absorbed
    }

    /// `earlier` 與在它之後才打的符號。
    fn typed_later(&self) -> Option<(Syllable, Syllable)> {
        let earlier = self.earlier?;
        let mut later = self.pending;
        later.initial = later.initial.filter(|_| earlier.initial.is_none());
        later.medial = later.medial.filter(|_| earlier.medial.is_none());
        later.final_ = later.final_.filter(|_| earlier.final_.is_none());
        Some((earlier, later))
    }

    /// 正在組的音節以 `finished` 完成時，還可以怎麼切成兩個音節（第一個漏打聲調）。
    ///
    /// 不照順序打的，兩段就是先後打的符號。照順序打、又打了聲調的一定是一個音節；
    /// 沒打聲調的才可能切開（ㄕㄨㄛ 是「說」也是「是我」）。
    pub fn splits(&self, finished: &Syllable) -> Splits {
        let mut p = *finished;
        let tone = p.tone.take();
        if !self.omitted_tones || p != self.pending {
            return Splits::default();
        }
        let mut pairs = Vec::new();
        if let Some((earlier, later)) = self.typed_later() {
            pairs.push([earlier, later]);
        } else if tone.is_none() {
            let (mut initial, mut rime) = (p, p);
            (initial.medial, initial.final_, rime.initial) = (None, None, None);
            pairs.push([initial, rime]);
            let (mut start, mut end) = (p, p);
            (start.final_, end.initial, end.medial) = (None, None, None);
            pairs.push([start, end]);
        }
        pairs.retain(|parts| parts.iter().all(Syllable::is_pronounceable));
        for [_, last] in &mut pairs {
            last.tone = tone;
        }
        Splits {
            pairs,
            out_of_order: self.earlier.is_some(),
        }
    }

    /// 這個鍵是不是已經屬於下一個音節；是的話回傳漏打聲調的音節與新的未完成音節。
    fn split(&self, symbol: Symbol) -> Option<(Syllable, Syllable)> {
        let p = &self.pending;
        let at = slot(symbol);
        let merged = put(*p, symbol);
        let taken = filled(p)[at];
        if let Some((earlier, later)) = self.typed_later() {
            let in_order = !filled(&later)[at..].contains(&true);
            let rest = put(later, symbol);
            if in_order
                && rest.can_become_pronounceable()
                && (taken || !merged.can_become_pronounceable())
            {
                return Some((earlier, rest));
            }
        }
        if !p.is_pronounceable() {
            return None;
        }
        let rest = put(Syllable::default(), symbol);
        let next = if taken {
            match symbol {
                Symbol::Final(_) => !merged.is_pronounceable() && rest.is_pronounceable(),
                _ => true,
            }
        } else {
            // 照順序打的下一個符號一律留在這個音節。
            filled(p)[at..].contains(&true) && !merged.can_become_pronounceable()
        };
        next.then_some((*p, rest))
    }

    /// 不再等聲調：正在組的音節已經完整時取出來（`tone` 是 `None`），漏調容錯關著時不做事。
    pub fn finish(&mut self) -> Option<Syllable> {
        self.can_finish().then(|| {
            self.earlier = None;
            std::mem::take(&mut self.pending)
        })
    }

    /// [`finish`](Self::finish) 會不會取出音節。
    pub fn can_finish(&self) -> bool {
        self.omitted_tones && self.pending.is_pronounceable()
    }

    /// 由後往前刪掉一個符號（韻母 → 介音 → 聲母）。沒有東西可刪時回傳 `false`。
    ///
    /// 漏調容錯開著時，不照順序打的符號可能屬於下一個音節，所以先刪它（ㄨㄛ ㄉ 刪掉 ㄉ）。
    pub fn backspace(&mut self) -> bool {
        if let Some((earlier, mut later)) = self.typed_later().filter(|_| self.omitted_tones) {
            remove_last(&mut later);
            self.pending = Syllable {
                initial: earlier.initial.or(later.initial),
                medial: earlier.medial.or(later.medial),
                final_: earlier.final_.or(later.final_),
                tone: None,
            };
            self.earlier = (!later.is_empty()).then_some(earlier);
            return true;
        }
        self.earlier = None;
        remove_last(&mut self.pending)
    }

    /// 丟掉正在組的符號。
    pub fn clear(&mut self) {
        self.earlier = None;
        self.pending = Syllable::default();
    }
}

/// 刪掉音節最後面的符號；沒有東西可刪時回傳 `false`。
fn remove_last(s: &mut Syllable) -> bool {
    s.final_.take().is_some() || s.medial.take().is_some() || s.initial.take().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 依序按下 `keys`，回傳所有完成的音節。
    fn type_keys(keys: &str) -> Vec<String> {
        let mut editor = SyllableEditor::new();
        keys.chars()
            .filter_map(|k| match editor.key(k) {
                KeyResult::Completed(s) => Some(s.to_string()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn types_a_sentence() {
        assert_eq!(type_keys("su3cl3"), ["ㄋㄧˇ", "ㄏㄠˇ"]);
        assert_eq!(type_keys("dj4u/ "), ["ㄎㄨˋ", "ㄧㄥ"]);
    }

    #[test]
    fn space_is_first_tone() {
        assert_eq!(type_keys("u/ "), ["ㄧㄥ"]);
    }

    #[test]
    fn neutral_tone() {
        assert_eq!(type_keys("a87"), ["ㄇㄚ˙"]);
    }

    #[test]
    fn same_category_key_replaces() {
        assert_eq!(type_keys("aq83"), ["ㄆㄚˇ"]);
    }

    #[test]
    fn symbols_may_be_typed_out_of_order() {
        assert_eq!(type_keys("8a3"), ["ㄇㄚˇ"]);
    }

    #[test]
    fn tone_on_empty_syllable_is_ignored() {
        let mut editor = SyllableEditor::new();
        assert_eq!(editor.key('3'), KeyResult::Ignored);
        assert_eq!(editor.key(' '), KeyResult::Ignored);
    }

    #[test]
    fn unrelated_keys_are_ignored() {
        let mut editor = SyllableEditor::new();
        assert_eq!(editor.key('A'), KeyResult::Ignored);
        assert_eq!(editor.key('['), KeyResult::Ignored);
        assert!(editor.pending().is_empty());
    }

    #[test]
    fn backspace_removes_from_the_end() {
        let mut editor = SyllableEditor::new();
        for k in "vu;".chars() {
            editor.key(k);
        }
        assert_eq!(editor.pending().to_string(), "ㄒㄧㄤ");
        assert!(editor.backspace());
        assert_eq!(editor.pending().to_string(), "ㄒㄧ");
        assert!(editor.backspace());
        assert!(editor.backspace());
        assert!(!editor.backspace());
        assert!(editor.pending().is_empty());
    }

    #[test]
    fn syllables_turn_back_into_keys() {
        for (zhuyin, keys) in [
            ("ㄋㄧˇ", "su3"),
            ("ㄧㄥ", "u/ "),
            ("ㄇㄚ˙", "a87"),
            ("ㄦˊ", "-6"),
        ] {
            let syllable: Syllable = zhuyin.parse().unwrap();
            assert_eq!(daqian_keys(&syllable), keys);
            assert_eq!(type_keys(keys), [zhuyin]);
        }
    }

    #[test]
    fn neighbours_are_the_keys_a_finger_can_slip_to() {
        let near = |key| {
            let mut keys: Vec<char> = neighbouring_keys(key).to_vec();
            keys.sort_unstable();
            keys.into_iter().collect::<String>()
        };
        assert_eq!(near('s'), "adewxz");
        assert_eq!(near('u'), "78hijy");
        assert_eq!(near('3'), "24ew");
        assert_eq!(near('/'), ".;");
        assert_eq!(near(' '), "", "the space bar is too wide to miss");
    }

    #[test]
    fn daqian_covers_every_symbol_exactly_once() {
        let symbols: Vec<_> = DAQIAN_KEYS.chars().map(|k| daqian(k).unwrap()).collect();
        assert_eq!(symbols.len(), 21 + 3 + 13 + 5);
        for (i, a) in symbols.iter().enumerate() {
            assert!(!symbols[i + 1..].contains(a), "{a:?} mapped twice");
        }
    }
}
