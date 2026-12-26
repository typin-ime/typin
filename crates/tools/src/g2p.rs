//! 以詞典為本的 G2P：替漢字句子標上注音音節，用來產生自動標註集。
//!
//! 做法：
//! 1. 斷詞：在詞典的所有詞上做動態規劃，取 unigram 對數機率總和最高的斷法
//!    （長詞的機率通常高於拆開的單字乘積，所以效果近似「最長匹配」但更穩）。
//! 2. 讀音：每個詞取讀音類別最常用的一個（primary 優先於 secondary、uncommon）。
//!    同類別有多個讀音時（例如「沒」有 ㄇㄟˊ 與 ㄇㄛˋ），以詞典估計每個字各讀音的常見程度：
//!    把所有含這個字的詞依 unigram 機率加權累計，取各字讀音機率乘積最高的讀音，
//!    並把這個詞記為「讀音有歧義」。「沒」在「沒有」「沒關係」等高頻詞中念 ㄇㄟˊ，
//!    所以單獨出現時也標 ㄇㄟˊ。
//!
//! 詞典用新酷音 v4（台灣讀音）。限制：讀音不看上下文；變調（一、不）照詞典收錄的讀音。
//! 這些錯誤只影響自動標註集，對外成績只看人工校對的黃金集（ADR 0008）。

use crate::libchewing::RawEntry;
use ime_core::{BaseDict, Syllable, Tone, Variant};
use std::collections::HashMap;

pub use ime_core::is_han;

struct Word {
    reading: Vec<Syllable>,
    log_prob: f32,
    /// 最常用類別中的所有讀音（含 `reading`）；多於一個就是讀音有歧義。
    candidates: Vec<Vec<Syllable>>,
}

/// 另一個讀音至少要占一個字（罕用讀音以外）加權詞頻的這個比例，才值得請人確認。
const COMMON_READING_SHARE: f64 = 0.01;

/// 單字的 unigram（log10）低於這個值就算罕用字，約是最常用的四千多字以外。
const RARE_CHAR_LOG_PROB: f32 = -6.0;

/// 當姓氏時另有讀音的字。詞典把這些讀音標成罕用，但匯入的多半是人名，放在詞首就要問。
const SURNAME_READINGS: &[(char, &str)] = &[
    ('仇', "ㄑㄧㄡˊ"),
    ('任', "ㄖㄣˊ"),
    ('查', "ㄓㄚ"),
    ('單', "ㄕㄢˋ"),
    ('翟', "ㄓㄞˊ"),
    ('區', "ㄡ"),
    ('解', "ㄒㄧㄝˋ"),
    ('朴', "ㄆㄧㄠˊ"),
    ('蓋', "ㄍㄜˇ"),
    ('華', "ㄏㄨㄚˋ"),
    ('燕', "ㄧㄢ"),
    ('紀', "ㄐㄧˇ"),
    ('應', "ㄧㄥ"),
    ('寧', "ㄋㄧㄥˋ"),
    ('樂', "ㄩㄝˋ"),
    ('洗', "ㄒㄧㄢˇ"),
    ('召', "ㄕㄠˋ"),
    ('繆', "ㄇㄧㄠˋ"),
    ('覃', "ㄑㄧㄣˊ"),
    ('曾', "ㄗㄥ"),
];

/// 請使用者確認某個字的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// 破音字：詞典裡沒有這個詞可以決定讀音。
    Polyphone,
    /// 罕用字。
    Rare,
}

/// 一個讀音沒有把握的字。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Doubt {
    /// 第幾個字（0 起算）。
    pub index: usize,
    pub reason: Reason,
    /// 可能的讀音，採用的排第一。
    pub readings: Vec<Syllable>,
}

pub struct G2p {
    words: HashMap<String, Word>,
    /// 每個字在詞典中出現過的所有讀音，依加權詞頻由高到低排序。
    char_readings: HashMap<char, Vec<Syllable>>,
    /// 每個字的常用讀音（見 [`COMMON_READING_SHARE`]），依加權詞頻由高到低排序。
    common_readings: HashMap<char, Vec<Syllable>>,
    max_chars: usize,
}

/// 一句的標註結果。
#[derive(Debug, Clone, PartialEq)]
pub struct Labeled {
    pub syllables: Vec<Syllable>,
    /// 選中的詞裡有幾個讀音有歧義。
    pub ambiguous_words: usize,
    /// 每個字在選中的詞裡可能的常用讀音（不重複，至少含 `syllables` 中的那一個）。
    pub readings: Vec<Vec<Syllable>>,
}

const fn rank(v: Variant) -> u8 {
    match v {
        Variant::Primary => 0,
        Variant::Secondary => 1,
        Variant::Uncommon => 2,
    }
}

impl G2p {
    /// `entries` 依來源順序排列；沒有 unigram 的詞使用 `floor`。
    pub fn new(entries: &[RawEntry], unigrams: &HashMap<String, f32>, floor: f32) -> Self {
        let log_prob = |text: &str| unigrams.get(text).copied().unwrap_or(floor);
        let usable = |e: &&RawEntry| e.syllables.len() == e.text.chars().count();

        // 每個字各讀音的加權次數：含這個字的詞，以詞的 unigram 機率加權。
        let mut char_reading: HashMap<(char, Syllable), f64> = HashMap::new();
        let mut char_total: HashMap<char, f64> = HashMap::new();
        // 同上，但不計罕用讀音的詞條：unigram 不分讀音，罕用讀音會借到常用讀音的詞頻。
        let mut common: HashMap<char, HashMap<Syllable, f64>> = HashMap::new();
        for e in entries.iter().filter(usable) {
            let weight = 10f64.powf(f64::from(log_prob(&e.text)));
            for (c, &s) in e.text.chars().zip(&e.syllables) {
                *char_reading.entry((c, s)).or_default() += weight;
                *char_total.entry(c).or_default() += weight;
                if e.variant != Variant::Uncommon {
                    *common.entry(c).or_default().entry(s).or_default() += weight;
                }
            }
        }
        let reading_score = |text: &str, reading: &[Syllable]| -> f64 {
            text.chars()
                .zip(reading)
                .map(|(c, &s)| {
                    let hit = char_reading.get(&(c, s)).copied().unwrap_or(0.0);
                    ((hit + 1e-12) / (char_total[&c] + 1e-12)).log10()
                })
                .sum()
        };

        // 每個詞：目前最好的讀音類別、該類別下的讀音（依來源順序）。
        let mut readings: HashMap<&str, (u8, Vec<&[Syllable]>)> = HashMap::new();
        let mut order: Vec<&str> = Vec::new();
        for e in entries.iter().filter(usable) {
            let r = rank(e.variant);
            let slot = readings.entry(&e.text).or_insert_with(|| {
                order.push(&e.text);
                (u8::MAX, Vec::new())
            });
            if r < slot.0 {
                *slot = (r, vec![&e.syllables]);
            } else if r == slot.0 && !slot.1.contains(&e.syllables.as_slice()) {
                slot.1.push(&e.syllables);
            }
        }
        let mut words = HashMap::new();
        let mut max_chars = 0;
        for text in order {
            let (_, candidates) = &readings[text];
            max_chars = max_chars.max(text.chars().count());
            // 分數相同時保留來源順序中較前面的讀音。
            let reading = candidates
                .iter()
                .rev()
                .max_by(|a, b| reading_score(text, a).total_cmp(&reading_score(text, b)))
                .expect("every word has a reading");
            words.insert(
                text.to_owned(),
                Word {
                    reading: reading.to_vec(),
                    log_prob: log_prob(text),
                    candidates: candidates.iter().map(|c| c.to_vec()).collect(),
                },
            );
        }
        let mut char_readings_map: HashMap<char, Vec<(Syllable, f64)>> = HashMap::new();
        for (&(c, s), &weight) in &char_reading {
            char_readings_map.entry(c).or_default().push((s, weight));
        }
        let common_readings = common
            .into_iter()
            .map(|(c, weights)| {
                let total: f64 = weights.values().sum();
                let mut list: Vec<_> = weights
                    .into_iter()
                    .filter(|&(_, w)| w >= total * COMMON_READING_SHARE)
                    .collect();
                list.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                (c, list.into_iter().map(|(s, _)| s).collect())
            })
            .collect();
        let mut char_readings: HashMap<char, Vec<Syllable>> =
            HashMap::with_capacity(char_readings_map.len());
        for (c, mut list) in char_readings_map {
            list.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            char_readings.insert(c, list.into_iter().map(|(s, _)| s).collect());
        }

        Self {
            words,
            char_readings,
            common_readings,
            max_chars,
        }
    }

    /// 用基礎詞庫檔本身的詞條與分數標註，不需要新酷音的原始資料。
    pub fn from_base(dict: &BaseDict<'_>) -> Self {
        let mut unigrams = HashMap::new();
        let mut entries = Vec::with_capacity(dict.entry_count());
        for (syllables, phrase) in dict.entries() {
            unigrams.insert(phrase.text.to_owned(), phrase.log_prob);
            entries.push(RawEntry {
                text: phrase.text.to_owned(),
                syllables,
                variant: phrase.variant,
            });
        }
        Self::new(&entries, &unigrams, f32::MIN)
    }

    /// 詞典有沒有收錄這個詞。
    pub fn has_word(&self, text: &str) -> bool {
        self.words.contains_key(text)
    }

    /// 查詢單一漢字在詞典中的所有讀音（依常見度由高到低）。
    pub fn char_readings(&self, c: char) -> &[Syllable] {
        self.char_readings.get(&c).map_or(&[], Vec::as_slice)
    }

    /// 斷詞：每個詞的起點與內容；有字不在詞典中時回傳 `None`。
    fn segment(&self, chars: &[char]) -> Option<Vec<(usize, &Word)>> {
        let n = chars.len();
        // best[i]：前 i 個字的最佳（分數, 上一個切點）。
        let mut best: Vec<Option<(f64, usize)>> = vec![None; n + 1];
        best[0] = Some((0.0, 0));
        let mut piece = String::new();
        for start in 0..n {
            let Some((score, _)) = best[start] else {
                continue;
            };
            piece.clear();
            for end in start + 1..=n.min(start + self.max_chars) {
                piece.push(chars[end - 1]);
                if let Some(word) = self.words.get(&piece) {
                    let candidate = score + f64::from(word.log_prob);
                    if best[end].is_none_or(|(s, _)| candidate > s) {
                        best[end] = Some((candidate, start));
                    }
                }
            }
        }
        best[n]?;
        let mut cuts = vec![n];
        let mut end = n;
        while end > 0 {
            end = best[end].expect("reachable").1;
            cuts.push(end);
        }
        cuts.reverse();
        Some(
            cuts.windows(2)
                .map(|pair| {
                    let piece: String = chars[pair[0]..pair[1]].iter().collect();
                    (pair[0], &self.words[&piece])
                })
                .collect(),
        )
    }

    /// 由詞典的詞組成這段文字的可能性（log10），越大越常見；有字不在詞典中時回傳 `None`。
    pub fn score(&self, text: &str) -> Option<f64> {
        let chars: Vec<char> = text.chars().collect();
        let words = self.segment(&chars)?;
        Some(words.iter().map(|(_, w)| f64::from(w.log_prob)).sum())
    }

    /// 標註一段只含漢字的文字；有字不在詞典中時回傳 `None`。
    pub fn label(&self, text: &str) -> Option<Labeled> {
        let chars: Vec<char> = text.chars().collect();
        let mut syllables = Vec::with_capacity(chars.len());
        let mut ambiguous_words = 0;
        let mut readings = Vec::with_capacity(chars.len());
        for (_, word) in self.segment(&chars)? {
            syllables.extend_from_slice(&word.reading);
            ambiguous_words += usize::from(word.candidates.len() > 1);
            for i in 0..word.reading.len() {
                let mut at: Vec<Syllable> = word.candidates.iter().map(|c| c[i]).collect();
                at.sort_unstable();
                at.dedup();
                readings.push(at);
            }
        }
        Some(Labeled {
            syllables,
            ambiguous_words,
            readings,
        })
    }

    /// 標註一個詞，並指出讀音沒有把握、該請使用者確認的字；有字不在詞典中時回傳 `None`。
    ///
    /// 詞典裡的多字詞讀音可信（「重要」的「重」不必問），只有落單的字才看它是不是
    /// 破音字或罕用字；詞首另外看姓氏的讀音。落單的字不問輕聲（「子」在詞尾才念輕聲），
    /// 反過來，拼在人名裡的詞典詞若念輕聲（「禰豆子」的「豆子」）就要問本調。
    pub fn annotate(&self, text: &str) -> Option<(Vec<Syllable>, Vec<Doubt>)> {
        let chars: Vec<char> = text.chars().collect();
        let mut syllables = Vec::with_capacity(chars.len());
        let mut doubts = Vec::new();
        for (start, word) in self.segment(&chars)? {
            for (i, &chosen) in word.reading.iter().enumerate() {
                let index = start + i;
                let mut readings = vec![chosen];
                let others = word.candidates.iter().map(|r| r[i]);
                let common = self.common_readings.get(&chars[index]);
                let common = common.into_iter().flatten().copied();
                let lone = word.reading.len() == 1;
                let neutral_in_part =
                    chosen.tone == Some(Tone::Neutral) && word.reading.len() < chars.len();
                let surname = SURNAME_READINGS
                    .iter()
                    .filter(|(c, _)| index == 0 && lone && *c == chars[0])
                    .map(|(_, s)| s.parse().expect("valid zhuyin"));
                let common = common.filter(|&s| {
                    lone || (neutral_in_part && s != chosen && same_but_neutral(s, chosen))
                });
                for s in others.chain(common).chain(surname) {
                    let known =
                        |&r: &Syllable| r == s || (!neutral_in_part && same_but_neutral(r, s));
                    if !readings.iter().any(known) {
                        readings.push(s);
                    }
                }
                let reason = if readings.len() > 1 {
                    Reason::Polyphone
                } else if lone && word.log_prob < RARE_CHAR_LOG_PROB {
                    Reason::Rare
                } else {
                    continue;
                };
                doubts.push(Doubt {
                    index,
                    reason,
                    readings,
                });
            }
            syllables.extend_from_slice(&word.reading);
        }
        Some((syllables, doubts))
    }
}

/// 兩個讀音相同，或只差在其中一個是輕聲。
fn same_but_neutral(a: Syllable, b: Syllable) -> bool {
    let toneless = |s: Syllable| Syllable { tone: None, ..s };
    a == b || (toneless(a) == toneless(b) && [a.tone, b.tone].contains(&Some(Tone::Neutral)))
}

/// 把一行文字在非漢字處切開，回傳每段漢字。
pub fn han_clauses(line: &str) -> impl Iterator<Item = &str> {
    line.split(|c: char| !is_han(c)).filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(text: &str, zhuyin: &str, variant: Variant) -> RawEntry {
        RawEntry {
            text: text.into(),
            syllables: zhuyin
                .split_whitespace()
                .map(|s| s.parse().unwrap())
                .collect(),
            variant,
        }
    }

    fn g2p() -> G2p {
        let p = Variant::Primary;
        let entries = vec![
            entry("銀", "ㄧㄣˊ", p),
            entry("行", "ㄒㄧㄥˊ", p),
            entry("行", "ㄏㄤˊ", p),
            entry("銀行", "ㄧㄣˊ ㄏㄤˊ", p),
            entry("好", "ㄏㄠˇ", p),
            entry("好", "ㄏㄠˋ", Variant::Secondary),
            entry("你", "ㄋㄧˇ", p),
        ];
        let unigrams: HashMap<String, f32> = [
            ("銀", -5.0),
            ("行", -3.0),
            ("銀行", -4.0),
            ("好", -2.0),
            ("你", -2.0),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
        G2p::new(&entries, &unigrams, -9.0)
    }

    fn zhuyin(l: &Labeled) -> String {
        l.syllables
            .iter()
            .map(Syllable::to_string)
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn words_carry_their_reading() {
        let l = g2p().label("銀行").unwrap();
        assert_eq!(zhuyin(&l), "ㄧㄣˊ ㄏㄤˊ");
        assert_eq!(l.ambiguous_words, 0);
    }

    #[test]
    fn polyphones_take_the_reading_common_across_words_and_are_flagged() {
        // 「行」的兩個讀音都是 primary，ㄒㄧㄥˊ 在來源中較前面，
        // 但「銀行」讓 ㄏㄤˊ 的加權次數較高。
        let l = g2p().label("行").unwrap();
        assert_eq!(zhuyin(&l), "ㄏㄤˊ");
        assert_eq!(l.ambiguous_words, 1);
    }

    #[test]
    fn equal_evidence_keeps_source_order() {
        let p = Variant::Primary;
        let entries = vec![entry("和", "ㄏㄜˊ", p), entry("和", "ㄏㄢˋ", p)];
        let g = G2p::new(&entries, &HashMap::new(), -5.0);
        assert_eq!(zhuyin(&g.label("和和").unwrap()), "ㄏㄜˊ ㄏㄜˊ");
    }

    #[test]
    fn primary_beats_secondary() {
        let l = g2p().label("你好").unwrap();
        assert_eq!(zhuyin(&l), "ㄋㄧˇ ㄏㄠˇ");
        assert_eq!(l.ambiguous_words, 0);
    }

    #[test]
    fn unknown_characters_fail() {
        assert_eq!(g2p().label("你們"), None);
    }

    #[test]
    fn clauses_split_on_non_han() {
        let clauses: Vec<_> = han_clauses("「拿鐵」就是牛奶，不是嗎？OK123好").collect();
        assert_eq!(clauses, ["拿鐵", "就是牛奶", "不是嗎", "好"]);
    }
}
