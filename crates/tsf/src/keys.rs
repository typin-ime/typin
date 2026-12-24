//! 把 Windows 虛擬鍵碼轉成協定的按鍵事件。
//!
//! 大千配列綁在實體鍵位上，所以這裡依美式鍵盤的鍵位取字元，不經過目前的鍵盤配置；
//! 修飾鍵狀態另外帶上，由引擎決定要不要組注音。

use ime_protocol::{Chord, Key, KeyEvent, Shortcuts};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub caps_lock: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mode {
    pub english: bool,
    pub fullwidth: bool,
    /// 半形標點設定（見 `ime_options`）。
    pub halfwidth_punctuation: bool,
    /// 打開了 Ctrl 標點。只在這裡用，不交給引擎。
    pub ctrl_punctuation: bool,
    /// 關掉了自動補聲調（見 `ime_options`）。
    pub strict_tones: bool,
    /// 關掉了鄰鍵容錯。
    pub strict_keys: bool,
    /// 開著的模糊音，一組一個位元。
    pub fuzzy: u8,
    /// 打開了中英混打。
    pub mixed_english: bool,
    /// 使用者選的快捷鍵。
    pub shortcuts: Shortcuts,
}

/// 虛擬鍵碼對應的鍵；輸入法不處理的鍵是 `None`。
fn key(vk: u16) -> Option<Key> {
    Some(match vk {
        0x41..=0x5A => Key::Char(char::from(vk as u8).to_ascii_lowercase()),
        0x30..=0x39 => Key::Char(char::from(vk as u8)),
        0x20 => Key::Space,
        0x0D => Key::Enter,
        0x08 => Key::Backspace,
        0x2E => Key::Delete,
        0x1B => Key::Esc,
        0x09 => Key::Tab,
        0x25 => Key::Left,
        0x26 => Key::Up,
        0x27 => Key::Right,
        0x28 => Key::Down,
        0x24 => Key::Home,
        0x23 => Key::End,
        0x21 => Key::PageUp,
        0x22 => Key::PageDown,
        0xBA => Key::Char(';'),
        0xBB => Key::Char('='),
        0xBC => Key::Char(','),
        0xBD => Key::Char('-'),
        0xBE => Key::Char('.'),
        0xBF => Key::Char('/'),
        0xC0 => Key::Char('`'),
        0xDB => Key::Char('['),
        0xDC => Key::Char('\\'),
        0xDD => Key::Char(']'),
        0xDE => Key::Char('\''),
        0x70..=0x7B => Key::F((vk - 0x6F) as u8),
        _ => return None,
    })
}

/// 輸入法不處理的鍵（修飾鍵本身、數字鍵盤……）回傳 `None`，直接交還宿主。
/// `mode` 是目前的中英、全半形狀態與影響按鍵的選項，跟著按鍵交給引擎。
pub fn key_event(vk: u16, m: Modifiers, mode: Mode) -> Option<KeyEvent> {
    let key = key(vk)?;
    let as_shift = mode.ctrl_punctuation && is_ctrl_punctuation(key, m, mode.english);
    Some(KeyEvent {
        key,
        shift: m.shift || as_shift,
        ctrl: m.ctrl && !as_shift,
        alt: m.alt,
        caps_lock: m.caps_lock,
        english: mode.english,
        fullwidth: mode.fullwidth,
        halfwidth_punctuation: mode.halfwidth_punctuation,
        strict_tones: mode.strict_tones,
        strict_keys: mode.strict_keys,
        fuzzy: mode.fuzzy,
        mixed_english: mode.mixed_english,
        shortcuts: mode.shortcuts,
    })
}

/// 中文模式的 Ctrl+, 與 Ctrl+.：打開 Ctrl 標點時當成按住 Shift，引擎不必分辨兩種按法。
/// 只認這兩個鍵，Ctrl+/、Ctrl+[ 等常用的快捷鍵仍然交給宿主。
fn is_ctrl_punctuation(key: Key, m: Modifiers, english: bool) -> bool {
    let ctrl_only = m.ctrl && !m.shift && !m.alt;
    ctrl_only && !english && !m.caps_lock && matches!(key, Key::Char(',' | '.'))
}

/// Shift+Space 切換全形與半形英數（不與 Ctrl、Alt 同時按）。
pub fn is_fullwidth_toggle(vk: u16, m: Modifiers) -> bool {
    vk == 0x20 && m.shift && !m.ctrl && !m.alt
}

/// 按下的正好是 `chord`，修飾鍵不多也不少。
pub fn is_chord(vk: u16, m: Modifiers, chord: Chord) -> bool {
    let held = ime_protocol::Modifiers {
        shift: m.shift,
        ctrl: m.ctrl,
        alt: m.alt,
    };
    key(vk) == Some(chord.key) && held == chord.modifiers
}

fn is_shift(vk: u16) -> bool {
    matches!(vk, 0x10 | 0xA0 | 0xA1)
}

/// 偵測單按 Shift：按下到放開之間沒有按其他鍵，也沒有按住 Ctrl、Alt、Windows 鍵。
/// 不限按住多久。
///
/// 要看到宿主自己處理的按鍵與放開按鍵的事件，所以放在薄殼、不經過引擎。
/// TSF 可能對同一次按鍵呼叫兩次（先測試再處理），這裡兩次都無害。
#[derive(Debug, Default)]
pub struct ShiftTap {
    armed: bool,
}

impl ShiftTap {
    /// 任何鍵按下。`chorded` 是當下有沒有按住 Ctrl、Alt 或 Windows 鍵。
    ///
    /// 自動重複只會重複最後按下的鍵，所以 Shift 的重複事件只出現在還沒按其他鍵之前。
    pub fn key_down(&mut self, vk: u16, chorded: bool) {
        self.armed = is_shift(vk) && !chorded;
    }

    /// 任何鍵放開；回傳這次是不是單按 Shift。同一次按壓只回報一次。
    pub fn key_up(&mut self, vk: u16) -> bool {
        is_shift(vk) && std::mem::take(&mut self.armed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(vk: u16) -> Option<Key> {
        key_event(vk, Modifiers::default(), Mode::default()).map(|e| e.key)
    }

    #[test]
    fn every_daqian_key_has_a_virtual_key() {
        // 大千配列用到的全部鍵位：字母、數字與這五個標點。
        let mut seen = String::new();
        for vk in 0..=0xFFu16 {
            if let Some(Key::Char(c)) = plain(vk) {
                seen.push(c);
            }
        }
        for c in "1qaz2wsxedcrfv5tgbyhnujm8ik,9ol.0p;/-6347 "
            .chars()
            .filter(|c| *c != ' ')
        {
            assert!(seen.contains(c), "{c}");
        }
    }

    #[test]
    fn letters_are_lowercase_and_modifiers_are_carried() {
        let m = Modifiers {
            shift: true,
            ctrl: false,
            alt: false,
            caps_lock: true,
        };
        let e = key_event(0x41, m, Mode::default()).unwrap();
        assert_eq!(e.key, Key::Char('a'));
        assert!(e.shift && e.caps_lock && !e.ctrl && !e.alt);
    }

    #[test]
    fn modes_are_carried_with_the_key() {
        let shortcuts = Shortcuts {
            add_phrase: ime_protocol::Modifiers::ALT,
            ..Shortcuts::DEFAULT
        };
        let e = key_event(
            0x41,
            Modifiers::default(),
            Mode {
                english: true,
                fullwidth: true,
                halfwidth_punctuation: true,
                ctrl_punctuation: true,
                strict_tones: true,
                strict_keys: true,
                fuzzy: 0b101,
                mixed_english: true,
                shortcuts,
            },
        )
        .unwrap();
        assert!(e.english && e.fullwidth && e.halfwidth_punctuation && e.strict_tones);
        assert_eq!((e.strict_keys, e.fuzzy), (true, 0b101));
        assert!(e.mixed_english);
        assert_eq!(e.shortcuts, shortcuts);
        let p = key_event(0x41, Modifiers::default(), Mode::default()).unwrap();
        assert!(!p.english && !p.fullwidth && !p.halfwidth_punctuation && !p.strict_tones);
        assert_eq!((p.strict_keys, p.fuzzy), (false, 0));
        assert!(!p.mixed_english);
        assert_eq!(p.shortcuts, Shortcuts::DEFAULT);
    }

    #[test]
    fn ctrl_punctuation_is_sent_as_shift_only_in_chinese_mode() {
        const COMMA: u16 = 0xBC;
        const PERIOD: u16 = 0xBE;
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        let on = Mode {
            ctrl_punctuation: true,
            ..Mode::default()
        };
        for vk in [COMMA, PERIOD] {
            assert_eq!(key_event(vk, ctrl, on), key_event(vk, shift, on));
        }

        // 其他情況修飾鍵原樣帶上，引擎會交還宿主。
        let english = Mode {
            english: true,
            ..on
        };
        let with_shift = Modifiers {
            shift: true,
            ..ctrl
        };
        let with_alt = Modifiers { alt: true, ..ctrl };
        let with_caps = Modifiers {
            caps_lock: true,
            ..ctrl
        };
        for (vk, m, mode) in [
            (COMMA, ctrl, Mode::default()),
            (COMMA, ctrl, english),
            (COMMA, with_shift, on),
            (COMMA, with_alt, on),
            (COMMA, with_caps, on),
            (0xBF, ctrl, on), // Ctrl+/
            (0x43, ctrl, on), // Ctrl+C
        ] {
            let e = key_event(vk, m, mode).unwrap();
            assert_eq!((e.ctrl, e.shift), (true, m.shift), "{vk:#x} {m:?} {mode:?}");
        }
    }

    #[test]
    fn shift_space_is_fullwidth_toggle() {
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        assert!(is_fullwidth_toggle(0x20, shift));
        assert!(!is_fullwidth_toggle(0x20, Modifiers::default()));
        assert!(!is_fullwidth_toggle(
            0x20,
            Modifiers {
                ctrl: true,
                ..shift
            }
        ));
        assert!(!is_fullwidth_toggle(0x41, shift));
    }

    #[test]
    fn a_chosen_key_needs_exactly_its_modifiers() {
        let chord = Chord {
            key: Key::Backspace,
            modifiers: ime_protocol::Modifiers::CTRL_SHIFT,
        };
        let both = Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        };
        assert!(is_chord(0x08, both, chord));
        assert!(!is_chord(0x2E, both, chord));
        for m in [
            Modifiers {
                ctrl: false,
                ..both
            },
            Modifiers {
                shift: false,
                ..both
            },
            Modifiers { alt: true, ..both },
        ] {
            assert!(!is_chord(0x08, m, chord), "{m:?}");
        }
    }

    const SHIFT: u16 = 0x10;
    const LSHIFT: u16 = 0xA0;
    const CTRL: u16 = 0x11;

    #[test]
    fn a_shift_pressed_and_released_alone_is_a_tap() {
        let mut tap = ShiftTap::default();
        tap.key_down(SHIFT, false);
        assert!(tap.key_up(SHIFT));
        // 按住不放時的自動重複也還是單按；放開只算一次。
        tap.key_down(LSHIFT, false);
        tap.key_down(LSHIFT, false);
        tap.key_down(LSHIFT, false);
        assert!(tap.key_up(LSHIFT));
        assert!(!tap.key_up(LSHIFT), "a second key-up for the same press");
    }

    #[test]
    fn shift_with_another_key_is_not_a_tap() {
        let mut tap = ShiftTap::default();
        tap.key_down(SHIFT, false);
        tap.key_down(0x41, false); // Shift+A
        assert!(!tap.key_up(SHIFT));

        tap.key_down(SHIFT, false);
        tap.key_down(0x25, false); // Shift+←
        tap.key_up(0x25);
        assert!(!tap.key_up(SHIFT));

        // Ctrl 先按住再按 Shift（切換鍵盤配置的快捷鍵）。
        tap.key_down(SHIFT, true);
        assert!(!tap.key_up(SHIFT));
        // Shift 先按住再按 Ctrl。
        tap.key_down(SHIFT, false);
        tap.key_down(CTRL, true);
        assert!(!tap.key_up(SHIFT));
    }

    #[test]
    fn releasing_other_keys_does_not_tap() {
        let mut tap = ShiftTap::default();
        assert!(!tap.key_up(0x41));
        assert!(!tap.key_up(SHIFT), "never pressed");
    }

    #[test]
    fn editing_keys_map_and_others_pass() {
        assert_eq!(plain(0x20), Some(Key::Space));
        assert_eq!(plain(0x0D), Some(Key::Enter));
        assert_eq!(plain(0x08), Some(Key::Backspace));
        assert_eq!(plain(0x1B), Some(Key::Esc));
        assert_eq!(plain(0x10), None, "Shift itself");
        assert_eq!(plain(0x70), Some(Key::F(1)));
        assert_eq!(plain(0x7B), Some(Key::F(12)));
        assert_eq!(plain(0x7C), None, "F13");
        assert_eq!(plain(0x60), None, "numpad 0");
    }
}
