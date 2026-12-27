//! 「關於」頁：版本、授權與出處。NOTICE 顯示資料檔旁的原文，不改寫。

use ime_protocol::{ModelState, client::model_state};
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::App;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct About {
    version: &'static str,
    /// 基礎詞庫的版本，來自它的 NOTICE 檔；讀不到時是 `None`。
    dict_version: Option<String>,
    /// 選字模型的版本，也來自它的 NOTICE 檔。
    model_version: Option<String>,
}

#[derive(Serialize)]
pub struct Model {
    version: Option<String>,
    state: &'static str,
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
        model_version: model_version(&app),
    }
}

/// 選字模型的版本，以及正在跑的引擎有沒有用它。
#[tauri::command(async)]
pub fn model(app: State<App>) -> Model {
    let state = match model_state(&app.pipe) {
        Ok(ModelState::Loading) => "loading",
        Ok(ModelState::Ready) => "ready",
        Ok(ModelState::Missing) => "missing",
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "asleep",
        // 更新之後還沒重開的舊引擎不認得這個問題。
        Err(_) => "unknown",
    };
    Model {
        version: model_version(&app),
        state,
    }
}

/// 請引擎再載入一次模型；載入在背景進行，用 [`model`] 看結果。
#[tauri::command(async)]
pub fn reload_model(app: State<App>) -> Result<(), String> {
    ime_protocol::client::reload(&app.pipe).map_err(|_| "輸入法沒有回應，請稍後再試".into())
}

fn model_version(app: &App) -> Option<String> {
    read(app, Subject::Model)
        .ok()
        .and_then(|n| reranker_version(&n.text))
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

/// 模型的 NOTICE 裡寫的 `Neural reranker v1.0.0 for Typin`。
fn reranker_version(notice: &str) -> Option<String> {
    let (_, rest) = notice.split_once("Neural reranker v")?;
    let version = rest.split_whitespace().next()?;
    version
        .starts_with(|c: char| c.is_ascii_digit())
        .then(|| version.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_model_version_comes_from_the_notice_that_is_released() {
        let notice = include_str!("../../data/reranker.bin.NOTICE.txt");
        assert_eq!(reranker_version(notice).as_deref(), Some("1.0.0"));
        assert_eq!(reranker_version("Neural reranker for Typin"), None);
    }
}
