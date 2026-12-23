//! 容錯選項，以及一個音節在容錯下還可能是哪些音節（GLOSSARY「漏調容錯」「鄰鍵容錯」「模糊音」）。
//!
//! 這裡只決定「可能是什麼」；要不要採用由解碼器依整句分數判斷，每種替代的扣分也在那裡。

use crate::keyboard;
use crate::syllable::{Final, Initial, Medial, Syllable};

/// 開了哪些容錯。預設值就是使用者拿到的：漏調與鄰鍵容錯開著，模糊音關著。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tolerance {
    /// 漏調容錯（設定的「自動補聲調」）。
    pub tones: bool,
    /// 鄰鍵容錯。
    pub keys: bool,
    /// 模糊音。
    pub fuzzy: FuzzySounds,
}

impl Tolerance {
    /// 全部關掉：打什麼就是什麼。
    pub const STRICT: Self = Self {
        tones: false,
        keys: false,
        fuzzy: FuzzySounds::NONE,
    };
}

impl Default for Tolerance {
    fn default() -> Self {
        Self {
            tones: true,
            keys: true,
            fuzzy: FuzzySounds::NONE,
        }
    }
}

/// 開著哪幾組模糊音。第 `i` 個位元是 [`FuzzySounds::PAIRS`] 的第 `i` 組；登錄值與 IPC 都用這個數字，
/// 所以順序不能改，新的組加在最後面。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FuzzySounds(pub u8);

impl FuzzySounds {
    pub const NONE: Self = Self(0);
    /// 每一組容易混淆的注音符號。
    pub const PAIRS: [(char, char); 7] = [
        ('ㄣ', 'ㄥ'),
        ('ㄢ', 'ㄤ'),
        ('ㄓ', 'ㄗ'),
        ('ㄔ', 'ㄘ'),
        ('ㄕ', 'ㄙ'),
        ('ㄈ', 'ㄏ'),
        ('ㄌ', 'ㄋ'),
    ];
    pub const ALL: Self = Self((1 << Self::PAIRS.len()) - 1);

    /// 開著的組裡和 `symbol` 混淆的另一個符號。
    fn partner(self, symbol: char) -> Option<char> {
        Self::PAIRS
            .iter()
            .enumerate()
            .filter(|(i, _)| self.0 & (1 << i) != 0)
            .find_map(|(_, &(a, b))| match symbol {
                s if s == a => Some(b),
                s if s == b => Some(a),
                _ => None,
            })
    }

    /// 和 `s` 混淆的音節，以及各有幾個符號不同。國語沒有的音不列。
    pub fn alternatives(self, s: &Syllable) -> Vec<(Syllable, usize)> {
        if self == Self::NONE {
            return Vec::new();
        }
        let initial = s
            .initial
            .and_then(|i| Initial::from_symbol(self.partner(i.symbol())?))
            .and_then(|i| with_initial(s, i));
        let mut out = Vec::new();
        for (base, changed) in [(Some(*s), 0), (initial, 1)] {
            let Some(base) = base else { continue };
            out.push((base, changed));
            let final_ = base.final_.and_then(|f| self.partner(f.symbol()));
            if let Some(f) = final_.and_then(Final::from_symbol) {
                let final_ = Some(f);
                out.push((Syllable { final_, ..base }, changed + 1));
            }
        }
        out.retain(|(alt, changed)| *changed > 0 && alt.is_pronounceable());
        out
    }
}

/// 把聲母換成容易混淆的 `initial`。ㄈ 混淆的是 ㄏㄨ（飛／灰），不是單獨的 ㄏ（飛／黑）。
fn with_initial(s: &Syllable, initial: Initial) -> Option<Syllable> {
    let medial = match (initial, s.medial) {
        (Initial::H, _) => Some(Medial::U),
        (Initial::F, Some(Medial::U)) => s.final_.is_none().then_some(Medial::U),
        (Initial::F, _) => return None,
        (_, medial) => medial,
    };
    Some(Syllable {
        initial: Some(initial),
        medial,
        ..*s
    })
}

/// 有一個鍵按到隔壁時，使用者原本可能要打的音節；國語沒有的音不列。
pub(crate) fn slips(s: &Syllable) -> Vec<Syllable> {
    let mut out = keyboard::neighbouring_syllables(s);
    out.retain(Syllable::is_pronounceable);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fuzzy(zhuyin: &str) -> Vec<String> {
        let syllable = zhuyin.parse().unwrap();
        let others = FuzzySounds::ALL.alternatives(&syllable);
        others.iter().map(|(s, _)| s.to_string()).collect()
    }

    #[test]
    fn fuzzy_sounds_are_the_ones_people_confuse() {
        assert_eq!(fuzzy("ㄒㄧㄣ"), ["ㄒㄧㄥ"]);
        assert_eq!(fuzzy("ㄕㄥ"), ["ㄕㄣ", "ㄙㄥ", "ㄙㄣ"]);
        assert_eq!(fuzzy("ㄌㄧˋ"), ["ㄋㄧˋ"]);
        // ㄈ 混淆的是 ㄏㄨ。
        assert_eq!(fuzzy("ㄈㄟ"), ["ㄏㄨㄟ"]);
        assert_eq!(fuzzy("ㄏㄨㄚ"), ["ㄈㄚ"]);
        assert_eq!(fuzzy("ㄈㄨˋ"), ["ㄏㄨˋ"]);
        assert_eq!(fuzzy("ㄏㄨˋ"), ["ㄈㄨˋ"]);
        assert!(fuzzy("ㄏㄟ").is_empty());
        assert!(fuzzy("ㄨㄛˇ").is_empty());
    }
}
