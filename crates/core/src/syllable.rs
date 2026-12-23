//! 注音符號與音節。

use std::fmt;
use std::str::FromStr;
use std::sync::OnceLock;

/// 為一組「每個變體對應一個注音符號」的 enum 產生 `ALL`、`symbol()` 與 `from_symbol()`。
macro_rules! zhuyin_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident => $ch:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum $name { $($variant),+ }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant),+];

            pub const fn symbol(self) -> char {
                match self { $($name::$variant => $ch),+ }
            }

            pub const fn from_symbol(c: char) -> Option<Self> {
                match c { $($ch => Some($name::$variant),)+ _ => None }
            }
        }
    };
}

zhuyin_enum! {
    /// 聲母。
    Initial {
        B => 'ㄅ', P => 'ㄆ', M => 'ㄇ', F => 'ㄈ',
        D => 'ㄉ', T => 'ㄊ', N => 'ㄋ', L => 'ㄌ',
        G => 'ㄍ', K => 'ㄎ', H => 'ㄏ',
        J => 'ㄐ', Q => 'ㄑ', X => 'ㄒ',
        Zh => 'ㄓ', Ch => 'ㄔ', Sh => 'ㄕ', R => 'ㄖ',
        Z => 'ㄗ', C => 'ㄘ', S => 'ㄙ',
    }
}

zhuyin_enum! {
    /// 介音。
    Medial { I => 'ㄧ', U => 'ㄨ', Yu => 'ㄩ' }
}

zhuyin_enum! {
    /// 韻母。
    Final {
        A => 'ㄚ', O => 'ㄛ', E => 'ㄜ', Eh => 'ㄝ',
        Ai => 'ㄞ', Ei => 'ㄟ', Ao => 'ㄠ', Ou => 'ㄡ',
        An => 'ㄢ', En => 'ㄣ', Ang => 'ㄤ', Eng => 'ㄥ',
        Er => 'ㄦ',
    }
}

/// 聲調。第一聲沒有書寫符號。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Tone {
    First,
    Second,
    Third,
    Fourth,
    Neutral,
}

impl Tone {
    pub const ALL: &'static [Tone] = &[
        Tone::First,
        Tone::Second,
        Tone::Third,
        Tone::Fourth,
        Tone::Neutral,
    ];

    /// 書寫符號；第一聲為 `None`。
    pub const fn symbol(self) -> Option<char> {
        match self {
            Tone::First => None,
            Tone::Second => Some('ˊ'),
            Tone::Third => Some('ˇ'),
            Tone::Fourth => Some('ˋ'),
            Tone::Neutral => Some('˙'),
        }
    }

    pub const fn from_symbol(c: char) -> Option<Self> {
        match c {
            'ˊ' => Some(Tone::Second),
            'ˇ' => Some(Tone::Third),
            'ˋ' => Some(Tone::Fourth),
            '˙' => Some(Tone::Neutral),
            _ => None,
        }
    }
}

/// 每個聲母（最前面是沒有聲母）能接的介音與韻母：國語的標準音節表，不分聲調。
/// 這是語音規則，不取自任何詞庫（ADR 0002：詞庫資料不編譯進引擎）。
/// 只有 ㄓ–ㄙ 可以單獨成音節（空字串）。
#[rustfmt::skip]
const RIMES: &[(&str, &str)] = &[
    ("", "ㄚ ㄛ ㄜ ㄝ ㄞ ㄟ ㄠ ㄡ ㄢ ㄣ ㄤ ㄦ ㄧ ㄧㄚ ㄧㄛ ㄧㄝ ㄧㄞ ㄧㄠ ㄧㄡ ㄧㄢ ㄧㄣ ㄧㄤ ㄧㄥ ㄨ ㄨㄚ ㄨㄛ ㄨㄞ ㄨㄟ ㄨㄢ ㄨㄣ ㄨㄤ ㄨㄥ ㄩ ㄩㄝ ㄩㄢ ㄩㄣ ㄩㄥ"),
    ("ㄅ", "ㄚ ㄛ ㄞ ㄟ ㄠ ㄢ ㄣ ㄤ ㄥ ㄧ ㄧㄝ ㄧㄠ ㄧㄢ ㄧㄣ ㄧㄥ ㄨ"),
    ("ㄆ", "ㄚ ㄛ ㄞ ㄟ ㄠ ㄡ ㄢ ㄣ ㄤ ㄥ ㄧ ㄧㄝ ㄧㄠ ㄧㄢ ㄧㄣ ㄧㄥ ㄨ"),
    ("ㄇ", "ㄚ ㄛ ㄜ ㄞ ㄟ ㄠ ㄡ ㄢ ㄣ ㄤ ㄥ ㄧ ㄧㄝ ㄧㄠ ㄧㄡ ㄧㄢ ㄧㄣ ㄧㄥ ㄨ"),
    ("ㄈ", "ㄚ ㄛ ㄟ ㄡ ㄢ ㄣ ㄤ ㄥ ㄨ"),
    ("ㄉ", "ㄚ ㄜ ㄞ ㄟ ㄠ ㄡ ㄢ ㄣ ㄤ ㄥ ㄧ ㄧㄚ ㄧㄝ ㄧㄠ ㄧㄡ ㄧㄢ ㄧㄥ ㄨ ㄨㄛ ㄨㄟ ㄨㄢ ㄨㄣ ㄨㄥ"),
    ("ㄊ", "ㄚ ㄜ ㄞ ㄠ ㄡ ㄢ ㄤ ㄥ ㄧ ㄧㄝ ㄧㄠ ㄧㄢ ㄧㄥ ㄨ ㄨㄛ ㄨㄟ ㄨㄢ ㄨㄣ ㄨㄥ"),
    ("ㄋ", "ㄚ ㄜ ㄞ ㄟ ㄠ ㄡ ㄢ ㄣ ㄤ ㄥ ㄧ ㄧㄝ ㄧㄠ ㄧㄡ ㄧㄢ ㄧㄣ ㄧㄤ ㄧㄥ ㄨ ㄨㄛ ㄨㄢ ㄨㄣ ㄨㄥ ㄩ ㄩㄝ"),
    ("ㄌ", "ㄚ ㄛ ㄜ ㄞ ㄟ ㄠ ㄡ ㄢ ㄤ ㄥ ㄧ ㄧㄚ ㄧㄝ ㄧㄠ ㄧㄡ ㄧㄢ ㄧㄣ ㄧㄤ ㄧㄥ ㄨ ㄨㄛ ㄨㄢ ㄨㄣ ㄨㄥ ㄩ ㄩㄝ ㄩㄢ"),
    ("ㄍㄎㄏ", "ㄚ ㄜ ㄞ ㄟ ㄠ ㄡ ㄢ ㄣ ㄤ ㄥ ㄨ ㄨㄚ ㄨㄛ ㄨㄞ ㄨㄟ ㄨㄢ ㄨㄣ ㄨㄤ ㄨㄥ"),
    ("ㄐㄑㄒ", "ㄧ ㄧㄚ ㄧㄝ ㄧㄠ ㄧㄡ ㄧㄢ ㄧㄣ ㄧㄤ ㄧㄥ ㄩ ㄩㄝ ㄩㄢ ㄩㄣ ㄩㄥ"),
    ("ㄓㄔㄕ", " ㄚ ㄜ ㄞ ㄟ ㄠ ㄡ ㄢ ㄣ ㄤ ㄥ ㄨ ㄨㄚ ㄨㄛ ㄨㄞ ㄨㄟ ㄨㄢ ㄨㄣ ㄨㄤ ㄨㄥ"),
    ("ㄖ", " ㄜ ㄠ ㄡ ㄢ ㄣ ㄤ ㄥ ㄨ ㄨㄛ ㄨㄟ ㄨㄢ ㄨㄣ ㄨㄥ"),
    ("ㄗㄘㄙ", " ㄚ ㄜ ㄞ ㄟ ㄠ ㄡ ㄢ ㄣ ㄤ ㄥ ㄨ ㄨㄛ ㄨㄟ ㄨㄢ ㄨㄣ ㄨㄥ"),
];

/// 聲調在音節代碼（[`Syllable::to_code`]）裡佔最低的幾個位元。
const TONE_BITS: u32 = 3;

/// 一個漢字的讀音。
///
/// `tone` 為 `None` 表示使用者沒打聲調（漏調容錯的輸入）；在文字表示中，
/// 沒有聲調符號一律解讀為第一聲，因為詞庫中第一聲本來就不寫符號。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Syllable {
    pub initial: Option<Initial>,
    pub medial: Option<Medial>,
    pub final_: Option<Final>,
    pub tone: Option<Tone>,
}

impl Syllable {
    /// 聲母、介音、韻母都沒有。
    pub const fn is_empty(&self) -> bool {
        self.initial.is_none() && self.medial.is_none() && self.final_.is_none()
    }

    /// 不管聲調，是不是同一個音。
    pub fn same_sound(&self, other: &Self) -> bool {
        (self.initial, self.medial, self.final_) == (other.initial, other.medial, other.final_)
    }

    /// 不管聲調，國語有沒有這個音節。
    pub fn is_pronounceable(&self) -> bool {
        /// 不含聲調的音節代碼 → 國語有沒有這個音。每個按鍵要查幾十次，所以先算好。
        static TABLE: OnceLock<Vec<bool>> = OnceLock::new();
        let table = TABLE.get_or_init(|| {
            let exists = |code: u16| {
                let syllable = Syllable::from_code(code << TONE_BITS);
                syllable.is_some_and(|s| s.rimes().any(|rime| rime == (s.medial, s.final_)))
            };
            (0..1 << (14 - TONE_BITS)).map(exists).collect()
        });
        table[usize::from(self.to_code() >> TONE_BITS)]
    }

    /// 不管聲調，再補上介音或韻母之後（或現在就）能不能成為國語的音節。
    pub fn can_become_pronounceable(&self) -> bool {
        self.rimes().any(|(m, f)| {
            (self.medial.is_none() || self.medial == m)
                && (self.final_.is_none() || self.final_ == f)
        })
    }

    /// 這個聲母能接的所有（介音、韻母）。
    fn rimes(&self) -> impl Iterator<Item = (Option<Medial>, Option<Final>)> {
        let initial = self.initial.map(Initial::symbol);
        let (_, rimes) = RIMES
            .iter()
            .find(|(initials, _)| initial.map_or(initials.is_empty(), |c| initials.contains(c)))
            .expect("every initial is listed");
        rimes.split(' ').map(|rime| {
            (
                rime.chars().find_map(Medial::from_symbol),
                rime.chars().find_map(Final::from_symbol),
            )
        })
    }

    /// 壓成 14 位元的代碼，用於詞庫檔。
    ///
    /// 由高到低：聲母 5 位元、介音 2 位元、韻母 4 位元、聲調 3 位元；
    /// 每個欄位 0 代表「沒有」，其餘為 `ALL` 中的索引加一。
    /// 代碼的數值順序就是詞庫中音節序列的排序依據，因此格式一旦發布就不能改。
    pub fn to_code(&self) -> u16 {
        fn slot<T: Copy + Into<u16>>(v: Option<T>) -> u16 {
            v.map_or(0, |v| v.into() + 1)
        }
        slot(self.initial.map(|v| v as u8)) << 9
            | slot(self.medial.map(|v| v as u8)) << 7
            | slot(self.final_.map(|v| v as u8)) << 3
            | slot(self.tone.map(|v| v as u8))
    }

    /// `to_code` 的反函式；代碼不合法時回傳 `None`。
    pub fn from_code(code: u16) -> Option<Self> {
        fn slot<T: Copy>(all: &[T], n: u16) -> Option<Option<T>> {
            match n {
                0 => Some(None),
                n => all.get(usize::from(n) - 1).copied().map(Some),
            }
        }
        if code >> 14 != 0 {
            return None;
        }
        Some(Syllable {
            initial: slot(Initial::ALL, code >> 9)?,
            medial: slot(Medial::ALL, (code >> 7) & 0b11)?,
            final_: slot(Final::ALL, (code >> 3) & 0b1111)?,
            tone: slot(Tone::ALL, code & 0b111)?,
        })
    }
}

impl fmt::Display for Syllable {
    /// 輕聲符號寫在後面（ㄇㄚ˙），與詞庫來源資料一致。
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use fmt::Write;
        let symbols = [
            self.initial.map(Initial::symbol),
            self.medial.map(Medial::symbol),
            self.final_.map(Final::symbol),
            self.tone.and_then(Tone::symbol),
        ];
        symbols
            .into_iter()
            .flatten()
            .try_for_each(|c| f.write_char(c))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseSyllableError {
    Empty,
    UnknownSymbol(char),
    /// 同一類注音符號出現兩次，或順序錯誤（例如韻母在聲母之前）。
    Misplaced(char),
}

impl fmt::Display for ParseSyllableError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "empty syllable"),
            Self::UnknownSymbol(c) => write!(f, "unknown zhuyin symbol {c:?}"),
            Self::Misplaced(c) => write!(f, "misplaced zhuyin symbol {c:?}"),
        }
    }
}

impl std::error::Error for ParseSyllableError {}

impl FromStr for Syllable {
    type Err = ParseSyllableError;

    /// 接受輕聲符號寫在前（˙ㄇㄚ）或後（ㄇㄚ˙）。沒有聲調符號視為第一聲。
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut chars: Vec<char> = s.trim().chars().collect();
        let mut syllable = Syllable::default();

        if chars.first() == Some(&'˙') {
            chars.remove(0);
            syllable.tone = Some(Tone::Neutral);
        }

        // 0 = 聲母, 1 = 介音, 2 = 韻母, 3 = 聲調：每類最多一次且必須依序出現。
        let mut next_slot = 0;
        for c in chars {
            let slot = if let Some(i) = Initial::from_symbol(c) {
                syllable.initial = Some(i);
                0
            } else if let Some(m) = Medial::from_symbol(c) {
                syllable.medial = Some(m);
                1
            } else if let Some(f) = Final::from_symbol(c) {
                syllable.final_ = Some(f);
                2
            } else if let Some(t) = Tone::from_symbol(c) {
                if syllable.tone.is_some() {
                    return Err(ParseSyllableError::Misplaced(c));
                }
                syllable.tone = Some(t);
                3
            } else {
                return Err(ParseSyllableError::UnknownSymbol(c));
            };
            if slot < next_slot {
                return Err(ParseSyllableError::Misplaced(c));
            }
            next_slot = slot + 1;
        }

        if syllable.is_empty() {
            return Err(ParseSyllableError::Empty);
        }
        syllable.tone.get_or_insert(Tone::First);
        Ok(syllable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Syllable {
        s.parse().unwrap_or_else(|e| panic!("{s}: {e}"))
    }

    #[test]
    fn parses_full_syllable() {
        assert_eq!(
            parse("ㄎㄨˋ"),
            Syllable {
                initial: Some(Initial::K),
                medial: Some(Medial::U),
                final_: None,
                tone: Some(Tone::Fourth),
            }
        );
    }

    #[test]
    fn missing_tone_mark_means_first_tone() {
        assert_eq!(parse("ㄧㄣ").tone, Some(Tone::First));
    }

    #[test]
    fn neutral_tone_mark_may_lead_or_trail() {
        assert_eq!(parse("˙ㄇㄚ"), parse("ㄇㄚ˙"));
        assert_eq!(parse("ㄇㄚ˙").tone, Some(Tone::Neutral));
    }

    #[test]
    fn display_round_trips() {
        for s in ["ㄎㄨˋ", "ㄧㄣ", "ㄋㄜ˙", "ㄦˊ", "ㄓ", "ㄩㄝˋ", "ㄒㄧㄤˇ"] {
            assert_eq!(parse(s).to_string(), s);
        }
    }

    #[test]
    fn rejects_bad_input() {
        assert_eq!("".parse::<Syllable>(), Err(ParseSyllableError::Empty));
        assert_eq!("ˋ".parse::<Syllable>(), Err(ParseSyllableError::Empty));
        assert_eq!(
            "ㄎa".parse::<Syllable>(),
            Err(ParseSyllableError::UnknownSymbol('a'))
        );
        assert_eq!(
            "ㄚㄎ".parse::<Syllable>(),
            Err(ParseSyllableError::Misplaced('ㄎ'))
        );
        assert_eq!(
            "ㄎㄎ".parse::<Syllable>(),
            Err(ParseSyllableError::Misplaced('ㄎ'))
        );
    }

    #[test]
    fn code_round_trips_every_syllable() {
        let mut seen = std::collections::HashSet::new();
        let initials = std::iter::once(None).chain(Initial::ALL.iter().copied().map(Some));
        for initial in initials {
            for medial in std::iter::once(None).chain(Medial::ALL.iter().copied().map(Some)) {
                for final_ in std::iter::once(None).chain(Final::ALL.iter().copied().map(Some)) {
                    for tone in std::iter::once(None).chain(Tone::ALL.iter().copied().map(Some)) {
                        let s = Syllable {
                            initial,
                            medial,
                            final_,
                            tone,
                        };
                        let code = s.to_code();
                        assert_eq!(Syllable::from_code(code), Some(s));
                        assert!(seen.insert(code), "duplicate code for {s:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn rejects_invalid_codes() {
        assert_eq!(Syllable::from_code(1 << 14), None);
        assert_eq!(Syllable::from_code(0b111), None); // 聲調 7
        assert_eq!(Syllable::from_code(0b1111 << 3), None); // 韻母 15
    }

    #[test]
    fn symbol_tables_are_complete() {
        assert_eq!(Initial::ALL.len(), 21);
        assert_eq!(Medial::ALL.len(), 3);
        assert_eq!(Final::ALL.len(), 13);
        for &i in Initial::ALL {
            assert_eq!(Initial::from_symbol(i.symbol()), Some(i));
        }
        for &f in Final::ALL {
            assert_eq!(Final::from_symbol(f.symbol()), Some(f));
        }
    }
}
