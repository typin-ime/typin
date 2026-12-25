//! 快捷鍵（mockup `set-3j`）：每個功能列出幾個可以選的鍵。
//!
//! 有哪些選擇、哪些鍵可以用，由 [`ime_options::shortcuts`] 決定。

use ime_options::shortcuts::{Function, Refusal, UserShortcuts};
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

/// 一個可以選的鍵。
#[derive(Serialize, Debug, PartialEq)]
pub struct Choice {
    /// 登錄值的寫法，例如 `ctrl+shift+backspace`。
    value: String,
    /// 畫面上每個鍵的名稱。
    keys: Vec<String>,
}

/// 一個功能現在的快捷鍵與其他選擇。
#[derive(Serialize, Debug, PartialEq)]
pub struct Shown {
    value: String,
    keys: Vec<String>,
    choices: Vec<Choice>,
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
    let one = |f: Function| {
        let value = shortcuts.text(f);
        let mut choices = f
            .choices()
            .iter()
            .map(|&key| key.to_owned())
            .collect::<Vec<_>>();
        // 直接改登錄檔、或以前設定的鍵：照樣列出來，才不會顯示成別的鍵。
        if !choices.contains(&value) {
            choices.push(value.clone());
        }
        let choices = choices.into_iter().map(|value| Choice {
            keys: caps(&value),
            value,
        });
        Shown {
            keys: caps(&value),
            choices: choices.collect(),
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

/// 把 `function` 換成 `key`；不能用時回傳要告訴使用者的話。
pub fn change(
    current: UserShortcuts,
    function: Function,
    key: &str,
) -> Result<UserShortcuts, String> {
    current.check(function, key).map_err(|why| match why {
        // 列出的選擇互相不會撞到；撞到的是列表以外的鍵。
        Refusal::TakenBy(other) => {
            let taken = label(&current.text(other));
            format!("{taken} 已經用在「{}」", title(other))
        }
        _ => format!("{} 不能當成快捷鍵", label(key)),
    })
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

    #[test]
    fn the_current_key_is_always_among_the_choices() {
        let s = change(UserShortcuts::default(), Function::Symbols, "f8").unwrap();
        let shown = show(&s).symbols;
        assert_eq!((shown.keys.concat(), shown.choices.len()), ("F8".into(), 5));

        let s = change(s, Function::Symbols, "ctrl+shift+3").unwrap();
        let shown = show(&s).symbols;
        assert_eq!(shown.choices.len(), 6);
        assert_eq!(shown.choices[5].keys, ["Ctrl", "Shift", "3"]);
        // 只有列表以外的鍵會撞到。
        assert_eq!(
            change(s, Function::AddPhrase, "ctrl+shift").unwrap_err(),
            "Ctrl＋Shift＋3 已經用在「符號表與表情」"
        );
        let s = change(UserShortcuts::default(), Function::AddPhrase, "alt").unwrap();
        assert_eq!(add_phrase_keys(&s), "Alt＋2 到 9");
    }
}
