//! `ime-bench nbest` 與 `ime-bench rerank`：讓外部模型重排我們的 N-best。
//!
//! 分成兩步，打分的模型才不必連結進來：
//!
//! 1. `nbest` 把每一句的前 N 名候選句寫成 JSONL（[`NbestEntry`]）。
//! 2. 外部程式（`scripts/teacher-eval/score.py`）替每個候選句算對數機率，寫成另一份 JSONL
//!    （[`ScoreEntry`]）。
//! 3. `rerank` 結合兩者選出首選，產生和 `ime-bench run` 同格式的結果檔，
//!    因此可以直接用 `ime-bench diff` 做配對檢定。

use crate::oracle::ranked_n_best;
use crate::run::{self, Outcome, RunResult};
use ime_core::Dictionary;
use ime_core::gold::Sentence;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// 一個候選句。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Candidate {
    pub text: String,
    /// 解碼器的 n-gram 分數（log10）。
    pub score: f64,
}

/// 一句評測句與它的 N-best，依 n-gram 分數由高到低；第一名就是現在的首選。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NbestEntry {
    pub id: String,
    /// `verified` 或 `auto`。
    pub status: String,
    pub expected: String,
    /// 周邊文字，打分的模型可以拿來當前文；沒有時不寫這一欄。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub surrounding: String,
    pub candidates: Vec<Candidate>,
}

/// 外部模型對一句的打分：候選句文字 → 對數機率（自然對數）。
///
/// 以文字而不是順序對應，N-best 重新產生過而分數檔沒更新時才會報錯，不會默默錯位。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ScoreEntry {
    pub id: String,
    pub scores: HashMap<String, f64>,
}

/// 每一句的前 `n` 名候選句。
pub fn export(dict: &impl Dictionary, sentences: &[Sentence], n: usize) -> Vec<NbestEntry> {
    sentences
        .iter()
        .map(|s| NbestEntry {
            id: s.id.clone(),
            status: s.status.as_str().to_owned(),
            expected: s.text.clone(),
            surrounding: s.surrounding.clone(),
            candidates: ranked_n_best(dict, s, n)
                .1
                .iter()
                .map(|h| Candidate {
                    text: h.text(),
                    score: h.score,
                })
                .collect(),
        })
        .collect()
}

/// 用外部模型的分數重排每一句的前 `n` 名，回傳和 `ime-bench run` 同格式的結果。
///
/// 總分 = 模型的對數機率 + `ngram_weight` × n-gram 分數（換算成自然對數）。
/// 同分時保留 n-gram 名次較前的候選句。結果沒有按鍵，延遲欄都是 0。
pub fn rerank(
    entries: &[NbestEntry],
    scores: &[ScoreEntry],
    n: usize,
    ngram_weight: f64,
) -> Result<RunResult, String> {
    let scores: HashMap<&str, &HashMap<String, f64>> =
        scores.iter().map(|s| (s.id.as_str(), &s.scores)).collect();
    let mut sentences = Vec::with_capacity(entries.len());
    let mut choices = HashMap::with_capacity(entries.len());
    for e in entries {
        let by_text = scores
            .get(e.id.as_str())
            .ok_or_else(|| format!("{}：分數檔沒有這一句", e.id))?;
        let mut best: Option<(&str, f64)> = None;
        for c in e.candidates.iter().take(n) {
            let model = by_text
                .get(&c.text)
                .filter(|s| s.is_finite())
                .ok_or_else(|| format!("{}：候選句「{}」沒有有效的分數", e.id, c.text))?;
            let total = model + ngram_weight * c.score * std::f64::consts::LN_10;
            if best.is_none_or(|(_, top)| total > top) {
                best = Some((&c.text, total));
            }
        }
        choices.insert(e.id.as_str(), best.map_or("", |(text, _)| text));
        sentences.push(Sentence {
            id: e.id.clone(),
            status: e
                .status
                .parse()
                .map_err(|error| format!("{}：{error}", e.id))?,
            text: e.expected.clone(),
            // 計分只看文字；音節在 `export` 解碼時已經用過了。
            syllables: Vec::new(),
            source: String::new(),
            note: String::new(),
            surrounding: String::new(),
        });
    }
    Ok(run::evaluate(&sentences, |s| Outcome {
        got: choices[s.id.as_str()].to_owned(),
        latencies_us: Vec::new(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ime_core::gold::Status;
    use ime_core::{BaseDict, DictBuilder, Syllable, Variant};

    fn entry(id: &str, expected: &str, candidates: &[(&str, f64)]) -> NbestEntry {
        NbestEntry {
            id: id.into(),
            status: "auto".into(),
            expected: expected.into(),
            surrounding: String::new(),
            candidates: candidates
                .iter()
                .map(|(text, score)| Candidate {
                    text: (*text).into(),
                    score: *score,
                })
                .collect(),
        }
    }

    fn scored(id: &str, scores: &[(&str, f64)]) -> ScoreEntry {
        ScoreEntry {
            id: id.into(),
            scores: scores.iter().map(|(t, s)| ((*t).into(), *s)).collect(),
        }
    }

    /// 重排之後送出的文字；打對時就是正確答案。
    fn choice(e: &NbestEntry, s: &ScoreEntry, n: usize, weight: f64) -> String {
        let r = rerank(std::slice::from_ref(e), std::slice::from_ref(s), n, weight).unwrap();
        r.failures
            .first()
            .map_or_else(|| e.expected.clone(), |f| f.got.clone())
    }

    #[test]
    fn export_lists_candidates_best_first() {
        let zhuyin: Vec<Syllable> = vec!["ㄕˋ".parse().unwrap()];
        let mut b = DictBuilder::new();
        b.add_phrase("市", &zhuyin, -3.5, Variant::Primary);
        b.add_phrase("是", &zhuyin, -1.5, Variant::Primary);
        b.add_phrase("事", &zhuyin, -2.5, Variant::Primary);
        let bytes = b.build();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let sentence = Sentence {
            id: "a".into(),
            status: Status::Verified,
            text: "事".into(),
            syllables: zhuyin,
            source: "test".into(),
            note: String::new(),
            surrounding: "出了什麼".into(),
        };
        let entries = export(&dict, &[sentence], 2);
        assert_eq!(entries.len(), 1);
        assert_eq!(
            (entries[0].id.as_str(), entries[0].status.as_str()),
            ("a", "verified")
        );
        assert_eq!(entries[0].expected, "事");
        assert_eq!(entries[0].surrounding, "出了什麼");
        let texts: Vec<&str> = entries[0]
            .candidates
            .iter()
            .map(|c| c.text.as_str())
            .collect();
        assert_eq!(texts, ["是", "事"]);
    }

    #[test]
    fn model_score_decides_when_ngram_weight_is_zero() {
        let e = entry("a", "再見", &[("在見", -5.0), ("再見", -6.0)]);
        let s = scored("a", &[("在見", -20.0), ("再見", -10.0)]);
        assert_eq!(choice(&e, &s, 10, 0.0), "再見");
        let r = rerank(&[e], &[s], 10, 0.0).unwrap();
        assert_eq!(r.subsets["auto"].correct, 1);
        assert_eq!(r.subset_ids["auto"], ["a"]);
    }

    #[test]
    fn ngram_score_is_converted_from_log10() {
        // n-gram 差 1（log10）= 2.303（自然對數），大於模型的差距 2。
        let e = entry("a", "甲", &[("甲", -5.0), ("乙", -6.0)]);
        let s = scored("a", &[("甲", -12.0), ("乙", -10.0)]);
        assert_eq!(choice(&e, &s, 10, 0.0), "乙");
        assert_eq!(choice(&e, &s, 10, 1.0), "甲");
        assert_eq!(choice(&e, &s, 10, 0.8), "乙");
    }

    #[test]
    fn only_the_first_n_candidates_are_considered() {
        let e = entry("a", "丙", &[("甲", -5.0), ("乙", -6.0), ("丙", -7.0)]);
        let s = scored("a", &[("甲", -12.0), ("乙", -11.0), ("丙", -1.0)]);
        assert_eq!(choice(&e, &s, 2, 0.0), "乙");
        assert_eq!(choice(&e, &s, 3, 0.0), "丙");
    }

    #[test]
    fn equal_scores_keep_the_current_first_choice() {
        let e = entry("a", "甲", &[("甲", -5.0), ("乙", -6.0)]);
        let s = scored("a", &[("甲", -3.0), ("乙", -3.0)]);
        assert_eq!(choice(&e, &s, 10, 0.0), "甲");
    }

    #[test]
    fn incomplete_scores_are_an_error() {
        let e = entry("a", "甲", &[("甲", -5.0), ("乙", -6.0)]);
        let error =
            |scores: &[ScoreEntry]| rerank(std::slice::from_ref(&e), scores, 10, 0.0).unwrap_err();
        assert!(error(&[]).contains('a'));
        assert!(error(&[scored("a", &[("甲", -3.0)])]).contains('乙'));
        assert!(error(&[scored("a", &[("甲", -3.0), ("乙", f64::NAN)])]).contains('乙'));
    }
}
