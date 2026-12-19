//! 整句解碼：在詞網格上找出分數最高的斷詞與選字。
//!
//! 詞網格的每條邊是「從第 i 個音節到第 j 個音節的一個詞」。分數是以 10 為底的
//! 對數機率；相鄰兩詞之間用 bigram 與 unigram 內插：
//!
//! ```text
//! P(w | prev) = λ · P_bigram(w | prev) + (1 − λ) · P_unigram(w)     （沒有 bigram 時只剩後項）
//! ```
//!
//! λ = 0.8 沿用語言模型資料的設定。以 Viterbi 動態規劃求最佳路徑，狀態是「結尾位置＋最後一個詞」。

use crate::dict::{Dictionary, WordId};
use crate::syllable::Syllable;

/// bigram 的內插權重。
const LAMBDA: f64 = 0.8;
/// 詞網格中一個詞最多涵蓋的音節數。
pub const MAX_WORD_SYLLABLES: usize = 10;
/// 每段音節最多考慮幾個詞（依 unigram 取前幾名），限制網格大小以控制延遲。
pub const MAX_PHRASES_PER_SPAN: usize = 24;
/// 詞庫查不到任何單字時，用注音本身當作佔位詞的分數。
const UNKNOWN_LOG_PROB: f32 = -20.0;

/// 解碼結果的一段：一個詞。
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub text: String,
    /// 詞庫中的詞；查不到的音節以注音佔位時為 `None`。
    pub word: Option<WordId>,
    /// 這個詞涵蓋的音節數。
    pub syllables: usize,
}

#[derive(Debug)]
struct Node {
    start: usize,
    text: String,
    word: Option<WordId>,
    /// 從句首到這個詞（含）的最佳分數。
    best: f64,
    /// 前一個詞在 `nodes[start]` 中的索引；句首為 `None`。
    back: Option<usize>,
}

/// 找出整串音節分數最高的斷詞與選字。
pub fn decode(dict: &impl Dictionary, syllables: &[Syllable]) -> Vec<Segment> {
    let mut lattice = Lattice::new();
    for &s in syllables {
        lattice.push(dict, s);
    }
    lattice.best()
}

/// 可以逐音節增長的詞網格。
///
/// Viterbi 由前往後計算，以第 j 個音節結尾的節點只依賴前 j 個音節，所以在尾端加一個音節
/// 只需要算新的一欄；刪掉尾端音節則直接丟掉最後一欄。打字時每個按鍵的成本因此與句長
/// 幾乎無關。
#[derive(Debug)]
pub struct Lattice {
    syllables: Vec<Syllable>,
    /// nodes[j]：所有在第 j 個音節之前結束的詞；nodes[0] 永遠是空的。
    nodes: Vec<Vec<Node>>,
}

impl Default for Lattice {
    fn default() -> Self {
        Self::new()
    }
}

impl Lattice {
    pub fn new() -> Self {
        Self {
            syllables: Vec::new(),
            nodes: vec![Vec::new()],
        }
    }

    pub fn syllables(&self) -> &[Syllable] {
        &self.syllables
    }

    pub fn len(&self) -> usize {
        self.syllables.len()
    }

    pub fn is_empty(&self) -> bool {
        self.syllables.is_empty()
    }

    /// 在尾端加一個音節，算出以它結尾的所有詞。
    pub fn push(&mut self, dict: &impl Dictionary, syllable: Syllable) {
        self.syllables.push(syllable);
        let end = self.syllables.len();
        let mut column = Vec::new();
        for start in end.saturating_sub(MAX_WORD_SYLLABLES)..end {
            if start > 0 && self.nodes[start].is_empty() {
                continue;
            }
            let mut candidates: Vec<(String, Option<WordId>, f32)> = dict
                .phrases(&self.syllables[start..end])
                .into_iter()
                .take(MAX_PHRASES_PER_SPAN)
                .map(|p| (p.text.to_owned(), Some(p.word), p.log_prob))
                .collect();
            if candidates.is_empty() && end == start + 1 {
                // 保證網格連通：查不到的音節直接以注音呈現。
                candidates.push((syllable.to_string(), None, UNKNOWN_LOG_PROB));
            }
            for (text, word, log_prob) in candidates {
                let (best, back) =
                    best_predecessor(dict, &self.nodes[start], start, word, log_prob);
                column.push(Node {
                    start,
                    text,
                    word,
                    best,
                    back,
                });
            }
        }
        self.nodes.push(column);
    }

    /// 刪掉尾端的音節。
    pub fn pop(&mut self) -> Option<Syllable> {
        let syllable = self.syllables.pop()?;
        self.nodes.pop();
        Some(syllable)
    }

    pub fn clear(&mut self) {
        *self = Self::new();
    }

    /// 刪掉前 `count` 個音節並重建網格（只在組字區溢出時發生）。
    pub fn drain_front(&mut self, dict: &impl Dictionary, count: usize) {
        let rest = self.syllables.split_off(count.min(self.syllables.len()));
        self.clear();
        for s in rest {
            self.push(dict, s);
        }
    }

    /// 目前分數最高的整句。
    pub fn best(&self) -> Vec<Segment> {
        let mut end = self.syllables.len();
        let Some(mut index) = argmax(&self.nodes[end]) else {
            return Vec::new();
        };
        let mut segments = Vec::new();
        loop {
            let node = &self.nodes[end][index];
            segments.push(Segment {
                text: node.text.clone(),
                word: node.word,
                syllables: end - node.start,
            });
            match node.back {
                Some(prev) => {
                    end = node.start;
                    index = prev;
                }
                None => break,
            }
        }
        segments.reverse();
        segments
    }
}

fn best_predecessor(
    dict: &impl Dictionary,
    prevs: &[Node],
    start: usize,
    word: Option<WordId>,
    log_prob: f32,
) -> (f64, Option<usize>) {
    if start == 0 {
        return (f64::from(log_prob), None);
    }
    prevs
        .iter()
        .enumerate()
        .map(|(i, prev)| {
            (
                prev.best + transition(dict, prev.word, word, log_prob),
                Some(i),
            )
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .expect("caller skips positions without predecessors")
}

/// 在 `prev` 之後接上一個 unigram 為 `log_prob` 的詞 `word` 的對數機率。
fn transition(
    dict: &impl Dictionary,
    prev: Option<WordId>,
    word: Option<WordId>,
    log_prob: f32,
) -> f64 {
    let unigram = f64::from(log_prob);
    let bigram = match (prev, word) {
        (Some(p), Some(w)) => dict.bigram(p, w),
        _ => None,
    };
    match bigram {
        Some(b) => {
            (LAMBDA * 10f64.powf(f64::from(b)) + (1.0 - LAMBDA) * 10f64.powf(unigram)).log10()
        }
        None => unigram + (1.0 - LAMBDA).log10(),
    }
}

fn argmax(nodes: &[Node]) -> Option<usize> {
    (0..nodes.len()).max_by(|&a, &b| nodes[a].best.total_cmp(&nodes[b].best))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dict::{BaseDict, DictBuilder, Variant};

    fn syl(s: &str) -> Vec<Syllable> {
        s.split_whitespace().map(|x| x.parse().unwrap()).collect()
    }

    fn texts(segments: &[Segment]) -> Vec<&str> {
        segments.iter().map(|s| s.text.as_str()).collect()
    }

    fn dict_bytes() -> Vec<u8> {
        let mut b = DictBuilder::new();
        let p = Variant::Primary;
        b.add_phrase("你", &syl("ㄋㄧˇ"), -2.5, p);
        b.add_phrase("擬", &syl("ㄋㄧˇ"), -5.0, p);
        b.add_phrase("好", &syl("ㄏㄠˇ"), -2.4, p);
        b.add_phrase("你好", &syl("ㄋㄧˇ ㄏㄠˇ"), -4.0, p);
        // 「是」單獨最常見，但「市」接「場」的 bigram 很強。
        b.add_phrase("是", &syl("ㄕˋ"), -1.5, p);
        b.add_phrase("市", &syl("ㄕˋ"), -3.5, p);
        b.add_phrase("場", &syl("ㄔㄤˇ"), -3.0, p);
        b.add_phrase("廠", &syl("ㄔㄤˇ"), -3.2, p);
        b.add_bigram("市", "場", -0.3);
        b.build()
    }

    #[test]
    fn prefers_the_whole_word() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let segments = decode(&dict, &syl("ㄋㄧˇ ㄏㄠˇ"));
        assert_eq!(texts(&segments), ["你好"]);
        assert_eq!(segments[0].syllables, 2);
    }

    #[test]
    fn later_syllables_change_earlier_choices() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        assert_eq!(texts(&decode(&dict, &syl("ㄕˋ"))), ["是"]);
        assert_eq!(texts(&decode(&dict, &syl("ㄕˋ ㄔㄤˇ"))), ["市", "場"]);
    }

    #[test]
    fn unknown_syllables_are_shown_as_zhuyin() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let segments = decode(&dict, &syl("ㄋㄧˇ ㄅㄚ ㄏㄠˇ"));
        assert_eq!(texts(&segments), ["你", "ㄅㄚ", "好"]);
        assert_eq!(segments[1].word, None);
    }

    #[test]
    fn incremental_lattice_matches_full_decode() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let mut lattice = Lattice::new();
        for s in syl("ㄕˋ ㄔㄤˇ ㄋㄧˇ") {
            lattice.push(&dict, s);
        }
        assert_eq!(texts(&lattice.best()), ["市", "場", "你"]);
        lattice.pop();
        lattice.push(&dict, syl("ㄏㄠˇ")[0]);
        assert_eq!(lattice.best(), decode(&dict, &syl("ㄕˋ ㄔㄤˇ ㄏㄠˇ")));
        lattice.drain_front(&dict, 2);
        assert_eq!(texts(&lattice.best()), ["好"]);
        assert_eq!(lattice.len(), 1);
    }

    #[test]
    fn empty_input_gives_nothing() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        assert!(decode(&dict, &[]).is_empty());
    }
}
