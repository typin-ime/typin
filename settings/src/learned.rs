//! 學習紀錄頁的讀取、單筆忘記、復原、完全不出現與忘記全部。

use std::collections::BTreeMap;
use std::path::Path;

use ime_core::learned::{Context, MAX_PICKS, MAX_REJECTIONS, Preference};
use ime_core::{Learned, Syllable, UserDict};
use ime_learn::{
    UserDictFile, learned_path_beside, load_learned, parse_user_dict_bytes, today, write_learned,
};
use serde::Serialize;
use tauri::State;

use crate::{App, not_saved};

/// 單筆刪除、復原或隱藏後留著的復原資料；只保留最近一次操作。
#[derive(Debug, Clone)]
pub struct Undo {
    reading: Vec<Syllable>,
    word: String,
    entries: Vec<Preference>,
    unhide: bool,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LearnedItem {
    pub word: String,
    /// 空白分隔的注音（例如 `ㄅㄢˇ ㄅㄣˇ`）。
    pub reading: String,
    /// 有特定前文時列出（例如 `["今天"]` 或 `["句首"]`）；不限前文時為空。
    pub contexts: Vec<String>,
    /// 1–5 格的強度量表。
    pub strength: u8,
    /// 排序用的原始分數。
    pub score: f32,
    pub picks: u32,
    pub uses: u32,
    pub days_ago: u32,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LearnedView {
    pub preferences: Vec<LearnedItem>,
    pub rejected: Vec<LearnedItem>,
    pub custom_words: usize,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LearnedChanged {
    #[serde(flatten)]
    pub view: LearnedView,
    pub warning: Option<String>,
}

fn parse_reading(reading: &str) -> Result<Vec<Syllable>, String> {
    let syllables = reading
        .split_whitespace()
        .map(|s| {
            s.parse::<Syllable>()
                .map_err(|_| format!("無效的注音：{s}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if syllables.is_empty() {
        return Err("讀音不能是空的".into());
    }
    Ok(syllables)
}

fn format_reading(syllables: &[Syllable]) -> String {
    syllables
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(" ")
}

fn strength_bars(value: f32, max: f32) -> u8 {
    let ratio = (value / max).clamp(0.0, 1.0);
    ((ratio * 5.0).ceil() as u8).clamp(1, 5)
}

fn context_label(context: &Context) -> Option<String> {
    match context {
        Context::Anywhere => None,
        Context::Start => Some("句首".into()),
        Context::After(word) => Some(word.clone()),
    }
}

fn count_custom_words(user_dict: &Path) -> usize {
    let Ok(bytes) = std::fs::read(user_dict) else {
        return 0;
    };
    let Ok(data) = parse_user_dict_bytes(&bytes) else {
        return 0;
    };
    data.added().values().map(Vec::len).sum()
}

pub fn build_view(learned: &Learned, custom_words: usize) -> LearnedView {
    let now = learned.today();
    let mut pref_groups: BTreeMap<(String, String), Vec<&Preference>> = BTreeMap::new();
    let mut rej_groups: BTreeMap<(String, String), Vec<&Preference>> = BTreeMap::new();

    for (reading, p) in learned.preferences() {
        let key = (format_reading(reading), p.word.clone());
        if p.is_rejected(now) {
            rej_groups.entry(key).or_default().push(p);
        } else if p.is_alive(now) {
            pref_groups.entry(key).or_default().push(p);
        }
    }

    let make_items = |groups: BTreeMap<(String, String), Vec<&Preference>>, is_rej: bool| {
        let mut items: Vec<LearnedItem> = groups
            .into_iter()
            .map(|((reading, word), list)| {
                let mut score = 0.0f32;
                let mut picks = 0.0f32;
                let mut uses = 0.0f32;
                let mut days_ago = u32::MAX;
                let mut contexts: Vec<String> = Vec::new();
                for p in list {
                    let s = if is_rej {
                        p.rejection(now)
                    } else {
                        p.evidence(now)
                    };
                    score = score.max(s);
                    picks = picks.max(p.picks);
                    uses = uses.max(p.uses);
                    days_ago = days_ago.min(now.saturating_sub(p.day));
                    if let Some(label) = context_label(&p.context)
                        && !contexts.contains(&label)
                    {
                        contexts.push(label);
                    }
                }
                contexts.sort();
                let max = if is_rej { MAX_REJECTIONS } else { MAX_PICKS };
                LearnedItem {
                    word,
                    reading,
                    contexts,
                    strength: strength_bars(score, max),
                    score,
                    picks: picks.round() as u32,
                    uses: uses.round() as u32,
                    days_ago,
                }
            })
            .collect();
        items.sort_by(|a, b| {
            a.days_ago
                .cmp(&b.days_ago)
                .then_with(|| b.score.total_cmp(&a.score))
                .then_with(|| a.word.cmp(&b.word))
                .then_with(|| a.reading.cmp(&b.reading))
        });
        items
    };

    LearnedView {
        preferences: make_items(pref_groups, false),
        rejected: make_items(rej_groups, true),
        custom_words,
    }
}

fn load_data(user_dict: &Path) -> Result<Learned, String> {
    let path = learned_path_beside(user_dict);
    load_learned(&path).map_err(|e| format!("讀不到學習紀錄：{e}"))
}

fn load_view(user_dict: &Path) -> Result<LearnedView, String> {
    let data = load_data(user_dict)?;
    Ok(build_view(&data, count_custom_words(user_dict)))
}

fn finish(app: &App, data: &Learned) -> Result<LearnedChanged, String> {
    let path = learned_path_beside(&app.user_dict);
    write_learned(&path, data).map_err(|e| not_saved(&e))?;
    let warning = app.reload_engine();
    let view = build_view(data, count_custom_words(&app.user_dict));
    Ok(LearnedChanged { view, warning })
}

fn mutate_item(
    app: &App,
    reading: &str,
    word: String,
    unhide: bool,
    apply: impl FnOnce(&mut Learned, &[Syllable], &str),
) -> Result<LearnedChanged, String> {
    let _changing = app.changing.lock().expect("changing lock");
    let syllables = parse_reading(reading)?;
    let mut data = load_data(&app.user_dict)?;
    let entries = data.entries(&syllables, &word);
    apply(&mut data, &syllables, &word);
    *app.learned_undo.lock().expect("undo lock") =
        (unhide || !entries.is_empty()).then_some(Undo {
            reading: syllables,
            word,
            entries,
            unhide,
        });
    finish(app, &data)
}

#[tauri::command(async)]
pub fn learned(app: State<App>) -> Result<LearnedView, String> {
    load_view(&app.user_dict)
}

#[tauri::command(async)]
pub fn forget_learned(
    app: State<App>,
    reading: String,
    word: String,
) -> Result<LearnedChanged, String> {
    mutate_item(&app, &reading, word, false, |data, syl, w| {
        data.clear_preferences(syl, w);
    })
}

#[tauri::command(async)]
pub fn restore_rejected(
    app: State<App>,
    reading: String,
    word: String,
) -> Result<LearnedChanged, String> {
    mutate_item(&app, &reading, word, false, |data, syl, w| {
        data.clear_rejections(syl, w);
    })
}

#[tauri::command(async)]
pub fn hide_learned(
    app: State<App>,
    reading: String,
    word: String,
) -> Result<LearnedChanged, String> {
    mutate_item(&app, &reading, word, true, |data, syl, w| {
        UserDictFile::open(&app.user_dict).hide_phrase(syl, w);
        data.forget(syl, w);
    })
}

#[tauri::command(async)]
pub fn undo_learned(app: State<App>) -> Result<LearnedChanged, String> {
    let _changing = app.changing.lock().expect("changing lock");
    let undo = app.learned_undo.lock().expect("undo lock").take();
    let mut data = load_data(&app.user_dict)?;
    if let Some(undo) = undo {
        if undo.unhide {
            UserDictFile::open(&app.user_dict).unhide_phrase(&undo.reading, &undo.word);
        }
        data.forget(&undo.reading, &undo.word);
        for p in undo.entries {
            data.insert(undo.reading.clone(), p);
        }
    }
    finish(&app, &data)
}

#[tauri::command(async)]
pub fn forget_all_learned(app: State<App>) -> Result<LearnedChanged, String> {
    let _changing = app.changing.lock().expect("changing lock");
    *app.learned_undo.lock().expect("undo lock") = None;
    let data = Learned::new(today());
    finish(&app, &data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn syl(s: &str) -> Vec<Syllable> {
        parse_reading(s).unwrap()
    }

    #[test]
    fn groups_preferences_and_rejections_sorted_by_recency() {
        let mut learned = Learned::new(200);
        // 版本：今天選過 3 次，兩個前文合併為一列，不重複計數。
        learned.insert(
            syl("ㄅㄢˇ ㄅㄣˇ"),
            Preference {
                context: Context::Anywhere,
                word: "版本".into(),
                picks: 3.0,
                uses: 5.0,
                rejections: 0.0,
                day: 200,
            },
        );
        learned.insert(
            syl("ㄅㄢˇ ㄅㄣˇ"),
            Preference {
                context: Context::After("今天".into()),
                word: "版本".into(),
                picks: 2.0,
                uses: 1.0,
                rejections: 0.0,
                day: 200,
            },
        );
        // 餐廳：10 天前選過 1 次，排在「版本」後面。
        learned.insert(
            syl("ㄘㄢ ㄊㄧㄥ"),
            Preference {
                context: Context::Anywhere,
                word: "餐廳".into(),
                picks: 1.0,
                uses: 0.0,
                rejections: 0.0,
                day: 190,
            },
        );
        // 坂本：3 天前按過「別再這樣選」。
        learned.insert(
            syl("ㄅㄢˇ ㄅㄣˇ"),
            Preference {
                context: Context::After("今天".into()),
                word: "坂本".into(),
                picks: 0.0,
                uses: 0.0,
                rejections: 2.0,
                day: 197,
            },
        );

        let view = build_view(&learned, 12);
        assert_eq!(view.custom_words, 12);
        assert_eq!(view.preferences.len(), 2);
        assert_eq!(view.preferences[0].word, "版本");
        assert_eq!(view.preferences[0].reading, "ㄅㄢˇ ㄅㄣˇ");
        assert_eq!(view.preferences[0].days_ago, 0);
        assert_eq!(view.preferences[0].picks, 3);
        assert_eq!(view.preferences[0].uses, 5);
        assert_eq!(view.preferences[0].contexts, vec!["今天"]);
        assert_eq!(view.preferences[0].strength, 5);

        assert_eq!(view.preferences[1].word, "餐廳");
        assert_eq!(view.preferences[1].days_ago, 10);
        assert!(view.preferences[1].contexts.is_empty());

        assert_eq!(view.rejected.len(), 1);
        assert_eq!(view.rejected[0].word, "坂本");
        assert_eq!(view.rejected[0].days_ago, 3);
        assert_eq!(view.rejected[0].contexts, vec!["今天"]);
        assert!(view.rejected[0].strength >= 2);
    }
}
