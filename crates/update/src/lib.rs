//! 更新程序與發布工具共用的部分：資料清單、簽章，以及上次檢查的結果。
//!
//! 一次發布是一份 [`Manifest`] 和它列出的檔案。清單用專案自己的私鑰簽章，裡面寫著每個檔案的
//! SHA-256，所以驗過清單，就等於驗過所有檔案。這裡不連網，下載在 `ime-updater`（ADR 0007）。

#[cfg(windows)]
pub mod crypto;
mod manifest;
mod status;

#[cfg(windows)]
pub use manifest::Rejected;
pub use manifest::{Entry, MANIFEST, MAX_FILE, MAX_MANIFEST, Manifest, PackFile};
pub use status::{Outcome, Status};

/// 能替官方資料簽章的公鑰，十六進位。私鑰由維護者保管，不在 repo 裡（`docs/releasing-data.md`）。
///
/// 換金鑰時，先發布同時列出新舊兩把的程式，再改用新的簽。一把都沒有時，任何更新都會被拒絕。
pub const RELEASE_KEYS: &[&str] = &[
    "7ad43f74296cf62b4bfde9389a7d36d00525d22a1749717bbc0a2a600419c9124e5ba3c619c4219db9ac69b6aab3ca8c2070187eb28dccef683953a3f35ff299",
];

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let text = text.as_bytes();
    if text.len() != N * 2 {
        return None;
    }
    let digit = |b: u8| Some((b as char).to_digit(16)? as u8);
    let mut out = [0; N];
    for (byte, pair) in out.iter_mut().zip(text.chunks_exact(2)) {
        *byte = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    Some(out)
}
