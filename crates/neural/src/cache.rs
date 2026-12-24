//! 跨按鍵的候選句字首快取。
//!
//! 打字時，這次的候選句多半是上次的候選句多一個字，或只改了其中幾個字。把候選句的每個字首存成
//! 一棵字首樹，節點記著那個字每層的 key／value、最後一層的向量，以及從父節點走到它的對數機率；
//! 每次只算樹裡還沒有的字。同一批候選句相同的開頭也只算一次。
//!
//! 樹只在同一段周邊文字下有效；周邊文字變了就換一個新的快取。

use std::collections::HashMap;

use crate::model::{Context, Kv, Model, Past, Row};

/// 樹根：周邊文字最後一個位置。
const ROOT: usize = usize::MAX;

struct Node {
    parent: usize,
    /// 從周邊文字之後算起第幾個字（0 起算）。
    depth: usize,
    kv: Kv,
    /// 最後一層 LayerNorm 之後的向量，用來算下一個字的機率。
    features: Vec<f32>,
    /// 這個位置所有字 logits 的 log-sum-exp。
    norm: f32,
    /// 從父節點走到這個字的對數機率。
    edge: f32,
    /// 在這個字之後結束（下一個是句尾標點）的對數機率。
    end: f32,
    /// 最近一次用到它的是第幾次打分。
    used: u64,
}

/// 一段周邊文字之下的字首樹。
pub struct PrefixCache {
    context: Context,
    nodes: Vec<Option<Node>>,
    free: Vec<usize>,
    children: HashMap<(usize, u16), usize>,
    round: u64,
    computed: usize,
}

/// 一句候選的打分結果。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scored {
    /// 對數機率，含句尾。
    Logp(f32),
    /// 空的，或周邊文字之後放不下。
    TooLong,
    /// 這次新算的字已到上限，沒算。
    Deferred,
}

/// 這次要新增的節點，父節點可能已在樹裡，也可能是同一批的另一個新節點。
#[derive(Clone, Copy)]
enum Parent {
    Tree(usize),
    New(usize),
}

impl PrefixCache {
    pub fn new(context: Context) -> PrefixCache {
        PrefixCache {
            context,
            nodes: Vec::new(),
            free: Vec::new(),
            children: HashMap::new(),
            round: 0,
            computed: 0,
        }
    }

    pub fn context(&self) -> &Context {
        &self.context
    }

    /// 樹裡現在有幾個節點。
    pub fn nodes(&self) -> usize {
        self.nodes.len() - self.free.len()
    }

    /// 上一次打分實際算了幾個字。
    pub fn computed(&self) -> usize {
        self.computed
    }

    fn node(&self, i: usize) -> &Node {
        self.nodes[i].as_ref().expect("節點已被回收")
    }

    /// 和 [`Model::score`] 相同的分數，但重用樹裡已經算過的字首。
    ///
    /// 打完分後回收上一次與這一次都沒用到的節點，樹的大小因此跟著目前的候選句走。
    pub fn score(&mut self, model: &Model, candidates: &[&str]) -> Vec<Option<f32>> {
        self.score_within(model, candidates, usize::MAX)
            .into_iter()
            .map(|s| match s {
                Scored::Logp(logp) => Some(logp),
                Scored::TooLong | Scored::Deferred => None,
            })
            .collect()
    }

    /// 和 [`PrefixCache::score`] 相同，但這次最多新算 `limit` 個字，好讓延遲有上限。
    ///
    /// 依序檢查候選句：放進來會讓新算的字超過 `limit` 的就跳過（[`Scored::Deferred`]），
    /// 後面放得下的照算。第一句不論多長都算。之後再用 [`PrefixCache::score`] 補算跳過的字，
    /// 下一次打分就吃得到。
    pub fn score_within(
        &mut self,
        model: &Model,
        candidates: &[&str],
        limit: usize,
    ) -> Vec<Scored> {
        self.round += 1;
        let encoded: Vec<Vec<u16>> = candidates.iter().map(|c| model.encode(c)).collect();
        let room = model.max_len() - self.context.len();
        // None：這次要算。
        let mut scored: Vec<Option<Scored>> = encoded
            .iter()
            .map(|c| (c.is_empty() || c.len() > room).then_some(Scored::TooLong))
            .collect();

        // 找出每個候選句樹裡沒有的字首，同一批相同的只排一次。
        let mut pending: Vec<(Parent, u16)> = Vec::new();
        let mut pending_index: HashMap<(usize, bool, u16), usize> = HashMap::new();
        let mut first = true;
        for (c, s) in encoded.iter().zip(&mut scored) {
            if s.is_some() {
                continue;
            }
            let before = pending.len();
            let added = self.missing(c, &mut pending, &mut pending_index);
            if !std::mem::take(&mut first) && pending.len() > limit {
                pending.truncate(before);
                for key in added {
                    pending_index.remove(&key);
                }
                *s = Some(Scored::Deferred);
            }
        }
        self.computed = pending.len();
        if !pending.is_empty() {
            self.grow(model, &pending);
        }

        // 走樹加總：每個字的對數機率，加上最後一個字之後結束的機率。
        for (c, s) in encoded.iter().zip(&mut scored) {
            if s.is_some() {
                continue;
            }
            let (mut at, mut total) = (ROOT, 0.0);
            for &id in c {
                at = self.children[&(at, id)];
                let n = self.nodes[at].as_mut().unwrap();
                n.used = self.round;
                total += n.edge;
            }
            *s = Some(Scored::Logp(total + self.node(at).end));
        }
        self.prune();
        scored
            .into_iter()
            .map(|s| s.expect("每句都有結果"))
            .collect()
    }

    /// 把候選句加進樹但不打分，例如補算 [`PrefixCache::score_within`] 跳過的候選句。
    /// 不算一次打分：不影響 [`PrefixCache::computed`]，也不回收節點。
    pub fn extend(&mut self, model: &Model, candidates: &[&str]) {
        let room = model.max_len() - self.context.len();
        let mut pending = Vec::new();
        let mut pending_index = HashMap::new();
        for c in candidates.iter().map(|c| model.encode(c)) {
            if !c.is_empty() && c.len() <= room {
                self.missing(&c, &mut pending, &mut pending_index);
            }
        }
        if !pending.is_empty() {
            self.grow(model, &pending);
        }
    }

    /// 把 `c` 在樹裡沒有的字首排進 `pending`（同一批相同的只排一次），回傳這次新排的鍵。
    fn missing(
        &self,
        c: &[u16],
        pending: &mut Vec<(Parent, u16)>,
        pending_index: &mut HashMap<(usize, bool, u16), usize>,
    ) -> Vec<(usize, bool, u16)> {
        let mut added = Vec::new();
        let mut at = Parent::Tree(ROOT);
        for &id in c {
            at = match at {
                Parent::Tree(p) if self.children.contains_key(&(p, id)) => {
                    Parent::Tree(self.children[&(p, id)])
                }
                _ => {
                    let key = match at {
                        Parent::Tree(p) => (p, false, id),
                        Parent::New(j) => (j, true, id),
                    };
                    let j = *pending_index.entry(key).or_insert_with(|| {
                        pending.push((at, id));
                        added.push(key);
                        pending.len() - 1
                    });
                    Parent::New(j)
                }
            };
        }
        added
    }

    /// 算 `pending` 裡的新字並加進樹。`pending` 裡父節點一定排在子節點前面。
    fn grow(&mut self, model: &Model, pending: &[(Parent, u16)]) {
        let rows: Vec<Row> = pending
            .iter()
            .map(|&(parent, id)| Row {
                id,
                past: self.past(pending, parent),
            })
            .collect();
        let f = model.forward(&self.context, &rows, &|i| &self.node(i).kv);
        let logits = model.logits(&f.features);
        let (d, v) = (model.dim(), model.vocab());
        let norms: Vec<(f32, f32)> = logits
            .chunks_exact(v)
            .map(|l| model.normalizers(l))
            .collect();

        let mut placed = Vec::with_capacity(pending.len());
        for (j, &(parent, id)) in pending.iter().enumerate() {
            let (parent_index, depth, edge) = match parent {
                Parent::Tree(ROOT) => (ROOT, 0, self.context.next()[id as usize]),
                Parent::Tree(p) => {
                    let n = self.node(p);
                    (p, n.depth + 1, model.logit(&n.features, id) - n.norm)
                }
                Parent::New(k) => {
                    let p: usize = placed[k];
                    (
                        p,
                        self.node(p).depth + 1,
                        logits[k * v + id as usize] - norms[k].0,
                    )
                }
            };
            let (norm, end) = norms[j];
            let node = Node {
                parent: parent_index,
                depth,
                kv: f.kv(j, d),
                features: f.features[j * d..][..d].to_vec(),
                norm,
                edge,
                end: end - norm,
                used: self.round,
            };
            let index = match self.free.pop() {
                Some(i) => {
                    self.nodes[i] = Some(node);
                    i
                }
                None => {
                    self.nodes.push(Some(node));
                    self.nodes.len() - 1
                }
            };
            self.children.insert((parent_index, id), index);
            placed.push(index);
        }
    }

    /// 父節點為 `parent` 的新字看得到的前文：父節點以上一路到樹根，由舊到新。
    fn past(&self, pending: &[(Parent, u16)], parent: Parent) -> Vec<Past> {
        let mut chain = Vec::new();
        let mut at = parent;
        loop {
            match at {
                Parent::Tree(ROOT) => break,
                Parent::Tree(mut p) => {
                    while p != ROOT {
                        chain.push(Past::Cached(p));
                        p = self.node(p).parent;
                    }
                    break;
                }
                Parent::New(k) => {
                    chain.push(Past::Row(k));
                    at = pending[k].0;
                }
            }
        }
        chain.reverse();
        chain
    }

    /// 回收上一次與這一次都沒用到的節點。用到的節點的祖先一定也用到了，所以樹不會斷。
    fn prune(&mut self) {
        let keep_from = self.round.saturating_sub(1);
        for (i, slot) in self.nodes.iter_mut().enumerate() {
            if slot.as_ref().is_some_and(|n| n.used < keep_from) {
                *slot = None;
                self.free.push(i);
            }
        }
        let nodes = &self.nodes;
        self.children.retain(|_, &mut i| nodes[i].is_some());
    }
}
