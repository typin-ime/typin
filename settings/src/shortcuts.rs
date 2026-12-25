//! 自訂快捷鍵（mockup `set-3j`）：把畫面錄到的鍵存起來，不能用時說明原因。
//!
//! 哪些鍵可以用由 [`ime_options::shortcuts`] 決定，這裡只負責說人話。

use ime_core::keyboard::daqian_symbol;
use ime_options::shortcuts::{Function, Pressed, Refusal, UserShortcuts};
use serde::{Deserialize, Serialize};

/// 畫面上的四列。
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub enum Row {
    Reconvert,
    Reject,
    AddPhrase,
    Symbols,
}

impl From<Row> for Function {
    fn from(row: Row) -> Self {
        match row {
            Row::Reconvert => Self::Reconvert,
            Row::Reject => Self::Reject,
            Row::AddPhrase => Self::AddPhrase,
            Row::Symbols => Self::Symbols,
        }
    }
}

/// 一個功能現在的快捷鍵。
#[derive(Serialize, Debug, PartialEq)]
pub struct Shown {
    /// 登錄值的寫法，例如 `ctrl+shift+backspace`。
    value: String,
    /// 鍵帽上的字。
    keys: Vec<String>,
    /// 和預設不同，可以還原。
    changed: bool,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AllShown {
    reconvert: Shown,
    reject: Shown,
    add_phrase: Shown,
    symbols: Shown,
}

pub fn show(shortcuts: &UserShortcuts) -> AllShown {
    let one = |f| {
        let value = shortcuts.text(f);
        Shown {
            keys: caps(&value),
            changed: value != UserShortcuts::default().text(f),
            value,
        }
    };
    AllShown {
        reconvert: one(Function::Reconvert),
        reject: one(Function::Reject),
        add_phrase: one(Function::AddPhrase),
        symbols: one(Function::Symbols),
    }
}

/// 把 `function` 換成 `key`，`None` 是還原預設；不能用時回傳要告訴使用者的話。
pub fn change(
    current: UserShortcuts,
    function: Function,
    key: Option<&str>,
) -> Result<UserShortcuts, String> {
    let default = UserShortcuts::default().text(function);
    let key = key.unwrap_or(&default);
    let changed = current.check(function, key);
    changed.map_err(|why| explain(&current, function, key, why))
}

/// 新增自訂詞的按法，例如「Ctrl＋2 到 9」。
pub fn add_phrase_keys(shortcuts: &UserShortcuts) -> String {
    format!("{}＋2 到 9", label(&shortcuts.text(Function::AddPhrase)))
}

fn title(function: Function) -> &'static str {
    match function {
        Function::Reconvert => "重新轉換",
        Function::Reject => "別再這樣選",
        Function::AddPhrase => "新增自訂詞",
        Function::Symbols => "符號表與表情",
    }
}

fn explain(current: &UserShortcuts, function: Function, key: &str, why: Refusal) -> String {
    let pressed = label(key);
    match why {
        Refusal::Unsupported => "輸入法不認得這個鍵，換一個鍵".into(),
        Refusal::TypingKey(c) => {
            let shift = key.parse().is_ok_and(|p: Pressed| p.chord.modifiers.shift);
            match daqian_symbol(c) {
                Some(symbol) if !shift && "ˊˇˋ˙".contains(&symbol) => {
                    format!("「{symbol}」（{pressed}）是聲調鍵，改了就打不出這個聲調，換一個鍵")
                }
                Some(symbol) if !shift => {
                    format!("「{symbol}」（{pressed}）是注音鍵，改了就打不出這個音，換一個鍵")
                }
                _ => format!("{pressed} 打字時會用到，換一個鍵"),
            }
        }
        Refusal::EditingKey => format!("{pressed} 組字和選字時會用到，換一個鍵"),
        Refusal::NeedsModifier => format!("{pressed} 要和 Ctrl、Alt 或 Shift 一起按"),
        Refusal::NeedsTwoModifiers => {
            format!("{pressed} 打字時常用，要和 Ctrl、Alt、Shift 其中兩個一起按")
        }
        Refusal::AppShortcut => {
            format!("{pressed} 可能是其他程式的快捷鍵，再多按一個 Ctrl、Alt 或 Shift")
        }
        Refusal::WindowsShortcut => format!("{pressed} 是 Windows 的快捷鍵，換一個鍵"),
        Refusal::TakenBy(other) => {
            // 選的是修飾鍵時，撞到的是對方的整個按鍵。
            let taken = match function {
                Function::AddPhrase => label(&current.text(other)),
                _ => pressed,
            };
            format!("{taken} 已經用在「{}」", title(other))
        }
    }
}

fn label(key: &str) -> String {
    caps(key).join("＋")
}

/// 登錄值拆成一個個鍵帽。
fn caps(key: &str) -> Vec<String> {
    key.split('+')
        .map(|name| {
            match name {
                "win" => "Win",
                "ctrl" => "Ctrl",
                "alt" => "Alt",
                "shift" => "Shift",
                "backspace" => "Backspace",
                "delete" => "Delete",
                "enter" => "Enter",
                "esc" => "Esc",
                "tab" => "Tab",
                "space" => "空白鍵",
                "left" => "←",
                "right" => "→",
                "up" => "↑",
                "down" => "↓",
                "home" => "Home",
                "end" => "End",
                "pageup" => "PageUp",
                "pagedown" => "PageDown",
                other => return other.to_uppercase(),
            }
            .to_owned()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(function: Function, key: &str) -> String {
        change(UserShortcuts::default(), function, Some(key)).unwrap_err()
    }

    #[test]
    fn refusals_say_which_key_and_why() {
        for (function, key, says) in [
            (
                Function::Symbols,
                "1",
                "「ㄅ」（1）是注音鍵，改了就打不出這個音，換一個鍵",
            ),
            (
                Function::Symbols,
                "3",
                "「ˇ」（3）是聲調鍵，改了就打不出這個聲調，換一個鍵",
            ),
            (Function::Symbols, "[", "[ 打字時會用到，換一個鍵"),
            (
                Function::Symbols,
                "shift+a",
                "Shift＋A 打字時會用到，換一個鍵",
            ),
            (Function::Reject, "win+/", "Win＋/ 已經用在「重新轉換」"),
            (
                Function::Reconvert,
                "left",
                "← 組字和選字時會用到，換一個鍵",
            ),
            (
                Function::Reconvert,
                "ctrl+r",
                "Ctrl＋R 可能是其他程式的快捷鍵，再多按一個 Ctrl、Alt 或 Shift",
            ),
        ] {
            assert_eq!(refused(function, key), says);
        }
        let s = change(
            UserShortcuts::default(),
            Function::Symbols,
            Some("ctrl+shift+3"),
        )
        .unwrap();
        assert_eq!(
            change(s, Function::AddPhrase, Some("ctrl+shift")).unwrap_err(),
            "Ctrl＋Shift＋3 已經用在「符號表與表情」"
        );
    }

    #[test]
    fn a_changed_key_is_shown_and_can_be_restored() {
        let default = UserShortcuts::default();
        let s = change(default, Function::Reconvert, Some("ctrl+alt+r")).unwrap();
        let shown = show(&s).reconvert;
        assert_eq!(shown.keys, ["Ctrl", "Alt", "R"]);
        assert!(shown.changed && !show(&s).symbols.changed);
        assert_eq!(change(s, Function::Reconvert, None), Ok(default));
        let s = change(default, Function::AddPhrase, Some("alt")).unwrap();
        assert_eq!(add_phrase_keys(&s), "Alt＋2 到 9");
    }
}
