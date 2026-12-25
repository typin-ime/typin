//! 日期：「今天」「明天」「昨天」換成日期，以及西元年與民國年互換。
//!
//! 今天是哪一天由呼叫者告訴 [`Composer`](crate::Composer)，這裡不看時鐘。

use crate::numerals::{distinct, formal_number, number_digits, spoken_number};

/// 民國元年的前一年：民國年加上它就是西元年。
const MINGUO_OFFSET: u16 = 1911;

/// 西元的一天，一定存在；民國以後到 9999 年。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Date {
    year: u16,
    month: u8,
    day: u8,
}

impl Date {
    /// 沒有這一天，或不在民國元年到西元 9999 年之間時是 `None`。
    pub fn new(year: u16, month: u8, day: u8) -> Option<Self> {
        let known = (MINGUO_OFFSET + 1..=9999).contains(&year)
            && (1..=12).contains(&month)
            && (1..=days_in(year, month)).contains(&day);
        known.then_some(Self { year, month, day })
    }

    fn next(self) -> Option<Self> {
        Self::new(self.year, self.month, self.day + 1)
            .or_else(|| Self::new(self.year, self.month + 1, 1))
            .or_else(|| Self::new(self.year + 1, 1, 1))
    }

    fn previous(self) -> Option<Self> {
        if self.day > 1 {
            return Self::new(self.year, self.month, self.day - 1);
        }
        let (year, month) = match self.month {
            1 => (self.year - 1, 12),
            m => (self.year, m - 1),
        };
        Self::new(year, month, days_in(year, month))
    }

    fn minguo(self) -> u16 {
        self.year - MINGUO_OFFSET
    }

    /// 2026/12/25
    fn slashes(self) -> String {
        format!("{}/{:02}/{:02}", self.year, self.month, self.day)
    }

    /// 115/12/25
    fn minguo_slashes(self) -> String {
        format!("{}/{:02}/{:02}", self.minguo(), self.month, self.day)
    }

    /// 民國115年12月25日
    fn minguo_words(self) -> String {
        format!("民國{}年{}月{}日", self.minguo(), self.month, self.day)
    }

    /// 2026年12月25日
    fn words(self) -> String {
        format!("{}年{}月{}日", self.year, self.month, self.day)
    }
}

fn days_in(year: u16, month: u8) -> u8 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// `word` 說的是哪一天的日期，三種寫法；不是「今天」「明天」「昨天」時是空的。
pub(crate) fn named_day(word: &str, today: Date) -> Vec<String> {
    let date = match word {
        "今天" => Some(today),
        "明天" => today.next(),
        "昨天" => today.previous(),
        _ => None,
    };
    date.map_or_else(Vec::new, |d| {
        vec![d.slashes(), d.minguo_words(), d.minguo_slashes()]
    })
}

/// `text` 是西元或民國的年份或日期時，換成另一種紀年與其他寫法；不是時是空的。
///
/// 認得「2026年」「民國115年」，後面可以接月日；以及「2026/12/25」「115/12/25」。
pub(crate) fn forms(text: &str) -> Vec<String> {
    let forms = slashed(text).or_else(|| written(text));
    distinct(text, forms.unwrap_or_default())
}

fn slashed(text: &str) -> Option<Vec<String>> {
    let mut parts = text.split('/');
    let (year, month, day) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let (month, day) = (number(month, 1..=2)?, number(day, 1..=2)?);
    let date = |year| Date::new(year, month as u8, day as u8);
    if let Some(year) = number(year, 4..=4) {
        let d = date(year)?;
        return Some(vec![d.minguo_words(), d.minguo_slashes(), d.words()]);
    }
    // 兩位數的年份分不出是民國還是西元，也可能是日/月/年。
    let d = date(number(year, 3..=3)? + MINGUO_OFFSET)?;
    Some(vec![d.slashes(), d.words(), d.minguo_words()])
}

fn written(text: &str) -> Option<Vec<String>> {
    let (year, rest) = text.split_once('年')?;
    let minguo = ["中華民國", "民國"]
        .iter()
        .find_map(|era| year.strip_prefix(era));
    let year = match minguo {
        Some(year) => number(year, 1..=3)?.checked_add(MINGUO_OFFSET)?,
        None => number(year.strip_prefix("西元").unwrap_or(year), 4..=4)?,
    };
    let (month, day) = month_and_day(rest)?;
    // 只寫年或年月時，拿一定存在的 1 日來檢查。
    let date = Date::new(year, month.unwrap_or(1), day.unwrap_or(1))?;
    let mut forms = Vec::new();
    if minguo.is_some() {
        forms.push(format!("{year}年{rest}"));
    } else {
        forms.push(format!("民國{}年{rest}", date.minguo()));
    }
    if day.is_some() {
        forms.extend(match minguo {
            Some(_) => [date.slashes(), date.minguo_slashes()],
            None => [date.minguo_slashes(), date.slashes()],
        });
    }
    let tail = |write: fn(u16) -> String| {
        let part = |n: Option<u8>, unit| n.map_or(String::new(), |n| write(n.into()) + unit);
        part(month, "月") + &part(day, "日")
    };
    let (plain, formal) = if minguo.is_some() {
        let year = date.minguo();
        let era = |year: String| format!("民國{year}");
        (era(spoken_number(year)), era(formal_number(year)))
    } else {
        number_digits(year)
    };
    forms.push(format!("{plain}年{}", tail(spoken_number)));
    forms.push(format!("{formal}年{}", tail(formal_number)));
    Some(forms)
}

/// 「年」後面的部分：沒有、「12月」或「12月25日」。
fn month_and_day(rest: &str) -> Option<(Option<u8>, Option<u8>)> {
    if rest.is_empty() {
        return Some((None, None));
    }
    let (month, rest) = rest.split_once('月')?;
    let month = number(month, 1..=2)? as u8;
    if rest.is_empty() {
        return Some((Some(month), None));
    }
    let day = number(rest.strip_suffix('日')?, 1..=2)? as u8;
    Some((Some(month), Some(day)))
}

/// 位數在 `len` 之內的半形數字。
fn number(text: &str, len: std::ops::RangeInclusive<usize>) -> Option<u16> {
    let digits = len.contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| text.parse().ok())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(year: u16, month: u8, day: u8) -> Date {
        Date::new(year, month, day).unwrap()
    }

    #[test]
    fn named_days_cross_months_and_years() {
        let first = |word, today| named_day(word, today).remove(0);
        for (today, yesterday, tomorrow) in [
            (date(2026, 12, 31), "2026/12/30", "2027/01/01"),
            (date(2027, 1, 1), "2026/12/31", "2027/01/02"),
            (date(2028, 2, 28), "2028/02/27", "2028/02/29"),
            (date(2028, 3, 1), "2028/02/29", "2028/03/02"),
            (date(2026, 3, 1), "2026/02/28", "2026/03/02"),
            (date(2100, 2, 28), "2100/02/27", "2100/03/01"),
        ] {
            assert_eq!(first("昨天", today), yesterday);
            assert_eq!(first("明天", today), tomorrow);
        }
        assert!(named_day("明天", date(9999, 12, 31)).is_empty());
        assert!(named_day("昨天", date(1912, 1, 1)).is_empty());
        assert!(named_day("後天", date(2026, 12, 25)).is_empty());
    }

    #[test]
    fn days_that_do_not_exist_are_refused() {
        for (year, month, day) in [
            (2026, 2, 29),
            (2026, 0, 1),
            (2026, 13, 1),
            (2026, 4, 31),
            (2026, 1, 0),
            (1911, 12, 31),
            (10000, 1, 1),
        ] {
            assert_eq!(Date::new(year, month, day), None);
        }
    }

    #[test]
    fn years_convert_both_ways() {
        assert_eq!(forms("2026年"), ["民國115年", "二〇二六年", "貳零貳陸年"]);
        assert_eq!(
            forms("民國115年"),
            ["2026年", "民國一百一十五年", "民國壹佰壹拾伍年"]
        );
        assert_eq!(forms("中華民國115年")[0], "2026年");
        assert_eq!(forms("西元2026年")[0], "民國115年");
        assert_eq!(forms("1912年")[0], "民國1年");
        assert_eq!(forms("民國1年")[0], "1912年");
        assert_eq!(forms("2026年12月")[0], "民國115年12月");
    }

    #[test]
    fn whole_dates_convert_too() {
        assert_eq!(
            forms("2026年12月25日"),
            [
                "民國115年12月25日",
                "115/12/25",
                "2026/12/25",
                "二〇二六年十二月二十五日",
                "貳零貳陸年壹拾貳月貳拾伍日"
            ]
        );
        assert_eq!(
            forms("民國115年12月25日")[..3],
            ["2026年12月25日", "2026/12/25", "115/12/25"]
        );
        assert_eq!(
            forms("2026/12/25"),
            ["民國115年12月25日", "115/12/25", "2026年12月25日"]
        );
        assert_eq!(
            forms("115/12/25"),
            ["2026/12/25", "2026年12月25日", "民國115年12月25日"]
        );
        assert_eq!(forms("2026/1/5")[1], "115/01/05");
    }

    #[test]
    fn other_text_is_not_a_date() {
        for text in [
            "",
            "年",
            "2026",
            "26年",
            "1911年",
            "民國0年",
            "民國9999年",
            "民國年",
            "2026年底",
            "2026年13月",
            "2026年2月30日",
            "2026/02/30",
            "2026/12",
            "25/12/26",
            "2026/12/25/1",
            "+026年",
            "今年",
        ] {
            assert!(forms(text).is_empty(), "{text}: {:?}", forms(text));
        }
    }
}
