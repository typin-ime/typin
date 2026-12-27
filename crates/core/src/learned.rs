//! 使用者層從明確信號學到的偏好（ADR 0006）：純資料與規則，檔案與時鐘在 `ime-learn`。
//!
//! 每筆偏好是「這段讀音、在這個前文之後，選了這個詞」的計數，也就是使用者自己的 unigram
//! （[`Context::Anywhere`]）與 bigram（其他兩種）。計數分兩種：手動選字（修正紀錄），以及
//! 沒按退格就送出。後者只記在使用者曾經手動選過字的地方，用來維持或推翻那個選擇；
//! 從沒選過字的讀音不留下任何紀錄，所以檔案裡不會有使用者打過的每一句話。
//!
//! 在候選窗按「別再這樣選」是反過來的信號：學到的加分馬上不再作用，這個詞在這個前文之後也扣
//! [`crate::user_dict::REJECTION_PENALTY`] 分；手動選回來就一筆勾銷。扣分和加分一樣，前文的資訊
//! 越少門檻越高。按的那次組字不看門檻，一定立刻生效（[`crate::user_dict::DictLayers::rejected`]）。
//!
//! 計數有上限，每 [`HALF_LIFE_DAYS`] 天減半。學到的詞只會被拉到比最好的同音選擇高
//! [`crate::user_dict::USER_BOOST`]，不會更高；計算在 [`crate::user_dict::LayeredDict`]。

use std::collections::{BTreeMap, HashMap};

use crate::syllable::Syllable;

/// 計數減半的天數。
pub const HALF_LIFE_DAYS: f32 = 30.0;
/// 手動選字的計數上限。
pub const MAX_PICKS: f32 = 4.0;
/// 未退格送出的計數上限。
pub const MAX_USES: f32 = 40.0;
/// 「別再這樣選」的計數上限。
pub const MAX_REJECTIONS: f32 = 4.0;
/// 未退格送出一次抵手動選字幾次。
const USE_WEIGHT: f32 = 0.1;
/// 證據超過門檻多少就完全採用；不到時依比例減少加分。
const FULL_LEAD: f32 = 0.5;
/// 同音詞的證據要乘上幾倍來比：兩個都常選，表示要看上下文，不該偏向任何一個。
const RIVAL_WEIGHT: f32 = 3.0;
/// 各種前文的門檻：證據要超過這個值才開始加分，前文的資訊越少門檻越高。以六份各一個月的
/// 模擬使用紀錄調整，六份之後黃金集都沒有一句變錯（docs/experiments/2026-12-24-user-learning.md）。
///
/// 前文是單字（的、是、在）時，選過兩次才算數。
const AFTER_CHARACTER: f32 = 1.0;
/// 不管前文時，選過三次才算數。
const ANYWHERE: f32 = 2.5;
/// 「別再這樣選」在句首或單字之後，按過兩次才在之後的組字算數。
const REJECTED_IN_WEAK_CONTEXT: f32 = 1.0;
/// 手動選過的詞，證據淡到這個值以下就忘掉；還常送出的詞不會淡掉。
const FORGET_BELOW: f32 = 0.05;
/// 最多記幾筆偏好；超過時先丟最弱的讀音。
const MAX_PREFERENCES: usize = 20_000;

/// 偏好適用的前文。
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Context {
    /// 不管前面是什麼。
    Anywhere,
    /// 組字區的最前面，或緊接在英數、符號之後。
    Start,
    /// 緊接在這個詞之後。
    After(String),
}

impl Context {
    /// 對 `syllables` 個音節的詞，證據要超過多少才開始加分。`None` 是永遠不加分：單字
    /// （他／她、在／再）在句首沒有任何前文可以判斷。
    fn threshold(&self, syllables: usize) -> Option<f32> {
        match self {
            Self::Anywhere => Some(ANYWHERE),
            Self::Start if syllables == 1 => None,
            Self::Start => Some(0.0),
            Self::After(word) if word.chars().count() == 1 => Some(AFTER_CHARACTER),
            Self::After(_) => Some(0.0),
        }
    }

    /// 對 `syllables` 個音節的詞，「別再這樣選」要超過多少才在之後的組字扣分；同
    /// [`threshold`](Self::threshold)，前文的資訊越少門檻越高。單字在句首或單字之後永遠不扣分：
    /// 不要「他」的下一句可能就要「他」。
    fn rejection_threshold(&self, syllables: usize) -> Option<f32> {
        let weak = match self {
            Self::Anywhere => return None,
            Self::Start => true,
            Self::After(word) => word.chars().count() == 1,
        };
        match (weak, syllables) {
            (false, _) => Some(0.0),
            (true, 1) => None,
            (true, _) => Some(REJECTED_IN_WEAK_CONTEXT),
        }
    }

    fn matches(&self, before: Option<&str>) -> bool {
        match self {
            Self::Anywhere => false,
            Self::Start => before.is_none(),
            Self::After(word) => before == Some(word.as_str()),
        }
    }

    /// 「別再這樣選」適不適用於接在文字 `before` 之後的地方。`before` 可以是一個詞，也可以是前面
    /// 所有的字；給後者時，在「今天」之後壓低的詞，改斷成「今／天」也算。
    fn covers(&self, before: Option<&str>) -> bool {
        match (self, before) {
            (Self::After(word), Some(before)) => before.ends_with(word.as_str()),
            _ => self.matches(before),
        }
    }
}

/// 一筆偏好。計數是 `day` 那天的值，之後隨時間衰減。
#[derive(Debug, Clone, PartialEq)]
pub struct Preference {
    pub context: Context,
    pub word: String,
    /// 手動選了幾次。
    pub picks: f32,
    /// 未退格就送出幾次。
    pub uses: f32,
    /// 按了幾次「別再這樣選」。
    pub rejections: f32,
    /// 最後一次更新的日子（1970-01-01 起算的天數）。
    pub day: u32,
}

impl Preference {
    fn decay(&self, today: u32) -> f32 {
        let days = today.saturating_sub(self.day) as f32;
        0.5f32.powf(days / HALF_LIFE_DAYS)
    }

    pub fn evidence(&self, today: u32) -> f32 {
        (self.picks + self.uses * USE_WEIGHT) * self.decay(today)
    }

    /// 手動選過，而且還沒淡掉。
    pub fn is_alive(&self, today: u32) -> bool {
        self.picks > 0.0 && self.evidence(today) >= FORGET_BELOW
    }

    pub fn rejection(&self, today: u32) -> f32 {
        self.rejections * self.decay(today)
    }

    /// 使用者說過別再這樣選，而且還沒淡掉。
    pub fn is_rejected(&self, today: u32) -> bool {
        self.rejection(today) >= FORGET_BELOW
    }

    /// 計數換算成今天的值。
    fn bring_to(&mut self, today: u32) {
        let decay = self.decay(today);
        self.picks *= decay;
        self.uses *= decay;
        self.rejections *= decay;
        self.day = self.day.max(today);
    }

    fn add(&mut self, picked: bool, today: u32) {
        self.bring_to(today);
        if picked {
            self.picks = (self.picks + 1.0).min(MAX_PICKS);
            self.rejections = 0.0;
        } else {
            self.uses = (self.uses + 1.0).min(MAX_USES);
        }
    }
}

/// 一次送出中的一個詞。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observation {
    pub reading: Vec<Syllable>,
    pub word: String,
    /// 前一個詞；見 [`Context::Start`]。
    pub before: Option<String>,
    /// 使用者手動選的；否則是沒按退格就送出的。
    pub picked: bool,
}

/// 學到的全部偏好，以及計算衰減用的今天。
#[derive(Debug, Clone, Default)]
pub struct Learned {
    readings: BTreeMap<Vec<Syllable>, Vec<Preference>>,
    today: u32,
    /// 兩個音節以上的詞的編號，給其他各層都沒有的詞用（見 [`Self::phrases`]）。只增不減，
    /// 所以忘掉一個詞不會改變別的詞的編號。
    words: Vec<String>,
    word_ids: HashMap<String, u32>,
}

/// 編號只看學的先後，不算內容。
impl PartialEq for Learned {
    fn eq(&self, other: &Self) -> bool {
        self.today == other.today && self.readings == other.readings
    }
}

impl Learned {
    pub fn new(today: u32) -> Self {
        Self {
            today,
            ..Self::default()
        }
    }

    pub fn is_empty(&self) -> bool {
        self.readings.is_empty()
    }

    /// 有幾筆偏好。
    pub fn len(&self) -> usize {
        self.readings.values().map(Vec::len).sum()
    }

    pub fn today(&self) -> u32 {
        self.today
    }

    /// 換日：丟掉已經淡掉的偏好。
    pub fn set_today(&mut self, today: u32) {
        if self.today != today {
            self.today = today;
            self.prune();
        }
    }

    /// 所有偏好，依讀音、前文、詞排序。
    pub fn preferences(&self) -> Vec<(&[Syllable], &Preference)> {
        let mut all: Vec<_> = self
            .readings
            .iter()
            .flat_map(|(reading, list)| list.iter().map(move |p| (reading.as_slice(), p)))
            .collect();
        all.sort_by(|(ra, a), (rb, b)| (ra, &a.context, &a.word).cmp(&(rb, &b.context, &b.word)));
        all
    }

    pub(crate) fn readings(&self) -> &BTreeMap<Vec<Syllable>, Vec<Preference>> {
        &self.readings
    }

    /// 這段讀音手動選過、還沒淡掉的詞與編號，不重複。只有兩個音節以上的才有。
    pub(crate) fn phrases(&self, reading: &[Syllable]) -> Vec<(&str, u32)> {
        let mut out: Vec<(&str, u32)> = Vec::new();
        if reading.len() < 2 {
            return out;
        }
        for p in self.readings.get(reading).into_iter().flatten() {
            if p.is_alive(self.today) && !out.iter().any(|(text, _)| *text == p.word) {
                out.push((&p.word, self.word_ids[&p.word]));
            }
        }
        out
    }

    pub(crate) fn word(&self, id: u32) -> &str {
        &self.words[id as usize]
    }

    fn intern(&mut self, reading: &[Syllable], word: &str) {
        if reading.len() > 1 && !self.word_ids.contains_key(word) {
            self.word_ids
                .insert(word.to_owned(), self.words.len() as u32);
            self.words.push(word.to_owned());
        }
    }

    /// 放進一筆偏好（讀檔用）；同一筆重複出現時取後者。
    pub fn insert(&mut self, reading: Vec<Syllable>, preference: Preference) {
        self.intern(&reading, &preference.word);
        let list = self.readings.entry(reading).or_default();
        list.retain(|p| p.context != preference.context || p.word != preference.word);
        list.push(preference);
    }

    /// 從一次送出學習。回傳是否造成變更。
    pub fn learn(&mut self, observations: &[Observation]) -> bool {
        let mut changed = false;
        for o in observations {
            let near = o
                .before
                .as_ref()
                .map_or(Context::Start, |w| Context::After(w.clone()));
            for context in [Context::Anywhere, near] {
                changed |= self.observe(o, context);
            }
        }
        if changed && self.len() > MAX_PREFERENCES {
            self.prune();
        }
        changed
    }

    fn observe(&mut self, o: &Observation, context: Context) -> bool {
        let today = self.today;
        if !o.picked {
            let Some(list) = self.readings.get(&o.reading) else {
                return false;
            };
            if !list.iter().any(|p| p.context == context && p.picks > 0.0) {
                return false;
            }
        }
        self.entry(&o.reading, &o.word, context)
            .add(o.picked, today);
        true
    }

    fn entry(&mut self, reading: &[Syllable], word: &str, context: Context) -> &mut Preference {
        self.intern(reading, word);
        let list = self.readings.entry(reading.to_vec()).or_default();
        let at = list
            .iter()
            .position(|p| p.context == context && p.word == word)
            .unwrap_or_else(|| {
                list.push(Preference {
                    context,
                    word: word.to_owned(),
                    picks: 0.0,
                    uses: 0.0,
                    rejections: 0.0,
                    day: self.today,
                });
                list.len() - 1
            });
        &mut list[at]
    }

    /// 別再這樣選：在 `contexts` 壓低 `word`。手動選過的計數留著，[`restore`](Self::restore)
    /// 才能完全復原。
    pub fn reject(&mut self, reading: &[Syllable], word: &str, contexts: &[Context]) -> bool {
        let today = self.today;
        for context in contexts {
            let p = self.entry(reading, word, context.clone());
            p.bring_to(today);
            p.rejections = (p.rejections + 1.0).min(MAX_REJECTIONS);
        }
        if self.len() > MAX_PREFERENCES {
            self.prune();
        }
        !contexts.is_empty()
    }

    /// 復原一次 [`reject`](Self::reject)；更早按的仍然算數。回傳是否原本壓低著。
    pub fn restore(&mut self, reading: &[Syllable], word: &str, contexts: &[Context]) -> bool {
        let Some(list) = self.readings.get_mut(reading) else {
            return false;
        };
        let today = self.today;
        let mut changed = false;
        for p in list.iter_mut() {
            if p.rejections > 0.0 && p.word == word && contexts.contains(&p.context) {
                p.bring_to(today);
                p.rejections -= 1.0;
                if p.rejections < FORGET_BELOW {
                    p.rejections = 0.0;
                }
                changed = true;
            }
        }
        list.retain(|p| p.picks > 0.0 || p.uses > 0.0 || p.rejections > 0.0);
        if list.is_empty() {
            self.readings.remove(reading);
        }
        changed
    }

    /// 文字 `sent` 離開了組字區的最前面：接在它之後被壓低的詞，在最前面也壓低。
    pub(crate) fn drop_before(&mut self, sent: &str) {
        for list in self.readings.values_mut() {
            let moved: Vec<Preference> = list
                .iter()
                .filter(|p| matches!(p.context, Context::After(_)) && p.context.covers(Some(sent)))
                .map(|p| Preference {
                    context: Context::Start,
                    ..p.clone()
                })
                .collect();
            list.extend(moved);
        }
    }

    /// 忘記這段讀音的這個詞。回傳是否原本記得。
    pub fn forget(&mut self, reading: &[Syllable], word: &str) -> bool {
        let Some(list) = self.readings.get_mut(reading) else {
            return false;
        };
        let before = list.len();
        list.retain(|p| p.word != word);
        let changed = list.len() < before;
        if list.is_empty() {
            self.readings.remove(reading);
        }
        changed
    }

    /// 清除這段讀音的這個詞在非「別再這樣選」前文上的偏好，不影響其他前文的「別再這樣選」。
    pub fn clear_preferences(&mut self, reading: &[Syllable], word: &str) -> bool {
        let Some(list) = self.readings.get_mut(reading) else {
            return false;
        };
        let today = self.today;
        let before = list.len();
        list.retain(|p| p.word != word || p.is_rejected(today));
        let changed = list.len() < before;
        if list.is_empty() {
            self.readings.remove(reading);
        }
        changed
    }

    /// 取消這段讀音的這個詞在所有前文的「別再這樣選」；原本手動選過的計數仍保留。
    pub fn clear_rejections(&mut self, reading: &[Syllable], word: &str) -> bool {
        let Some(list) = self.readings.get_mut(reading) else {
            return false;
        };
        let mut changed = false;
        for p in list.iter_mut() {
            if p.word == word && p.rejections > 0.0 {
                p.rejections = 0.0;
                changed = true;
            }
        }
        list.retain(|p| p.picks > 0.0 || p.uses > 0.0 || p.rejections > 0.0);
        if list.is_empty() {
            self.readings.remove(reading);
        }
        changed
    }

    /// 忘記所有學到的偏好與「別再這樣選」。回傳原本是否有紀錄。
    pub fn clear(&mut self) -> bool {
        let had = !self.readings.is_empty();
        self.readings.clear();
        had
    }

    /// 取得這段讀音的這個詞目前所有的偏好紀錄（供復原用）。
    pub fn entries(&self, reading: &[Syllable], word: &str) -> Vec<Preference> {
        self.readings
            .get(reading)
            .map(|list| list.iter().filter(|p| p.word == word).cloned().collect())
            .unwrap_or_default()
    }

    /// 丟掉已經淡掉的選擇（連同只用來和它抗衡的計數），再把總數壓到上限以內。
    fn prune(&mut self) {
        let today = self.today;
        self.readings.retain(|_, list| {
            let alive: Vec<Context> = list
                .iter()
                .filter(|p| p.is_alive(today))
                .map(|p| p.context.clone())
                .collect();
            list.retain(|p| p.is_rejected(today) || alive.contains(&p.context));
            !list.is_empty()
        });
        let mut total = self.len();
        if total <= MAX_PREFERENCES {
            return;
        }
        let mut weakest: Vec<(f32, Vec<Syllable>, usize)> = self
            .readings
            .iter()
            .map(|(reading, list)| {
                let strength = |p: &Preference| p.evidence(today).max(p.rejection(today));
                let best = list.iter().map(strength).fold(0.0, f32::max);
                (best, reading.clone(), list.len())
            })
            .collect();
        weakest.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        // 多丟一成，才不會之後每次送出都要重新整理。
        for (_, reading, count) in weakest {
            if total <= MAX_PREFERENCES * 9 / 10 {
                break;
            }
            self.readings.remove(&reading);
            total -= count;
        }
    }

    /// 這段讀音不管前文時，對 `word` 的偏好有多強（0–1）。
    pub(crate) fn strength_anywhere(&self, reading: &[Syllable], word: &str) -> f32 {
        self.strength(reading, word, |c| *c == Context::Anywhere)
    }

    /// 這段讀音接在 `before` 之後時，對 `word` 的偏好有多強（0–1）。
    pub(crate) fn strength_after(
        &self,
        before: Option<&str>,
        reading: &[Syllable],
        word: &str,
    ) -> f32 {
        self.strength(reading, word, |c| c.matches(before))
    }

    /// 使用者說過 `word` 接在文字 `before` 之後時別再這樣選，現在還有多強（0–1）。同音詞也被
    /// 壓低過，表示要看上下文，除非這個詞明顯更常被壓低，否則不扣分。
    pub(crate) fn rejection(&self, before: Option<&str>, reading: &[Syllable], word: &str) -> f32 {
        let Some(list) = self.readings.get(reading) else {
            return 0.0;
        };
        let covering = |p: &&Preference| p.word == word && p.context.covers(before);
        list.iter()
            .filter(covering)
            .filter(|p| p.is_rejected(self.today))
            .filter_map(|p| {
                let threshold = p.context.rejection_threshold(reading.len())?;
                let rival = list
                    .iter()
                    .filter(|q| q.word != word && q.context == p.context)
                    .map(|q| q.rejection(self.today))
                    .fold(0.0, f32::max);
                let lead = p.rejection(self.today) - rival * RIVAL_WEIGHT;
                Some(((lead - threshold) / FULL_LEAD).clamp(0.0, 1.0))
            })
            .fold(0.0, f32::max)
    }

    /// 在 `contexts` 的任何一個之下，學到的偏好會替 `word` 加分。
    pub(crate) fn prefers(&self, reading: &[Syllable], word: &str, contexts: &[Context]) -> bool {
        contexts
            .iter()
            .any(|context| self.strength(reading, word, |c| c == context) > 0.0)
    }

    /// 在 `contexts` 的任何一個之下，「別再這樣選」夠強，之後的組字會替 `word` 扣分。
    pub(crate) fn rejects(&self, reading: &[Syllable], word: &str, contexts: &[Context]) -> bool {
        contexts.iter().any(|context| {
            let before = match context {
                Context::Anywhere => return false,
                Context::Start => None,
                Context::After(word) => Some(word.as_str()),
            };
            self.rejection(before, reading, word) > 0.0
        })
    }

    /// 這次組字裡按過「別再這樣選」：不管前文多弱都算。
    pub(crate) fn rejected_now(
        &self,
        before: Option<&str>,
        reading: &[Syllable],
        word: &str,
    ) -> bool {
        let list = self.readings.get(reading).into_iter().flatten();
        list.filter(|p| p.word == word && p.rejections > 0.0)
            .any(|p| p.context.covers(before))
    }

    /// 有沒有任何前文會讓 `word` 得到加分或扣分。
    pub(crate) fn may_have_context_bonus(&self, reading: &[Syllable], word: &str) -> bool {
        self.readings.get(reading).is_some_and(|list| {
            list.iter()
                .filter(|p| p.context != Context::Anywhere && p.word == word)
                .any(|p| p.picks > 0.0 || p.rejections > 0.0)
        })
    }

    /// `word` 在 `applies` 選中的那個前文之下，證據超過門檻多少，換算成 0–1。
    fn strength(
        &self,
        reading: &[Syllable],
        word: &str,
        applies: impl Fn(&Context) -> bool,
    ) -> f32 {
        let lead = self.lead(reading, word, applies);
        lead.map_or(0.0, |(lead, context)| {
            let threshold = context.threshold(reading.len());
            threshold.map_or(0.0, |t| ((lead - t) / FULL_LEAD).clamp(0.0, 1.0))
        })
    }

    /// 在同樣的前文之後，`word` 是不是比同音詞常選；不看門檻。
    pub(crate) fn chosen_after(
        &self,
        before: Option<&str>,
        reading: &[Syllable],
        word: &str,
    ) -> bool {
        self.lead(reading, word, |c| c.matches(before))
            .is_some_and(|(lead, _)| lead > 0.0)
    }

    /// 選字用：`word` 是不是這段讀音最近比較常手動選的，是的話回傳領先多少。
    pub(crate) fn favor(&self, reading: &[Syllable], word: &str) -> f32 {
        let lead = self.lead(reading, word, |c| *c == Context::Anywhere);
        lead.map_or(0.0, |(lead, _)| lead.max(0.0))
    }

    /// `word` 的證據減去最強的同音詞，以及對應的前文。沒有手動選過就是 `None`；
    /// 說過「別再這樣選」的詞不算。
    fn lead(
        &self,
        reading: &[Syllable],
        word: &str,
        applies: impl Fn(&Context) -> bool,
    ) -> Option<(f32, &Context)> {
        let list = self.readings.get(reading)?;
        let mut own = None;
        let mut rival = 0.0f32;
        let considered = |p: &&Preference| applies(&p.context) && !p.is_rejected(self.today);
        for p in list.iter().filter(considered) {
            if p.word != word {
                rival = rival.max(p.evidence(self.today));
            } else if p.is_alive(self.today) {
                own = Some((p.evidence(self.today), &p.context));
            }
        }
        own.map(|(own, context)| (own - rival * RIVAL_WEIGHT, context))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn syl(s: &str) -> Vec<Syllable> {
        s.split_whitespace().map(|x| x.parse().unwrap()).collect()
    }

    #[test]
    fn clear_rejections_restores_picks_and_drops_pure_rejections() {
        let mut learned = Learned::new(100);
        let reading = syl("ㄅㄢˇ ㄅㄣˇ");
        learned.learn(&[Observation {
            reading: reading.clone(),
            word: "版本".into(),
            before: Some("今天".into()),
            picked: true,
        }]);
        learned.reject(
            &reading,
            "版本",
            &[Context::Anywhere, Context::After("今天".into())],
        );
        learned.reject(
            &reading,
            "坂本",
            &[Context::Anywhere, Context::After("今天".into())],
        );

        assert!(learned.clear_rejections(&reading, "版本"));
        let version = learned.entries(&reading, "版本");
        assert_eq!(version.len(), 2);
        assert!(
            version
                .iter()
                .all(|p| p.rejections == 0.0 && p.is_alive(100))
        );

        assert!(learned.clear_rejections(&reading, "坂本"));
        assert!(learned.entries(&reading, "坂本").is_empty());
        assert!(!learned.clear_rejections(&reading, "坂本"));

        assert!(learned.clear());
        assert!(learned.is_empty());
        assert!(!learned.clear());
    }

    #[test]
    fn clear_preferences_preserves_rejections_in_other_contexts() {
        let mut learned = Learned::new(100);
        let reading = syl("ㄅㄢˇ ㄅㄣˇ");
        learned.learn(&[Observation {
            reading: reading.clone(),
            word: "版本".into(),
            before: Some("明天".into()),
            picked: true,
        }]);
        learned.reject(&reading, "版本", &[Context::After("今天".into())]);

        assert!(learned.clear_preferences(&reading, "版本"));
        let remaining = learned.entries(&reading, "版本");
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].context, Context::After("今天".into()));
        assert!(remaining[0].is_rejected(100));
    }
}
