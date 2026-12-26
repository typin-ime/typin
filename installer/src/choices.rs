//! 使用者在安裝視窗選的功能與主題詞庫。讀寫的是設定介面也在用的登錄值與檔案，所以預設值相同，
//! 裝好之後也能在設定裡改。

use std::io;
use std::path::{Path, PathBuf};

use ime_learn::{PackEntry, PackStore};
use ime_options::Options;
use serde::{Deserialize, Serialize};

/// 第一次安裝就先勾好的主題詞庫。
const RECOMMENDED: [&str; 1] = ["流行語"];

/// 每包主題詞庫露出幾個詞。
const SAMPLES: usize = 3;

/// 安裝時可以選的功能，依畫面的順序。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Feature {
    MixedEnglish,
    FuzzySounds,
    ToneGuessing,
    NeighbouringKeys,
    Emoji,
    QuickPhrases,
    ReadingLookup,
}

impl Feature {
    const ALL: [Self; 7] = [
        Self::MixedEnglish,
        Self::FuzzySounds,
        Self::ToneGuessing,
        Self::NeighbouringKeys,
        Self::Emoji,
        Self::QuickPhrases,
        Self::ReadingLookup,
    ];

    fn is_on(self, options: &Options) -> bool {
        match self {
            Self::MixedEnglish => options.mixed_english(),
            Self::FuzzySounds => options.fuzzy_sounds(),
            Self::ToneGuessing => options.tone_guessing(),
            Self::NeighbouringKeys => options.neighbouring_keys(),
            Self::Emoji => options.emoji(),
            Self::QuickPhrases => options.quick_phrases(),
            Self::ReadingLookup => options.reading_lookup(),
        }
    }

    fn set(self, options: &Options, on: bool) -> io::Result<()> {
        match self {
            Self::MixedEnglish => options.set_mixed_english(on),
            Self::FuzzySounds => options.set_fuzzy_sounds(on),
            Self::ToneGuessing => options.set_tone_guessing(on),
            Self::NeighbouringKeys => options.set_neighbouring_keys(on),
            Self::Emoji => options.set_emoji(on),
            Self::QuickPhrases => options.set_quick_phrases(on),
            Self::ReadingLookup => options.set_reading_lookup(on),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeatureChoice {
    pub id: Feature,
    pub on: bool,
}

/// 一包官方主題詞庫；裡面可以有好幾個小詞庫，這裡整包一起選。
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Pack {
    pub name: String,
    samples: Vec<String>,
    pub on: bool,
    /// 安裝檔裡放著它的資料夾。
    #[serde(skip)]
    from: PathBuf,
}

pub struct Choices {
    pub options: Options,
    /// 使用者的主題詞庫資料夾。
    pub store: PackStore,
    /// 安裝檔附的官方主題詞庫，一包一個資料夾。
    pub official: PathBuf,
}

impl Choices {
    /// 現在的選擇；沒有設定過就是預設值。
    pub fn features(&self) -> Vec<FeatureChoice> {
        let current = |id: Feature| FeatureChoice {
            id,
            on: id.is_on(&self.options),
        };
        Feature::ALL.map(current).into()
    }

    /// 安裝檔裡有的官方主題詞庫。以前裝過的沿用原本的開關。
    pub fn packs(&self) -> Vec<Pack> {
        let mine = self.store.list();
        let mut folders: Vec<PathBuf> = std::fs::read_dir(&self.official)
            .into_iter()
            .flatten()
            .filter_map(|entry| Some(entry.ok()?.path()))
            .filter(|path| path.is_dir())
            .collect();
        folders.sort();
        folders
            .into_iter()
            .filter_map(|from| {
                let (name, samples) = describe(&from)?;
                let mut had = mine.iter().filter(|e| group(e) == name).peekable();
                let on = match had.peek() {
                    Some(_) => had.any(|e| e.enabled),
                    None => RECOMMENDED.contains(&name.as_str()),
                };
                Some(Pack {
                    name,
                    samples,
                    on,
                    from,
                })
            })
            .collect()
    }

    /// 把一包放進使用者的資料夾。`on` 是要不要開啟；更新時是 `None`，維持原本的開關。
    pub fn install_pack(&self, pack: &Pack, on: Option<bool>) -> io::Result<()> {
        self.store.install_group(&pack.from)?;
        match on {
            Some(on) => self.store.set_group_enabled(&pack.name, on),
            None => Ok(()),
        }
    }

    /// 只寫有改的，沒改的以後就跟著預設值走。
    pub fn save_features(&self, features: &[FeatureChoice]) -> io::Result<()> {
        for &FeatureChoice { id, on } in features {
            if id.is_on(&self.options) != on {
                id.set(&self.options, on)?;
            }
        }
        Ok(())
    }
}

fn group(entry: &PackEntry) -> &str {
    entry.pack.as_ref().map_or("", |pack| &pack.meta.group)
}

/// 資料夾裡那一包的名稱與代表詞；不是主題詞庫群組時是 `None`。
fn describe(from: &Path) -> Option<(String, Vec<String>)> {
    let mut entries = PackStore::open(from).list();
    entries.retain(|e| !group(e).is_empty());
    let name = group(entries.first()?).to_owned();
    let mut metas: Vec<_> = entries
        .iter()
        .filter_map(|e| Some(&e.pack.as_ref().ok()?.meta))
        .collect();
    metas.sort_by_key(|meta| meta.order.parse().unwrap_or(u32::MAX));
    let words =
        |samples: &str| -> Vec<String> { samples.split_whitespace().map(str::to_owned).collect() };
    let mut samples: Vec<String> = match &metas[..] {
        [only] => words(&only.samples),
        metas => metas
            .iter()
            .filter_map(|meta| words(&meta.samples).into_iter().next())
            .collect(),
    };
    samples.truncate(SAMPLES);
    Some((name, samples))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 每個測試自己的資料夾與登錄機碼，結束時清掉。
    struct Env {
        dir: PathBuf,
        key: String,
        choices: Choices,
    }

    impl Env {
        fn new(tag: &str) -> Self {
            let id = format!("typin-installer-{tag}-{}", std::process::id());
            let dir = std::env::temp_dir().join(&id);
            let write = |file: &str, text: &str| {
                let path = dir.join("official").join(file);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            };
            let small = |name: &str, order: u32, word: &str| {
                format!(
                    "# 名稱：{name}\n# 群組：動漫\n# 順序：{order}\n# 代表詞：{word} 其他\n{word} ㄅㄢˇ ㄅㄣˇ\n"
                )
            };
            write("anime/a.txt", &small("甲", 2, "坂本"));
            write("anime/b.txt", &small("乙", 1, "阪本"));
            write(
                "slang/slang.txt",
                "# 名稱：流行語\n# 群組：流行語\n# 代表詞：母湯 暈船 踩雷 傻眼\n母湯 ㄇㄨˇ ㄊㄤ\n",
            );
            write("readme.txt", "不是主題詞庫\n");
            std::fs::create_dir_all(dir.join("official/empty")).unwrap();
            let key = format!(r"Software\Typin-test-{id}");
            let choices = Choices {
                options: Options::at(&key),
                store: PackStore::open(dir.join("packs")),
                official: dir.join("official"),
            };
            Self { dir, key, choices }
        }

        fn enabled(&self) -> Vec<String> {
            let list = self.choices.store.list();
            let on = list.into_iter().filter(|e| e.enabled);
            on.map(|e| e.id).collect()
        }

        fn packs(&self) -> Vec<(String, bool)> {
            let packs = self.choices.packs();
            packs.into_iter().map(|p| (p.name, p.on)).collect()
        }
    }

    impl Drop for Env {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
            let _ = windows_registry::CURRENT_USER.remove_tree(&self.key);
        }
    }

    fn on(name: &str, on: bool) -> (String, bool) {
        (name.into(), on)
    }

    #[test]
    fn a_first_install_starts_from_the_defaults_of_the_settings() {
        let env = Env::new("first");
        for FeatureChoice { id, on } in env.choices.features() {
            assert_eq!(on, id.is_on(&env.choices.options), "{id:?}");
        }
        assert_eq!(env.packs(), [on("動漫", false), on("流行語", true)]);
        let packs = env.choices.packs();
        assert_eq!(packs[0].samples, ["阪本", "坂本"], "照順序，一個小詞庫一個");
        assert_eq!(packs[1].samples, ["母湯", "暈船", "踩雷"]);
    }

    #[test]
    fn every_pack_is_copied_but_only_chosen_ones_are_turned_on() {
        let env = Env::new("chosen");
        for pack in env.choices.packs() {
            let on = pack.name == "動漫";
            env.choices.install_pack(&pack, Some(on)).unwrap();
        }
        assert_eq!(
            env.choices.store.list().len(),
            3,
            "沒選的以後可以在設定打開"
        );
        assert_eq!(env.enabled(), ["a", "b"]);
        assert_eq!(env.packs(), [on("動漫", true), on("流行語", false)]);
    }

    #[test]
    fn an_update_keeps_what_was_turned_on() {
        let env = Env::new("update");
        for pack in env.choices.packs() {
            env.choices.install_pack(&pack, Some(true)).unwrap();
        }
        env.choices.store.set_enabled("a", false).unwrap();
        env.choices
            .store
            .set_group_enabled("流行語", false)
            .unwrap();
        let path = env.dir.join("official/anime/a.txt");
        let newer = std::fs::read_to_string(&path).unwrap() + "新詞 ㄒㄧㄣ ㄘˊ\n";
        std::fs::write(path, &newer).unwrap();
        for pack in env.choices.packs() {
            env.choices.install_pack(&pack, None).unwrap();
        }
        assert_eq!(env.enabled(), ["b"]);
        let installed = std::fs::read_to_string(env.choices.store.path("a")).unwrap();
        assert_eq!(installed, newer);
    }

    #[test]
    fn changed_features_are_saved_for_the_settings_to_read() {
        let env = Env::new("features");
        let mut features = env.choices.features();
        for feature in &mut features {
            feature.on = !feature.on;
        }
        env.choices.save_features(&features).unwrap();
        assert_eq!(env.choices.features(), features);
    }
}
