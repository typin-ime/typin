//! 字形偏好：同一個字有兩種寫法時，組字區、候選窗與送出的文字統一用其中一種。
//!
//! 檔案格式（UTF-8）：一行一個，`<原本的字><空白或 Tab><要用的字>[ 注音...]`。有寫注音時只換這些
//! 讀音的，例如「着」不能取代「著作」的「著」。以 `#` 開頭的列、空白列與看不懂的列會被忽略；同一個字
//! 有好幾行時，用第一個符合的。

use std::collections::HashMap;

use crate::syllable::Syllable;

/// 把一個字換成另一個。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlyphRule {
    pub from: char,
    pub to: char,
    /// 只換這些讀音；空的是每個讀音都換。
    pub readings: Vec<Syllable>,
}

impl GlyphRule {
    /// 解析檔案的一行；註解、空白與看不懂的列是 `None`。
    pub fn parse_line(line: &str) -> Option<Self> {
        let mut parts = line.split_whitespace();
        let (from, to) = (single(parts.next()?)?, single(parts.next()?)?);
        let readings: Result<Vec<Syllable>, _> = parts.map(str::parse).collect();
        (from != '#' && from != to).then_some(Self {
            from,
            to,
            readings: readings.ok()?,
        })
    }

    /// 寫成檔案的一行，不含行尾；[`parse_line`](Self::parse_line) 的相反。
    pub fn to_line(&self) -> String {
        let mut line = format!("{} {}", self.from, self.to);
        for reading in &self.readings {
            line.push(' ');
            line.push_str(&reading.to_string());
        }
        line
    }
}

fn single(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let c = chars.next()?;
    chars.next().is_none().then_some(c)
}

/// 使用者的對照表。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GlyphTable(HashMap<char, Vec<GlyphRule>>);

impl GlyphTable {
    pub fn parse(text: &str) -> Self {
        let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
        let mut rules: HashMap<char, Vec<GlyphRule>> = HashMap::new();
        for rule in text.lines().filter_map(GlyphRule::parse_line) {
            rules.entry(rule.from).or_default().push(rule);
        }
        Self(rules)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// 這一組現在用哪個字；沒有統一時是 `None`。
    pub fn preferred(&self, pair: &GlyphPair) -> Option<char> {
        let [a, b] = pair.glyphs;
        let to = |from, to| {
            let rules = self.0.get(&from).and_then(|rules| rules.first());
            rules.is_some_and(|rule| rule.to == to)
        };
        if to(b, a) {
            Some(a)
        } else {
            to(a, b).then_some(b)
        }
    }

    /// 換掉 `word` 裡的字。`reading` 是每個字的讀音；字數和音節數不同時，只用沒有限定讀音的。
    pub(crate) fn apply(&self, word: &str, reading: &[Syllable]) -> String {
        if self.is_empty() {
            return word.to_owned();
        }
        let aligned = word.chars().count() == reading.len();
        word.chars()
            .enumerate()
            .map(|(i, c)| {
                let fits = |rule: &&GlyphRule| {
                    rule.readings.is_empty() || (aligned && rule.readings.contains(&reading[i]))
                };
                let rule = self.0.get(&c).and_then(|rules| rules.iter().find(fits));
                rule.map_or(c, |rule| rule.to)
            })
            .collect()
    }
}

/// 設定介面列出的一組寫法。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GlyphPair {
    pub glyphs: [char; 2],
    /// 換成第二個字時只換這些讀音，以空白分隔；空的是每個讀音都換。
    second_only_for: &'static str,
    /// 例詞，`{}` 是這個字。
    pub examples: &'static str,
}

impl GlyphPair {
    pub const ALL: [Self; 6] = [
        // 「天台山」「台州」念ㄊㄞ，不寫「臺」。
        Self::new(['台', '臺'], "ㄊㄞˊ", "{}灣、{}北"),
        Self::new(['裡', '裏'], "", "這{}、心{}"),
        // 「著作」「著名」念ㄓㄨˋ，不寫「着」。
        Self::new(['著', '着'], "ㄓㄜ˙ ㄓㄠ ㄓㄠˊ ㄓㄨㄛˊ", "看{}、沿{}"),
        Self::new(['峰', '峯'], "", "高{}、山{}"),
        Self::new(['床', '牀'], "", "起{}、{}單"),
        Self::new(['群', '羣'], "", "{}組、人{}"),
    ];

    const fn new(glyphs: [char; 2], second_only_for: &'static str, examples: &'static str) -> Self {
        Self {
            glyphs,
            second_only_for,
            examples,
        }
    }

    /// 統一用 `glyph` 的規則；`glyph` 不在這一組時是 `None`。
    pub fn rule(&self, glyph: char) -> Option<GlyphRule> {
        let [a, b] = self.glyphs;
        let (from, readings) = match glyph {
            g if g == a => (b, ""),
            g if g == b => (a, self.second_only_for),
            _ => return None,
        };
        let readings = readings.split_whitespace().map(str::parse);
        Some(GlyphRule {
            from,
            to: glyph,
            readings: readings.collect::<Result<_, _>>().expect("固定的注音"),
        })
    }

    /// `rule` 是不是在這一組的兩個字之間換。
    pub fn covers(&self, rule: &GlyphRule) -> bool {
        self.glyphs.contains(&rule.from) && self.glyphs.contains(&rule.to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn syl(s: &str) -> Vec<Syllable> {
        s.split_whitespace().map(|x| x.parse().unwrap()).collect()
    }

    #[test]
    fn a_hand_written_table_keeps_what_it_can() {
        let table = GlyphTable::parse(
            "\u{FEFF}# 台 臺\n\n線\t綫\n著 着 ㄓㄜ˙\n台北 臺北\n峰\n床 床\n裡 裏 abc\n線 缐\n",
        );
        assert_eq!(
            table.apply("台峰床裡", &syl("ㄊㄞˊ ㄈㄥ ㄔㄨㄤˊ ㄌㄧˇ")),
            "台峰床裡"
        );
        assert_eq!(
            table.apply("線", &syl("ㄒㄧㄢˋ")),
            "綫",
            "the first line wins"
        );
        assert_eq!(table.apply("看著", &syl("ㄎㄢˋ ㄓㄜ˙")), "看着");
        assert_eq!(table.apply("著作", &syl("ㄓㄨˋ ㄗㄨㄛˋ")), "著作");
        // 不知道哪個字念什麼時，有限定讀音的不換。
        assert_eq!(table.apply("著線", &syl("ㄓㄜ˙")), "著綫");
    }

    #[test]
    fn every_pair_switches_both_ways() {
        for pair in GlyphPair::ALL {
            for glyph in pair.glyphs {
                let rule = pair.rule(glyph).unwrap();
                assert!(pair.covers(&rule));
                assert_eq!(GlyphRule::parse_line(&rule.to_line()), Some(rule.clone()));
                let table = GlyphTable::parse(&rule.to_line());
                assert_eq!(table.preferred(&pair), Some(glyph));
            }
            assert_eq!(GlyphTable::default().preferred(&pair), None);
            assert_eq!(pair.rule('字'), None);
        }
    }
}
