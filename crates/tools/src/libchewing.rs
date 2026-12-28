//! 把新酷音 v4 詞庫資料（libchewing-data 的 `dict/chewing_v4`）轉成基礎模型詞庫檔。
//!
//! 來源：
//! - `dictionary/*.rec`：詞條（詞形 `F`、注音 `Z`、讀音類別 `V`），LGPL-2.1
//! - `tsi_unigram.arpa`：涵蓋整個詞庫的 unigram，LGPL-2.1
//! - `static_lm.arpa`：以 CC-100 訓練的 unigram＋bigram，CC BY 4.0
//!
//! unigram 優先取 `static_lm.arpa`：它和 bigram 一起訓練，與解碼時的內插相配，而且單字的分數
//! 有分辨力。`tsi_unigram.arpa` 的單字分數幾乎不分高下（「在／再／載」都是 -3.216），
//! 只拿來補語言模型沒收錄的詞（約 3.7 萬個，多為罕用詞；多字詞的尺度與語言模型相近）。
//!
//! bigram 只保留前後兩詞都在詞庫中的組合，因為解碼器只會產生詞庫中的詞。
//!
//! 已知限制（留給解碼器處理）：
//! - unigram 依詞形統計、不分讀音，所以罕用讀音（`Variant::Uncommon`）會沿用常用讀音的分數。
//! - 約三千個詞兩份 unigram 都沒收錄，使用保底分數；解碼器可由較短的詞組合出它們。
//! - 新酷音以 λ = 0.8 內插 bigram 與 unigram（見其 README）；這裡只存原始分數。

use crate::{arpa, recfile};
use ime_core::{DictBuilder, Syllable, Variant};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, BufReader};
use std::path::Path;

/// 語言模型用少見寫法收錄、詞庫卻以常用寫法為主的字：（語言模型的寫法, 常用寫法）。
///
/// `static_lm.arpa` 裡完全沒有「群」，它的次數都記在「羣」上，照抄會讓「羣」排到「群」前面。
/// 這些字的分數改記在常用寫法；少見寫法改用 `tsi_unigram.arpa` 的分數，仍然選得到。
const COMMON_FORMS: [(&str, &str); 4] = [("羣", "群"), ("牀", "床"), ("竈", "灶"), ("糉", "粽")];

/// 來源詞庫沒有的現代常用詞。
const ADDITIONS: &str = include_str!("../lexicon/additions.tsv");
/// 補進來的詞沒有寫分數時的 unigram（log10）：比拆成單字高，比常用的同音詞低。
const ADDITION_LOG_PROB: f32 = -6.0;

/// 讀取補充詞：每行一個詞、注音與可省略的分數。
fn additions() -> impl Iterator<Item = (&'static str, Vec<Syllable>, f32)> {
    ADDITIONS
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| {
            let mut fields = line.split('\t');
            let text = fields.next().expect("詞");
            let zhuyin = fields.next().expect("詞與注音以 Tab 分隔");
            let log_prob = fields
                .next()
                .map_or(ADDITION_LOG_PROB, |s| s.parse().expect("補充詞的分數"));
            let syllables = zhuyin
                .split(' ')
                .map(|s| s.parse().expect("補充詞的注音"))
                .collect();
            (text, syllables, log_prob)
        })
}

/// 語言模型裡的詞在詞庫裡的寫法。
fn common_form(word: &str) -> &str {
    COMMON_FORMS
        .iter()
        .find_map(|&(uncommon, common)| (word == uncommon).then_some(common))
        .unwrap_or(word)
}

/// 轉換結果的統計，寫進 PR 與 NOTICE。
#[derive(Debug, Default, Clone)]
pub struct Report {
    pub lexicon_version: String,
    pub lexicon_license: String,
    /// 寫入的（詞, 讀音）筆數。
    pub entries: usize,
    /// 來源詞庫沒有、由 `lexicon/additions.tsv` 補上的詞數。
    pub added: usize,
    /// 注音無法解析而略過的記錄（例如單獨的聲調符號）。
    pub skipped_records: usize,
    /// 語言模型（static_lm）沒收錄、改用 tsi_unigram 補上的詞數。
    pub filled_from_tsi: usize,
    /// 兩份 unigram 都沒收錄的詞數；這些詞使用 `floor_log_prob`。
    pub missing_unigram: usize,
    /// 缺 unigram 的詞抽樣（排序後前 20 個），方便檢查。
    pub missing_samples: Vec<String>,
    pub floor_log_prob: f32,
    pub bigrams_kept: usize,
    pub bigrams_skipped: usize,
}

pub struct Conversion {
    pub bytes: Vec<u8>,
    pub report: Report,
}

/// 詞庫中的一筆（詞, 讀音），依來源檔案順序排列。
pub struct RawEntry {
    pub text: String,
    pub syllables: Vec<Syllable>,
    pub variant: Variant,
}

/// 讀取 ARPA 檔的 1-gram：詞 → log10 機率。
pub fn read_unigrams(path: &Path) -> io::Result<HashMap<String, f32>> {
    let mut unigrams = HashMap::new();
    let reader = BufReader::new(fs::File::open(path)?);
    arpa::for_each(reader, 1, |n| {
        unigrams.insert(n.words.into_iter().next().unwrap(), n.log_prob);
    })?;
    Ok(unigrams)
}

pub fn convert(source: &Path) -> io::Result<Conversion> {
    let mut report = Report::default();
    let raw = read_entries(&source.join("dictionary"), &mut report)?;

    let lm_unigrams: HashMap<String, f32> = read_unigrams(&source.join("static_lm.arpa"))?
        .into_iter()
        .map(|(word, p)| (common_form(&word).to_owned(), p))
        .collect();
    let tsi_unigrams = read_unigrams(&source.join("tsi_unigram.arpa"))?;
    let min = tsi_unigrams.values().copied().fold(f32::INFINITY, f32::min);
    report.floor_log_prob = if min.is_finite() { min - 1.0 } else { -10.0 };

    let mut builder = DictBuilder::new();
    let mut known: HashSet<&str> = HashSet::new();
    let mut missing: HashSet<&str> = HashSet::new();
    let mut filled: HashSet<&str> = HashSet::new();
    let additions: Vec<_> = additions().collect();
    let added_scores: HashMap<_, _> = additions
        .iter()
        .map(|(text, syllables, log_prob)| ((*text, syllables.as_slice()), *log_prob))
        .collect();
    let mut rescored = HashSet::new();
    for e in &raw {
        // 來源有收、但沒有分數的詞會墊底，所以補充詞的分數優先。
        let key = (e.text.as_str(), e.syllables.as_slice());
        let log_prob = match (lm_unigrams.get(&e.text), tsi_unigrams.get(&e.text)) {
            (Some(&p), _) => p,
            (None, Some(&p)) => {
                filled.insert(&e.text);
                p
            }
            (None, None) => {
                missing.insert(&e.text);
                report.floor_log_prob
            }
        };
        let log_prob = added_scores.get(&key).map_or(log_prob, |&p| {
            rescored.insert(key);
            p
        });
        builder.add_phrase(&e.text, &e.syllables, log_prob, e.variant);
        known.insert(&e.text);
    }
    for (text, syllables, log_prob) in &additions {
        if !rescored.contains(&(*text, syllables.as_slice())) {
            builder.add_phrase(text, syllables, *log_prob, Variant::Primary);
            known.insert(text);
        }
    }
    report.added = additions
        .iter()
        .map(|(text, ..)| text)
        .collect::<HashSet<_>>()
        .len();
    report.missing_unigram = missing.len();
    report.filled_from_tsi = filled.len();
    let mut samples: Vec<&str> = missing.iter().copied().collect();
    samples.sort_unstable();
    report.missing_samples = samples.iter().take(20).map(|s| s.to_string()).collect();

    let reader = BufReader::new(fs::File::open(source.join("static_lm.arpa"))?);
    arpa::for_each(reader, 2, |n| {
        let (prev, next) = (common_form(&n.words[0]), common_form(&n.words[1]));
        if known.contains(prev) && known.contains(next) {
            builder.add_bigram(prev, next, n.log_prob);
            report.bigrams_kept += 1;
        } else {
            report.bigrams_skipped += 1;
        }
    })?;

    report.entries = raw.len();
    Ok(Conversion {
        bytes: builder.build(),
        report,
    })
}

/// 讀取 `dictionary/*.rec` 的所有詞條（檔名排序、檔內依記錄順序），去除重複的（詞, 讀音）。
pub fn read_entries(dir: &Path, report: &mut Report) -> io::Result<Vec<RawEntry>> {
    let mut paths: Vec<_> = fs::read_dir(dir)?
        .map(|e| e.map(|e| e.path()))
        .collect::<io::Result<_>>()?;
    paths.retain(|p| p.extension().is_some_and(|x| x == "rec"));
    paths.sort();

    let mut entries = Vec::new();
    let mut seen = HashSet::new();
    for path in paths {
        for record in recfile::parse(&fs::read_to_string(&path)?) {
            if let Some(version) = recfile::get(&record, "Version") {
                report.lexicon_version = version.to_owned();
                report.lexicon_license = recfile::get(&record, "License").unwrap_or("").to_owned();
                continue;
            }
            let (Some(text), Some(zhuyin)) =
                (recfile::get(&record, "F"), recfile::get(&record, "Z"))
            else {
                continue;
            };
            let syllables: Result<Vec<Syllable>, _> =
                zhuyin.split_whitespace().map(str::parse).collect();
            let variant = match recfile::get(&record, "V") {
                None | Some("primary") => Some(Variant::Primary),
                Some("secondary") => Some(Variant::Secondary),
                Some("uncommon") => Some(Variant::Uncommon),
                Some(_) => None,
            };
            match (syllables, variant) {
                (Ok(syllables), Some(variant))
                    if !syllables.is_empty() && syllables.len() <= 255 =>
                {
                    if seen.insert((text.to_owned(), zhuyin.to_owned())) {
                        entries.push(RawEntry {
                            text: text.to_owned(),
                            syllables,
                            variant,
                        });
                    }
                }
                _ => report.skipped_records += 1,
            }
        }
    }
    Ok(entries)
}

/// 隨詞庫檔散佈的授權與出處說明。
const LGPL: &str = include_str!("../lexicon/LGPL-2.1.txt");

pub fn notice(report: &Report, source_rev: &str) -> String {
    format!(
        "這個詞庫檔由 Typin 的 ime-tools 從新酷音詞庫資料轉換而來。\n\
         This dictionary file was converted by ime-tools from the libchewing dictionary data.\n\
         \n\
         來源 / Source: https://codeberg.org/chewing/libchewing-data (dict/chewing_v4) @ {source_rev}\n\
         詞庫版本 / Lexicon version: {version}\n\
         \n\
         - 詞條與部分詞的 unigram（dictionary/*.rec、tsi_unigram.arpa）：GNU LGPL-2.1（依詞庫宣告）\n\
           {license}\n\
           修改後的詞庫檔須以相同授權釋出，並讓使用者能替換它。\n\
         - bigram 與大部分詞的 unigram（static_lm.arpa）：CC BY 4.0，https://creativecommons.org/licenses/by/4.0/\n\
           出處：新酷音詞庫團隊（Chewing Chinese Bigram Language Model，以 CC-100 訓練）。\n\
           修改：只保留前後兩詞都在詞庫中的 bigram；unigram 優先取此模型，此模型沒收錄的詞改用 tsi_unigram；\n\
           「羣、牀、竈、糉」的分數改記在「群、床、灶、粽」；\n\
           另補上來源詞庫沒有的現代常用詞（lexicon/additions.tsv，自編，CC0）。\n\
           並轉為本專案的二進位格式。\n\
         \n\
         原始資料、補充詞與轉換程式都可以取得，能改了之後重新產生這個檔案：\n\
         The source data, the added words and the converter are available, so you can change and rebuild this file:\n\
         - https://codeberg.org/chewing/libchewing-data @ {source_rev}（程式的每個 Release 也附上一份 / also attached to every release of the program）\n\
         - https://github.com/typin-ime/typin（crates/tools，做法見 docs/development.md）\n\
         \n\
         以下是 LGPL-2.1 的全文 / Full text of the LGPL-2.1:\n\
         \n\
         {lgpl}",
        version = report.lexicon_version,
        license = report.lexicon_license,
        lgpl = LGPL.replace("\r\n", "\n"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ime_core::{BaseDict, Dictionary};
    use std::str::FromStr;

    #[test]
    fn a_score_kept_under_an_uncommon_form_goes_to_the_common_one() {
        let dir = std::env::temp_dir().join(format!("ime-tools-forms-{}", std::process::id()));
        fs::create_dir_all(dir.join("dictionary")).unwrap();
        let words = "F: 羣\nZ: ㄑㄩㄣˊ\n\nF: 群\nZ: ㄑㄩㄣˊ\n\nF: 人\nZ: ㄖㄣˊ\n";
        fs::write(dir.join("dictionary/a.rec"), words).unwrap();
        let arpa = |unigrams: &str, bigrams: &str| {
            format!("\\data\\\n\n\\1-grams:\n{unigrams}\n\\2-grams:\n{bigrams}\n\\end\\\n")
        };
        let model = arpa("-3.0\t羣\n-2.0\t人\n", "-1.5\t人 羣\n");
        fs::write(dir.join("static_lm.arpa"), model).unwrap();
        let fallback = arpa("-7.5\t羣\n-3.5\t群\n", "");
        fs::write(dir.join("tsi_unigram.arpa"), fallback).unwrap();

        let converted = convert(&dir).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        let dict = BaseDict::from_bytes(&converted.bytes).unwrap();
        let mut found: Vec<_> = dict
            .phrases(&[Syllable::from_str("ㄑㄩㄣˊ").unwrap()])
            .iter()
            .map(|w| (w.text.to_string(), w.log_prob))
            .collect();
        found.sort_by(|a, b| b.1.total_cmp(&a.1));
        assert_eq!(found, [("群".to_owned(), -3.0), ("羣".to_owned(), -7.5)]);
        assert_eq!(converted.report.bigrams_kept, 1);
    }

    #[test]
    fn every_added_word_has_one_syllable_per_character() {
        let mut seen = HashSet::new();
        for (text, syllables, _) in additions() {
            assert_eq!(text.chars().count(), syllables.len(), "{text}");
            assert!(seen.insert((text, syllables)), "{text} 重複");
        }
        assert!(!seen.is_empty());
    }
}
