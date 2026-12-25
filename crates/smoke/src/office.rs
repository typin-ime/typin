//! Word、PowerPoint、Excel。文件由 `office.ps1` 透過 COM 開、讀、清空、不存檔關閉；按鍵仍然是
//! 真的按鍵。Excel 編輯儲存格時不接受 COM 呼叫，文字改從 UI Automation 讀。

use std::io::{BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Threading::CREATE_NO_WINDOW;
use windows::Win32::UI::Accessibility::UIA_AutomationIdPropertyId;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_F2};

use crate::app::{TempDir, installed, is_running};
use crate::driver::wait_until;
use crate::host::{Host, Probe, Traits, Uia, is_foreground};
use crate::input::{press, settle, steal_foreground};

#[derive(Clone, Copy, PartialEq, Eq)]
enum App {
    Word,
    PowerPoint,
    Excel,
}

impl App {
    fn exe(self) -> &'static str {
        match self {
            Self::Word => "winword.exe",
            Self::PowerPoint => "powerpnt.exe",
            Self::Excel => "excel.exe",
        }
    }

    /// COM 的 ProgID 前半。
    fn name(self) -> &'static str {
        match self {
            Self::Word => "Word",
            Self::PowerPoint => "PowerPoint",
            Self::Excel => "Excel",
        }
    }

    fn check(self) -> Result<(), String> {
        installed(self.exe())?;
        // COM 會接上已經開著的程式，裡面可能有使用者的文件。
        if is_running(self.exe())? {
            return Err(format!("{0} 正開著，請先關掉所有 {0} 視窗。", self.name()));
        }
        Ok(())
    }

    fn open(self) -> Result<Box<dyn Host>, String> {
        let helper = Helper::start(self)?;
        let window = helper
            .answer(Duration::from_secs(60))?
            .parse::<isize>()
            .map_err(|e| format!("{} 沒有視窗：{e}", self.name()))?;
        Ok(Box::new(Office {
            app: self,
            window: HWND(window as *mut _),
            helper,
            uia: Uia::new()?,
        }))
    }
}

pub fn check_word() -> Result<(), String> {
    App::Word.check()
}
pub fn open_word() -> Result<Box<dyn Host>, String> {
    App::Word.open()
}
pub fn check_powerpoint() -> Result<(), String> {
    App::PowerPoint.check()
}
pub fn open_powerpoint() -> Result<Box<dyn Host>, String> {
    App::PowerPoint.open()
}
pub fn check_excel() -> Result<(), String> {
    App::Excel.check()
}
pub fn open_excel() -> Result<Box<dyn Host>, String> {
    App::Excel.open()
}

/// 執行 `office.ps1` 的 PowerShell。它的輸入一關（包括我們當掉時），Office 就跟著關。
struct Helper {
    child: Child,
    input: Option<ChildStdin>,
    answers: Receiver<String>,
    _dir: TempDir,
}

impl Helper {
    fn start(app: App) -> Result<Self, String> {
        let dir = TempDir::new(app.name())?;
        let script = dir.write("office.ps1", include_str!("office.ps1"))?;
        let mut child = Command::new("powershell")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(script)
            .arg(app.name())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()
            .map_err(|e| format!("開不了 PowerShell：{e}"))?;
        let input = child.stdin.take();
        let output = child.stdout.take().ok_or("PowerShell 沒有輸出")?;
        // 另一條執行緒讀，Office 跳出對話框而卡住時才等得到逾時。
        let (sender, answers) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            input,
            answers,
            _dir: dir,
        })
    }

    fn answer(&self, timeout: Duration) -> Result<String, String> {
        let line = self
            .answers
            .recv_timeout(timeout)
            .map_err(|_| "Office 沒有回應（可能跳出了對話框）")?;
        let (status, text) = line.split_once(' ').ok_or("看不懂 office.ps1 的回答")?;
        let text = decode_base64(text).ok_or("看不懂 office.ps1 的回答")?;
        if status == "ok" { Ok(text) } else { Err(text) }
    }

    fn ask(&self, command: &str) -> Result<String, String> {
        let mut input = self.input.as_ref().ok_or("Office 已經關了")?;
        writeln!(input, "{command}").map_err(|e| format!("Office 已經關了：{e}"))?;
        self.answer(Duration::from_secs(10))
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        // 輸入關了，腳本會自己關掉 Office 再結束；卡住才強制結束。
        self.input = None;
        if !wait_until(Duration::from_secs(10), || {
            matches!(self.child.try_wait(), Ok(Some(_)))
        }) {
            let _ = self.child.kill();
        }
    }
}

struct Office {
    app: App,
    window: HWND,
    helper: Helper,
    uia: Uia,
}

impl Host for Office {
    fn window(&self) -> HWND {
        self.window
    }

    fn traits(&self) -> Traits {
        Traits {
            // PowerPoint 會離開文字方塊，Excel 會放棄整格的修改。
            probe: if self.app == App::Word {
                Probe::Esc
            } else {
                Probe::Down
            },
            // 自己處理 IMM32，輸入法看不到儲存格裡的前後文。
            reconverts: self.app != App::Excel,
            ..Traits::default()
        }
    }

    /// 這個程式是我們開的，裡面只有我們的文件。
    fn is_ready(&self) -> bool {
        is_foreground(self.window)
    }

    fn text(&self) -> Result<String, String> {
        if self.app == App::Excel {
            // 還沒開始編輯時沒有這個元素，這時 COM 才有回應。
            if let Some(text) =
                self.uia
                    .text_of(self.window, UIA_AutomationIdPropertyId, "CellEdit")
            {
                return Ok(text);
            }
        }
        self.helper.ask("text")
    }

    fn clear(&self) -> Result<(), String> {
        if self.app == App::Excel {
            self.leave_cell()?;
        }
        self.helper.ask("clear")?;
        if self.app == App::Excel {
            self.press_safely(VK_F2)?;
        }
        Ok(())
    }

    fn close(self: Box<Self>) -> Result<(), String> {
        if self.app == App::Excel {
            self.leave_cell()?;
        }
        self.helper.ask("close")?;
        let exe = self.app.exe();
        drop(self);
        if wait_until(Duration::from_secs(15), || is_running(exe) == Ok(false)) {
            Ok(())
        } else {
            Err("Office 程式沒有結束".into())
        }
    }
}

impl Office {
    fn press_safely(
        &self,
        key: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY,
    ) -> Result<(), String> {
        if !self.is_ready() {
            return Err(format!("{} 失去前景", self.app.name()));
        }
        press(key);
        settle(Duration::from_millis(150));
        Ok(())
    }

    /// 結束儲存格編輯，COM 才會有回應。
    fn leave_cell(&self) -> Result<(), String> {
        // 關閉時也要離開儲存格，這時可能已經失去前景。
        if !self.is_ready() {
            steal_foreground(self.window);
            settle(Duration::from_millis(300));
        }
        for _ in 0..3 {
            self.press_safely(VK_ESCAPE)?;
        }
        Ok(())
    }
}

fn decode_base64(text: &str) -> Option<String> {
    let mut bytes = Vec::new();
    let (mut bits, mut count) = (0u32, 0);
    for c in text.trim().trim_end_matches('=').bytes() {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = bits << 6 | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            bytes.push((bits >> count) as u8);
        }
    }
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::decode_base64;

    #[test]
    fn decodes_answers_from_the_script() {
        assert_eq!(decode_base64("").as_deref(), Some(""));
        assert_eq!(decode_base64("5L2g5aW9").as_deref(), Some("你好"));
        assert_eq!(decode_base64("MTIzNA==").as_deref(), Some("1234"));
        assert_eq!(decode_base64("不是"), None);
    }
}
