//! 停掉引擎。測試宿主範例與宿主冒煙測試（`ime-smoke`，Seam C）共用。

use std::path::Path;
use std::process::Command;

/// 停掉從 `exe` 啟動的引擎，回傳有沒有停掉任何一個。只比對這個路徑：其他 worktree 的測試引擎
/// 同名，不能一起關掉。
pub fn stop_running(exe: &Path) -> bool {
    Command::new("powershell")
        .args([
            "-NoProfile",
            "-Command",
            "$p = @(Get-Process ime-engine -ErrorAction SilentlyContinue | \
             Where-Object Path -eq $env:IME_ENGINE_TO_STOP); \
             if (-not $p) { exit 1 }; $p | Stop-Process -Force -ErrorAction Stop",
        ])
        .env("IME_ENGINE_TO_STOP", exe)
        .output()
        .is_ok_and(|o| o.status.success())
}
