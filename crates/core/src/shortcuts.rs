//! 可以自訂的快捷鍵。哪些鍵可以選由 `ime-options` 決定，這裡只比對。

use crate::composer::{Key, KeyEvent};

/// 一起按住的修飾鍵。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

/// 一個按鍵組合。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chord {
    pub key: Key,
    pub modifiers: Modifiers,
}

/// 引擎處理的快捷鍵。「重新轉換」由平台殼處理，不在這裡。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shortcuts {
    /// 別再這樣選：候選窗開著時才有作用。
    pub reject: Chord,
    /// 新增自訂詞：按住這些再按 2 到 9，數字是字數。
    pub add_phrase: Modifiers,
    /// 符號表；候選窗開著時是選取的詞的表情。英文模式沒有作用。
    pub symbols: Chord,
}

impl Shortcuts {
    /// Shift+Delete、Ctrl+2–9 與 `` ` ``。
    pub const DEFAULT: Self = Self {
        reject: Chord {
            key: Key::Delete,
            modifiers: Modifiers {
                shift: true,
                ctrl: false,
                alt: false,
            },
        },
        add_phrase: Modifiers {
            shift: false,
            ctrl: true,
            alt: false,
        },
        symbols: Chord {
            key: Key::Char('`'),
            modifiers: Modifiers {
                shift: false,
                ctrl: false,
                alt: false,
            },
        },
    };
}

impl Default for Shortcuts {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl KeyEvent {
    fn chord(&self) -> Chord {
        Chord {
            key: self.key,
            modifiers: Modifiers {
                shift: self.shift,
                ctrl: self.ctrl,
                alt: self.alt,
            },
        }
    }

    /// 這個鍵是「別再這樣選」。
    pub(crate) fn is_reject(&self) -> bool {
        self.chord() == self.shortcuts.reject
    }

    /// 這個鍵是「符號表與表情」。
    pub(crate) fn is_symbols(&self) -> bool {
        self.chord() == self.shortcuts.symbols && !self.latin()
    }

    /// 這個鍵是「新增自訂詞」時，要加幾個字。
    pub(crate) fn add_phrase_length(&self) -> Option<usize> {
        match self.key {
            Key::Char(c @ '2'..='9') if self.chord().modifiers == self.shortcuts.add_phrase => {
                Some((c as u8 - b'0') as usize)
            }
            _ => None,
        }
    }
}
