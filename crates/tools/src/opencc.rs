//! 簡體轉台灣正體：OpenCC `s2tw` 的做法，字典檔在執行時載入（ADR 0002）。
//!
//! 只換字形，不換用語（`s2twp`），因為這裡轉的是名稱。

use std::collections::{HashMap, HashSet};

/// 先以詞組、再以單字做最長匹配（簡 → 繁），最後換成台灣慣用的字形。
pub struct OpenCc {
    phrases: HashMap<String, String>,
    max_chars: usize,
    variants: HashMap<String, String>,
    /// 只在簡體出現的字。
    simplified: HashSet<char>,
}

impl OpenCc {
    /// 參數是 `STPhrases.txt`、`STCharacters.txt` 與 `TWVariants.txt` 的內容。
    pub fn new(phrases: &str, characters: &str, variants: &str) -> Self {
        let traditional: HashSet<&str> = entries(characters).flat_map(|(_, to)| to).collect();
        let simplified = entries(characters)
            .filter(|(from, _)| !traditional.contains(from))
            .filter_map(|(from, _)| from.chars().next())
            .collect();
        let phrases: HashMap<_, _> = first(characters).chain(first(phrases)).collect();
        Self {
            max_chars: phrases.keys().map(|k| k.chars().count()).max().unwrap_or(1),
            phrases,
            variants: first(variants).collect(),
            simplified,
        }
    }

    pub fn convert(&self, text: &str) -> String {
        let chars: Vec<char> = text.chars().collect();
        let mut out = String::with_capacity(text.len());
        let mut start = 0;
        while start < chars.len() {
            let longest = self.max_chars.min(chars.len() - start);
            let hit = (1..=longest).rev().find_map(|n| {
                let piece: String = chars[start..start + n].iter().collect();
                self.phrases.get(&piece).map(|to| (n, to.as_str()))
            });
            match hit {
                Some((n, to)) => {
                    out.push_str(to);
                    start += n;
                }
                None => {
                    out.push(chars[start]);
                    start += 1;
                }
            }
        }
        out.chars()
            .map(|c| {
                let c = c.to_string();
                self.variants.get(&c).cloned().unwrap_or(c)
            })
            .collect()
    }

    /// 含有只在簡體出現的字。
    pub fn has_simplified(&self, text: &str) -> bool {
        text.chars().any(|c| self.simplified.contains(&c))
    }
}

/// 每行 `詞<Tab>對應 對應 ...`；`#` 開頭的行是註解。
fn entries(text: &str) -> impl Iterator<Item = (&str, std::str::SplitWhitespace<'_>)> {
    text.lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once('\t'))
        .map(|(from, to)| (from, to.split_whitespace()))
}

/// 有多個對應時用第一個。
fn first(text: &str) -> impl Iterator<Item = (String, String)> {
    entries(text).filter_map(|(from, mut to)| Some((from.to_owned(), to.next()?.to_owned())))
}
