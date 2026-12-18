//! Windows TSF 薄殼（ADR 0003）與 Rust 原生候選窗（ADR 0011）。
//!
//! 實作時改為 `crate-type = ["cdylib"]`，並以 `windows` crate 實作 COM 與 TSF 介面。
