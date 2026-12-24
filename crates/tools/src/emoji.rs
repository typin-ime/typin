//! 由 Unicode 的資料產生表情符號的中文關鍵字檔 `data/emoji.txt`。
//!
//! - 中文名稱與關鍵字：CLDR 的 `common/annotations/zh_Hant.xml`
//! - 哪些表情、完整的寫法（含 U+FE0F）、出現的版本：`emoji-test.txt`

use std::collections::HashMap;
use std::fmt::Write as _;

use ime_core::is_han;

/// 一個表情符號。
#[derive(Debug, PartialEq, Eq)]
pub struct Emoji {
    pub text: String,
    pub name: String,
    pub keywords: Vec<String>,
}

/// 產生時的統計。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// CLDR 沒有中文名稱或關鍵字的。
    pub unnamed: Vec<String>,
}

/// CLDR 裡一個表情的名稱與關鍵字。
#[derive(Debug, Default)]
struct Annotation {
    name: String,
    keywords: Vec<String>,
}

/// 由 CLDR 的 `zh_Hant.xml` 與 Unicode 的 `emoji-test.txt` 取出表情，照 Unicode 的順序。
pub fn build(annotations: &str, emoji_test: &str) -> (Vec<Emoji>, Report) {
    let annotations = parse_annotations(annotations);
    let mut report = Report::default();
    let mut emoji = Vec::new();
    for text in base_emoji(emoji_test) {
        // CLDR 的寫法不含 U+FE0F。
        let bare: String = text.chars().filter(|&c| c != '\u{fe0f}').collect();
        let Some(found) = annotations.get(&bare).filter(|a| !a.name.is_empty()) else {
            report.unnamed.push(text);
            continue;
        };
        let mut keywords: Vec<String> = Vec::new();
        for keyword in found.keywords.iter().chain([&found.name]) {
            // 關鍵字是從候選字詞來的：不全是漢字的打不出來。
            if keyword.chars().all(is_han) && !keywords.contains(keyword) {
                keywords.push(keyword.clone());
            }
        }
        if keywords.is_empty() {
            report.unnamed.push(text);
            continue;
        }
        emoji.push(Emoji {
            text,
            name: found.name.clone(),
            keywords,
        });
    }
    (emoji, report)
}

/// 資料檔內容，格式見 `ime_core::EmojiTable`。
pub fn to_text(emoji: &[Emoji], cldr: &str) -> String {
    let mut out = format!(
        "# 表情符號的中文名稱與關鍵字，由 ime-tools build-emoji 產生，不要手改\n\
         # 格式：<表情><Tab><名稱><Tab><以空白分隔的關鍵字>\n\
         # 來源：Unicode CLDR {cldr}（Unicode License V3，詳見 data/emoji.NOTICE.txt）\n"
    );
    for e in emoji {
        writeln!(out, "{}\t{}\t{}", e.text, e.name, e.keywords.join(" ")).unwrap();
    }
    out
}

/// 取出 `<annotation cp="…">a | b</annotation>` 與 `type="tts"` 的名稱。
fn parse_annotations(xml: &str) -> HashMap<String, Annotation> {
    let mut found: HashMap<String, Annotation> = HashMap::new();
    for element in xml.split("<annotation ").skip(1) {
        let Some((attributes, rest)) = element.split_once('>') else {
            continue;
        };
        let Some((text, _)) = rest.split_once("</annotation>") else {
            continue;
        };
        let Some(cp) = attributes
            .split_once("cp=\"")
            .and_then(|(_, rest)| rest.split_once('"'))
        else {
            continue;
        };
        let entry = found.entry(unescape(cp.0)).or_default();
        let text = unescape(text);
        if attributes.contains("type=\"tts\"") {
            entry.name = text.trim().to_owned();
        } else {
            entry.keywords = text.split('|').map(|k| k.trim().to_owned()).collect();
        }
    }
    found
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// 要收的表情，照檔案的順序：每種只收基本的樣子（不收膚色與男女的變體），
/// 也不收國旗與地區旗幟（Windows 畫不出來，只會看到兩個字母）。
fn base_emoji(emoji_test: &str) -> Vec<String> {
    let mut subgroup = "";
    let mut all = Vec::new();
    for line in emoji_test.lines() {
        if let Some(name) = line.strip_prefix("# subgroup:") {
            subgroup = name.trim();
            continue;
        }
        let Some((codes, status)) = line.split_once(';') else {
            continue;
        };
        if line.starts_with('#')
            || !status.trim_start().starts_with("fully-qualified")
            || matches!(subgroup, "country-flag" | "subdivision-flag")
        {
            continue;
        }
        let text: Option<String> = codes
            .split_whitespace()
            .map(|c| u32::from_str_radix(c, 16).ok().and_then(char::from_u32))
            .collect();
        all.extend(text);
    }
    all.retain(|text| !is_variant(text));
    all
}

/// 膚色，或是職業、動作、家庭的男女版本。
fn is_variant(text: &str) -> bool {
    let skin_tone = |c| matches!(c, '\u{1f3fb}'..='\u{1f3ff}');
    let parts: Vec<&str> = text.split('\u{200d}').collect();
    let gendered =
        |part: &str| matches!(part.trim_end_matches('\u{fe0f}'), "♀" | "♂" | "👨" | "👩");
    text.contains(skin_tone) || (parts.len() > 1 && parts.iter().any(|p| gendered(p)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<annotations>
        <annotation cp="😂">哭笑不得 | 大笑 | LOL | 笑到 哭</annotation>
        <annotation cp="😂" type="tts">笑到流淚</annotation>
        <annotation cp="❤">心 | &lt;3 | 愛心</annotation>
        <annotation cp="❤" type="tts">紅心</annotation>
        <annotation cp="🧑‍🍳">廚師</annotation>
        <annotation cp="🧑‍🍳" type="tts">廚師</annotation>
        <annotation cp="🇹🇼" type="tts">旗子</annotation>
    </annotations>"#;
    const TEST: &str = "\
# group: Smileys & Emotion
# subgroup: face-smiling
1F602 ; fully-qualified     # 😂 E0.6 face with tears of joy
2764 FE0F ; fully-qualified     # ❤️ E0.6 red heart
2764 ; unqualified     # ❤ E0.6 red heart
1FAE8 ; fully-qualified     # 🫨 E15.0 shaking face
# subgroup: person-role
1F9D1 200D 1F373 ; fully-qualified     # 🧑‍🍳 E12.1 cook
1F9D1 1F3FB 200D 1F373 ; fully-qualified     # 🧑🏻‍🍳 E12.1 cook: light skin tone
1F468 200D 1F373 ; fully-qualified     # 👨‍🍳 E4.0 man cook
# subgroup: country-flag
1F1F9 1F1FC ; fully-qualified     # 🇹🇼 E2.0 flag: Taiwan
";

    #[test]
    fn keeps_base_emoji_with_typeable_keywords() {
        let (emoji, report) = build(XML, TEST);
        assert_eq!(
            to_text(&emoji, "48").lines().skip(3).collect::<Vec<_>>(),
            [
                "😂\t笑到流淚\t哭笑不得 大笑 笑到流淚",
                "❤\u{fe0f}\t紅心\t心 愛心 紅心",
                "🧑\u{200d}🍳\t廚師\t廚師",
            ]
        );
        assert_eq!(report.unnamed, ["🫨"]);
    }
}
