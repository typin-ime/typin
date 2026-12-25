//! Chrome、Edge、Firefox：開一個本機的測試網頁，裡面有文字欄位與密碼欄位，內容寫在視窗標題上。
//! 用自己的暫存設定檔，使用者正開著瀏覽器也能測。

use std::process::Command;
use std::time::Duration;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_F2;

use crate::app::{App, TempDir, installed, marker};
use crate::driver::{delete_all, wait_until};
use crate::host::{Host, Traits, is_foreground, title};
use crate::input::press;

const FIREFOX_PREFS: &str = r#"
user_pref("browser.aboutwelcome.enabled", false);
user_pref("browser.preonboarding.enabled", false);
user_pref("termsofuse.bypassNotification", true);
user_pref("browser.shell.checkDefaultBrowser", false);
user_pref("browser.startup.homepage_override.mstone", "ignore");
user_pref("datareporting.policy.dataSubmissionEnabled", false);
user_pref("toolkit.telemetry.reportingpolicy.firstRun", false);
"#;

pub fn check_chrome() -> Result<(), String> {
    installed("chrome.exe").map(drop)
}
pub fn open_chrome() -> Result<Box<dyn Host>, String> {
    open("chrome.exe")
}
pub fn check_edge() -> Result<(), String> {
    installed("msedge.exe").map(drop)
}
pub fn open_edge() -> Result<Box<dyn Host>, String> {
    open("msedge.exe")
}
pub fn check_firefox() -> Result<(), String> {
    installed("firefox.exe").map(drop)
}
pub fn open_firefox() -> Result<Box<dyn Host>, String> {
    open("firefox.exe")
}

fn open(exe: &str) -> Result<Box<dyn Host>, String> {
    let dir = TempDir::new(exe)?;
    let page = include_str!("browser.html").replace("MARKER", &marker());
    let page = dir.write("page.html", &page)?;
    let url = format!("file:///{}", page.display().to_string().replace('\\', "/"));
    let profile = dir.path().join("profile");
    let mut command = Command::new(installed(exe)?);
    if exe == "firefox.exe" {
        dir.write("profile/user.js", FIREFOX_PREFS)?;
        command
            .args(["-no-remote", "-profile"])
            .arg(profile)
            .arg(url);
    } else {
        if exe == "msedge.exe" {
            // 一般的新設定檔會自動登入使用者的 Windows 帳號、開始同步，還會跳出說明擋住網頁。
            command.arg("--inprivate");
        }
        command
            .arg(format!("--user-data-dir={}", profile.display()))
            .args(["--no-first-run", "--no-default-browser-check"])
            // 沒有網址列與分頁，按鍵只能進到網頁。
            .arg(format!("--app={url}"));
    }
    Ok(Box::new(Browser(App::start(command, dir)?)))
}

struct Browser(App);

/// 測試網頁寫在標題上的狀態。
#[derive(Debug, PartialEq, Eq)]
struct State {
    /// 有焦點的欄位。
    field: String,
    text: String,
}

/// 標題是 `標記|欄位|內容|`，後面可能接瀏覽器的名稱。
fn parse(title: &str, marker: &str) -> Option<State> {
    let mut parts = title
        .strip_prefix(marker)?
        .strip_prefix('|')?
        .splitn(3, '|');
    let state = State {
        field: parts.next()?.to_owned(),
        text: percent_decode(parts.next()?)?,
    };
    // 有結尾的 `|` 才是完整的。
    parts.next().map(|_| state)
}

fn percent_decode(text: &str) -> Option<String> {
    let mut parts = text.split('%');
    let mut bytes = parts.next()?.as_bytes().to_vec();
    for part in parts {
        bytes.push(u8::from_str_radix(part.get(..2)?, 16).ok()?);
        bytes.extend_from_slice(&part.as_bytes()[2..]);
    }
    String::from_utf8(bytes).ok()
}

impl Browser {
    fn state(&self) -> Option<State> {
        parse(&title(self.0.window), &marker())
    }
}

impl Host for Browser {
    fn window(&self) -> HWND {
        self.0.window
    }

    fn traits(&self) -> Traits {
        Traits {
            password: true,
            ..Traits::default()
        }
    }

    fn is_ready(&self) -> bool {
        is_foreground(self.0.window) && self.state().is_some_and(|s| !s.field.is_empty())
    }

    fn text(&self) -> Result<String, String> {
        self.state()
            .map(|s| s.text)
            .ok_or_else(|| format!("看不懂網頁的標題 {:?}", title(self.0.window)))
    }

    fn clear(&self) -> Result<(), String> {
        delete_all(|| self.is_ready())
    }

    fn focus_password(&self, on: bool) -> Result<(), String> {
        let wanted = if on { "password" } else { "text" };
        let there = || self.state().is_some_and(|s| s.field == wanted);
        if !there() {
            if !self.is_ready() {
                return Err("瀏覽器失去前景".into());
            }
            press(VK_F2);
        }
        if wait_until(Duration::from_secs(2), there) {
            Ok(())
        } else {
            Err(format!("焦點移不到 {wanted} 欄位"))
        }
    }

    fn close(self: Box<Self>) -> Result<(), String> {
        self.0.close()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_field_and_its_text_from_the_title() {
        let state = |field: &str, text: &str| {
            Some(State {
                field: field.into(),
                text: text.into(),
            })
        };
        assert_eq!(
            parse("m|text|%E4%BD%A0%20a|", "m"),
            state("text", "你 a"),
            "Chrome"
        );
        assert_eq!(
            parse("m|password|su3| — Mozilla Firefox", "m"),
            state("password", "su3")
        );
        assert_eq!(parse("m|||", "m"), state("", ""), "網頁沒有焦點");
        assert_eq!(parse("m|text|%E4%BD", "m"), None, "標題被截斷");
        assert_eq!(parse("m", "m"), None, "網頁還沒開始寫");
    }
}
