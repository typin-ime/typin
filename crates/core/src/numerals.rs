//! 數字的各種寫法：國字大寫、國字小寫、千分位、逐位與全形。

/// 國字的兩套寫法。
struct Style {
    digits: [char; 10],
    /// 十、百、千。
    tens: [char; 3],
    /// 開頭的「一十」要不要省略成「十」；大寫不省，免得被人加字。
    short_ten: bool,
}

const FORMAL: Style = Style {
    digits: ['零', '壹', '貳', '參', '肆', '伍', '陸', '柒', '捌', '玖'],
    tens: ['拾', '佰', '仟'],
    short_ten: false,
};
const PLAIN: Style = Style {
    digits: ['零', '一', '二', '三', '四', '五', '六', '七', '八', '九'],
    tens: ['十', '百', '千'],
    short_ten: true,
};
/// 每四位一節的單位。
const GROUPS: [&str; 4] = ["", "萬", "億", "兆"];
/// 念得出來的最大位數；更長的（卡號、序號）只有逐位的寫法。
const MAX_VALUE_DIGITS: usize = 4 * GROUPS.len();

/// `text` 是一個整數時，它的其他寫法，常用的在前；不是時是空的。可以是全形，也可以有千分位。
pub(crate) fn forms(text: &str) -> Vec<String> {
    let Some(digits) = parse(text) else {
        return Vec::new();
    };
    let plain: String = digits.iter().map(|&d| char::from(b'0' + d)).collect();
    let mut forms = Vec::new();
    // 0 開頭的是電話、編號這類，不是一個數量。
    let quantity = digits.len() == 1 || digits[0] != 0;
    if quantity && digits.len() <= MAX_VALUE_DIGITS {
        forms.extend([formal(&digits), spoken(&digits), grouped(&plain)]);
    } else {
        forms.push(one_by_one(&digits, &FORMAL.digits));
    }
    forms.push(plain_digits(&digits));
    forms.push(plain.chars().map(fullwidth).collect());
    forms.push(plain);
    distinct(text, forms)
}

/// 去掉重複的與和 `original` 相同的，順序不變。
pub(crate) fn distinct(original: &str, forms: Vec<String>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for form in forms {
        if form != original && !kept.contains(&form) {
            kept.push(form);
        }
    }
    kept
}

/// 半形或全形數字的值。
fn digit(c: char) -> Option<u8> {
    let zero = if c.is_ascii() { '0' } else { '０' };
    let value = u32::from(c).checked_sub(u32::from(zero))?;
    u8::try_from(value).ok().filter(|&v| v < 10)
}

/// 每一位的值，高位在前。逗號只能是正確的千分位。
fn parse(text: &str) -> Option<Vec<u8>> {
    let groups: Vec<&str> = text.split([',', '，']).collect();
    if groups.len() > 1 {
        let size = |g: &str| g.chars().count();
        if !(1..=3).contains(&size(groups[0])) || groups[1..].iter().any(|g| size(g) != 3) {
            return None;
        }
    }
    let digits: Option<Vec<u8>> = groups.iter().flat_map(|g| g.chars()).map(digit).collect();
    digits.filter(|d| !d.is_empty())
}

fn fullwidth(digit: char) -> char {
    char::from_u32(u32::from(digit) - u32::from('0') + u32::from('０')).unwrap_or(digit)
}

fn grouped(plain: &str) -> String {
    let mut out = String::new();
    for (i, c) in plain.chars().enumerate() {
        if i > 0 && (plain.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn one_by_one(digits: &[u8], names: &[char; 10]) -> String {
    digits.iter().map(|&d| names[usize::from(d)]).collect()
}

/// 逐位的小寫，零寫成「〇」：二〇二六。
fn plain_digits(digits: &[u8]) -> String {
    one_by_one(digits, &PLAIN.digits).replace('零', "〇")
}

/// 國字大寫：壹仟貳佰參拾肆。最多 [`MAX_VALUE_DIGITS`] 位。
fn formal(digits: &[u8]) -> String {
    value(digits, &FORMAL)
}

/// 國字小寫：一千二百三十四。
fn spoken(digits: &[u8]) -> String {
    value(digits, &PLAIN)
}

fn value(digits: &[u8], style: &Style) -> String {
    let mut out = String::new();
    // 跳過了零，下一個不是零的數字前面要補一個「零」。
    let mut skipped = false;
    for (i, &d) in digits.iter().enumerate() {
        let place = digits.len() - 1 - i;
        let (group, within) = (place / 4, place % 4);
        if d == 0 {
            skipped = true;
        } else {
            if skipped && !out.is_empty() {
                out.push(style.digits[0]);
            }
            skipped = false;
            if !(style.short_ten && out.is_empty() && d == 1 && within == 1) {
                out.push(style.digits[usize::from(d)]);
            }
            if within > 0 {
                out.push(style.tens[within - 1]);
            }
        }
        if within == 0 {
            let start = (i + 1).saturating_sub(4);
            if digits[start..=i].iter().any(|&d| d != 0) {
                out.push_str(GROUPS[group]);
                // 這一節結尾的零不念出來：十萬五千，不是十萬零五千。
                skipped = false;
            }
        }
    }
    if out.is_empty() {
        out.push(style.digits[0]);
    }
    out
}

/// `number` 的各位數。
fn digits_of(number: u16) -> Vec<u8> {
    number.to_string().bytes().map(|b| b - b'0').collect()
}

/// 國字小寫，給日期用。
pub(crate) fn spoken_number(number: u16) -> String {
    spoken(&digits_of(number))
}

/// 國字大寫，給日期用。
pub(crate) fn formal_number(number: u16) -> String {
    formal(&digits_of(number))
}

/// 逐位的小寫與大寫：二〇二六、貳零貳陸。
pub(crate) fn number_digits(number: u16) -> (String, String) {
    let digits = digits_of(number);
    (plain_digits(&digits), one_by_one(&digits, &FORMAL.digits))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zeros_and_large_units_are_written_the_way_people_read_them() {
        for (number, formal_text, spoken_text) in [
            ("0", "零", "零"),
            ("5", "伍", "五"),
            ("10", "壹拾", "十"),
            ("15", "壹拾伍", "十五"),
            ("110", "壹佰壹拾", "一百一十"),
            ("101", "壹佰零壹", "一百零一"),
            ("1000", "壹仟", "一千"),
            ("1001", "壹仟零壹", "一千零一"),
            ("1010", "壹仟零壹拾", "一千零一十"),
            ("10000", "壹萬", "一萬"),
            ("10500", "壹萬零伍佰", "一萬零五百"),
            ("100000", "壹拾萬", "十萬"),
            ("105000", "壹拾萬伍仟", "十萬五千"),
            ("1000010", "壹佰萬零壹拾", "一百萬零一十"),
            ("10010000", "壹仟零壹萬", "一千零一萬"),
            ("100000000", "壹億", "一億"),
            ("100010000", "壹億零壹萬", "一億零一萬"),
            ("100000001", "壹億零壹", "一億零一"),
            ("120000500", "壹億貳仟萬零伍佰", "一億二千萬零五百"),
            (
                "1234567890",
                "壹拾貳億參仟肆佰伍拾陸萬柒仟捌佰玖拾",
                "十二億三千四百五十六萬七千八百九十",
            ),
            ("1000000000000", "壹兆", "一兆"),
            ("1000000010000", "壹兆零壹萬", "一兆零一萬"),
        ] {
            let digits = parse(number).unwrap();
            assert_eq!(formal(&digits), formal_text, "{number}");
            assert_eq!(spoken(&digits), spoken_text, "{number}");
        }
    }

    #[test]
    fn a_number_offers_its_other_forms() {
        assert_eq!(
            forms("1234"),
            [
                "壹仟貳佰參拾肆",
                "一千二百三十四",
                "1,234",
                "一二三四",
                "１２３４"
            ]
        );
        // 原樣不重複列，去掉千分位的寫法排最後。
        assert_eq!(
            forms("1,234"),
            [
                "壹仟貳佰參拾肆",
                "一千二百三十四",
                "一二三四",
                "１２３４",
                "1234"
            ]
        );
        assert_eq!(forms("１２"), ["壹拾貳", "十二", "12", "一二"]);
        assert_eq!(forms("7"), ["柒", "七", "７"]);
    }

    #[test]
    fn numbers_that_are_not_quantities_are_only_written_digit_by_digit() {
        assert_eq!(
            forms("0912"),
            ["零玖壹貳", "〇九一二", "０９１２"],
            "phone numbers"
        );
        assert_eq!(forms(&"9".repeat(16)).len(), 5);
        assert_eq!(forms(&"9".repeat(17)).len(), 3);
    }

    #[test]
    fn other_text_is_not_a_number() {
        for text in [
            "", ",", "12,34", "1234,567", "1,23", "12.5", "-3", "12a", "一",
        ] {
            assert!(forms(text).is_empty(), "{text:?}");
        }
    }
}
