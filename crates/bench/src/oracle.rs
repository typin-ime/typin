//! `ime-bench oracle`：選字天花板實驗。
//!
//! 對每一句取解碼器的前 N 名整句（N-best），看正確句子排第幾。「oracle 正確率 @N」是
//! 正確句子落在前 N 名之內的比例，也就是「重排器再聰明，只從這 N 句裡挑」的上限。
//!
//! 不在前 N 名的句子再分成三類，回答「該修打分，還是該修網格」：
//! - `scoring`：正確的句子在網格裡，只是分數輸了（重排或更好的模型有機會救）
//! - `pruned`：某個字在詞庫裡有這個讀音，但排在每段候選上限
//!   （[`MAX_PHRASES_PER_SPAN`]）之外，被網格裁掉
//! - `missing`：詞庫查不到某個字的這個讀音（缺讀音、評測句標錯，或字形不同，例如床／牀）

use ime_core::decoder::{Hypothesis, Lattice, MAX_PHRASES_PER_SPAN};
use ime_core::gold::{Sentence, Status};
use ime_core::{Dictionary, Tolerance};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const SCHEMA: u32 = 1;
/// 報告 oracle 正確率的 N。
pub const REPORT_NS: [usize; 7] = [1, 2, 3, 5, 10, 20, 50];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    Scoring,
    Pruned,
    Missing,
}

impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Category::Scoring => "在網格裡，分數輸了",
            Category::Pruned => "被每段候選上限裁掉",
            Category::Missing => "詞庫查不到某字的這個讀音",
        }
    }
}

/// 一個子集的天花板指標。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Subset {
    pub sentences: usize,
    /// oracle 正確率 @N（0–1），鍵為 N。
    pub accuracy_at: BTreeMap<usize, f64>,
    /// 不在前 `max_n` 名的句數，依類別。
    pub beyond: BTreeMap<Category, usize>,
    /// 首選錯、但正確句子在網格裡時，正確句子比首選低多少（log10 分數差）的中位數。
    pub median_gap_log10: f64,
}

/// 不在首選的一句。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Miss {
    pub id: String,
    pub expected: String,
    pub got: String,
    /// 正確句子在 N-best 中的名次（1 起算）；不在前 `max_n` 名為 `None`。
    pub rank: Option<usize>,
    /// 不在前 `max_n` 名時的原因。
    pub category: Option<Category>,
    /// 正確句子分數減首選分數（log10）；正確句子不在網格裡為 `None`。
    pub gap_log10: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OracleResult {
    pub schema: u32,
    pub created_unix: u64,
    pub engine: String,
    pub dict: String,
    pub gold_files: Vec<String>,
    pub max_n: usize,
    pub subsets: BTreeMap<String, Subset>,
    pub misses: Vec<Miss>,
}

/// 一句的分析結果。
struct Analysis {
    rank: Option<usize>,
    category: Option<Category>,
    got: String,
    gap_log10: Option<f64>,
}

/// 一句的詞網格與前 `n` 名整句，第一名和組字狀態機的首選一致。
pub(crate) fn ranked_n_best(
    dict: &impl Dictionary,
    s: &Sentence,
    n: usize,
) -> (Lattice, Vec<Hypothesis>) {
    let mut lattice = Lattice::new().with_tolerance(Tolerance::default());
    for &syl in &s.syllables {
        lattice.push(dict, syl);
    }
    let mut hyps = lattice.n_best(dict, n);
    // 分數平手時，N-best 與首選（Viterbi）可能挑不同的句子；把首選排到平手者的最前面，
    // oracle @1 才會等於 `ime-bench run` 的首選正確率。
    let best: String = lattice.best().iter().map(|s| s.text.as_str()).collect();
    if let Some(i) = hyps.iter().position(|h| h.text() == best)
        && i > 0
        && hyps[i].score == hyps[0].score
    {
        let h = hyps.remove(i);
        hyps.insert(0, h);
    }
    (lattice, hyps)
}

fn analyze(dict: &impl Dictionary, s: &Sentence, max_n: usize) -> Analysis {
    let (lattice, hyps) = ranked_n_best(dict, s, max_n);
    let got = hyps.first().map(|h| h.text()).unwrap_or_default();
    let rank = hyps.iter().position(|h| h.text() == s.text).map(|i| i + 1);
    let gold_score = lattice.path_score(dict, &s.text);
    let gap_log10 = match (gold_score, hyps.first()) {
        (Some(g), Some(top)) => Some(g - top.score),
        _ => None,
    };
    let category = match (rank, gold_score) {
        (Some(_), _) => None,
        (None, Some(_)) => Some(Category::Scoring),
        (None, None) => Some(missing_or_pruned(dict, s)),
    };
    Analysis {
        rank,
        category,
        got,
        gap_log10,
    }
}

/// 正確句子不在網格裡：看是有字被候選上限裁掉，還是詞庫根本沒有。
fn missing_or_pruned(dict: &impl Dictionary, s: &Sentence) -> Category {
    let chars: Vec<char> = s.text.chars().collect();
    if chars.len() != s.syllables.len() {
        return Category::Missing;
    }
    let mut pruned = false;
    for (i, c) in chars.iter().enumerate() {
        let phrases = dict.phrases(&s.syllables[i..=i]);
        match phrases.iter().position(|p| p.text.chars().eq([*c])) {
            None => return Category::Missing,
            Some(pos) if pos >= MAX_PHRASES_PER_SPAN => pruned = true,
            Some(_) => {}
        }
    }
    if pruned {
        Category::Pruned
    } else {
        // 每個字都在候選內卻組不出整句，不該發生；保守歸為缺詞。
        Category::Missing
    }
}

pub fn run(dict: &impl Dictionary, sentences: &[Sentence], max_n: usize) -> OracleResult {
    struct Acc {
        sentences: usize,
        hits: BTreeMap<usize, usize>,
        beyond: BTreeMap<Category, usize>,
        gaps: Vec<f64>,
    }
    let mut acc: BTreeMap<Status, Acc> = BTreeMap::new();
    let mut misses = Vec::new();
    for s in sentences {
        let a = analyze(dict, s, max_n);
        let e = acc.entry(s.status).or_insert_with(|| Acc {
            sentences: 0,
            hits: BTreeMap::new(),
            beyond: BTreeMap::new(),
            gaps: Vec::new(),
        });
        e.sentences += 1;
        for &n in REPORT_NS.iter().filter(|&&n| n <= max_n) {
            if a.rank.is_some_and(|r| r <= n) {
                *e.hits.entry(n).or_default() += 1;
            }
        }
        if let Some(c) = a.category {
            *e.beyond.entry(c).or_default() += 1;
        }
        if a.rank != Some(1) {
            if let Some(g) = a.gap_log10 {
                e.gaps.push(g);
            }
            misses.push(Miss {
                id: s.id.clone(),
                expected: s.text.clone(),
                got: a.got,
                rank: a.rank,
                category: a.category,
                gap_log10: a.gap_log10,
            });
        }
    }
    let subsets = acc
        .into_iter()
        .map(|(status, mut e)| {
            let accuracy_at = REPORT_NS
                .iter()
                .filter(|&&n| n <= max_n)
                .map(|&n| {
                    let hits = e.hits.get(&n).copied().unwrap_or(0);
                    (n, hits as f64 / e.sentences as f64)
                })
                .collect();
            e.gaps.sort_by(f64::total_cmp);
            let median_gap_log10 = e.gaps.get(e.gaps.len() / 2).copied().unwrap_or(0.0);
            (
                status.as_str().to_owned(),
                Subset {
                    sentences: e.sentences,
                    accuracy_at,
                    beyond: e.beyond,
                    median_gap_log10,
                },
            )
        })
        .collect();
    OracleResult {
        schema: SCHEMA,
        created_unix: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
        engine: "typin".to_owned(),
        dict: String::new(),
        gold_files: Vec::new(),
        max_n,
        subsets,
        misses,
    }
}

/// 文字摘要。
pub fn report(r: &OracleResult, show: usize) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    for (name, s) in &r.subsets {
        let _ = writeln!(
            out,
            "{}：{} 句",
            crate::run::subset_label(name),
            s.sentences
        );
        for (n, acc) in &s.accuracy_at {
            let _ = writeln!(out, "  oracle @{n:<3} {:.2}%", acc * 100.0);
        }
        let total: usize = s.beyond.values().sum();
        let _ = writeln!(
            out,
            "  不在前 {} 名：{} 句（{:.2}%）",
            r.max_n,
            total,
            total as f64 / s.sentences as f64 * 100.0
        );
        for (c, count) in &s.beyond {
            let _ = writeln!(
                out,
                "    {:<24}{count} 句（{:.2}%）",
                c.label(),
                *count as f64 / s.sentences as f64 * 100.0
            );
        }
        let _ = writeln!(
            out,
            "  首選錯時，正確句子比首選低的分數中位數：{:.2}（log10）",
            s.median_gap_log10
        );
    }
    if show > 0 {
        for c in [Category::Scoring, Category::Pruned, Category::Missing] {
            let list: Vec<&Miss> = r.misses.iter().filter(|m| m.category == Some(c)).collect();
            if list.is_empty() {
                continue;
            }
            let _ = writeln!(out, "{}（前 {show} 句；正確 ← 首選）：", c.label());
            for m in list.iter().take(show) {
                let _ = writeln!(out, "  {}：{} ← {}", m.id, m.expected, m.got);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ime_core::{BaseDict, DictBuilder, Syllable, Variant};

    fn syl(s: &str) -> Vec<Syllable> {
        s.split_whitespace().map(|x| x.parse().unwrap()).collect()
    }

    fn sentence(id: &str, text: &str, zhuyin: &str) -> Sentence {
        Sentence {
            id: id.into(),
            status: Status::Auto,
            text: text.into(),
            syllables: syl(zhuyin),
            source: "test".into(),
            note: String::new(),
            surrounding: String::new(),
        }
    }

    #[test]
    fn ties_follow_the_first_choice() {
        // 「在」「再」分數相同：oracle @1 必須和組字狀態機實際送出的首選一致。
        let mut b = DictBuilder::new();
        b.add_phrase("在", &syl("ㄗㄞˋ"), -3.0, Variant::Primary);
        b.add_phrase("再", &syl("ㄗㄞˋ"), -3.0, Variant::Primary);
        let bytes = b.build();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let first = ime_core::decoder::decode(&dict, &syl("ㄗㄞˋ"))[0]
            .text
            .clone();
        for text in ["在", "再"] {
            let r = run(&dict, &[sentence("t", text, "ㄗㄞˋ")], 5);
            let at1 = r.subsets["auto"].accuracy_at[&1];
            assert_eq!(at1 == 1.0, text == first, "{text} (first choice {first})");
            assert_eq!(r.subsets["auto"].accuracy_at[&2], 1.0);
        }
    }

    #[test]
    fn ranks_and_categorizes() {
        let mut b = DictBuilder::new();
        let p = Variant::Primary;
        b.add_phrase("是", &syl("ㄕˋ"), -1.5, p);
        b.add_phrase("市", &syl("ㄕˋ"), -3.5, p);
        b.add_phrase("場", &syl("ㄔㄤˇ"), -3.0, p);
        b.add_phrase("廠", &syl("ㄔㄤˇ"), -3.2, p);
        b.add_bigram("市", "場", -0.3);
        let bytes = b.build();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let sentences = [
            sentence("top", "市場", "ㄕˋ ㄔㄤˇ"),
            sentence("second", "是場", "ㄕˋ ㄔㄤˇ"),
            sentence("absent", "試場", "ㄕˋ ㄔㄤˇ"),
        ];
        let r = run(&dict, &sentences, 2);
        let s = &r.subsets["auto"];
        assert_eq!(s.sentences, 3);
        assert!((s.accuracy_at[&1] - 1.0 / 3.0).abs() < 1e-9);
        assert!((s.accuracy_at[&2] - 2.0 / 3.0).abs() < 1e-9);
        assert!(!s.accuracy_at.contains_key(&5), "only N ≤ max_n");
        assert_eq!(s.beyond.get(&Category::Missing), Some(&1));
        let second = r.misses.iter().find(|m| m.id == "second").unwrap();
        assert_eq!((second.rank, second.category), (Some(2), None));
        assert!(second.gap_log10.unwrap() < 0.0);
        let absent = r.misses.iter().find(|m| m.id == "absent").unwrap();
        assert_eq!(absent.got, "市場");
        assert_eq!(absent.gap_log10, None);
    }
}
