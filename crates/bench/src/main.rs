//! 評測基準 CLI（ADR 0008）。
//!
//! 目前只有 `keys` 子命令，用來檢查大千按鍵如何被組成音節；
//! 黃金集評測會在之後加上。

use ime_core::{KeyResult, SyllableEditor};
use std::process::ExitCode;

const USAGE: &str = "usage: ime-bench keys <大千按鍵序列>";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [cmd, keys] if cmd == "keys" => {
            println!("{}", keys_to_syllables(keys).join(" "));
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::FAILURE
        }
    }
}

fn keys_to_syllables(keys: &str) -> Vec<String> {
    let mut editor = SyllableEditor::new();
    keys.chars()
        .filter_map(|k| match editor.key(k) {
            KeyResult::Completed(s) => Some(s.to_string()),
            _ => None,
        })
        .collect()
}
