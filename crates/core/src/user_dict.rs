//! 使用者詞庫介面與疊加詞庫（ADR 0006、0012）。
//!
//! 基礎詞庫永不修改；主題詞庫與使用者加的詞依序以有上限的加分疊加在基礎模型之上
//! （基礎模型 → 主題詞庫 → 使用者層），被隱藏的詞則不再作為候選或首選。
//! 檔案格式與持久化在 `ime-learn`。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, RwLock};

use crate::decoder::{
    Segment, best_as_phrase_score, combination_score_after, phrase_score, phrase_score_after,
};
use crate::dict::{BigramRange, Choice, Dictionary, Phrase, Variant, WordId};
use crate::learned::{Context, Learned, Observation};
use crate::syllable::{Syllable, Tone};

/// 使用者詞的 `WordId` 起始值（避開基礎詞庫的連續編號，且不參與基礎 bigram）。
const USER_WORD_ID_BASE: u32 = 0x8000_0000;

/// 同音基礎詞存在時，使用者詞相對於最高分基礎詞的加分上限（log10，約 2 倍機率）。
pub const USER_BOOST: f32 = 0.3;

/// 基礎詞庫沒有同音詞時（例如新人名、專有名詞），使用者詞的基準分數（log10）。
/// 與一般常見雙字詞相當，足以勝過單字拆解，但不會蓋過相鄰的常用詞。
pub const NOVEL_USER_SCORE: f32 = -4.5;

/// 使用者詞疊加後的分數天花板（log10）；若同音基礎詞本身已高於天花板，
/// 僅多給極小幅度以確保同音時排在前面，同時避免壓過相鄰詞界。
pub const USER_SCORE_CAP: f32 = -1.0;

/// 基礎模型沒收錄的主題詞庫詞，和同音基礎詞比較時假定的常用程度（log10）。
/// 十五萬詞的基礎模型都沒收，所以當作和其中的罕用詞相當。
///
/// 這個值與 [`PACK_YIELD_GAP`] 以黃金集調整：把所有多音節讀音各放一個假的同音詞，
/// 首選仍沒有一句變錯（-7.0 會錯 1 句、-6.5 會錯 3 句）。
const UNLISTED_PACK_SCORE: f32 = -7.5;

/// 同音的基礎詞或基礎詞組合比主題詞庫詞常用超過這個差距（log10），就算「明顯更常用」，
/// 主題詞庫詞只進候選窗、不搶首選（ADR 0012 補充）。0.5 約 3 倍。
///
/// 把每個讀音第二常用的同音詞都放進主題詞庫時，0.5 以下黃金集沒有一句變錯，1.0 會錯 4 句。
const PACK_YIELD_GAP: f32 = 0.5;

/// 同音的主題詞庫詞之間的分差（log10）：只用來分出先後（上層的在前），小到不影響其他比較。
const PACK_RANK_STEP: f32 = 1e-4;

/// 僅剩唯一單音節且被隱藏時的降分，避免罕見單音節完全無字可出。
const HIDDEN_FALLBACK_PENALTY: f32 = -10.0;

/// 按過「別再這樣選」的詞，在同樣的前文之後扣的分（log10），也是上限：其他寫法都比它差這麼多時，
/// 仍然選它，不會為了避開它而出現不通順的字。
pub(crate) const REJECTION_PENALTY: f64 = -6.0;

/// 使用者詞庫的不可變快照，供解碼期間零鎖查詢。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UserDictData {
    added: BTreeMap<Vec<Syllable>, Vec<String>>,
    hidden: BTreeSet<(Vec<Syllable>, String)>,
    words: Vec<String>,
    word_ids: HashMap<String, WordId>,
}

impl UserDictData {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.hidden.is_empty()
    }

    /// 所有使用者加入的詞（依音節排序）。
    pub fn added(&self) -> &BTreeMap<Vec<Syllable>, Vec<String>> {
        &self.added
    }

    /// 所有被隱藏的基礎詞（依音節與詞形排序）。
    pub fn hidden(&self) -> &BTreeSet<(Vec<Syllable>, String)> {
        &self.hidden
    }

    /// 查詢這段音節的使用者詞。
    pub fn phrases(&self, syllables: &[Syllable]) -> &[String] {
        self.added.get(syllables).map_or(&[], Vec::as_slice)
    }

    /// 查詢這個 `(音節, 詞)` 是否已被隱藏。
    pub fn is_hidden(&self, syllables: &[Syllable], text: &str) -> bool {
        self.hidden.contains(&(syllables.to_vec(), text.to_owned()))
    }

    /// 查詢這個 `(音節, 詞)` 是否存在於使用者詞庫。
    pub fn contains_added(&self, syllables: &[Syllable], text: &str) -> bool {
        self.phrases(syllables).iter().any(|w| w == text)
    }

    fn word(&self, id: WordId) -> &str {
        let idx = (id.0 - USER_WORD_ID_BASE) as usize;
        &self.words[idx]
    }

    fn word_id(&self, text: &str) -> WordId {
        self.word_ids[text]
    }

    /// 加入一筆使用者詞；若原本被隱藏則一併解除隱藏。回傳是否造成變更。
    pub fn insert_added(&mut self, syllables: Vec<Syllable>, text: String) -> bool {
        if syllables.is_empty() || text.is_empty() {
            return false;
        }
        let unhid = self.hidden.remove(&(syllables.clone(), text.clone()));
        let list = self.added.entry(syllables).or_default();
        if list.iter().any(|w| w == &text) {
            return unhid;
        }
        if !self.word_ids.contains_key(&text) {
            let id = WordId(USER_WORD_ID_BASE + self.words.len() as u32);
            self.words.push(text.clone());
            self.word_ids.insert(text.clone(), id);
        }
        list.push(text);
        true
    }

    /// 刪除一筆使用者詞。回傳是否原本存在。
    pub fn remove_added(&mut self, syllables: &[Syllable], text: &str) -> bool {
        let Some(list) = self.added.get_mut(syllables) else {
            return false;
        };
        let before = list.len();
        list.retain(|w| w != text);
        if list.is_empty() {
            self.added.remove(syllables);
        }
        list_removed(before, self.added.get(syllables).map_or(0, Vec::len))
    }

    /// 隱藏一筆基礎詞；若該詞原本在使用者詞庫中則先自使用者詞庫移除。回傳是否造成變更。
    pub fn insert_hidden(&mut self, syllables: Vec<Syllable>, text: String) -> bool {
        if syllables.is_empty() || text.is_empty() {
            return false;
        }
        let removed = self.remove_added(&syllables, &text);
        self.hidden.insert((syllables, text)) || removed
    }

    /// 解除一筆基礎詞的隱藏。回傳是否原本隱藏著。
    pub fn remove_hidden(&mut self, syllables: &[Syllable], text: &str) -> bool {
        self.hidden.remove(&(syllables.to_vec(), text.to_owned()))
    }
}

/// `words` 的讀音中符合 `pattern` 的，規則同 [`Dictionary::readings`]。
fn collect_readings<V>(
    words: &BTreeMap<Vec<Syllable>, V>,
    pattern: &[Vec<Choice>],
    slipped: bool,
    prefix: &mut Vec<Syllable>,
    out: &mut Vec<Vec<Syllable>>,
) {
    use std::ops::Bound::{Included, Unbounded};
    let Some(choices) = pattern.get(prefix.len()) else {
        if words.contains_key(prefix.as_slice()) {
            out.push(prefix.clone());
        }
        return;
    };
    for choice in choices.iter().filter(|c| !(slipped && c.slip)) {
        let typed = choice.syllable.tone.as_slice();
        for &tone in if typed.is_empty() { Tone::ALL } else { typed } {
            prefix.push(Syllable {
                tone: Some(tone),
                ..choice.syllable
            });
            let from = (Included(prefix.as_slice()), Unbounded);
            let next = words.range::<[Syllable], _>(from).next();
            if next.is_some_and(|(reading, _)| reading.starts_with(prefix)) {
                collect_readings(words, pattern, slipped || choice.slip, prefix, out);
            }
            prefix.pop();
        }
    }
}

/// 把相鄰、沒有隱藏任何詞的主題詞庫併成一層，查詢結果和分開疊時相同（上層的詞在前）。
///
/// 解碼要逐層查，幾十層時每鍵會慢十倍；有隱藏詞的那層會蓋掉下層的詞，所以維持原樣。
pub fn merge_packs(packs: &[Arc<UserDictData>]) -> Vec<Arc<UserDictData>> {
    packs
        .chunk_by(|a, b| a.hidden.is_empty() && b.hidden.is_empty())
        .map(|run| match run {
            [only] => Arc::clone(only),
            run => {
                let mut merged = UserDictData::new();
                for pack in run.iter().rev() {
                    for (reading, texts) in &pack.added {
                        for text in texts {
                            merged.insert_added(reading.clone(), text.clone());
                        }
                    }
                }
                Arc::new(merged)
            }
        })
        .collect()
}

fn list_removed(before: usize, after: usize) -> bool {
    after < before
}

/// 組字狀態機看到的使用者詞庫介面。
pub trait UserDict: Send + Sync + std::fmt::Debug {
    /// 取得目前的使用者詞庫快照（實體檔案實作可在此偵測外部編輯並熱重載）。
    fn snapshot(&self) -> Arc<UserDictData>;

    /// 加入使用者詞（若原本被隱藏則解除隱藏）。回傳是否造成變更。
    fn add_phrase(&self, syllables: &[Syllable], text: &str) -> bool;

    /// 刪除使用者詞。回傳是否原本存在並已刪除。
    fn remove_phrase(&self, syllables: &[Syllable], text: &str) -> bool;

    /// 隱藏基礎詞。回傳是否造成變更。
    fn hide_phrase(&self, syllables: &[Syllable], text: &str) -> bool;

    /// 目前從明確信號學到的偏好。預設不學習。
    fn learned(&self) -> Arc<Learned> {
        Arc::default()
    }

    /// 從一次送出學習。
    fn learn(&self, _observations: &[Observation]) {}

    /// 別再這樣選：在這些前文之後壓低 `word`，直到淡掉、手動選回來或 [`restore`](Self::restore)。
    fn reject(&self, _reading: &[Syllable], _word: &str, _contexts: &[Context]) {}

    /// 復原 [`reject`](Self::reject)。
    fn restore(&self, _reading: &[Syllable], _word: &str, _contexts: &[Context]) {}

    /// 立刻重新讀取磁碟上的使用者詞庫與學習紀錄（設定介面修改後呼叫）。
    fn reload(&self) {}
}

/// 空的預設實作，不記錄任何詞。
#[derive(Debug, Default)]
pub struct NoopUserDict {
    empty: Arc<UserDictData>,
}

impl UserDict for NoopUserDict {
    fn snapshot(&self) -> Arc<UserDictData> {
        Arc::clone(&self.empty)
    }

    fn add_phrase(&self, _syllables: &[Syllable], _text: &str) -> bool {
        false
    }

    fn remove_phrase(&self, _syllables: &[Syllable], _text: &str) -> bool {
        false
    }

    fn hide_phrase(&self, _syllables: &[Syllable], _text: &str) -> bool {
        false
    }
}

/// 純記憶體使用者詞庫，供 Seam A 測試與離線情境使用。
#[derive(Debug, Default)]
pub struct MemoryUserDict {
    inner: RwLock<Arc<UserDictData>>,
    learned: RwLock<Arc<Learned>>,
}

impl MemoryUserDict {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_data(data: UserDictData) -> Self {
        Self {
            inner: RwLock::new(Arc::new(data)),
            learned: RwLock::default(),
        }
    }

    /// 讓時間過 `days` 天：學到的偏好跟著衰減。
    pub fn pass_days(&self, days: u32) {
        let mut guard = self.learned.write().expect("learned lock");
        let today = guard.today() + days;
        Arc::make_mut(&mut guard).set_today(today);
    }

    fn forget(&self, syllables: &[Syllable], text: &str) {
        let mut guard = self.learned.write().expect("learned lock");
        Arc::make_mut(&mut guard).forget(syllables, text);
    }

    fn mutate(&self, f: impl FnOnce(&mut UserDictData) -> bool) -> bool {
        let mut guard = self.inner.write().expect("user dict lock");
        let mut next = (**guard).clone();
        if !f(&mut next) {
            return false;
        }
        *guard = Arc::new(next);
        true
    }
}

impl UserDict for MemoryUserDict {
    fn snapshot(&self) -> Arc<UserDictData> {
        Arc::clone(&self.inner.read().expect("user dict lock"))
    }

    fn add_phrase(&self, syllables: &[Syllable], text: &str) -> bool {
        self.mutate(|d| d.insert_added(syllables.to_vec(), text.to_owned()))
    }

    fn remove_phrase(&self, syllables: &[Syllable], text: &str) -> bool {
        self.forget(syllables, text);
        self.mutate(|d| d.remove_added(syllables, text))
    }

    fn hide_phrase(&self, syllables: &[Syllable], text: &str) -> bool {
        self.forget(syllables, text);
        self.mutate(|d| d.insert_hidden(syllables.to_vec(), text.to_owned()))
    }

    fn learned(&self) -> Arc<Learned> {
        Arc::clone(&self.learned.read().expect("learned lock"))
    }

    fn learn(&self, observations: &[Observation]) {
        let mut guard = self.learned.write().expect("learned lock");
        Arc::make_mut(&mut guard).learn(observations);
    }

    fn reject(&self, reading: &[Syllable], word: &str, contexts: &[Context]) {
        let mut guard = self.learned.write().expect("learned lock");
        Arc::make_mut(&mut guard).reject(reading, word, contexts);
    }

    fn restore(&self, reading: &[Syllable], word: &str, contexts: &[Context]) {
        let mut guard = self.learned.write().expect("learned lock");
        Arc::make_mut(&mut guard).restore(reading, word, contexts);
    }
}

/// 每層在疊加詞庫中的 `WordId` 區段寬度：第 k 層的詞編號為
/// `USER_WORD_ID_BASE + k * LAYER_ID_SPAN + 層內編號`。只有使用者層時與原本的編號相同。
const LAYER_ID_SPAN: u32 = 1 << 24;

/// 疊加詞庫最多可掛的層數（主題詞庫加上使用者層）。最後一個區段留給學到的詞。
pub const MAX_LAYERS: usize = ((u32::MAX - USER_WORD_ID_BASE) / LAYER_ID_SPAN) as usize;

/// 疊在基礎模型之上的各層詞庫。
#[derive(Debug, Clone, Default)]
pub struct DictLayers {
    /// 主題詞庫，由下而上。
    pub packs: Vec<Arc<UserDictData>>,
    /// 使用者層的自訂詞與隱藏的詞，在所有主題詞庫之上。
    pub user: Arc<UserDictData>,
    /// 使用者層學到的偏好，在最上面：改變既有詞的先後，並補上手動選過、其他各層都沒有的詞。
    pub learned: Arc<Learned>,
    /// 這次組字裡按的「別再這樣選」。不管前文多弱都立刻作用；之後還算不算數，由 `learned` 決定。
    pub rejected: Arc<Learned>,
}

impl DictLayers {
    fn has_learned(&self) -> bool {
        !self.learned.is_empty() || !self.rejected.is_empty()
    }

    /// 使用者說過這個詞接在文字 `before` 之後時別再這樣選，現在還有多強（0–1）。
    fn rejection(&self, before: Option<&str>, reading: &[Syllable], text: &str) -> f32 {
        if self.rejected.rejected_now(before, reading, text) {
            return 1.0;
        }
        self.learned.rejection(before, reading, text)
    }
}

/// 依序把各層詞庫以有上限的加分疊加在唯讀基礎模型之上（ADR 0006、0012）：
/// 基礎模型 → 主題詞庫（任意多個）→ 使用者層。上層的詞排在同音的下層詞之前，
/// 上層也能隱藏下層的詞。主題詞庫格式沿用使用者詞庫，因此每層都是 [`UserDictData`]。
///
/// 兩種層的加分規則不同：使用者層一定壓過同音的下層詞；主題詞庫則相對於同音的**基礎詞**
/// 計算，基礎詞明顯更常用時讓出首選（見 [`apply_packs`]）。
pub struct LayeredDict<'a, D> {
    base: &'a D,
    layers: DictLayers,
}

impl<'a, D> LayeredDict<'a, D> {
    /// 只有使用者層。
    pub fn new(base: &'a D, user: Arc<UserDictData>) -> Self {
        Self::stacked(
            base,
            DictLayers {
                user,
                ..DictLayers::default()
            },
        )
    }

    /// 疊上主題詞庫與使用者層。
    pub fn stacked(base: &'a D, layers: DictLayers) -> Self {
        assert!(
            layers.packs.len() < MAX_LAYERS,
            "too many phrase packs: {}",
            layers.packs.len()
        );
        Self { base, layers }
    }

    /// 第 `layer` 層（主題詞庫由下而上，最後是使用者層）的詞在整個疊加詞庫中的編號。
    fn layer_word_id(layer: usize, data: &UserDictData, text: &str) -> WordId {
        let idx = data.word_id(text).0 - USER_WORD_ID_BASE;
        debug_assert!(idx < LAYER_ID_SPAN, "layer word index overflow");
        WordId(USER_WORD_ID_BASE + layer as u32 * LAYER_ID_SPAN + idx)
    }

    /// 學到的詞的編號，接在使用者層之後。
    fn learned_word_id(&self, id: u32) -> WordId {
        debug_assert!(id < LAYER_ID_SPAN, "learned word index overflow");
        let layer = self.layers.packs.len() as u32 + 1;
        WordId(USER_WORD_ID_BASE + layer * LAYER_ID_SPAN + id)
    }

    /// 這個詞是不是使用者教過的：使用者層自己加的詞，或學到的偏好在這個前文下會替它加分。
    /// `before` 是前一個詞，組字區最前面是 `None`（和學習時的前文相同）。
    pub(crate) fn taught(&self, before: Option<&str>, segment: &Segment) -> bool {
        let Some(word) = segment.word else {
            return false;
        };
        let user_layer = USER_WORD_ID_BASE + self.layers.packs.len() as u32 * LAYER_ID_SPAN;
        if (user_layer..user_layer.saturating_add(LAYER_ID_SPAN)).contains(&word.0) {
            return true;
        }
        self.taught_text(before, &segment.reading, &segment.text)
    }

    /// 使用者在同樣的前文之後選過這個詞，而且比同音詞常選；次數還不夠加分時也算。
    pub(crate) fn chosen_after(
        &self,
        before: Option<&str>,
        reading: &[Syllable],
        text: &str,
    ) -> bool {
        self.layers.learned.chosen_after(before, reading, text)
    }

    /// 學到的偏好在這個前文下會不會替這段文字加分，不管它現在斷成幾個詞。
    pub(crate) fn taught_text(
        &self,
        before: Option<&str>,
        reading: &[Syllable],
        text: &str,
    ) -> bool {
        let learned = &self.layers.learned;
        learned.strength_after(before, reading, text) > 0.0
            || (reading.len() > 1 && learned.strength_anywhere(reading, text) > 0.0)
    }

    /// 是不是開著的主題詞庫裡、模型不能拆成單字的詞。
    ///
    /// 兩個字、基礎模型又沒有的詞不算：前後的字剛好湊成的太多（「及豆皮」裡的「疾鬥」），要讓模型改得掉。
    pub(crate) fn keeps_whole(&self, segment: &Segment) -> bool {
        let in_base = segment.word.is_some_and(|w| w.0 < USER_WORD_ID_BASE);
        let long_enough = if in_base { 2 } else { 3 };
        if segment.syllables < long_enough {
            return false;
        }
        self.layers.packs.iter().any(|pack| {
            let texts = pack.phrases(&segment.reading);
            texts.contains(&segment.text)
        })
    }

    /// 使用者層有沒有學到任何東西。
    pub(crate) fn has_learned(&self) -> bool {
        self.layers.has_learned()
    }

    /// 使用者說過這個詞接在文字 `before` 之後時別再這樣選，現在還有多強（0–1）。
    pub(crate) fn rejection(&self, before: Option<&str>, reading: &[Syllable], text: &str) -> f32 {
        self.layers.rejection(before, reading, text)
    }

    /// 使用者最近比較常手動選這個詞的程度；0 是沒有偏好。只給候選窗排序用，不影響首選。
    pub(crate) fn favor(&self, reading: &[Syllable], text: &str) -> f32 {
        self.layers.learned.favor(reading, text)
    }
}

fn top_score(phrases: &[Phrase<'_>]) -> Option<f32> {
    phrases
        .iter()
        .map(phrase_score)
        .max_by(f64::total_cmp)
        .map(|s| s as f32)
}

/// 去掉被 `layer` 隱藏的詞。唯一單音節全被隱藏、`layer` 又沒有替代詞時只降分，以免無字可出。
fn without_hidden<'s>(
    layer: &UserDictData,
    syllables: &[Syllable],
    mut phrases: Vec<Phrase<'s>>,
) -> Vec<Phrase<'s>> {
    let hidden = |p: &Phrase<'_>| layer.is_hidden(syllables, p.text);
    if syllables.len() == 1
        && !phrases.is_empty()
        && layer.phrases(syllables).is_empty()
        && phrases.iter().all(hidden)
    {
        for p in &mut phrases {
            p.log_prob += HIDDEN_FALLBACK_PENALTY;
        }
        return phrases;
    }
    phrases.retain(|p| !hidden(p));
    phrases
}

/// 把所有主題詞庫疊在基礎模型的詞 `base` 之上。
///
/// 每個詞的加分只和基礎模型在這段讀音上的結果比較（同音的詞，以及較短的詞組合起來的
/// 結果，例如「我要吃」），不和其他主題詞庫比較，所以同一個詞出現在好幾個
/// 主題詞庫也只加一次：
///
/// - 基礎模型本來就排第一的詞：不加分。
/// - 基礎模型的結果明顯更常用（差距超過 [`PACK_YIELD_GAP`]）：只比原本多 [`USER_BOOST`]，搶不走首選。
/// - 沒有同音基礎詞：[`NOVEL_USER_SCORE`]。
/// - 其他：比最常用的同音基礎詞高 [`USER_BOOST`]，或和沒有同音詞時一樣，取較高者。
///
/// 基礎模型已收錄的詞保留原本的編號，bigram 照常作用，上下文仍能把它推成首選。
fn apply_packs<'s>(
    dict: &impl Dictionary,
    packs: &'s [Arc<UserDictData>],
    syllables: &[Syllable],
    base: Vec<Phrase<'s>>,
    word_id: impl Fn(usize, &str) -> WordId,
) -> Vec<Phrase<'s>> {
    let mut below = base;
    // 由上而下的主題詞庫詞：（文字、編號）。
    let mut words: Vec<(&'s str, WordId)> = Vec::new();
    let mut touched = false;
    for (k, pack) in packs.iter().enumerate() {
        if pack.is_empty() {
            continue;
        }
        words.retain(|(text, _)| !pack.is_hidden(syllables, text));
        below = without_hidden(pack, syllables, below);
        let texts = pack.phrases(syllables);
        words.retain(|(text, _)| !texts.iter().any(|t| t == text));
        words.splice(0..0, texts.iter().map(|t| (t.as_str(), word_id(k, t))));
        touched |= !texts.is_empty();
    }
    if !touched {
        return below;
    }

    let top = top_score(&below);
    let combined = best_as_phrase_score(dict, syllables) as f32;
    let rival = top.map_or(combined, |top| top.max(combined));
    let mut out: Vec<Phrase<'s>> = words
        .iter()
        .enumerate()
        .map(|(rank, &(text, id))| {
            let listed = below.iter().find(|p| p.text == text);
            let own = listed.map(|p| phrase_score(p) as f32);
            let usual = own.map_or(UNLISTED_PACK_SCORE, |own| own.max(UNLISTED_PACK_SCORE));
            let score = match (own, top) {
                // 基礎模型本來就排第一，不需要加分；多加只會改掉鄰近的斷詞。
                (Some(own), Some(top)) if own == top => own,
                _ if rival - usual > PACK_YIELD_GAP => usual + USER_BOOST,
                (_, Some(top)) => (top + USER_BOOST)
                    .clamp(NOVEL_USER_SCORE, USER_SCORE_CAP)
                    .max(usual),
                (_, None) => NOVEL_USER_SCORE,
            };
            Phrase {
                word: listed.map_or(id, |p| p.word),
                text,
                log_prob: score - rank as f32 * PACK_RANK_STEP,
                variant: Variant::Primary,
            }
        })
        .collect();
    out.extend(
        below
            .iter()
            .filter(|p| !words.iter().any(|(text, _)| *text == p.text)),
    );
    out.sort_by(|a, b| phrase_score(b).total_cmp(&phrase_score(a)));
    out
}

/// 把使用者層疊在基礎模型與主題詞庫的結果 `below` 之上。
fn apply_user<'s>(
    user: &'s UserDictData,
    syllables: &[Syllable],
    below: Vec<Phrase<'s>>,
    word_id: impl Fn(&str) -> WordId,
) -> Vec<Phrase<'s>> {
    if user.is_empty() {
        return below;
    }
    let user_texts = user.phrases(syllables);
    let mut out = without_hidden(user, syllables, below);
    if user_texts.is_empty() {
        return out;
    }

    let user_score = match top_score(&out) {
        Some(top) if top >= USER_SCORE_CAP => top + 0.05,
        Some(top) => (top + USER_BOOST).min(USER_SCORE_CAP),
        None => NOVEL_USER_SCORE,
    };

    out.retain(|p| !user_texts.iter().any(|u| u == p.text));
    for text in user_texts {
        out.push(Phrase {
            word: word_id(text),
            text: text.as_str(),
            log_prob: user_score,
            variant: Variant::Primary,
        });
    }
    out.sort_by(|a, b| phrase_score(b).total_cmp(&phrase_score(a)));
    out
}

/// 學到的詞原本是 `own` 分、最好的同音選擇是 `rival` 分時的加分：完全採用時比它高
/// [`USER_BOOST`]，這也是上限；偏好淡掉時依比例減少。本來就排第一的詞不加分，以免改掉鄰近的斷詞。
fn learned_bonus(own: f64, rival: f64, strength: f32) -> f64 {
    if own >= rival {
        return 0.0;
    }
    f64::from(strength) * (rival + f64::from(USER_BOOST) - own)
}

/// 把學到的偏好疊在其他各層的結果 `below` 之上。`novel` 是學到、但 `below` 沒有的詞。
///
/// 單字太依賴前後文（他／她、在／再），不管前文的偏好只用在兩個音節以上的詞；單字只靠
/// [`Dictionary::context_bonus`]。
fn apply_learned<'s>(
    dict: &impl Dictionary,
    learned: &Learned,
    syllables: &[Syllable],
    mut below: Vec<Phrase<'s>>,
    novel: Vec<(&'s str, WordId)>,
) -> Vec<Phrase<'s>> {
    if learned.is_empty() || syllables.len() < 2 {
        return below;
    }
    if !novel.is_empty() {
        // 沒有加分時一定輸給同樣讀音的其他寫法，不會只因為學過就到處出現。
        let combined = best_as_phrase_score(dict, syllables) as f32;
        let log_prob = UNLISTED_PACK_SCORE.min(combined - USER_BOOST);
        below.extend(novel.into_iter().map(|(text, word)| Phrase {
            word,
            text,
            log_prob,
            variant: Variant::Primary,
        }));
        below.sort_by(|a, b| phrase_score(b).total_cmp(&phrase_score(a)));
    }
    let Some((at, strength)) = below
        .iter()
        .map(|p| learned.strength_anywhere(syllables, p.text))
        .enumerate()
        .find(|(_, strength)| *strength > 0.0)
    else {
        return below;
    };
    let mut out = below;
    let own = phrase_score(&out[at]);
    // 較短的詞組合起來更好時也要勝過它，否則手動選了「雨水」下次還是「與水」。
    let rival = out
        .iter()
        .map(phrase_score)
        .fold(best_as_phrase_score(dict, syllables), f64::max);
    let bonus = learned_bonus(own, rival, strength);
    if bonus > 0.0 {
        out[at].log_prob = (own + bonus) as f32;
        out[at].variant = Variant::Primary;
        out.sort_by(|a, b| phrase_score(b).total_cmp(&phrase_score(a)));
    }
    out
}

impl<D: Dictionary> Dictionary for LayeredDict<'_, D> {
    fn phrases(&self, syllables: &[Syllable]) -> Vec<Phrase<'_>> {
        let DictLayers {
            packs,
            user,
            learned,
            ..
        } = &self.layers;
        let below = apply_packs(
            self.base,
            packs,
            syllables,
            self.base.phrases(syllables),
            |k, text| Self::layer_word_id(k, &packs[k], text),
        );
        let below = apply_user(user, syllables, below, |text| {
            Self::layer_word_id(packs.len(), user, text)
        });
        let novel = learned
            .phrases(syllables)
            .into_iter()
            .filter(|(text, _)| {
                !below.iter().any(|p| p.text == *text) && !user.is_hidden(syllables, text)
            })
            .map(|(text, id)| (text, self.learned_word_id(id)))
            .collect();
        apply_learned(self.base, learned, syllables, below, novel)
    }

    fn readings(&self, pattern: &[Vec<Choice>]) -> Vec<Vec<Syllable>> {
        let mut out = self.base.readings(pattern);
        let layers = self.layers.packs.iter().chain([&self.layers.user]);
        for layer in layers.filter(|l| !l.added.is_empty()) {
            collect_readings(&layer.added, pattern, false, &mut Vec::new(), &mut out);
        }
        if pattern.len() > 1 && !self.layers.learned.is_empty() {
            let learned = self.layers.learned.readings();
            collect_readings(learned, pattern, false, &mut Vec::new(), &mut out);
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    fn bigrams_after(&self, prev: WordId) -> BigramRange {
        if prev.0 >= USER_WORD_ID_BASE {
            return BigramRange::default();
        }
        self.base.bigrams_after(prev)
    }

    fn bigram_in(&self, after: BigramRange, next: WordId) -> Option<f32> {
        if next.0 >= USER_WORD_ID_BASE {
            return None;
        }
        self.base.bigram_in(after, next)
    }

    fn word(&self, id: WordId) -> &str {
        if id.0 >= USER_WORD_ID_BASE {
            let offset = id.0 - USER_WORD_ID_BASE;
            let layer = (offset / LAYER_ID_SPAN) as usize;
            if layer > self.layers.packs.len() {
                return self.layers.learned.word(offset % LAYER_ID_SPAN);
            }
            let local = WordId(USER_WORD_ID_BASE + offset % LAYER_ID_SPAN);
            self.layers
                .packs
                .get(layer)
                .unwrap_or(&self.layers.user)
                .word(local)
        } else {
            self.base.word(id)
        }
    }

    fn entries_with(&self, chars: &HashSet<char>) -> Vec<(Vec<Syllable>, Phrase<'_>)> {
        let mut out = self.base.entries_with(chars);
        let layers = self.layers.packs.iter().chain([&self.layers.user]);
        for (k, layer) in layers.enumerate() {
            for (reading, texts) in &layer.added {
                let texts = texts.iter();
                for text in texts.filter(|t| t.chars().any(|c| chars.contains(&c))) {
                    let phrase = Phrase {
                        word: Self::layer_word_id(k, layer, text),
                        text,
                        log_prob: NOVEL_USER_SCORE,
                        variant: Variant::Primary,
                    };
                    out.push((reading.clone(), phrase));
                }
            }
        }
        for reading in self.layers.learned.readings().keys() {
            for (text, id) in self.layers.learned.phrases(reading) {
                if text.chars().any(|c| chars.contains(&c))
                    && !out.iter().any(|(r, p)| r == reading && p.text == text)
                {
                    let phrase = Phrase {
                        word: self.learned_word_id(id),
                        text,
                        log_prob: UNLISTED_PACK_SCORE,
                        variant: Variant::Primary,
                    };
                    out.push((reading.clone(), phrase));
                }
            }
        }
        out
    }

    fn may_have_context_bonus(&self, reading: &[Syllable], word: WordId) -> bool {
        let learned = &self.layers.learned;
        let word = self.word(word);
        self.layers.has_learned()
            && (learned.may_have_context_bonus(reading, word)
                || self.layers.rejected.may_have_context_bonus(reading, word))
    }

    fn context_bonus(&self, prev: Option<WordId>, reading: &[Syllable], word: WordId) -> f64 {
        let learned = &self.layers.learned;
        if !self.layers.has_learned() {
            return 0.0;
        }
        let before = prev.map(|w| self.word(w));
        let rejection = self.layers.rejection(before, reading, self.word(word));
        if rejection > 0.0 {
            return f64::from(rejection) * REJECTION_PENALTY;
        }
        let strength = learned.strength_after(before, reading, self.word(word));
        if strength <= 0.0 {
            return 0.0;
        }
        let after = prev.map_or_else(BigramRange::default, |w| self.bigrams_after(w));
        let (mut own, mut rival) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
        for p in self.phrases(reading) {
            let score = phrase_score_after(self, after, &p);
            if p.word == word {
                own = own.max(score);
            } else {
                rival = rival.max(score);
            }
        }
        if reading.len() > 1 {
            // 和不管前文時一樣，也要勝過較短的詞組合起來的結果。
            rival = rival.max(combination_score_after(self.base, after, reading));
        }
        if own.is_finite() {
            learned_bonus(own, rival, strength)
        } else {
            0.0
        }
    }
}
