//! 包在安裝檔裡的 MSI 與官方主題詞庫。要用時解到暫存資料夾，視窗關閉時刪掉。

use std::io;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

include!(concat!(env!("OUT_DIR"), "/payload.rs"));

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub struct Payload {
    dir: PathBuf,
}

impl Payload {
    /// 開發用的執行檔裡沒有，回傳 `None`。
    pub fn embedded() -> Option<Self> {
        MSI.and(PACKS)?;
        let name = format!("typin-setup-{}", std::process::id());
        Some(Self {
            dir: std::env::temp_dir().join(name),
        })
    }

    /// 詢問系統管理員權限時，Windows 會顯示這個檔名。
    pub fn msi(&self) -> PathBuf {
        self.files().join("Typin.msi")
    }

    /// 一包一個資料夾。
    pub fn packs(&self) -> PathBuf {
        self.files().join("packs")
    }

    fn files(&self) -> PathBuf {
        self.dir.join("files")
    }

    /// 視窗的 WebView2 放暫存檔的地方；預設在 `%LOCALAPPDATA%`，會一直留在那裡。
    pub fn webview(&self) -> PathBuf {
        self.dir.join("webview")
    }

    pub fn unpack(&self) -> io::Result<()> {
        // 上次沒清掉、程序編號又剛好一樣時，留著的可能是別的版本。
        let _ = std::fs::remove_dir_all(self.files());
        let packs = self.packs();
        std::fs::create_dir_all(&packs)?;
        std::fs::write(self.msi(), MSI.unwrap_or_default())?;
        let cab = self.files().join("packs.cab");
        std::fs::write(&cab, PACKS.unwrap_or_default())?;
        expand(&cab, &packs)?;
        std::fs::remove_file(cab)
    }

    /// WebView2 的程序比視窗晚一點結束，檔案還開著時刪不掉，所以多試幾次。
    pub fn remove(&self) {
        for _ in 0..30 {
            if std::fs::remove_dir_all(&self.dir).is_ok() || !self.dir.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// 用 Windows 內建的 `expand` 解開；資料夾的結構會保留。
fn expand(cab: &Path, to: &Path) -> io::Result<()> {
    let system = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let output = Command::new(Path::new(&system).join(r"System32\expand.exe"))
        .arg(cab)
        .arg("-F:*")
        .arg(to)
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;
    if output.status.success() {
        return Ok(());
    }
    Err(io::Error::other("expand failed"))
}
