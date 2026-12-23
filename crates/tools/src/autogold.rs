//! 從開放授權語料產生自動標註集（ADR 0008、0009）。
//!
//! 每行語料在非漢字處切成子句，保留 2–40 字的子句、全域去重，再以 [`G2p`] 標註。
//! 句子編號取文字的雜湊，語料或 G2P 改變時，同一句的編號不變，方便比較前後兩次評測。

use crate::g2p::{G2p, han_clauses};
use ime_core::composer::MAX_SYLLABLES;
use ime_core::gold::{Sentence, Status};
use std::collections::HashSet;

/// 子句的最短字數；單字句沒有選字可言。
pub const MIN_CHARS: usize = 2;

#[derive(Debug, Default, Clone)]
pub struct Report {
    pub lines: usize,
    pub clauses: usize,
    /// 太短、太長或重複而略過的子句。
    pub skipped_length_or_duplicate: usize,
    /// 含詞典沒有的字而略過的子句。
    pub skipped_unknown_chars: usize,
    pub written: usize,
    /// 至少含一個讀音有歧義之詞的句子數。
    pub with_ambiguous_words: usize,
}

/// 把語料逐行轉成評測句。`prefix` 是編號前綴，`source` 寫進每句的來源欄位。
pub fn build<'a>(
    g2p: &G2p,
    lines: impl IntoIterator<Item = &'a str>,
    prefix: &str,
    source: &str,
    seen: &mut HashSet<String>,
    report: &mut Report,
) -> Vec<Sentence> {
    let mut sentences = Vec::new();
    for line in lines {
        report.lines += 1;
        for clause in han_clauses(line) {
            report.clauses += 1;
            let chars = clause.chars().count();
            if !(MIN_CHARS..=MAX_SYLLABLES).contains(&chars) || !seen.insert(clause.to_owned()) {
                report.skipped_length_or_duplicate += 1;
                continue;
            }
            let Some(labeled) = g2p.label(clause) else {
                report.skipped_unknown_chars += 1;
                continue;
            };
            report.written += 1;
            report.with_ambiguous_words += usize::from(labeled.ambiguous_words > 0);
            sentences.push(Sentence {
                id: format!("{prefix}-{:012x}", fnv1a(clause) >> 16),
                status: Status::Auto,
                text: clause.to_owned(),
                syllables: labeled.syllables,
                source: source.to_owned(),
                note: String::new(),
                surrounding: String::new(),
            });
        }
    }
    sentences
}

/// 64 位元 FNV-1a，用來產生穩定的句子編號。
pub(crate) fn fnv1a(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::libchewing::RawEntry;
    use ime_core::Variant;
    use std::collections::HashMap;

    fn g2p() -> G2p {
        let entries: Vec<RawEntry> = [("你", "ㄋㄧˇ"), ("好", "ㄏㄠˇ"), ("嗎", "ㄇㄚ˙")]
            .into_iter()
            .map(|(t, z)| RawEntry {
                text: t.into(),
                syllables: vec![z.parse().unwrap()],
                variant: Variant::Primary,
            })
            .collect();
        G2p::new(&entries, &HashMap::new(), -5.0)
    }

    #[test]
    fn splits_filters_dedupes_and_labels() {
        let mut seen = HashSet::new();
        let mut report = Report::default();
        let lines = ["你好嗎？你好！", "好", "你好，誰好"];
        let out = build(&g2p(), lines, "cv", "test", &mut seen, &mut report);
        let texts: Vec<_> = out.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(texts, ["你好嗎", "你好"]);
        assert_eq!(report.lines, 3);
        assert_eq!(report.clauses, 5);
        assert_eq!(
            report.skipped_length_or_duplicate, 2,
            "好 too short, 你好 duplicate"
        );
        assert_eq!(report.skipped_unknown_chars, 1, "誰好");
        assert_eq!(out[0].syllables.len(), 3);
        assert!(out[0].id.starts_with("cv-"));
    }

    #[test]
    fn ids_are_stable() {
        let mut report = Report::default();
        let a = build(
            &g2p(),
            ["你好"],
            "cv",
            "t",
            &mut HashSet::new(),
            &mut report,
        );
        let b = build(
            &g2p(),
            ["嗎，你好"],
            "cv",
            "t",
            &mut HashSet::new(),
            &mut report,
        );
        assert_eq!(a[0].id, b[0].id);
    }
}
