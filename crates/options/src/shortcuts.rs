//! 可以自訂的快捷鍵：登錄值的寫法，以及哪些鍵可以選。
//!
//! 規則只寫在這裡：設定介面存之前用 [`UserShortcuts::check`] 問，讀登錄時也用同一套，
//! 所以手動寫進登錄的壞值不會讓人打不出字。

use std::fmt;
use std::str::FromStr;

use ime_protocol::{Chord, Key, Modifiers, Shortcuts};

/// 可以自訂快捷鍵的功能。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Function {
    /// 重新轉換。
    Reconvert,
    /// 別再這樣選。
    Reject,
    /// 新增自訂詞：只選修飾鍵，再按 2 到 9。
    AddPhrase,
    /// 符號表與表情。
    Symbols,
}

impl Function {
    pub const ALL: [Self; 4] = [
        Self::Reconvert,
        Self::Reject,
        Self::AddPhrase,
        Self::Symbols,
    ];

    /// 設定介面列出的選擇，第一個是預設。任意搭配都不會撞在一起。登錄值可以是其他能用的鍵。
    pub fn choices(self) -> &'static [&'static str] {
        match self {
            Self::Reconvert => &[
                "win+/",
                "ctrl+alt+/",
                "ctrl+alt+r",
                "ctrl+alt+backspace",
                "ctrl+shift+backspace",
            ],
            Self::Reject => &[
                "shift+delete",
                "ctrl+delete",
                "shift+backspace",
                "ctrl+backspace",
                "f9",
            ],
            Self::AddPhrase => &["ctrl", "alt", "ctrl+shift", "ctrl+alt"],
            Self::Symbols => &["`", "f8", "ctrl+alt+`", "ctrl+alt+s", "ctrl+alt+k"],
        }
    }
}

/// 按下的鍵，和登錄值、設定介面用同樣的寫法：`ctrl+shift+backspace`、`win+/`、`f8`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pressed {
    pub win: bool,
    pub chord: Chord,
}

/// 叫出重新轉換的快捷鍵（D9）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ReconvertKey {
    /// Win+/：Windows 自己的「輸入法重新轉換」鍵，由 TSF 攔下。
    #[default]
    WinSlash,
    /// 薄殼自己認的按鍵。
    Chord(Chord),
}

/// 目前的四個快捷鍵。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UserShortcuts {
    pub reconvert: ReconvertKey,
    pub typing: Shortcuts,
}

/// 為什麼不能用這個鍵。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// 輸入法不認得的鍵，或不是這個功能的寫法。
    Unsupported,
    /// 打字要用的字元鍵：大千配列的注音、數字或標點。
    TypingKey(char),
    /// Enter、方向鍵等，組字和選字時要用。
    EditingKey,
    /// Backspace、Delete 要加修飾鍵。
    NeedsModifier,
    /// 要加兩個修飾鍵：`` ` ``，以及不只在候選窗裡有作用的 Backspace、Delete。
    NeedsTwoModifiers,
    /// 只加 Ctrl 或只加 Alt 的字元鍵是各程式自己的快捷鍵。
    AppShortcut,
    /// 除了重新轉換的 Win+/，含 Win 的組合都屬於 Windows；Alt+F4 也是。
    WindowsShortcut,
    /// 已經是這個功能的快捷鍵。
    TakenBy(Function),
}

/// 新增自訂詞可以選的修飾鍵。
pub const ADD_PHRASE_CHOICES: [Modifiers; 4] = [
    Modifiers::CTRL,
    Modifiers::ALT,
    Modifiers::CTRL_SHIFT,
    Modifiers::CTRL_ALT,
];

const NAMED_KEYS: [(&str, Key); 14] = [
    ("space", Key::Space),
    ("enter", Key::Enter),
    ("backspace", Key::Backspace),
    ("delete", Key::Delete),
    ("esc", Key::Esc),
    ("tab", Key::Tab),
    ("left", Key::Left),
    ("right", Key::Right),
    ("up", Key::Up),
    ("down", Key::Down),
    ("home", Key::Home),
    ("end", Key::End),
    ("pageup", Key::PageUp),
    ("pagedown", Key::PageDown),
];

fn key_from_name(name: &str) -> Option<Key> {
    if let Some((_, key)) = NAMED_KEYS.iter().find(|(n, _)| *n == name) {
        return Some(*key);
    }
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        let typed = c.is_ascii_lowercase() || c.is_ascii_digit() || ";=,-./`[\\]'".contains(c);
        return typed.then_some(Key::Char(c));
    }
    let n = name.strip_prefix('f')?.parse().ok()?;
    (1..=12).contains(&n).then_some(Key::F(n))
}

impl FromStr for Pressed {
    type Err = Refusal;

    fn from_str(text: &str) -> Result<Self, Refusal> {
        let text = text.to_ascii_lowercase();
        let (modifiers, key) = text.rsplit_once('+').unwrap_or(("", &text));
        let (win, modifiers) = parse_modifiers(modifiers).ok_or(Refusal::Unsupported)?;
        let key = key_from_name(key).ok_or(Refusal::Unsupported)?;
        Ok(Self {
            win,
            chord: Chord { key, modifiers },
        })
    }
}

/// `ctrl+shift` 這樣的一串修飾鍵；第一個值是有沒有 Win。
fn parse_modifiers(text: &str) -> Option<(bool, Modifiers)> {
    let mut win = false;
    let mut m = Modifiers::NONE;
    for name in text.split('+').filter(|_| !text.is_empty()) {
        match name {
            "win" => win = true,
            "ctrl" => m.ctrl = true,
            "alt" => m.alt = true,
            "shift" => m.shift = true,
            _ => return None,
        }
    }
    Some((win, m))
}

impl fmt::Display for Pressed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.win {
            f.write_str("win+")?;
        }
        let modifiers = modifiers_text(self.chord.modifiers);
        if !modifiers.is_empty() {
            write!(f, "{modifiers}+")?;
        }
        match self.chord.key {
            Key::Char(c) => write!(f, "{c}"),
            Key::F(n) => write!(f, "f{n}"),
            key => {
                let named = NAMED_KEYS.iter().find(|(_, k)| *k == key);
                f.write_str(named.map_or("", |(name, _)| name))
            }
        }
    }
}

fn modifiers_text(m: Modifiers) -> String {
    let names = [(m.ctrl, "ctrl"), (m.alt, "alt"), (m.shift, "shift")];
    let held: Vec<_> = names.iter().filter(|n| n.0).map(|n| n.1).collect();
    held.join("+")
}

impl UserShortcuts {
    /// `function` 現在的快捷鍵，寫成登錄值。
    pub fn text(&self, function: Function) -> String {
        let chord = match function {
            Function::Reconvert => match self.reconvert {
                ReconvertKey::WinSlash => return "win+/".into(),
                ReconvertKey::Chord(chord) => chord,
            },
            Function::Reject => self.typing.reject,
            Function::AddPhrase => return modifiers_text(self.typing.add_phrase),
            Function::Symbols => self.typing.symbols,
        };
        Pressed { win: false, chord }.to_string()
    }

    /// 把 `function` 的快捷鍵換成 `text`；不能用時不變，回傳原因。
    pub fn check(self, function: Function, text: &str) -> Result<Self, Refusal> {
        let changed = self.with(function, text)?;
        match Function::ALL
            .into_iter()
            .find(|&other| other != function && changed.collide(function, other))
        {
            Some(other) => Err(Refusal::TakenBy(other)),
            None => Ok(changed),
        }
    }

    /// 只看這個鍵本身能不能用，不看有沒有和別的功能重複。
    fn with(mut self, function: Function, text: &str) -> Result<Self, Refusal> {
        if function == Function::AddPhrase {
            let choice = parse_modifiers(&text.to_ascii_lowercase())
                .filter(|(win, m)| !win && ADD_PHRASE_CHOICES.contains(m));
            self.typing.add_phrase = choice.ok_or(Refusal::Unsupported)?.1;
            return Ok(self);
        }
        let Pressed { win, chord } = text.parse()?;
        if win {
            let slash = chord.key == Key::Char('/') && chord.modifiers == Modifiers::NONE;
            if slash && function == Function::Reconvert {
                self.reconvert = ReconvertKey::WinSlash;
                return Ok(self);
            }
            return Err(if slash && self.reconvert == ReconvertKey::WinSlash {
                Refusal::TakenBy(Function::Reconvert)
            } else {
                Refusal::WindowsShortcut
            });
        }
        usable(function, chord)?;
        match function {
            Function::Reconvert => self.reconvert = ReconvertKey::Chord(chord),
            Function::Reject => self.typing.reject = chord,
            Function::Symbols => self.typing.symbols = chord,
            Function::AddPhrase => unreachable!("前面已經處理"),
        }
        Ok(self)
    }

    fn chord(&self, function: Function) -> Option<Chord> {
        match function {
            Function::Reconvert => match self.reconvert {
                ReconvertKey::WinSlash => None,
                ReconvertKey::Chord(chord) => Some(chord),
            },
            Function::Reject => Some(self.typing.reject),
            Function::Symbols => Some(self.typing.symbols),
            Function::AddPhrase => None,
        }
    }

    /// 兩個功能會搶同一個按鍵。
    fn collide(&self, a: Function, b: Function) -> bool {
        let adds = |chord: Option<Chord>| {
            chord.is_some_and(|c| {
                matches!(c.key, Key::Char('2'..='9')) && c.modifiers == self.typing.add_phrase
            })
        };
        match (a, b) {
            (Function::AddPhrase, other) | (other, Function::AddPhrase) => adds(self.chord(other)),
            _ => self.chord(a).is_some() && self.chord(a) == self.chord(b),
        }
    }

    /// 從登錄值讀回來。`stored` 給每個功能存的字串；不能用的值當作沒設定，
    /// 兩個功能的值重複時後面的當作沒設定。
    pub fn read(stored: impl Fn(Function) -> Option<String>) -> Self {
        Function::ALL.into_iter().fold(Self::default(), |s, f| {
            stored(f).and_then(|t| s.check(f, &t).ok()).unwrap_or(s)
        })
    }
}

/// `chord` 當成 `function` 的快捷鍵會不會讓人打不出字，或搶走各程式常用的鍵。
fn usable(function: Function, chord: Chord) -> Result<(), Refusal> {
    let m = chord.modifiers;
    let held = [m.shift, m.ctrl, m.alt].into_iter().filter(|h| *h).count();
    match chord.key {
        Key::F(4) if m == Modifiers::ALT => Err(Refusal::WindowsShortcut),
        Key::F(_) => Ok(()),
        // 不是注音鍵，本來就是符號表。
        Key::Char('`') if held == 0 => match function {
            Function::Symbols => Ok(()),
            _ => Err(Refusal::NeedsTwoModifiers),
        },
        Key::Char(c) if !m.ctrl && !m.alt => Err(Refusal::TypingKey(c)),
        Key::Char(_) if held < 2 => Err(Refusal::AppShortcut),
        Key::Char(_) => Ok(()),
        Key::Backspace | Key::Delete => match (held, function) {
            (0, _) => Err(Refusal::NeedsModifier),
            // 只在候選窗開著時有作用，不會搶走各程式的 Ctrl+Backspace。
            (1, Function::Reject) | (2.., _) => Ok(()),
            (1, _) => Err(Refusal::NeedsTwoModifiers),
        },
        _ => Err(Refusal::EditingKey),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Function::{AddPhrase, Reconvert, Reject, Symbols};

    fn refusal(function: Function, text: &str) -> Refusal {
        UserShortcuts::default().check(function, text).unwrap_err()
    }

    #[test]
    fn the_defaults_are_the_keys_from_before_they_could_be_changed() {
        let s = UserShortcuts::default();
        assert_eq!(
            Function::ALL.map(|f| s.text(f)),
            ["win+/", "shift+delete", "ctrl", "`"]
        );
        // 每個預設值自己也通過規則，所以隨時可以還原。
        for f in Function::ALL {
            assert_eq!(s.check(f, &s.text(f)), Ok(s));
        }
    }

    #[test]
    fn every_combination_of_the_offered_choices_works() {
        let count = Function::ALL.iter().map(|f| f.choices().len()).product();
        for mut n in 0..count {
            let picks = Function::ALL.map(|f| {
                let choices = f.choices();
                let pick = choices[n % choices.len()];
                n /= choices.len();
                (f, pick)
            });
            let s = UserShortcuts::read(|f| Some(picks[f as usize].1.to_owned()));
            for (f, text) in picks {
                assert_eq!(s.text(f), text);
            }
        }
        let first = Function::ALL.map(|f| f.choices()[0].to_owned());
        assert_eq!(
            first,
            Function::ALL.map(|f| UserShortcuts::default().text(f))
        );
    }

    #[test]
    fn chosen_keys_are_written_the_way_they_are_read() {
        for (function, text) in [
            (Reconvert, "ctrl+shift+backspace"),
            (Reconvert, "ctrl+alt+r"),
            (Reconvert, "f9"),
            (Reject, "ctrl+delete"),
            (Reject, "ctrl+shift+d"),
            (AddPhrase, "ctrl+shift"),
            (AddPhrase, "alt"),
            (AddPhrase, "ctrl+alt"),
            (Symbols, "ctrl+alt+shift+\\"),
            (Symbols, "alt+f8"),
        ] {
            let s = UserShortcuts::default().check(function, text).unwrap();
            assert_eq!(s.text(function), text);
            // 其他三個不變。
            for other in Function::ALL.into_iter().filter(|o| *o != function) {
                assert_eq!(s.text(other), UserShortcuts::default().text(other));
            }
        }
        let s = UserShortcuts::default().check(Reject, "Shift+Ctrl+D");
        assert_eq!(s.unwrap().text(Reject), "ctrl+shift+d");
    }

    #[test]
    fn keys_needed_for_typing_are_refused_with_the_reason() {
        for f in [Reconvert, Reject, Symbols] {
            for c in "1qaz2wsxedcrfv5tgbyhnujm8ik,9ol.0p;/-6347=[]\\'".chars() {
                assert_eq!(refusal(f, &c.to_string()), Refusal::TypingKey(c));
                assert_eq!(refusal(f, &format!("shift+{c}")), Refusal::TypingKey(c));
                assert_eq!(refusal(f, &format!("ctrl+{c}")), Refusal::AppShortcut);
                assert_eq!(refusal(f, &format!("alt+{c}")), Refusal::AppShortcut);
            }
            for key in [
                "space", "enter", "esc", "tab", "left", "right", "up", "down", "home", "end",
                "pageup", "pagedown",
            ] {
                assert_eq!(refusal(f, key), Refusal::EditingKey);
                assert_eq!(refusal(f, &format!("ctrl+alt+{key}")), Refusal::EditingKey);
            }
            assert_eq!(refusal(f, "backspace"), Refusal::NeedsModifier);
            assert_eq!(refusal(f, "alt+f4"), Refusal::WindowsShortcut);
            assert_eq!(refusal(f, "win+a"), Refusal::WindowsShortcut);
            for unknown in ["", "ctrl", "ctrl+", "f13", "hyper+a", "é", "ctrl+numlock"] {
                assert_eq!(refusal(f, unknown), Refusal::Unsupported, "{unknown}");
            }
        }
        assert_eq!(refusal(Reject, "`"), Refusal::NeedsTwoModifiers);
        assert_eq!(refusal(Reject, "win+/"), Refusal::TakenBy(Reconvert));
        let moved = UserShortcuts::default().check(Reconvert, "f9").unwrap();
        assert_eq!(moved.check(Reject, "win+/"), Err(Refusal::WindowsShortcut));
        assert_eq!(
            refusal(Reconvert, "ctrl+backspace"),
            Refusal::NeedsTwoModifiers
        );
        assert_eq!(refusal(Symbols, "shift+delete"), Refusal::NeedsTwoModifiers);
        for text in ["", "shift", "alt+shift", "win", "ctrl+2"] {
            assert_eq!(refusal(AddPhrase, text), Refusal::Unsupported, "{text}");
        }
    }

    #[test]
    fn two_functions_never_share_a_key() {
        let s = UserShortcuts::default().check(Reconvert, "f9").unwrap();
        assert_eq!(s.check(Symbols, "f9"), Err(Refusal::TakenBy(Reconvert)));
        assert_eq!(s.check(Reject, "f9"), Err(Refusal::TakenBy(Reconvert)));
        // 數字鍵和新增自訂詞搶同一個組合，從哪一邊改都擋下；1 和 0 不是字數。
        let s = UserShortcuts::default()
            .check(Symbols, "ctrl+shift+3")
            .unwrap();
        assert_eq!(
            s.check(AddPhrase, "ctrl+shift"),
            Err(Refusal::TakenBy(Symbols))
        );
        let s = UserShortcuts::default()
            .check(AddPhrase, "ctrl+shift")
            .unwrap();
        assert_eq!(
            s.check(Reject, "ctrl+shift+9"),
            Err(Refusal::TakenBy(AddPhrase))
        );
        assert!(s.check(Reject, "ctrl+shift+1").is_ok());
    }

    #[test]
    fn a_default_key_is_never_taken_by_another_function() {
        // 還原預設因此一定會成功。
        for f in Function::ALL {
            let default = UserShortcuts::default().text(f);
            for other in Function::ALL.into_iter().filter(|o| *o != f) {
                assert!(UserShortcuts::default().check(other, &default).is_err());
            }
        }
        for digit in 2..=9 {
            for f in [Reconvert, Reject, Symbols] {
                assert_eq!(refusal(f, &format!("ctrl+{digit}")), Refusal::AppShortcut);
            }
        }
    }

    #[test]
    fn bad_stored_values_fall_back_to_the_default() {
        let s = UserShortcuts::read(|f| {
            Some(
                match f {
                    Reconvert => "f9",
                    Reject => "a",
                    AddPhrase => "win",
                    Symbols => "f9",
                }
                .into(),
            )
        });
        assert_eq!(
            Function::ALL.map(|f| s.text(f)),
            ["f9", "shift+delete", "ctrl", "`"]
        );
    }
}
