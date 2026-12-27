//! 整句解碼：在詞網格上找出分數最高的斷詞與選字。
//!
//! 詞網格的每條邊是「從第 i 個音節到第 j 個音節的一個詞」。分數是以 10 為底的
//! 對數機率；相鄰兩詞之間用 bigram 與 unigram 內插：
//!
//! ```text
//! P(w | prev) = λ · P_bigram(w | prev) + (1 − λ) · P_unigram(w)     （沒有 bigram 時只剩後項）
//! ```
//!
//! λ = 0.8 是詞庫來源資料建議的值。每條邊再加上兩項固定扣分：
//!
//! - **每詞扣分**（[`WORD_PENALTY`]）：每多切一個詞就扣一次，偏好較長、較完整的詞。
//! - **讀音類別扣分**（[`variant_penalty`]）：次要讀音扣一點，罕用讀音扣很多。unigram 依詞形統計、
//!   不分讀音，沒有這一項的話，「給」的罕用讀音 ㄐㄧˇ 會和「幾」搶位置。
//!
//! 以 Viterbi 動態規劃求最佳路徑，狀態是「結尾位置＋最後一個詞」。
//!
//! 漏調容錯（GLOSSARY）：開啟時（[`Lattice::with_tolerance`]），沒有聲調的音節把所有聲調的詞都
//! 放進網格；按空白鍵完成的音節可能是第一聲，也可能只是漏打聲調，所以其他聲調也放進來，
//! 但每個這樣的音節要扣 [`OMITTED_TONE_PENALTY`]。沒有聲調的音節不扣分：每條路徑都會經過它，
//! 扣一樣的分數不影響排名。
//!
//! 鄰鍵容錯與模糊音用同一套做法：把一個鍵換成鄰鍵、或換成容易混淆的音，得到的音節也放進網格，
//! 分別扣 [`SLIP_PENALTY`]（一個詞最多一次）與 [`FUZZY_PENALTY`]。開關都在 [`Tolerance`]。

use crate::dict::{BigramRange, Choice, Dictionary, Phrase, Variant, WordId};
use crate::keyboard::Splits;
use crate::syllable::{Syllable, Tone};
use crate::tolerance::{self, Tolerance};

/// bigram 的內插權重。
const LAMBDA: f64 = 0.8;
/// 每個詞的固定扣分（log10）：log10(0.5)。
pub(crate) const WORD_PENALTY: f64 = -std::f64::consts::LOG10_2;
/// 次要讀音與罕用讀音的扣分（log10）。
const SECONDARY_PENALTY: f64 = -0.05;
const UNCOMMON_PENALTY: f64 = -4.95;

/// 按了空白鍵的音節不當第一聲、當成漏打聲調時，每個音節的扣分（log10）。
///
/// 以黃金集調整：-3 到 -5 都沒有一句變錯，-2.8 會錯 1 句、-1 會錯 8 句。取 -3.5 留餘裕：
/// 自動標註集 19,904 句變錯 4 句（-3 是 12 句），再扣更多也不會更少，只會更難猜回漏打的聲調。
const OMITTED_TONE_PENALTY: f64 = -3.5;
/// 把一個鍵當成按到鄰鍵的扣分（log10）。
///
/// 以黃金集調整：-3 會錯 1 句，-3.5 起沒有一句變錯；自動標註集 19,904 句在 -3.5 錯 40 句、
/// -4.5 錯 6 句。扣越多，救回的誤按越少（docs/experiments/2026-12-24-neighbouring-keys.md）。
const SLIP_PENALTY: f64 = -4.5;
/// 把一個符號當成容易混淆的另一個音的扣分（log10）。
///
/// 打開模糊音的人本來就常打錯這些音，所以扣得比鄰鍵少很多；也因此會改錯少數打對的句子，
/// 預設關著。
const FUZZY_PENALTY: f64 = -1.0;
/// 每段音節最多考慮幾個靠容錯得到、要扣分的詞；不佔照原本讀音的名額。
/// 加到 16 個，猜回漏打聲調與鄰鍵誤按的比例幾乎不變，每鍵延遲卻多兩成以上。
const MAX_TOLERATED_PER_SPAN: usize = 8;

/// 符號不照順序打、又可以切成兩個音節時，當成一個音節的扣分（log10）：先打 ㄨㄛ 再打 ㄕ 的，
/// 多半是「我是」漏打聲調，不是倒著打 ㄕㄨㄛ。
///
/// 不扣的話「我是」會輸給「說」；扣越多，倒著打的人越容易被拆錯
/// （docs/experiments/2026-12-24-omitted-tones.md）。
const OUT_OF_ORDER_PENALTY: f64 = -1.5;

pub(crate) fn variant_penalty(variant: Variant) -> f64 {
    match variant {
        Variant::Primary => 0.0,
        Variant::Secondary => SECONDARY_PENALTY,
        Variant::Uncommon => UNCOMMON_PENALTY,
    }
}

/// 一個詞單獨的分數（unigram 加讀音類別扣分），候選排序用；與網格裡邊的分數同一套。
pub fn phrase_score(phrase: &Phrase<'_>) -> f64 {
    f64::from(phrase.log_prob) + variant_penalty(phrase.variant)
}

/// 使用者固定的段落：解碼時這段音節一定是這個詞，任何跨過它邊界的詞都不能用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pin {
    pub start: usize,
    pub syllables: usize,
    pub text: String,
    /// 使用者把這個詞換成了別的文字（表情、快速片語）：顯示與送出都用它。這時 `text` 不必在
    /// 詞庫裡，也可以涵蓋原樣字元；解碼與重排看到的仍是 `text`，換上的文字再長也不影響。
    pub replacement: Option<String>,
}

impl Pin {
    fn end(&self) -> usize {
        self.start + self.syllables
    }

    /// 涵蓋 `[start, end)` 的詞 `text` 是否與這個固定相容。
    fn allows(&self, start: usize, end: usize, text: &str) -> bool {
        end <= self.start
            || start >= self.end()
            || (start == self.start && end == self.end() && text == self.text)
    }
}
/// 詞網格中一個詞最多涵蓋的音節數。
pub const MAX_WORD_SYLLABLES: usize = 10;
/// 每段音節最多考慮幾個詞（依 unigram 取前幾名），限制網格大小以控制延遲。
/// 使用者層在某個前文之後學過的詞不受限制。
pub const MAX_PHRASES_PER_SPAN: usize = 24;
/// 詞庫查不到任何單字時，用注音本身當作佔位詞的分數。
const UNKNOWN_LOG_PROB: f32 = -20.0;

/// 詞網格的一格：一個音節，或原樣保留、不查詞庫的字元（英文模式下打進組字區的字母）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Syllable(Syllable),
    Literal(char),
}

/// 解碼結果的一段：一個詞。
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub text: String,
    /// 詞庫中的詞；查不到的音節以注音佔位時為 `None`。
    pub word: Option<WordId>,
    /// 這個詞涵蓋的音節數。
    pub syllables: usize,
    /// 這個詞採用的讀音，一格一個音節；漏打聲調時是猜出來的聲調，原樣字元是空音節。
    pub reading: Vec<Syllable>,
    /// 換上的文字，見 [`Pin::replacement`]。
    pub replacement: Option<String>,
}

impl Segment {
    /// 顯示與送出的文字。
    pub fn output(&self) -> &str {
        self.replacement.as_deref().unwrap_or(&self.text)
    }
}

/// 一段音節可以轉成的一個詞，以及它採用的讀音。
#[derive(Debug, Clone)]
pub struct Word<'a> {
    pub phrase: Phrase<'a>,
    pub reading: Vec<Syllable>,
    /// 容錯的扣分；照使用者打的讀音是 0。
    tolerated: f64,
}

impl Word<'_> {
    /// 這條邊除了 unigram 以外的扣分。
    fn penalty(&self) -> f64 {
        WORD_PENALTY + variant_penalty(self.phrase.variant) + self.tolerated
    }

    fn score(&self) -> f64 {
        f64::from(self.phrase.log_prob) + self.penalty()
    }
}

/// `reading` 是不是照 `typed` 打的；沒打的聲調可以是任何聲調。
fn as_typed(typed: &Syllable, reading: &Syllable) -> bool {
    typed.same_sound(reading) && (typed.tone.is_none() || typed.tone == reading.tone)
}

/// 把這一格當成 `reading` 要扣多少分。
fn choice_penalty(typed: &Syllable, choices: &[Choice], reading: &Syllable) -> f64 {
    if as_typed(typed, reading) {
        return 0.0;
    }
    choices
        .iter()
        .filter(|c| as_typed(&c.syllable, reading))
        .map(|c| c.penalty)
        .max_by(f64::total_cmp)
        .unwrap_or(0.0)
}

/// `choices` 這段音節的所有詞；`typed` 是使用者打的。靠容錯得到的讀音，每個最多取分數最高的
/// `max_tolerated` 個詞，加上在某個前文之後學過的詞。
fn words<'d>(
    dict: &'d impl Dictionary,
    typed: &[Syllable],
    choices: &[Vec<Choice>],
    max_tolerated: usize,
) -> Vec<Word<'d>> {
    let exact = |c: &Vec<Choice>| c.len() == 1 && c[0].syllable.tone.is_some();
    let readings = if choices.iter().all(exact) {
        vec![typed.to_vec()]
    } else {
        dict.readings(choices)
    };
    readings
        .into_iter()
        .flat_map(|reading| {
            let tolerated: f64 = typed
                .iter()
                .zip(choices)
                .zip(&reading)
                .map(|((t, c), r)| choice_penalty(t, c, r))
                .sum();
            let mut phrases = dict.phrases(&reading);
            if tolerated != 0.0 && phrases.len() > max_tolerated {
                phrases.sort_by(|a, b| phrase_score(b).total_cmp(&phrase_score(a)));
                let mut count = 0;
                phrases.retain(|p| {
                    count += 1;
                    count <= max_tolerated || dict.may_have_context_bonus(&reading, p.word)
                });
            }
            phrases.into_iter().map(move |phrase| Word {
                phrase,
                reading: reading.clone(),
                tolerated,
            })
        })
        .collect()
}

/// 只留每個字形分數最高的讀音，依分數由高到低。
fn best_readings(mut words: Vec<Word<'_>>, score: impl Fn(&Word<'_>) -> f64) -> Vec<Word<'_>> {
    words.sort_by(|a, b| score(b).total_cmp(&score(a)));
    let mut seen = std::collections::HashSet::new();
    words.retain(|w| seen.insert(w.phrase.text));
    words
}

/// 使用者打的音節；按空白鍵完成的可能只是漏打聲調，所以也可以是其他聲調，但要扣分。
fn any_tone_after_space(typed: Syllable) -> Choice {
    if typed.tone != Some(Tone::First) {
        return Choice::typed(typed);
    }
    Choice {
        syllable: Syllable {
            tone: None,
            ..typed
        },
        penalty: OMITTED_TONE_PENALTY,
        slip: false,
    }
}

/// 照打的音節最常見的字因為是罕用讀音而少了多少分；不是罕用讀音、或沒有字時是 0。
///
/// 鄰鍵要連這個一起扣，否則「哈」（ㄏㄚˇ）這種罕用讀音扣得比鄰鍵多，打對了也會被改掉。
fn rarity(dict: &impl Dictionary, typed: Syllable) -> f64 {
    let phrases = dict.phrases(&[typed]);
    let best = |score: fn(&Phrase<'_>) -> f64| phrases.iter().map(score).max_by(f64::total_cmp);
    match (best(phrase_score), best(|p| f64::from(p.log_prob))) {
        (Some(scored), Some(unigram)) => scored - unigram,
        _ => 0.0,
    }
}

/// N-best 的一個候選句。
#[derive(Debug, Clone, PartialEq)]
pub struct Hypothesis {
    pub segments: Vec<Segment>,
    /// 整句的對數機率（與首選用同一套分數）。
    pub score: f64,
    /// 整句裡來自容錯（鄰鍵、漏調、模糊音）的扣分總和（log10，≤ 0）；照打的句子為 0。
    pub tolerance_penalty: f64,
}

impl Hypothesis {
    pub fn text(&self) -> String {
        self.segments.iter().map(|s| s.text.as_str()).collect()
    }
}

/// N-best 搜尋最多展開幾次，避免極端句子拖太久。
const MAX_NBEST_POPS: usize = 50_000;

#[derive(Debug, Clone)]
struct Node {
    start: usize,
    text: String,
    word: Option<WordId>,
    /// 猜了聲調時採用的讀音；`None` 是照使用者打的。
    reading: Option<Vec<Syllable>>,
    /// 這個詞的 unigram 分數。
    log_prob: f32,
    /// 這條邊的固定扣分（每詞扣分＋讀音類別扣分＋容錯扣分）。
    penalty: f64,
    /// 這條邊的容錯扣分（log10，≤ 0）；照使用者打的讀音為 0。
    tolerated: f64,
    /// 從句首到這個詞（含）的最佳分數。
    best: f64,
    /// 前一個詞在 `nodes[start]` 中的索引；句首為 `None`。
    back: Option<usize>,
}

/// 找出整串音節分數最高的斷詞與選字。
pub fn decode(dict: &impl Dictionary, syllables: &[Syllable]) -> Vec<Segment> {
    let mut lattice = Lattice::new();
    for &s in syllables {
        lattice.push(dict, s);
    }
    lattice.best()
}

/// 這串音節最佳轉換的分數，換算成「一個詞」的尺度，可以直接和 [`phrase_score`] 比較。
pub fn best_as_phrase_score(dict: &impl Dictionary, syllables: &[Syllable]) -> f64 {
    let mut lattice = Lattice::new();
    for &s in syllables {
        lattice.push(dict, s);
    }
    let last = &lattice.nodes[syllables.len()];
    let best = argmax(last).map_or(f64::NEG_INFINITY, |i| last[i].best);
    best - WORD_PENALTY
}

/// 可以逐音節增長的詞網格。
///
/// Viterbi 由前往後計算，以第 j 個音節結尾的節點只依賴前 j 個音節，所以在尾端加一個音節
/// 只需要算新的一欄；刪掉尾端音節則直接丟掉最後一欄。打字時每個按鍵的成本因此與句長
/// 幾乎無關。
///
/// 使用者固定的段落（[`Pin`]）是硬限制：建網格時就把不相容的詞排除，所以首選、N-best
/// 與 `path_score` 都自動遵守。插入或刪除音節時，落在固定段落裡的修改會解除那個固定。
///
/// 原樣字元（[`Unit::Literal`]）自成一段、沒有其他寫法，任何詞都不跨過它；位置以格計，
/// 和音節一樣。它對所有路徑的分數都一樣，不影響前後中文的選字，只是切斷兩邊的 bigram。
#[derive(Debug, Clone)]
pub struct Lattice {
    units: Vec<Unit>,
    /// 和 `units` 一一對應，供詞庫查詢；原樣字元的位置是空音節，永遠不會被查到。
    syllables: Vec<Syllable>,
    /// 和 `units` 一一對應：容錯下每一格還可以是哪些音節，含使用者打的。
    choices: Vec<Vec<Choice>>,
    /// nodes[j]：所有在第 j 個音節之前結束的詞；nodes[0] 永遠是空的。
    nodes: Vec<Vec<Node>>,
    /// 互不重疊的固定段落。
    pins: Vec<Pin>,
    tolerance: Tolerance,
}

impl Default for Lattice {
    fn default() -> Self {
        Self::new()
    }
}

impl Lattice {
    pub fn new() -> Self {
        Self {
            units: Vec::new(),
            syllables: Vec::new(),
            choices: Vec::new(),
            nodes: vec![Vec::new()],
            pins: Vec::new(),
            tolerance: Tolerance::STRICT,
        }
    }

    /// 設定開哪些容錯（[`new`](Self::new) 全部關著）；只在還沒有音節時呼叫。
    pub fn with_tolerance(mut self, tolerance: Tolerance) -> Self {
        debug_assert!(self.is_empty());
        self.tolerance = tolerance;
        self
    }

    /// 由已知的內容一次建好，`pins` 固定住（規則同 [`repin`](Self::repin)）。
    pub(crate) fn from_units(
        dict: &impl Dictionary,
        units: Vec<Unit>,
        pins: Vec<Pin>,
        tolerance: Tolerance,
    ) -> Self {
        let mut lattice = Self::new().with_tolerance(tolerance);
        for unit in units {
            lattice.append(dict, unit);
            lattice.nodes.push(Vec::new());
        }
        lattice.repin(dict, pins);
        lattice
    }

    /// 使用者打了 `typed`，在目前的容錯下這一格可以是哪些音節。
    fn choices_for(&self, dict: &impl Dictionary, typed: Syllable) -> Vec<Choice> {
        let mut choices = vec![if self.tolerance.tones {
            any_tone_after_space(typed)
        } else {
            Choice::typed(typed)
        }];
        let fuzzy = self.tolerance.fuzzy.alternatives(&typed);
        choices.extend(fuzzy.into_iter().map(|(syllable, changed)| Choice {
            syllable,
            penalty: changed as f64 * FUZZY_PENALTY,
            slip: false,
        }));
        if self.tolerance.keys {
            let penalty = SLIP_PENALTY + rarity(dict, typed);
            choices.extend(tolerance::slips(&typed).into_iter().map(|syllable| Choice {
                syllable,
                penalty,
                slip: true,
            }));
        }
        choices
    }

    /// 選字用：`[start, end)` 這段音節的所有詞，每個字形一個，依單獨的分數由高到低。
    ///
    /// `shown` 是目前顯示的整句每一格採用的讀音。只有在目前顯示的字用了容錯時，才多列出那個讀音
    /// （按空白鍵的音節則是所有聲調），平常候選不會變多；使用者打的讀音永遠都在。
    pub fn candidates<'d>(
        &self,
        dict: &'d impl Dictionary,
        start: usize,
        end: usize,
        shown: &[Syllable],
    ) -> Vec<Word<'d>> {
        let typed = &self.syllables[start..end];
        let choices: Vec<Vec<Choice>> = typed
            .iter()
            .zip(&shown[start..end])
            .zip(&self.choices[start..end])
            .map(|((typed, shown), allowed)| {
                if as_typed(typed, shown) {
                    vec![Choice::typed(*typed)]
                } else if typed.same_sound(shown) && typed.tone == Some(Tone::First) {
                    vec![any_tone_after_space(*typed)]
                } else {
                    // 記得它是不是鄰鍵：一個詞最多用一次，列出來的才都選得了。
                    let used = allowed.iter().find(|c| as_typed(&c.syllable, shown));
                    let shown = Choice {
                        slip: used.is_some_and(|c| c.slip),
                        ..Choice::typed(*shown)
                    };
                    vec![Choice::typed(*typed), shown]
                }
            })
            .collect();
        best_readings(words(dict, typed, &choices, usize::MAX), |w| {
            phrase_score(&w.phrase)
        })
    }

    /// 這段音節可不可以固定成 `text`。
    fn knows(&self, dict: &impl Dictionary, start: usize, end: usize, text: &str) -> bool {
        if self.has_literal(start, end) {
            return end == start + 1 && self.literal(start).is_some_and(|c| c.to_string() == text);
        }
        let words = self.words(dict, start, end, usize::MAX);
        words.iter().any(|w| w.phrase.text == text)
            || (end == start + 1
                && !self.spells_a_word(start, &words)
                && self.syllables[start].to_string() == text)
    }

    /// `[start, end)` 這段音節在目前的容錯下的所有詞。
    fn words<'d>(
        &self,
        dict: &'d impl Dictionary,
        start: usize,
        end: usize,
        max_tolerated: usize,
    ) -> Vec<Word<'d>> {
        let (typed, choices) = (&self.syllables[start..end], &self.choices[start..end]);
        words(dict, typed, choices, max_tolerated)
    }

    /// 第 `at` 格照打的注音（漏打的聲調不算打錯）在 `words` 裡有沒有字。沒有的話，注音本身也是
    /// 一種寫法：換成鄰鍵或模糊音雖然有字，使用者要的可能就是那個注音。
    pub fn spells_a_word(&self, at: usize, words: &[Word<'_>]) -> bool {
        let typed = any_tone_after_space(self.syllables[at]).syllable;
        words.iter().any(|w| as_typed(&typed, &w.reading[0]))
    }

    /// 每一格的音節；原樣字元的位置是空音節，查詢前先用 [`literal`](Self::literal) 排除。
    pub fn syllables(&self) -> &[Syllable] {
        &self.syllables
    }

    /// 每一格的內容。
    pub(crate) fn units(&self) -> &[Unit] {
        &self.units
    }

    /// 第 `at` 格是原樣字元時回傳它。
    pub fn literal(&self, at: usize) -> Option<char> {
        match self.units.get(at) {
            Some(Unit::Literal(c)) => Some(*c),
            _ => None,
        }
    }

    /// `[start, end)` 裡有沒有原樣字元（有的話不能查詞庫）。
    pub fn has_literal(&self, start: usize, end: usize) -> bool {
        self.units[start..end]
            .iter()
            .any(|u| matches!(u, Unit::Literal(_)))
    }

    /// 目前的固定段落，依位置排序。
    pub fn pins(&self) -> &[Pin] {
        &self.pins
    }

    /// `[start, end)` 有沒有碰到固定段落。
    pub fn has_pin(&self, start: usize, end: usize) -> bool {
        self.pins.iter().any(|p| p.start < end && start < p.end())
    }

    /// 把 `[start, start + syllables)` 固定成 `text`，取代與它重疊的固定，並重算受影響的欄。
    ///
    /// 這段音節查不到 `text`（呼叫者給錯）時不做事並回傳 `false`，以免網格斷掉。
    pub fn pin(
        &mut self,
        dict: &impl Dictionary,
        start: usize,
        syllables: usize,
        text: &str,
    ) -> bool {
        let end = start + syllables;
        if syllables == 0 || end > self.len() {
            return false;
        }
        if !self.knows(dict, start, end, text) {
            return false;
        }
        self.set_pin(
            dict,
            Pin {
                start,
                syllables,
                text: text.to_owned(),
                replacement: None,
            },
        );
        true
    }

    /// 把 `pin` 的範圍換成它的 `replacement`，取代與它重疊的固定，並重算受影響的欄。
    pub fn replace(&mut self, dict: &impl Dictionary, pin: Pin) {
        debug_assert!(pin.replacement.is_some() && pin.syllables > 0 && pin.end() <= self.len());
        self.set_pin(dict, pin);
    }

    fn set_pin(&mut self, dict: &impl Dictionary, pin: Pin) {
        let (start, end) = (pin.start, pin.end());
        let mut from = start;
        self.pins.retain(|p| {
            let overlaps = p.start < end && start < p.end();
            if overlaps {
                from = from.min(p.start);
            }
            !overlaps
        });
        let at = self.pins.partition_point(|p| p.start < start);
        self.pins.insert(at, pin);
        self.rebuild_from(dict, from);
    }

    /// 換掉所有固定，並依最新詞庫重算一次；詞庫裡已經沒有的詞不會固定。
    pub fn repin(&mut self, dict: &impl Dictionary, pins: Vec<Pin>) {
        self.pins = pins;
        self.rebuild(dict);
    }

    /// 這個網格開著哪些容錯。
    pub fn tolerance(&self) -> Tolerance {
        self.tolerance
    }

    /// 解除從 `start` 開始、固定成 `text` 的段落。回傳是否原本固定著。
    pub fn unpin(&mut self, dict: &impl Dictionary, start: usize, text: &str) -> bool {
        let before = self.pins.len();
        self.pins.retain(|p| p.start != start || p.text != text);
        let unpinned = self.pins.len() < before;
        if unpinned {
            self.rebuild_from(dict, start);
        }
        unpinned
    }

    /// 解除所有固定。
    pub fn unpin_all(&mut self, dict: &impl Dictionary) {
        if !self.pins.is_empty() {
            let from = self.pins[0].start;
            self.pins.clear();
            self.rebuild_from(dict, from);
        }
    }

    /// 依最新詞庫重算整個網格（例如使用者新增、刪除或隱藏詞之後）。
    /// 若某個既有固定段在新詞庫中已不存在，一併移除該固定以免網格無解。
    pub fn rebuild(&mut self, dict: &impl Dictionary) {
        let mut pins = std::mem::take(&mut self.pins);
        pins.retain(|p| {
            p.end() <= self.len()
                && (p.replacement.is_some() || self.knows(dict, p.start, p.end(), &p.text))
        });
        self.pins = pins;
        if !self.units.is_empty() {
            self.rebuild_from(dict, 0);
        }
    }

    /// 重算所有結尾在 `from` 之後的欄。
    fn rebuild_from(&mut self, dict: &impl Dictionary, from: usize) {
        let rest = self.truncate(from);
        for u in rest {
            self.push_unit(dict, u);
        }
    }

    /// `[start, end)` 是不是只涵蓋某個固定段落的一部分，或跨過它的邊界：不管什麼詞都不能用，不必查。
    fn cut_by_pin(&self, start: usize, end: usize) -> bool {
        self.pins
            .iter()
            .any(|p| start < p.end() && p.start < end && (start, end) != (p.start, p.end()))
    }

    fn allowed(&self, start: usize, end: usize, text: &str) -> bool {
        self.pins.iter().all(|p| p.allows(start, end, text))
    }

    pub fn len(&self) -> usize {
        self.units.len()
    }

    pub fn is_empty(&self) -> bool {
        self.units.is_empty()
    }

    /// 在尾端加一個音節，算出以它結尾的所有詞。
    pub fn push(&mut self, dict: &impl Dictionary, syllable: Syllable) {
        self.push_unit(dict, Unit::Syllable(syllable));
    }

    /// 在尾端加一格，還沒算以它結尾的詞。
    fn append(&mut self, dict: &impl Dictionary, unit: Unit) {
        self.units.push(unit);
        let syllable = match unit {
            Unit::Syllable(s) => s,
            Unit::Literal(_) => Syllable::default(),
        };
        self.syllables.push(syllable);
        let choices = match unit {
            Unit::Syllable(s) => self.choices_for(dict, s),
            Unit::Literal(_) => Vec::new(),
        };
        self.choices.push(choices);
    }

    /// 在尾端加一格，算出以它結尾的所有詞。
    fn push_unit(&mut self, dict: &impl Dictionary, unit: Unit) {
        self.append(dict, unit);
        let end = self.units.len();
        if let Some(pin) = self.replaced(|p| p.end() == end) {
            let (start, text) = (pin.start, pin.text.clone());
            self.push_only(dict, start, text);
            return;
        }
        if let Unit::Literal(c) = unit {
            self.push_literal(dict, c);
            return;
        }
        // 詞不跨過原樣字元。
        let mut first = end.saturating_sub(MAX_WORD_SYLLABLES);
        if let Some(i) = self.units[first..end - 1]
            .iter()
            .rposition(|u| matches!(u, Unit::Literal(_)))
        {
            first += i + 1;
        }
        let mut column = Vec::new();
        for start in first..end {
            if (start > 0 && self.nodes[start].is_empty()) || self.cut_by_pin(start, end) {
                continue;
            }
            // 固定的詞可能排在後面，有固定段落時不能先裁掉。
            let max = if self.pins.is_empty() {
                MAX_TOLERATED_PER_SPAN
            } else {
                usize::MAX
            };
            let mut words = self.words(dict, start, end, max);
            let known = end > start + 1 || self.spells_a_word(start, &words);
            words.retain(|w| self.allowed(start, end, w.phrase.text));
            let typed = &self.syllables[start..end];
            if words.iter().any(|w| w.reading != typed) {
                words = best_readings(words, |w| w.score());
            } else if words.len() > MAX_PHRASES_PER_SPAN {
                // 依扣分後的 unigram 取前幾名，罕用讀音不佔名額。
                words.sort_by(|a, b| b.score().total_cmp(&a.score()));
            }
            let (mut exact, mut tolerated) = (0, 0);
            words.retain(|w| {
                let (count, max) = if w.tolerated == 0.0 {
                    (&mut exact, MAX_PHRASES_PER_SPAN)
                } else {
                    (&mut tolerated, MAX_TOLERATED_PER_SPAN)
                };
                *count += 1;
                *count <= max || dict.may_have_context_bonus(&w.reading, w.phrase.word)
            });
            let prevs = predecessors(dict, &self.nodes[start]);
            for w in words {
                let (word, log_prob) = (Some(w.phrase.word), w.phrase.log_prob);
                let (best, back) =
                    best_predecessor(dict, &prevs, start, word, &w.reading, log_prob);
                let penalty = w.penalty();
                column.push(Node {
                    start,
                    text: w.phrase.text.to_owned(),
                    word,
                    reading: (w.reading != typed).then_some(w.reading),
                    log_prob,
                    penalty,
                    tolerated: w.tolerated,
                    best: best + penalty,
                    back,
                });
            }
            if !known {
                // 保證網格連通：查不到的音節直接以注音呈現。
                let text = self.syllables[start].to_string();
                if self.allowed(start, end, &text) {
                    let log_prob = UNKNOWN_LOG_PROB;
                    let (best, back) = best_predecessor(dict, &prevs, start, None, &[], log_prob);
                    column.push(Node {
                        start,
                        text,
                        word: None,
                        reading: None,
                        log_prob,
                        penalty: WORD_PENALTY,
                        tolerated: 0.0,
                        best: best + WORD_PENALTY,
                        back,
                    });
                }
            }
        }
        self.nodes.push(column);
    }

    /// 尾端剛加上的原樣字元：唯一的一個節點，分數不影響其他選擇。
    fn push_literal(&mut self, dict: &impl Dictionary, c: char) {
        let end = self.units.len();
        let start = end - 1;
        let text = c.to_string();
        if self.allowed(start, end, &text) {
            self.push_only(dict, start, text);
        } else {
            self.nodes.push(Vec::new());
        }
    }

    /// 從 `start` 到尾端只有 `text` 這一種可能：不是詞庫裡的詞，分數不影響其他選擇。
    fn push_only(&mut self, dict: &impl Dictionary, start: usize, text: String) {
        let prevs = predecessors(dict, &self.nodes[start]);
        let (best, back) = best_predecessor(dict, &prevs, start, None, &[], 0.0);
        self.nodes.push(vec![Node {
            start,
            text,
            word: None,
            reading: None,
            log_prob: 0.0,
            penalty: 0.0,
            tolerated: 0.0,
            best,
            back,
        }]);
    }

    /// 換成了別的文字、而且符合 `at` 的固定段落。
    pub(crate) fn replaced(&self, at: impl Fn(&Pin) -> bool) -> Option<&Pin> {
        let mut pins = self.pins.iter();
        pins.find(|p| p.replacement.is_some() && at(p))
    }

    /// 刪掉尾端的一格。
    pub fn pop(&mut self) -> Option<Unit> {
        let unit = self.units.pop()?;
        self.syllables.pop();
        self.choices.pop();
        self.nodes.pop();
        Some(unit)
    }

    pub fn clear(&mut self) {
        *self = Self::new().with_tolerance(self.tolerance);
    }

    /// 刪掉前 `count` 個音節並重建網格（只在組字區溢出時發生）。之後的固定段落跟著前移。
    pub fn drain_front(&mut self, dict: &impl Dictionary, count: usize) {
        let count = count.min(self.units.len());
        let rest = self.units.split_off(count);
        self.pins.retain(|p| p.start >= count);
        for p in &mut self.pins {
            p.start -= count;
        }
        self.units.clear();
        self.syllables.clear();
        self.choices.clear();
        self.nodes = vec![Vec::new()];
        for u in rest {
            self.push_unit(dict, u);
        }
    }

    /// 在第 `at` 個音節之前插入一個音節（`at == len()` 等同 [`push`](Self::push)）。
    ///
    /// 結尾在 `at` 之前的欄不受影響，只重算其後的欄，所以成本與插入點之後的長度成正比。
    /// 插在固定段落中間會解除那個固定；之後的固定跟著後移。
    pub fn insert(&mut self, dict: &impl Dictionary, at: usize, syllable: Syllable) {
        self.insert_unit(dict, at, Unit::Syllable(syllable));
    }

    /// 在第 `at` 格之前插入 `whole`，或改插入 `splits` 中的一種切法：哪一種整句分數最高？
    /// 不改變網格，回傳要插入的音節。
    pub fn best_split(
        &self,
        dict: &impl Dictionary,
        at: usize,
        whole: Syllable,
        splits: &Splits,
    ) -> Vec<Syllable> {
        if splits.pairs.is_empty() {
            return vec![whole];
        }
        let score = |syllables: &[Syllable]| {
            let mut trial = self.clone();
            for (i, &s) in syllables.iter().enumerate() {
                trial.insert(dict, at + i, s);
            }
            trial.best_score()
        };
        let penalty = if splits.out_of_order {
            OUT_OF_ORDER_PENALTY
        } else {
            0.0
        };
        let mut best = (score(&[whole]) + penalty, vec![whole]);
        for split in &splits.pairs {
            let split_score = score(split);
            if split_score > best.0 {
                best = (split_score, split.to_vec());
            }
        }
        best.1
    }

    /// 目前最高的整句分數；沒有音節時是 0。
    pub(crate) fn best_score(&self) -> f64 {
        let last = &self.nodes[self.len()];
        argmax(last).map_or(0.0, |i| last[i].best)
    }

    /// 在第 `at` 格之前插入一個原樣字元，規則同 [`insert`](Self::insert)。
    pub fn insert_literal(&mut self, dict: &impl Dictionary, at: usize, c: char) {
        self.insert_unit(dict, at, Unit::Literal(c));
    }

    fn insert_unit(&mut self, dict: &impl Dictionary, at: usize, unit: Unit) {
        let at = at.min(self.units.len());
        let from = self.shift_pins(at, |p| p.start < at && at < p.end(), 1);
        let rest = self.truncate(from);
        let (before, after) = rest.split_at(at - from);
        for &u in before.iter().chain([unit].iter()).chain(after) {
            self.push_unit(dict, u);
        }
    }

    /// 刪掉第 `at` 格（0 起算），回傳被刪的那格；超出範圍時不做事。
    /// 刪到固定段落裡的音節會解除那個固定；之後的固定跟著前移。
    pub fn remove(&mut self, dict: &impl Dictionary, at: usize) -> Option<Unit> {
        if at >= self.units.len() {
            return None;
        }
        let from = self.shift_pins(at, |p| p.start <= at && at < p.end(), -1);
        let mut rest = self.truncate(from);
        let removed = rest.remove(at - from);
        for u in rest {
            self.push_unit(dict, u);
        }
        Some(removed)
    }

    /// 解除 `hit` 選中的固定，把從 `at` 開始的固定移動 `delta` 格。
    /// 回傳需要重算的起點：`at`，或被解除的固定的起點（取較前者）。
    fn shift_pins(&mut self, at: usize, hit: impl Fn(&Pin) -> bool, delta: isize) -> usize {
        let mut from = at;
        self.pins.retain(|p| {
            if hit(p) {
                from = from.min(p.start);
                false
            } else {
                true
            }
        });
        for p in &mut self.pins {
            if p.start >= at {
                p.start = p.start.saturating_add_signed(delta);
            }
        }
        from
    }

    /// 只留前 `len` 格，回傳被切掉的部分。
    fn truncate(&mut self, len: usize) -> Vec<Unit> {
        self.nodes.truncate(len + 1);
        self.syllables.truncate(len);
        self.choices.truncate(len);
        self.units.split_off(len)
    }

    /// 目前分數最高的整句。
    pub fn best(&self) -> Vec<Segment> {
        let mut end = self.syllables.len();
        let Some(mut index) = argmax(&self.nodes[end]) else {
            return Vec::new();
        };
        let mut segments = Vec::new();
        loop {
            let node = &self.nodes[end][index];
            segments.push(self.segment(node, end));
            match node.back {
                Some(prev) => {
                    end = node.start;
                    index = prev;
                }
                None => break,
            }
        }
        segments.reverse();
        segments
    }

    /// 從 `prev`（句首為 `None`）走到結尾在 `end` 的 `node` 的分數，含前文的加分。
    fn step(&self, dict: &impl Dictionary, prev: Option<&Node>, node: &Node, end: usize) -> f64 {
        let reading = node
            .reading
            .as_deref()
            .unwrap_or(&self.syllables[node.start..end]);
        let score = match prev {
            Some(p) => transition(dict, bigrams_after(dict, p.word), node.word, node.log_prob),
            None => f64::from(node.log_prob),
        };
        let before = prev.and_then(|p| p.word);
        score
            + node
                .word
                .map_or(0.0, |w| dict.context_bonus(before, reading, w))
    }

    fn segment(&self, node: &Node, end: usize) -> Segment {
        let typed = &self.syllables[node.start..end];
        Segment {
            text: node.text.clone(),
            word: node.word,
            syllables: end - node.start,
            reading: node.reading.clone().unwrap_or_else(|| typed.to_vec()),
            replacement: self
                .replaced(|p| p.start == node.start)
                .and_then(|p| p.replacement.clone()),
        }
    }

    /// 分數最高的前 `n` 個整句，依分數由高到低，文字不重複。
    ///
    /// 由句尾往回做 A* 搜尋：部分假設是「某個節點到句尾」的一段，已知分數 g 是這個節點之後
    /// 所有轉移的分數，啟發值是 Viterbi 算好的「句首到這個節點的最佳分數」。啟發值是精確的，
    /// 所以完整的句子會依分數高低依序被取出。斷詞不同但文字相同的句子只留分數最高的。
    /// 只在需要時（評測、選字）呼叫，不影響一般打字的延遲。
    pub fn n_best(&self, dict: &impl Dictionary, n: usize) -> Vec<Hypothesis> {
        use std::collections::{BinaryHeap, HashSet};

        let end = self.syllables.len();
        let mut results = Vec::new();
        if n == 0 || end == 0 {
            return results;
        }
        // links[k] = (結尾位置, 節點索引, 下一個詞的 link)；由後往前串成一條路徑。
        let mut links: Vec<(usize, usize, Option<usize>)> = Vec::new();
        let mut heap = BinaryHeap::new();
        for (i, node) in self.nodes[end].iter().enumerate() {
            links.push((end, i, None));
            heap.push(Partial {
                f: node.best,
                g: 0.0,
                link: links.len() - 1,
            });
        }
        let mut seen = HashSet::new();
        let mut pops = 0;
        while let Some(Partial { g, link, .. }) = heap.pop() {
            pops += 1;
            if pops > MAX_NBEST_POPS {
                break;
            }
            let (e, i, _) = links[link];
            let node = &self.nodes[e][i];
            if node.start == 0 {
                let (segments, tolerance_penalty) = self.path(&links, link);
                let text: String = segments.iter().map(|s| s.text.as_str()).collect();
                if seen.insert(text) {
                    results.push(Hypothesis {
                        segments,
                        score: node.best + g,
                        tolerance_penalty,
                    });
                    if results.len() == n {
                        break;
                    }
                }
                continue;
            }
            for (pi, prev) in self.nodes[node.start].iter().enumerate() {
                let g2 = g + self.step(dict, Some(prev), node, e) + node.penalty;
                links.push((node.start, pi, Some(link)));
                heap.push(Partial {
                    f: prev.best + g2,
                    g: g2,
                    link: links.len() - 1,
                });
            }
        }
        results
    }

    /// 對 `words` 的每一個 `(起點, 終點, 文字)`，經過它、分數最高的整句；網格裡沒有這個詞時是 `None`。
    ///
    /// 句首到每個節點的最佳分數 Viterbi 已經算好，這裡只由後往前補上節點到句尾的部分，一次算完
    /// 所有的詞；詞都在句尾結束時完全不必補。
    pub(crate) fn best_through(
        &self,
        dict: &impl Dictionary,
        words: &[(usize, usize, &str)],
    ) -> Vec<Option<Hypothesis>> {
        let len = self.len();
        let first_end = words.iter().map(|w| w.1).min().unwrap_or(len);
        // rest[j][i]：nodes[j][i] 之後到句尾的最佳分數，以及下一個詞 (結尾, 索引)。
        type Rest = (f64, Option<(usize, usize)>);
        let mut rest: Vec<Vec<Rest>> = self
            .nodes
            .iter()
            .map(|column| vec![(f64::NEG_INFINITY, None); column.len()])
            .collect();
        rest[len].fill((0.0, None));
        for end in (first_end + 1..=len).rev() {
            for (i, node) in self.nodes[end].iter().enumerate() {
                let after = rest[end][i].0;
                if node.start < first_end || after == f64::NEG_INFINITY {
                    continue;
                }
                for (p, prev) in self.nodes[node.start].iter().enumerate() {
                    let score = self.step(dict, Some(prev), node, end) + node.penalty + after;
                    if score > rest[node.start][p].0 {
                        rest[node.start][p] = (score, Some((end, i)));
                    }
                }
            }
        }
        let through = |&(start, end, text): &(usize, usize, &str)| {
            let column = self.nodes.get(end)?;
            let score = |i: usize| column[i].best + rest[end][i].0;
            let at = (0..column.len())
                .filter(|&i| column[i].start == start && column[i].text == text)
                .max_by(|&a, &b| score(a).total_cmp(&score(b)))?;
            if score(at) == f64::NEG_INFINITY {
                return None;
            }
            let mut path = Vec::new();
            let mut here = Some((end, at));
            while let Some((e, i)) = here {
                path.push((e, i));
                here = self.nodes[e][i].back.map(|b| (self.nodes[e][i].start, b));
            }
            path.reverse();
            let mut next = rest[end][at].1;
            while let Some((e, i)) = next {
                path.push((e, i));
                next = rest[e][i].1;
            }
            let nodes = path.iter().map(|&(e, i)| (e, &self.nodes[e][i]));
            Some(Hypothesis {
                segments: nodes.clone().map(|(e, n)| self.segment(n, e)).collect(),
                score: score(at),
                tolerance_penalty: nodes.map(|(_, n)| n.tolerated).sum(),
            })
        };
        words.iter().map(through).collect()
    }

    /// 解除和 `[start, end)` 重疊的固定。
    pub(crate) fn unpin_between(&mut self, dict: &impl Dictionary, start: usize, end: usize) {
        let pins = self.pins.iter();
        let overlapping = pins.filter(|p| p.start < end && start < p.end());
        if let Some(from) = overlapping.map(|p| p.start).min() {
            self.pins.retain(|p| p.end() <= start || end <= p.start);
            self.rebuild_from(dict, from);
        }
    }

    /// 從某個 link 往句尾走，組出整句的各段與容錯扣分總和。
    fn path(&self, links: &[(usize, usize, Option<usize>)], first: usize) -> (Vec<Segment>, f64) {
        let mut segments = Vec::new();
        let mut tolerated = 0.0;
        let mut cur = Some(first);
        while let Some(k) = cur {
            let (e, i, next) = links[k];
            let node = &self.nodes[e][i];
            segments.push(self.segment(node, e));
            tolerated += node.tolerated;
            cur = next;
        }
        (segments, tolerated)
    }

    /// 網格中文字恰好等於 `target` 的最佳路徑分數；網格裡沒有這句時為 `None`。
    ///
    /// 用來判斷首選錯誤時，正確的句子是「分數輸了」還是「根本不在網格裡」。
    /// 只接受每個音節對應一個字的句子（評測句都是如此）。
    pub fn path_score(&self, dict: &impl Dictionary, target: &str) -> Option<f64> {
        let chars: Vec<char> = target.chars().collect();
        if chars.len() != self.syllables.len() || chars.is_empty() {
            return None;
        }
        let matches = |start: usize, end: usize, node: &Node| {
            node.text.chars().eq(chars[start..end].iter().copied())
        };
        // best[j][i]：以 nodes[j][i] 結尾、且到這裡為止文字都相符的最佳分數。
        let mut best: Vec<Vec<Option<f64>>> = vec![Vec::new()];
        for end in 1..=chars.len() {
            let column = self.nodes[end]
                .iter()
                .map(|node| {
                    if !matches(node.start, end, node) {
                        return None;
                    }
                    if node.start == 0 {
                        return Some(self.step(dict, None, node, end) + node.penalty);
                    }
                    self.nodes[node.start]
                        .iter()
                        .zip(&best[node.start])
                        .filter_map(|(prev, score)| {
                            score.map(|s| s + self.step(dict, Some(prev), node, end))
                        })
                        .max_by(f64::total_cmp)
                        .map(|s| s + node.penalty)
                })
                .collect();
            best.push(column);
        }
        best[chars.len()]
            .iter()
            .flatten()
            .copied()
            .max_by(f64::total_cmp)
    }
}

/// N-best 搜尋中的部分假設，依 f = 啟發值 + g 排序。
struct Partial {
    f: f64,
    g: f64,
    link: usize,
}

impl PartialEq for Partial {
    fn eq(&self, other: &Self) -> bool {
        self.f.total_cmp(&other.f).is_eq()
    }
}

impl Eq for Partial {}

impl PartialOrd for Partial {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Partial {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.f.total_cmp(&other.f)
    }
}

/// 一個可能的前一詞：到它為止的最佳分數，以及它的 bigram。
struct Predecessor {
    best: f64,
    word: Option<WordId>,
    after: BigramRange,
}

fn predecessors(dict: &impl Dictionary, nodes: &[Node]) -> Vec<Predecessor> {
    nodes
        .iter()
        .map(|n| Predecessor {
            best: n.best,
            word: n.word,
            after: bigrams_after(dict, n.word),
        })
        .collect()
}

fn bigrams_after(dict: &impl Dictionary, word: Option<WordId>) -> BigramRange {
    word.map_or_else(BigramRange::default, |w| dict.bigrams_after(w))
}

fn best_predecessor(
    dict: &impl Dictionary,
    prevs: &[Predecessor],
    start: usize,
    word: Option<WordId>,
    reading: &[Syllable],
    log_prob: f32,
) -> (f64, Option<usize>) {
    let learned = word.filter(|&w| dict.may_have_context_bonus(reading, w));
    let bonus = |prev| learned.map_or(0.0, |w| dict.context_bonus(prev, reading, w));
    if start == 0 {
        return (f64::from(log_prob) + bonus(None), None);
    }
    prevs
        .iter()
        .enumerate()
        .map(|(i, prev)| {
            (
                prev.best + transition(dict, prev.after, word, log_prob) + bonus(prev.word),
                Some(i),
            )
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .expect("caller skips positions without predecessors")
}

/// `phrase` 接在 bigram 為 `after` 的前一詞之後的分數，加上讀音類別扣分；用來比較同一個位置的同音詞。
pub(crate) fn phrase_score_after(
    dict: &impl Dictionary,
    after: BigramRange,
    phrase: &Phrase<'_>,
) -> f64 {
    transition(dict, after, Some(phrase.word), phrase.log_prob) + variant_penalty(phrase.variant)
}

/// 這串音節最佳轉換接在 bigram 為 `after` 的前一詞之後的分數，可以直接和 [`phrase_score_after`] 比較。
/// 不計前一詞和其中第一個詞的 bigram。
pub(crate) fn combination_score_after(
    dict: &impl Dictionary,
    after: BigramRange,
    syllables: &[Syllable],
) -> f64 {
    let score = best_as_phrase_score(dict, syllables);
    transition(dict, after, None, score as f32)
}

/// 在 bigram 為 `after` 的前一詞之後接上一個 unigram 為 `log_prob` 的詞 `word` 的對數機率。
pub(crate) fn transition(
    dict: &impl Dictionary,
    after: BigramRange,
    word: Option<WordId>,
    log_prob: f32,
) -> f64 {
    let unigram = f64::from(log_prob);
    match word.and_then(|w| dict.bigram_in(after, w)) {
        Some(b) => {
            (LAMBDA * 10f64.powf(f64::from(b)) + (1.0 - LAMBDA) * 10f64.powf(unigram)).log10()
        }
        None => unigram + (1.0 - LAMBDA).log10(),
    }
}

fn argmax(nodes: &[Node]) -> Option<usize> {
    (0..nodes.len()).max_by(|&a, &b| nodes[a].best.total_cmp(&nodes[b].best))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dict::{BaseDict, DictBuilder, Variant};

    fn syl(s: &str) -> Vec<Syllable> {
        s.split_whitespace().map(|x| x.parse().unwrap()).collect()
    }

    fn texts(segments: &[Segment]) -> Vec<&str> {
        segments.iter().map(|s| s.text.as_str()).collect()
    }

    fn dict_bytes() -> Vec<u8> {
        let mut b = DictBuilder::new();
        let p = Variant::Primary;
        b.add_phrase("你", &syl("ㄋㄧˇ"), -2.5, p);
        b.add_phrase("擬", &syl("ㄋㄧˇ"), -5.0, p);
        b.add_phrase("好", &syl("ㄏㄠˇ"), -2.4, p);
        b.add_phrase("你好", &syl("ㄋㄧˇ ㄏㄠˇ"), -4.0, p);
        // 「是」單獨最常見，但「市」接「場」的 bigram 很強。
        b.add_phrase("是", &syl("ㄕˋ"), -1.5, p);
        b.add_phrase("市", &syl("ㄕˋ"), -3.5, p);
        b.add_phrase("場", &syl("ㄔㄤˇ"), -3.0, p);
        b.add_phrase("廠", &syl("ㄔㄤˇ"), -3.2, p);
        b.add_bigram("市", "場", -0.3);
        b.build()
    }

    #[test]
    fn prefers_the_whole_word() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let segments = decode(&dict, &syl("ㄋㄧˇ ㄏㄠˇ"));
        assert_eq!(texts(&segments), ["你好"]);
        assert_eq!(segments[0].syllables, 2);
    }

    #[test]
    fn later_syllables_change_earlier_choices() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        assert_eq!(texts(&decode(&dict, &syl("ㄕˋ"))), ["是"]);
        assert_eq!(texts(&decode(&dict, &syl("ㄕˋ ㄔㄤˇ"))), ["市", "場"]);
    }

    #[test]
    fn unknown_syllables_are_shown_as_zhuyin() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let segments = decode(&dict, &syl("ㄋㄧˇ ㄅㄚ ㄏㄠˇ"));
        assert_eq!(texts(&segments), ["你", "ㄅㄚ", "好"]);
        assert_eq!(segments[1].word, None);
    }

    #[test]
    fn incremental_lattice_matches_full_decode() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let mut lattice = Lattice::new();
        for s in syl("ㄕˋ ㄔㄤˇ ㄋㄧˇ") {
            lattice.push(&dict, s);
        }
        assert_eq!(texts(&lattice.best()), ["市", "場", "你"]);
        lattice.pop();
        lattice.push(&dict, syl("ㄏㄠˇ")[0]);
        assert_eq!(lattice.best(), decode(&dict, &syl("ㄕˋ ㄔㄤˇ ㄏㄠˇ")));
        lattice.drain_front(&dict, 2);
        assert_eq!(texts(&lattice.best()), ["好"]);
        assert_eq!(lattice.len(), 1);
    }

    #[test]
    fn insert_and_remove_match_full_decode() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let mut lattice = Lattice::new();
        for s in syl("ㄕˋ ㄏㄠˇ") {
            lattice.push(&dict, s);
        }
        // 中間插入：前面的欄照舊，後面的欄重算，結果要和從頭解碼一樣。
        lattice.insert(&dict, 1, syl("ㄔㄤˇ")[0]);
        assert_eq!(lattice.syllables(), syl("ㄕˋ ㄔㄤˇ ㄏㄠˇ"));
        assert_eq!(lattice.best(), decode(&dict, &syl("ㄕˋ ㄔㄤˇ ㄏㄠˇ")));
        lattice.insert(&dict, 0, syl("ㄋㄧˇ")[0]);
        assert_eq!(lattice.best(), decode(&dict, &syl("ㄋㄧˇ ㄕˋ ㄔㄤˇ ㄏㄠˇ")));

        assert_eq!(
            lattice.remove(&dict, 1),
            Some(Unit::Syllable(syl("ㄕˋ")[0]))
        );
        assert_eq!(lattice.best(), decode(&dict, &syl("ㄋㄧˇ ㄔㄤˇ ㄏㄠˇ")));
        assert_eq!(lattice.remove(&dict, 3), None, "out of range");
        assert_eq!(
            lattice.remove(&dict, 2),
            Some(Unit::Syllable(syl("ㄏㄠˇ")[0]))
        );
        assert_eq!(lattice.best(), decode(&dict, &syl("ㄋㄧˇ ㄔㄤˇ")));
        lattice.insert(&dict, 99, syl("ㄏㄠˇ")[0]);
        assert_eq!(
            lattice.syllables(),
            syl("ㄋㄧˇ ㄔㄤˇ ㄏㄠˇ"),
            "clamped to the end"
        );
    }

    #[test]
    fn pinned_words_are_hard_constraints() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let mut l = lattice(&dict, "ㄋㄧˇ ㄏㄠˇ ㄕˋ ㄔㄤˇ");
        assert_eq!(texts(&l.best()), ["你好", "市", "場"]);
        // 固定「擬」：「你好」跨過它的邊界，不能再用。
        assert!(l.pin(&dict, 0, 1, "擬"));
        assert_eq!(texts(&l.best()), ["擬", "好", "市", "場"]);
        // 固定「是」：即使「市場」的 bigram 較強也不能改掉它。
        assert!(l.pin(&dict, 2, 1, "是"));
        assert_eq!(texts(&l.best()), ["擬", "好", "是", "場"]);
        // N-best 也遵守固定。
        for h in l.n_best(&dict, 10) {
            assert!(h.text().starts_with("擬好是"), "{}", h.text());
        }
        // 查不到的詞不能固定。
        assert!(!l.pin(&dict, 0, 2, "擬好"));
        assert_eq!(l.pins().len(), 2);
        l.unpin_all(&dict);
        assert_eq!(texts(&l.best()), ["你好", "市", "場"]);
    }

    #[test]
    fn new_pins_replace_overlapping_ones() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let mut l = lattice(&dict, "ㄋㄧˇ ㄏㄠˇ");
        assert!(l.pin(&dict, 0, 1, "擬"));
        assert!(l.pin(&dict, 0, 2, "你好"));
        assert_eq!(l.pins().len(), 1);
        assert_eq!(texts(&l.best()), ["你好"]);
    }

    #[test]
    fn editing_moves_or_releases_pins() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let mut l = lattice(&dict, "ㄋㄧˇ ㄏㄠˇ ㄕˋ");
        assert!(l.pin(&dict, 2, 1, "市"));
        // 前面插入：固定跟著後移。
        l.insert(&dict, 0, syl("ㄕˋ")[0]);
        assert_eq!(l.pins()[0].start, 3);
        assert_eq!(texts(&l.best()).last(), Some(&"市"));
        // 前面刪除：固定跟著前移。
        l.remove(&dict, 0);
        assert_eq!(l.pins()[0].start, 2);
        assert_eq!(texts(&l.best()), ["你好", "市"]);
        // 插在固定段落中間：解除。
        assert!(l.pin(&dict, 0, 2, "你好"));
        l.insert(&dict, 1, syl("ㄕˋ")[0]);
        assert_eq!(l.pins().len(), 1, "only 市 remains pinned");
        assert_eq!(l.best(), {
            let mut fresh = lattice(&dict, "ㄋㄧˇ ㄕˋ ㄏㄠˇ ㄕˋ");
            fresh.pin(&dict, 3, 1, "市");
            fresh.best()
        });
        // 刪掉固定段落裡的音節：解除。
        l.remove(&dict, 3);
        assert!(l.pins().is_empty());
        // 溢出送出前段：前段的固定消失，後面的前移。
        let mut l = lattice(&dict, "ㄋㄧˇ ㄏㄠˇ ㄕˋ");
        assert!(l.pin(&dict, 0, 1, "擬"));
        assert!(l.pin(&dict, 2, 1, "市"));
        l.drain_front(&dict, 2);
        assert_eq!(
            l.pins(),
            [Pin {
                start: 0,
                syllables: 1,
                text: "市".into(),
                replacement: None,
            }]
        );
        assert_eq!(texts(&l.best()), ["市"]);
    }

    #[test]
    fn uncommon_readings_rarely_win() {
        // unigram 不分讀音：「給」的罕用讀音 ㄐㄧˇ 沿用常用讀音的高分，扣分後要輸給「幾」。
        let mut b = DictBuilder::new();
        b.add_phrase("給", &syl("ㄐㄧˇ"), -2.5, Variant::Uncommon);
        b.add_phrase("幾", &syl("ㄐㄧˇ"), -3.5, Variant::Primary);
        let bytes = b.build();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        assert_eq!(texts(&decode(&dict, &syl("ㄐㄧˇ"))), ["幾"]);
        let l = lattice(&dict, "ㄐㄧˇ");
        let all = l.n_best(&dict, 5);
        assert_eq!(
            all.iter().map(Hypothesis::text).collect::<Vec<_>>(),
            ["幾", "給"]
        );
        let s = l.path_score(&dict, "給").unwrap();
        assert!(
            (s - all[1].score).abs() < 1e-9,
            "path_score includes penalties"
        );
    }

    #[test]
    fn uncommon_readings_do_not_take_span_slots() {
        // 罕用讀音的高 unigram 不能把常用讀音擠出每段候選上限。
        let mut b = DictBuilder::new();
        for i in 0..MAX_PHRASES_PER_SPAN {
            let c = char::from_u32(0x4E00 + i as u32).unwrap().to_string();
            b.add_phrase(&c, &syl("ㄅㄚ"), -1.0, Variant::Uncommon);
        }
        b.add_phrase("八", &syl("ㄅㄚ"), -4.0, Variant::Primary);
        let bytes = b.build();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        assert_eq!(texts(&decode(&dict, &syl("ㄅㄚ"))), ["八"]);
    }

    fn lattice(dict: &impl Dictionary, zhuyin: &str) -> Lattice {
        let mut l = Lattice::new();
        for s in syl(zhuyin) {
            l.push(dict, s);
        }
        l
    }

    #[test]
    fn n_best_lists_distinct_sentences_by_score() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let l = lattice(&dict, "ㄕˋ ㄔㄤˇ");
        let all = l.n_best(&dict, 100);
        let texts: Vec<String> = all.iter().map(Hypothesis::text).collect();
        assert_eq!(texts.len(), 4, "{texts:?}");
        assert_eq!(texts[0], "市場");
        assert_eq!(all[0].segments, l.best());
        assert!(all.windows(2).all(|w| w[0].score >= w[1].score));
        // 每個候選句的分數，就是網格中這段文字的最佳路徑分數。
        for h in &all {
            let s = l.path_score(&dict, &h.text()).unwrap();
            assert!(
                (s - h.score).abs() < 1e-9,
                "{}: {s} vs {}",
                h.text(),
                h.score
            );
        }
        assert_eq!(l.n_best(&dict, 2).len(), 2);
    }

    #[test]
    fn n_best_merges_segmentations_of_the_same_text() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        // 「你好」可以是一個詞，也可以是「你」＋「好」，只算一句。
        let texts: Vec<String> = lattice(&dict, "ㄋㄧˇ ㄏㄠˇ")
            .n_best(&dict, 10)
            .iter()
            .map(Hypothesis::text)
            .collect();
        assert_eq!(texts, ["你好", "擬好"]);
    }

    #[test]
    fn path_score_is_none_for_sentences_outside_the_lattice() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let l = lattice(&dict, "ㄕˋ ㄔㄤˇ");
        assert!(l.path_score(&dict, "是場").is_some());
        assert_eq!(l.path_score(&dict, "試場"), None);
        assert_eq!(l.path_score(&dict, "市"), None);
        assert!(Lattice::new().n_best(&dict, 5).is_empty());
    }

    #[test]
    fn n_best_reports_tolerance_penalty_on_tolerated_hypotheses() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        // 打「ㄕ ㄔㄤˇ」（第一聲），靠漏調容錯才能拿到「市場」（ㄕˋ ㄔㄤˇ）。
        let mut l = Lattice::new().with_tolerance(Tolerance::default());
        for s in syl("ㄕ ㄔㄤˇ") {
            l.push(&dict, s);
        }
        let all = l.n_best(&dict, 10);
        let market = all
            .iter()
            .find(|h| h.text() == "市場")
            .expect("漏調容錯應產生「市場」");
        assert!(
            market.tolerance_penalty < 0.0,
            "容錯候選句應帶負的 tolerance_penalty：{}",
            market.tolerance_penalty
        );
        // 照打「ㄕˋ ㄔㄤˇ」時所有候選句的 tolerance_penalty 都是 0。
        let exact = lattice(&dict, "ㄕˋ ㄔㄤˇ").n_best(&dict, 10);
        assert!(exact.iter().all(|h| h.tolerance_penalty == 0.0));
    }

    #[test]
    fn empty_input_gives_nothing() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        assert!(decode(&dict, &[]).is_empty());
    }
}
