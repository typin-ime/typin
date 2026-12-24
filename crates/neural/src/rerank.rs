//! 用模型重排候選句（[`ime_core::rerank`] 的實作）。
//!
//! 總分 = 模型的對數機率 + [`NGRAM_WEIGHT`] × n-gram 分數，最高的當首選。

use std::fmt;
use std::sync::{Arc, Mutex};

use ime_core::Reranker;
use ime_core::decoder::Hypothesis;

use crate::{Model, PrefixCache, Scored};

/// 看前幾名整句。
pub const N_BEST: usize = 10;

/// n-gram 分數（換算成自然對數後）的權重，在自動標註集上選的。
const NGRAM_WEIGHT: f64 = 0.6;

/// 每次重排最多新算幾個字。打分的時間大致和新算的字數成正比（每字約 0.08 ms），
/// 這個上限讓每次重排在 i5-13600KF 上不超過約 2 ms；超過的候選句在回覆之後再補算。
pub const MAX_NEW_CHARS: usize = 24;

/// 留給候選句的位置數；組字區最長 [`ime_core::composer::MAX_SYLLABLES`] 個音節，另留餘裕。
const RESERVE: usize = 48;
const _: () = assert!(RESERVE > ime_core::composer::MAX_SYLLABLES);

/// 一句候選：文字與 n-gram 分數（log10）。
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub text: String,
    pub ngram: f64,
}

impl From<&Hypothesis> for Candidate {
    fn from(h: &Hypothesis) -> Self {
        Candidate {
            text: h.text(),
            ngram: h.score,
        }
    }
}

/// 模型加上目前這段周邊文字的快取，一次服務一個組字區。
pub struct Ranker {
    model: Arc<Model>,
    cache: Option<(String, PrefixCache)>,
    /// 上一次 [`Ranker::pick`] 跳過、留給 [`Ranker::finish`] 補算的候選句。
    deferred: Vec<String>,
}

impl Ranker {
    pub fn new(model: Arc<Model>) -> Ranker {
        Ranker {
            model,
            cache: None,
            deferred: Vec::new(),
        }
    }

    /// 先算好周邊文字；和目前這段相同時什麼都不做。
    pub fn prepare(&mut self, surrounding: &str) {
        self.cache_for(surrounding);
    }

    /// 首選在 `candidates` 中的索引；有任何一句打不了分時不表示意見。
    ///
    /// 最多新算 [`MAX_NEW_CHARS`] 個字，只在算到的候選句裡挑（n-gram 首選一定算到）；
    /// 跳過的由 [`Ranker::finish`] 補算。
    pub fn pick(&mut self, surrounding: &str, candidates: &[Candidate]) -> Option<usize> {
        let texts: Vec<&str> = candidates.iter().map(|c| c.text.as_str()).collect();
        let model = Arc::clone(&self.model);
        let scores = self
            .cache_for(surrounding)
            .score_within(&model, &texts, MAX_NEW_CHARS);
        self.deferred = scores
            .iter()
            .zip(&texts)
            .filter(|(s, _)| **s == Scored::Deferred)
            .map(|(_, t)| (*t).to_owned())
            .collect();
        let mut best: Option<(usize, f64)> = None;
        for (i, (score, c)) in scores.iter().zip(candidates).enumerate() {
            let logp = match *score {
                Scored::Logp(logp) => logp,
                Scored::TooLong => return None,
                Scored::Deferred => continue,
            };
            let total = f64::from(logp) + NGRAM_WEIGHT * std::f64::consts::LN_10 * c.ngram;
            // 同分時留前面的，也就是 n-gram 分數較高的。
            if best.is_none_or(|(_, b)| total > b) {
                best = Some((i, total));
            }
        }
        best.map(|(i, _)| i)
    }

    /// 補算上一次 [`Ranker::pick`] 跳過的候選句，下一次重排就吃得到。在回覆之後、
    /// 下一個按鍵之前做。
    pub fn finish(&mut self) {
        let deferred = std::mem::take(&mut self.deferred);
        if let (false, Some((_, cache))) = (deferred.is_empty(), self.cache.as_mut()) {
            let texts: Vec<&str> = deferred.iter().map(String::as_str).collect();
            cache.extend(&self.model, &texts);
        }
    }

    /// 丟掉周邊文字與算到一半的狀態。
    pub fn forget(&mut self) {
        self.cache = None;
        self.deferred.clear();
    }

    /// 是否還留著某段周邊文字。
    pub fn remembers(&self) -> bool {
        self.cache.is_some()
    }

    fn cache_for(&mut self, surrounding: &str) -> &mut PrefixCache {
        if self.cache.as_ref().is_none_or(|(s, _)| s != surrounding) {
            let cache = PrefixCache::new(self.model.context(surrounding, RESERVE));
            self.cache = Some((surrounding.to_owned(), cache));
        }
        &mut self.cache.as_mut().expect("剛剛放進去的").1
    }
}

/// 在呼叫端的 thread 上直接算完，沒有時間上限。給評測用，結果不受機器快慢影響；
/// 引擎用的版本有時間上限，在 `ime-engine`。
pub struct BlockingReranker(Mutex<Ranker>);

impl BlockingReranker {
    pub fn new(model: Arc<Model>) -> BlockingReranker {
        BlockingReranker(Mutex::new(Ranker::new(model)))
    }
}

impl fmt::Debug for BlockingReranker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("BlockingReranker")
    }
}

impl Reranker for BlockingReranker {
    fn n_best(&self) -> usize {
        N_BEST
    }

    fn rerank(&self, surrounding: &str, candidates: &[Hypothesis]) -> Option<usize> {
        let candidates: Vec<Candidate> = candidates.iter().map(Candidate::from).collect();
        let mut ranker = self.0.lock().ok()?;
        let choice = ranker.pick(surrounding, &candidates);
        ranker.finish();
        choice
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny() -> Arc<Model> {
        Arc::new(Model::from_bytes(include_bytes!("../tests/data/tiny.bin")).unwrap())
    }

    fn candidates(ngram: [f64; 2]) -> Vec<Candidate> {
        ["我們去市場吧", "我們去是場吧"]
            .iter()
            .zip(ngram)
            .map(|(t, ngram)| Candidate {
                text: (*t).to_owned(),
                ngram,
            })
            .collect()
    }

    #[test]
    fn the_model_and_the_ngram_both_count() {
        let mut r = Ranker::new(tiny());
        // PyTorch 對照：市場 −18.92、是場 −19.40，模型偏好第一句。
        assert_eq!(r.pick("今天放晴，", &candidates([-5.0, -5.0])), Some(0));
        assert_eq!(r.pick("今天放晴，", &candidates([-9.0, -5.0])), Some(1));
    }

    #[test]
    fn state_left_by_other_text_never_changes_the_answer() {
        let model = tiny();
        let mut reused = Ranker::new(Arc::clone(&model));
        for (surrounding, ngram) in [
            ("", [-5.0, -5.0]),
            ("今天放晴，", [-5.3, -5.0]),
            ("", [-5.2, -5.0]),
            ("我們", [-5.0, -5.0]),
        ] {
            let fresh = Ranker::new(Arc::clone(&model)).pick(surrounding, &candidates(ngram));
            assert_eq!(reused.pick(surrounding, &candidates(ngram)), fresh);
        }
        reused.forget();
        assert!(!reused.remembers());
    }

    #[test]
    fn candidates_over_the_limit_wait_until_finish() {
        // 兩句各 20 個不同的字，加起來超過上限；第二句的 n-gram 分數高得多。
        const _: () = assert!(MAX_NEW_CHARS < 40);
        let c = [("的".repeat(20), -50.0), ("我".repeat(20), -5.0)]
            .map(|(text, ngram)| Candidate { text, ngram });
        let mut r = Ranker::new(tiny());
        assert_eq!(r.pick("", &c), Some(0), "第二句這次沒算，只在算過的裡面挑");
        r.finish();
        assert_eq!(r.pick("", &c), Some(1), "補算之後兩句都比");
    }

    #[test]
    fn a_candidate_that_does_not_fit_leaves_the_ngram_choice_alone() {
        let mut r = Ranker::new(tiny());
        let mut c = candidates([-5.0, -5.0]);
        c[1].text = "我".repeat(1000);
        assert_eq!(r.pick("", &c), None);
    }
}
