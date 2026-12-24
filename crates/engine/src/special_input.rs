//! 特殊輸入：所有連線共用的表情資料與快速片語，以及使用者有沒有打開它們。

use std::path::Path;
use std::sync::Arc;

use ime_core::{EmojiTable, QuickPhrases};
use ime_learn::QuickPhraseFile;

/// 使用者打開了哪些。
#[derive(Debug, Clone, Copy, Default)]
pub struct Switches {
    pub emoji: bool,
    pub quick_phrases: bool,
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

    /// 現在要用的表情與快速片語；關閉的是空的。
    pub fn current(&self) -> (Arc<EmojiTable>, Arc<QuickPhrases>) {
        let on = (self.switches)();
        let emoji = on.emoji.then(|| Arc::clone(&self.emoji));
        let phrases = on.quick_phrases.then(|| self.quick_phrases.snapshot());
        (emoji.unwrap_or_default(), phrases.unwrap_or_default())
    }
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
