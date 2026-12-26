//! 資料管線（語料清洗、G2P、詞頻統計、模型匯出）。
//!
//! 授權規則見 `docs/adr/0002-separate-engine-and-data-licensing.md`：
//! 產出的資料檔放在獨立的資料 repo，不編譯進任何二進位檔。

pub mod arpa;
pub mod autogold;
pub mod context;
pub mod emoji;
pub mod g2p;
pub mod import_pack;
pub mod libchewing;
pub mod marks;
#[cfg(windows)]
pub mod msi;
pub mod official_pack;
pub mod opencc;
pub mod other_ime;
pub mod places;
pub mod recfile;
#[cfg(windows)]
pub mod release;
pub mod review;
