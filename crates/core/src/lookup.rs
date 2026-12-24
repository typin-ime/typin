//! 讀音查詢：一個字的所有讀音，各附一個例詞。

use std::collections::{HashMap, HashSet};

use crate::decoder::{phrase_score, variant_penalty};
use crate::dict::{Dictionary, Variant};
use crate::syllable::Syllable;

/// 例詞裡這個字有好幾種念法時的扣分（log10）：「處理」念 ㄔㄨˇ 或 ㄔㄨˋ 都行，看不出是哪個音，
/// 寧可用「到處」；但不為此換成「布爾什維克」這種少見的詞。
const UNCLEAR_PENALTY: f64 = -2.0;

/// 一個讀音。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    pub syllable: Syllable,
    /// 含這個字、念這個音的常見詞；找不到時是空的。
    pub example: String,
}

/// 查一個字的結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lookup {
    /// 查的字。
    pub text: String,
    /// 所有讀音，不重複；第一個是它在原文裡的讀音，其他的常用的在前。
    pub readings: Vec<Reading>,
}

/// 一個讀音，以及念這個音的詞。
struct Usage {
    syllable: Syllable,
    /// 單字的讀音類別扣分；單字沒有收、只在詞裡出現的讀音排在最後。
    penalty: f64,
    /// 念這個音的詞加起來多常用。
    weight: f64,
    /// 目前最好的例詞與它的分數。
    example: Option<(f64, String)>,
}

impl Lookup {
    /// 在 `dict` 裡查 `character`；`current` 是它在原文裡的讀音，詞庫沒有收也會列出來。
    pub(crate) fn new(dict: &impl Dictionary, character: char, current: Syllable) -> Self {
        let entries = dict.entries_with(&HashSet::from([character]));
        let mut usages = vec![Usage {
            syllable: current,
            penalty: 0.0,
            weight: 0.0,
            example: None,
        }];
        for (reading, phrase) in &entries {
            let [syllable] = reading[..] else { continue };
            if usages.iter().all(|u| u.syllable != syllable) {
                usages.push(Usage {
                    syllable,
                    penalty: variant_penalty(phrase.variant),
                    weight: 0.0,
                    example: None,
                });
            }
        }
        // 每個詞裡這個字的位置與讀音；同一個詞可以有好幾種念法。
        let spoken = |text: &str, reading: &[Syllable]| -> Vec<Syllable> {
            let pairs = text.chars().zip(reading);
            pairs
                .filter_map(|(c, &s)| (c == character).then_some(s))
                .collect()
        };
        let mut ways: HashMap<&str, HashSet<Syllable>> = HashMap::new();
        for (reading, phrase) in &entries {
            let of_word = ways.entry(phrase.text).or_default();
            of_word.extend(spoken(phrase.text, reading));
        }
        for (reading, phrase) in &entries {
            // unigram 不分讀音：罕用讀音會借到常用讀音的詞頻，不能算，也不適合當例子。
            if reading.len() < 2 || phrase.variant == Variant::Uncommon {
                continue;
            }
            let mut score = phrase_score(phrase);
            if ways[phrase.text].len() > 1 {
                score += UNCLEAR_PENALTY;
            }
            for syllable in spoken(phrase.text, reading) {
                let known = usages.iter().position(|u| u.syllable == syllable);
                let at = known.unwrap_or_else(|| {
                    usages.push(Usage {
                        syllable,
                        penalty: f64::NEG_INFINITY,
                        weight: 0.0,
                        example: None,
                    });
                    usages.len() - 1
                });
                let usage = &mut usages[at];
                usage.weight += 10f64.powf(f64::from(phrase.log_prob));
                if usage.example.as_ref().is_none_or(|&(best, _)| score > best) {
                    usage.example = Some((score, phrase.text.to_owned()));
                }
            }
        }
        usages[1..].sort_by(|a, b| {
            let order = b.penalty.total_cmp(&a.penalty);
            order.then(b.weight.total_cmp(&a.weight))
        });
        let readings = usages.into_iter().map(|u| Reading {
            syllable: u.syllable,
            example: u.example.map_or(String::new(), |(_, text)| text),
        });
        Self {
            text: character.to_string(),
            readings: readings.collect(),
        }
    }
}
