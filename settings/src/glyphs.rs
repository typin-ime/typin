//! 字形偏好的清單（mockup `set-3g`）。檔案是使用者可以手改的，格式見 [`ime_core::GlyphTable`]；
//! 這裡只列常見的幾組，檔案裡其他的對照照樣有效。

use ime_core::GlyphPair;
use serde::Serialize;
use tauri::State;

use crate::{App, file_error, not_saved, unreadable};

const NAME: &str = "字形偏好";

#[derive(Serialize)]
pub struct Pair {
    glyphs: [char; 2],
    /// 例詞，`{}` 是這個字。
    examples: &'static str,
    /// 統一用哪個字；不統一是 `None`。
    preferred: Option<char>,
}

#[tauri::command(async)]
pub fn glyph_pairs(app: State<App>) -> Result<Vec<Pair>, String> {
    let table = app.glyphs.load().map_err(|e| unreadable(NAME, &e))?;
    let pairs = GlyphPair::ALL.iter().map(|pair| Pair {
        glyphs: pair.glyphs,
        examples: pair.examples,
        preferred: table.preferred(pair),
    });
    Ok(pairs.collect())
}

/// `glyphs` 這一組統一用 `preferred`；`None` 是不統一。
#[tauri::command(async)]
pub fn prefer_glyph(
    app: State<App>,
    glyphs: [char; 2],
    preferred: Option<char>,
) -> Result<(), String> {
    let pair = GlyphPair::ALL.iter().find(|pair| pair.glyphs == glyphs);
    let pair = pair.ok_or("沒有這一組字")?;
    let _turn = app.changing.lock().unwrap_or_else(|e| e.into_inner());
    let saved = app.glyphs.prefer(pair, preferred);
    saved.map_err(|e| file_error(NAME, &e, not_saved))
}
