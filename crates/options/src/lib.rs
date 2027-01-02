//! 使用者選項，存在 `HKCU\Software\Typin`。設定介面寫、TSF 薄殼與引擎讀，都經過這裡，
//! 所以登錄值的名稱與格式只寫在這個檔案。
//!
//! 薄殼在宿主回到前景時重讀，所以改了之後切回正在打字的程式就生效。
#![cfg(windows)]

pub mod installing;
pub mod look;
pub mod shortcuts;
pub mod taskbar_icon;

use std::path::{Path, PathBuf};

use windows_registry::CURRENT_USER;

use look::Look;
use shortcuts::{Function, UserShortcuts};
use taskbar_icon::{Icon, Icons};

/// 選項所在的登錄機碼（在 `HKEY_CURRENT_USER` 底下）。
pub const KEY: &str = r"Software\Typin";

const CANDIDATE_LAYOUT: &str = "CandidateLayout";
const CANDIDATE_LOOK: &str = "CandidateLook";
const OWN_LOOK: &str = "CandidateLookOwn";
const PICTURE: &str = "CandidatePicture";
const HALFWIDTH_PUNCTUATION: &str = "HalfWidthPunctuation";
const CTRL_PUNCTUATION: &str = "CtrlPunctuation";
const TONE_GUESSING: &str = "ToneGuessing";
const USER_FOLDER: &str = "UserFolder";
const NEIGHBOURING_KEYS: &str = "NeighbouringKeys";
const FUZZY_SOUNDS: &str = "FuzzySounds";
const FUZZY_PAIRS: &str = "FuzzyPairs";
const MIXED_ENGLISH: &str = "MixedEnglish";
const READING_LOOKUP: &str = "ReadingLookup";
const EMOJI: &str = "Emoji";
const QUICK_PHRASES: &str = "QuickPhrases";
const NUMERALS: &str = "Numerals";
const DATES: &str = "Dates";
const AUTO_UPDATE: &str = "AutoUpdate";
const CHINESE_ICON: &str = "ChineseIcon";
const ENGLISH_ICON: &str = "EnglishIcon";
const TASKBAR_ICON: &str = "TaskbarIcon";
const ICON_PICTURES: &str = "IconPictures";

/// 每個可以自訂的快捷鍵存在哪個字串值。
fn shortcut_value(function: Function) -> &'static str {
    match function {
        Function::Reconvert => "ReconvertKey",
        Function::Reject => "RejectKey",
        Function::AddPhrase => "AddPhraseKey",
        Function::Symbols => "SymbolsKey",
    }
}

/// 候選窗的排列方向。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CandidateOrientation {
    #[default]
    Horizontal,
    Vertical,
}

/// 一個登錄機碼裡的選項。讀不到、沒有設定或值不認得時都是預設值。
#[derive(Debug, Clone)]
pub struct Options {
    key: String,
}

impl Default for Options {
    fn default() -> Self {
        Self::at(KEY)
    }
}

impl Options {
    /// 使用別的機碼（測試與預覽用），不碰使用者真正的設定。
    pub fn at(key: impl Into<String>) -> Self {
        Self { key: key.into() }
    }

    /// 字串值 `CandidateLayout`：`vertical` 是直式，其他都是橫式。
    pub fn candidate_layout(&self) -> CandidateOrientation {
        let vertical = CURRENT_USER
            .open(&self.key)
            .and_then(|k| k.get_string(CANDIDATE_LAYOUT))
            .is_ok_and(|v| v.eq_ignore_ascii_case("vertical"));
        if vertical {
            CandidateOrientation::Vertical
        } else {
            CandidateOrientation::Horizontal
        }
    }

    pub fn set_candidate_layout(&self, layout: CandidateOrientation) -> std::io::Result<()> {
        let value = match layout {
            CandidateOrientation::Horizontal => "horizontal",
            CandidateOrientation::Vertical => "vertical",
        };
        let key = CURRENT_USER.create(&self.key)?;
        Ok(key.set_string(CANDIDATE_LAYOUT, value)?)
    }

    /// 字串值 `CandidateLook`：候選窗的外觀，寫法見 [`Look`]。
    pub fn look(&self) -> Look {
        self.read_look(CANDIDATE_LOOK).unwrap_or_default()
    }

    pub fn set_look(&self, look: &Look) -> std::io::Result<()> {
        self.write_text(CANDIDATE_LOOK, &look.to_string())
    }

    /// 字串值 `CandidateLookOwn`：設定介面裡「自己搭的」那一格；還沒搭過是 `None`。
    pub fn own_look(&self) -> Option<Look> {
        self.read_look(OWN_LOOK)
    }

    pub fn set_own_look(&self, look: Option<&Look>) -> std::io::Result<()> {
        self.write_text(OWN_LOOK, &look.map_or(String::new(), Look::to_string))
    }

    /// 字串值 `CandidatePicture`：最後匯入的背景圖片，沒有在用也留著，之後可以再選。
    pub fn picture(&self) -> Option<PathBuf> {
        let key = CURRENT_USER.open(&self.key).ok()?;
        let path = PathBuf::from(key.get_string(PICTURE).ok()?);
        path.is_absolute().then_some(path)
    }

    pub fn set_picture(&self, path: Option<&Path>) -> std::io::Result<()> {
        let path = path.map_or(String::new(), |p| p.display().to_string());
        self.write_text(PICTURE, &path)
    }

    fn read_look(&self, name: &str) -> Option<Look> {
        let key = CURRENT_USER.open(&self.key).ok()?;
        let text = key.get_string(name).ok()?;
        (!text.is_empty()).then(|| Look::parse(&text))
    }

    fn write_text(&self, name: &str, text: &str) -> std::io::Result<()> {
        let key = CURRENT_USER.create(&self.key)?;
        Ok(key.set_string(name, text)?)
    }

    /// DWORD 值 `HalfWidthPunctuation`：非零時中文模式的部分標點改出半形。
    pub fn halfwidth_punctuation(&self) -> bool {
        CURRENT_USER
            .open(&self.key)
            .and_then(|k| k.get_u32(HALFWIDTH_PUNCTUATION))
            .is_ok_and(|v| v != 0)
    }

    pub fn set_halfwidth_punctuation(&self, on: bool) -> std::io::Result<()> {
        let key = CURRENT_USER.create(&self.key)?;
        Ok(key.set_u32(HALFWIDTH_PUNCTUATION, on.into())?)
    }

    /// DWORD 值 `CtrlPunctuation`（Ctrl 標點）：非零是開啟，預設關閉。
    pub fn ctrl_punctuation(&self) -> bool {
        CURRENT_USER
            .open(&self.key)
            .and_then(|k| k.get_u32(CTRL_PUNCTUATION))
            .is_ok_and(|v| v != 0)
    }

    pub fn set_ctrl_punctuation(&self, on: bool) -> std::io::Result<()> {
        let key = CURRENT_USER.create(&self.key)?;
        Ok(key.set_u32(CTRL_PUNCTUATION, on.into())?)
    }

    /// DWORD 值 `ToneGuessing`（自動補聲調）：非零是開啟，預設關閉。
    pub fn tone_guessing(&self) -> bool {
        CURRENT_USER
            .open(&self.key)
            .and_then(|k| k.get_u32(TONE_GUESSING))
            .is_ok_and(|v| v != 0)
    }

    pub fn set_tone_guessing(&self, on: bool) -> std::io::Result<()> {
        let key = CURRENT_USER.create(&self.key)?;
        Ok(key.set_u32(TONE_GUESSING, on.into())?)
    }

    /// 刪掉整個機碼；之後讀到的都是預設值。
    pub fn remove(&self) -> std::io::Result<()> {
        if !is_ours(&self.key) {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        match CURRENT_USER
            .remove_tree(&self.key)
            .map_err(std::io::Error::from)
        {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// 字串值 `UserFolder`：使用者層（自訂詞、學習紀錄、快速片語與字形偏好）放在哪個資料夾，例如同步資料夾。
    /// 必須是完整路徑；`None` 是預設位置。引擎啟動時讀取。
    pub fn user_folder(&self) -> Option<PathBuf> {
        let folder = CURRENT_USER
            .open(&self.key)
            .and_then(|k| k.get_string(USER_FOLDER))
            .ok()?;
        Some(PathBuf::from(folder)).filter(|f| f.is_absolute())
    }

    pub fn set_user_folder(&self, folder: Option<&Path>) -> std::io::Result<()> {
        let key = CURRENT_USER.create(&self.key)?;
        let folder = folder.map_or(String::new(), |f| f.display().to_string());
        Ok(key.set_string(USER_FOLDER, folder)?)
    }

    /// DWORD 值 `NeighbouringKeys`（鄰鍵容錯）：預設開啟，零才是關閉。
    pub fn neighbouring_keys(&self) -> bool {
        !CURRENT_USER
            .open(&self.key)
            .and_then(|k| k.get_u32(NEIGHBOURING_KEYS))
            .is_ok_and(|v| v == 0)
    }

    pub fn set_neighbouring_keys(&self, on: bool) -> std::io::Result<()> {
        let key = CURRENT_USER.create(&self.key)?;
        Ok(key.set_u32(NEIGHBOURING_KEYS, on.into())?)
    }

    /// DWORD 值 `FuzzySounds`（模糊音）：非零是開啟，預設關閉。
    pub fn fuzzy_sounds(&self) -> bool {
        CURRENT_USER
            .open(&self.key)
            .and_then(|k| k.get_u32(FUZZY_SOUNDS))
            .is_ok_and(|v| v != 0)
    }

    pub fn set_fuzzy_sounds(&self, on: bool) -> std::io::Result<()> {
        let key = CURRENT_USER.create(&self.key)?;
        Ok(key.set_u32(FUZZY_SOUNDS, on.into())?)
    }

    /// DWORD 值 `FuzzyPairs`：模糊音打開時用哪幾組，一組一個位元，順序見引擎的 `FuzzySounds::PAIRS`。
    /// 預設每一組都用。關掉模糊音時照樣記著。
    pub fn fuzzy_pairs(&self) -> u8 {
        CURRENT_USER
            .open(&self.key)
            .and_then(|k| k.get_u32(FUZZY_PAIRS))
            .map_or(u8::MAX, |v| v as u8)
    }

    pub fn set_fuzzy_pairs(&self, pairs: u8) -> std::io::Result<()> {
        let key = CURRENT_USER.create(&self.key)?;
        Ok(key.set_u32(FUZZY_PAIRS, pairs.into())?)
    }

    /// DWORD 值 `MixedEnglish`（中英混打）：非零是開啟，預設關閉。
    pub fn mixed_english(&self) -> bool {
        CURRENT_USER
            .open(&self.key)
            .and_then(|k| k.get_u32(MIXED_ENGLISH))
            .is_ok_and(|v| v != 0)
    }

    pub fn set_mixed_english(&self, on: bool) -> std::io::Result<()> {
        let key = CURRENT_USER.create(&self.key)?;
        Ok(key.set_u32(MIXED_ENGLISH, on.into())?)
    }

    /// 字串值 `ReconvertKey`、`RejectKey`、`AddPhraseKey`、`SymbolsKey`：四個可以自訂的快捷鍵，
    /// 寫法見 [`shortcuts::Pressed`]。不能用的值當作沒設定。
    pub fn shortcuts(&self) -> UserShortcuts {
        let Ok(key) = CURRENT_USER.open(&self.key) else {
            return UserShortcuts::default();
        };
        UserShortcuts::read(|f| key.get_string(shortcut_value(f)).ok())
    }

    /// 存下 `shortcuts` 裡 `function` 的快捷鍵。
    pub fn set_shortcut(
        &self,
        shortcuts: &UserShortcuts,
        function: Function,
    ) -> std::io::Result<()> {
        let key = CURRENT_USER.create(&self.key)?;
        Ok(key.set_string(shortcut_value(function), shortcuts.text(function))?)
    }

    /// DWORD 值 `ReadingLookup`（讀音查詢）：非零才是開啟，預設關閉（D29）。
    pub fn reading_lookup(&self) -> bool {
        CURRENT_USER
            .open(&self.key)
            .and_then(|k| k.get_u32(READING_LOOKUP))
            .is_ok_and(|v| v != 0)
    }

    pub fn set_reading_lookup(&self, on: bool) -> std::io::Result<()> {
        let key = CURRENT_USER.create(&self.key)?;
        Ok(key.set_u32(READING_LOOKUP, on.into())?)
    }

    /// DWORD 值 `Emoji`（表情符號與顏文字）：預設開啟，零才是關閉。
    pub fn emoji(&self) -> bool {
        !CURRENT_USER
            .open(&self.key)
            .and_then(|k| k.get_u32(EMOJI))
            .is_ok_and(|v| v == 0)
    }

    pub fn set_emoji(&self, on: bool) -> std::io::Result<()> {
        let key = CURRENT_USER.create(&self.key)?;
        Ok(key.set_u32(EMOJI, on.into())?)
    }

    /// DWORD 值 `QuickPhrases`（快速片語）：預設開啟，零才是關閉。
    pub fn quick_phrases(&self) -> bool {
        !CURRENT_USER
            .open(&self.key)
            .and_then(|k| k.get_u32(QUICK_PHRASES))
            .is_ok_and(|v| v == 0)
    }

    pub fn set_quick_phrases(&self, on: bool) -> std::io::Result<()> {
        let key = CURRENT_USER.create(&self.key)?;
        Ok(key.set_u32(QUICK_PHRASES, on.into())?)
    }

    /// DWORD 值 `Numerals`（數字轉國字大寫）：預設開啟，零才是關閉。
    pub fn numerals(&self) -> bool {
        !CURRENT_USER
            .open(&self.key)
            .and_then(|k| k.get_u32(NUMERALS))
            .is_ok_and(|v| v == 0)
    }

    pub fn set_numerals(&self, on: bool) -> std::io::Result<()> {
        let key = CURRENT_USER.create(&self.key)?;
        Ok(key.set_u32(NUMERALS, on.into())?)
    }

    /// DWORD 值 `Dates`（日期與民國年）：預設開啟，零才是關閉。
    pub fn dates(&self) -> bool {
        !CURRENT_USER
            .open(&self.key)
            .and_then(|k| k.get_u32(DATES))
            .is_ok_and(|v| v == 0)
    }

    pub fn set_dates(&self, on: bool) -> std::io::Result<()> {
        let key = CURRENT_USER.create(&self.key)?;
        Ok(key.set_u32(DATES, on.into())?)
    }

    /// DWORD 值 `AutoUpdate`（自動更新）：非零才是開啟，預設關閉；關著時更新程序不連網（ADR 0007）。
    pub fn auto_update(&self) -> bool {
        CURRENT_USER
            .open(&self.key)
            .and_then(|k| k.get_u32(AUTO_UPDATE))
            .is_ok_and(|v| v != 0)
    }

    pub fn set_auto_update(&self, on: bool) -> std::io::Result<()> {
        let key = CURRENT_USER.create(&self.key)?;
        Ok(key.set_u32(AUTO_UPDATE, on.into())?)
    }

    /// 字串值 `ChineseIcon`、`EnglishIcon`、`TaskbarIcon`（輸入法）：工作列上的圖示，寫法見 [`Icon`]。
    /// 輸入法的圖示檔另外寫。中文和英文相同時分不出模式，當作沒設定。
    pub fn icons(&self) -> Icons {
        let default = Icons::default();
        let Ok(key) = CURRENT_USER.open(&self.key) else {
            return default;
        };
        let read = |name| {
            key.get_string(name)
                .ok()
                .and_then(|text| Icon::parse(&text))
        };
        let icons = Icons {
            chinese: read(CHINESE_ICON).unwrap_or(default.chinese),
            english: read(ENGLISH_ICON).unwrap_or(default.english),
            input_method: read(TASKBAR_ICON).unwrap_or(default.input_method),
        };
        if icons.chinese != icons.english {
            return icons;
        }
        Icons {
            input_method: icons.input_method,
            ..Icons::default()
        }
    }

    pub fn set_icons(&self, icons: &Icons) -> std::io::Result<()> {
        self.write_text(CHINESE_ICON, &icons.chinese.to_string())?;
        self.write_text(ENGLISH_ICON, &icons.english.to_string())?;
        self.write_text(TASKBAR_ICON, &icons.input_method.to_string())
    }

    /// 字串值 `IconPictures`：匯入過的圖示，沒有在用也留著，之後可以再選。以檔名不能有的 `|` 分開。
    pub fn icon_pictures(&self) -> Vec<PathBuf> {
        let text = CURRENT_USER
            .open(&self.key)
            .and_then(|k| k.get_string(ICON_PICTURES))
            .unwrap_or_default();
        text.split('|')
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .collect()
    }

    pub fn set_icon_pictures(&self, paths: &[PathBuf]) -> std::io::Result<()> {
        let paths: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
        self.write_text(ICON_PICTURES, &paths.join("|"))
    }

    /// 現在作用中的模糊音：關閉時是 0。
    pub fn active_fuzzy_pairs(&self) -> u8 {
        if self.fuzzy_sounds() {
            self.fuzzy_pairs()
        } else {
            0
        }
    }
}

/// 機碼可以從命令列指定；給錯時不能把別人的設定一起刪掉。
fn is_ours(key: &str) -> bool {
    key.strip_prefix(KEY)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_own_key_can_be_removed() {
        assert!(is_ours(KEY));
        assert!(is_ours(r"Software\Typin-rehearsal"));
        for key in [
            "",
            "Software",
            r"Software\",
            r"Software\Typing",
            r"Software\Other",
        ] {
            assert!(!is_ours(key), "{key}");
        }
    }

    struct TempKey(String);

    impl Drop for TempKey {
        fn drop(&mut self) {
            let _ = CURRENT_USER.remove_tree(&self.0);
        }
    }

    #[test]
    fn options_have_defaults_and_persist() {
        let key = TempKey(format!(r"Software\Typin-test-{}", std::process::id()));
        let options = Options::at(&key.0);
        assert_eq!(options.candidate_layout(), CandidateOrientation::Horizontal);
        assert!(!options.halfwidth_punctuation());
        assert!(!options.tone_guessing());
        assert!(options.neighbouring_keys());
        assert!(!options.fuzzy_sounds());
        assert_eq!(options.active_fuzzy_pairs(), 0);

        options
            .set_candidate_layout(CandidateOrientation::Vertical)
            .unwrap();
        options.set_halfwidth_punctuation(true).unwrap();
        options.set_tone_guessing(true).unwrap();
        options.set_neighbouring_keys(false).unwrap();
        options.set_fuzzy_sounds(true).unwrap();
        // 另一個程序（薄殼）讀到同樣的值；值的格式和 README 手動設定的相同。
        let shell = Options::at(&key.0);
        assert_eq!(shell.candidate_layout(), CandidateOrientation::Vertical);
        assert!(shell.halfwidth_punctuation());
        assert!(shell.tone_guessing());
        assert!(!shell.neighbouring_keys());
        assert_eq!(shell.active_fuzzy_pairs(), 0xff, "every pair by default");
        options.set_fuzzy_pairs(0b101).unwrap();
        assert_eq!(shell.active_fuzzy_pairs(), 0b101);
        let raw = CURRENT_USER.create(&key.0).unwrap();
        assert_eq!(raw.get_string("CandidateLayout").unwrap(), "vertical");
        assert_eq!(raw.get_u32("HalfWidthPunctuation").unwrap(), 1);
        assert_eq!(raw.get_u32("ToneGuessing").unwrap(), 1);

        options
            .set_candidate_layout(CandidateOrientation::Horizontal)
            .unwrap();
        options.set_halfwidth_punctuation(false).unwrap();
        options.set_tone_guessing(false).unwrap();
        options.set_neighbouring_keys(true).unwrap();
        options.set_fuzzy_sounds(false).unwrap();
        assert!(shell.neighbouring_keys());
        assert_eq!(shell.active_fuzzy_pairs(), 0);
        assert_eq!(shell.fuzzy_pairs(), 0b101, "the choice is remembered");
        assert_eq!(shell.candidate_layout(), CandidateOrientation::Horizontal);
        assert!(!shell.halfwidth_punctuation());
        assert!(!shell.tone_guessing());

        assert!(!shell.mixed_english());
        options.set_mixed_english(true).unwrap();
        assert!(shell.mixed_english());
        assert_eq!(raw.get_u32("MixedEnglish").unwrap(), 1);
        options.set_mixed_english(false).unwrap();
        assert!(!shell.mixed_english());

        assert!(!shell.ctrl_punctuation());
        options.set_ctrl_punctuation(true).unwrap();
        assert!(shell.ctrl_punctuation());
        assert_eq!(raw.get_u32("CtrlPunctuation").unwrap(), 1);
        options.set_ctrl_punctuation(false).unwrap();
        assert!(!shell.ctrl_punctuation());

        // 可以自訂之前就選了這個鍵的人，登錄值不必改。
        assert_eq!(shell.shortcuts(), UserShortcuts::default());
        raw.set_string("ReconvertKey", "ctrl+shift+backspace")
            .unwrap();
        let mut chosen = shell.shortcuts();
        assert_eq!(chosen.text(Function::Reconvert), "ctrl+shift+backspace");
        for (function, text) in [
            (Function::Reconvert, "win+/"),
            (Function::Reject, "ctrl+shift+d"),
            (Function::AddPhrase, "alt"),
            (Function::Symbols, "f8"),
        ] {
            chosen = chosen.check(function, text).unwrap();
            options.set_shortcut(&chosen, function).unwrap();
            assert_eq!(shell.shortcuts(), chosen);
        }

        assert!(!shell.reading_lookup());
        options.set_reading_lookup(true).unwrap();
        assert!(shell.reading_lookup());
        assert_eq!(raw.get_u32("ReadingLookup").unwrap(), 1);
        options.set_reading_lookup(false).unwrap();
        assert!(!shell.reading_lookup());

        // 兩個分開開關，預設都開著。
        assert!(shell.emoji() && shell.quick_phrases());
        options.set_emoji(false).unwrap();
        assert!(!shell.emoji() && shell.quick_phrases());
        assert_eq!(raw.get_u32("Emoji").unwrap(), 0);
        options.set_emoji(true).unwrap();
        options.set_quick_phrases(false).unwrap();
        assert!(shell.emoji() && !shell.quick_phrases());
        assert_eq!(raw.get_u32("QuickPhrases").unwrap(), 0);
        assert!(shell.numerals() && shell.dates());
        options.set_numerals(false).unwrap();
        assert!(!shell.numerals() && shell.dates());
        assert_eq!(raw.get_u32("Numerals").unwrap(), 0);
        options.set_numerals(true).unwrap();
        options.set_dates(false).unwrap();
        assert!(shell.numerals() && !shell.dates());
        assert_eq!(raw.get_u32("Dates").unwrap(), 0);

        assert!(!shell.auto_update(), "沒有主動打開就不連網");
        options.set_auto_update(true).unwrap();
        assert!(shell.auto_update());
        assert_eq!(raw.get_u32("AutoUpdate").unwrap(), 1);
        options.set_auto_update(false).unwrap();
        assert!(!shell.auto_update());

        assert_eq!(shell.icons(), Icons::default());
        // 改成三個圖示之前就選好的，照樣認得。
        raw.set_string("TaskbarIcon", "tone-face").unwrap();
        assert_eq!(shell.icons().input_method, Icon::ToneFace);
        let mine = Icons {
            chinese: Icon::ToneFace,
            english: Icon::Picture(r"C:\b.icon".into()),
            input_method: Icon::Chinese,
        };
        options.set_icons(&mine).unwrap();
        assert_eq!(shell.icons(), mine);
        raw.set_string("EnglishIcon", "tone-face").unwrap();
        raw.set_string("TaskbarIcon", "unknown").unwrap();
        assert_eq!(shell.icons(), Icons::default(), "兩個模式要分得出來");
        assert!(shell.icon_pictures().is_empty());
        let pictures = [r"C:\a.icon", r"C:\b.icon"].map(PathBuf::from);
        options.set_icon_pictures(&pictures).unwrap();
        assert_eq!(shell.icon_pictures(), pictures);
        options.set_icon_pictures(&[]).unwrap();
        assert!(shell.icon_pictures().is_empty());

        assert_eq!(shell.look(), Look::default(), "沒改過就維持原樣");
        assert_eq!((shell.own_look(), shell.picture()), (None, None));
        let mine = Look::parse("background=#d9bfa3;border=stamp");
        options.set_look(&mine).unwrap();
        options.set_own_look(Some(&mine)).unwrap();
        options.set_picture(Some(Path::new(r"C:\a.bin"))).unwrap();
        assert_eq!((shell.look(), shell.own_look()), (mine.clone(), Some(mine)));
        assert_eq!(shell.picture(), Some(r"C:\a.bin".into()));
        options.set_own_look(None).unwrap();
        options.set_picture(None).unwrap();
        assert_eq!((shell.own_look(), shell.picture()), (None, None));

        // 存放位置：只接受完整路徑，清掉就回到預設。
        assert_eq!(options.user_folder(), None);
        options
            .set_user_folder(Some(Path::new(r"D:\同步\輸入法")))
            .unwrap();
        assert_eq!(shell.user_folder(), Some(r"D:\同步\輸入法".into()));
        raw.set_string("UserFolder", r"輸入法").unwrap();
        assert_eq!(shell.user_folder(), None);
        options.set_user_folder(None).unwrap();
        assert_eq!(shell.user_folder(), None);

        // 手動寫了不認得的值就當作沒設定。
        raw.set_string("CandidateLayout", "diagonal").unwrap();
        raw.set_string("HalfWidthPunctuation", "yes").unwrap();
        raw.set_string("ToneGuessing", "no").unwrap();
        assert_eq!(shell.candidate_layout(), CandidateOrientation::Horizontal);
        assert!(!shell.halfwidth_punctuation());
        assert!(!shell.tone_guessing());

        options.remove().unwrap();
        assert!(CURRENT_USER.open(&key.0).is_err());
        options.remove().unwrap();
    }
}
