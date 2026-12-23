//! 引擎組態：評測時組字狀態機掛了哪些東西。
//!
//! `ime-bench run --config` 與 `ime-bench compare` 讀這份組態。不指定組態時等於
//! [`EngineConfig::default`]：只有基礎詞庫、沒有使用者層，和加上組態之前完全相同。
//!
//! 組態檔是 JSON；欄位都可省略，未知的欄位一律報錯，避免打錯字卻默默跑了預設組態。
//! 路徑相對於執行 `ime-bench` 的目錄。
//!
//! ```json
//! {
//!   "name": "一個月學習之後",
//!   "dict": "data/base.dict",
//!   "packs": ["data/packs/anime.txt", "data/packs/places.txt"],
//!   "user_dict": "data/bench/user-after-a-month.txt"
//! }
//! ```
//!
//! `surrounding` 指向每句的周邊文字檔：每行是「句子編號、Tab、游標前的文字」，空行與 `#` 開頭的行
//! 略過，沒有列出的句子就沒有周邊文字。同一份評測句用有、無這個欄位的兩份組態各跑一次，
//! 就能比較周邊文字的效果。
//!
//! 之後的選項（容錯開關等）在功能完成時以新欄位加入。

use ime_core::gold::Sentence;
use ime_core::{Reranker, Syllable, UserDict, UserDictData};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// 一份引擎組態，存進評測結果裡，事後看得出分數是在什麼組態下量的。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EngineConfig {
    /// 顯示用名稱；省略時用組態檔路徑。
    #[serde(default)]
    pub name: String,
    /// 基礎詞庫檔；省略時用命令列的 `--dict`（預設 `data/base.dict`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dict: Option<String>,
    /// 主題詞庫檔，依序疊在基礎模型之上、使用者層之下（GLOSSARY「主題詞庫」）：先列的在下面，
    /// 後列的同音詞排在前面。格式見 `docs/phrase-packs.md`，評測期間唯讀。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub packs: Vec<String>,
    /// 使用者層的狀態：`ime-learn` 格式的使用者詞庫檔。評測期間唯讀，每一句都從同一個狀態開始。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_dict: Option<String>,
    /// 每句的周邊文字檔（格式見模組說明）；省略時每一句都沒有周邊文字。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surrounding: Option<String>,
}

impl EngineConfig {
    /// 讀取組態檔；`name` 省略時填入檔案路徑。
    pub fn load(path: &str) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        let mut config = Self::parse(&text).map_err(|e| format!("{path}: {e}"))?;
        if config.name.is_empty() {
            config.name = path.to_owned();
        }
        Ok(config)
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|e| e.to_string())
    }

    /// 這份組態用的基礎詞庫：組態裡有寫就用組態的，否則用 `fallback`（命令列的 `--dict`）。
    pub fn dict_path<'a>(&'a self, fallback: &'a str) -> &'a str {
        self.dict.as_deref().unwrap_or(fallback)
    }

    /// 載入基礎詞庫以外要掛上組字狀態機的東西。
    pub fn load_layers(&self) -> Result<Layers, String> {
        // 使用者層也佔一層；超過上限時組字狀態機會 panic，所以在這裡先擋下。
        let max_packs = ime_core::user_dict::MAX_LAYERS - 1;
        if self.packs.len() > max_packs {
            return Err(format!(
                "組態 {}：最多 {max_packs} 個主題詞庫，指定了 {} 個",
                self.name,
                self.packs.len()
            ));
        }
        let packs = self
            .packs
            .iter()
            .map(|path| load_layer_file(path))
            .collect::<Result<_, _>>()?;
        let user = self.user_dict.as_deref().map(load_layer_file).transpose()?;
        let surrounding = match &self.surrounding {
            Some(path) => load_surrounding(path)?,
            None => HashMap::new(),
        };
        Ok(Layers {
            packs,
            user,
            surrounding,
            reranker: None,
        })
    }
}

/// 讀每句的周邊文字檔：句子編號 → 游標前的文字。
fn load_surrounding(path: &str) -> Result<HashMap<String, String>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let mut map = HashMap::new();
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let error = |message: &str| format!("{path}: line {}: {message}", i + 1);
        let (id, before) = line
            .split_once('\t')
            .ok_or_else(|| error("expected id<TAB>text"))?;
        if map.insert(id.to_owned(), before.to_owned()).is_some() {
            return Err(error(&format!("duplicate id {id}")));
        }
    }
    Ok(map)
}

/// 讀一個主題詞庫或使用者層檔（兩者目前都用 `ime-learn` 的使用者詞庫格式，ADR 0012）。
fn load_layer_file(path: &str) -> Result<Arc<UserDictData>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let data = ime_learn::parse_user_dict_bytes(&bytes).map_err(|e| format!("{path}: {e}"))?;
    Ok(Arc::new(data))
}

/// 組態載入後、基礎詞庫以外要掛上組字狀態機的東西。預設值什麼都不掛。
///
/// 由 [`crate::run::type_sentence`] 依序交給組字狀態機：基礎模型 → 主題詞庫 → 使用者層。
#[derive(Debug, Clone, Default)]
pub struct Layers {
    /// 主題詞庫，由下而上（組態裡先列的在下面）。
    pub packs: Vec<Arc<UserDictData>>,
    /// 使用者層的快照；`None` 等於空的使用者層（`Composer::new` 的預設）。
    pub user: Option<Arc<UserDictData>>,
    /// 句子編號 → 周邊文字；沒有列出的句子沒有周邊文字。
    pub surrounding: HashMap<String, String>,
    /// 重排器；`None` 等於不重排（`Composer::new` 的預設）。
    pub reranker: Option<Arc<dyn Reranker>>,
}

impl Layers {
    /// 周邊文字檔裡有幾個編號對不上 `sentences`；多半是檔案拿錯或編號打錯。
    pub fn unknown_surrounding_ids(&self, sentences: &[Sentence]) -> usize {
        let known: HashSet<&str> = sentences.iter().map(|s| s.id.as_str()).collect();
        self.surrounding
            .keys()
            .filter(|id| !known.contains(id.as_str()))
            .count()
    }
}

/// 評測用的唯讀使用者層：組字狀態機看得到快照，但寫入一律忽略，
/// 所以每一句都從組態指定的同一個狀態開始，評測順序不影響結果。
#[derive(Debug)]
pub(crate) struct FrozenUserDict(pub(crate) Arc<UserDictData>);

impl UserDict for FrozenUserDict {
    fn snapshot(&self) -> Arc<UserDictData> {
        Arc::clone(&self.0)
    }

    fn add_phrase(&self, _syllables: &[Syllable], _text: &str) -> bool {
        false
    }

    fn remove_phrase(&self, _syllables: &[Syllable], _text: &str) -> bool {
        false
    }

    fn hide_phrase(&self, _syllables: &[Syllable], _text: &str) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_config_is_the_default() {
        assert_eq!(EngineConfig::parse("{}").unwrap(), EngineConfig::default());
        let layers = EngineConfig::default().load_layers().unwrap();
        assert!(layers.user.is_none());
        assert!(layers.packs.is_empty());
    }

    #[test]
    fn unknown_fields_are_rejected() {
        let err = EngineConfig::parse(r#"{"user_dictt": "x.txt"}"#).unwrap_err();
        assert!(err.contains("user_dictt"), "{err}");
    }

    #[test]
    fn config_dict_overrides_command_line() {
        let c = EngineConfig::parse(r#"{"dict": "other.dict"}"#).unwrap();
        assert_eq!(c.dict_path("data/base.dict"), "other.dict");
        assert_eq!(
            EngineConfig::default().dict_path("data/base.dict"),
            "data/base.dict"
        );
    }

    fn temp_file(tag: &str, text: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("ime-bench-{tag}-{}.txt", std::process::id()));
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn packs_load_in_listed_order() {
        let anime = temp_file("pack-anime", "坂本 ㄅㄢˇ ㄅㄣˇ\n");
        let places = temp_file("pack-places", "阪本 ㄅㄢˇ ㄅㄣˇ\n");
        let c = EngineConfig {
            packs: vec![anime.display().to_string(), places.display().to_string()],
            ..Default::default()
        };
        let layers = c.load_layers();
        std::fs::remove_file(&anime).unwrap();
        std::fs::remove_file(&places).unwrap();
        let layers = layers.unwrap();
        let banben: Vec<Syllable> = vec!["ㄅㄢˇ".parse().unwrap(), "ㄅㄣˇ".parse().unwrap()];
        let words: Vec<&str> = layers
            .packs
            .iter()
            .map(|p| p.phrases(&banben)[0].as_str())
            .collect();
        assert_eq!(words, ["坂本", "阪本"], "bottom pack first");
        assert!(layers.user.is_none());
    }

    #[test]
    fn too_many_packs_is_an_error_not_a_panic() {
        let c = EngineConfig {
            packs: vec!["x.txt".into(); ime_core::user_dict::MAX_LAYERS],
            ..Default::default()
        };
        let err = c.load_layers().unwrap_err();
        assert!(err.contains("最多"), "{err}");
    }

    #[test]
    fn missing_or_corrupt_pack_is_an_error() {
        let c = EngineConfig {
            packs: vec!["does/not/exist.txt".into()],
            ..Default::default()
        };
        let err = c.load_layers().unwrap_err();
        assert!(err.contains("does/not/exist.txt"), "{err}");

        let bad = temp_file("pack-bad", "坂本 ban3 ben3\n");
        let c = EngineConfig {
            packs: vec![bad.display().to_string()],
            ..Default::default()
        };
        let err = c.load_layers();
        std::fs::remove_file(&bad).unwrap();
        assert!(err.is_err(), "a corrupt pack must not load silently");
    }

    #[test]
    fn loads_user_layer_from_file() {
        let path = std::env::temp_dir().join(format!("ime-bench-user-{}.txt", std::process::id()));
        std::fs::write(&path, "市 ㄕˋ\n-是 ㄕˋ\n").unwrap();
        let c = EngineConfig {
            user_dict: Some(path.display().to_string()),
            ..Default::default()
        };
        let layers = c.load_layers();
        std::fs::remove_file(&path).unwrap();
        let user = layers.unwrap().user.expect("user layer");
        let shi: Vec<Syllable> = vec!["ㄕˋ".parse().unwrap()];
        assert_eq!(user.phrases(&shi), ["市"]);
        assert!(user.is_hidden(&shi, "是"));
    }

    #[test]
    fn loads_surrounding_text_per_sentence() {
        let load = |tag: &str, text: &str| {
            let path = temp_file(tag, text);
            let c = EngineConfig {
                surrounding: Some(path.display().to_string()),
                ..Default::default()
            };
            let layers = c.load_layers();
            std::fs::remove_file(&path).unwrap();
            layers
        };
        let layers = load("surrounding", "# 說明\n\na\t昨天下雨，\nb\t\n").unwrap();
        assert_eq!(layers.surrounding["a"], "昨天下雨，");
        assert_eq!(layers.surrounding["b"], "");
        assert_eq!(layers.surrounding.len(), 2);
        let sentences = ime_core::gold::parse("a\tauto\t是\tㄕˋ\ttest").unwrap();
        assert_eq!(layers.unknown_surrounding_ids(&sentences), 1, "b");
        assert!(load("surrounding-tab", "a 昨天\n").is_err());
        let err = load("surrounding-dup", "a\t一\na\t二\n").unwrap_err();
        assert!(err.contains("line 2"), "{err}");
    }

    #[test]
    fn missing_user_dict_is_an_error() {
        let c = EngineConfig {
            user_dict: Some("does/not/exist.txt".into()),
            ..Default::default()
        };
        assert!(c.load_layers().is_err());
    }
}
