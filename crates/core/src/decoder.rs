//! 整句解碼：在詞網格上找出分數最高的斷詞與選字。
//!
//! 詞網格的每條邊是「從第 i 個音節到第 j 個音節的一個詞」。分數是以 10 為底的
//! 對數機率；相鄰兩詞之間用 bigram 與 unigram 內插：
//!
//! ```text
//! P(w | prev) = λ · P_bigram(w | prev) + (1 − λ) · P_unigram(w)     （沒有 bigram 時只剩後項）
//! ```
//!
//! λ = 0.8 是詞庫來源資料建議的值。每條邊再加上兩項固定扣分：
//!
//! - **每詞扣分**（[`WORD_PENALTY`]）：每多切一個詞就扣一次，偏好較長、較完整的詞。
//! - **讀音類別扣分**（[`variant_penalty`]）：次要讀音扣一點，罕用讀音扣很多。unigram 依詞形統計、
//!   不分讀音，沒有這一項的話，「給」的罕用讀音 ㄐㄧˇ 會和「幾」搶位置。
//!
//! 以 Viterbi 動態規劃求最佳路徑，狀態是「結尾位置＋最後一個詞」。

use crate::dict::{Dictionary, Variant, WordId};
use crate::syllable::Syllable;

/// bigram 的內插權重。
const LAMBDA: f64 = 0.8;
/// 每個詞的固定扣分（log10）：log10(0.5)。
const WORD_PENALTY: f64 = -std::f64::consts::LOG10_2;
/// 次要讀音與罕用讀音的扣分（log10）。
const SECONDARY_PENALTY: f64 = -0.05;
const UNCOMMON_PENALTY: f64 = -4.95;

fn variant_penalty(variant: Variant) -> f64 {
    match variant {
        Variant::Primary => 0.0,
        Variant::Secondary => SECONDARY_PENALTY,
        Variant::Uncommon => UNCOMMON_PENALTY,
    }
}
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

/// N-best 的一個候選句。
#[derive(Debug, Clone, PartialEq)]
pub struct Hypothesis {
    pub segments: Vec<Segment>,
    /// 整句的對數機率（與首選用同一套分數）。
    pub score: f64,
}

impl Hypothesis {
    pub fn text(&self) -> String {
        self.segments.iter().map(|s| s.text.as_str()).collect()
    }
}

/// N-best 搜尋最多展開幾次，避免極端句子拖太久。
const MAX_NBEST_POPS: usize = 50_000;

#[derive(Debug)]
struct Node {
    start: usize,
    text: String,
    word: Option<WordId>,
    /// 這個詞的 unigram 分數。
    log_prob: f32,
    /// 這條邊的固定扣分（每詞扣分＋讀音類別扣分）。
    penalty: f64,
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
            let mut candidates: Vec<(String, Option<WordId>, f32, f64)> = dict
                .phrases(&self.syllables[start..end])
                .into_iter()
                .map(|p| {
                    let penalty = WORD_PENALTY + variant_penalty(p.variant);
                    (p.text.to_owned(), Some(p.word), p.log_prob, penalty)
                })
                .collect();
            if candidates.len() > MAX_PHRASES_PER_SPAN {
                // 依扣分後的 unigram 取前幾名，罕用讀音不佔名額。
                let key = |c: &(String, Option<WordId>, f32, f64)| f64::from(c.2) + c.3;
                candidates.sort_by(|a, b| key(b).total_cmp(&key(a)));
                candidates.truncate(MAX_PHRASES_PER_SPAN);
            }
            if candidates.is_empty() && end == start + 1 {
                // 保證網格連通：查不到的音節直接以注音呈現。
                candidates.push((syllable.to_string(), None, UNKNOWN_LOG_PROB, WORD_PENALTY));
            }
            for (text, word, log_prob, penalty) in candidates {
                let (best, back) =
                    best_predecessor(dict, &self.nodes[start], start, word, log_prob);
                column.push(Node {
                    start,
                    text,
                    word,
                    log_prob,
                    penalty,
                    best: best + penalty,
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

    /// 在第 `at` 個音節之前插入一個音節（`at == len()` 等同 [`push`](Self::push)）。
    ///
    /// 結尾在 `at` 之前的欄不受影響，只重算其後的欄，所以成本與插入點之後的長度成正比。
    pub fn insert(&mut self, dict: &impl Dictionary, at: usize, syllable: Syllable) {
        let at = at.min(self.syllables.len());
        let rest = self.truncate(at);
        self.push(dict, syllable);
        for s in rest {
            self.push(dict, s);
        }
    }

    /// 刪掉第 `at` 個音節（0 起算），回傳被刪的音節；超出範圍時不做事。
    pub fn remove(&mut self, dict: &impl Dictionary, at: usize) -> Option<Syllable> {
        if at >= self.syllables.len() {
            return None;
        }
        let mut rest = self.truncate(at).into_iter();
        let removed = rest.next();
        for s in rest {
            self.push(dict, s);
        }
        removed
    }

    /// 只留前 `len` 個音節，回傳被切掉的部分。
    fn truncate(&mut self, len: usize) -> Vec<Syllable> {
        self.nodes.truncate(len + 1);
        self.syllables.split_off(len)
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

    /// 分數最高的前 `n` 個整句，依分數由高到低，文字不重複。
    ///
    /// 由句尾往回做 A* 搜尋：部分假設是「某個節點到句尾」的一段，已知分數 g 是這個節點之後
    /// 所有轉移的分數，啟發值是 Viterbi 算好的「句首到這個節點的最佳分數」。啟發值是精確的，
    /// 所以完整的句子會依分數高低依序被取出。斷詞不同但文字相同的句子只留分數最高的。
    /// 只在需要時（評測、選字）呼叫，不影響一般打字的延遲。
    pub fn n_best(&self, dict: &impl Dictionary, n: usize) -> Vec<Hypothesis> {
        use std::collections::{BinaryHeap, HashSet};

        let end = self.syllables.len();
        let mut results = Vec::new();
        if n == 0 || end == 0 {
            return results;
        }
        // links[k] = (結尾位置, 節點索引, 下一個詞的 link)；由後往前串成一條路徑。
        let mut links: Vec<(usize, usize, Option<usize>)> = Vec::new();
        let mut heap = BinaryHeap::new();
        for (i, node) in self.nodes[end].iter().enumerate() {
            links.push((end, i, None));
            heap.push(Partial {
                f: node.best,
                g: 0.0,
                link: links.len() - 1,
            });
        }
        let mut seen = HashSet::new();
        let mut pops = 0;
        while let Some(Partial { g, link, .. }) = heap.pop() {
            pops += 1;
            if pops > MAX_NBEST_POPS {
                break;
            }
            let (e, i, _) = links[link];
            let node = &self.nodes[e][i];
            if node.start == 0 {
                let segments = self.path(&links, link);
                let text: String = segments.iter().map(|s| s.text.as_str()).collect();
                if seen.insert(text) {
                    results.push(Hypothesis {
                        segments,
                        score: node.best + g,
                    });
                    if results.len() == n {
                        break;
                    }
                }
                continue;
            }
            for (pi, prev) in self.nodes[node.start].iter().enumerate() {
                let g2 = g + transition(dict, prev.word, node.word, node.log_prob) + node.penalty;
                links.push((node.start, pi, Some(link)));
                heap.push(Partial {
                    f: prev.best + g2,
                    g: g2,
                    link: links.len() - 1,
                });
            }
        }
        results
    }

    /// 從某個 link 往句尾走，組出整句的各段。
    fn path(&self, links: &[(usize, usize, Option<usize>)], first: usize) -> Vec<Segment> {
        let mut segments = Vec::new();
        let mut cur = Some(first);
        while let Some(k) = cur {
            let (e, i, next) = links[k];
            let node = &self.nodes[e][i];
            segments.push(Segment {
                text: node.text.clone(),
                word: node.word,
                syllables: e - node.start,
            });
            cur = next;
        }
        segments
    }

    /// 網格中文字恰好等於 `target` 的最佳路徑分數；網格裡沒有這句時為 `None`。
    ///
    /// 用來判斷首選錯誤時，正確的句子是「分數輸了」還是「根本不在網格裡」。
    /// 只接受每個音節對應一個字的句子（評測句都是如此）。
    pub fn path_score(&self, dict: &impl Dictionary, target: &str) -> Option<f64> {
        let chars: Vec<char> = target.chars().collect();
        if chars.len() != self.syllables.len() || chars.is_empty() {
            return None;
        }
        let matches = |start: usize, end: usize, node: &Node| {
            node.text.chars().eq(chars[start..end].iter().copied())
        };
        // best[j][i]：以 nodes[j][i] 結尾、且到這裡為止文字都相符的最佳分數。
        let mut best: Vec<Vec<Option<f64>>> = vec![Vec::new()];
        for end in 1..=chars.len() {
            let column = self.nodes[end]
                .iter()
                .map(|node| {
                    if !matches(node.start, end, node) {
                        return None;
                    }
                    if node.start == 0 {
                        return Some(f64::from(node.log_prob) + node.penalty);
                    }
                    self.nodes[node.start]
                        .iter()
                        .zip(&best[node.start])
                        .filter_map(|(prev, score)| {
                            score.map(|s| s + transition(dict, prev.word, node.word, node.log_prob))
                        })
                        .max_by(f64::total_cmp)
                        .map(|s| s + node.penalty)
                })
                .collect();
            best.push(column);
        }
        best[chars.len()]
            .iter()
            .flatten()
            .copied()
            .max_by(f64::total_cmp)
    }
}

/// N-best 搜尋中的部分假設，依 f = 啟發值 + g 排序。
struct Partial {
    f: f64,
    g: f64,
    link: usize,
}

impl PartialEq for Partial {
    fn eq(&self, other: &Self) -> bool {
        self.f.total_cmp(&other.f).is_eq()
    }
}

impl Eq for Partial {}

impl PartialOrd for Partial {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Partial {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.f.total_cmp(&other.f)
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
    fn insert_and_remove_match_full_decode() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let mut lattice = Lattice::new();
        for s in syl("ㄕˋ ㄏㄠˇ") {
            lattice.push(&dict, s);
        }
        // 中間插入：前面的欄照舊，後面的欄重算，結果要和從頭解碼一樣。
        lattice.insert(&dict, 1, syl("ㄔㄤˇ")[0]);
        assert_eq!(lattice.syllables(), syl("ㄕˋ ㄔㄤˇ ㄏㄠˇ"));
        assert_eq!(lattice.best(), decode(&dict, &syl("ㄕˋ ㄔㄤˇ ㄏㄠˇ")));
        lattice.insert(&dict, 0, syl("ㄋㄧˇ")[0]);
        assert_eq!(lattice.best(), decode(&dict, &syl("ㄋㄧˇ ㄕˋ ㄔㄤˇ ㄏㄠˇ")));

        assert_eq!(lattice.remove(&dict, 1), Some(syl("ㄕˋ")[0]));
        assert_eq!(lattice.best(), decode(&dict, &syl("ㄋㄧˇ ㄔㄤˇ ㄏㄠˇ")));
        assert_eq!(lattice.remove(&dict, 3), None, "out of range");
        assert_eq!(lattice.remove(&dict, 2), Some(syl("ㄏㄠˇ")[0]));
        assert_eq!(lattice.best(), decode(&dict, &syl("ㄋㄧˇ ㄔㄤˇ")));
        lattice.insert(&dict, 99, syl("ㄏㄠˇ")[0]);
        assert_eq!(
            lattice.syllables(),
            syl("ㄋㄧˇ ㄔㄤˇ ㄏㄠˇ"),
            "clamped to the end"
        );
    }

    #[test]
    fn uncommon_readings_rarely_win() {
        // unigram 不分讀音：「給」的罕用讀音 ㄐㄧˇ 沿用常用讀音的高分，扣分後要輸給「幾」。
        let mut b = DictBuilder::new();
        b.add_phrase("給", &syl("ㄐㄧˇ"), -2.5, Variant::Uncommon);
        b.add_phrase("幾", &syl("ㄐㄧˇ"), -3.5, Variant::Primary);
        let bytes = b.build();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        assert_eq!(texts(&decode(&dict, &syl("ㄐㄧˇ"))), ["幾"]);
        let l = lattice(&dict, "ㄐㄧˇ");
        let all = l.n_best(&dict, 5);
        assert_eq!(
            all.iter().map(Hypothesis::text).collect::<Vec<_>>(),
            ["幾", "給"]
        );
        let s = l.path_score(&dict, "給").unwrap();
        assert!(
            (s - all[1].score).abs() < 1e-9,
            "path_score includes penalties"
        );
    }

    #[test]
    fn uncommon_readings_do_not_take_span_slots() {
        // 罕用讀音的高 unigram 不能把常用讀音擠出每段候選上限。
        let mut b = DictBuilder::new();
        for i in 0..MAX_PHRASES_PER_SPAN {
            let c = char::from_u32(0x4E00 + i as u32).unwrap().to_string();
            b.add_phrase(&c, &syl("ㄅㄚ"), -1.0, Variant::Uncommon);
        }
        b.add_phrase("八", &syl("ㄅㄚ"), -4.0, Variant::Primary);
        let bytes = b.build();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        assert_eq!(texts(&decode(&dict, &syl("ㄅㄚ"))), ["八"]);
    }

    fn lattice(dict: &impl Dictionary, zhuyin: &str) -> Lattice {
        let mut l = Lattice::new();
        for s in syl(zhuyin) {
            l.push(dict, s);
        }
        l
    }

    #[test]
    fn n_best_lists_distinct_sentences_by_score() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let l = lattice(&dict, "ㄕˋ ㄔㄤˇ");
        let all = l.n_best(&dict, 100);
        let texts: Vec<String> = all.iter().map(Hypothesis::text).collect();
        assert_eq!(texts.len(), 4, "{texts:?}");
        assert_eq!(texts[0], "市場");
        assert_eq!(all[0].segments, l.best());
        assert!(all.windows(2).all(|w| w[0].score >= w[1].score));
        // 每個候選句的分數，就是網格中這段文字的最佳路徑分數。
        for h in &all {
            let s = l.path_score(&dict, &h.text()).unwrap();
            assert!(
                (s - h.score).abs() < 1e-9,
                "{}: {s} vs {}",
                h.text(),
                h.score
            );
        }
        assert_eq!(l.n_best(&dict, 2).len(), 2);
    }

    #[test]
    fn n_best_merges_segmentations_of_the_same_text() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        // 「你好」可以是一個詞，也可以是「你」＋「好」，只算一句。
        let texts: Vec<String> = lattice(&dict, "ㄋㄧˇ ㄏㄠˇ")
            .n_best(&dict, 10)
            .iter()
            .map(Hypothesis::text)
            .collect();
        assert_eq!(texts, ["你好", "擬好"]);
    }

    #[test]
    fn path_score_is_none_for_sentences_outside_the_lattice() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let l = lattice(&dict, "ㄕˋ ㄔㄤˇ");
        assert!(l.path_score(&dict, "是場").is_some());
        assert_eq!(l.path_score(&dict, "試場"), None);
        assert_eq!(l.path_score(&dict, "市"), None);
        assert!(Lattice::new().n_best(&dict, 5).is_empty());
    }

    #[test]
    fn empty_input_gives_nothing() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        assert!(decode(&dict, &[]).is_empty());
    }
}
