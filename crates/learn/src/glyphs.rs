//! 使用者的字形對照表（格式見 [`ime_core::GlyphTable`]）。

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ime_core::{GlyphPair, GlyphRule, GlyphTable};

use crate::text_file::TextFile;

const FILE_HEADER: &str = "\
# Typin 注音字形對照表（UTF-8 純文字，可直接編輯與備份）
# 一行一個：原本的字、空格、要用的字。後面可以加注音，只換這些讀音的。
# 例如（去掉最前面的 # 就會生效）：
# 線 綫
# 著 着 ㄓㄜ˙ ㄓㄠˊ ㄓㄨㄛˊ
";

/// 字形對照表放在使用者詞庫旁邊，跟著使用者選的資料夾走。
pub fn glyphs_path_beside(user_dict: &Path) -> PathBuf {
    user_dict.with_file_name("glyphs.txt")
}

/// 對應到磁碟文字檔的字形對照表；檔案不存在就是都不統一。
#[derive(Debug)]
pub struct GlyphFile(TextFile<GlyphTable>);

impl GlyphFile {
    pub fn open(path: impl Into<PathBuf>) -> Self {
        Self(TextFile::open(path.into(), FILE_HEADER, GlyphTable::parse))
    }

    pub fn path(&self) -> &Path {
        self.0.path()
    }

    /// 現在的內容；檔案改過就重新載入。暫時讀不到時沿用上次的。
    pub fn snapshot(&self) -> Arc<GlyphTable> {
        self.0.snapshot()
    }

    /// 直接讀一次檔案；讀不到或不是 UTF-8 時說明原因。
    pub fn load(&self) -> io::Result<GlyphTable> {
        self.0.load()
    }

    /// 還沒有檔案時建立一個只有說明的，讓使用者打開來編輯。
    pub fn create_if_missing(&self) -> io::Result<()> {
        self.0.create_if_missing()
    }

    /// `pair` 統一用 `glyph`；`None` 或不在這一組的字是不統一。其他行都不動。
    pub fn prefer(&self, pair: &GlyphPair, glyph: Option<char>) -> io::Result<()> {
        let rule = glyph.and_then(|glyph| pair.rule(glyph));
        let text = self.0.read()?;
        let old = |line: &str| GlyphRule::parse_line(line).is_some_and(|r| pair.covers(&r));
        if rule.is_none() && !text.lines().any(old) {
            return Ok(());
        }
        self.0.edit(&text, |lines| {
            let at = lines.iter().position(|line| old(line));
            lines.retain(|line| !old(line));
            if let Some(rule) = rule {
                lines.insert(at.unwrap_or(lines.len()), rule.to_line());
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::temp_dir;
    use std::fs;

    #[test]
    fn choosing_a_glyph_changes_only_its_own_lines() {
        let dir = temp_dir("glyphs");
        let path = dir.join("glyphs.txt");
        let file = GlyphFile::open(&path);
        let [tai, _, zhe, ..] = GlyphPair::ALL;
        // 本來就沒有統一：不必建立檔案。
        file.prefer(&tai, None).unwrap();
        assert!(!path.exists());

        fs::write(&path, "# 我的\r\n線 綫\r\n台 臺\r\n看不懂\r\n").unwrap();
        assert_eq!(file.snapshot().preferred(&tai), Some('臺'));
        file.prefer(&tai, Some('台')).unwrap();
        file.prefer(&zhe, Some('着')).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "# 我的\r\n線 綫\r\n臺 台\r\n看不懂\r\n著 着 ㄓㄜ˙ ㄓㄠ ㄓㄠˊ ㄓㄨㄛˊ\r\n"
        );
        assert_eq!(file.snapshot().preferred(&tai), Some('台'));
        file.prefer(&tai, None).unwrap();
        file.prefer(&zhe, None).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "# 我的\r\n線 綫\r\n看不懂\r\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_file_explains_itself_and_changes_nothing() {
        let dir = temp_dir("glyphs-new");
        let file = GlyphFile::open(dir.join("glyphs.txt"));
        file.create_if_missing().unwrap();
        assert!(file.load().unwrap().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
