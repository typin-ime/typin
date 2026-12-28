//! 每個宿主都要通過的情境。預期文字依 `data/base.dict` 的首選，使用者詞庫是空的。

use crate::driver::Driver;
use crate::host::Traits;

pub struct Scenario {
    /// 也用在截圖檔名。
    pub name: &'static str,
    /// 這種宿主要不要測。
    pub applies: fn(Traits) -> bool,
    pub run: fn(&Driver) -> Result<(), String>,
}

pub const SCENARIOS: &[Scenario] = &[
    Scenario {
        name: "整句送出",
        applies: |_| true,
        run: commits_a_sentence,
    },
    Scenario {
        name: "候選窗選字",
        applies: |_| true,
        run: picks_a_candidate,
    },
    Scenario {
        name: "Esc 不送出",
        applies: |_| true,
        run: esc_discards,
    },
    Scenario {
        name: "空白與全選",
        applies: |_| true,
        run: spaces_and_select_all,
    },
    Scenario {
        name: "重新轉換",
        applies: |host| host.reconverts,
        run: reconverts_the_last_sent_text,
    },
    Scenario {
        name: "重新轉換選取的文字",
        applies: |host| host.reconverts,
        run: reconverts_text_from_elsewhere,
    },
    Scenario {
        name: "密碼欄位不組字",
        applies: |host| host.password,
        run: passwords_are_typed_as_is,
    },
];

fn commits_a_sentence(d: &Driver) -> Result<(), String> {
    d.keys("rup wu0 wu0 fu4cp3cl3")?;
    d.commit("今天天氣很好")
}

/// 開候選窗、選第二個候選。哪個字排第二看詞庫，所以從候選窗讀，不寫死。
fn picks_a_candidate(d: &Driver) -> Result<(), String> {
    d.keys("cl3")?;
    d.composing()?;
    d.keys("{down}")?;
    let first = d.selected(1)?.text;
    d.keys("{right}")?;
    let second = d.selected(2)?.text;
    if second == first {
        return Err(format!("第二個候選和首選一樣：{first:?}"));
    }
    d.keys("2")?;
    d.expect_no_candidates()?;
    d.commit(&second)
}

/// 送出後按 Win+/：一個詞直接打開候選窗，改選後送出；一整句放回來、按 Esc 則原封不動。
fn reconverts_the_last_sent_text(d: &Driver) -> Result<(), String> {
    d.keys("rup wu0 wu0 fu4cp3cl3")?;
    let sentence = "今天天氣很好";
    d.commit(sentence)?;
    d.reconvert()?;
    d.expect_text(sentence)?;
    // 真的在組字才打得開候選窗。
    d.keys("{down}")?;
    d.selected(1)?;
    d.keys("{esc}{esc}")?;
    d.expect_no_candidates()?;
    d.expect_text(sentence)?;

    d.keys("cl3")?;
    let first = d.composing_after(sentence)?;
    d.commit(&format!("{sentence}{first}"))?;
    d.reconvert()?;
    let original = d.selected(1)?.text;
    if original != first {
        return Err(format!(
            "第一個候選應該是原本的 {first:?}，實際是 {original:?}"
        ));
    }
    d.keys("{right}")?;
    let second = d.selected(2)?.text;
    d.keys("2")?;
    d.commit(&format!("{sentence}{second}"))
}

/// 不是自己打的文字：選一個字按 Win+/，改選後只有那個字變；按 Esc 原封不動。
fn reconverts_text_from_elsewhere(d: &Driver) -> Result<(), String> {
    d.paste("我去銀行開戶")?;
    d.select(3)?;
    d.reconvert()?;
    let original = d.selected(1)?.text;
    if original != "行" {
        return Err(format!("第一個候選應該是選取的「行」，實際是 {original:?}"));
    }
    d.keys("{right}")?;
    let second = d.selected(2)?.text;
    // 讀音要照上下文是ㄏㄤˊ，不是單獨一個字時最常見的ㄒㄧㄥˊ。
    if ["形", "型", "刑"].contains(&second.as_str()) {
        return Err(format!("把「行」讀成ㄒㄧㄥˊ了：{second:?}"));
    }
    d.keys("2")?;
    let changed = format!("我去銀{second}開戶");
    d.commit(&changed)?;

    d.select(4)?;
    d.reconvert()?;
    d.selected(1)?;
    d.keys("{esc}{esc}")?;
    d.expect_no_candidates()?;
    d.expect_text(&changed)
}

/// 密碼欄位拿到的是按鍵原本的字元；回到一般欄位又能打中文。
fn passwords_are_typed_as_is(d: &Driver) -> Result<(), String> {
    d.focus_password(true)?;
    d.keys("su3cl3")?;
    let typed = d.expect_text("su3cl3");
    // 沒通過也要離開，下一個情境才不會打進密碼欄位。
    let cleared = d.clear();
    d.focus_password(false)?;
    typed.and(cleared)?;
    d.keys("su3cl3")?;
    d.commit("你好")
}

fn esc_discards(d: &Driver) -> Result<(), String> {
    d.keys("su3cl3")?;
    d.composing()?;
    d.keys("{esc}")?;
    d.expect_text("")
}

/// 組字中的空白鍵插入空格；Ctrl+A 送出後由宿主全選，打字取代、Backspace 全部刪掉。
fn spaces_and_select_all(d: &Driver) -> Result<(), String> {
    d.keys("su3cl3 su3cl3")?;
    d.expect_composition("你好 你好", "")?;
    d.keys("{selectall}cl3")?;
    d.expect_composition("好", "你好 你好")?;
    d.commit("好")?;
    d.keys("su3cl3{selectall}{back}")?;
    d.expect_text("")
}
