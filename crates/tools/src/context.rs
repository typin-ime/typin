//! 從保留文件順序的語料產生上下文評測集（ADR 0008 再補充）。
//!
//! 語料是每篇一個文字檔、一行一段（`scripts/fetch-context-corpus.py`）。每個評測句是段落中的
//! 一個子句，**周邊文字**是同一段裡它前面的一到兩句，加上本句在它之前的部分，也就是使用者打到
//! 這裡時游標前真正會有的文字。

use crate::autogold::fnv1a;
use crate::g2p::{G2p, is_han};
use ime_core::composer::MAX_SYLLABLES;
use ime_core::gold::{Sentence, Status};
use ime_core::rerank::MAX_SURROUNDING_CHARS;
use std::collections::HashSet;

/// 子句的最短字數；太短的子句常是「例如」「此外」，看不出上下文的效果。
pub const MIN_CHARS: usize = 4;
/// 周邊文字最多往前取幾個完整的句子。
const SENTENCES_BEFORE: usize = 2;

/// 條目清單中的一篇。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Article {
    pub revision: String,
    pub title: String,
}

impl Article {
    /// 評測句的來源欄；標示條目與修訂版本，符合 CC BY-SA 的出處要求。
    pub fn source(&self) -> String {
        format!("zhwiki/{}@{}", self.title, self.revision)
    }
}

/// 讀條目清單：每行「修訂版本、標題、SHA-256」，以 Tab 分隔。雜湊由下載腳本檢查。
pub fn parse_list(text: &str) -> Result<Vec<Article>, String> {
    text.lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty() && !line.starts_with('#'))
        .map(|(i, line)| {
            let mut fields = line.split('\t');
            match (fields.next(), fields.next()) {
                (Some(revision), Some(title))
                    if !title.is_empty() && revision.bytes().all(|b| b.is_ascii_digit()) =>
                {
                    Ok(Article {
                        revision: revision.to_owned(),
                        title: title.to_owned(),
                    })
                }
                _ => Err(format!("line {}: expected revision<TAB>title", i + 1)),
            }
        })
        .collect()
}

#[derive(Debug, Default, Clone)]
pub struct Report {
    /// 長度與位置符合、去重前的子句數。
    pub eligible: usize,
    pub duplicates: usize,
    /// 含詞典沒有的字而略過的子句。
    pub unknown_chars: usize,
}

/// 從一篇文章產生評測句，最多 `limit` 句，依文中順序排列。
///
/// 取哪幾句由文字的雜湊決定，不偏向文章開頭，重跑結果也相同。
pub fn build(
    g2p: &G2p,
    article: &str,
    source: &str,
    limit: usize,
    seen: &mut HashSet<String>,
    report: &mut Report,
) -> Vec<Sentence> {
    let mut candidates: Vec<(usize, &str, &str)> = article
        .lines()
        .flat_map(clauses_with_context)
        .enumerate()
        .map(|(i, (before, clause))| (i, before, clause))
        .collect();
    report.eligible += candidates.len();
    candidates.sort_by_key(|&(i, _, clause)| (fnv1a(clause), i));

    let mut picked = Vec::new();
    for (i, before, clause) in candidates {
        if picked.len() == limit {
            break;
        }
        if seen.contains(clause) {
            report.duplicates += 1;
            continue;
        }
        let Some(labeled) = g2p.label(clause) else {
            report.unknown_chars += 1;
            continue;
        };
        seen.insert(clause.to_owned());
        picked.push((
            i,
            Sentence {
                id: format!("cx-{:012x}", fnv1a(clause) >> 16),
                status: Status::Auto,
                text: clause.to_owned(),
                syllables: labeled.syllables,
                source: source.to_owned(),
                note: String::new(),
                surrounding: before.to_owned(),
            },
        ));
    }
    picked.sort_by_key(|&(i, _)| i);
    picked.into_iter().map(|(_, s)| s).collect()
}

/// 一段文字中可用的子句與它的周邊文字。前面沒有完整句子的（段落第一句）不取。
///
/// 子句的兩側都必須是標點，而且整個子句都是漢字：「於2010年啟用」不會被切成「年啟用」。
fn clauses_with_context(paragraph: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    // 每個句子的起點；最後一個是目前這句。
    let mut sentences = vec![0];
    let mut clause = 0;
    let mut chars = paragraph.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let ends_sentence = matches!(c, '。' | '！' | '？');
        if !ends_sentence && !matches!(c, '，' | '；' | '：') {
            continue;
        }
        let text = &paragraph[clause..i];
        let len = text.chars().count();
        if sentences.len() > 1
            && (MIN_CHARS..=MAX_SYLLABLES).contains(&len)
            && text.chars().all(is_han)
        {
            let first = sentences.len().saturating_sub(SENTENCES_BEFORE + 1);
            out.push((nearest(&paragraph[sentences[first]..clause]), text));
        }
        let mut end = i + c.len_utf8();
        if ends_sentence {
            // 句號後的引號、括號屬於同一句。
            while let Some(&(j, close)) = chars.peek() {
                if !matches!(close, '。' | '！' | '？' | '」' | '』' | '）' | '”') {
                    break;
                }
                end = j + close.len_utf8();
                chars.next();
            }
            sentences.push(end);
        }
        clause = end;
    }
    out
}

/// 和引擎看到的一樣，只留最靠近游標的 [`MAX_SURROUNDING_CHARS`] 個字。
fn nearest(text: &str) -> &str {
    match text.char_indices().rev().nth(MAX_SURROUNDING_CHARS - 1) {
        Some((start, _)) => &text[start..],
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::libchewing::RawEntry;
    use ime_core::Variant;
    use std::collections::HashMap;

    #[test]
    fn surrounding_is_up_to_two_sentences_plus_the_start_of_this_one() {
        let paragraph = "第一句話。第二句話！「第三句話。」他後來說，這是目標句子。";
        let got = clauses_with_context(paragraph);
        assert_eq!(
            got,
            [
                ("第一句話。", "第二句話"),
                ("第二句話！「第三句話。」", "他後來說"),
                ("第二句話！「第三句話。」他後來說，", "這是目標句子"),
            ]
        );
    }

    #[test]
    fn clauses_with_other_characters_or_bad_length_are_not_cut_up() {
        let got =
            clauses_with_context("開場白。於2010年正式啟用，共、兩個車站，此外，沒有標點結尾");
        assert_eq!(got, []);
    }

    #[test]
    fn surrounding_is_no_longer_than_the_engine_reads() {
        let paragraph = format!("{}。目標句子。", "長".repeat(300));
        let got = clauses_with_context(&paragraph);
        assert_eq!(got[0].0.chars().count(), MAX_SURROUNDING_CHARS);
        assert!(got[0].0.ends_with("長。"));
    }

    fn g2p() -> G2p {
        let entries: Vec<RawEntry> = "甲乙丙丁"
            .chars()
            .map(|c| RawEntry {
                text: c.into(),
                syllables: vec!["ㄧ".parse().unwrap()],
                variant: Variant::Primary,
            })
            .collect();
        G2p::new(&entries, &HashMap::new(), -5.0)
    }

    #[test]
    fn picks_a_stable_subset_in_document_order() {
        let article = "甲。甲乙丙丁，乙丙丁甲，丙丁甲乙。\n甲。甲乙丙丁，甲乙丙鑫。";
        let run = |limit| {
            let mut report = Report::default();
            let picked = build(
                &g2p(),
                article,
                "s",
                limit,
                &mut HashSet::new(),
                &mut report,
            );
            (picked, report)
        };
        let (all, report) = run(10);
        let texts: Vec<_> = all.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(texts, ["甲乙丙丁", "乙丙丁甲", "丙丁甲乙"]);
        assert_eq!(all[1].surrounding, "甲。甲乙丙丁，");
        assert_eq!(
            (report.eligible, report.duplicates, report.unknown_chars),
            (5, 1, 1)
        );
        let two = run(2).0;
        assert_eq!(two.len(), 2);
        assert_eq!(two, run(2).0);
        assert!(two.iter().all(|s| all.contains(s)));
    }

    #[test]
    fn list_gives_revision_and_title() {
        let list = "# 說明\n123\t臺北捷運\tabc\n";
        assert_eq!(parse_list(list).unwrap()[0].source(), "zhwiki/臺北捷運@123");
        assert!(parse_list("臺北捷運\t123").is_err());
    }
}
