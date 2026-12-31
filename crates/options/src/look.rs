//! 候選窗的外觀：背景、邊框、選取的樣子與文字（`docs/design/mockups/2026-12-customize.html`，D51）。
//!
//! 整組存成一個字串，一次換完；分成很多個值，薄殼可能讀到改了一半的。

use std::fmt::{self, Write};
use std::path::PathBuf;

/// 字的大小（DIP）。預設值的理由見 D7。
pub const SIZES: std::ops::RangeInclusive<u8> = 13..=24;
/// 疏密：候選字上下留多少，左右跟著變。
pub const SPACINGS: std::ops::RangeInclusive<u8> = 3..=11;
/// 圖案最多淡化到幾 %。
pub const MAX_FADE: u8 = 90;
/// 稿紙與鐵窗花有幾種線條顏色。
pub const LINE_COLORS: u8 = 4;

const DEFAULT_SIZE: u8 = 15;
const DEFAULT_SPACING: u8 = 6;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Background {
    /// 跟著系統的深淺色與強調色。
    #[default]
    System,
    /// 使用者選的淺色版（0xRRGGBB）；深色模式用的顏色由它推出來。
    Color(u32),
    Pattern(Pattern),
    /// 匯入的圖片，設定程式轉好的檔案。存完整路徑，因為受限的程式（例如開始選單）看到的
    /// `%APPDATA%` 是另一個資料夾。
    Picture(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pattern {
    /// 稿紙，一個候選一格。
    Paper,
    /// 油桐花。
    Tung,
    Sea,
    /// 月夜。
    Night,
    /// 鐵窗花。
    Grille,
}

impl Pattern {
    pub const ALL: [Self; 5] = [
        Self::Paper,
        Self::Tung,
        Self::Sea,
        Self::Night,
        Self::Grille,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Paper => "paper",
            Self::Tung => "tung",
            Self::Sea => "sea",
            Self::Night => "night",
            Self::Grille => "grille",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Border {
    #[default]
    Thin,
    Thick,
    Double,
    /// 郵票齒孔。
    Stamp,
}

impl Border {
    pub const ALL: [Self; 4] = [Self::Thin, Self::Thick, Self::Double, Self::Stamp];

    pub fn id(self) -> &'static str {
        match self {
            Self::Thin => "thin",
            Self::Thick => "thick",
            Self::Double => "double",
            Self::Stamp => "stamp",
        }
    }
}

/// 選到的候選長什麼樣子。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Selection {
    /// 淡底加左邊一根直條（D3）。
    #[default]
    Bar,
    Fill,
    Underline,
    Outline,
}

impl Selection {
    pub const ALL: [Self; 4] = [Self::Bar, Self::Fill, Self::Underline, Self::Outline];

    pub fn id(self) -> &'static str {
        match self {
            Self::Bar => "bar",
            Self::Fill => "fill",
            Self::Underline => "underline",
            Self::Outline => "outline",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Look {
    pub background: Background,
    /// 線條的顏色是第幾種，只有稿紙與鐵窗花用到。
    pub line: u8,
    /// 圖案淡化多少 %。
    pub fade: u8,
    pub border: Border,
    pub selection: Selection,
    /// 候選字的字型；空的是系統字型。
    pub font: String,
    pub size: u8,
    pub spacing: u8,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            background: Background::default(),
            line: 0,
            fade: 0,
            border: Border::default(),
            selection: Selection::default(),
            font: String::new(),
            size: DEFAULT_SIZE,
            spacing: DEFAULT_SPACING,
        }
    }
}

impl Look {
    /// 認得的部分照用，其他當作沒設定。
    pub fn parse(text: &str) -> Self {
        let mut look = Self::default();
        for (name, value) in text.split(';').filter_map(|part| part.split_once('=')) {
            let number = || value.parse::<u8>().ok();
            match name {
                "background" => look.background = parse_background(value).unwrap_or_default(),
                "line" => look.line = number().filter(|n| *n < LINE_COLORS).unwrap_or(0),
                "fade" => look.fade = number().unwrap_or(0).min(MAX_FADE),
                "border" => look.border = by_id(&Border::ALL, Border::id, value),
                "selection" => look.selection = by_id(&Selection::ALL, Selection::id, value),
                "font" => look.font = unescape(value),
                "size" => {
                    let size = number().unwrap_or(DEFAULT_SIZE);
                    look.size = size.clamp(*SIZES.start(), *SIZES.end());
                }
                "spacing" => {
                    let spacing = number().unwrap_or(DEFAULT_SPACING);
                    look.spacing = spacing.clamp(*SPACINGS.start(), *SPACINGS.end());
                }
                _ => {}
            }
        }
        look
    }

    /// 只留下文字的設定：高對比時不用自訂的顏色、圖案、邊框與選取樣式。
    pub fn text_only(&self) -> Self {
        Self {
            font: self.font.clone(),
            size: self.size,
            spacing: self.spacing,
            ..Self::default()
        }
    }
}

impl fmt::Display for Look {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "background={};line={};fade={};border={};selection={};font={};size={};spacing={}",
            self.background,
            self.line,
            self.fade,
            self.border.id(),
            self.selection.id(),
            escape(&self.font),
            self.size,
            self.spacing,
        )
    }
}

impl fmt::Display for Background {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::System => f.write_str("system"),
            Self::Color(rgb) => write!(f, "#{rgb:06x}"),
            Self::Pattern(pattern) => f.write_str(pattern.id()),
            Self::Picture(path) => write!(f, "picture:{}", escape(&path.to_string_lossy())),
        }
    }
}

fn parse_background(text: &str) -> Option<Background> {
    if let Some(hex) = text.strip_prefix('#') {
        // `from_str_radix` 也收正負號。
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        return u32::from_str_radix(hex, 16).ok().map(Background::Color);
    }
    if let Some(path) = text.strip_prefix("picture:") {
        let path = PathBuf::from(unescape(path));
        return path.is_absolute().then_some(Background::Picture(path));
    }
    let pattern = Pattern::ALL.into_iter().find(|p| p.id() == text)?;
    Some(Background::Pattern(pattern))
}

fn by_id<T: Copy + Default>(all: &[T], id: fn(T) -> &'static str, text: &str) -> T {
    let found = all.iter().copied().find(|item| id(*item) == text);
    found.unwrap_or_default()
}

/// 路徑與字型名稱裡的分號會和分隔符號混在一起。
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            ';' | '%' => write!(out, "%{:02X}", c as u32).expect("writing to a string"),
            _ => out.push(c),
        }
    }
    out
}

fn unescape(text: &str) -> String {
    text.replace("%3B", ";").replace("%25", "%")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_look_survives_being_written_and_read() {
        let look = Look {
            background: Background::Picture(r"C:\圖片; 100%3B\a.bin".into()),
            line: 3,
            fade: 40,
            border: Border::Stamp,
            selection: Selection::Outline,
            font: "標楷體".into(),
            size: 20,
            spacing: 9,
        };
        assert_eq!(Look::parse(&look.to_string()), look);
        for background in [
            Background::System,
            Background::Color(0x00_0a_ff),
            Background::Pattern(Pattern::Grille),
        ] {
            let look = Look {
                background,
                ..Look::default()
            };
            assert_eq!(Look::parse(&look.to_string()), look);
        }
    }

    #[test]
    fn whatever_is_not_understood_falls_back_to_the_default() {
        assert_eq!(Look::parse(""), Look::default());
        for text in [
            "background=lava;border=wavy;selection=;size=big;spacing=-1;line=9;fade=x",
            "background=#12345;background=#+12345",
            "background=picture:relative.bin",
            "nonsense",
        ] {
            assert_eq!(Look::parse(text), Look::default(), "{text}");
        }
        let look = Look::parse("size=200;spacing=0;fade=100;border=thick;later=1");
        assert_eq!((look.size, look.spacing, look.fade), (24, 3, 90));
        assert_eq!(look.border, Border::Thick);
    }
}
