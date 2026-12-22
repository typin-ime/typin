//! 使用者選項。M1 沒有設定介面，以 `HKCU\Software\Typin` 的登錄值設定。

use windows_registry::CURRENT_USER;

/// 半形標點：DWORD 值 `HalfWidthPunctuation` 非零就開啟；沒有設定或讀不到時是全形。
pub fn halfwidth_punctuation() -> bool {
    CURRENT_USER
        .open(r"Software\Typin")
        .and_then(|k| k.get_u32("HalfWidthPunctuation"))
        .is_ok_and(|v| v != 0)
}
