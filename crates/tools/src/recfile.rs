//! 極簡的 GNU recfile 讀取器，只支援新酷音 v4 詞庫用到的部分。
//!
//! 記錄以空行分隔；每行是 `欄位: 值`；`+ ` 開頭的行接續上一個欄位；
//! `#` 開頭是註解；`%` 開頭是型別宣告，直接略過。

/// 一筆記錄：依出現順序排列的（欄位, 值）。
pub type Record = Vec<(String, String)>;

pub fn parse(text: &str) -> Vec<Record> {
    let mut records = Vec::new();
    let mut current: Record = Vec::new();
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            if !current.is_empty() {
                records.push(std::mem::take(&mut current));
            }
        } else if line.starts_with('#') || line.starts_with('%') {
            continue;
        } else if let Some(rest) = line.strip_prefix('+') {
            if let Some((_, value)) = current.last_mut() {
                value.push('\n');
                value.push_str(rest.strip_prefix(' ').unwrap_or(rest));
            }
        } else if let Some((key, value)) = line.split_once(':') {
            current.push((key.to_owned(), value.trim_start().to_owned()));
        }
    }
    if !current.is_empty() {
        records.push(current);
    }
    records
}

/// 記錄中第一個名為 `key` 的欄位值。
pub fn get<'a>(record: &'a Record, key: &str) -> Option<&'a str> {
    record
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_records_comments_and_continuations() {
        let text = "%rec: Lexicon\n%doc: first\n+ second\n\n# comment\nF: 你好\nZ: ㄋㄧˇ ㄏㄠˇ\n\n\nF: 好\nZ: ㄏㄠˋ\nV: secondary\n";
        let records = parse(text);
        assert_eq!(records.len(), 2);
        assert_eq!(get(&records[0], "F"), Some("你好"));
        assert_eq!(get(&records[0], "Z"), Some("ㄋㄧˇ ㄏㄠˇ"));
        assert_eq!(get(&records[1], "V"), Some("secondary"));
        assert_eq!(get(&records[1], "P"), None);
    }

    #[test]
    fn continuation_lines_join_with_newline() {
        let records = parse("Doc: a\n+ b\n");
        assert_eq!(get(&records[0], "Doc"), Some("a\nb"));
    }
}
