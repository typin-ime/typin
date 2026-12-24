//! 模型檔載入與前向計算。

use std::collections::HashMap;
use std::io;
use std::path::Path;

use crate::math::{dot, gelu, layer_norm, linear, log_softmax, log_sum_exp, softmax};
use crate::quant::QMatrix;
use crate::{BOS, SPECIALS, UNK};

const MAGIC: &[u8; 4] = b"BCLM";
const VERSION: u32 = 1;

/// 線性層的權重（output × input），f32 或量化後的 int8。
enum Weight {
    F32 { w: Vec<f32>, input: usize },
    I8(QMatrix),
}

impl Weight {
    fn apply(&self, x: &[f32], b: &[f32], y: &mut [f32]) {
        match self {
            Weight::F32 { w, input } => linear(x, w, b, *input, y),
            Weight::I8(q) => q.linear(x, b, y),
        }
    }

    /// 只算一列 x 對第 `o` 個輸出（不含 bias），和 [`Weight::apply`] 同樣的精度。
    fn dot(&self, x: &[f32], o: usize) -> f32 {
        match self {
            Weight::F32 { w, input } => dot(x, &w[o * input..][..*input]),
            Weight::I8(q) => q.dot(x, o),
        }
    }

    fn quantize(&mut self) {
        if let Weight::F32 { w, input } = self {
            *self = Weight::I8(QMatrix::quantize(w, *input));
        }
    }

    fn bytes(&self) -> usize {
        match self {
            Weight::F32 { w, .. } => w.len() * 4,
            Weight::I8(q) => q.bytes(),
        }
    }
}

struct Block {
    ln1_w: Vec<f32>,
    ln1_b: Vec<f32>,
    qkv_w: Weight,
    qkv_b: Vec<f32>,
    proj_w: Weight,
    proj_b: Vec<f32>,
    ln2_w: Vec<f32>,
    ln2_b: Vec<f32>,
    up_w: Weight,
    up_b: Vec<f32>,
    down_w: Weight,
    down_b: Vec<f32>,
}

/// 載入後的模型。唯讀，可以在執行緒之間共用。
pub struct Model {
    dim: usize,
    heads: usize,
    ff: usize,
    max_len: usize,
    chars: HashMap<char, u16>,
    end_ids: Vec<u16>,
    /// 字向量（vocab × dim），查表用，一直是 f32。
    tok: Vec<f32>,
    /// 輸出層：和字向量共用權重，量化時另存一份 int8。
    output: Weight,
    pos: Vec<f32>,
    blocks: Vec<Block>,
    ln_w: Vec<f32>,
    ln_b: Vec<f32>,
}

/// 周邊文字算過一次的結果：每層的 key／value，以及最後一個位置預測下一個字的對數機率。
///
/// key／value 依 head 切開排好，attention 才能整批用矩陣乘法算。位置數補零到 [`PAD_TO`] 的倍數
/// （`stride`），讓 value 那次乘法也走得到手寫 kernel。
pub struct Context {
    len: usize,
    stride: usize,
    /// 每層 heads × stride × head。
    keys: Vec<Vec<f32>>,
    /// 每層 heads × head × stride（轉置，每列是同一個維度在各位置的值）。
    values: Vec<Vec<f32>>,
    next: Vec<f32>,
}

/// f32 手寫 kernel 要求的輸入寬度倍數。
const PAD_TO: usize = 8;

impl Context {
    /// 什麼都還沒有的周邊文字，用來算真正的周邊文字。
    fn empty(layers: usize) -> Context {
        Context {
            len: 0,
            stride: 0,
            keys: vec![Vec::new(); layers],
            values: vec![Vec::new(); layers],
            next: Vec::new(),
        }
    }

    /// `keys`、`values` 是每層 len × dim。
    fn new(
        keys: &[Vec<f32>],
        values: &[Vec<f32>],
        next: Vec<f32>,
        dim: usize,
        heads: usize,
    ) -> Context {
        let head = dim / heads;
        let len = keys[0].len() / dim;
        let stride = len.next_multiple_of(PAD_TO);
        // 第 hd 個 head、位置 j、head 內第 i 維，放到 at(hd, j, i)。
        let split = |m: &Vec<f32>, at: &dyn Fn(usize, usize, usize) -> usize| {
            let mut out = vec![0.0; stride * dim];
            for (j, row) in m.chunks_exact(dim).enumerate() {
                for (k, &v) in row.iter().enumerate() {
                    out[at(k / head, j, k % head)] = v;
                }
            }
            out
        };
        Context {
            len,
            stride,
            keys: keys
                .iter()
                .map(|m| split(m, &|hd, j, i| (hd * stride + j) * head + i))
                .collect(),
            values: values
                .iter()
                .map(|m| split(m, &|hd, j, i| (hd * head + i) * stride + j))
                .collect(),
            next,
        }
    }

    /// 佔了幾個位置（含 BOS）。
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// 最後一個位置預測下一個字的對數機率（vocab 個）。
    pub(crate) fn next(&self) -> &[f32] {
        &self.next
    }
}

/// 一個 token 每層的 key／value（layers × dim），字首快取的節點用。
pub(crate) struct Kv {
    pub keys: Vec<f32>,
    pub values: Vec<f32>,
}

/// 這個 token 看得到的一個前文位置（周邊文字之外）。
#[derive(Clone, Copy)]
pub(crate) enum Past {
    /// 快取裡已經算好的 token。
    Cached(usize),
    /// 同一批裡的另一列。
    Row(usize),
}

/// 一批裡要算的一個 token。
pub(crate) struct Row {
    pub id: u16,
    /// 周邊文字之後看得到的 token，由舊到新，不含自己；位置是周邊文字長度加上它的長度。
    pub past: Vec<Past>,
}

/// 一批 token 經過模型後的結果。
pub(crate) struct Forward {
    /// 最後一層 LayerNorm 之後的向量，tokens × dim。
    pub features: Vec<f32>,
    /// 每層的 key／value，tokens × dim。
    pub keys: Vec<Vec<f32>>,
    pub values: Vec<Vec<f32>>,
}

impl Forward {
    /// 第 `row` 列每層的 key／value。
    pub fn kv(&self, row: usize, dim: usize) -> Kv {
        let take = |m: &Vec<Vec<f32>>| {
            m.iter()
                .flat_map(|l| &l[row * dim..][..dim])
                .copied()
                .collect()
        };
        Kv {
            keys: take(&self.keys),
            values: take(&self.values),
        }
    }
}

/// 一個個接續的 token：第 k 列看得到前 k 列。
fn chain(ids: &[u16], first_row: usize) -> impl Iterator<Item = Row> + '_ {
    ids.iter().enumerate().map(move |(k, &id)| Row {
        id,
        past: (first_row..first_row + k).map(Past::Row).collect(),
    })
}

struct Reader<'a> {
    bytes: &'a [u8],
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> io::Result<&[u8]> {
        if self.bytes.len() < n {
            return Err(invalid("模型檔太短"));
        }
        let (head, rest) = self.bytes.split_at(n);
        self.bytes = rest;
        Ok(head)
    }

    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn weight(&mut self, output: usize, input: usize) -> io::Result<Weight> {
        Ok(Weight::F32 {
            w: self.f32s(output * input)?,
            input,
        })
    }

    fn f32s(&mut self, n: usize) -> io::Result<Vec<f32>> {
        let raw = self.take(n * 4)?;
        Ok(raw
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
            .collect())
    }
}

fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

impl Model {
    pub fn load(path: impl AsRef<Path>) -> io::Result<Model> {
        Model::from_bytes(&std::fs::read(path)?)
    }

    pub fn from_bytes(bytes: &[u8]) -> io::Result<Model> {
        let mut r = Reader { bytes };
        if r.take(4)? != MAGIC {
            return Err(invalid("不是重排模型檔"));
        }
        if r.u32()? != VERSION {
            return Err(invalid("模型檔版本不符"));
        }
        let [vocab, dim, layers, heads, ff, max_len] = [(); 6].map(|_| r.u32().map(|v| v as usize));
        let (vocab, dim, layers, heads, ff, max_len) =
            (vocab?, dim?, layers?, heads?, ff?, max_len?);
        if heads == 0 || dim % heads != 0 || vocab > u16::MAX as usize {
            return Err(invalid("模型結構不合理"));
        }
        let count = r.u32()? as usize;
        if count + SPECIALS as usize != vocab {
            return Err(invalid("字表大小和模型不符"));
        }
        let mut chars = HashMap::with_capacity(count);
        for i in 0..count {
            let c = char::from_u32(r.u32()?).ok_or_else(|| invalid("字表有無效的字"))?;
            chars.insert(c, i as u16 + SPECIALS);
        }
        let ends = r.u32()? as usize;
        let end_ids = (0..ends)
            .map(|_| r.u32().map(|v| v as u16))
            .collect::<io::Result<Vec<_>>>()?;
        let tok = r.f32s(vocab * dim)?;
        let pos = r.f32s(max_len * dim)?;
        let mut blocks = Vec::with_capacity(layers);
        for _ in 0..layers {
            blocks.push(Block {
                ln1_w: r.f32s(dim)?,
                ln1_b: r.f32s(dim)?,
                qkv_w: r.weight(3 * dim, dim)?,
                qkv_b: r.f32s(3 * dim)?,
                proj_w: r.weight(dim, dim)?,
                proj_b: r.f32s(dim)?,
                ln2_w: r.f32s(dim)?,
                ln2_b: r.f32s(dim)?,
                up_w: r.weight(ff, dim)?,
                up_b: r.f32s(ff)?,
                down_w: r.weight(dim, ff)?,
                down_b: r.f32s(dim)?,
            });
        }
        let ln_w = r.f32s(dim)?;
        let ln_b = r.f32s(dim)?;
        if !r.bytes.is_empty() {
            return Err(invalid("模型檔結尾有多餘的資料"));
        }
        Ok(Model {
            dim,
            heads,
            ff,
            max_len,
            chars,
            end_ids,
            output: Weight::F32 {
                w: tok.clone(),
                input: dim,
            },
            tok,
            pos,
            blocks,
            ln_w,
            ln_b,
        })
    }

    /// 線性層與輸出層改用 int8 權重（ADR 0005）。字向量查表、LayerNorm 與 attention 仍是 f32。
    pub fn quantize(&mut self) {
        for b in &mut self.blocks {
            for w in [&mut b.qkv_w, &mut b.proj_w, &mut b.up_w, &mut b.down_w] {
                w.quantize();
            }
        }
        self.output.quantize();
    }

    /// 權重佔多少位元組（含查表用的字向量與位置向量）。
    pub fn weight_bytes(&self) -> usize {
        let small = |v: &[f32]| v.len() * 4;
        let blocks: usize = self
            .blocks
            .iter()
            .map(|b| {
                [&b.qkv_w, &b.proj_w, &b.up_w, &b.down_w]
                    .iter()
                    .map(|w| w.bytes())
                    .sum::<usize>()
                    + [
                        &b.ln1_w, &b.ln1_b, &b.qkv_b, &b.proj_b, &b.ln2_w, &b.ln2_b, &b.up_b,
                        &b.down_b,
                    ]
                    .iter()
                    .map(|v| small(v))
                    .sum::<usize>()
            })
            .sum();
        blocks
            + small(&self.tok)
            + small(&self.pos)
            + self.output.bytes()
            + small(&self.ln_w)
            + small(&self.ln_b)
    }

    /// 最多能放幾個位置（含 BOS、周邊文字與候選句）。
    pub fn max_len(&self) -> usize {
        self.max_len
    }

    pub fn encode(&self, text: &str) -> Vec<u16> {
        text.chars()
            .map(|c| self.chars.get(&c).copied().unwrap_or(UNK))
            .collect()
    }

    /// 算周邊文字。超過 `max_len - reserve` 個位置時從左邊截掉，留 `reserve` 個位置給候選句。
    pub fn context(&self, surrounding: &str, reserve: usize) -> Context {
        let ids = self.encode(surrounding);
        let room = self.max_len.saturating_sub(reserve + 1);
        let mut tokens = vec![BOS];
        tokens.extend_from_slice(&ids[ids.len().saturating_sub(room)..]);
        let empty = Context::empty(self.blocks.len());
        let rows: Vec<Row> = chain(&tokens, 0).collect();
        let f = self.forward(&empty, &rows, &|_| unreachable!());
        let last = &f.features[(tokens.len() - 1) * self.dim..tokens.len() * self.dim];
        let mut next = self.log_probs(last);
        next.truncate(self.vocab());
        Context::new(&f.keys, &f.values, next, self.dim, self.heads)
    }

    /// 每個候選句的 log P(候選句＋句尾標點 | 周邊文字)。放不下的候選句是 `None`。
    pub fn score(&self, context: &Context, candidates: &[&str]) -> Vec<Option<f32>> {
        let encoded: Vec<Vec<u16>> = candidates.iter().map(|c| self.encode(c)).collect();
        let fits: Vec<&[u16]> = encoded
            .iter()
            .filter(|c| !c.is_empty() && context.len + c.len() <= self.max_len)
            .map(Vec::as_slice)
            .collect();
        let mut rows = Vec::new();
        for c in &fits {
            let start = rows.len();
            rows.extend(chain(c, start));
        }
        let f = self.forward(context, &rows, &|_| unreachable!());
        let logp = self.log_probs(&f.features);
        let v = self.vocab();
        let mut scores = fits.iter().scan(0, |row, c| {
            let rows = *row..*row + c.len();
            *row += c.len();
            Some(self.score_one(context, c, &logp[rows.start * v..rows.end * v]))
        });
        encoded
            .iter()
            .map(|c| {
                (!c.is_empty() && context.len + c.len() <= self.max_len)
                    .then(|| scores.next().unwrap())
            })
            .collect()
    }

    /// 第一個字由周邊文字最後的位置預測，之後每個字由前一個字的位置預測，句尾標點由最後一個字預測。
    fn score_one(&self, context: &Context, ids: &[u16], logp: &[f32]) -> f32 {
        let mut total = context.next[ids[0] as usize];
        for (k, logp) in logp.chunks_exact(self.vocab()).enumerate() {
            total += match ids.get(k + 1) {
                Some(&next) => logp[next as usize],
                None => self.end_logp(logp),
            };
        }
        total
    }

    pub(crate) fn vocab(&self) -> usize {
        self.tok.len() / self.dim
    }

    pub(crate) fn dim(&self) -> usize {
        self.dim
    }

    /// 每列向量的下一字對數機率（rows × vocab）。輸出層和字向量共用權重。
    pub(crate) fn log_probs(&self, features: &[f32]) -> Vec<f32> {
        let mut out = self.logits(features);
        out.chunks_exact_mut(self.vocab()).for_each(log_softmax);
        out
    }

    /// 每列向量的下一字 logits（rows × vocab），還沒正規化。
    pub(crate) fn logits(&self, features: &[f32]) -> Vec<f32> {
        let v = self.vocab();
        let mut out = vec![0.0; features.len() / self.dim * v];
        self.output.apply(features, &vec![0.0; v], &mut out);
        out
    }

    /// 一列向量對單一個字的 logit，和 [`Model::logits`] 同樣的精度。
    pub(crate) fn logit(&self, features: &[f32], id: u16) -> f32 {
        self.output.dot(features, id as usize)
    }

    /// 句尾標點的 log-sum-exp。
    fn end_logp(&self, logits: &[f32]) -> f32 {
        let end: Vec<f32> = self.end_ids.iter().map(|&e| logits[e as usize]).collect();
        log_sum_exp(&end)
    }

    /// 一列 logits 的 log-sum-exp，以及句尾標點的 log-sum-exp。
    pub(crate) fn normalizers(&self, logits: &[f32]) -> (f32, f32) {
        let all = log_sum_exp(logits);
        let end = self.end_logp(logits);
        (all, end)
    }

    /// 算一批 token。每個 token 看得到整段周邊文字，加上 `past` 列出的 token 與自己；
    /// `Past::Cached(i)` 由 `cached(i)` 取得每層的 key／value。
    pub(crate) fn forward<'a>(
        &self,
        context: &Context,
        rows: &[Row],
        cached: &dyn Fn(usize) -> &'a Kv,
    ) -> Forward {
        let d = self.dim;
        let n = rows.len();
        let mut x = Vec::with_capacity(n * d);
        for row in rows {
            let p = context.len + row.past.len();
            let (t, e) = (
                &self.tok[row.id as usize * d..][..d],
                &self.pos[p * d..][..d],
            );
            x.extend(t.iter().zip(e).map(|(a, b)| a + b));
        }

        let head = d / self.heads;
        let scale = 1.0 / (head as f32).sqrt();
        let mut keys = Vec::with_capacity(self.blocks.len());
        let mut values = Vec::with_capacity(self.blocks.len());
        let mut h = vec![0.0; n * d];
        let mut qkv = vec![0.0; n * 3 * d];
        let mut attn = vec![0.0; n * d];
        let mut out = vec![0.0; n * d];
        let mut up = vec![0.0; n * self.ff];
        let stride = context.stride;
        let mut queries = vec![0.0; n * head];
        let mut weights = vec![0.0; n * stride];
        let mut mixed = vec![0.0; n * head];
        let mut past_weights = Vec::new();
        for (layer, b) in self.blocks.iter().enumerate() {
            h.copy_from_slice(&x);
            layer_norm(&mut h, &b.ln1_w, &b.ln1_b);
            b.qkv_w.apply(&h, &b.qkv_b, &mut qkv);
            let mut k_new = vec![0.0; n * d];
            let mut v_new = vec![0.0; n * d];
            for t in 0..n {
                k_new[t * d..][..d].copy_from_slice(&qkv[t * 3 * d + d..][..d]);
                v_new[t * d..][..d].copy_from_slice(&qkv[t * 3 * d + 2 * d..][..d]);
            }
            // 周邊文字之外看得到的 token：past 與自己。每個都是這一層 dim 長的 key 與 value。
            let seen: Vec<Vec<(&[f32], &[f32])>> = rows
                .iter()
                .enumerate()
                .map(|(t, row)| {
                    row.past
                        .iter()
                        .chain([&Past::Row(t)])
                        .map(|p| match *p {
                            Past::Row(r) => (&k_new[r * d..][..d], &v_new[r * d..][..d]),
                            Past::Cached(i) => {
                                let kv = cached(i);
                                (&kv.keys[layer * d..][..d], &kv.values[layer * d..][..d])
                            }
                        })
                        .collect()
                })
                .collect();
            for hd in 0..self.heads {
                let span = hd * head..(hd + 1) * head;
                for (q, row) in queries.chunks_exact_mut(head).zip(qkv.chunks_exact(3 * d)) {
                    q.copy_from_slice(&row[span.clone()]);
                }
                // 所有 token 對整段周邊文字的分數一次算完；其他看得到的 token 很少，逐個算。
                if stride > 0 {
                    let keys = &context.keys[layer][hd * stride * head..][..stride * head];
                    linear(&queries, keys, &vec![0.0; stride], head, &mut weights);
                }
                for (t, seen) in seen.iter().enumerate() {
                    let q = &queries[t * head..][..head];
                    let (real, padding) = weights[t * stride..][..stride].split_at_mut(context.len);
                    padding.fill(0.0);
                    real.iter_mut().for_each(|w| *w *= scale);
                    past_weights.clear();
                    past_weights.extend(seen.iter().map(|(k, _)| dot(q, &k[span.clone()]) * scale));
                    softmax(real, &mut past_weights);
                    let o = &mut attn[t * d..][span.clone()];
                    o.fill(0.0);
                    for (w, (_, v)) in past_weights.iter().zip(seen) {
                        for (a, b) in o.iter_mut().zip(&v[span.clone()]) {
                            *a += w * b;
                        }
                    }
                }
                if stride > 0 {
                    let values = &context.values[layer][hd * head * stride..][..head * stride];
                    linear(&weights, values, &vec![0.0; head], stride, &mut mixed);
                    for (o, m) in attn.chunks_exact_mut(d).zip(mixed.chunks_exact(head)) {
                        o[span.clone()].iter_mut().zip(m).for_each(|(a, b)| *a += b);
                    }
                }
            }
            b.proj_w.apply(&attn, &b.proj_b, &mut out);
            x.iter_mut().zip(&out).for_each(|(a, b)| *a += b);

            h.copy_from_slice(&x);
            layer_norm(&mut h, &b.ln2_w, &b.ln2_b);
            b.up_w.apply(&h, &b.up_b, &mut up);
            gelu(&mut up);
            b.down_w.apply(&up, &b.down_b, &mut out);
            x.iter_mut().zip(&out).for_each(|(a, b)| *a += b);

            keys.push(k_new);
            values.push(v_new);
        }
        layer_norm(&mut x, &self.ln_w, &self.ln_b);
        Forward {
            features: x,
            keys,
            values,
        }
    }
}
