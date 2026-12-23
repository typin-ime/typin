//! 評測句檔的格式（`gold/README.md` 有完整說明）。
//!
//! 每行一句，欄位以 Tab 分隔，依序為 `id`、`status`、`text`、`zhuyin`、`source`、`note`、`surrounding`：
//!
//! - `status`：`verified`（人工校對，屬於黃金集）或 `auto`（自動標註集）
//! - `text`：只含漢字，一字一音節
//! - `zhuyin`：以空白分隔的音節，數量與 `text` 的字數相同
//! - `note`：可省略
//! - `surrounding`：可省略；打這一句之前游標前已有的文字（GLOSSARY「周邊文字」），上下文評測集才有
//!
//! 空行與 `#` 開頭的行略過。

use crate::syllable::Syllable;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Status {
    /// 人工校對過音節，屬於黃金集。
    Verified,
    /// 由 G2P 自動標註，只看趨勢。
    Auto,
}

impl Status {
    pub const fn as_str(self) -> &'static str {
        match self {
            Status::Verified => "verified",
            Status::Auto => "auto",
        }
    }
}

impl std::str::FromStr for Status {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "verified" => Ok(Status::Verified),
            "auto" => Ok(Status::Auto),
            other => Err(format!("unknown status {other:?}")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sentence {
    pub id: String,
    pub status: Status,
    pub text: String,
    pub syllables: Vec<Syllable>,
    pub source: String,
    pub note: String,
    /// 周邊文字；空字串表示沒有。
    pub surrounding: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for ParseError {}

impl fmt::Display for Sentence {
    /// 寫成檔案中的一行（不含換行）。
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let zhuyin: Vec<String> = self.syllables.iter().map(Syllable::to_string).collect();
        write!(
            f,
            "{}\t{}\t{}\t{}\t{}",
            self.id,
            self.status.as_str(),
            self.text,
            zhuyin.join(" "),
            self.source
        )?;
        if !self.note.is_empty() || !self.surrounding.is_empty() {
            write!(f, "\t{}", self.note)?;
        }
        if !self.surrounding.is_empty() {
            write!(f, "\t{}", self.surrounding)?;
        }
        Ok(())
    }
}

/// 解析整個檔案。
pub fn parse(text: &str) -> Result<Vec<Sentence>, ParseError> {
    let mut sentences = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let error = |message: String| ParseError {
            line: i + 1,
            message,
        };
        let fields: Vec<&str> = line.split('\t').collect();
        if !(5..=7).contains(&fields.len()) {
            return Err(error(format!(
                "expected 5 to 7 fields, got {}",
                fields.len()
            )));
        }
        let status = fields[1].parse().map_err(error)?;
        let syllables = fields[3]
            .split_whitespace()
            .map(|s| s.parse().map_err(|e| error(format!("{s}: {e}"))))
            .collect::<Result<Vec<Syllable>, _>>()?;
        let chars = fields[2].chars().count();
        if chars == 0 || chars != syllables.len() {
            return Err(error(format!(
                "{chars} characters but {} syllables",
                syllables.len()
            )));
        }
        sentences.push(Sentence {
            id: fields[0].to_owned(),
            status,
            text: fields[2].to_owned(),
            syllables,
            source: fields[4].to_owned(),
            note: fields.get(5).copied().unwrap_or("").to_owned(),
            surrounding: fields.get(6).copied().unwrap_or("").to_owned(),
        });
    }
    Ok(sentences)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats_round_trip() {
        let file = "# comment\n\ng-1\tverified\t版本\tㄅㄢˇ ㄅㄣˇ\tmanual\t教育部辭典查證\ncv-2\tauto\t你好\tㄋㄧˇ ㄏㄠˇ\tcommonvoice\n";
        let sentences = parse(file).unwrap();
        assert_eq!(sentences.len(), 2);
        assert_eq!(sentences[0].status, Status::Verified);
        assert_eq!(sentences[0].note, "教育部辭典查證");
        assert_eq!(sentences[1].syllables.len(), 2);
        let lines: Vec<String> = sentences.iter().map(Sentence::to_string).collect();
        assert_eq!(
            lines.join("\n") + "\n",
            file.lines().skip(2).collect::<Vec<_>>().join("\n") + "\n"
        );
    }

    #[test]
    fn surrounding_text_is_an_optional_last_field() {
        let file = "a\tauto\t你好\tㄋㄧˇ ㄏㄠˇ\tsrc\t\t他走進門。\nb\tauto\t你好\tㄋㄧˇ ㄏㄠˇ\tsrc\t備註\t她說，\nc\tauto\t你好\tㄋㄧˇ ㄏㄠˇ\tsrc";
        let sentences = parse(file).unwrap();
        let fields: Vec<_> = sentences
            .iter()
            .map(|s| (s.note.as_str(), s.surrounding.as_str()))
            .collect();
        assert_eq!(fields, [("", "他走進門。"), ("備註", "她說，"), ("", "")]);
        let lines: Vec<String> = sentences.iter().map(Sentence::to_string).collect();
        assert_eq!(lines.join("\n"), file);
        assert!(parse(&format!("{}\t多一欄", lines[0])).is_err());
    }

    #[test]
    fn rejects_mismatched_lengths_and_bad_fields() {
        assert!(parse("a\tauto\t你好\tㄋㄧˇ\tsrc").is_err());
        assert!(parse("a\tmaybe\t你\tㄋㄧˇ\tsrc").is_err());
        assert!(parse("a\tauto\t你").is_err());
        let err = parse("\n\na\tauto\t你\tㄋㄧˇ ㄏㄠˇ\tsrc").unwrap_err();
        assert_eq!(err.line, 3);
    }
}
