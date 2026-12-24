//! 重排用的字級因果 transformer 推論。
//!
//! 模型檔由 `scripts/train-reranker/export.py` 匯出；結構和 `common.py` 的 `CharLM` 相同：
//! pre-LN、學習式位置向量、輸出層和字向量共用權重。
//!
//! 打分是 log P(候選句＋句尾標點 | BOS＋周邊文字)，自然對數，和 `score.py` 一致。
//! 周邊文字只算一次，存成 [`Context`]（每層的 key／value 與最後一個位置的下一字分布），
//! 之後每批候選句只算候選句自己的字，輸出層也只算打分需要的位置。
//!
//! 打字時用 [`PrefixCache`]：候選句的字首跨按鍵保留，每次只算新的字。
//!
//! 載入後是 f32，[`Model::quantize`] 改成 int8（ADR 0005）；矩陣乘法依 CPU 走手寫的 AVX2 或 AVX-VNNI kernel。
//!
//! 組字狀態機用的重排器見 [`Ranker`]。

mod cache;
mod math;
mod model;
mod quant;
mod rerank;
mod thread;

pub use cache::{PrefixCache, Scored};
pub use model::{Context, Model};
pub use rerank::{BlockingReranker, Candidate, MAX_NEW_CHARS, N_BEST, Ranker};
pub use thread::prefer_speed;

/// 字編號：0 補齊、1 句首、2 字表沒有的字；其餘從 3 開始依字表順序。
pub const PAD: u16 = 0;
pub const BOS: u16 = 1;
pub const UNK: u16 = 2;
pub const SPECIALS: u16 = 3;
