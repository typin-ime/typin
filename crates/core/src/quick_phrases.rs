//! 快速片語：打出關鍵詞，候選裡就有使用者自己設定的長文字。
//!
//! 檔案格式（UTF-8）：一行一個，`<關鍵詞><空白或 Tab><內容>`；內容裡的 `\n` 是換行、`\\` 是反斜線。
//! 同一個關鍵詞可以寫好幾行。以 `#` 開頭的列、空白列與看不懂的列會被忽略。

use crate::decoder::MAX_WORD_SYLLABLES;

/// 同一個關鍵詞在候選裡最多出現幾個（mockup `feat-*`）。
pub const MAX_PER_KEYWORD: usize = 3;
/// 內容最多幾個字：它會整個放進組字區。
pub const MAX_CONTENT_CHARS: usize = 1000;

/// 一個快速片語。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickPhrase {
    pub keyword: String,
    pub content: String,
}

/// 為什麼不能當快速片語。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidPhrase {
    /// 關鍵詞是空的、有空白、以 `#` 開頭，或超過 [`MAX_WORD_SYLLABLES`] 個字。
    Keyword,
    /// 內容是空的。
    Empty,
    /// 內容超過 [`MAX_CONTENT_CHARS`] 個字。
    TooLong,
}

impl QuickPhrase {
    /// 前後的空白不算；換行一律是 `\n`，其他控制字元（例如 Tab）換成空格。
    pub fn new(keyword: &str, content: &str) -> Result<Self, InvalidPhrase> {
        let keyword = keyword.trim();
        if keyword.is_empty()
            || keyword.starts_with('#')
            || keyword.contains(|c: char| c.is_whitespace() || c.is_control())
            || keyword.chars().count() > MAX_WORD_SYLLABLES
        {
            return Err(InvalidPhrase::Keyword);
        }
        let content: String = content
            .trim()
            .replace("\r\n", "\n")
            .chars()
            .map(|c| match c {
                '\n' | '\r' | '\u{2028}' | '\u{2029}' => '\n',
                c if c.is_control() => ' ',
                c => c,
            })
            .collect();
        if content.is_empty() {
            return Err(InvalidPhrase::Empty);
        }
        if content.chars().count() > MAX_CONTENT_CHARS {
            return Err(InvalidPhrase::TooLong);
        }
        Ok(Self {
            keyword: keyword.to_owned(),
            content,
        })
    }

    /// 解析檔案的一行；註解、空白與看不懂的列是 `None`。
    pub fn parse_line(line: &str) -> Option<Self> {
        let (keyword, content) = line.trim().split_once(char::is_whitespace)?;
        let mut unescaped = String::new();
        let mut chars = content.chars();
        while let Some(c) = chars.next() {
            if c != '\\' {
                unescaped.push(c);
                continue;
            }
            match chars.next() {
                Some('n') => unescaped.push('\n'),
                Some('\\') => unescaped.push('\\'),
                // 不認得的寫法（例如 `C:\Users`）照原樣。
                other => {
                    unescaped.push('\\');
                    unescaped.extend(other);
                }
            }
        }
        Self::new(keyword, &unescaped).ok()
    }

    /// 寫成檔案的一行，不含行尾；[`parse_line`](Self::parse_line) 的相反。
    pub fn to_line(&self) -> String {
        let content = self.content.replace('\\', "\\\\").replace('\n', "\\n");
        format!("{}\t{content}", self.keyword)
    }
}

/// 使用者的所有快速片語，照檔案裡的順序。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuickPhrases(Vec<QuickPhrase>);

impl QuickPhrases {
    pub fn parse(text: &str) -> Self {
        let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
        Self(text.lines().filter_map(QuickPhrase::parse_line).collect())
    }

    pub fn iter(&self) -> impl Iterator<Item = &QuickPhrase> {
        self.0.iter()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// 關鍵詞 `keyword` 的內容，最多 [`MAX_PER_KEYWORD`] 個；英文字母不分大小寫。
    pub fn find<'a>(&'a self, keyword: &'a str) -> impl Iterator<Item = &'a QuickPhrase> {
        let same = |p: &&QuickPhrase| p.keyword.eq_ignore_ascii_case(keyword);
        self.0.iter().filter(same).take(MAX_PER_KEYWORD)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hand_written_file_keeps_what_it_can() {
        let text = "\u{FEFF}# 註解\n\n地址 110 臺北市  1 號\n簽名\t王小明\\n敬上\n只有關鍵詞\n路徑 C:\\Users\\\\新增\n";
        let phrases = QuickPhrases::parse(text);
        let all: Vec<(&str, &str)> = phrases
            .iter()
            .map(|p| (p.keyword.as_str(), p.content.as_str()))
            .collect();
        assert_eq!(
            all,
            [
                ("地址", "110 臺北市  1 號"),
                ("簽名", "王小明\n敬上"),
                ("路徑", "C:\\Users\\新增"),
            ]
        );
    }

    #[test]
    fn a_line_reads_back_as_written() {
        for content in ["一行", "兩\n行", "C:\\new\\路徑", "a\r\nb"] {
            let phrase = QuickPhrase::new("詞", content).unwrap();
            assert_eq!(QuickPhrase::parse_line(&phrase.to_line()), Some(phrase));
        }
    }

    #[test]
    fn unusable_phrases_say_why() {
        for keyword in ["", "兩 字", "#註解", "一二三四五六七八九十一"] {
            assert_eq!(
                QuickPhrase::new(keyword, "內容"),
                Err(InvalidPhrase::Keyword)
            );
        }
        assert_eq!(QuickPhrase::new("詞", " \n "), Err(InvalidPhrase::Empty));
        let long = "長".repeat(MAX_CONTENT_CHARS + 1);
        assert_eq!(QuickPhrase::new("詞", &long), Err(InvalidPhrase::TooLong));
    }
}
