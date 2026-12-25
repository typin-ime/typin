//! 特殊輸入：所有連線共用的表情資料與快速片語、今天的日期，以及使用者有沒有打開它們。

use std::path::Path;
use std::sync::Arc;

use ime_core::{Composer, Date, Dictionary, EmojiTable};
use ime_learn::QuickPhraseFile;

/// 使用者打開了哪些。
#[derive(Debug, Clone, Copy, Default)]
pub struct Switches {
    pub emoji: bool,
    pub quick_phrases: bool,
    pub numerals: bool,
    /// 今天的日期；「日期與民國年」關著時是 `None`。
    pub today: Option<Date>,
}

pub struct SpecialInput {
    emoji: Arc<EmojiTable>,
    quick_phrases: QuickPhraseFile,
    switches: Box<dyn Fn() -> Switches + Send + Sync>,
}

impl SpecialInput {
    /// `switches` 在每次打開候選窗時讀一次，所以改了設定不必通知引擎。
    pub fn new(
        emoji: EmojiTable,
        quick_phrases: QuickPhraseFile,
        switches: impl Fn() -> Switches + Send + Sync + 'static,
    ) -> Self {
        Self {
            emoji: Arc::new(emoji),
            quick_phrases,
            switches: Box::new(switches),
        }
    }

    /// 替 `composer` 換上現在要用的；關閉的換成空的。
    pub fn apply<D: Dictionary>(&self, composer: &mut Composer<D>) {
        let on = (self.switches)();
        let emoji = on.emoji.then(|| Arc::clone(&self.emoji));
        let phrases = on.quick_phrases.then(|| self.quick_phrases.snapshot());
        composer.set_emoji(emoji.unwrap_or_default());
        composer.set_quick_phrases(phrases.unwrap_or_default());
        composer.set_numerals(on.numerals);
        composer.set_today(on.today);
    }
}

/// 這台電腦的時區現在是哪一天。
#[cfg(windows)]
pub fn today() -> Option<Date> {
    let mut now = windows_sys::Win32::Foundation::SYSTEMTIME::default();
    // SAFETY: `now` 是有效的輸出位置；這個函式不會失敗。
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut now) };
    let (month, day) = (now.wMonth.try_into().ok()?, now.wDay.try_into().ok()?);
    Date::new(now.wYear, month, day)
}

/// 載入詞庫旁的 `emoji.txt` 與 `emoji-picks.txt`；沒有或壞掉時就沒有表情，不影響打字。
#[cfg_attr(not(windows), allow(dead_code))]
pub fn load_emoji(dict: &Path) -> EmojiTable {
    let read = |name| std::fs::read_to_string(dict.with_file_name(name)).unwrap_or_default();
    EmojiTable::parse(&read("emoji.txt"), &read("emoji-picks.txt")).unwrap_or_else(|e| {
        eprintln!("ime-engine: emoji: {e}");
        EmojiTable::default()
    })
}
