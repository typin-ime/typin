//! 主題詞庫的列出、開關、移除與復原。

use ime_learn::{PackEntry, PackStore};
use serde::Serialize;
use tauri::State;

use crate::{App, not_saved};

/// 每個主題詞庫露出幾個詞，讓人一眼看出裡面有什麼。
const SAMPLES: usize = 5;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pack {
    id: String,
    name: String,
    enabled: bool,
    /// 讀不進來的原因；這時下面的欄位都是空的。
    error: Option<String>,
    words: usize,
    samples: Vec<String>,
    version: String,
    source: String,
    license: String,
}

impl From<PackEntry> for Pack {
    fn from(entry: PackEntry) -> Self {
        let mut pack = Self {
            name: entry.id.clone(),
            id: entry.id,
            enabled: entry.enabled,
            error: None,
            words: 0,
            samples: Vec::new(),
            version: String::new(),
            source: String::new(),
            license: String::new(),
        };
        match entry.pack {
            Ok(p) => {
                let words: Vec<&String> = p.data.added().values().flatten().collect();
                pack.words = words.len();
                // 詞依注音排序，平均取才不會五個都是ㄅ開頭。
                let step = (words.len() / SAMPLES).max(1);
                let samples = words.into_iter().step_by(step).take(SAMPLES);
                pack.samples = samples.cloned().collect();
                if !p.meta.name.is_empty() {
                    pack.name.clone_from(&p.meta.name);
                }
                pack.version.clone_from(&p.meta.version);
                pack.source.clone_from(&p.meta.source);
                pack.license.clone_from(&p.meta.license);
            }
            Err(e) => pack.error = Some(e),
        }
        pack
    }
}

/// 改動之後的清單，以及存好了但沒有立刻生效時要說的話。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Changed {
    packs: Vec<Pack>,
    warning: Option<String>,
}

pub fn changed(app: &App) -> Changed {
    Changed {
        warning: app.reload_engine(),
        packs: list(&app.store),
    }
}

fn list(store: &PackStore) -> Vec<Pack> {
    store.list().into_iter().map(Pack::from).collect()
}

/// 資料夾裡真的有的主題詞庫；畫面給的 `id` 一律經過這裡才拿去當檔名。
pub fn find(store: &PackStore, id: &str) -> Result<PackEntry, String> {
    let mut packs = store.list().into_iter();
    packs
        .find(|p| p.id == id)
        .ok_or_else(|| format!("找不到主題詞庫「{id}」，可能已經被移走了"))
}

#[tauri::command(async)]
pub fn packs(app: State<App>) -> Vec<Pack> {
    list(&app.store)
}

#[tauri::command(async)]
pub fn set_pack_enabled(app: State<App>, id: String, on: bool) -> Result<Changed, String> {
    let _changing = app.changing.lock().expect("changing lock");
    let saved = app.store.set_enabled(&id, on);
    saved.map_err(|e| not_saved(&e))?;
    Ok(changed(&app))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Removed {
    was_enabled: bool,
    #[serde(flatten)]
    changed: Changed,
}

#[tauri::command(async)]
pub fn remove_pack(app: State<App>, id: String) -> Result<Removed, String> {
    let _changing = app.changing.lock().expect("changing lock");
    let removed = app.store.remove(&id);
    let was_enabled = removed.map_err(|e| format!("沒有移除成功：{e}"))?;
    Ok(Removed {
        was_enabled,
        changed: changed(&app),
    })
}

#[tauri::command(async)]
pub fn restore_pack(app: State<App>, id: String, enabled: bool) -> Result<Changed, String> {
    let _changing = app.changing.lock().expect("changing lock");
    let restored = app.store.restore(&id, enabled);
    restored.map_err(|e| format!("沒有復原成功：{e}"))?;
    Ok(changed(&app))
}
