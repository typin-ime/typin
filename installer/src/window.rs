//! 兩個視窗共用的部分：開關與大小，以及傳給畫面的資料。

use std::io;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde::Serialize;
use tauri::{Context, LogicalSize, Manager, WebviewWindow, Wry};

/// 進度，以 DOM 事件交給畫面。`item` 是正在做什麼，沒變時省略。
#[derive(Serialize)]
pub struct Progress<'a> {
    pub value: f64,
    pub item: Option<&'a str>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind", content = "message")]
pub enum Outcome {
    Done,
    /// 程式檔的部分成功了，但使用者的檔案沒有全部處理好。
    DoneExcept(String),
    Cancelled,
    Failed(String),
}

pub fn context() -> Context<Wry> {
    tauri::generate_context!()
}

pub fn builder() -> tauri::Builder<Wry> {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .on_page_load(|webview, payload| {
            // 畫好才顯示，深色模式開啟時不會先閃一片白。
            if payload.event() == tauri::webview::PageLoadEvent::Finished {
                let _ = webview.window().show();
            }
        })
}

/// WebView2 放暫存檔的地方；預設在 `%LOCALAPPDATA%`，會一直留在那裡。開視窗之前呼叫。
pub fn keep_webview_in(folder: &Path) {
    // SAFETY: 這時還只有主執行緒，沒有別人在讀環境變數。
    unsafe { std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", folder) };
}

/// WebView2 的程序比視窗晚一點結束，檔案還開著時刪不掉，所以多試幾次。
pub fn remove_folder(folder: &Path) {
    for _ in 0..30 {
        if std::fs::remove_dir_all(folder).is_ok() || !folder.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// 和從「開始」重新啟動一樣：有程式還沒存檔時，Windows 會先問，不會直接關掉。
pub fn restart_computer() -> io::Result<()> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let windows = std::env::var_os("SystemRoot").ok_or(io::ErrorKind::NotFound)?;
    // 等待時間是 0 才不會強制關閉程式；大於 0 就會。
    let status = Command::new(PathBuf::from(windows).join(r"System32\shutdown.exe"))
        .args(["/r", "/t", "0"])
        .creation_flags(CREATE_NO_WINDOW)
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("shutdown.exe：{status}")))
    }
}

/// 在網頁上觸發事件 `name`。
pub fn send(window: &WebviewWindow, name: &str, detail: &impl Serialize) {
    if let Ok(detail) = serde_json::to_string(detail) {
        let _ = window.eval(format!(
            "dispatchEvent(new CustomEvent('{name}', {{ detail: {detail} }}))"
        ));
    }
}

#[tauri::command]
pub(crate) fn minimize(window: WebviewWindow) {
    let _ = window.minimize();
}

/// 和按 Alt+F4 一樣；正在安裝或移除時不會直接關掉。
#[tauri::command]
pub(crate) fn close(window: WebviewWindow) {
    let _ = window.close();
}

/// 文字放大時視窗跟著放大，最多到螢幕放得下；放不下的部分在視窗裡捲動。
#[tauri::command]
pub(crate) fn fit(window: WebviewWindow, scale: f64) -> tauri::Result<()> {
    let Some(monitor) = window.current_monitor()? else {
        return Ok(());
    };
    let room = monitor
        .work_area()
        .size
        .to_logical::<f64>(monitor.scale_factor());
    let scale = scale.clamp(1.0, 3.0);
    window.set_size(LogicalSize::new(
        (780.0 * scale).min(room.width),
        (500.0 * scale).min(room.height),
    ))?;
    window.center()
}
