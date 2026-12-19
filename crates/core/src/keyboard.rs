//! 鍵盤配列與單一音節的組字。
//!
//! 目前只有大千配列。配列以表格驅動，之後新增倚天、許氏、漢語拼音時只需加表。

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
    let key_for = |symbol: Symbol| {
        DAQIAN_KEYS
            .chars()
            .find(|&k| daqian(k) == Some(symbol))
            .expect("every symbol has a daqian key")
    };
    let symbols = [
        syllable.initial.map(Symbol::Initial),
        syllable.medial.map(Symbol::Medial),
        syllable.final_.map(Symbol::Final),
        Some(Symbol::Tone(syllable.tone.unwrap_or(Tone::First))),
    ];
    symbols.into_iter().flatten().map(key_for).collect()
}

/// 按下一個鍵之後的結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyResult {
    /// 按鍵成為正在組的音節的一部分。
    Absorbed,
    /// 按下聲調鍵，音節完成。
    Completed(Syllable),
    /// 這個鍵與注音無關（或音節還是空的就按了聲調），交給上層處理。
    Ignored,
}

/// 把按鍵組成一個音節。
///
/// 大千配列的每個符號類別各佔一格：同一類的鍵再按一次會取代原本的符號，
/// 所以可以不照順序打（先打韻母再補聲母也行）。
#[derive(Debug, Clone, Default)]
pub struct SyllableEditor {
    pending: Syllable,
}

impl SyllableEditor {
    pub fn new() -> Self {
        Self::default()
    }

    /// 尚未完成的音節。
    pub fn pending(&self) -> &Syllable {
        &self.pending
    }

    pub fn key(&mut self, key: char) -> KeyResult {
        let Some(symbol) = daqian(key) else {
            return KeyResult::Ignored;
        };
        match symbol {
            Symbol::Initial(i) => self.pending.initial = Some(i),
            Symbol::Medial(m) => self.pending.medial = Some(m),
            Symbol::Final(f) => self.pending.final_ = Some(f),
            Symbol::Tone(t) => {
                if self.pending.is_empty() {
                    return KeyResult::Ignored;
                }
                let mut syllable = std::mem::take(&mut self.pending);
                syllable.tone = Some(t);
                return KeyResult::Completed(syllable);
            }
        }
        KeyResult::Absorbed
    }

    /// 由後往前刪掉一個符號（韻母 → 介音 → 聲母）。沒有東西可刪時回傳 `false`。
    pub fn backspace(&mut self) -> bool {
        let p = &mut self.pending;
        p.final_.take().is_some() || p.medial.take().is_some() || p.initial.take().is_some()
    }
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
    fn daqian_covers_every_symbol_exactly_once() {
        let symbols: Vec<_> = DAQIAN_KEYS.chars().map(|k| daqian(k).unwrap()).collect();
        assert_eq!(symbols.len(), 21 + 3 + 13 + 5);
        for (i, a) in symbols.iter().enumerate() {
            assert!(!symbols[i + 1..].contains(a), "{a:?} mapped twice");
        }
    }
}
