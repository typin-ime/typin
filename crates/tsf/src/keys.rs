//! 把 Windows 虛擬鍵碼轉成協定的按鍵事件。
//!
//! 大千配列綁在實體鍵位上，所以這裡依美式鍵盤的鍵位取字元，不經過目前的鍵盤配置；
//! 修飾鍵狀態另外帶上，由引擎決定要不要組注音。

use ime_protocol::{Key, KeyEvent};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub caps_lock: bool,
}

/// 輸入法不處理的鍵（修飾鍵本身、功能鍵、數字鍵盤……）回傳 `None`，直接交還宿主。
pub fn key_event(vk: u16, m: Modifiers) -> Option<KeyEvent> {
    let key = match vk {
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
        _ => return None,
    };
    Some(KeyEvent {
        key,
        shift: m.shift,
        ctrl: m.ctrl,
        alt: m.alt,
        caps_lock: m.caps_lock,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(vk: u16) -> Option<Key> {
        key_event(vk, Modifiers::default()).map(|e| e.key)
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
        let e = key_event(0x41, m).unwrap();
        assert_eq!(e.key, Key::Char('a'));
        assert!(e.shift && e.caps_lock && !e.ctrl && !e.alt);
    }

    #[test]
    fn editing_keys_map_and_others_pass() {
        assert_eq!(plain(0x20), Some(Key::Space));
        assert_eq!(plain(0x0D), Some(Key::Enter));
        assert_eq!(plain(0x08), Some(Key::Backspace));
        assert_eq!(plain(0x1B), Some(Key::Esc));
        assert_eq!(plain(0x10), None, "Shift itself");
        assert_eq!(plain(0x70), None, "F1");
        assert_eq!(plain(0x60), None, "numpad 0");
    }
}
