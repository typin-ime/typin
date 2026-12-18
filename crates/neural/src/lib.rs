//! 重排用的小型因果 transformer 推論（M2）。
//!
//! 設計約束見 `docs/adr/0004-hybrid-ngram-neural-offline.md` 與
//! `docs/adr/0005-hand-written-inference.md`：INT8、mmap 載入、跨按鍵保留 KV cache、
//! 每鍵 p99 < 3 ms。
