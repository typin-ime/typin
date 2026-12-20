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
//!   "packs": [],
//!   "user_dict": "data/bench/user-after-a-month.txt"
//! }
//! ```
//!
//! 之後的選項（容錯開關、是否讀周邊文字等）在功能完成時以新欄位加入；
//! 每句的周邊文字屬於評測句本身（上下文評測集），不放在組態裡。

use ime_core::{Syllable, UserDict, UserDictData};
use serde::{Deserialize, Serialize};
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
    /// 詞包，依序疊在基礎模型之上、使用者層之下（GLOSSARY「詞包」）。
    /// 詞庫分層完成前只能是空的。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub packs: Vec<String>,
    /// 使用者層的狀態：`ime-learn` 格式的使用者詞庫檔。評測期間唯讀，每一句都從同一個狀態開始。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_dict: Option<String>,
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
        if !self.packs.is_empty() {
            return Err(format!(
                "組態 {}：詞包要等詞庫分層完成才能掛上（packs = {:?}）",
                self.name, self.packs
            ));
        }
        let user = match &self.user_dict {
            None => None,
            Some(path) => {
                let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
                let data =
                    ime_learn::parse_user_dict_bytes(&bytes).map_err(|e| format!("{path}: {e}"))?;
                Some(Arc::new(data))
            }
        };
        Ok(Layers { user })
    }
}

/// 組態載入後、基礎詞庫以外要掛上組字狀態機的東西。預設值什麼都不掛。
///
/// 詞庫分層完成後，詞包在這裡多一個欄位，由 [`crate::run::type_sentence`] 交給組字狀態機。
#[derive(Debug, Clone, Default)]
pub struct Layers {
    /// 使用者層的快照；`None` 等於空的使用者層（`Composer::new` 的預設）。
    pub user: Option<Arc<UserDictData>>,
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

    #[test]
    fn packs_wait_for_layer_stack() {
        let c = EngineConfig::parse(r#"{"name": "全部詞包", "packs": ["anime"]}"#).unwrap();
        let err = c.load_layers().unwrap_err();
        assert!(err.contains("#52"), "{err}");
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
    fn missing_user_dict_is_an_error() {
        let c = EngineConfig {
            user_dict: Some("does/not/exist.txt".into()),
            ..Default::default()
        };
        assert!(c.load_layers().is_err());
    }
}
