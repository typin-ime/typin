//! 使用者詞庫介面與疊加詞庫（ADR 0006）。
//!
//! 基礎詞庫永不修改；使用者加的詞以有上限的加分疊加在基礎模型之上，
//! 隱藏的基礎詞則不再作為候選或首選。檔案格式與持久化在 `ime-learn`。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, RwLock};

use crate::decoder::phrase_score;
use crate::dict::{Dictionary, Phrase, Variant, WordId};
use crate::syllable::Syllable;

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

/// 僅剩唯一單音節且被隱藏時的降分，避免罕見單音節完全無字可出。
const HIDDEN_FALLBACK_PENALTY: f32 = -10.0;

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
}

impl MemoryUserDict {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_data(data: UserDictData) -> Self {
        Self {
            inner: RwLock::new(Arc::new(data)),
        }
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
        self.mutate(|d| d.remove_added(syllables, text))
    }

    fn hide_phrase(&self, syllables: &[Syllable], text: &str) -> bool {
        self.mutate(|d| d.insert_hidden(syllables.to_vec(), text.to_owned()))
    }
}

/// 把使用者詞庫快照以有上限的加分疊加在唯讀基礎詞庫之上。
pub struct LayeredDict<'a, D> {
    base: &'a D,
    user: Arc<UserDictData>,
}

impl<'a, D> LayeredDict<'a, D> {
    pub fn new(base: &'a D, user: Arc<UserDictData>) -> Self {
        Self { base, user }
    }
}

impl<D: Dictionary> Dictionary for LayeredDict<'_, D> {
    fn phrases(&self, syllables: &[Syllable]) -> Vec<Phrase<'_>> {
        let base_phrases = self.base.phrases(syllables);
        if self.user.is_empty() {
            return base_phrases;
        }
        let user_texts = self.user.phrases(syllables);
        let mut out: Vec<Phrase<'_>> = base_phrases
            .iter()
            .copied()
            .filter(|p| !self.user.is_hidden(syllables, p.text))
            .collect();

        if syllables.len() == 1
            && out.is_empty()
            && user_texts.is_empty()
            && !base_phrases.is_empty()
        {
            out = base_phrases
                .into_iter()
                .map(|mut p| {
                    p.log_prob += HIDDEN_FALLBACK_PENALTY;
                    p
                })
                .collect();
            return out;
        }

        if user_texts.is_empty() {
            return out;
        }

        let top_base = out
            .iter()
            .map(phrase_score)
            .max_by(|a, b| a.total_cmp(b))
            .map(|s| s as f32);

        let user_score = match top_base {
            Some(top) if top >= USER_SCORE_CAP => top + 0.05,
            Some(top) => (top + USER_BOOST).min(USER_SCORE_CAP),
            None => NOVEL_USER_SCORE,
        };

        out.retain(|p| !user_texts.iter().any(|u| u == p.text));
        for text in user_texts {
            out.push(Phrase {
                word: self.user.word_id(text),
                text: text.as_str(),
                log_prob: user_score,
                variant: Variant::Primary,
            });
        }
        out.sort_by(|a, b| phrase_score(b).total_cmp(&phrase_score(a)));
        out
    }

    fn bigram(&self, prev: WordId, next: WordId) -> Option<f32> {
        if prev.0 >= USER_WORD_ID_BASE || next.0 >= USER_WORD_ID_BASE {
            return None;
        }
        self.base.bigram(prev, next)
    }

    fn word(&self, id: WordId) -> &str {
        if id.0 >= USER_WORD_ID_BASE {
            self.user.word(id)
        } else {
            self.base.word(id)
        }
    }
}
