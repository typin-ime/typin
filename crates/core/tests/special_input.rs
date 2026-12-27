//! 特殊輸入（Seam A）：表情符號與顏文字、快速片語、數字與日期、字形偏好。餵按鍵、看效果。

use std::sync::Arc;

use ime_core::{
    BaseDict, CandidateLayout, CandidateList, CannotReconvert, Composer, Date, DictBuilder, Effect,
    EmojiTable, GlyphTable, Key, KeyEvent, MemoryUserDict, Notice, Preedit, QuickPhrases, Reranker,
    Syllable, SymbolTable, Variant,
};

const EMOJI: &str = "\
# 註解
😀\t笑臉\t笑臉 微笑
😂\t感動\t大笑 好笑
🤣\t笑翻了\t笑 捧腹
😭\t哭\t哭 大哭
❤️\t愛心\t愛心
";
const PICKS: &str = "\
笑 哈哈\t😂\t(≧▽≦)\tXD
校\t🏫
";

fn dict_bytes() -> Vec<u8> {
    let mut b = DictBuilder::new();
    for (text, zhuyin, score) in [
        ("好", "ㄏㄠˇ", -2.4),
        ("笑", "ㄒㄧㄠˋ", -2.5),
        ("校", "ㄒㄧㄠˋ", -3.0),
        ("效", "ㄒㄧㄠˋ", -3.2),
        ("好笑", "ㄏㄠˇ ㄒㄧㄠˋ", -4.0),
        ("地", "ㄉㄧˋ", -2.5),
        ("第", "ㄉㄧˋ", -2.6),
        ("址", "ㄓˇ", -3.5),
        ("只", "ㄓˇ", -3.0),
        ("地址", "ㄉㄧˋ ㄓˇ", -4.0),
        ("我", "ㄨㄛˇ", -2.0),
        ("家", "ㄐㄧㄚ", -2.5),
        ("今天", "ㄐㄧㄣ ㄊㄧㄢ", -3.0),
        ("金天", "ㄐㄧㄣ ㄊㄧㄢ", -6.0),
        ("明天", "ㄇㄧㄥˊ ㄊㄧㄢ", -3.0),
        ("昨天", "ㄗㄨㄛˊ ㄊㄧㄢ", -3.0),
        ("天", "ㄊㄧㄢ", -2.8),
        ("年", "ㄋㄧㄢˊ", -2.8),
    ] {
        let syllables: Vec<Syllable> = zhuyin
            .split_whitespace()
            .map(|s| s.parse().unwrap())
            .collect();
        b.add_phrase(text, &syllables, score, Variant::Primary);
    }
    b.build()
}

const XIAO: &str = "vul4";
const HAO: &str = "cl3";
const DIZHI: &str = "2u453";

fn composer(bytes: &[u8]) -> Composer<BaseDict<'_>> {
    let symbols = SymbolTable::parse("箭頭\t→\t→ ←\n").unwrap();
    let mut c = Composer::with_symbols(BaseDict::from_bytes(bytes).unwrap(), Arc::new(symbols));
    c.set_emoji(Arc::new(EmojiTable::parse(EMOJI, PICKS).unwrap()));
    c
}

fn with_phrases<'a>(bytes: &'a [u8], phrases: &str) -> Composer<BaseDict<'a>> {
    let mut c = composer(bytes);
    c.set_quick_phrases(Arc::new(QuickPhrases::parse(phrases)));
    c
}

fn press(c: &mut Composer<BaseDict<'_>>, keys: &str) -> Vec<Effect> {
    let mut last = Vec::new();
    for k in keys.chars() {
        last = c.key(if k == ' ' { Key::Space } else { Key::Char(k) });
    }
    last
}

fn english(c: &mut Composer<BaseDict<'_>>, keys: &str) {
    for k in keys.chars() {
        c.key(KeyEvent {
            english: true,
            ..KeyEvent::plain(Key::Char(k))
        });
    }
}

fn list(effects: &[Effect]) -> &CandidateList {
    let found = effects.iter().find_map(|e| match e {
        Effect::Candidates(c) => Some(c),
        _ => None,
    });
    found.expect("the candidate window is open")
}

fn preedit(effects: &[Effect]) -> &Preedit {
    let found = effects.iter().find_map(|e| match e {
        Effect::Preedit(p) => Some(p),
        _ => None,
    });
    found.expect("every handled key returns a preedit snapshot")
}

fn texts(list: &CandidateList) -> Vec<&str> {
    list.items.iter().map(|c| c.text.as_str()).collect()
}

fn committed(effects: &[Effect]) -> String {
    let commits = effects.iter().filter_map(|e| match e {
        Effect::Commit(t) => Some(t.as_str()),
        _ => None,
    });
    commits.collect()
}

#[test]
fn backtick_finds_emoji_and_kaomoji_for_the_word_and_replaces_it() {
    let bytes = dict_bytes();
    let mut c = composer(&bytes);
    press(&mut c, &format!("{HAO}{HAO}{XIAO}"));
    let words = c.key(Key::Down);
    // 一般候選裡沒有表情（D11）。
    assert_eq!(texts(list(&words)), ["好笑", "校", "效", "笑"]);

    // 選「好笑」時找「好笑」；移到「笑」再按，找的是「笑」。
    let effects = c.key(Key::Char('`'));
    assert_eq!(
        list(&effects).layout,
        CandidateLayout::EmojiGrid {
            title: "「好笑」的表情".into()
        }
    );
    c.key(Key::Esc);
    for _ in 0..3 {
        c.key(Key::Right);
    }
    let effects = c.key(Key::Char('`'));
    let found = list(&effects);
    assert_eq!(
        found.layout,
        CandidateLayout::EmojiGrid {
            title: "「笑」的表情".into()
        }
    );
    // 精選在前，再來是關鍵字相同的，最後是關鍵字開頭或結尾相同的。
    assert_eq!(texts(found), ["😂", "(≧▽≦)", "XD", "🤣", "😀"]);
    // 螢幕報讀用的名稱；顏文字沒有名稱，用序號。
    let names: Vec<&str> = found.items.iter().map(|c| c.hint.as_str()).collect();
    assert_eq!(names, ["感動", "顏文字 1", "顏文字 2", "笑翻了", "笑臉"]);

    let effects = c.key(Key::Char('2'));
    assert!(effects.contains(&Effect::HideCandidates));
    assert_eq!(preedit(&effects).text(), "好好(≧▽≦)");
    assert_eq!(committed(&c.key(Key::Enter)), "好好(≧▽≦)");
}

#[test]
fn esc_returns_from_emoji_to_the_same_candidates() {
    let bytes = dict_bytes();
    let mut c = composer(&bytes);
    press(&mut c, XIAO);
    c.key(Key::Down);
    let before = c.key(Key::Right);
    c.key(Key::Char('`'));
    let effects = c.key(Key::Esc);
    assert!(!effects.contains(&Effect::HideCandidates));
    assert_eq!(effects, before);
    assert_eq!(list(&effects).selected, 1);
}

#[test]
fn backtick_falls_back_to_the_word_on_screen_then_to_the_symbol_table() {
    let bytes = dict_bytes();
    let mut c = composer(&bytes);
    // 選到的「效」沒有表情：找畫面上的「笑」。
    press(&mut c, XIAO);
    c.key(Key::Down);
    c.key(Key::Right);
    c.key(Key::Right);
    let effects = c.key(Key::Char('`'));
    assert_eq!(texts(list(&effects))[0], "😂");
    // 在表情層再按一次就是平常的符號表。
    let effects = c.key(Key::Char('`'));
    assert_eq!(list(&effects).layout, CandidateLayout::SymbolCategories);

    // 沒有表情的詞，` 和以前一樣打開符號表；表情關掉時也是。
    let mut c = composer(&bytes);
    press(&mut c, DIZHI);
    c.key(Key::Down);
    let effects = c.key(Key::Char('`'));
    assert_eq!(list(&effects).layout, CandidateLayout::SymbolCategories);
    let mut c = composer(&bytes);
    c.set_emoji(Arc::default());
    press(&mut c, XIAO);
    c.key(Key::Down);
    let effects = c.key(Key::Char('`'));
    assert_eq!(list(&effects).layout, CandidateLayout::SymbolCategories);
}

#[test]
fn a_chosen_emoji_behaves_as_one_character() {
    let bytes = dict_bytes();
    let mut c = composer(&bytes);
    // 「好笑」兩個音節換成一個 😂。
    press(&mut c, &format!("ji3{HAO}{XIAO}"));
    c.key(Key::Down);
    c.key(Key::Char('`'));
    let effects = c.key(Key::Char('1'));
    assert_eq!(preedit(&effects).text(), "我😂");
    assert_eq!(preedit(&effects).cursor, 3);

    // 方向鍵一次跨過它，插入的字在它旁邊。
    assert_eq!(preedit(&c.key(Key::Left)).cursor, 1);
    assert_eq!(preedit(&c.key(Key::Right)).cursor, 3);
    assert_eq!(preedit(&press(&mut c, "ji3")).text(), "我😂我");
    // 再打開候選可以換回字。
    c.key(Key::Left);
    c.key(Key::Left);
    assert_eq!(texts(list(&c.key(Key::Down)))[0], "好笑");
    assert_eq!(preedit(&c.key(Key::Char('1'))).text(), "我好笑我");

    // Backspace 與 Delete 各刪掉整個。
    for (keys, erase) in [
        (&[][..], Key::Backspace),
        (&[Key::Home, Key::Right][..], Key::Delete),
    ] {
        let mut c = composer(&bytes);
        press(&mut c, &format!("ji3{HAO}{XIAO}"));
        c.key(Key::Down);
        c.key(Key::Char('`'));
        c.key(Key::Char('1'));
        for &k in keys {
            c.key(k);
        }
        assert_eq!(preedit(&c.key(erase)).text(), "我");
    }
}

/// 記下看到的候選句。
#[derive(Debug, Default)]
struct Seen(std::sync::Mutex<Vec<String>>);

impl Reranker for Seen {
    fn n_best(&self) -> usize {
        5
    }

    fn rerank(&self, _: &str, candidates: &[ime_core::decoder::Hypothesis]) -> Option<usize> {
        *self.0.lock().unwrap() = candidates.iter().map(|h| h.text()).collect();
        None
    }
}

#[test]
fn ranking_and_learning_never_see_the_replacement() {
    let bytes = dict_bytes();
    let seen = Arc::new(Seen::default());
    let user = Arc::new(MemoryUserDict::new());
    let mut c = with_phrases(&bytes, "地址 110 臺北市信義區市府路 1 號\n")
        .with_reranker(seen.clone())
        .with_user_dict(user.clone());
    press(&mut c, DIZHI);
    c.key(Key::Down);
    c.key(Key::Char('2'));
    press(&mut c, HAO);
    press(&mut c, XIAO);
    let sentences = seen.0.lock().unwrap().clone();
    assert!(!sentences.is_empty());
    assert!(
        sentences.iter().all(|s| s.starts_with("地址")),
        "{sentences:?}"
    );
    assert_eq!(
        committed(&c.key(Key::Enter)),
        "110 臺北市信義區市府路 1 號好笑"
    );
    // 換過的詞沒有被當成選字學起來。
    c.key(Key::Esc);
    press(&mut c, DIZHI);
    assert_eq!(preedit(&press(&mut c, HAO)).text(), "地址好");
}

#[test]
fn a_quick_phrase_is_offered_second_and_expands() {
    let bytes = dict_bytes();
    let phrases = "\
# 快速片語
地址 110 臺北市信義區市府路 1 號 5 樓
地址\t第二個
地址 第三個
地址 第四個
校 不是畫面上的字
";
    let mut c = with_phrases(&bytes, phrases);
    press(&mut c, &format!("ji3{DIZHI}"));
    let effects = c.key(Key::Down);
    // 永遠不是首選，最多三個，其他候選往後順延。
    assert_eq!(
        texts(list(&effects)),
        [
            "地址",
            "110 臺北市信義區市府路 1 號 5 樓",
            "第二個",
            "第三個",
            "只",
            "址"
        ]
    );
    let effects = c.key(Key::Char('2'));
    assert_eq!(
        preedit(&effects).text(),
        "我110 臺北市信義區市府路 1 號 5 樓"
    );
    assert_eq!(
        committed(&c.key(Key::Enter)),
        "我110 臺北市信義區市府路 1 號 5 樓"
    );

    // 只有畫面上的字才算；同音的「校」不算。
    press(&mut c, XIAO);
    assert_eq!(texts(list(&c.key(Key::Down))), ["笑", "校", "效"]);
}

#[test]
fn keywords_can_span_words_or_be_english() {
    let bytes = dict_bytes();
    // 「我家」不在詞庫裡，是兩個詞。
    let mut c = with_phrases(&bytes, "我家 市府路 1 號\naddr 110 臺北市\n");
    press(&mut c, "ji3ru8 ");
    assert_eq!(texts(list(&c.key(Key::Down)))[1], "市府路 1 號");
    assert_eq!(preedit(&c.key(Key::Char('2'))).text(), "市府路 1 號");
    english(&mut c, "Addr");
    assert_eq!(texts(list(&c.key(Key::Down))), ["r", "110 臺北市"]);
    assert_eq!(
        preedit(&c.key(Key::Char('2'))).text(),
        "市府路 1 號110 臺北市"
    );
    assert_eq!(committed(&c.key(Key::Enter)), "市府路 1 號110 臺北市");

    // 英文換成表情或片語之後刪掉，整個英文詞都不見。
    press(&mut c, "ji3");
    english(&mut c, "addr");
    c.key(Key::Down);
    c.key(Key::Char('2'));
    assert_eq!(preedit(&c.key(Key::Backspace)).text(), "我");
}

#[test]
fn a_keyword_inside_a_longer_word_does_not_count() {
    let bytes = dict_bytes();
    let mut c = with_phrases(&bytes, "笑 哈哈哈\n");
    press(&mut c, &format!("{HAO}{XIAO}"));
    assert!(!texts(list(&c.key(Key::Down))).contains(&"哈哈哈"));
    c.key(Key::Esc);
    press(&mut c, XIAO);
    assert_eq!(texts(list(&c.key(Key::Down)))[1], "哈哈哈");
}

#[test]
fn rejecting_a_word_does_not_select_its_quick_phrase() {
    let bytes = dict_bytes();
    let mut c = with_phrases(&bytes, "笑 哈哈哈\n").with_user_dict(Arc::new(MemoryUserDict::new()));
    press(&mut c, XIAO);
    c.key(Key::Down);
    let effects = c.key(KeyEvent {
        shift: true,
        ..KeyEvent::plain(Key::Delete)
    });
    let list = list(&effects);
    assert_eq!(list.items[list.selected].text, "校");
}

#[test]
fn a_multi_line_phrase_is_composed_on_one_line_and_sent_as_written() {
    let bytes = dict_bytes();
    let mut c = with_phrases(&bytes, "地址 王小明\\n敬上 C:\\\\新增\n");
    press(&mut c, DIZHI);
    assert_eq!(texts(list(&c.key(Key::Down)))[1], "王小明\n敬上 C:\\新增");
    // 組字區只有一行。
    let effects = c.key(Key::Char('2'));
    assert_eq!(preedit(&effects).text(), "王小明↵敬上 C:\\新增");
    assert_eq!(committed(&c.key(Key::Enter)), "王小明\n敬上 C:\\新增");
}

#[test]
fn sent_replacements_can_be_reconverted() {
    let bytes = dict_bytes();
    let mut c = with_phrases(&bytes, "地址 市府路 1 號\n");
    press(&mut c, DIZHI);
    c.key(Key::Down);
    c.key(Key::Char('2'));
    c.key(Key::Enter);
    let effects = c.reconvert("寄到市府路 1 號");
    assert_eq!(effects[0], Effect::Reclaim("市府路 1 號".into()));
    assert_eq!(preedit(&effects).text(), "市府路 1 號");
    // 原本的文字排第一個，直接確定就不會變。
    assert_eq!(texts(list(&effects)), ["市府路 1 號", "地址", "只", "址"]);
    // 不改了：第一次 Esc 關候選窗，第二次放回原文。
    c.key(Key::Esc);
    assert_eq!(committed(&c.key(Key::Esc)), "市府路 1 號");

    // 表情也一樣，再按 Enter 還是它。
    press(&mut c, XIAO);
    c.key(Key::Down);
    c.key(Key::Char('`'));
    c.key(Key::Char('1'));
    c.key(Key::Enter);
    let effects = c.reconvert("😂");
    assert_eq!(texts(list(&effects))[..2], ["😂", "笑"]);
    c.key(Key::Enter);
    assert_eq!(committed(&c.key(Key::Enter)), "😂");

    // 一整段超過上限而送出前面時，送出的也是換過的字。
    press(&mut c, DIZHI);
    c.key(Key::Down);
    c.key(Key::Char('2'));
    let mut sent = String::new();
    for _ in 0..39 {
        sent += &committed(&press(&mut c, "ji3"));
    }
    assert_eq!(sent, "市府路 1 號");
}

#[test]
fn replacements_are_not_added_as_words_or_rejected() {
    let bytes = dict_bytes();
    let user = Arc::new(MemoryUserDict::new());
    let mut c = with_phrases(&bytes, "地址 市府路 1 號\n").with_user_dict(user.clone());
    press(&mut c, DIZHI);
    let before = c.key(Key::Down);
    c.key(Key::Right);
    let effects = c.key(KeyEvent {
        shift: true,
        ..KeyEvent::plain(Key::Delete)
    });
    assert_eq!(texts(list(&effects)), texts(list(&before)));
    assert!(!effects.iter().any(|e| matches!(e, Effect::Notice(_))));
    c.key(Key::Enter);
    let add = KeyEvent {
        ctrl: true,
        ..KeyEvent::plain(Key::Char('2'))
    };
    assert!(!c.accepts(add), "換過的字不是詞");
}

#[test]
fn bundled_emoji_cover_everyday_words() {
    let table = EmojiTable::parse(
        include_str!("../../../data/emoji.txt"),
        include_str!("../../../data/emoji-picks.txt"),
    )
    .unwrap();
    let first_page = |keyword: &str| -> Vec<String> {
        let found = table.find(keyword);
        found.into_iter().take(10).map(|e| e.text).collect()
    };
    let laugh = first_page("笑");
    for wanted in ["😂", "(≧▽≦)"] {
        assert!(laugh.iter().any(|t| t == wanted), "{wanted}: {laugh:?}");
    }
    for keyword in [
        "哭", "讚", "愛", "生氣", "累", "開心", "謝謝", "加油", "晚安", "貓", "狗", "生日", "咖啡",
        "珍奶", "下雨", "太陽", "月亮", "火", "錢", "拜託", "愛心", "蛋糕",
    ] {
        assert!(!table.find(keyword).is_empty(), "{keyword}");
    }
    // 顏文字與表情都有名稱給螢幕報讀，而且不重複。
    let found = table.find("笑");
    assert!(found.iter().all(|e| !e.name.is_empty()));
    let mut seen = std::collections::HashSet::new();
    assert!(found.iter().all(|e| seen.insert(&e.text)));
}

/// 數字與日期都開著，今天是 2026 年 12 月 25 日。
fn with_dates(bytes: &[u8]) -> Composer<BaseDict<'_>> {
    let mut c = composer(bytes);
    c.set_numerals(true);
    c.set_today(Date::new(2026, 12, 25));
    c
}

const TODAY: &str = "rup wu0 ";

#[test]
fn a_selected_number_can_be_written_in_chinese() {
    let bytes = dict_bytes();
    let mut c = with_dates(&bytes);
    let effects = c.reconvert_selection("金額：", "1234", "元").unwrap();
    assert_eq!(effects[0], Effect::Reclaim("1234".into()));
    assert_eq!(preedit(&effects).text(), "1234");
    let found = list(&effects);
    assert_eq!(
        texts(found),
        [
            "1234",
            "壹仟貳佰參拾肆",
            "一千二百三十四",
            "1,234",
            "一二三四",
            "１２３４"
        ]
    );
    assert_eq!(found.lookup, None);
    // 直接確定就是原樣；選了才會換。
    assert_eq!(preedit(&c.key(Key::Enter)).text(), "1234");
    assert_eq!(texts(list(&c.key(Key::Down)))[1], "壹仟貳佰參拾肆");
    assert_eq!(preedit(&c.key(Key::Char('2'))).text(), "壹仟貳佰參拾肆");
    assert_eq!(committed(&c.key(Key::Enter)), "壹仟貳佰參拾肆");

    // 送出後拿回來，現在的排第一個，第二個是原樣。
    let effects = c.reconvert("金額：壹仟貳佰參拾肆");
    assert_eq!(
        texts(list(&effects)),
        [
            "壹仟貳佰參拾肆",
            "1234",
            "一千二百三十四",
            "1,234",
            "一二三四",
            "１２３４"
        ]
    );
    // 不改了：放回原文。
    c.key(Key::Esc);
    assert_eq!(committed(&c.key(Key::Esc)), "壹仟貳佰參拾肆");
}

#[test]
fn spaces_selected_with_a_number_are_kept() {
    let bytes = dict_bytes();
    let mut c = with_dates(&bytes);
    // 在 Word 點兩下選數字，後面的空白也會選到。
    let effects = c.reconvert_selection("", " 1234 ", "").unwrap();
    assert_eq!(texts(list(&effects))[..2], ["1234", "壹仟貳佰參拾肆"]);
    c.key(Key::Char('2'));
    assert_eq!(committed(&c.key(Key::Enter)), " 壹仟貳佰參拾肆 ");
}

#[test]
fn a_number_longer_than_a_word_is_one_segment() {
    let bytes = dict_bytes();
    let mut c = with_dates(&bytes);
    let effects = c.reconvert_selection("", "9876543210123", "").unwrap();
    assert_eq!(preedit(&effects).segments.len(), 1);
    assert_eq!(
        texts(list(&effects))[1],
        "玖兆捌仟柒佰陸拾伍億肆仟參佰貳拾壹萬零壹佰貳拾參"
    );
    assert_eq!(preedit(&c.key(Key::Char('4'))).text(), "9,876,543,210,123");
    // 一次刪掉整個。
    assert!(preedit(&c.key(Key::Backspace)).is_empty());

    let long = "1".repeat(41);
    assert_eq!(
        c.reconvert_selection("", &long, ""),
        Err(CannotReconvert::TooLong)
    );
}

#[test]
fn a_digit_never_shows_readings() {
    let bytes = dict_bytes();
    let mut c = with_dates(&bytes);
    c.set_reading_lookup(true);
    let effects = c.reconvert_selection("", "7", "").unwrap();
    assert_eq!(texts(list(&effects)), ["7", "柒", "七", "７"]);
    assert_eq!(list(&effects).lookup, None);
}

#[test]
fn years_and_dates_convert_between_calendars() {
    let bytes = dict_bytes();
    let mut c = with_dates(&bytes);
    let effects = c.reconvert_selection("成立於", "2026年", "").unwrap();
    assert_eq!(
        texts(list(&effects)),
        ["2026年", "民國115年", "二〇二六年", "貳零貳陸年"]
    );
    c.key(Key::Char('2'));
    assert_eq!(committed(&c.key(Key::Enter)), "民國115年");

    let effects = c.reconvert_selection("成立於", "民國115年", "").unwrap();
    assert_eq!(texts(list(&effects))[1], "2026年");
    c.key(Key::Char('2'));
    assert_eq!(committed(&c.key(Key::Enter)), "2026年");

    let effects = c.reconvert_selection("", "2026/12/25", "").unwrap();
    assert_eq!(texts(list(&effects))[1], "民國115年12月25日");
}

#[test]
fn named_days_offer_their_date_after_the_first_candidate() {
    let bytes = dict_bytes();
    let mut c = with_dates(&bytes);
    press(&mut c, TODAY);
    assert_eq!(
        texts(list(&c.key(Key::Down))),
        [
            "今天",
            "2026/12/25",
            "民國115年12月25日",
            "115/12/25",
            "金天",
            "天"
        ]
    );
    c.key(Key::Char('3'));
    assert_eq!(committed(&c.key(Key::Enter)), "民國115年12月25日");
    // 拿回來可以換成別的寫法，也可以換回「今天」。
    let effects = c.reconvert("民國115年12月25日");
    assert_eq!(
        texts(list(&effects))[..4],
        ["民國115年12月25日", "今天", "2026/12/25", "115/12/25"]
    );
    c.key(Key::Esc);
    c.key(Key::Esc);

    for (keys, date) in [("au/6wu0 ", "2026/12/26"), ("yji6wu0 ", "2026/12/24")] {
        press(&mut c, keys);
        assert_eq!(texts(list(&c.key(Key::Down)))[1], date);
        c.reset();
    }
}

#[test]
fn your_own_phrase_for_today_comes_before_the_dates() {
    let bytes = dict_bytes();
    let mut c = with_dates(&bytes);
    c.set_quick_phrases(Arc::new(QuickPhrases::parse("今天 115/12/25\n")));
    press(&mut c, TODAY);
    assert_eq!(
        texts(list(&c.key(Key::Down)))[..4],
        ["今天", "115/12/25", "2026/12/25", "民國115年12月25日"]
    );
}

#[test]
fn numbers_and_dates_can_be_turned_off_separately() {
    let bytes = dict_bytes();
    let mut c = with_dates(&bytes);
    c.set_numerals(false);
    assert_eq!(
        c.reconvert_selection("", "1234", ""),
        Err(CannotReconvert::NoChinese)
    );
    assert!(c.reconvert_selection("", "2026年", "").is_ok());
    c.reset();

    c.set_numerals(true);
    c.set_today(None);
    assert!(c.reconvert_selection("", "1234", "").is_ok());
    c.reset();
    // 和以前一樣，只有「年」可以重新選字。
    let effects = c.reconvert_selection("", "2026年", "").unwrap();
    assert_eq!(texts(list(&effects)), ["年"]);
    c.reset();
    press(&mut c, TODAY);
    assert_eq!(
        texts(list(&c.key(Key::Down))),
        ["今天", "金天", "天"],
        "no dates"
    );
}

/// 詞庫兩種寫法都有的字（台／臺、床／牀），只有一種的字，以及讀音不同就不能換的「著」。
fn glyph_dict() -> Vec<u8> {
    let mut b = DictBuilder::new();
    for (text, zhuyin, score) in [
        ("台", "ㄊㄞˊ", -2.5),
        ("臺", "ㄊㄞˊ", -3.0),
        ("抬", "ㄊㄞˊ", -3.4),
        ("台北", "ㄊㄞˊ ㄅㄟˇ", -3.0),
        ("臺北", "ㄊㄞˊ ㄅㄟˇ", -3.5),
        ("抬北", "ㄊㄞˊ ㄅㄟˇ", -4.5),
        ("北", "ㄅㄟˇ", -2.8),
        ("看", "ㄎㄢˋ", -2.5),
        ("著", "ㄓㄜ˙", -2.0),
        ("著", "ㄓㄨˋ", -3.5),
        ("看著", "ㄎㄢˋ ㄓㄜ˙", -3.0),
        ("著作", "ㄓㄨˋ ㄗㄨㄛˋ", -4.0),
    ] {
        let reading: Vec<Syllable> = zhuyin
            .split_whitespace()
            .map(|s| s.parse().unwrap())
            .collect();
        b.add_phrase(text, &reading, score, Variant::Primary);
    }
    b.build()
}

const TAIBEI: &str = "w961o3";

fn glyphs(rules: &str) -> Arc<GlyphTable> {
    Arc::new(GlyphTable::parse(rules))
}

fn with_glyphs<'a>(bytes: &'a [u8], rules: &str) -> Composer<BaseDict<'a>> {
    let mut c = composer(bytes).with_user_dict(Arc::new(MemoryUserDict::new()));
    c.set_glyphs(glyphs(rules));
    c
}

#[test]
fn the_preferred_glyph_is_shown_and_sent() {
    let bytes = glyph_dict();
    let mut c = with_glyphs(&bytes, "台 臺\n著 着 ㄓㄜ˙\n");
    assert_eq!(preedit(&press(&mut c, TAIBEI)).text(), "臺北");
    // 換了之後一樣的詞只列一次。
    assert_eq!(
        texts(list(&c.key(Key::Down))),
        ["臺北", "抬北", "北"],
        "both spellings are one candidate"
    );
    c.key(Key::Char('1'));
    assert_eq!(committed(&c.key(Key::Enter)), "臺北");

    // 沒有偏好時照詞庫，兩種都列。
    c.set_glyphs(glyphs(""));
    press(&mut c, TAIBEI);
    assert_eq!(
        texts(list(&c.key(Key::Down))),
        ["台北", "臺北", "抬北", "北"]
    );
    c.key(Key::Esc);
    assert_eq!(committed(&c.key(Key::Enter)), "台北");
}

#[test]
fn a_glyph_limited_to_a_reading_leaves_the_others_alone() {
    let bytes = glyph_dict();
    let mut c = with_glyphs(&bytes, "著 着 ㄓㄜ˙\n");
    press(&mut c, "d045k7");
    assert_eq!(committed(&c.key(Key::Enter)), "看着");
    press(&mut c, "5j4yji4");
    assert_eq!(committed(&c.key(Key::Enter)), "著作");
}

#[test]
fn reconversion_keeps_the_text_and_offers_the_preferred_glyph() {
    let bytes = glyph_dict();
    let mut c = with_glyphs(&bytes, "台 臺\n");
    press(&mut c, TAIBEI);
    c.key(Key::Enter);
    let effects = c.reconvert("臺北");
    assert_eq!(effects[0], Effect::Reclaim("臺北".into()));
    assert_eq!(texts(list(&effects))[..2], ["臺北", "抬北"]);
    c.key(Key::Esc);
    assert_eq!(committed(&c.key(Key::Esc)), "臺北");

    // 別人寫的「台」不會自己變；偏好的寫法排第二個。
    for selected in ["台北", "台"] {
        let effects = c.reconvert_selection("在", selected, "").unwrap();
        assert_eq!(preedit(&effects).text(), selected);
        let preferred = selected.replace('台', "臺");
        assert_eq!(texts(list(&effects))[..2], [selected, &preferred]);
        c.key(Key::Char('2'));
        assert_eq!(committed(&c.key(Key::Enter)), preferred);
    }

    // 送出之後才改偏好，已經送出的字也不變；選其中一個字也一樣。
    press(&mut c, TAIBEI);
    c.key(Key::Enter);
    c.set_glyphs(glyphs("臺 台\n"));
    assert_eq!(preedit(&c.reconvert("臺北")).text(), "臺北");
    c.key(Key::Esc);
    c.key(Key::Esc);
    let effects = c.reconvert_selection("", "臺", "北").unwrap();
    assert_eq!(texts(list(&effects)), ["臺", "台", "抬"]);
}

#[test]
fn words_the_user_added_stay_as_written() {
    let bytes = glyph_dict();
    let mut c = with_glyphs(&bytes, "台 臺\n");
    // 畫面上是什麼就存成什麼。
    press(&mut c, TAIBEI);
    c.key(KeyEvent {
        ctrl: true,
        ..KeyEvent::plain(Key::Char('2'))
    });
    assert_eq!(committed(&c.key(Key::Enter)), "臺北");
    c.set_glyphs(glyphs("臺 台\n"));
    press(&mut c, TAIBEI);
    assert_eq!(committed(&c.key(Key::Enter)), "臺北");
}

#[test]
fn rejecting_a_word_rejects_both_spellings() {
    let bytes = glyph_dict();
    let mut c = with_glyphs(&bytes, "台 臺\n");
    let reject = KeyEvent {
        shift: true,
        ..KeyEvent::plain(Key::Delete)
    };
    press(&mut c, TAIBEI);
    c.key(Key::Down);
    let effects = c.key(reject);
    assert_eq!(preedit(&effects).text(), "抬北");
    let notice = effects.iter().find_map(|e| match e {
        Effect::Notice(Notice::Rejected(word) | Notice::RejectedHere(word)) => Some(word.as_str()),
        _ => None,
    });
    assert_eq!(notice, Some("臺北"));
    // 移回去再按一次，兩種寫法都復原。
    c.key(Key::Left);
    let effects = c.key(reject);
    assert_eq!(preedit(&effects).text(), "臺北");
    assert!(effects.contains(&Effect::Notice(Notice::Restored("臺北".into()))));
    c.key(Key::Esc);
    c.key(Key::Esc);
    c.set_glyphs(glyphs(""));
    assert_eq!(preedit(&press(&mut c, TAIBEI)).text(), "台北");
}

#[test]
fn tab_skips_sentences_that_look_the_same() {
    let bytes = glyph_dict();
    let mut c = with_glyphs(&bytes, "台 臺\n");
    press(&mut c, TAIBEI);
    let mut seen = vec!["臺北".to_owned()];
    for _ in 0..8 {
        let text = preedit(&c.key(Key::Tab)).text();
        assert_ne!(Some(&text), seen.last(), "every Tab changes something");
        seen.push(text);
    }
}

#[test]
fn quick_phrases_and_emoji_match_either_spelling() {
    let bytes = glyph_dict();
    for keyword in ["台北", "臺北"] {
        let mut c = with_glyphs(&bytes, "台 臺\n");
        c.set_quick_phrases(Arc::new(QuickPhrases::parse(&format!(
            "{keyword} 台北市\n"
        ))));
        c.set_emoji(Arc::new(
            EmojiTable::parse("", &format!("{keyword}\t🏙️\n")).unwrap(),
        ));
        press(&mut c, TAIBEI);
        // 內容照使用者寫的，不套用偏好。
        assert_eq!(texts(list(&c.key(Key::Down)))[..2], ["臺北", "台北市"]);
        let effects = c.key(Key::Char('`'));
        assert_eq!(
            list(&effects).layout,
            CandidateLayout::EmojiGrid {
                title: "「臺北」的表情".into()
            }
        );
        c.key(Key::Esc);
        c.key(Key::Char('2'));
        assert_eq!(committed(&c.key(Key::Enter)), "台北市");
    }
}

#[test]
fn learning_does_not_depend_on_the_preferred_glyph() {
    let bytes = glyph_dict();
    let mut c = with_glyphs(&bytes, "台 臺\n");
    press(&mut c, TAIBEI);
    c.key(Key::Down);
    c.key(Key::Char('2'));
    assert_eq!(committed(&c.key(Key::Enter)), "抬北");
    // 選回「臺北」，記住的是詞，不是當時的寫法。
    for _ in 0..2 {
        press(&mut c, TAIBEI);
        let effects = c.key(Key::Down);
        let at = texts(list(&effects)).iter().position(|t| *t == "臺北");
        c.key(Key::Char(char::from(b'1' + at.unwrap() as u8)));
        c.key(Key::Enter);
    }
    c.set_glyphs(glyphs("臺 台\n"));
    assert_eq!(preedit(&press(&mut c, TAIBEI)).text(), "台北");
}
