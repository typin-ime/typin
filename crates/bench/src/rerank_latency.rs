//! `ime-bench rerank-latency`：神經重排在打字時的延遲。
//!
//! 逐句一個音節一個音節推進詞網格；每多一個音節，取前 N 名整句交給 [`PrefixCache`] 打分並計時，
//! 和輸入法裡每打完一個音節就重排一次相同。周邊文字取前面幾句評測句的文字（截到最後
//! `context_chars` 字），每句開頭算一次，另外計時。
//!
//! 每次最多新算 `limit` 個字（引擎用 [`ime_neural::MAX_NEW_CHARS`]）；跳過的候選句在計時之後補算，
//! 和引擎在回覆之後、下一個按鍵之前補算相同。
//!
//! 每句另外記錄「這句第一次打分」與「之後每次打分」：第一次樹是空的，之後才吃得到快取。

use std::time::{Duration, Instant};

use ime_core::Dictionary;
use ime_core::decoder::Lattice;
use ime_core::gold::Sentence;
use ime_neural::{Model, PrefixCache, Scored};

/// 留給候選句的位置數；周邊文字超過就從左邊截掉。
const RESERVE: usize = 48;

#[derive(Debug, Default)]
pub struct Report {
    /// 每句開頭算周邊文字。
    pub context: Vec<Duration>,
    /// 每次重排（每個音節一次），含第一個音節。
    pub rerank: Vec<Duration>,
    /// 每句第一個音節的重排（樹是空的）。
    pub first: Vec<Duration>,
    /// 每次重排實際算了幾個字。
    pub computed: Vec<usize>,
    /// 每次重排的候選句字數總和。
    pub candidate_chars: Vec<usize>,
}

pub fn measure(
    dict: &impl Dictionary,
    model: &Model,
    sentences: &[Sentence],
    n: usize,
    context_chars: usize,
    limit: usize,
) -> Report {
    let mut report = Report::default();
    let mut history = String::new();
    for s in sentences {
        let skip = history.chars().count().saturating_sub(context_chars);
        let surrounding: String = history.chars().skip(skip).collect();
        let t = Instant::now();
        let mut cache = PrefixCache::new(model.context(&surrounding, RESERVE));
        report.context.push(t.elapsed());

        let mut lattice = Lattice::new();
        let mut first = true;
        for &syl in &s.syllables {
            lattice.push(dict, syl);
            let texts: Vec<String> = lattice.n_best(dict, n).iter().map(|h| h.text()).collect();
            if texts.len() < 2 {
                continue;
            }
            let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
            let t = Instant::now();
            let scores = std::hint::black_box(cache.score_within(model, &refs, limit));
            let elapsed = t.elapsed();
            let deferred: Vec<&str> = refs
                .iter()
                .zip(&scores)
                .filter(|(_, s)| **s == Scored::Deferred)
                .map(|(t, _)| *t)
                .collect();
            report.rerank.push(elapsed);
            if std::mem::take(&mut first) {
                report.first.push(elapsed);
            }
            report.computed.push(cache.computed());
            cache.extend(model, &deferred);
            report
                .candidate_chars
                .push(refs.iter().map(|t| t.chars().count()).sum());
        }
        history.push_str(&s.text);
        history.push('。');
    }
    report
}

/// 第 q 百分位（0–100），毫秒。
pub fn percentile_ms(values: &[Duration], q: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut v = values.to_vec();
    v.sort();
    let i = ((v.len() - 1) as f64 * q / 100.0).round() as usize;
    v[i].as_secs_f64() * 1000.0
}
