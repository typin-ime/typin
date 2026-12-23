//! 使用者層從明確信號學到的偏好（ADR 0006）：純資料與規則，檔案與時鐘在 `ime-learn`。
//!
//! 每筆偏好是「這段讀音、在這個前文之後，選了這個詞」的計數，也就是使用者自己的 unigram
//! （[`Context::Anywhere`]）與 bigram（其他兩種）。計數分兩種：手動選字（修正紀錄），以及
//! 沒按退格就送出。後者只記在使用者曾經手動選過字的地方，用來維持或推翻那個選擇；
//! 從沒選過字的讀音不留下任何紀錄，所以檔案裡不會有使用者打過的每一句話。
//!
//! 計數有上限，每 [`HALF_LIFE_DAYS`] 天減半。學到的詞只會被拉到比最好的同音選擇高
//! [`crate::user_dict::USER_BOOST`]，不會更高；計算在 [`crate::user_dict::LayeredDict`]。

use std::collections::HashMap;

use crate::syllable::Syllable;

/// 計數減半的天數。
pub const HALF_LIFE_DAYS: f32 = 30.0;
/// 手動選字的計數上限。
pub const MAX_PICKS: f32 = 4.0;
/// 未退格送出的計數上限。
pub const MAX_USES: f32 = 40.0;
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

    fn matches(&self, before: Option<&str>) -> bool {
        match self {
            Self::Anywhere => false,
            Self::Start => before.is_none(),
            Self::After(word) => before == Some(word.as_str()),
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
    /// 最後一次更新的日子（1970-01-01 起算的天數）。
    pub day: u32,
}

impl Preference {
    fn decay(&self, today: u32) -> f32 {
        let days = today.saturating_sub(self.day) as f32;
        0.5f32.powf(days / HALF_LIFE_DAYS)
    }

    fn evidence(&self, today: u32) -> f32 {
        (self.picks + self.uses * USE_WEIGHT) * self.decay(today)
    }

    /// 手動選過，而且還沒淡掉。
    fn is_alive(&self, today: u32) -> bool {
        self.picks > 0.0 && self.evidence(today) >= FORGET_BELOW
    }

    fn add(&mut self, picked: bool, today: u32) {
        let decay = self.decay(today);
        self.picks = (self.picks * decay + f32::from(u8::from(picked))).min(MAX_PICKS);
        self.uses = (self.uses * decay + f32::from(u8::from(!picked))).min(MAX_USES);
        self.day = self.day.max(today);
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
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Learned {
    readings: HashMap<Vec<Syllable>, Vec<Preference>>,
    today: u32,
}

impl Learned {
    pub fn new(today: u32) -> Self {
        Self {
            readings: HashMap::new(),
            today,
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

    /// 放進一筆偏好（讀檔用）；同一筆重複出現時取後者。
    pub fn insert(&mut self, reading: Vec<Syllable>, preference: Preference) {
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
        let list = self.readings.entry(o.reading.clone()).or_default();
        let at = list
            .iter()
            .position(|p| p.context == context && p.word == o.word)
            .unwrap_or_else(|| {
                list.push(Preference {
                    context,
                    word: o.word.clone(),
                    picks: 0.0,
                    uses: 0.0,
                    day: today,
                });
                list.len() - 1
            });
        list[at].add(o.picked, today);
        true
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

    /// 丟掉已經淡掉的選擇（連同只用來和它抗衡的計數），再把總數壓到上限以內。
    fn prune(&mut self) {
        let today = self.today;
        self.readings.retain(|_, list| {
            let alive: Vec<Context> = list
                .iter()
                .filter(|p| p.is_alive(today))
                .map(|p| p.context.clone())
                .collect();
            list.retain(|p| alive.contains(&p.context));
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
                let best = list.iter().map(|p| p.evidence(today)).fold(0.0, f32::max);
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

    /// 有沒有任何前文會讓 `word` 得到加分。
    pub(crate) fn may_have_context_bonus(&self, reading: &[Syllable], word: &str) -> bool {
        self.readings.get(reading).is_some_and(|list| {
            list.iter()
                .any(|p| p.context != Context::Anywhere && p.picks > 0.0 && p.word == word)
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

    /// 選字用：`word` 是不是這段讀音最近比較常手動選的，是的話回傳領先多少。
    pub(crate) fn favor(&self, reading: &[Syllable], word: &str) -> f32 {
        let lead = self.lead(reading, word, |c| *c == Context::Anywhere);
        lead.map_or(0.0, |(lead, _)| lead.max(0.0))
    }

    /// `word` 的證據減去最強的同音詞，以及對應的前文。沒有手動選過就是 `None`。
    fn lead(
        &self,
        reading: &[Syllable],
        word: &str,
        applies: impl Fn(&Context) -> bool,
    ) -> Option<(f32, &Context)> {
        let list = self.readings.get(reading)?;
        let mut own = None;
        let mut rival = 0.0f32;
        for p in list.iter().filter(|p| applies(&p.context)) {
            if p.word != word {
                rival = rival.max(p.evidence(self.today));
            } else if p.is_alive(self.today) {
                own = Some((p.evidence(self.today), &p.context));
            }
        }
        own.map(|(own, context)| (own - rival * RIVAL_WEIGHT, context))
    }
}
