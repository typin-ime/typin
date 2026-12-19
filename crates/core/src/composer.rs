//! 組字狀態機（Seam A）：按鍵事件進、效果出。
//!
//! 每個按鍵事件都回傳完整的狀態快照，而不是增量差異，讓平台殼與測試都不必追蹤歷史。
//! 詞庫以 [`Dictionary`] 注入，這裡不碰任何平台 API 或 I/O。
//!
//! 目前涵蓋最小路徑：組音節、整句重算、Backspace、Esc、Enter 送出，以及空組字區時把
//! 無關按鍵交還宿主。游標移動、選字、候選窗與全形標點由後續 ticket 加上。

use crate::decoder::{Lattice, Segment};
use crate::dict::Dictionary;
use crate::keyboard::{KeyResult, SyllableEditor};

/// 組字區最多容納的音節數；超過時自動送出最前面的一段。
pub const MAX_SYLLABLES: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Space,
    Enter,
    Backspace,
    Delete,
    Esc,
    Tab,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: Key,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub caps_lock: bool,
}

impl KeyEvent {
    /// 沒有任何修飾鍵的按鍵。
    pub const fn plain(key: Key) -> Self {
        Self {
            key,
            shift: false,
            ctrl: false,
            alt: false,
            caps_lock: false,
        }
    }
}

impl From<Key> for KeyEvent {
    fn from(key: Key) -> Self {
        Self::plain(key)
    }
}

/// 組字區的一段（一個詞）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreeditSegment {
    pub text: String,
    /// 這段涵蓋的音節數；段與段之間就是斷詞邊界。
    pub syllables: usize,
    /// 使用者是否已固定這段的選字（選字功能完成前一律為 `false`）。
    pub pinned: bool,
}

/// 組字區的完整快照。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Preedit {
    pub segments: Vec<PreeditSegment>,
    /// 游標位置，以音節計（0 = 最前面）。
    pub cursor: usize,
    /// 游標處尚未完成的注音符號，例如「ㄋㄧ」。
    pub pending: String,
}

impl Preedit {
    pub fn is_empty(&self) -> bool {
        self.segments.is_empty() && self.pending.is_empty()
    }

    /// 組字區顯示的文字（不含未完成的注音符號）。
    pub fn text(&self) -> String {
        self.segments.iter().map(|s| s.text.as_str()).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// 組字區內容。
    Preedit(Preedit),
    /// 交給宿主插入的文字。
    Commit(String),
    /// 這個按鍵不歸輸入法處理，交還宿主。
    PassThrough,
}

/// 一個輸入情境的組字狀態。
#[derive(Debug)]
pub struct Composer<D> {
    dict: D,
    editor: SyllableEditor,
    lattice: Lattice,
    /// 目前的整句首選，每次網格改變後重新取出。
    segments: Vec<Segment>,
}

impl<D: Dictionary> Composer<D> {
    pub fn new(dict: D) -> Self {
        Self {
            dict,
            editor: SyllableEditor::new(),
            lattice: Lattice::new(),
            segments: Vec::new(),
        }
    }

    pub fn dictionary(&self) -> &D {
        &self.dict
    }

    /// 組字區與正在組的音節都是空的。
    pub fn is_empty(&self) -> bool {
        self.lattice.is_empty() && self.editor.pending().is_empty()
    }

    /// 丟掉組字區，不送出任何文字（例如焦點離開、宿主結束組字）。
    pub fn reset(&mut self) {
        self.clear();
    }

    /// 這個按鍵會不會被輸入法處理（不會交還宿主）。不改變任何狀態。
    ///
    /// 平台殼要先回答宿主「這個鍵你要不要」（例如 TSF 的 OnTestKeyDown），才真的送出按鍵；
    /// 答案必須和之後 [`key`](Self::key) 是否回傳 [`Effect::PassThrough`] 一致。
    pub fn accepts(&self, event: impl Into<KeyEvent>) -> bool {
        let event = event.into();
        if !self.is_empty() {
            return true;
        }
        if not_zhuyin(&event) {
            return false;
        }
        match event.key {
            Key::Char(c) => self.editor.clone().key(c) != KeyResult::Ignored,
            Key::Space => self.editor.clone().key(' ') != KeyResult::Ignored,
            _ => false,
        }
    }

    /// 處理一個按鍵事件。
    pub fn key(&mut self, event: impl Into<KeyEvent>) -> Vec<Effect> {
        let event = event.into();
        let empty = self.is_empty();
        if not_zhuyin(&event) {
            return self.ignore(empty);
        }
        match event.key {
            Key::Char(c) => self.zhuyin_key(c, empty),
            Key::Space => self.zhuyin_key(' ', empty),
            Key::Enter if !empty => self.commit_all(),
            Key::Backspace if !empty => {
                if !self.editor.backspace() {
                    self.lattice.pop();
                    self.refresh();
                }
                vec![self.snapshot()]
            }
            Key::Esc if !empty => {
                self.clear();
                vec![self.snapshot()]
            }
            _ => self.ignore(empty),
        }
    }

    fn zhuyin_key(&mut self, c: char, empty: bool) -> Vec<Effect> {
        match self.editor.key(c) {
            KeyResult::Absorbed => vec![self.snapshot()],
            KeyResult::Completed(syllable) => {
                self.lattice.push(&self.dict, syllable);
                self.refresh();
                let mut effects = Vec::new();
                if self.lattice.len() > MAX_SYLLABLES {
                    effects.push(self.commit_first_segment());
                }
                effects.push(self.snapshot());
                effects
            }
            KeyResult::Ignored => self.ignore(empty),
        }
    }

    /// 不歸注音處理的按鍵：組字區空著就交還宿主，否則先吞下並回傳目前快照。
    fn ignore(&self, empty: bool) -> Vec<Effect> {
        if empty {
            vec![Effect::PassThrough]
        } else {
            vec![self.snapshot()]
        }
    }

    fn commit_all(&mut self) -> Vec<Effect> {
        let text: String = self.segments.iter().map(|s| s.text.as_str()).collect();
        self.clear();
        let mut effects = Vec::new();
        if !text.is_empty() {
            effects.push(Effect::Commit(text));
        }
        effects.push(self.snapshot());
        effects
    }

    fn commit_first_segment(&mut self) -> Effect {
        let first = self.segments.remove(0);
        self.lattice.drain_front(&self.dict, first.syllables);
        self.refresh();
        Effect::Commit(first.text)
    }

    fn clear(&mut self) {
        self.editor = SyllableEditor::new();
        self.lattice.clear();
        self.segments.clear();
    }

    fn refresh(&mut self) {
        self.segments = self.lattice.best();
    }

    fn snapshot(&self) -> Effect {
        let pending = self.editor.pending();
        Effect::Preedit(Preedit {
            segments: self
                .segments
                .iter()
                .map(|s| PreeditSegment {
                    text: s.text.clone(),
                    syllables: s.syllables,
                    pinned: false,
                })
                .collect(),
            cursor: self.lattice.len(),
            pending: if pending.is_empty() {
                String::new()
            } else {
                pending.to_string()
            },
        })
    }
}

/// 修飾鍵組合、Caps Lock（英文）與 Shift 加字元（全形標點，尚未實作）都不組注音。
fn not_zhuyin(event: &KeyEvent) -> bool {
    event.ctrl || event.alt || event.caps_lock || (event.shift && matches!(event.key, Key::Char(_)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dict::{BaseDict, DictBuilder, Variant};
    use crate::syllable::Syllable;

    fn syl(s: &str) -> Vec<Syllable> {
        s.split_whitespace().map(|x| x.parse().unwrap()).collect()
    }

    fn dict_bytes() -> Vec<u8> {
        let mut b = DictBuilder::new();
        let p = Variant::Primary;
        b.add_phrase("你", &syl("ㄋㄧˇ"), -2.5, p);
        b.add_phrase("好", &syl("ㄏㄠˇ"), -2.4, p);
        b.add_phrase("你好", &syl("ㄋㄧˇ ㄏㄠˇ"), -4.0, p);
        b.add_phrase("是", &syl("ㄕˋ"), -1.5, p);
        b.add_phrase("市", &syl("ㄕˋ"), -3.5, p);
        b.add_phrase("場", &syl("ㄔㄤˇ"), -3.0, p);
        b.add_bigram("市", "場", -0.3);
        b.build()
    }

    /// 依序送出按鍵，回傳最後一個事件的效果。
    fn press(composer: &mut Composer<BaseDict<'_>>, keys: &str) -> Vec<Effect> {
        let mut last = Vec::new();
        for c in keys.chars() {
            last = composer.key(Key::Char(c));
        }
        last
    }

    fn preedit(effects: &[Effect]) -> &Preedit {
        effects
            .iter()
            .find_map(|e| match e {
                Effect::Preedit(p) => Some(p),
                _ => None,
            })
            .expect("every handled key returns a preedit snapshot")
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent {
            ctrl: true,
            ..KeyEvent::plain(Key::Char(c))
        }
    }

    #[test]
    fn types_and_commits_a_sentence() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "su3cl3");
        let effects = c.key(Key::Enter);
        assert_eq!(
            effects,
            [
                Effect::Commit("你好".into()),
                Effect::Preedit(Preedit::default())
            ]
        );
        assert!(c.is_empty());
    }

    #[test]
    fn every_key_returns_a_full_snapshot() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());

        let p = preedit(&press(&mut c, "su")).clone();
        assert_eq!(p.pending, "ㄋㄧ");
        assert!(p.segments.is_empty());
        assert_eq!(p.cursor, 0);

        let p = preedit(&press(&mut c, "3")).clone();
        assert_eq!(p.text(), "你");
        assert_eq!(p.pending, "");
        assert_eq!(p.cursor, 1);

        let p = preedit(&press(&mut c, "c")).clone();
        assert_eq!(p.text(), "你");
        assert_eq!(p.pending, "ㄏ");

        let p = preedit(&press(&mut c, "l3")).clone();
        assert_eq!(
            p.segments,
            [PreeditSegment {
                text: "你好".into(),
                syllables: 2,
                pinned: false
            }]
        );
        assert_eq!(p.cursor, 2);
    }

    #[test]
    fn later_syllables_change_earlier_choices() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        assert_eq!(preedit(&press(&mut c, "g4")).text(), "是");
        let p = preedit(&press(&mut c, "t;3")).clone();
        assert_eq!(p.text(), "市場");
        assert_eq!(p.segments.len(), 2, "segment boundary between 市 and 場");
    }

    #[test]
    fn unrelated_keys_pass_through_when_empty() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        for event in [
            KeyEvent::plain(Key::Enter),
            KeyEvent::plain(Key::Backspace),
            KeyEvent::plain(Key::Esc),
            KeyEvent::plain(Key::Left),
            KeyEvent::plain(Key::Char('[')),
            KeyEvent::plain(Key::Char('3')),
            KeyEvent::plain(Key::Space),
            ctrl('c'),
            KeyEvent {
                alt: true,
                ..KeyEvent::plain(Key::Char('s'))
            },
            KeyEvent {
                caps_lock: true,
                ..KeyEvent::plain(Key::Char('s'))
            },
        ] {
            assert_eq!(c.key(event), [Effect::PassThrough], "{event:?}");
        }
    }

    #[test]
    fn accepts_agrees_with_key() {
        // 平台殼先問 accepts 再送 key；兩者對「交不交還宿主」的判斷必須一致。
        let bytes = dict_bytes();
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let mut keys: Vec<Key> = (' '..='~').map(Key::Char).collect();
        keys.extend([
            Key::Space,
            Key::Enter,
            Key::Backspace,
            Key::Delete,
            Key::Esc,
            Key::Tab,
            Key::Left,
            Key::Right,
            Key::Up,
            Key::Down,
            Key::Home,
            Key::End,
            Key::PageUp,
            Key::PageDown,
        ]);
        for state in ["", "s", "su", "su3", "su3cl"] {
            for &key in &keys {
                for mods in 0..16u8 {
                    let event = KeyEvent {
                        key,
                        shift: mods & 1 != 0,
                        ctrl: mods & 2 != 0,
                        alt: mods & 4 != 0,
                        caps_lock: mods & 8 != 0,
                    };
                    let mut c = Composer::new(dict);
                    press(&mut c, state);
                    let accepted = c.accepts(event);
                    let passed = c.key(event) == [Effect::PassThrough];
                    assert_eq!(accepted, !passed, "state {state:?}, {event:?}");
                }
            }
        }
    }

    #[test]
    fn keys_are_absorbed_while_composing() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "su3");
        for event in [ctrl('c'), KeyEvent::plain(Key::Left)] {
            assert_eq!(preedit(&c.key(event)).text(), "你", "{event:?}");
        }
    }

    #[test]
    fn backspace_removes_symbols_then_syllables() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "su3c");
        assert_eq!(preedit(&c.key(Key::Backspace)).pending, "");
        let p = preedit(&c.key(Key::Backspace)).clone();
        assert!(p.is_empty());
        assert_eq!(c.key(Key::Backspace), [Effect::PassThrough]);
    }

    #[test]
    fn esc_clears_the_composition() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        press(&mut c, "su3c");
        assert!(preedit(&c.key(Key::Esc)).is_empty());
        assert!(c.is_empty());
    }

    #[test]
    fn overflow_commits_the_first_segment() {
        let bytes = dict_bytes();
        let mut c = Composer::new(BaseDict::from_bytes(&bytes).unwrap());
        for _ in 0..MAX_SYLLABLES {
            press(&mut c, "g4");
        }
        let effects = press(&mut c, "g4");
        assert!(matches!(&effects[0], Effect::Commit(t) if t == "是"));
        assert_eq!(preedit(&effects).cursor, MAX_SYLLABLES);
    }
}
