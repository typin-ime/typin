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
use ime_core::{Syllable, Variant};
use std::collections::HashMap;

struct Word {
    reading: Vec<Syllable>,
    log_prob: f32,
    /// 最常用類別中的所有讀音（含 `reading`）；多於一個就是讀音有歧義。
    candidates: Vec<Vec<Syllable>>,
}

pub struct G2p {
    words: HashMap<String, Word>,
    /// 每個字在詞典中出現過的所有讀音，依加權詞頻由高到低排序。
    char_readings: HashMap<char, Vec<Syllable>>,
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
        for e in entries.iter().filter(usable) {
            let weight = 10f64.powf(f64::from(log_prob(&e.text)));
            for (c, &s) in e.text.chars().zip(&e.syllables) {
                *char_reading.entry((c, s)).or_default() += weight;
                *char_total.entry(c).or_default() += weight;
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
        let mut char_readings: HashMap<char, Vec<Syllable>> =
            HashMap::with_capacity(char_readings_map.len());
        for (c, mut list) in char_readings_map {
            list.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            char_readings.insert(c, list.into_iter().map(|(s, _)| s).collect());
        }

        Self {
            words,
            char_readings,
            max_chars,
        }
    }

    /// 查詢單一漢字在詞典中的所有讀音（依常見度由高到低）。
    pub fn char_readings(&self, c: char) -> &[Syllable] {
        self.char_readings.get(&c).map_or(&[], Vec::as_slice)
    }

    /// 標註一段只含漢字的文字；有字不在詞典中時回傳 `None`。
    pub fn label(&self, text: &str) -> Option<Labeled> {
        let chars: Vec<char> = text.chars().collect();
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
        let mut syllables = Vec::with_capacity(n);
        let mut ambiguous_words = 0;
        let mut readings = Vec::with_capacity(n);
        for pair in cuts.windows(2) {
            let piece: String = chars[pair[0]..pair[1]].iter().collect();
            let word = &self.words[&piece];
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
}

/// 漢字（含擴充區與相容區）與「〇」。
pub fn is_han(c: char) -> bool {
    matches!(c,
        '\u{3007}'
        | '\u{3400}'..='\u{4DBF}'
        | '\u{4E00}'..='\u{9FFF}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{20000}'..='\u{2FFFF}')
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
