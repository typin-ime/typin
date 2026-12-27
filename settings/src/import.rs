//! 個人匯入：檔案，或這台電腦上其他輸入法的使用者詞庫 → 存成主題詞庫，馬上能打。

use std::collections::HashSet;
use std::path::Path;

use ime_learn::{PackMeta, PackStore};
use ime_tools::import_pack::Saved::{Group, Pack};
use ime_tools::import_pack::{self, List, Part};
use ime_tools::other_ime::{self, Words};
use serde::Serialize;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use crate::packs::{self, Changed};
use crate::{App, not_saved};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Imported {
    #[serde(flatten)]
    saved: Saved,
    #[serde(flatten)]
    changed: Changed,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    /// 主題詞庫的 id；分成小詞庫時是群組的。
    id: String,
    /// 分成幾個小詞庫；沒有分是 1。
    parts: usize,
    words: usize,
    /// 沒辦法匯入的詞有幾個；是哪些寫在檔案最後。
    left_out: usize,
}

/// 選一個檔案匯入；使用者取消選檔時是 `None`。
#[tauri::command(async)]
pub fn choose_import(handle: AppHandle, app: State<App>) -> Result<Option<Imported>, String> {
    let picked = handle
        .dialog()
        .file()
        .set_title("選擇要匯入的詞庫")
        .add_filter(
            "詞彙清單與其他輸入法的詞庫",
            &["txt", "csv", "tsv", "dat", "sqlite3", "upt"],
        )
        .add_filter("所有檔案", &["*"])
        .blocking_pick_file();
    let Some(picked) = picked else {
        return Ok(None);
    };
    let path = picked.into_path().map_err(|e| e.to_string())?;
    if let Some(words) = other_ime::read(&path).map_err(|e| e.to_string())? {
        return import_words(&app, words).map(Some);
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("讀不到 {}：{e}", path.display()))?;
    let text = import_pack::decode(&bytes)?;
    let list = match import_pack::delimiter(&path) {
        Some(delimiter) => import_pack::read_csv(&text, delimiter, None)?.into(),
        None => import_pack::read_text(&text),
    };
    let parts = import_pack::import_sections(app.g2p()?, list.sections);
    if parts.iter().all(|part| part.import.words == 0) {
        return Err("這個檔案裡沒有可以匯入的詞；一個詞要有 2 到 10 個漢字".into());
    }
    finish(&app, &path, &list.meta, parts).map(Some)
}

/// 匯入這台電腦上 `ime`（輸入法的名稱）的使用者詞庫；裝了不只一種版本時合在一起。
#[tauri::command(async)]
pub fn import_other_ime(app: State<App>, ime: String) -> Result<Imported, String> {
    let mut all: Option<Words> = None;
    for found in packs::installed_imes() {
        if found.ime.name() != ime {
            continue;
        }
        let Some(read) = other_ime::read(&found.path).map_err(|e| e.to_string())? else {
            continue;
        };
        let words = &mut all
            .get_or_insert(Words {
                ime: found.ime,
                words: Vec::new(),
            })
            .words;
        words.extend(read.words);
    }
    let words = all.ok_or_else(|| format!("{ime}的詞庫裡沒有詞"))?;
    import_words(&app, words)
}

fn import_words(app: &App, mut words: Words) -> Result<Imported, String> {
    let g2p = app.g2p()?;
    let known = words.keep_new(g2p);
    let name = words.ime.name();
    let list = List::from(words.words);
    let parts = import_pack::import_sections(g2p, list.sections);
    if parts.iter().all(|part| part.import.words == 0) {
        return Err(match known {
            0 => format!("{name}的詞庫裡沒有可以匯入的詞"),
            _ => format!("{name}的詞庫裡，每個詞本來就打得出來，不用匯入"),
        });
    }
    finish(app, Path::new(name), &list.meta, parts)
}

fn finish(app: &App, path: &Path, header: &PackMeta, parts: Vec<Part>) -> Result<Imported, String> {
    let _changing = app.changing.lock().expect("changing lock");
    let saved = save(&app.store, path, header, parts).map_err(|e| not_saved(&e))?;
    Ok(Imported {
        saved,
        changed: packs::changed(app),
    })
}

/// 存成新的主題詞庫並開啟。`path` 是檔案，或只有輸入法的名稱；檔頭沒寫名稱與來源時從這裡來。
fn save(
    store: &PackStore,
    path: &Path,
    header: &PackMeta,
    parts: Vec<Part>,
) -> std::io::Result<Saved> {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let name = [header.name.as_str(), stem.trim()]
        .into_iter()
        .find(|name| !import_pack::pack_id(name).is_empty())
        .unwrap_or("匯入的詞");
    let name = import_pack::unused_name(store, name, parts.len());
    let imports = || parts.iter().map(|part| &part.import);
    let words: HashSet<&str> = imports()
        .flat_map(|import| import_pack::distinct_words(&import.data))
        .collect();
    let words = words.len();
    let left_out = imports()
        .map(|i| i.unreadable.len() + i.skipped.len())
        .sum();
    let count = parts.len();
    let meta = import_pack::list_meta(&name, path, header);
    let (Pack(id) | Group(id)) = import_pack::save_parts(store, &meta, parts)?;
    Ok(Saved {
        id,
        parts: count,
        words,
        left_out,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ime_core::{BaseDict, DictBuilder, Variant};
    use ime_tools::g2p::G2p;

    #[test]
    fn an_import_is_saved_at_once_and_never_overwrites_a_pack() {
        let mut dict = DictBuilder::new();
        for (text, reading) in [("重", "ㄓㄨㄥˋ"), ("重", "ㄔㄨㄥˊ"), ("雲", "ㄩㄣˊ")]
        {
            dict.add_phrase(text, &[reading.parse().unwrap()], -3.6, Variant::Primary);
        }
        let bytes = dict.build();
        let g2p = G2p::from_base(&BaseDict::from_bytes(&bytes).unwrap());
        let dir = std::env::temp_dir().join(format!("ime-settings-import-{}", std::process::id()));
        let store = PackStore::open(&dir);
        let save = |text: &str| {
            let list = import_pack::read_text(text);
            let parts = import_pack::import_sections(&g2p, list.sections);
            save(&store, Path::new("清單.txt"), &list.meta, parts).unwrap()
        };
        let first = save("重雲\n凪雲\nC4雲\n");
        let second = save("重雲\n凪雲\nC4雲\n");
        let listed = store.list();
        let named = save("# 名稱：雲\n## 甲\n重雲\n## 乙\n重雲\n雲重\n");
        let again = save("# 名稱：雲\n## 甲\n重雲\n## 乙\n重雲\n雲重\n");
        let file = std::fs::read_to_string(store.path("清單")).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();

        // 「重雲」有兩種念法，還是一個詞。
        let saved = |id: &str| Saved {
            id: id.into(),
            parts: 1,
            words: 1,
            left_out: 2,
        };
        assert_eq!([first, second], ["清單", "清單 2"].map(saved));
        // 分成小詞庫的，同一個詞在好幾個裡只算一次。
        let group = |id: &str| Saved {
            id: id.into(),
            parts: 2,
            words: 2,
            left_out: 0,
        };
        assert_eq!([named, again], ["匯入/雲", "匯入/雲 2"].map(group));
        assert!(listed.iter().all(|entry| entry.enabled));
        assert!(file.contains("重雲 ㄓㄨㄥˋ ㄩㄣˊ\n"), "{file}");
        assert!(file.contains("重雲 ㄔㄨㄥˊ ㄩㄣˊ\n"), "{file}");
        assert!(
            file.contains("# 沒有匯入：凪雲  查不到「凪」的讀音\n"),
            "{file}"
        );
        assert!(file.contains("# 沒有匯入：C4雲\n"), "{file}");
    }
}
