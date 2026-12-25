//! VS Code：用暫存的設定檔開一個檔案，開著自動存檔，所以文字（含組字區）直接從檔案讀。

use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use windows::Win32::Foundation::HWND;

use crate::app::{App, TempDir, installed, marker};
use crate::driver::delete_all;
use crate::host::{Host, is_foreground, title};
use crate::input::settle;

/// 標題寫出開著的檔案與有焦點的檢視；焦點在編輯器時後者是 `Text Editor`（新的設定檔
/// 一定是英文介面）。
const SETTINGS: &str = r#"{
  "window.title": "${activeEditorShort}|${focusedView}|",
  "files.autoSave": "afterDelay",
  "files.autoSaveDelay": 50,
  "files.hotExit": "off",
  "security.workspace.trust.enabled": false,
  "workbench.startupEditor": "none",
  "editor.quickSuggestions": { "other": "off", "comments": "off", "strings": "off" },
  "chat.disableAIFeatures": true,
  "extensions.ignoreRecommendations": true,
  "telemetry.telemetryLevel": "off",
  "update.mode": "none"
}"#;

pub fn check() -> Result<(), String> {
    installed("Code.exe").map(drop)
}

pub fn open() -> Result<Box<dyn Host>, String> {
    let dir = TempDir::new("vscode")?;
    dir.write("data/User/settings.json", SETTINGS)?;
    let file = dir.write(&format!("{}.txt", marker()), "")?;
    let mut command = Command::new(installed("Code.exe")?);
    command
        .arg("--user-data-dir")
        .arg(dir.path().join("data"))
        .arg("--extensions-dir")
        .arg(dir.path().join("extensions"))
        .args([
            "--new-window",
            "--skip-welcome",
            "--skip-release-notes",
            "--disable-workspace-trust",
        ])
        .arg(&file)
        // 從 VS Code 或 Electron 程式的終端機執行時會繼承到，它會讓 Code.exe 不開視窗。
        .env_remove("ELECTRON_RUN_AS_NODE");
    Ok(Box::new(VsCode {
        app: App::start(command, dir)?,
        file,
    }))
}

struct VsCode {
    app: App,
    file: PathBuf,
}

impl Host for VsCode {
    fn window(&self) -> HWND {
        self.app.window
    }

    fn is_ready(&self) -> bool {
        is_foreground(self.app.window)
            && title(self.app.window).starts_with(&format!("{}.txt|Text Editor|", marker()))
    }

    fn text(&self) -> Result<String, String> {
        std::fs::read_to_string(&self.file).map_err(|e| format!("{}: {e}", self.file.display()))
    }

    fn clear(&self) -> Result<(), String> {
        delete_all(|| self.is_ready())
    }

    fn close(self: Box<Self>) -> Result<(), String> {
        // 等自動存檔，關的時候才不會問要不要存。
        settle(Duration::from_millis(300));
        self.app.close()
    }
}
