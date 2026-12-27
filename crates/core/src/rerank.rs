//! 重排介面：讀著周邊文字，從解碼器的前幾名整句裡挑出首選（ADR 0004）。
//!
//! 組字狀態機只認得這個介面，不知道背後是神經模型、測試用的假重排器，還是什麼都不做的
//! [`NoopReranker`]。

use std::fmt;

use crate::decoder::Hypothesis;

/// 交給重排器的周邊文字最多幾個字；更長時只留最靠近游標的部分。
pub const MAX_SURROUNDING_CHARS: usize = 128;

pub trait Reranker: fmt::Debug + Send + Sync {
    /// 要看前幾名整句。每次按鍵都會問；回傳 0 表示現在不重排（例如模型還沒載入），
    /// 這時完全不做 N-best 搜尋，直接用 n-gram 首選。
    fn n_best(&self) -> usize;

    /// 開始組字了，接下來會用這段周邊文字重排。實作可以在背景先算好，不得在這裡等。
    fn prepare(&self, _surrounding: &str) {}

    /// 挑出首選，回傳它在 `candidates` 中的索引；`None` 表示維持 n-gram 首選。
    ///
    /// `surrounding` 是組字區之前已經存在的文字，宿主不提供時是空字串；只能為了接下來的
    /// 按鍵暫時留在記憶體，不得寫入檔案或紀錄（GLOSSARY「周邊文字」、ADR 0007）。
    /// `candidates` 至少兩句，依 n-gram 分數由高到低，第一句就是 n-gram 首選。
    fn rerank(&self, surrounding: &str, candidates: &[Hypothesis]) -> Option<usize>;

    /// 把 `candidates` 由最合適到最不合適排好，回傳它們的索引；給候選窗用，打開時才問一次。
    /// `None` 表示維持原本的順序。
    fn order(&self, _surrounding: &str, _candidates: &[Hypothesis]) -> Option<Vec<usize>> {
        None
    }
}

/// 不重排：首選永遠是 n-gram 首選。
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopReranker;

impl Reranker for NoopReranker {
    fn n_best(&self) -> usize {
        0
    }

    fn rerank(&self, _surrounding: &str, _candidates: &[Hypothesis]) -> Option<usize> {
        None
    }
}

/// `text` 最後 [`MAX_SURROUNDING_CHARS`] 個字。
pub(crate) fn nearest(text: &str) -> &str {
    match text.char_indices().rev().nth(MAX_SURROUNDING_CHARS - 1) {
        Some((start, _)) => &text[start..],
        None => text,
    }
}
