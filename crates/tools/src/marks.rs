//! 校對時需要人工留意的字（ADR 0008 再補充）。

use crate::g2p::G2p;
use ime_core::{Syllable, Tone};

/// 一個字被標記的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// 詞庫中這個詞最常用的讀音不只一個。
    Polyphone,
    /// 「一」「不」：「不」在第四聲前標 ㄅㄨˊ，「一」一律標 ㄧ；自動標註常給別的讀音。
    Sandhi,
    /// 句尾語氣詞。
    FinalParticle,
    /// 讀音在輕聲與非輕聲之間未定的字。
    NeutralTone,
}

impl Mark {
    /// 網頁介面用的代號。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Polyphone => "polyphone",
            Self::Sandhi => "sandhi",
            Self::FinalParticle => "final",
            Self::NeutralTone => "neutral",
        }
    }
}

/// 句尾語氣詞，只在句子最後連續出現時才標記。
const FINAL_PARTICLES: &str = "啊呀吧嗎呢喔哦啦嘛囉耶欸唷喲咧嘍咯噢哪哩了";

/// 詞庫同時收了非輕聲讀音、但標成輕聲時幾乎不會錯的助詞。
/// 單是「的」就佔自動標註集所有歧義位置的三成，標出來只會淹沒真正要看的字。
const SETTLED_NEUTRAL: [char; 2] = ['的', '們'];

/// 逐字標出 `text` 需要人工留意的位置；結果與字數等長，沒有標記的字為 `None`。
///
/// 破音字以「詞」判斷：「銀行」的「行」只有一種常用讀音，不標；單獨的「行」才標。
/// 只看文字、不看目前標註的讀音，所以人工改過讀音後標記不變。
pub fn marks(g2p: &G2p, text: &str) -> Vec<Option<Mark>> {
    let chars: Vec<char> = text.chars().collect();
    let particles = chars
        .iter()
        .rev()
        .take_while(|&&c| FINAL_PARTICLES.contains(c))
        .count();
    let tail = chars.len() - particles;
    let labeled = g2p.label(text);
    chars
        .iter()
        .enumerate()
        .map(|(i, &c)| {
            if matches!(c, '一' | '不') {
                return Some(Mark::Sandhi);
            }
            if i >= tail {
                return Some(Mark::FinalParticle);
            }
            let labeled = labeled.as_ref()?;
            let readings = &labeled.readings[i];
            if readings.len() < 2 {
                return None;
            }
            let neutral = |s: &Syllable| s.tone == Some(Tone::Neutral);
            if SETTLED_NEUTRAL.contains(&c) && neutral(&labeled.syllables[i]) {
                return None;
            }
            // 有歧義的讀音彼此不同，含輕聲就必定也含其他讀音。
            Some(if readings.iter().any(neutral) {
                Mark::NeutralTone
            } else {
                Mark::Polyphone
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::libchewing::RawEntry;
    use ime_core::Variant;
    use std::collections::HashMap;

    /// 讀音與類別取自新酷音 v4 詞庫。
    fn g2p() -> G2p {
        use Variant::{Primary, Uncommon};
        let entries: Vec<RawEntry> = [
            ("他", "ㄊㄚ", Primary),
            ("背", "ㄅㄟ", Primary),
            ("背", "ㄅㄟˋ", Primary),
            ("下", "ㄒㄧㄚˋ", Primary),
            ("債", "ㄓㄞˋ", Primary),
            ("行", "ㄒㄧㄥˊ", Primary),
            ("行", "ㄏㄤˊ", Primary),
            ("銀行", "ㄧㄣˊ ㄏㄤˊ", Primary),
            ("要", "ㄧㄠˋ", Primary),
            ("要", "ㄧㄠ", Uncommon),
            ("一", "ㄧ", Primary),
            ("不", "ㄅㄨˋ", Primary),
            ("找不到", "ㄓㄠˇ ㄅㄨˊ ㄉㄠˋ", Primary),
            ("第一", "ㄉㄧˋ ㄧ", Primary),
            ("了", "ㄌㄜ˙", Primary),
            ("啦", "ㄌㄚ", Primary),
            ("啊", "ㄚ", Primary),
            ("啊", "ㄚ˙", Primary),
            ("好", "ㄏㄠˇ", Primary),
            ("東西", "ㄉㄨㄥ ㄒㄧ", Primary),
            ("東西", "ㄉㄨㄥ ㄒㄧ˙", Primary),
            ("的", "ㄉㄜ˙", Primary),
            ("的", "ㄉㄧˊ", Primary),
            ("我們", "ㄨㄛˇ ㄇㄣ˙", Primary),
            ("我們", "ㄨㄛˇ ㄇㄣˊ", Primary),
        ]
        .into_iter()
        .map(|(text, zhuyin, variant)| RawEntry {
            text: text.into(),
            syllables: zhuyin
                .split_whitespace()
                .map(|s| s.parse().unwrap())
                .collect(),
            variant,
        })
        .collect();
        G2p::new(&entries, &HashMap::new(), -5.0)
    }

    /// 只列出有標記的字，方便閱讀。
    fn marked(text: &str) -> Vec<(char, Mark)> {
        let marks = marks(&g2p(), text);
        assert_eq!(marks.len(), text.chars().count());
        text.chars()
            .zip(marks)
            .filter_map(|(c, m)| m.map(|m| (c, m)))
            .collect()
    }

    #[test]
    fn a_character_whose_word_has_several_common_readings_is_a_polyphone() {
        assert_eq!(marked("他背下債"), [('背', Mark::Polyphone)]);
    }

    #[test]
    fn a_word_or_rare_reading_that_settles_the_character_leaves_it_unmarked() {
        assert_eq!(marked("他要下銀行"), []);
        assert_eq!(marked("他行"), [('行', Mark::Polyphone)]);
    }

    #[test]
    fn yi_and_bu_are_always_marked_for_tone_sandhi() {
        assert_eq!(
            marked("找不到第一"),
            [('不', Mark::Sandhi), ('一', Mark::Sandhi)]
        );
    }

    #[test]
    fn trailing_particles_are_marked_but_only_at_the_end() {
        assert_eq!(
            marked("他好了啦"),
            [('了', Mark::FinalParticle), ('啦', Mark::FinalParticle)]
        );
        assert_eq!(marked("了他"), []);
        assert_eq!(marked("他好啊"), [('啊', Mark::FinalParticle)]);
    }

    #[test]
    fn neutral_or_full_tone_words_are_marked_as_neutral_tone() {
        assert_eq!(marked("好東西下"), [('西', Mark::NeutralTone)]);
        assert_eq!(marked("好啊他"), [('啊', Mark::NeutralTone)]);
    }

    #[test]
    fn particles_that_are_practically_always_neutral_are_not_marked() {
        assert_eq!(marked("我們的銀行"), []);
    }

    #[test]
    fn rule_based_marks_survive_characters_missing_from_the_lexicon() {
        assert_eq!(
            marked("鑫不啦"),
            [('不', Mark::Sandhi), ('啦', Mark::FinalParticle)]
        );
    }
}
