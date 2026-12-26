//! 其他輸入法的使用者詞庫：每一種格式各有一份小型範例檔。
//!
//! `chewing.dat` 由 libchewing 0.13.1 寫出；兩個 `.sqlite3` 照它的資料表建立。內容是自編的詞。

use std::path::{Path, PathBuf};

use ime_core::{BaseDict, DictBuilder, Syllable, Variant};
use ime_tools::g2p::G2p;
use ime_tools::import_pack;
use ime_tools::other_ime::{self, Error, Ime, Words};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/other-ime")
        .join(name)
}

/// `詞 音節 音節`；沒有讀音的詞只有詞。
fn lines(words: &Words) -> Vec<String> {
    let line = |w: &import_pack::SourceWord| {
        let reading = w.reading.iter().flatten().map(Syllable::to_string);
        std::iter::once(w.text.clone())
            .chain(reading)
            .collect::<Vec<_>>()
            .join(" ")
    };
    words.words.iter().map(line).collect()
}

fn parse(bytes: &[u8]) -> Words {
    other_ime::parse(bytes).unwrap().expect("a user dictionary")
}

fn is_corrupt(bytes: &[u8], ime: Ime) -> bool {
    matches!(other_ime::parse(bytes), Err(Error::Corrupt(i)) if i == ime)
}

/// 微軟注音的詞庫檔。
fn upt(words: &[(&str, &str)]) -> Vec<u8> {
    let mut records = Vec::new();
    for (text, reading) in words {
        let units: Vec<u16> = text.encode_utf16().collect();
        // 補齊到 4 的倍數，再加 4。
        let len = (6 + 6 * units.len()).next_multiple_of(4) + 4;
        let mut record = u16::try_from(len).unwrap().to_le_bytes().to_vec();
        for syllable in reading.split(' ') {
            let code = syllable.parse::<Syllable>().unwrap().to_code() << 2;
            record.extend(u32::from(code).to_le_bytes());
        }
        record.extend([0; 4]);
        record.extend(units.iter().flat_map(|u| u.to_le_bytes()));
        record.resize(len, 0);
        records.extend(record);
    }
    let mut file = b"USERDEFP".to_vec();
    file.resize(128, 0);
    let end = u32::try_from(128 + records.len()).unwrap();
    let count = u32::try_from(words.len()).unwrap();
    for (at, value) in [(0x10, 128), (0x14, end), (0x18, end), (0x1C, count)] {
        file[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    file.extend(records);
    file
}

#[test]
fn chewing_trie_is_read_with_the_most_used_words_first() {
    let words = other_ime::read(&fixture("chewing.dat")).unwrap().unwrap();
    assert_eq!(words.ime, Ime::Chewing);
    assert_eq!(
        lines(&words),
        [
            "我 ㄨㄛˇ",
            "溫水佳樹 ㄨㄣ ㄕㄨㄟˇ ㄐㄧㄚ ㄕㄨˋ",
            "版本 ㄅㄢˇ ㄅㄣˇ",
            "佳樹 ㄐㄧㄚ ㄕㄨˋ",
            "頭城 ㄊㄡˊ ㄔㄥˊ",
            "佳澍 ㄐㄧㄚ ㄕㄨˋ",
            "媽媽桑 ㄇㄚ ㄇㄚ˙ ㄙㄤ",
        ]
    );
}

#[test]
#[cfg(windows)]
fn both_chewing_databases_are_read_and_left_alone() {
    for name in ["chewing-0.5.sqlite3", "chewing-0.6.sqlite3"] {
        let before = std::fs::read(fixture(name)).unwrap();
        let words = other_ime::read(&fixture(name)).unwrap().unwrap();
        assert_eq!(words.ime, Ime::Chewing, "{name}");
        assert_eq!(
            lines(&words),
            [
                "我 ㄨㄛˇ",
                "溫水佳樹 ㄨㄣ ㄕㄨㄟˇ ㄐㄧㄚ ㄕㄨˋ",
                "版本 ㄅㄢˇ ㄅㄣˇ",
                "佳樹 ㄐㄧㄚ ㄕㄨˋ",
            ],
            "{name}"
        );
        assert_eq!(std::fs::read(fixture(name)).unwrap(), before, "{name}");
    }
}

#[test]
fn chewing_text_formats_are_read() {
    let csv = "佳樹,ㄐㄧㄚ ㄕㄨˋ,0\n不要,ㄅㄨˊ ㄧㄠˋ,-100\n頭城,ㄊㄡˊ ㄔㄥˊ,10\n";
    assert_eq!(
        lines(&parse(csv.as_bytes())),
        ["頭城 ㄊㄡˊ ㄔㄥˊ", "佳樹 ㄐㄧㄚ ㄕㄨˋ"]
    );
    let old = parse("42\n佳樹 6280 8964 3 1 9 1\n版本 587 595 8 1 9 1\n".as_bytes());
    assert_eq!(old.ime, Ime::Chewing);
    assert_eq!(lines(&old), ["版本 ㄅㄢˇ ㄅㄣˇ", "佳樹 ㄐㄧㄚ ㄕㄨˋ"]);
}

#[test]
fn chewing_hash_skips_deleted_words() {
    let record = |uses: i32| {
        let mut r = uses.to_le_bytes().to_vec();
        r.extend([0; 12]);
        r.push(2);
        r.extend([6280u16, 8964].iter().flat_map(|c| c.to_le_bytes()));
        r.push(6);
        r.extend("佳樹".bytes());
        r.resize(125, 0);
        r
    };
    let file = [b"CBiH\0\0\0\0".to_vec(), record(-1), record(4)].concat();
    assert_eq!(lines(&parse(&file)), ["佳樹 ㄐㄧㄚ ㄕㄨˋ"]);
}

#[test]
fn mcbopomofo_and_vchewing_are_read() {
    let mcbopomofo = "# 說明\n佳樹 ㄐㄧㄚ-ㄕㄨˋ\n媽媽桑 ㄇㄚ-ㄇㄚ˙-ㄙㄤ\n";
    let words = parse(mcbopomofo.as_bytes());
    assert_eq!(words.ime, Ime::McBopomofoOrVChewing);
    assert_eq!(
        lines(&words),
        ["佳樹 ㄐㄧㄚ ㄕㄨˋ", "媽媽桑 ㄇㄚ ㄇㄚ˙ ㄙㄤ"]
    );

    // 威注音：權重、註解，以及對不上字數的讀音。
    let vchewing =
        "# 𝙵𝙾𝚁𝙼𝙰𝚃 org.atelierInmu.vchewing\n佳樹 ㄐㄧㄚ-ㄕㄨˋ -3.5 #𝙾𝚟𝚎𝚛𝚛𝚒𝚍𝚎\n頭城 ㄊㄡˊ\n";
    assert_eq!(
        lines(&parse(vchewing.as_bytes())),
        ["佳樹 ㄐㄧㄚ ㄕㄨˋ", "頭城"]
    );
}

#[test]
fn microsoft_dictionary_is_read_for_every_length() {
    let words = [
        ("佳樹", "ㄐㄧㄚ ㄕㄨˋ"),
        ("媽媽桑", "ㄇㄚ ㄇㄚ˙ ㄙㄤ"),
        ("溫水佳樹", "ㄨㄣ ㄕㄨㄟˇ ㄐㄧㄚ ㄕㄨˋ"),
        ("台北市信義", "ㄊㄞˊ ㄅㄟˇ ㄕˋ ㄒㄧㄣˋ ㄧˋ"),
        ("佳", "ㄐㄧㄚ"),
    ];
    let read = parse(&upt(&words));
    assert_eq!(read.ime, Ime::Microsoft);
    assert_eq!(lines(&read), words.map(|(t, z)| format!("{t} {z}")));
    assert_eq!(lines(&parse(&upt(&[]))), [""; 0]);
}

#[test]
fn microsoft_export_is_read_in_every_encoding() {
    let text = "佳樹  ㄐㄧㄚˉ　ㄕㄨˋ　　\r\n頭城  ㄊㄡˊ　 ㄔㄥˊ　\r\n";
    let expected = ["佳樹 ㄐㄧㄚ ㄕㄨˋ", "頭城 ㄊㄡˊ ㄔㄥˊ"];
    let utf16: Vec<u8> = std::iter::once(0xFEFF)
        .chain(text.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    let words = parse(&utf16);
    assert_eq!(words.ime, Ime::Microsoft);
    assert_eq!(lines(&words), expected);
    assert_eq!(lines(&parse(text.as_bytes())), expected);
    // 「佳樹  ㄐㄧㄚˉ　ㄕㄨˋ」的 Big5。
    #[cfg(windows)]
    assert_eq!(
        lines(&parse(
            b"\xA8\xCE\xBE\xF0  \xA3\xA1\xA3\xB8\xA3\xAB\xA3\xBC\xA1\x40\xA3\xA6\xA3\xB9\xA3\xBF\r\n"
        )),
        expected[..1]
    );
}

#[test]
fn damaged_files_are_reported_with_the_name_of_the_input_method() {
    let trie = std::fs::read(fixture("chewing.dat")).unwrap();
    assert!(is_corrupt(&trie[..trie.len() - 40], Ime::Chewing));
    let upt = upt(&[("佳樹", "ㄐㄧㄚ ㄕㄨˋ")]);
    assert!(is_corrupt(&upt[..upt.len() - 4], Ime::Microsoft));
    assert!(is_corrupt(b"USERDEFP", Ime::Microsoft));
    assert!(is_corrupt(b"CBiH", Ime::Chewing));
    assert_eq!(
        Error::Corrupt(Ime::Chewing).to_string(),
        "新酷音的詞庫檔壞了，或是還不支援的版本"
    );

    // 任何一個位元組壞掉都不能當掉或繞圈。
    for (file, at) in [&trie, &upt]
        .into_iter()
        .flat_map(|f| (0..f.len()).map(move |i| (f, i)))
    {
        for value in [0, 0x7F, 0xFF] {
            let mut file = file.clone();
            file[at] = value;
            let _ = other_ime::parse(&file);
        }
    }
}

#[test]
fn a_missing_file_says_so() {
    let error = other_ime::read(&fixture("nothing.dat")).unwrap_err();
    assert_eq!(error.to_string(), "找不到檔案");
}

#[test]
#[cfg(windows)]
fn a_damaged_database_is_reported() {
    let path = std::env::temp_dir().join(format!("typin-damaged-{}.sqlite3", std::process::id()));
    std::fs::write(&path, b"SQLite format 3\0 and then nothing").unwrap();
    let result = other_ime::read(&path);
    std::fs::remove_file(&path).unwrap();
    assert!(matches!(result, Err(Error::Corrupt(Ime::Chewing))));
}

#[test]
fn ordinary_lists_are_not_taken_for_a_user_dictionary() {
    for text in [
        "",
        "重雲、行秋\n長門",
        "佳樹 ㄐㄧㄚ ㄕㄨˋ\n",
        "名稱,作品\n重雲,原神\n",
        "名稱,注音,次數\n佳樹,ㄐㄧㄚ ㄕㄨˋ,3\n",
        "12\n重雲\n",
    ] {
        assert_eq!(other_ime::parse(text.as_bytes()).unwrap(), None, "{text:?}");
    }
}

fn base() -> Vec<u8> {
    let mut b = DictBuilder::new();
    for (text, zhuyin) in [
        ("版本", "ㄅㄢˇ ㄅㄣˇ"),
        ("頭城", "ㄊㄡˊ ㄔㄥˊ"),
        ("佳", "ㄐㄧㄚ"),
        ("樹", "ㄕㄨˋ"),
    ] {
        let syllables: Vec<Syllable> = zhuyin.split(' ').map(|s| s.parse().unwrap()).collect();
        b.add_phrase(text, &syllables, -4.0, Variant::Primary);
    }
    b.build()
}

#[test]
fn only_new_words_are_kept_from_what_chewing_recorded() {
    let base = base();
    let g2p = G2p::from_base(&BaseDict::from_bytes(&base).unwrap());
    let mut chewing = other_ime::read(&fixture("chewing.dat")).unwrap().unwrap();
    assert_eq!(chewing.keep_new(&g2p), 3);
    let kept: Vec<&str> = chewing.words.iter().map(|w| w.text.as_str()).collect();
    assert_eq!(kept, ["溫水佳樹", "佳樹", "佳澍", "媽媽桑"]);

    // 使用者自己加的詞全部留著。
    let mut microsoft = parse(&upt(&[("版本", "ㄅㄢˇ ㄅㄣˇ")]));
    assert_eq!(microsoft.keep_new(&g2p), 0);
}

#[test]
fn a_word_without_a_usable_reading_is_annotated() {
    let base = base();
    let g2p = G2p::from_base(&BaseDict::from_bytes(&base).unwrap());
    let words = parse("版本 ㄅㄢˇ-ㄅㄣˇ\n佳樹 ㄐㄧㄚ\n薙切 ㄊㄧˋ\n".as_bytes());
    let import = import_pack::import(&g2p, &words.words);
    assert_eq!(import.words, 2);
    assert_eq!(import.unreadable, [("薙切".into(), "薙切".into())]);
}

#[test]
fn installed_dictionaries_are_found() {
    let root = std::env::temp_dir().join(format!("typin-find-{}", std::process::id()));
    let (roaming, home) = (root.join("Roaming"), root.join("home"));
    assert_eq!(other_ime::find(&roaming, &home), []);
    let put = |path: PathBuf| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "").unwrap();
        path
    };
    let newest = put(roaming.join("Chewing/v4/user_dict.csv"));
    put(roaming.join("Chewing/chewing.dat"));
    let pime = put(roaming.join("PIME/chewing/chewing.sqlite3"));
    let mcbopomofo = put(roaming.join("WinMcBopomofo/user.txt"));
    let microsoft = put(roaming.join("Microsoft/IME/15.0/IMETC/TCEUDP.UPT"));
    let found = other_ime::find(&roaming, &home);
    std::fs::remove_dir_all(&root).unwrap();
    let found: Vec<_> = found.into_iter().map(|f| (f.ime, f.path)).collect();
    assert_eq!(
        found,
        [
            (Ime::Chewing, newest),
            (Ime::Chewing, pime),
            (Ime::McBopomofo, mcbopomofo),
            (Ime::Microsoft, microsoft),
        ]
    );
}
