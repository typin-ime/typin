//! 每個宿主都要通過的情境。預期文字依 `data/base.dict` 的首選，使用者詞庫是空的。

use crate::driver::Driver;

pub struct Scenario {
    /// 也用在截圖檔名。
    pub name: &'static str,
    pub run: fn(&Driver) -> Result<(), String>,
}

pub const SCENARIOS: &[Scenario] = &[
    Scenario {
        name: "整句送出",
        run: commits_a_sentence,
    },
    Scenario {
        name: "候選窗選字",
        run: picks_a_candidate,
    },
    Scenario {
        name: "Esc 不送出",
        run: esc_discards,
    },
];

fn commits_a_sentence(d: &Driver) -> Result<(), String> {
    d.keys("rup wu0 wu0 fu4cp3cl3")?;
    d.commit("今天天氣很好")
}

/// 開候選窗、選第二個候選。哪個字排第二看詞庫，所以從候選窗讀，不寫死。
fn picks_a_candidate(d: &Driver) -> Result<(), String> {
    d.keys("cl3")?;
    let first = d.composing()?;
    d.keys("{down}")?;
    d.selected(1)?;
    d.keys("{right}")?;
    let second = d.selected(2)?.text;
    if second == first {
        return Err(format!("第二個候選和首選一樣：{first:?}"));
    }
    d.keys("2")?;
    d.expect_no_candidates()?;
    d.commit(&second)
}

fn esc_discards(d: &Driver) -> Result<(), String> {
    d.keys("su3cl3")?;
    d.composing()?;
    d.keys("{esc}")?;
    d.expect_text("")
}
