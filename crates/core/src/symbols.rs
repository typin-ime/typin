//! 符號表資料模型與純文字檔解析。
//!
//! 檔案格式（UTF-8）：每列為 `<分類名>\t<代表符號>\t<以空白分隔的符號清單>`，
//! 以 `#` 開頭的列與空白列會被忽略。代表符號欄位若留空，自動取該分類前三個符號。

use std::fmt;

/// 符號表的一個分類。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolCategory {
    pub name: String,
    /// 分類層露出的 2–3 個代表符號（例如「→←↑」）。
    pub preview: String,
    pub symbols: Vec<String>,
}

/// 兩層符號表資料；未載入資料檔時為空。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SymbolTable {
    categories: Vec<SymbolCategory>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for SymbolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "symbols line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for SymbolError {}

impl SymbolTable {
    pub fn parse(text: &str) -> Result<Self, SymbolError> {
        let mut categories = Vec::new();
        for (i, raw) in text.lines().enumerate() {
            let line = i + 1;
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let mut parts = raw.split('\t');
            let name = parts
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| SymbolError {
                    line,
                    message: "missing category name".into(),
                })?;
            let preview_raw = parts.next().map(str::trim).ok_or_else(|| SymbolError {
                line,
                message: "expected 3 tab-separated columns".into(),
            })?;
            let symbols_raw = parts.next().ok_or_else(|| SymbolError {
                line,
                message: "expected 3 tab-separated columns".into(),
            })?;
            if parts.next().is_some() {
                return Err(SymbolError {
                    line,
                    message: "too many tab-separated columns".into(),
                });
            }
            let symbols: Vec<String> = symbols_raw.split_whitespace().map(str::to_owned).collect();
            if symbols.is_empty() {
                return Err(SymbolError {
                    line,
                    message: format!("category '{name}' has no symbols"),
                });
            }
            let preview = if preview_raw.is_empty() {
                symbols.iter().take(3).map(String::as_str).collect()
            } else {
                preview_raw.to_owned()
            };
            categories.push(SymbolCategory {
                name: name.to_owned(),
                preview,
                symbols,
            });
        }
        Ok(Self { categories })
    }

    pub fn categories(&self) -> &[SymbolCategory] {
        &self.categories
    }

    pub fn is_empty(&self) -> bool {
        self.categories.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bundled_symbols_file_with_required_categories() {
        let text = include_str!("../../../data/symbols.txt");
        let table = SymbolTable::parse(text).unwrap();
        let names: Vec<&str> = table.categories().iter().map(|c| c.name.as_str()).collect();
        for required in ["標點", "括號", "箭頭", "數字", "單位", "數學", "希臘"] {
            assert!(names.contains(&required), "missing category {required}");
        }
        let numbers = table
            .categories()
            .iter()
            .find(|c| c.name == "數字")
            .unwrap();
        assert!(numbers.symbols.iter().any(|s| s == "①"));
        for cat in table.categories() {
            assert!(!cat.preview.is_empty(), "empty preview for {}", cat.name);
            assert!(!cat.symbols.is_empty(), "empty symbols for {}", cat.name);
        }
    }

    #[test]
    fn auto_generates_preview_when_column_is_blank() {
        let table = SymbolTable::parse("箭頭\t\t→ ← ↑ ↓\n").unwrap();
        assert_eq!(table.categories()[0].preview, "→←↑");
        assert_eq!(table.categories()[0].symbols, ["→", "←", "↑", "↓"]);
    }

    #[test]
    fn rejects_malformed_lines() {
        assert!(SymbolTable::parse("bad line without tabs\n").is_err());
        assert!(SymbolTable::parse("空分類\t※\t   \n").is_err());
    }
}
