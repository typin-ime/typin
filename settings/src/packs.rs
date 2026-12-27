//! 主題詞庫的列出、開關、移除與復原。

use std::collections::HashSet;
use std::path::Path;

use ime_learn::{PackEntry, PackStore};
use ime_tools::import_pack::{self, personal_meta};
use ime_tools::other_ime::{self, Found};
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
    /// 在群組裡屬於哪一類；不屬於群組時是空的。
    category: String,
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
            category: String::new(),
        };
        match entry.pack {
            Ok(p) => {
                let words = import_pack::distinct_words(&p.data);
                pack.words = words.len();
                // 詞依注音排序，平均取才不會五個都是ㄅ開頭。
                let step = (words.len() / SAMPLES).max(1);
                let samples = words.into_iter().step_by(step).take(SAMPLES);
                pack.samples = samples.map(str::to_owned).collect();
                if !p.meta.samples.is_empty() {
                    let chosen = p.meta.samples.split_whitespace();
                    pack.samples = chosen.map(str::to_owned).collect();
                }
                if !p.meta.name.is_empty() {
                    pack.name.clone_from(&p.meta.name);
                }
                pack.version.clone_from(&p.meta.version);
                pack.source.clone_from(&p.meta.source);
                pack.license.clone_from(&p.meta.license);
                pack.category.clone_from(&p.meta.category);
            }
            Err(e) => pack.error = Some(e),
        }
        pack
    }
}

/// 可以整組開關的一群小詞庫。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    /// 開關與移除時用的，見 [`ime_learn::PackMeta::group_id`]。
    id: String,
    name: String,
    /// 使用者自己匯入的；只有這種可以移除。
    imported: bool,
    /// 同一個詞在好幾個小詞庫裡、或有好幾種念法，都只算一次。
    words: usize,
    samples: Vec<String>,
    version: String,
    source: String,
    license: String,
    packs: Vec<Pack>,
}

impl Group {
    fn new(id: String, entries: Vec<PackEntry>) -> Self {
        let loaded = || entries.iter().filter_map(|e| e.pack.as_ref().ok());
        let words: HashSet<_> = loaded()
            .flat_map(|p| import_pack::distinct_words(&p.data))
            .collect();
        let words = words.len();
        let meta = loaded().next().map(|p| p.meta.clone()).unwrap_or_default();
        let packs: Vec<Pack> = entries.into_iter().map(Pack::from).collect();
        let samples = match &packs[..] {
            [only] => only.samples.clone(),
            packs => {
                let firsts = packs.iter().filter_map(|p| p.samples.first());
                firsts.take(SAMPLES).cloned().collect()
            }
        };
        Self {
            id,
            name: meta.group,
            imported: meta.imported,
            words,
            samples,
            version: meta.version,
            // 後面是取得日期與快照的 SHA-256，要看可以開檔案。
            source: meta.source.split('；').next().unwrap_or_default().into(),
            license: meta.license,
            packs,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Packs {
    groups: Vec<Group>,
    /// 不屬於群組的。
    packs: Vec<Pack>,
    /// 這台電腦上有使用者詞庫、還沒匯入過的其他輸入法。
    other_imes: Vec<&'static str>,
}

/// 這台電腦上其他輸入法的使用者詞庫。
pub fn installed_imes() -> Vec<Found> {
    let folder = |name| std::env::var_os(name).unwrap_or_default();
    let (roaming, home) = (folder("APPDATA"), folder("USERPROFILE"));
    if roaming.is_empty() || home.is_empty() {
        return Vec::new();
    }
    other_ime::find(Path::new(&roaming), Path::new(&home))
}

/// 還沒匯入過的輸入法名稱，不重複。匯入過的主題詞庫移除之後會再出現。
fn not_imported(found: &[Found], packs: &[Pack]) -> Vec<&'static str> {
    let mut names = Vec::new();
    for name in found.iter().map(|f| f.ime.name()) {
        let source = personal_meta(name, Path::new(name)).source;
        if !names.contains(&name) && packs.iter().all(|p| p.source != source) {
            names.push(name);
        }
    }
    names
}

/// 改動之後的清單，以及存好了但沒有立刻生效時要說的話。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Changed {
    #[serde(flatten)]
    packs: Packs,
    warning: Option<String>,
}

pub fn changed(app: &App) -> Changed {
    Changed {
        warning: app.reload_engine(),
        packs: list(&app.store),
    }
}

fn list(store: &PackStore) -> Packs {
    let mut groups: Vec<(String, Vec<PackEntry>)> = Vec::new();
    let mut packs = Vec::new();
    for entry in store.list() {
        let group = entry.pack.as_ref().ok().and_then(|p| p.meta.group_id());
        let Some(id) = group else {
            packs.push(Pack::from(entry));
            continue;
        };
        match groups.iter_mut().find(|(group, _)| *group == id) {
            Some((_, entries)) => entries.push(entry),
            None => groups.push((id, vec![entry])),
        }
    }
    let order = |entry: &PackEntry| {
        let pack = entry.pack.as_ref().ok();
        pack.and_then(|p| p.meta.order.parse().ok())
            .unwrap_or(u32::MAX)
    };
    for (_, entries) in &mut groups {
        entries.sort_by_key(order);
    }
    Packs {
        groups: groups.into_iter().map(|(n, e)| Group::new(n, e)).collect(),
        other_imes: not_imported(&installed_imes(), &packs),
        packs,
    }
}

/// 資料夾裡真的有的主題詞庫；畫面給的 `id` 一律經過這裡才拿去當檔名。
pub fn find(store: &PackStore, id: &str) -> Result<PackEntry, String> {
    let mut packs = store.list().into_iter();
    packs
        .find(|p| p.id == id)
        .ok_or_else(|| format!("找不到主題詞庫「{id}」，可能已經被移走了"))
}

#[tauri::command(async)]
pub fn packs(app: State<App>) -> Packs {
    list(&app.store)
}

#[tauri::command(async)]
pub fn set_pack_enabled(app: State<App>, id: String, on: bool) -> Result<Changed, String> {
    let _changing = app.changing.lock().expect("changing lock");
    let saved = app.store.set_enabled(&id, on);
    saved.map_err(|e| not_saved(&e))?;
    Ok(changed(&app))
}

/// 開關整個群組；再打開時恢復關掉之前的選擇。
#[tauri::command(async)]
pub fn set_group_enabled(app: State<App>, group: String, on: bool) -> Result<Changed, String> {
    let _changing = app.changing.lock().expect("changing lock");
    let saved = app.store.set_group_enabled(&group, on);
    saved.map_err(|e| not_saved(&e))?;
    Ok(changed(&app))
}

#[tauri::command(async)]
pub fn enable_whole_group(app: State<App>, group: String) -> Result<Changed, String> {
    let _changing = app.changing.lock().expect("changing lock");
    let saved = app.store.enable_whole_group(&group);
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupRemoved {
    /// 移除的小詞庫與它們原本是否開啟，復原時交回來。
    removed: Vec<(String, bool)>,
    #[serde(flatten)]
    changed: Changed,
}

#[tauri::command(async)]
pub fn remove_group(app: State<App>, group: String) -> Result<GroupRemoved, String> {
    let _changing = app.changing.lock().expect("changing lock");
    let removed = app.store.remove_group(&group);
    let removed = removed.map_err(|e| format!("沒有移除成功：{e}"))?;
    Ok(GroupRemoved {
        removed,
        changed: changed(&app),
    })
}

#[tauri::command(async)]
pub fn restore_group(app: State<App>, removed: Vec<(String, bool)>) -> Result<Changed, String> {
    let _changing = app.changing.lock().expect("changing lock");
    let restored = app.store.restore_all(&removed);
    restored.map_err(|e| format!("沒有復原成功：{e}"))?;
    Ok(changed(&app))
}

#[tauri::command(async)]
pub fn restore_pack(app: State<App>, id: String, enabled: bool) -> Result<Changed, String> {
    let _changing = app.changing.lock().expect("changing lock");
    let restored = app.store.restore(&id, enabled);
    restored.map_err(|e| format!("沒有復原成功：{e}"))?;
    Ok(changed(&app))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ime_tools::other_ime::Ime;

    #[test]
    fn small_packs_are_listed_under_their_group_in_order() {
        let dir = std::env::temp_dir().join(format!("ime-settings-packs-{}", std::process::id()));
        let store = PackStore::open(&dir);
        let small = |name: &str, order: u32, words: &str| {
            format!(
                "# 名稱：{name}\n# 來源：Wikidata；2026-12-23 取得\n# 群組：動漫與遊戲\n\
                 # 分類：依作品\n# 順序：{order}\n# 代表詞：{name}甲 {name}乙\n{words}"
            )
        };
        let banben = "坂本 ㄅㄢˇ ㄅㄣˇ\n";
        store.write("a", &small("航海王", 10, banben)).unwrap();
        let more = format!("{banben}下營 ㄒㄧㄚˋ ㄧㄥˊ\n下營 ㄒㄧㄚˋ ㄧㄥˋ\n");
        store.write("b", &small("鋼彈", 2, &more)).unwrap();
        let mine = small("自己的", 1, banben).replace("# 順序", "# 匯入：是\n# 順序");
        store.write("c", &mine).unwrap();
        store.write("mine", banben).unwrap();
        store.write("broken", "壞掉的一行\n").unwrap();
        let Packs { groups, packs, .. } = list(&store);
        std::fs::remove_dir_all(&dir).unwrap();

        let ids: Vec<&str> = packs.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["broken", "mine"]);
        assert_eq!(packs[1].samples, ["坂本"], "沒有代表詞就從詞裡取");
        let [group, imported] = &groups[..] else {
            panic!("{} groups", groups.len());
        };
        assert!(!group.imported && imported.imported, "同名也分開");
        assert_eq!(
            (&*imported.id, imported.packs.len()),
            ("匯入/動漫與遊戲", 1)
        );
        let names: Vec<&str> = group.packs.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["鋼彈", "航海王"], "照順序的數字，不是文字");
        assert_eq!(group.samples, ["鋼彈甲", "航海王甲"]);
        assert_eq!((group.words, group.source.as_str()), (2, "Wikidata"));
    }

    #[test]
    fn an_input_method_is_offered_until_it_is_imported() {
        let found = |ime: Ime| Found {
            ime,
            path: "user.dat".into(),
        };
        let found = [Ime::Chewing, Ime::Chewing, Ime::Microsoft].map(found);
        assert_eq!(not_imported(&found, &[]), ["新酷音", "微軟注音"]);

        let pack = ime_learn::PhrasePack {
            meta: personal_meta("新酷音", Path::new("新酷音")),
            data: Default::default(),
        };
        let imported = Pack::from(PackEntry {
            id: "新酷音".into(),
            enabled: false,
            pack: Ok(pack.into()),
        });
        assert_eq!(not_imported(&found, &[imported]), ["微軟注音"]);
    }

    #[test]
    fn a_group_of_one_pack_shows_the_samples_of_the_pack() {
        let entry = PackEntry {
            id: "places".into(),
            enabled: false,
            pack: ime_learn::PhrasePack::parse(
                "# 名稱：地名\n# 群組：地名\n# 代表詞：下營 新營 柳營\n下營 ㄒㄧㄚˋ ㄧㄥˊ\n"
                    .as_bytes(),
            )
            .map(std::sync::Arc::new)
            .map_err(|e| e.to_string()),
        };
        let group = Group::new("地名".into(), vec![entry]);
        assert_eq!(group.samples, ["下營", "新營", "柳營"]);
    }
}
