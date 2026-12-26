//! 「更新」頁。這個程式不連網：開關、檢查與下載都交給更新程序 `ime-updater`（ADR 0007）。

use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};

use ime_update::Status;
use serde::Serialize;
use tauri::{State, WebviewWindow};

use crate::App;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Updates {
    on: bool,
    /// 上次檢查；沒檢查過是 `None`。
    last: Option<Last>,
}

#[derive(Serialize)]
pub struct Last {
    /// Unix 毫秒，和 JavaScript 的 `Date` 相同。
    checked: u64,
    outcome: &'static str,
}

fn current(app: &App) -> Updates {
    let status = app.files.updates_dir().and_then(Status::read);
    Updates {
        on: app.options.auto_update(),
        last: status.map(|status| Last {
            checked: status.checked * 1000,
            outcome: status.outcome.id(),
        }),
    }
}

#[tauri::command(async)]
pub fn updates(app: State<App>) -> Updates {
    current(&app)
}

#[tauri::command(async)]
pub fn set_auto_update(app: State<App>, on: bool) -> Result<Updates, String> {
    let output = command(&app, if on { "on" } else { "off" })
        .output()
        .map_err(|e| missing(&e))?;
    if output.status.success() {
        return Ok(current(&app));
    }
    let why = String::from_utf8_lossy(&output.stderr);
    Err(format!("改不了自動更新：{}", why.trim()))
}

/// 檢查並安裝一次更新，做完才回傳。下載時用 `updating` 事件告訴畫面進度，0 到 1。
#[tauri::command(async)]
pub fn check_updates(app: State<App>, window: WebviewWindow) -> Result<Updates, String> {
    let mut updater = command(&app, "check")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| missing(&e))?;
    let stdout = updater.stdout.take().expect("stdout is piped");
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        if let Ok(progress) = line.parse::<f64>() {
            let _ = window.eval(format!(
                "dispatchEvent(new CustomEvent('updating',{{detail:{progress}}}))"
            ));
        }
    }
    // 結果寫在狀態檔，失敗的原因也在裡面。
    updater.wait().map_err(|e| e.to_string())?;
    Ok(current(&app))
}

/// 更新程序要讀寫的位置和這個程式一樣，所以參數照傳。
fn command(app: &App, what: &str) -> Command {
    let mut command = Command::new(&app.updater);
    command
        .arg(what)
        .args(&app.shared_args)
        .stdin(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
    command
}

fn missing(e: &std::io::Error) -> String {
    format!("找不到更新程序，請重新安裝 Typin（{e}）")
}
