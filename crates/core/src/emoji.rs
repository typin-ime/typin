//! 用中文關鍵字找表情符號與顏文字。
//!
//! 資料是兩個 UTF-8 純文字檔，以 `#` 開頭的列與空白列會被忽略：
//!
//! - 表情符號：`<表情>\t<名稱>\t<以空白分隔的關鍵字>`，常用的在前。
//! - 精選：`<以空白分隔的關鍵字>\t<表情或顏文字>\t<表情或顏文字>…`，照列出的順序排在最前面。

use std::collections::{HashMap, HashSet};

use crate::symbols::SymbolError;

/// 一個關鍵字最多列幾個：五頁。
const MAX_FOUND: usize = 50;

/// 找到的一個表情符號或顏文字。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expression {
    pub text: String,
    /// 給螢幕報讀的名稱；顏文字沒有名稱，是「顏文字」加序號。
    pub name: String,
}

#[derive(Debug, Clone)]
struct Emoji {
    text: String,
    name: String,
    keywords: Vec<String>,
}

/// 表情資料；未載入資料檔時為空，什麼都找不到。
#[derive(Debug, Clone, Default)]
pub struct EmojiTable {
    emoji: Vec<Emoji>,
    picks: HashMap<String, Vec<String>>,
}

/// 去掉註解與空白列，附上行號（1 起算）。
fn rows(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let lines = text.lines().enumerate().map(|(i, line)| (i + 1, line));
    lines.filter(|(_, line)| !line.trim().is_empty() && !line.starts_with('#'))
}

impl EmojiTable {
    /// `emoji` 是表情符號檔，`picks` 是精選檔的內容。
    pub fn parse(emoji: &str, picks: &str) -> Result<Self, SymbolError> {
        let mut table = Self::default();
        for (line, row) in rows(emoji) {
            let columns: Vec<&str> = row.split('\t').map(str::trim).collect();
            let [text, name, keywords] = columns[..] else {
                return Err(SymbolError {
                    line,
                    message: "expected 3 tab-separated columns".into(),
                });
            };
            if text.is_empty() || name.is_empty() {
                return Err(SymbolError {
                    line,
                    message: "missing emoji or name".into(),
                });
            }
            table.emoji.push(Emoji {
                text: text.to_owned(),
                name: name.to_owned(),
                keywords: keywords.split_whitespace().map(str::to_owned).collect(),
            });
        }
        for (line, row) in rows(picks) {
            let mut columns = row.split('\t').map(str::trim);
            let keywords = columns.next().unwrap_or_default();
            let texts: Vec<String> = columns
                .filter(|t| !t.is_empty())
                .map(str::to_owned)
                .collect();
            if keywords.is_empty() || texts.is_empty() {
                return Err(SymbolError {
                    line,
                    message: "expected keywords and at least one emoji".into(),
                });
            }
            for keyword in keywords.split_whitespace() {
                let picks = table.picks.entry(keyword.to_owned()).or_default();
                picks.extend(texts.iter().cloned());
            }
        }
        Ok(table)
    }

    /// 關鍵字 `keyword` 的表情：精選在前，再來是關鍵字完全相同的，最後是以它開頭或結尾的
    /// （「笑」找得到「大笑」「笑臉」）。
    pub fn find(&self, keyword: &str) -> Vec<Expression> {
        if keyword.is_empty() {
            return Vec::new();
        }
        let matching = |same: bool| {
            self.emoji.iter().filter(move |e| {
                e.keywords.iter().any(|k| {
                    if same {
                        k == keyword
                    } else {
                        k.starts_with(keyword) || k.ends_with(keyword)
                    }
                })
            })
        };
        let picks = self.picks.get(keyword).into_iter().flatten();
        let mut seen = HashSet::new();
        let texts: Vec<&str> = picks
            .map(String::as_str)
            .chain(matching(true).map(|e| e.text.as_str()))
            .chain(matching(false).map(|e| e.text.as_str()))
            .filter(|t| seen.insert(*t))
            .take(MAX_FOUND)
            .collect();
        let mut kaomoji = 0;
        let expression = |text: &str| Expression {
            text: text.to_owned(),
            name: match self.emoji.iter().find(|e| e.text == text) {
                Some(e) => e.name.clone(),
                None => {
                    kaomoji += 1;
                    format!("顏文字 {kaomoji}")
                }
            },
        };
        texts.into_iter().map(expression).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_lines_are_errors_with_their_line_number() {
        let line = |emoji, picks| EmojiTable::parse(emoji, picks).unwrap_err().line;
        assert_eq!(line("# 註解\n😀\t笑臉\n", ""), 2);
        assert_eq!(line("😀\t\t笑\n", ""), 1);
        assert_eq!(line("", "\n笑\n"), 2);
        assert_eq!(line("", "\t😀\n"), 1);
    }
}
