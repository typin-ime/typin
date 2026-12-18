//! ARPA 語言模型檔的串流讀取，只取 1-gram 與 2-gram 的對數機率（忽略 backoff 權重）。

use std::io::{self, BufRead};

/// 一筆 n-gram：對數機率（log10）與詞。
#[derive(Debug, Clone, PartialEq)]
pub struct Ngram {
    pub log_prob: f32,
    pub words: Vec<String>,
}

/// 依序讀出 `order` 階（1 或 2）的所有 n-gram，交給 `f` 處理。
pub fn for_each(reader: impl BufRead, order: usize, mut f: impl FnMut(Ngram)) -> io::Result<()> {
    let header = format!("\\{order}-grams:");
    let mut inside = false;
    for line in reader.lines() {
        let line = line?;
        let line = line.trim();
        if line.starts_with('\\') {
            inside = line == header;
            continue;
        }
        if !inside || line.is_empty() {
            continue;
        }
        let mut fields = line.split_whitespace();
        let Some(log_prob) = fields.next().and_then(|p| p.parse().ok()) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("bad ARPA line: {line}"),
            ));
        };
        let words: Vec<String> = fields.take(order).map(str::to_owned).collect();
        if words.len() == order {
            f(Ngram { log_prob, words });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\\data\\\nngram 1=2\nngram 2=1\n\n\\1-grams:\n-2.5 你\n-2.4 好 -0.1\n\n\\2-grams:\n-0.3 你 好\n\n\\end\\\n";

    fn collect(order: usize) -> Vec<Ngram> {
        let mut out = Vec::new();
        for_each(SAMPLE.as_bytes(), order, |n| out.push(n)).unwrap();
        out
    }

    #[test]
    fn reads_unigrams_ignoring_backoff() {
        let unigrams = collect(1);
        assert_eq!(unigrams.len(), 2);
        assert_eq!(unigrams[1].words, ["好"]);
        assert_eq!(unigrams[1].log_prob, -2.4);
    }

    #[test]
    fn reads_bigrams() {
        let bigrams = collect(2);
        assert_eq!(
            bigrams,
            [Ngram {
                log_prob: -0.3,
                words: vec!["你".into(), "好".into()]
            }]
        );
    }

    #[test]
    fn rejects_malformed_lines() {
        let bad = "\\1-grams:\nnot-a-number 你\n";
        assert!(for_each(bad.as_bytes(), 1, |_| {}).is_err());
    }
}
