//! 評測基準（ADR 0008）的共用部分：讀評測句、計算指標、比較兩次結果。
//!
//! 不同引擎組態都用這裡的程式碼算分，數字因此能並排比較。

pub mod config;
pub mod month;
pub mod oracle;
pub mod paired;
pub mod rerank;
pub mod rerank_latency;
pub mod run;

/// 預設的評測句位置：人工校對的黃金集放在 repo 裡，自動標註集由 ime-tools 產生在 data/。
pub const DEFAULT_GOLD: [&str; 2] = ["gold", "data/gold"];

/// 上下文評測集的位置。和上面分開放，才不會混進黃金集與自動標註集的分數。
pub const CONTEXT_GOLD: [&str; 2] = ["gold/context", "data/context"];

/// 讀取 `ime-bench run --out` 寫出的結果檔，並檢查格式版本。
pub fn read_result(path: &str) -> Result<run::RunResult, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let result: run::RunResult = serde_json::from_str(&text).map_err(|e| format!("{path}: {e}"))?;
    if result.schema != run::SCHEMA {
        return Err(format!("{path}: unsupported schema {}", result.schema));
    }
    Ok(result)
}

/// 把結果寫成 JSON，必要時建立資料夾。
pub fn write_result(
    path: &str,
    result: &impl serde::Serialize,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(dir) = std::path::Path::new(path).parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, serde_json::to_string_pretty(result)?)?;
    Ok(())
}

/// 讀取 JSONL：一行一筆，略過空行。
pub fn read_jsonl<T: serde::de::DeserializeOwned>(path: &str) -> Result<Vec<T>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    text.lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(i, line)| {
            serde_json::from_str(line).map_err(|e| format!("{path} 第 {} 行: {e}", i + 1))
        })
        .collect()
}

/// 寫出 JSONL，必要時建立資料夾。
pub fn write_jsonl(
    path: &str,
    rows: &[impl serde::Serialize],
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(dir) = std::path::Path::new(path).parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut out = String::new();
    for row in rows {
        out.push_str(&serde_json::to_string(row)?);
        out.push('\n');
    }
    std::fs::write(path, out)?;
    Ok(())
}
