//! 「關於」頁：版本、授權與出處。NOTICE 顯示資料檔旁的原文，不改寫。

use serde::{Deserialize, Serialize};
use tauri::State;

use crate::App;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct About {
    version: &'static str,
    /// 基礎詞庫的版本，來自它的 NOTICE 檔；讀不到時是 `None`。
    dict_version: Option<String>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Subject {
    Program,
    Model,
    Dict,
    Symbols,
    Emoji,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    file: &'static str,
    text: String,
}

#[tauri::command(async)]
pub fn about(app: State<App>) -> About {
    About {
        version: env!("CARGO_PKG_VERSION"),
        dict_version: read(&app, Subject::Dict)
            .ok()
            .and_then(|n| lexicon_version(&n.text)),
    }
}

#[tauri::command(async)]
pub fn notice(app: State<App>, subject: Subject) -> Result<Notice, String> {
    read(&app, subject)
}

fn read(app: &App, subject: Subject) -> Result<Notice, String> {
    let file = match subject {
        Subject::Program => {
            return Ok(Notice {
                file: "LICENSE-MIT、LICENSE-APACHE",
                text: concat!(
                    include_str!("../../LICENSE-MIT"),
                    "\n\n",
                    include_str!("../../LICENSE-APACHE")
                )
                .into(),
            });
        }
        Subject::Model => "reranker.bin.NOTICE.txt",
        Subject::Dict => "base.dict.NOTICE.txt",
        Subject::Symbols => "symbols.NOTICE.txt",
        Subject::Emoji => "emoji.NOTICE.txt",
    };
    let path = app.files.current().path(file);
    let text =
        std::fs::read_to_string(&path).map_err(|e| format!("讀不到 {}：{e}", path.display()))?;
    Ok(Notice { file, text })
}

/// `build-dict` 寫在 NOTICE 裡的 `詞庫版本 / Lexicon version: 2026.11.16`。
fn lexicon_version(notice: &str) -> Option<String> {
    let (_, rest) = notice.split_once("Lexicon version:")?;
    let version = rest.lines().next()?.trim();
    (!version.is_empty()).then(|| version.to_owned())
}
