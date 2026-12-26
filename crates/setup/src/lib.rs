//! 安裝檔共用的部分：產品的識別碼，以及 MSI 呼叫的動作。
//!
//! MSI 自己會的（複製檔案、捷徑、「已安裝的應用程式」）都交給它，註冊交給 `regsvr32`；
//! 這裡只放它做不到的。順序與條件寫在 `ime-tools` 的 `msi.rs`。

/// 所有版本共用，Windows 靠它認出舊版本並換掉。發布之後不能改。
pub const UPGRADE_CODE: &str = "{A3F0B6C5-2E0B-4C0C-9E57-6B1B7C0E6D14}";

/// 安裝檔的版本。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(windows)]
mod actions;
#[cfg(windows)]
mod processes;
#[cfg(windows)]
pub mod user;
