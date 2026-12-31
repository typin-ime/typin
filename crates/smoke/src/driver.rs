//! 情境用的動作：打字、等文字出現、讀候選窗。所有等待都有上限，逾時就是失敗。

use std::time::{Duration, Instant};

use ime_options::Options;
use ime_options::look::Background;
use ime_tsf::candidate::CLASS;
use ime_tsf::look::Skin;
use ime_tsf::theme::Palette;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_A, VK_DELETE, VK_RIGHT};

use crate::host::{
    Host, Probe, Uia, find_window_of_class, is_foreground, is_uncovered, process_of,
};
use crate::input::{
    has_chinese, insert_text, press, press_ctrl, press_shift, press_win_slash, settle,
    steal_foreground, type_keys,
};
use crate::screenshot::has_content;

/// 等宿主反應的上限。
const TIMEOUT: Duration = Duration::from_secs(3);
/// 確認「沒有發生」時多等的時間。
const QUIET: Duration = Duration::from_millis(300);

/// 每 30 ms 檢查一次，直到成立或逾時；回傳有沒有成立。
pub fn wait_until(timeout: Duration, mut done: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    loop {
        if done() {
            return true;
        }
        if start.elapsed() > timeout {
            return false;
        }
        settle(Duration::from_millis(30));
    }
}

/// 按 Ctrl+A、Delete 清空有焦點的欄位；每個鍵之前都用 `is_ready` 確認。
pub fn delete_all(is_ready: impl Fn() -> bool) -> Result<(), String> {
    for act in [|| press_ctrl(VK_A), || press(VK_DELETE)] {
        if !is_ready() {
            return Err("清空欄位時失去前景或焦點".into());
        }
        act();
        settle(Duration::from_millis(50));
    }
    Ok(())
}

/// 候選窗裡選取中的候選：頁內第幾項、是什麼字。
#[derive(Debug, PartialEq, Eq)]
pub struct Selected {
    pub position: u32,
    pub text: String,
}

pub struct Driver<'a> {
    host: &'a dyn Host,
}

/// 候選窗的底色，RGB；跟著使用者選的外觀。用自己的圖片當背景時沒有固定的底色，是 `None`。
fn surface() -> Option<[u8; 3]> {
    let (look, system) = (Options::default().look(), Palette::system());
    if matches!(look.background, Background::Picture(_)) && !system.high_contrast {
        return None;
    }
    let c = Skin::new(&look, system, None).palette.surface;
    Some([c.r, c.g, c.b].map(|v| (v * 255.0).round() as u8))
}

impl<'a> Driver<'a> {
    pub fn new(host: &'a dyn Host) -> Self {
        Self { host }
    }

    /// 把宿主帶到前景，確認文字欄位讀得到而且是空的。
    pub fn focus(&self) -> Result<(), String> {
        let window = self.host.window();
        let ready = wait_until(Duration::from_secs(5), || {
            if !is_foreground(window) {
                steal_foreground(window);
                settle(Duration::from_millis(150));
            }
            self.host.is_ready()
        });
        if !ready {
            return Err("宿主拿不到前景".into());
        }
        self.expect_text("")?;
        // 有的宿主清空時才把游標放好（Excel 要進入儲存格編輯）。
        self.clear()
    }

    /// 打一個字再取消，確認輸入法在宿主裡真的接手了按鍵，後面的失敗才不會是還沒準備好。
    pub fn prepare(&self) -> Result<(), String> {
        self.keys("cl3")?;
        self.composing()
            .map_err(|e| format!("輸入法沒有接手按鍵：{e}"))?;
        self.reset()
    }

    /// 依序按鍵：一般字元照大千鍵位，`{enter}`、`{down}` 這類是功能鍵。
    pub fn keys(&self, script: &str) -> Result<(), String> {
        if type_keys(script, || self.host.is_ready()) {
            Ok(())
        } else {
            Err(format!("打 {script:?} 時測試視窗失去前景，停止按鍵"))
        }
    }

    /// 按重新轉換的快捷鍵。
    pub fn reconvert(&self) -> Result<(), String> {
        if !self.host.is_ready() {
            return Err("按 Win+/ 前測試視窗失去前景".into());
        }
        press_win_slash();
        settle(QUIET);
        Ok(())
    }

    /// 放進不是用我們的輸入法打的文字。
    pub fn paste(&self, text: &str) -> Result<(), String> {
        if !self.host.is_ready() {
            return Err("放文字前測試視窗失去前景".into());
        }
        insert_text(text);
        self.expect_text(text)
    }

    /// 選取這一行第 `at` 個字（從 0 開始）。
    pub fn select(&self, at: usize) -> Result<(), String> {
        self.keys(&format!("{{home}}{}", "{right}".repeat(at)))?;
        press_shift(VK_RIGHT);
        settle(QUIET);
        Ok(())
    }

    pub fn text(&self) -> Result<String, String> {
        self.host.text()
    }

    /// 等宿主裡出現中文，回傳全文。按鍵沒被輸入法接手時會是英數，等不到。讀不到組字區的宿主
    /// 只確認按鍵沒有漏進去，回傳空字串。
    pub fn composing(&self) -> Result<String, String> {
        self.composing_after("")
    }

    /// 同 [`Self::composing`]，但宿主裡已經有 `before` 了：只看、也只回傳它後面的文字。
    pub fn composing_after(&self, before: &str) -> Result<String, String> {
        if !self.host.traits().shows_composition {
            self.expect_text(before)
                .map_err(|e| format!("按鍵沒有被輸入法接手：{e}"))?;
            return Ok(String::new());
        }
        let mut last = Ok(String::new());
        let ok = wait_until(TIMEOUT, || {
            last = self
                .text()
                .map(|t| t.strip_prefix(before).unwrap_or_default().to_owned());
            last.as_ref().is_ok_and(|t| has_chinese(t))
        });
        let text = last?;
        if ok {
            Ok(text)
        } else {
            Err(format!("預期組字區有中文，實際是 {text:?}"))
        }
    }

    /// 組字區要是 `composition`，取代了選取的 `replaced`。讀不到組字區的宿主要等送出才會取代，
    /// 這時讀到的還是 `replaced`。
    pub fn expect_composition(&self, composition: &str, replaced: &str) -> Result<(), String> {
        self.expect_text(if self.host.traits().shows_composition {
            composition
        } else {
            replaced
        })
    }

    /// 宿主裡的全文要變成 `expected`，而且不再改變。
    pub fn expect_text(&self, expected: &str) -> Result<(), String> {
        let mut last = Ok(String::new());
        let matches = |last: &Result<String, String>| last.as_deref() == Ok(expected);
        if wait_until(TIMEOUT, || {
            last = self.text();
            matches(&last)
        }) {
            settle(QUIET);
            last = self.text();
        }
        if matches(&last) {
            return Ok(());
        }
        Err(format!("預期 {expected:?}，實際 {:?}", last?))
    }

    /// 按 Enter 送出，確認文字是 `expected`，而且真的不在組字了。
    pub fn commit(&self, expected: &str) -> Result<(), String> {
        self.keys("{enter}")?;
        self.expect_text(expected)?;
        match self.host.traits().probe {
            Probe::Esc => {
                self.keys("{esc}")?;
                self.expect_text(expected)
                    .map_err(|e| format!("按 Enter 之後仍在組字，Esc 把它清掉了：{e}"))
            }
            Probe::Down => {
                self.keys("{down}")?;
                settle(QUIET);
                if self.candidate_window().is_some() {
                    return Err("按 Enter 之後仍在組字，↓ 打開了候選窗".into());
                }
                self.expect_text(expected)
            }
            Probe::Nothing => Ok(()),
        }
    }

    pub fn focus_password(&self, on: bool) -> Result<(), String> {
        self.host.focus_password(on)?;
        settle(QUIET);
        Ok(())
    }

    pub fn clear(&self) -> Result<(), String> {
        self.host.clear()?;
        self.expect_text("")
    }

    fn candidate_window(&self) -> Option<HWND> {
        let pid = self.host.process();
        find_window_of_class(CLASS, |w| process_of(w) == pid)
    }

    /// 等候選窗選到頁內第 `position` 項，回傳它。
    pub fn selected(&self, position: u32) -> Result<Selected, String> {
        let uia = Uia::new()?;
        let mut last = Err("候選窗沒有出現".to_string());
        wait_until(TIMEOUT, || {
            if let Some(w) = self.candidate_window() {
                last = if !is_uncovered(w) {
                    Err("候選窗被別的視窗蓋住了".into())
                } else if surface().is_some_and(|s| !has_content(w, s)) {
                    Err("候選窗是空的：看得到框，裡面沒有畫出候選字".into())
                } else {
                    uia.name(w)
                        .and_then(|n| parse_selected(&n).ok_or(format!("看不懂候選窗的名稱 {n:?}")))
                };
            }
            last.as_ref().is_ok_and(|s| s.position == position)
        });
        match last? {
            s if s.position == position => Ok(s),
            s => Err(format!("預期選到第 {position} 項，實際是 {s:?}")),
        }
    }

    pub fn expect_no_candidates(&self) -> Result<(), String> {
        if wait_until(TIMEOUT, || self.candidate_window().is_none()) {
            Ok(())
        } else {
            Err("候選窗還開著".into())
        }
    }

    /// 回到空白文件：關候選窗、清組字區、清空文字。
    pub fn reset(&self) -> Result<(), String> {
        self.keys(if self.host.traits().probe == Probe::Esc {
            "{esc}{esc}"
        } else {
            "{selectall}{back}"
        })?;
        self.clear()
    }
}

/// 拆解候選窗給螢幕報讀器的名稱（`ime_tsf::a11y::candidate_announcement`）。
fn parse_selected(name: &str) -> Option<Selected> {
    let rest = &name[name.find("第 ")? + "第 ".len()..];
    let (position, rest) = rest.split_once(" 項，")?;
    let text = rest.split_once("，第 ").map_or(rest, |(text, _)| text);
    Some(Selected {
        position: position.parse().ok()?,
        text: text.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use ime_protocol::{Candidate, CandidateLayout, CandidateList};
    use ime_tsf::a11y::candidate_announcement;

    use super::*;

    /// 薄殼改了報讀的格式時，這裡要跟著改。
    fn announced(count: usize, selected: u32) -> Option<Selected> {
        let items = (0..count)
            .map(|i| Candidate {
                text: format!("詞{i}"),
                hint: String::new(),
                start: 0,
                syllables: 1,
                demoted: false,
            })
            .collect();
        let name = candidate_announcement(&CandidateList {
            items,
            selected,
            page_size: 10,
            layout: CandidateLayout::Words,
            lookup: None,
        });
        parse_selected(&name.unwrap())
    }

    #[test]
    fn reads_the_selected_candidate_from_the_announcement() {
        let expected = |position, text: &str| {
            Some(Selected {
                position,
                text: text.into(),
            })
        };
        assert_eq!(announced(3, 1), expected(2, "詞1"), "只有一頁");
        assert_eq!(announced(12, 10), expected(1, "詞10"), "第二頁");
        assert_eq!(parse_selected("候選窗"), None);
    }
}
