//! 快速片語的清單（mockup `set-3g`）。檔案是使用者可以手改的，格式見 [`ime_learn::QuickPhraseFile`]。

use ime_core::decoder::MAX_WORD_SYLLABLES;
use ime_core::{InvalidPhrase, MAX_PHRASE_CHARS, MAX_PHRASES_PER_KEYWORD, QuickPhrase};
use ime_learn::AddPhraseError;
use serde::Serialize;
use tauri::State;

use crate::{App, not_saved};

#[derive(Serialize)]
pub struct Phrase {
    keyword: String,
    content: String,
}

#[derive(Serialize)]
pub struct Removed {
    phrases: Vec<Phrase>,
    /// 原本在檔案的第幾行，按「復原」時放回去；本來就不在了是 `None`。
    line: Option<usize>,
}

#[tauri::command(async)]
pub fn quick_phrases(app: State<App>) -> Result<Vec<Phrase>, String> {
    list(&app)
}

#[tauri::command(async)]
pub fn add_quick_phrase(
    app: State<App>,
    keyword: &str,
    content: &str,
    line: Option<usize>,
) -> Result<Vec<Phrase>, String> {
    let phrase = QuickPhrase::new(keyword, content).map_err(invalid)?;
    let _turn = app.changing.lock().unwrap_or_else(|e| e.into_inner());
    let added = app.quick_phrases.add(&phrase, line);
    added.map_err(|e| match e {
        AddPhraseError::Exists => "已經有一樣的快速片語".into(),
        AddPhraseError::TooMany => format!(
            "「{}」已經有 {MAX_PHRASES_PER_KEYWORD} 個快速片語；先刪掉一個，再新增",
            phrase.keyword
        ),
        AddPhraseError::Io(e) => file_error(&e, not_saved),
    })?;
    list(&app)
}

#[tauri::command(async)]
pub fn remove_quick_phrase(
    app: State<App>,
    keyword: &str,
    content: &str,
) -> Result<Removed, String> {
    let phrase = QuickPhrase::new(keyword, content).map_err(invalid)?;
    let _turn = app.changing.lock().unwrap_or_else(|e| e.into_inner());
    let removed = app.quick_phrases.remove(&phrase);
    let line = removed.map_err(|e| file_error(&e, not_saved))?;
    Ok(Removed {
        phrases: list(&app)?,
        line,
    })
}

fn list(app: &App) -> Result<Vec<Phrase>, String> {
    let unreadable = |e: &dyn std::fmt::Display| format!("讀不到快速片語的檔案：{e}");
    let phrases = app.quick_phrases.load();
    let phrases = phrases.map_err(|e| file_error(&e, unreadable))?;
    Ok(phrases
        .iter()
        .map(|p| Phrase {
            keyword: p.keyword.clone(),
            content: p.content.clone(),
        })
        .collect())
}

fn file_error(e: &std::io::Error, other: fn(&dyn std::fmt::Display) -> String) -> String {
    if e.kind() == std::io::ErrorKind::InvalidData {
        "快速片語的檔案不是 UTF-8，讀不懂；用記事本打開，另存成 UTF-8 就能繼續用".into()
    } else {
        other(e)
    }
}

fn invalid(reason: InvalidPhrase) -> String {
    match reason {
        InvalidPhrase::Keyword => {
            format!("關鍵詞要 1 到 {MAX_WORD_SYLLABLES} 個字，中間不能有空格，也不能用 # 開頭")
        }
        InvalidPhrase::Empty => "還沒有寫內容".into(),
        InvalidPhrase::TooLong => format!("內容最多 {MAX_PHRASE_CHARS} 個字"),
    }
}
