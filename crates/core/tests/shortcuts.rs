//! 自訂快捷鍵（Seam A）：改過的鍵有作用，原本的不再有。

use std::sync::Arc;

use ime_core::{
    BaseDict, CandidateLayout, Chord, Composer, DictBuilder, Effect, Key, KeyEvent, MemoryUserDict,
    Modifiers, Notice, Shortcuts, SymbolTable, Variant,
};

const CTRL_SHIFT: Modifiers = Modifiers {
    shift: true,
    ctrl: true,
    alt: false,
};
const ALT: Modifiers = Modifiers {
    shift: false,
    ctrl: false,
    alt: true,
};
const NONE: Modifiers = Modifiers {
    shift: false,
    ctrl: false,
    alt: false,
};
const CHANGED: Shortcuts = Shortcuts {
    reject: Chord {
        key: Key::Char('d'),
        modifiers: CTRL_SHIFT,
    },
    add_phrase: ALT,
    symbols: Chord {
        key: Key::F(8),
        modifiers: NONE,
    },
};

fn dict_bytes() -> Vec<u8> {
    let mut b = DictBuilder::new();
    for (text, zhuyin, score) in [
        ("好", "ㄏㄠˇ", -2.4),
        ("郝", "ㄏㄠˇ", -5.0),
        ("你", "ㄋㄧˇ", -2.5),
    ] {
        b.add_phrase(text, &[zhuyin.parse().unwrap()], score, Variant::Primary);
    }
    b.build()
}

fn composer(bytes: &[u8]) -> Composer<BaseDict<'_>> {
    let symbols = SymbolTable::parse("箭頭\t→\t→ ←\n").unwrap();
    Composer::with_symbols(BaseDict::from_bytes(bytes).unwrap(), Arc::new(symbols))
        .with_user_dict(Arc::new(MemoryUserDict::new()))
}

fn event(key: Key, modifiers: Modifiers) -> KeyEvent {
    KeyEvent {
        shift: modifiers.shift,
        ctrl: modifiers.ctrl,
        alt: modifiers.alt,
        shortcuts: CHANGED,
        ..KeyEvent::plain(key)
    }
}

/// 先問再送，兩邊要一致。
fn press(c: &mut Composer<BaseDict<'_>>, key: Key, modifiers: Modifiers) -> Vec<Effect> {
    let event = event(key, modifiers);
    let accepted = c.accepts(event);
    let effects = c.key(event);
    assert_eq!(accepted, effects != [Effect::PassThrough], "{event:?}");
    effects
}

fn type_keys(c: &mut Composer<BaseDict<'_>>, keys: &str) {
    for k in keys.chars() {
        press(c, Key::Char(k), NONE);
    }
}

fn layout(effects: &[Effect]) -> Option<&CandidateLayout> {
    effects.iter().find_map(|e| match e {
        Effect::Candidates(list) => Some(&list.layout),
        _ => None,
    })
}

fn notice(effects: &[Effect]) -> Option<&Notice> {
    effects.iter().find_map(|e| match e {
        Effect::Notice(n) => Some(n),
        _ => None,
    })
}

#[test]
fn the_symbol_table_opens_with_the_chosen_key_only() {
    let bytes = dict_bytes();
    let mut c = composer(&bytes);
    // 空著時原本的鍵交還宿主，組字中不做事。
    assert_eq!(press(&mut c, Key::Char('`'), NONE), [Effect::PassThrough]);
    type_keys(&mut c, "cl3");
    assert_eq!(layout(&press(&mut c, Key::Char('`'), NONE)), None);
    let effects = press(&mut c, Key::F(8), NONE);
    assert_eq!(layout(&effects), Some(&CandidateLayout::SymbolCategories));

    // 空組字區也能打開；英文模式不行。
    let mut c = composer(&bytes);
    assert!(layout(&press(&mut c, Key::F(8), NONE)).is_some());
    let mut c = composer(&bytes);
    let english = KeyEvent {
        english: true,
        ..event(Key::F(8), NONE)
    };
    assert!(!c.accepts(english));
    assert_eq!(c.key(english), [Effect::PassThrough]);
}

#[test]
fn other_function_keys_still_go_to_the_host() {
    let bytes = dict_bytes();
    let mut c = composer(&bytes);
    type_keys(&mut c, "cl3");
    assert_eq!(press(&mut c, Key::F(5), NONE), [Effect::PassThrough]);
    press(&mut c, Key::Down, NONE);
    assert_eq!(press(&mut c, Key::F(5), NONE), [Effect::PassThrough]);
}

#[test]
fn a_candidate_is_rejected_with_the_chosen_key_only() {
    let bytes = dict_bytes();
    let mut c = composer(&bytes);
    type_keys(&mut c, "cl3");
    // 候選窗沒開時不是我們的鍵。
    assert_eq!(
        press(&mut c, Key::Char('d'), CTRL_SHIFT),
        [Effect::PassThrough]
    );
    press(&mut c, Key::Down, NONE);
    let effects = press(&mut c, Key::Char('d'), CTRL_SHIFT);
    assert!(matches!(
        notice(&effects),
        Some(Notice::Rejected(w) | Notice::RejectedHere(w)) if w == "好"
    ));

    let mut c = composer(&bytes);
    type_keys(&mut c, "cl3");
    press(&mut c, Key::Down, NONE);
    let shift = Modifiers {
        shift: true,
        ..NONE
    };
    assert_eq!(notice(&press(&mut c, Key::Delete, shift)), None);
}

#[test]
fn words_are_added_with_the_chosen_modifiers_only() {
    let bytes = dict_bytes();
    let user = Arc::new(MemoryUserDict::new());
    let mut c = composer(&bytes).with_user_dict(user.clone());
    type_keys(&mut c, "su3cl3");
    let ctrl = Modifiers { ctrl: true, ..NONE };
    assert_eq!(press(&mut c, Key::Char('2'), ctrl), [Effect::PassThrough]);
    let words = || {
        use ime_core::UserDict;
        user.snapshot()
            .phrases(&["ㄋㄧˇ".parse().unwrap(), "ㄏㄠˇ".parse().unwrap()])
            .len()
    };
    assert_eq!(words(), 0);
    press(&mut c, Key::Char('2'), ALT);
    assert_eq!(words(), 1);
}

#[test]
fn shortcuts_on_a_selected_composition() {
    let bytes = dict_bytes();
    let ctrl = Modifiers { ctrl: true, ..NONE };
    // 符號表取代選取的字，和打別的字一樣。
    let mut c = composer(&bytes);
    type_keys(&mut c, "su3cl3");
    press(&mut c, Key::Char('a'), ctrl);
    let effects = press(&mut c, Key::F(8), NONE);
    assert!(layout(&effects).is_some());
    assert!(c.is_empty());
    // 新增自訂詞不會把字刪掉。
    let mut c = composer(&bytes);
    type_keys(&mut c, "su3cl3");
    press(&mut c, Key::Char('a'), ctrl);
    press(&mut c, Key::Char('2'), ALT);
    assert!(!c.is_empty());
}
