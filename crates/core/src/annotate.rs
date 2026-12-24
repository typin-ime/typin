//! 帶上下文的反向標音：替已經寫好的中文字找出讀音，供重新轉換使用。
//!
//! 1. 斷詞：連同選取範圍前後的字，用和解碼器相同的分數（unigram、bigram、每詞扣分、讀音類別扣分）
//!    找出最好的斷法。破音字的讀音大多由它所在的詞決定，所以前後文都要看：「重」在「重新」裡念
//!    ㄔㄨㄥˊ，在「重要」裡念 ㄓㄨㄥˋ。
//! 2. 讀音：每個詞取最常用的讀音類別；同類別有好幾個讀音時，看詞裡每個字在整個詞庫裡
//!    多半怎麼念（以詞頻加權）。
//! 3. 只留選取範圍。被範圍切開的詞取範圍裡的那一截，讀音不變。
//!
//! 查不到的字、標點與英數字原樣保留。

use std::collections::{HashMap, HashSet};

use crate::decoder::{MAX_WORD_SYLLABLES, WORD_PENALTY, transition, variant_penalty};
use crate::dict::{BigramRange, Dictionary, Phrase, Variant, WordId};
use crate::syllable::Syllable;

/// 選取範圍前後各看幾個字：足夠容納任何跨過邊界的詞。
const CONTEXT_CHARS: usize = MAX_WORD_SYLLABLES;

/// 查不到的漢字的分數（log10）；所有斷法都一樣，只是讓路徑連通。
const UNKNOWN_LOG_PROB: f32 = -20.0;

/// 沒看過的讀音占的比例，避免取 log 時得到負無限大。
const UNSEEN_SHARE: f64 = 1e-6;

/// 標音結果的一段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    /// 詞庫裡讀成 `reading` 的詞，一字一音節。
    Word {
        text: String,
        reading: Vec<Syllable>,
    },
    /// 原樣保留的字元。
    Literal(char),
}

/// 漢字（含擴充區與相容區）與「〇」。
pub fn is_han(c: char) -> bool {
    matches!(c,
        '\u{3007}'
        | '\u{3400}'..='\u{4DBF}'
        | '\u{4E00}'..='\u{9FFF}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{20000}'..='\u{2FFFF}')
}

/// 文字裡出現的一個詞，以及它所有的讀音。
struct Known {
    word: WordId,
    log_prob: f32,
    readings: Vec<(Variant, Vec<Syllable>)>,
}

impl Known {
    fn penalty(&self) -> f64 {
        let penalties = self.readings.iter().map(|(v, _)| variant_penalty(*v));
        penalties.fold(f64::NEG_INFINITY, f64::max)
    }
}

/// 斷詞路徑的一個節點：從 `start` 開始的詞，`None` 是不在詞庫裡的一個字元。
struct Node<'k> {
    start: usize,
    known: Option<&'k Known>,
    after: BigramRange,
    best: f64,
    back: usize,
}

/// 一個字念某個讀音的詞加起來多常用；只有文字裡出現的字。
struct Weights(HashMap<char, HashMap<Syllable, f64>>);

impl Weights {
    fn add(&mut self, phrase: &Phrase<'_>, reading: &[Syllable]) {
        // unigram 不分讀音：罕用讀音會借到常用讀音的詞頻，不能算。
        if phrase.variant == Variant::Uncommon {
            return;
        }
        let weight = 10f64.powf(f64::from(phrase.log_prob));
        for (c, &s) in phrase.text.chars().zip(reading) {
            if let Some(of_char) = self.0.get_mut(&c) {
                *of_char.entry(s).or_default() += weight;
            }
        }
    }

    /// `text` 念 `reading` 的可能性（log10）。
    fn score(&self, text: &str, reading: &[Syllable]) -> f64 {
        let share = |(c, s): (char, &Syllable)| {
            let of_char = self.0.get(&c)?;
            Some(of_char.get(s)? / of_char.values().sum::<f64>())
        };
        let shares = text.chars().zip(reading).map(share);
        shares
            .map(|s| s.unwrap_or(0.0).max(UNSEEN_SHARE).log10())
            .sum()
    }

    /// `text` 最可能的讀音：先看讀音類別，再看每個字多半怎麼念。
    fn best<'k>(&self, text: &str, known: &'k Known) -> &'k [Syllable] {
        let score = |(variant, reading): &(Variant, Vec<Syllable>)| {
            (variant_penalty(*variant), self.score(text, reading))
        };
        let best = known.readings.iter().rev().max_by(|a, b| {
            let (a, b) = (score(a), score(b));
            a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))
        });
        &best.expect("a known word has a reading").1
    }
}

/// 替 `selected` 標音；`before` 與 `after` 是它前後的文字。
pub fn annotate(dict: &impl Dictionary, before: &str, selected: &str, after: &str) -> Vec<Piece> {
    let skipped = before.chars().count().saturating_sub(CONTEXT_CHARS);
    let mut chars: Vec<char> = before.chars().skip(skipped).collect();
    let from = chars.len();
    chars.extend(selected.chars());
    let to = chars.len();
    chars.extend(after.chars().take(CONTEXT_CHARS));

    let han: HashSet<char> = chars.iter().copied().filter(|&c| is_han(c)).collect();
    let entries = dict.entries_with(&han);
    let spans: HashSet<String> = (0..chars.len())
        .flat_map(|start| {
            let longest = (start + MAX_WORD_SYLLABLES).min(chars.len());
            (start + 1..=longest).map(move |end| (start, end))
        })
        .map(|(start, end)| chars[start..end].iter().collect())
        .collect();
    let mut words: HashMap<&str, Known> = HashMap::new();
    let mut weights = Weights(han.iter().map(|&c| (c, HashMap::new())).collect());
    for (reading, phrase) in &entries {
        if phrase.text.chars().count() != reading.len() || reading.len() > MAX_WORD_SYLLABLES {
            continue;
        }
        weights.add(phrase, reading);
        if !spans.contains(phrase.text) {
            continue;
        }
        let known = words.entry(phrase.text).or_insert(Known {
            word: phrase.word,
            log_prob: phrase.log_prob,
            readings: Vec::new(),
        });
        known.log_prob = known.log_prob.max(phrase.log_prob);
        known.readings.push((phrase.variant, reading.clone()));
    }

    let mut pieces = Vec::new();
    for (start, piece) in segment(dict, &chars, &words) {
        let len = piece.chars().count();
        let (first, last) = (start.max(from), (start + len).min(to));
        if first >= last {
            continue;
        }
        let part: String = chars[first..last].iter().collect();
        match words.get(piece.as_str()) {
            Some(known) => {
                let reading = &weights.best(&piece, known)[first - start..last - start];
                push_word(dict, &words, &weights, &part, reading, &mut pieces);
            }
            None => pieces.extend(part.chars().map(Piece::Literal)),
        }
    }
    pieces
}

/// 分數最高的斷詞：每一段的起點與文字，不在詞庫裡的字元自成一段。
fn segment(
    dict: &impl Dictionary,
    chars: &[char],
    words: &HashMap<&str, Known>,
) -> Vec<(usize, String)> {
    let mut nodes: Vec<Vec<Node<'_>>> = vec![Vec::new()];
    for end in 1..=chars.len() {
        let mut column = Vec::new();
        for start in end.saturating_sub(MAX_WORD_SYLLABLES)..end {
            let piece: String = chars[start..end].iter().collect();
            let known = words.get(piece.as_str());
            if known.is_none() && end - start > 1 {
                continue;
            }
            let (word, log_prob, penalty) = match known {
                Some(k) => (Some(k.word), k.log_prob, WORD_PENALTY + k.penalty()),
                None if is_han(chars[start]) => (None, UNKNOWN_LOG_PROB, WORD_PENALTY),
                None => (None, 0.0, 0.0),
            };
            let reached = nodes[start].iter().enumerate().map(|(i, prev)| {
                let score = transition(dict, prev.after, word, log_prob);
                (prev.best + score, i)
            });
            let (best, back) = reached
                .max_by(|a, b| a.0.total_cmp(&b.0))
                .unwrap_or((f64::from(log_prob), 0));
            column.push(Node {
                start,
                known,
                after: word.map_or_else(BigramRange::default, |w| dict.bigrams_after(w)),
                best: best + penalty,
                back,
            });
        }
        nodes.push(column);
    }
    let mut out = Vec::new();
    let mut end = chars.len();
    let mut at = nodes[end]
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.best.total_cmp(&b.1.best))
        .map_or(0, |(i, _)| i);
    while end > 0 {
        let node = &nodes[end][at];
        debug_assert!(node.known.is_some() || end == node.start + 1);
        out.push((node.start, chars[node.start..end].iter().collect()));
        (end, at) = (node.start, node.back);
    }
    out.reverse();
    out
}

/// 放進念成 `reading` 的 `text`。組字區查不到這個詞（只是半個詞，或使用者隱藏了它）時拆成單字。
fn push_word(
    dict: &impl Dictionary,
    words: &HashMap<&str, Known>,
    weights: &Weights,
    text: &str,
    reading: &[Syllable],
    pieces: &mut Vec<Piece>,
) {
    let spells = |text: &str, reading: &[Syllable]| {
        let phrases = dict.phrases(reading);
        phrases.iter().any(|p| p.text == text)
    };
    if spells(text, reading) {
        pieces.push(Piece::Word {
            text: text.to_owned(),
            reading: reading.to_vec(),
        });
        return;
    }
    for (c, &wanted) in text.chars().zip(reading) {
        let c_text = c.to_string();
        // 詞裡的讀音不一定能單獨打出這個字（「朋友」的輕聲「友」）：先試同音不同調，再試其他讀音。
        let mut readings = vec![wanted];
        if let Some(known) = words.get(c_text.as_str()) {
            let mut others: Vec<_> = known.readings.iter().map(|(v, r)| (*v, r[0])).collect();
            let rank = |&(variant, s): &(Variant, Syllable)| {
                let sound: f64 = if s.same_sound(&wanted) { 1.0 } else { 0.0 };
                (
                    sound,
                    variant_penalty(variant),
                    weights.score(&c_text, &[s]),
                )
            };
            others.sort_by(|a, b| {
                let (a, b) = (rank(a), rank(b));
                let order = b.0.total_cmp(&a.0).then(b.1.total_cmp(&a.1));
                order.then(b.2.total_cmp(&a.2))
            });
            readings.extend(others.into_iter().map(|(_, s)| s));
        }
        let found = readings.into_iter().find(|&s| spells(&c_text, &[s]));
        pieces.push(found.map_or(Piece::Literal(c), |s| Piece::Word {
            text: c_text,
            reading: vec![s],
        }));
    }
}
