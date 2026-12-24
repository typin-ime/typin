//! `ime-bench run`：把評測句經組字狀態機打完，計算指標並與前一次比較。
//!
//! 每一句轉成大千按鍵序列，送進一個依引擎組態（[`Layers`]）建立的新 [`Composer`]，
//! 最後按 Enter，比對送出的文字。這和測試走的是同一條程式路徑（Seam A）；
//! `ime-bench compare` 的「不得變錯」比較也走這裡，只是用兩種組態各跑一次。

use crate::config::{EngineConfig, FrozenUserDict, Layers};
use crate::paired;
use ime_core::gold::{self, Sentence, Status};
use ime_core::{
    Composer, Dictionary, Effect, FuzzySounds, Key, KeyEvent, Syllable, daqian_keys,
    neighbouring_keys,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

pub const SCHEMA: u32 = 1;

/// 一個子集（黃金集或自動標註集）的指標。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Metrics {
    pub sentences: usize,
    pub chars: usize,
    /// 整句完全正確的句數。
    pub correct: usize,
    /// 首選正確率（0–1）。
    pub sentence_accuracy: f64,
    /// 送出文字與正確文字的字元編輯距離總和。
    pub char_errors: usize,
    /// 字錯誤率（0–1）。
    pub cer: f64,
    /// 估計的選字次數總和（見 [`selections`]）。
    pub selections: usize,
    pub selections_per_sentence: f64,
    pub keys: usize,
    pub latency_p50_us: f64,
    pub latency_p99_us: f64,
    pub latency_max_us: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Failure {
    pub id: String,
    pub expected: String,
    pub got: String,
}

/// 一次評測的完整結果，存成 JSON 供之後比較。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunResult {
    pub schema: u32,
    pub created_unix: u64,
    /// `release` 或 `debug`；延遲只有 release 有意義。
    pub profile: String,
    /// 受測的引擎，例如 `typin`。舊結果沒有這一欄，讀成空字串。
    #[serde(default)]
    pub engine: String,
    pub dict: String,
    /// 以 `--config` 指定的引擎組態；預設組態不寫這一欄。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<EngineConfig>,
    pub gold_files: Vec<String>,
    /// 鍵為 `verified`（黃金集）或 `auto`（自動標註集）。
    pub subsets: BTreeMap<String, Metrics>,
    /// 評測過的所有句子編號。
    pub evaluated: Vec<String>,
    /// 各子集的句子編號，鍵同 `subsets`；分子集做配對檢定時要用。合起來就是 `evaluated`，
    /// 後者為了和舊結果互相比較而保留。舊結果沒有這一欄，讀成空的。
    #[serde(default)]
    pub subset_ids: BTreeMap<String, Vec<String>>,
    pub failures: Vec<Failure>,
}

/// 讀取評測句：路徑可以是檔案或資料夾（資料夾內所有 `.tsv`）；不存在的路徑略過。
pub fn load(paths: &[String]) -> Result<(Vec<Sentence>, Vec<String>), String> {
    let mut files = Vec::new();
    for p in paths {
        let path = Path::new(p);
        if path.is_dir() {
            let mut found: Vec<_> = std::fs::read_dir(path)
                .map_err(|e| format!("{p}: {e}"))?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|f| f.extension().is_some_and(|x| x == "tsv"))
                .collect();
            found.sort();
            files.extend(found);
        } else if path.is_file() {
            files.push(path.to_path_buf());
        }
    }
    let mut sentences = Vec::new();
    let mut ids = HashSet::new();
    for f in &files {
        let text = std::fs::read_to_string(f).map_err(|e| format!("{}: {e}", f.display()))?;
        for s in gold::parse(&text).map_err(|e| format!("{}: {e}", f.display()))? {
            if !ids.insert(s.id.clone()) {
                return Err(format!("{}: duplicate id {}", f.display(), s.id));
            }
            sentences.push(s);
        }
    }
    let names = files.iter().map(|f| f.display().to_string()).collect();
    Ok((sentences, names))
}

/// 模擬使用者怎麼打聲調。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Tones {
    /// 每個聲調都打。
    #[default]
    Typed,
    /// 聲調一律按空白鍵帶過。
    Space,
    /// 完全不按聲調鍵，打完一個音節就接著打下一個。
    Omitted,
}

impl std::str::FromStr for Tones {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "typed" => Ok(Self::Typed),
            "space" => Ok(Self::Space),
            "omitted" => Ok(Self::Omitted),
            _ => Err(format!("{s}：只能是 typed、space 或 omitted")),
        }
    }
}

impl Tones {
    /// 打出這串音節的大千按鍵。
    pub(crate) fn keys(self, syllables: &[Syllable]) -> String {
        let mut keys = String::new();
        for s in syllables {
            keys.push_str(&daqian_keys(s));
            if self != Self::Typed {
                keys.pop(); // 聲調永遠是最後一個鍵
            }
            if self == Self::Space {
                keys.push(' ');
            }
        }
        keys
    }
}

/// 模擬使用者打錯什麼。每一句錯在哪裡由句子編號決定，所以每次評測都一樣。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mistakes {
    #[default]
    None,
    /// 每一句隨機挑一個鍵（空白鍵除外），按成它的鄰鍵。
    Slip,
    /// 分不清模糊音：每個音節在正確的音與混淆的音之間隨機挑一個。
    Fuzzy,
}

impl std::str::FromStr for Mistakes {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "none" => Ok(Self::None),
            "slip" => Ok(Self::Slip),
            "fuzzy" => Ok(Self::Fuzzy),
            _ => Err(format!("{s}：只能是 none、slip 或 fuzzy")),
        }
    }
}

/// 模擬使用者怎麼打一句。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Typing {
    pub tones: Tones,
    pub mistakes: Mistakes,
}

impl Typing {
    /// 打出這一句的大千按鍵。
    fn keys(self, sentence: &Sentence) -> String {
        let mut random = Random::seeded(&sentence.id);
        match self.mistakes {
            Mistakes::None => self.tones.keys(&sentence.syllables),
            Mistakes::Slip => {
                let mut keys: Vec<char> = self.tones.keys(&sentence.syllables).chars().collect();
                let hittable: Vec<usize> = (0..keys.len()).filter(|&i| keys[i] != ' ').collect();
                let at = hittable[random.below(hittable.len())];
                let near = neighbouring_keys(keys[at]);
                keys[at] = near[random.below(near.len())];
                keys.into_iter().collect()
            }
            Mistakes::Fuzzy => {
                let confuse = |s: &Syllable| {
                    let mut sounds = vec![*s];
                    let others = FuzzySounds::ALL.alternatives(s);
                    sounds.extend(others.into_iter().map(|(alt, _)| alt));
                    sounds[random.below(sounds.len())]
                };
                let heard: Vec<Syllable> = sentence.syllables.iter().map(confuse).collect();
                self.tones.keys(&heard)
            }
        }
    }
}

/// 可重現的亂數（splitmix64），種子是文字。
struct Random(u64);

impl Random {
    fn seeded(text: &str) -> Self {
        // FNV-1a
        let hash = |h: u64, b: u8| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        Self(text.bytes().fold(0xcbf2_9ce4_8422_2325, hash))
    }

    /// `[0, n)` 中的一個數。
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % n as u64) as usize
    }
}

/// 一句的評測結果。
pub struct Outcome {
    pub got: String,
    pub latencies_us: Vec<f64>,
}

/// 以 `layers` 組態打完一句並按 Enter，回傳送出的文字與每鍵延遲。
///
/// 每一句都用一個新的組字狀態機；`ime-bench run` 與 `compare` 都走這裡。
pub fn type_sentence<D: Dictionary + Copy>(
    dict: D,
    layers: &Layers,
    typing: Typing,
    sentence: &Sentence,
) -> Outcome {
    let mut composer = Composer::new(dict);
    for pack in &layers.packs {
        composer = composer.with_phrase_pack(Arc::clone(pack));
    }
    if layers.user.is_some() || layers.learned.is_some() {
        composer = composer.with_user_dict(Arc::new(FrozenUserDict {
            data: layers.user.clone().unwrap_or_default(),
            learned: layers.learned.clone().unwrap_or_default(),
        }));
    }
    if let Some(reranker) = &layers.reranker {
        composer = composer.with_reranker(Arc::clone(reranker));
    }
    if !sentence.surrounding.is_empty() {
        composer.set_surrounding_text(&sentence.surrounding);
    }
    let keys = typing.keys(sentence);
    let events = keys
        .chars()
        .map(|c| if c == ' ' { Key::Space } else { Key::Char(c) })
        .chain([Key::Enter])
        .map(|key| KeyEvent {
            strict_tones: !layers.tolerance.tones,
            strict_keys: !layers.tolerance.keys,
            fuzzy: layers.tolerance.fuzzy,
            mixed_english: layers.mixed_english,
            ..KeyEvent::plain(key)
        });
    let mut got = String::new();
    let mut latencies_us = Vec::new();
    for key in events {
        let start = Instant::now();
        let effects = composer.key(key);
        latencies_us.push(start.elapsed().as_secs_f64() * 1e6);
        for e in effects {
            if let Effect::Commit(t) = e {
                got.push_str(&t);
            }
        }
    }
    Outcome { got, latencies_us }
}

/// 用本專案的引擎、以 `layers` 組態評測。`Layers::default()` 只掛基礎詞庫。
pub fn run<D: Dictionary + Copy>(dict: D, layers: &Layers, sentences: &[Sentence]) -> RunResult {
    run_typing(dict, layers, Typing::default(), sentences)
}

/// 同 [`run`]，但模擬使用者漏打聲調或打錯。
pub fn run_typing<D: Dictionary + Copy>(
    dict: D,
    layers: &Layers,
    typing: Typing,
    sentences: &[Sentence],
) -> RunResult {
    let mut result = evaluate(sentences, |s| type_sentence(dict, layers, typing, s));
    result.engine = "typin".to_owned();
    result.engine.push_str(match typing.tones {
        Tones::Typed => "",
        Tones::Space => "（聲調都按空白鍵）",
        Tones::Omitted => "（不打聲調）",
    });
    result.engine.push_str(match typing.mistakes {
        Mistakes::None => "",
        Mistakes::Slip => "（每句一個鍵按到隔壁）",
        Mistakes::Fuzzy => "（分不清模糊音）",
    });
    result
}

/// 對同一份評測句各評測一次：先不給周邊文字，再給每句自己的周邊文字。回傳（沒有、有）。
pub fn run_context<D: Dictionary + Copy>(
    dict: D,
    layers: &Layers,
    sentences: &[Sentence],
) -> (RunResult, RunResult) {
    let mut bare = sentences.to_vec();
    for s in &mut bare {
        s.surrounding.clear();
    }
    (run(dict, layers, &bare), run(dict, layers, sentences))
}

/// 用任意引擎評測：`engine` 打完一句並按 Enter，回傳送出的文字與每鍵延遲。
///
/// 指標的定義只寫在這裡，所有引擎共用，分數才能並排比較。
pub fn evaluate(sentences: &[Sentence], mut engine: impl FnMut(&Sentence) -> Outcome) -> RunResult {
    let mut acc: BTreeMap<Status, (Metrics, Vec<f64>)> = BTreeMap::new();
    let mut subset_ids: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut failures = Vec::new();
    for s in sentences {
        subset_ids
            .entry(s.status.as_str().to_owned())
            .or_default()
            .push(s.id.clone());
        let outcome = engine(s);
        let (m, lat) = acc.entry(s.status).or_default();
        let errors = edit_distance(&s.text, &outcome.got);
        m.sentences += 1;
        m.chars += s.text.chars().count();
        m.char_errors += errors;
        m.selections += selections(&s.text, &outcome.got);
        m.keys += outcome.latencies_us.len();
        lat.extend(&outcome.latencies_us);
        if errors == 0 {
            m.correct += 1;
        } else {
            failures.push(Failure {
                id: s.id.clone(),
                expected: s.text.clone(),
                got: outcome.got,
            });
        }
    }
    let subsets = acc
        .into_iter()
        .map(|(status, (mut m, mut lat))| {
            m.sentence_accuracy = ratio(m.correct, m.sentences);
            m.cer = ratio(m.char_errors, m.chars);
            m.selections_per_sentence = ratio(m.selections, m.sentences);
            lat.sort_by(f64::total_cmp);
            m.latency_p50_us = percentile(&lat, 0.50);
            m.latency_p99_us = percentile(&lat, 0.99);
            m.latency_max_us = lat.last().copied().unwrap_or(0.0);
            (status.as_str().to_owned(), m)
        })
        .collect();
    RunResult {
        schema: SCHEMA,
        created_unix: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
        profile: if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
        .to_owned(),
        engine: String::new(),
        dict: String::new(),
        config: None,
        gold_files: Vec::new(),
        subsets,
        evaluated: sentences.iter().map(|s| s.id.clone()).collect(),
        subset_ids,
        failures,
    }
}

fn ratio(a: usize, b: usize) -> f64 {
    if b == 0 { 0.0 } else { a as f64 / b as f64 }
}

/// 已排序資料的百分位數（最近排名法）。
pub(crate) fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let rank = (p * sorted.len() as f64).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

/// 字元層級的編輯距離。
pub fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let substitute = prev[j - 1] + usize::from(a[i - 1] != b[j - 1]);
            cur[j] = substitute.min(prev[j] + 1).min(cur[j - 1] + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// 估計改到正確需要的選字次數：錯字的連續段數（每段選一次字）。
///
/// 這是選字功能完成前的近似；之後會改成實際模擬「移到錯處、選正確的詞、重算」。
/// 字數不同時（例如詞庫查不到而以注音佔位）退回編輯距離。
pub fn selections(expected: &str, got: &str) -> usize {
    let e: Vec<char> = expected.chars().collect();
    let g: Vec<char> = got.chars().collect();
    if e.len() != g.len() {
        return edit_distance(expected, got);
    }
    let mut runs = 0;
    let mut in_error = false;
    for (a, b) in e.iter().zip(&g) {
        let wrong = a != b;
        if wrong && !in_error {
            runs += 1;
        }
        in_error = wrong;
    }
    runs
}

/// 兩次都評測過的句子編號。
fn evaluated_in_both<'a>(old: &'a RunResult, new: &RunResult) -> HashSet<&'a str> {
    let new_ids: HashSet<&str> = new.evaluated.iter().map(String::as_str).collect();
    old.evaluated
        .iter()
        .map(String::as_str)
        .filter(|id| new_ids.contains(id))
        .collect()
}

/// 「不得變錯」：兩次都評測過、在 `before` 打對、在 `after` 打錯的句子，依編號排序。
///
/// 回傳 `after` 的錯誤輸出。反過來呼叫（`regressions(after, before)`）得到的是改對的句子，
/// 顯示的是 `before` 的錯誤輸出。
pub fn regressions<'a>(before: &RunResult, after: &'a RunResult) -> Vec<&'a Failure> {
    let both = evaluated_in_both(before, after);
    let before_fail: HashSet<&str> = before.failures.iter().map(|f| f.id.as_str()).collect();
    let mut broken: Vec<&Failure> = after
        .failures
        .iter()
        .filter(|f| both.contains(f.id.as_str()) && !before_fail.contains(f.id.as_str()))
        .collect();
    broken.sort_by(|a, b| a.id.cmp(&b.id));
    broken
}

/// `ime-bench compare` 的報告：兩種組態各子集的首選正確率，以及所有原本對、後來錯的句子。
pub fn compare_report(before: &RunResult, after: &RunResult) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let name = |r: &RunResult| {
        r.config
            .as_ref()
            .map_or_else(|| "預設組態".to_owned(), |c| c.name.clone())
    };
    let _ = writeln!(out, "A：{}\nB：{}", name(before), name(after));
    for (subset, b) in &after.subsets {
        let Some(a) = before.subsets.get(subset) else {
            continue;
        };
        let _ = writeln!(
            out,
            "{}：首選正確率 A {:.2}%（{}/{}）→ B {:.2}%（{}/{}）",
            subset_label(subset),
            a.sentence_accuracy * 100.0,
            a.correct,
            a.sentences,
            b.sentence_accuracy * 100.0,
            b.correct,
            b.sentences,
        );
    }
    let broken = regressions(before, after);
    let fixed = regressions(after, before);
    let _ = writeln!(
        out,
        "原本對、後來錯 {} 句；原本錯、後來對 {} 句",
        broken.len(),
        fixed.len()
    );
    // 閘門要看到每一句，所以不截斷（正確 ← B 送出）。
    for f in &broken {
        let _ = writeln!(out, "  變錯 {}：{} ← {}", f.id, f.expected, f.got);
    }
    out
}

/// `name` 子集的句子編號；從結果檔看不出來時是 `None`。
fn ids_in_subset<'a>(r: &'a RunResult, name: &str) -> Option<&'a [String]> {
    if let Some(ids) = r.subset_ids.get(name) {
        return Some(ids);
    }
    // 沒有 `subset_ids` 的舊結果：只有一個子集時，每一句都屬於它。
    let only_subset = r.subsets.len() == 1 && r.subsets.contains_key(name);
    (r.subset_ids.is_empty() && only_subset).then_some(r.evaluated.as_slice())
}

/// 一個子集的配對檢定：只看兩次都評測過的句子，報告首選正確率差距、信賴區間與 p 值。
fn paired_report(old: &RunResult, new: &RunResult, name: &str) -> String {
    let Some(ids) = ids_in_subset(new, name).or_else(|| ids_in_subset(old, name)) else {
        return "  配對檢定   兩份結果檔都沒有記錄句子屬於哪個子集，請重新評測其中一份\n"
            .to_owned();
    };
    let both = evaluated_in_both(old, new);
    let ids: HashSet<&str> = ids
        .iter()
        .map(String::as_str)
        .filter(|id| both.contains(id))
        .collect();
    if ids.is_empty() {
        return "  配對檢定   沒有兩次都評測過的句子\n".to_owned();
    }
    let count = |changed: Vec<&Failure>| {
        changed
            .iter()
            .filter(|f| ids.contains(f.id.as_str()))
            .count()
    };
    let fixed = count(regressions(new, old));
    let broken = count(regressions(old, new));
    let c = paired::paired_test(ids.len(), fixed, broken);
    let p = if c.p_value < 0.0001 {
        "p < 0.0001".to_owned()
    } else {
        format!("p = {:.4}", c.p_value)
    };
    format!(
        "  配對檢定   兩次都評測的 {} 句：改對 {fixed} 句、改錯 {broken} 句\n    首選正確率差距 {:+.2} 個百分點，95% 信賴區間 [{:+.2}, {:+.2}]（bootstrap {} 次）\n    McNemar 精確檢定 {p}\n",
        ids.len(),
        c.difference * 100.0,
        c.ci_low * 100.0,
        c.ci_high * 100.0,
        paired::RESAMPLES,
    )
}

/// 兩次評測的差異報告；配對檢定依子集分開計算。
pub fn diff(old: &RunResult, new: &RunResult) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    for (name, n) in &new.subsets {
        let label = subset_label(name);
        let Some(o) = old.subsets.get(name) else {
            let _ = writeln!(out, "{label}：前一次沒有這個子集");
            continue;
        };
        let _ = writeln!(
            out,
            "{label}（{} → {} 句）\n  首選正確率 {:.2}% → {:.2}%（{:+.2} 個百分點）\n  字錯誤率   {:.2}% → {:.2}%（{:+.2} 個百分點）\n  每句選字   {:.3} → {:.3}（{:+.3}）\n  每鍵延遲   p50 {:.1} → {:.1} µs、p99 {:.1} → {:.1} µs",
            o.sentences,
            n.sentences,
            o.sentence_accuracy * 100.0,
            n.sentence_accuracy * 100.0,
            (n.sentence_accuracy - o.sentence_accuracy) * 100.0,
            o.cer * 100.0,
            n.cer * 100.0,
            (n.cer - o.cer) * 100.0,
            o.selections_per_sentence,
            n.selections_per_sentence,
            n.selections_per_sentence - o.selections_per_sentence,
            o.latency_p50_us,
            n.latency_p50_us,
            o.latency_p99_us,
            n.latency_p99_us,
        );
        out.push_str(&paired_report(old, new, name));
    }
    let both = evaluated_in_both(old, new);
    let fixed = regressions(new, old);
    let broken = regressions(old, new);
    let _ = writeln!(
        out,
        "兩次都評測的 {} 句中：改對 {} 句、改錯 {} 句",
        both.len(),
        fixed.len(),
        broken.len()
    );
    // 「改錯」顯示新的錯誤輸出，「改對」顯示舊的錯誤輸出；各列前 10 句。
    for (title, list) in [("改錯", &broken), ("改對", &fixed)] {
        for f in list.iter().take(10) {
            let _ = writeln!(out, "  {title} {}：{} ← {}", f.id, f.expected, f.got);
        }
    }
    out
}

/// 一次評測的文字摘要：各子集的指標，加上前 `show` 句錯例。
pub fn report(r: &RunResult, show: usize) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    for name in ["verified", "auto"] {
        let label = subset_label(name);
        let Some(m) = r.subsets.get(name) else {
            let _ = writeln!(out, "{label}：0 句");
            continue;
        };
        let _ = writeln!(
            out,
            "{label}：{} 句、{} 字\n  首選正確率 {:.2}%（{}/{}）\n  字錯誤率   {:.2}%\n  每句選字   {:.3}（估計）\n  每鍵延遲   p50 {:.1} µs、p99 {:.1} µs、最慢 {:.1} µs（{} 鍵）",
            m.sentences,
            m.chars,
            m.sentence_accuracy * 100.0,
            m.correct,
            m.sentences,
            m.cer * 100.0,
            m.selections_per_sentence,
            m.latency_p50_us,
            m.latency_p99_us,
            m.latency_max_us,
            m.keys,
        );
    }
    if show > 0 && !r.failures.is_empty() {
        let _ = writeln!(out, "錯例（前 {show} 句；正確 ← 送出）：");
        for f in r.failures.iter().take(show) {
            let _ = writeln!(out, "  {}：{} ← {}", f.id, f.expected, f.got);
        }
    }
    out
}

pub fn subset_label(name: &str) -> &'static str {
    match name {
        "verified" => "黃金集（人工校對）",
        "auto" => "自動標註集（只看趨勢）",
        _ => "其他",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ime_core::{BaseDict, DictBuilder, Syllable, UserDictData, Variant};

    fn syl(s: &str) -> Vec<Syllable> {
        s.split_whitespace().map(|x| x.parse().unwrap()).collect()
    }

    fn sentence(id: &str, status: Status, text: &str, zhuyin: &str) -> Sentence {
        Sentence {
            id: id.into(),
            status,
            text: text.into(),
            syllables: syl(zhuyin),
            source: "test".into(),
            note: String::new(),
            surrounding: String::new(),
        }
    }

    fn dict_bytes() -> Vec<u8> {
        let mut b = DictBuilder::new();
        let p = Variant::Primary;
        b.add_phrase("你好", &syl("ㄋㄧˇ ㄏㄠˇ"), -4.0, p);
        b.add_phrase("你", &syl("ㄋㄧˇ"), -2.5, p);
        b.add_phrase("好", &syl("ㄏㄠˇ"), -2.4, p);
        b.add_phrase("是", &syl("ㄕˋ"), -1.5, p);
        b.add_phrase("市", &syl("ㄕˋ"), -3.5, p);
        b.build()
    }

    #[test]
    fn computes_metrics_per_subset() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let sentences = [
            sentence("a", Status::Verified, "你好", "ㄋㄧˇ ㄏㄠˇ"),
            sentence("b", Status::Verified, "市", "ㄕˋ"),
            sentence("c", Status::Auto, "你好", "ㄋㄧˇ ㄏㄠˇ"),
        ];
        let r = run(dict, &Layers::default(), &sentences);
        let v = &r.subsets["verified"];
        assert_eq!(
            (v.sentences, v.correct, v.chars, v.char_errors),
            (2, 1, 3, 1)
        );
        assert!((v.sentence_accuracy - 0.5).abs() < 1e-9);
        assert_eq!(v.selections, 1);
        assert_eq!(
            v.keys,
            (6 + 1) + (2 + 1),
            "keys plus one Enter per sentence"
        );
        assert_eq!(r.subsets["auto"].correct, 1);
        assert_eq!(
            r.failures,
            [Failure {
                id: "b".into(),
                expected: "市".into(),
                got: "是".into()
            }]
        );
    }

    #[test]
    fn evaluate_scores_any_engine() {
        // 任何引擎只要交出送出的文字與延遲，就用同一套定義算分。
        let sentences = [
            sentence("a", Status::Auto, "你好", "ㄋㄧˇ ㄏㄠˇ"),
            sentence("b", Status::Auto, "是", "ㄕˋ"),
        ];
        let r = evaluate(&sentences, |s| Outcome {
            got: if s.id == "a" {
                "你號".into()
            } else {
                s.text.clone()
            },
            latencies_us: vec![1.0, 3.0],
        });
        let m = &r.subsets["auto"];
        assert_eq!(
            (m.correct, m.char_errors, m.selections, m.keys),
            (1, 1, 1, 4)
        );
        assert_eq!(m.latency_max_us, 3.0);
        assert_eq!(r.failures.len(), 1);
        assert!(r.engine.is_empty(), "caller names the engine");
    }

    #[test]
    fn edit_distance_and_selections() {
        assert_eq!(edit_distance("版本", "坂本"), 1);
        assert_eq!(edit_distance("abc", ""), 3);
        assert_eq!(selections("今天天氣很好", "今天添器很好"), 1);
        assert_eq!(selections("今天天氣很好", "金天天氣很號"), 2);
        assert_eq!(selections("你好", "你好"), 0);
    }

    #[test]
    fn percentile_uses_nearest_rank() {
        let data: Vec<f64> = (1..=100).map(f64::from).collect();
        assert_eq!(percentile(&data, 0.5), 50.0);
        assert_eq!(percentile(&data, 0.99), 99.0);
        assert_eq!(percentile(&[], 0.5), 0.0);
    }

    #[test]
    fn diff_reports_fixed_and_broken() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let sentences = [
            sentence("a", Status::Auto, "你好", "ㄋㄧˇ ㄏㄠˇ"),
            sentence("b", Status::Auto, "市", "ㄕˋ"),
        ];
        let old = run(dict, &Layers::default(), &sentences);
        let mut new = old.clone();
        new.failures = vec![Failure {
            id: "a".into(),
            expected: "你好".into(),
            got: "你號".into(),
        }];
        let report = diff(&old, &new);
        assert!(report.contains("改對 1 句、改錯 1 句"), "{report}");
        assert!(report.contains("改錯 a：你好 ← 你號"), "{report}");
    }

    /// 依「是否打對」產生一份結果：`outcomes` 是（編號、子集、是否打對）。
    fn scored(outcomes: &[(String, Status, bool)]) -> RunResult {
        let sentences: Vec<Sentence> = outcomes
            .iter()
            .map(|(id, status, _)| sentence(id, *status, "是", "ㄕˋ"))
            .collect();
        let mut correct = outcomes.iter().map(|(_, _, ok)| *ok);
        evaluate(&sentences, |_| Outcome {
            got: if correct.next().unwrap() {
                "是"
            } else {
                "市"
            }
            .into(),
            latencies_us: vec![1.0],
        })
    }

    /// 黃金集 10 句改對 9 句、改錯 1 句；自動標註集 20 句完全沒變。
    fn before_and_after() -> (RunResult, RunResult) {
        let outcomes = |after: bool| -> Vec<_> {
            (0..10)
                .map(|i| (format!("g-{i}"), Status::Verified, (i > 0) == after))
                .chain((0..20).map(|i| (format!("cv-{i}"), Status::Auto, i % 2 == 0)))
                .collect()
        };
        (scored(&outcomes(false)), scored(&outcomes(true)))
    }

    /// 報告中某個子集的段落。
    fn section<'a>(report: &'a str, label: &str) -> &'a str {
        let start = report.find(label).unwrap_or_else(|| panic!("{report}"));
        let body = &report[start..];
        let end = body
            .match_indices('\n')
            .find(|(i, _)| !body[i + 1..].starts_with(' '))
            .map_or(body.len(), |(i, _)| i);
        &body[..end]
    }

    #[test]
    fn diff_tests_each_subset_separately() {
        let (old, new) = before_and_after();
        let report = diff(&old, &new);
        let gold = section(&report, "黃金集");
        assert!(gold.contains("10 句"), "{report}");
        assert!(gold.contains("改對 9 句、改錯 1 句"), "{report}");
        assert!(gold.contains("差距 +80.00 個百分點"), "{report}");
        // 2 × (1 + 10) / 2^10
        assert!(gold.contains("p = 0.0215"), "{report}");
        assert!(gold.contains("95% 信賴區間 [+"), "{report}");
        let auto = section(&report, "自動標註集");
        assert!(auto.contains("改對 0 句、改錯 0 句"), "{report}");
        assert!(auto.contains("[+0.00, +0.00]"), "{report}");
        assert!(auto.contains("p = 1.0000"), "{report}");
    }

    #[test]
    fn diff_pairs_only_sentences_in_both_runs() {
        // 新的一次多了一句打對的黃金句：配對差距不受影響。
        let old = scored(&[("a".into(), Status::Verified, true)]);
        let new = scored(&[
            ("a".into(), Status::Verified, false),
            ("b".into(), Status::Verified, true),
        ]);
        let report = diff(&old, &new);
        assert!(report.contains("差距 -100.00 個百分點"), "{report}");

        let disjoint = diff(&old, &scored(&[("b".into(), Status::Verified, true)]));
        assert!(disjoint.contains("沒有兩次都評測過的句子"), "{disjoint}");
    }

    #[test]
    fn diff_reads_results_without_subset_ids() {
        let (mut old, mut new) = before_and_after();
        let expected = diff(&old, &new);
        // 只要有一邊記錄了句子屬於哪個子集就夠了。
        old.subset_ids.clear();
        assert_eq!(diff(&old, &new), expected);
        // 兩邊都沒有記錄：不能分開檢定，明說而不是混在一起算。
        new.subset_ids.clear();
        let report = diff(&old, &new);
        assert!(!report.contains("p = "), "{report}");
        assert!(report.contains("請重新評測"), "{report}");
        // 舊結果只有一個子集時，每一句都屬於它。
        let mut single = scored(&[("a".into(), Status::Auto, true)]);
        single.subset_ids.clear();
        assert!(diff(&single, &single).contains("p = 1.0000"));
    }

    #[test]
    fn floats_round_trip_exactly() {
        // 延遲是任意浮點數；serde_json 預設的解析可能差最後一位，需要 float_roundtrip。
        let values: Vec<f64> = (1..20_000).map(|i| i as f64 * 0.1 / 7.0 + 1e-3).collect();
        let back: Vec<f64> =
            serde_json::from_str(&serde_json::to_string(&values).unwrap()).unwrap();
        assert_eq!(back, values);
    }

    #[test]
    fn result_round_trips_through_json() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let r = run(
            dict,
            &Layers::default(),
            &[sentence("a", Status::Auto, "你好", "ㄋㄧˇ ㄏㄠˇ")],
        );
        let json = serde_json::to_string(&r).unwrap();
        assert!(
            !json.contains("\"config\""),
            "default config leaves result files unchanged: {json}"
        );
        let back: RunResult = serde_json::from_str(&json).unwrap();
        assert_eq!(back.subsets, r.subsets);
        assert_eq!(back.evaluated, r.evaluated);
    }

    /// 使用者層把「市」加進 ㄕˋ：基礎詞庫裡「是」分數較高，有了使用者層才會打對。
    fn user_layer_with_shi() -> Layers {
        let mut data = UserDictData::new();
        data.insert_added(syl("ㄕˋ"), "市".into());
        Layers {
            user: Some(Arc::new(data)),
            ..Default::default()
        }
    }

    fn layer(words: &[(&str, &str)]) -> Arc<UserDictData> {
        let mut data = UserDictData::new();
        for (zhuyin, text) in words {
            data.insert_added(syl(zhuyin), (*text).into());
        }
        Arc::new(data)
    }

    #[test]
    fn packs_from_config_sit_between_base_and_user_layer() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let s = sentence("b", Status::Verified, "市", "ㄕˋ");

        // 主題詞庫的詞在基礎模型沒有同音詞時是首選（ㄏㄠˇ ㄑㄧㄠˊ 沒有基礎詞）。
        let good = sentence("g", Status::Verified, "郝橋", "ㄏㄠˇ ㄑㄧㄠˊ");
        assert_ne!(
            type_sentence(dict, &Layers::default(), Typing::default(), &good).got,
            "郝橋"
        );
        let with_pack = Layers {
            packs: vec![layer(&[("ㄏㄠˇ ㄑㄧㄠˊ", "郝橋")])],
            ..Default::default()
        };
        assert_eq!(
            type_sentence(dict, &with_pack, Typing::default(), &good).got,
            "郝橋"
        );

        // 後列的主題詞庫在上面：第二個的「郝僑」勝過第一個的「郝橋」。
        let two_packs = Layers {
            packs: vec![
                layer(&[("ㄏㄠˇ ㄑㄧㄠˊ", "郝橋")]),
                layer(&[("ㄏㄠˇ ㄑㄧㄠˊ", "郝僑")]),
            ],
            ..Default::default()
        };
        assert_eq!(
            type_sentence(dict, &two_packs, Typing::default(), &good).got,
            "郝僑"
        );

        // 同音的基礎詞「是」明顯更常用時，主題詞庫的「市」不搶首選。
        let common = Layers {
            packs: vec![layer(&[("ㄕˋ", "市")])],
            ..Default::default()
        };
        assert_eq!(
            type_sentence(dict, &common, Typing::default(), &s).got,
            "是"
        );

        // 使用者層永遠在所有主題詞庫之上。
        let with_user = Layers {
            user: Some(layer(&[("ㄕˋ", "士")])),
            ..two_packs
        };
        assert_eq!(
            type_sentence(dict, &with_user, Typing::default(), &s).got,
            "士"
        );
    }

    #[test]
    fn user_layer_from_config_reaches_the_composer() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let s = sentence("b", Status::Verified, "市", "ㄕˋ");
        assert_eq!(
            type_sentence(dict, &Layers::default(), Typing::default(), &s).got,
            "是"
        );
        assert_eq!(
            type_sentence(dict, &user_layer_with_shi(), Typing::default(), &s).got,
            "市"
        );
    }

    /// 周邊文字提到「菜」時挑「市」，否則維持 n-gram 首選。
    #[derive(Debug)]
    struct MarketReranker;

    impl ime_core::Reranker for MarketReranker {
        fn n_best(&self) -> usize {
            5
        }

        fn rerank(
            &self,
            surrounding: &str,
            candidates: &[ime_core::decoder::Hypothesis],
        ) -> Option<usize> {
            let wanted = surrounding.contains('菜');
            candidates.iter().position(|h| wanted && h.text() == "市")
        }
    }

    #[test]
    fn each_sentence_is_typed_after_its_own_surrounding_text() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let layers = Layers {
            reranker: Some(Arc::new(MarketReranker)),
            ..Default::default()
        };
        let mut with_text = sentence("b", Status::Verified, "市", "ㄕˋ");
        with_text.surrounding = "買菜".into();
        let without = sentence("c", Status::Verified, "是", "ㄕˋ");
        assert_eq!(
            type_sentence(dict, &layers, Typing::default(), &with_text).got,
            "市"
        );
        assert_eq!(
            type_sentence(dict, &layers, Typing::default(), &without).got,
            "是"
        );

        // 同一份評測句分開報告：拿掉周邊文字後「市」打不對，其他句不受影響。
        let (bare, context) = run_context(dict, &layers, &[with_text, without]);
        assert_eq!(bare.subsets["verified"].correct, 1);
        assert_eq!(context.subsets["verified"].correct, 2);
        assert_eq!(bare.evaluated, context.evaluated);
    }

    #[test]
    fn bench_does_not_teach_the_user_layer() {
        // 每一句都從組態指定的狀態開始：前一句不會改變後一句的結果。
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let layers = user_layer_with_shi();
        let s = sentence("b", Status::Verified, "市", "ㄕˋ");
        let before = layers.user.as_ref().unwrap().as_ref().clone();
        for _ in 0..3 {
            assert_eq!(
                type_sentence(dict, &layers, Typing::default(), &s).got,
                "市"
            );
        }
        assert_eq!(layers.user.as_ref().unwrap().as_ref(), &before);
    }

    #[test]
    fn regressions_list_correct_then_wrong() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let sentences = [
            sentence("a", Status::Verified, "你好", "ㄋㄧˇ ㄏㄠˇ"),
            sentence("b", Status::Verified, "市", "ㄕˋ"),
            sentence("c", Status::Verified, "是", "ㄕˋ"),
        ];
        let plain = run(dict, &Layers::default(), &sentences);
        let mut user = run(dict, &user_layer_with_shi(), &sentences);
        user.config = Some(EngineConfig {
            name: "使用者層".into(),
            ..Default::default()
        });

        // 預設 → 使用者層：b 改對、c 變錯。
        let broken = regressions(&plain, &user);
        assert_eq!(
            broken,
            [&Failure {
                id: "c".into(),
                expected: "是".into(),
                got: "市".into()
            }]
        );
        let report = compare_report(&plain, &user);
        assert!(report.contains("A：預設組態\nB：使用者層"), "{report}");
        assert!(
            report.contains("原本對、後來錯 1 句；原本錯、後來對 1 句"),
            "{report}"
        );
        assert!(report.contains("變錯 c：是 ← 市"), "{report}");
        assert!(
            report.contains("A 66.67%（2/3）→ B 66.67%（2/3）"),
            "{report}"
        );

        // 同一個組態比自己：沒有任何一句變錯。
        assert!(regressions(&plain, &run(dict, &Layers::default(), &sentences)).is_empty());
    }

    #[test]
    fn regressions_ignore_sentences_not_in_both_runs() {
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let before = run(
            dict,
            &Layers::default(),
            &[sentence("a", Status::Verified, "你好", "ㄋㄧˇ ㄏㄠˇ")],
        );
        let after = run(
            dict,
            &Layers::default(),
            &[sentence("b", Status::Verified, "市", "ㄕˋ")],
        );
        assert!(regressions(&before, &after).is_empty());
    }

    #[test]
    fn sentences_typed_without_tones_need_tone_guessing() {
        let mut b = DictBuilder::new();
        b.add_phrase("好", &syl("ㄏㄠˇ"), -2.4, Variant::Primary);
        b.add_phrase("市", &syl("ㄕˋ"), -3.5, Variant::Primary);
        let bytes = b.build();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let s = sentence("a", Status::Verified, "好市", "ㄏㄠˇ ㄕˋ");
        let strict = EngineConfig::parse(r#"{"strict_tones": true}"#).unwrap();
        let strict = strict.load_layers().unwrap();
        for tones in [Tones::Space, Tones::Omitted] {
            let typing = Typing {
                tones,
                ..Default::default()
            };
            let guessed = type_sentence(dict, &Layers::default(), typing, &s);
            assert_eq!(guessed.got, "好市", "{tones:?}");
            assert_ne!(type_sentence(dict, &strict, typing, &s).got, "好市");
        }
        assert_eq!(
            type_sentence(dict, &strict, Typing::default(), &s).got,
            "好市"
        );
    }

    #[test]
    fn simulated_slips_hit_one_neighbouring_key_and_repeat_exactly() {
        let slip = Typing {
            mistakes: Mistakes::Slip,
            ..Default::default()
        };
        for id in ["a", "b", "c", "d"] {
            let s = sentence(id, Status::Verified, "好市", "ㄏㄠˇ ㄕˋ");
            let keys = slip.keys(&s);
            assert_eq!(keys, slip.keys(&s));
            let wrong: Vec<(char, char)> = "cl3g4"
                .chars()
                .zip(keys.chars())
                .filter(|(right, typed)| right != typed)
                .collect();
            assert_eq!(wrong.len(), 1, "{keys}");
            assert!(neighbouring_keys(wrong[0].0).contains(&wrong[0].1));
        }
    }

    #[test]
    fn someone_who_confuses_sounds_needs_fuzzy_sounds() {
        let mut b = DictBuilder::new();
        b.add_phrase("這", &syl("ㄓㄜˋ"), -2.4, Variant::Primary);
        b.add_phrase("是", &syl("ㄕˋ"), -1.5, Variant::Primary);
        let bytes = b.build();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let fuzzy = EngineConfig::parse(r#"{"fuzzy": true}"#).unwrap();
        let fuzzy = fuzzy.load_layers().unwrap();
        let typing = Typing {
            mistakes: Mistakes::Fuzzy,
            ..Default::default()
        };
        let sentences =
            ["a", "b", "c", "d"].map(|id| sentence(id, Status::Verified, "這是", "ㄓㄜˋ ㄕˋ"));
        let correct =
            |layers| run_typing(dict, layers, typing, &sentences).subsets["verified"].correct;
        assert_eq!(correct(&fuzzy), 4);
        assert!(correct(&Layers::default()) < 4);
    }
}
