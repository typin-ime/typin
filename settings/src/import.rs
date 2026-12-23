//! 個人匯入：選檔案 → 預覽與確認注音 → 存成主題詞庫；以及重新確認現有主題詞庫的注音。
//!
//! 確認之前的內容只在記憶體裡，取消就什麼都沒發生。

use std::path::PathBuf;

use ime_core::Syllable;
use ime_tools::g2p::{Doubt, Reason};
use ime_tools::import_pack::{self, Correction, Import, Pending};
use serde::Serialize;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use crate::packs::{self, Changed};
use crate::{App, not_saved};

pub enum Draft {
    New {
        path: PathBuf,
        text: String,
        import: Box<Import>,
    },
    Review {
        id: String,
        pending: Vec<Pending>,
    },
}

/// 給畫面的預覽。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    /// 檔名，或重新確認的主題詞庫名稱。
    title: String,
    words: usize,
    /// 表格檔第一列的每一格；只有一欄時是空的。
    columns: Vec<String>,
    column: usize,
    /// 第一列是不是欄名。
    header: bool,
    pending: Vec<PendingWord>,
    /// 有字查不到讀音的詞，以及那些字。
    unreadable: Vec<(String, String)>,
    skipped: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PendingWord {
    text: String,
    syllables: Vec<String>,
    doubts: Vec<DoubtfulChar>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DoubtfulChar {
    index: usize,
    rare: bool,
    readings: Vec<String>,
}

fn strings(syllables: &[Syllable]) -> Vec<String> {
    syllables.iter().map(Syllable::to_string).collect()
}

impl From<&Pending> for PendingWord {
    fn from(p: &Pending) -> Self {
        let doubt = |d: &Doubt| DoubtfulChar {
            index: d.index,
            rare: d.reason == Reason::Rare,
            readings: strings(&d.readings),
        };
        Self {
            text: p.text.clone(),
            syllables: strings(&p.syllables),
            doubts: p.doubts.iter().map(doubt).collect(),
        }
    }
}

/// 沒有確認成功：`index` 是哪一個詞的注音要改，和詞無關的錯誤是 `None`。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmError {
    message: String,
    index: Option<usize>,
}

impl From<String> for ConfirmError {
    fn from(message: String) -> Self {
        Self {
            message,
            index: None,
        }
    }
}

/// 選一個檔案並標好注音；使用者取消選檔時是 `None`。
#[tauri::command(async)]
pub fn choose_import(handle: AppHandle, app: State<App>) -> Result<Option<Preview>, String> {
    let picked = handle
        .dialog()
        .file()
        .set_title("選擇要匯入的詞清單")
        .add_filter("文字檔與 CSV", &["txt", "csv", "tsv"])
        .add_filter("所有檔案", &["*"])
        .blocking_pick_file();
    let Some(picked) = picked else {
        return Ok(None);
    };
    let path = picked.into_path().map_err(|e| e.to_string())?;
    let bytes = std::fs::read(&path).map_err(|e| format!("讀不到 {}：{e}", path.display()))?;
    let text = import_pack::decode(&bytes)?;
    let column = import_pack::delimiter(&path).map_or(0, |d| import_pack::likely_column(&text, d));
    // 多欄的表格幾乎都有欄名；沒有時使用者可以在預覽裡改。
    read(&app, path, text, column, true).map(Some)
}

/// 表格檔改匯入第 `column` 欄；`header` 是第一列是不是欄名。
#[tauri::command(async)]
pub fn choose_column(app: State<App>, column: usize, header: bool) -> Result<Preview, String> {
    let draft = app.draft.lock().expect("draft lock").take();
    let Some(Draft::New { path, text, .. }) = draft else {
        return Err("這次匯入已經結束，請重新選擇檔案".into());
    };
    read(&app, path, text, column, header)
}

fn read(
    app: &App,
    path: PathBuf,
    text: String,
    column: usize,
    header: bool,
) -> Result<Preview, String> {
    let delimiter = import_pack::delimiter(&path);
    let mut columns = delimiter.map_or(Vec::new(), |d| import_pack::first_row(&text, d));
    if columns.len() < 2 {
        columns.clear();
    }
    let source = match delimiter {
        // 只有一欄時畫面上沒得選，照常見的標題判斷。
        Some(d) if columns.is_empty() => import_pack::read_csv(&text, d, None)?,
        Some(d) => import_pack::read_csv_column(&text, d, column, header),
        None => import_pack::read_text(&text),
    };
    let import = Box::new(import_pack::import(app.g2p()?, &source));
    if import.words == 0 && columns.is_empty() {
        return Err("這個檔案裡沒有可以匯入的詞；一個詞要有 2 到 10 個漢字".into());
    }
    let preview = Preview {
        title: file_name(&path),
        words: import.words,
        columns,
        column,
        header,
        pending: import.pending.iter().map(PendingWord::from).collect(),
        unreadable: import.unreadable.clone(),
        skipped: import.skipped.clone(),
    };
    *app.draft.lock().expect("draft lock") = Some(Draft::New { path, text, import });
    Ok(preview)
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// 重新確認現有主題詞庫的注音；沒有需要確認的詞時是 `None`。
#[tauri::command(async)]
pub fn review_pack(app: State<App>, id: String) -> Result<Option<Preview>, String> {
    let entry = packs::find(&app.store, &id)?;
    let pack = entry.pack?;
    let pending = import_pack::review(app.g2p()?, &pack.data);
    if pending.is_empty() {
        return Ok(None);
    }
    let preview = Preview {
        title: match pack.meta.name.as_str() {
            "" => id.clone(),
            name => name.to_owned(),
        },
        words: pack.data.added().values().map(Vec::len).sum(),
        columns: Vec::new(),
        column: 0,
        header: false,
        pending: pending.iter().map(PendingWord::from).collect(),
        unreadable: Vec::new(),
        skipped: Vec::new(),
    };
    *app.draft.lock().expect("draft lock") = Some(Draft::Review { id, pending });
    Ok(Some(preview))
}

/// 使用者確認了每個待確認的詞怎麼念（依預覽的順序），存檔並開始使用。
#[tauri::command(async)]
pub fn confirm_readings(app: State<App>, readings: Vec<String>) -> Result<Changed, ConfirmError> {
    let _changing = app.changing.lock().expect("changing lock");
    let mut slot = app.draft.lock().expect("draft lock");
    let draft = slot
        .as_mut()
        .ok_or_else(|| "這次匯入已經結束，請重新選擇檔案".to_owned())?;
    let pending = match draft {
        Draft::New { import, .. } => &import.pending,
        Draft::Review { pending, .. } => pending,
    };
    let readings = parse_readings(pending, &readings)?;
    match draft {
        Draft::New { path, import, .. } => {
            for (i, syllables) in readings.into_iter().enumerate() {
                import.set_reading(i, syllables);
            }
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            let name = match stem.trim() {
                stem if import_pack::pack_id(stem).is_empty() => "匯入的詞",
                stem => stem,
            };
            let name = import_pack::unused_name(&app.store, name);
            let meta = import_pack::personal_meta(&name, path);
            import_pack::save(&app.store, meta, import.data.clone(), "")
                .map_err(|e| not_saved(&e))?;
        }
        Draft::Review { id, pending } => {
            let corrections: Vec<Correction> = std::iter::zip(pending.iter(), readings)
                .map(|(p, to)| Correction {
                    text: p.text.clone(),
                    from: p.syllables.clone(),
                    to,
                })
                .collect();
            let path = app.store.path(&packs::find(&app.store, id)?.id);
            let file = std::fs::read_to_string(&path).map_err(|e| not_saved(&e))?;
            let file = import_pack::apply_corrections(&file, &corrections);
            app.store.write(id, &file).map_err(|e| not_saved(&e))?;
        }
    }
    *slot = None;
    drop(slot);
    Ok(packs::changed(&app))
}

fn parse_readings(
    pending: &[Pending],
    readings: &[String],
) -> Result<Vec<Vec<Syllable>>, ConfirmError> {
    if pending.len() != readings.len() {
        return Err("這次匯入已經改變，請重新選擇檔案".to_owned().into());
    }
    let parse = |(index, (word, reading)): (usize, (&Pending, &String))| {
        let count = word.text.chars().count();
        let syllables: Result<Vec<Syllable>, _> =
            reading.split_whitespace().map(str::parse).collect();
        match syllables {
            Ok(s) if s.len() == count => Ok(s),
            Ok(s) => Err(ConfirmError {
                message: format!("要 {count} 個音，現在有 {} 個；音和音之間空一格", s.len()),
                index: Some(index),
            }),
            Err(_) => Err(ConfirmError {
                message: "有不是注音的字；例如 ㄊㄧˋ ㄑㄧㄝ".into(),
                index: Some(index),
            }),
        }
    };
    std::iter::zip(pending, readings)
        .enumerate()
        .map(parse)
        .collect()
}

#[tauri::command(async)]
pub fn discard_draft(app: State<App>) {
    *app.draft.lock().expect("draft lock") = None;
}
