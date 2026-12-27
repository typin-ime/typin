//! 個人匯入 CLI：輸入檔 → 主題詞庫檔與待確認清單。

use std::path::{Path, PathBuf};
use std::process::Command;

use ime_core::{DictBuilder, Syllable, Variant};
use ime_learn::PackStore;
use ime_tools::import_pack;

fn syl(s: &str) -> Vec<Syllable> {
    s.split_whitespace().map(|x| x.parse().unwrap()).collect()
}

/// 小型基礎詞庫：「重」是破音字、「薙」是罕用字、「樂」的 ㄩㄝˋ 只在「音樂」裡常用。
fn write_dict(path: &Path) {
    let mut b = DictBuilder::new();
    let p = Variant::Primary;
    let u = Variant::Uncommon;
    for (text, zhuyin, score, variant) in [
        ("伊", "ㄧ", -3.9, p),
        ("拉", "ㄌㄚ", -3.5, p),
        ("拉", "ㄌㄚˊ", -3.5, u),
        ("橋", "ㄑㄧㄠˊ", -4.0, p),
        ("重", "ㄓㄨㄥˋ", -3.6, p),
        ("重", "ㄔㄨㄥˊ", -3.6, p),
        ("重要", "ㄓㄨㄥˋ ㄧㄠˋ", -3.5, p),
        ("雲", "ㄩㄣˊ", -4.0, p),
        ("薙", "ㄊㄧˋ", -6.1, p),
        ("切", "ㄑㄧㄝ", -3.9, p),
        ("樂", "ㄌㄜˋ", -3.7, p),
        ("樂", "ㄩㄝˋ", -3.7, u),
        ("音樂", "ㄧㄣ ㄩㄝˋ", -3.6, p),
        ("子", "ㄗˇ", -3.4, p),
        ("橋子", "ㄑㄧㄠˊ ㄗ˙", -4.5, p),
        ("要", "ㄧㄠˋ", -3.0, p),
        ("單", "ㄉㄢ", -3.7, p),
        ("單", "ㄕㄢˋ", -3.7, u),
    ] {
        b.add_phrase(text, &syl(zhuyin), score, variant);
    }
    std::fs::write(path, b.build()).unwrap();
}

struct Env {
    dir: PathBuf,
}

impl Env {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("ime-tools-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        write_dict(&dir.join("base.dict"));
        Self { dir }
    }

    /// 執行 `ime-tools <args> --dir <暫存資料夾>/packs`；回傳（成功, stdout, stderr）。
    fn run(&self, args: &[&str]) -> (bool, String, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_ime-tools"))
            .current_dir(&self.dir)
            .args(args)
            .args(["--dir", "packs"])
            .output()
            .unwrap();
        (
            out.status.success(),
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap(),
        )
    }

    fn import(&self, file: &str, content: &[u8], extra: &[&str]) -> (bool, String, String) {
        std::fs::write(self.dir.join(file), content).unwrap();
        let mut args = vec!["import-pack", "--dict", "base.dict", "--input", file];
        args.extend(extra);
        self.run(&args)
    }

    fn store(&self) -> PackStore {
        PackStore::open(self.dir.join("packs"))
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn a_word_list_becomes_an_enabled_pack_with_every_reading() {
    let env = Env::new("list");
    let list = "伊拉橋\n重雲、薙切\n重要橋\n樂雲\n橋子橋\n伊拉橋\n凪切\n橋\nC4橋\n";
    let (ok, out, err) = env.import("我的清單.txt", list.as_bytes(), &[]);
    assert!(ok, "{err}");

    // 主題詞庫檔：注音標好、有中繼資料、匯入後就是開啟的。
    let packs = env.store().list();
    assert_eq!(packs.len(), 1);
    assert_eq!((packs[0].id.as_str(), packs[0].enabled), ("我的清單", true));
    let pack = packs[0].pack.as_ref().unwrap();
    assert_eq!(pack.meta.name, "我的清單");
    assert!(pack.meta.source.contains("我的清單.txt"), "{:?}", pack.meta);
    assert_eq!(pack.data.phrases(&syl("ㄧ ㄌㄚ ㄑㄧㄠˊ")), ["伊拉橋"]);
    assert_eq!(pack.data.phrases(&syl("ㄊㄧˋ ㄑㄧㄝ")), ["薙切"]);
    // 破音字照哪個音打都行；「重要」是詞典裡的詞，讀音確定。
    // 「橋子」在詞典裡念輕聲，但在人名裡多半念 ㄗˇ，兩種都收。
    for (word, readings) in [
        ("重雲", &["ㄓㄨㄥˋ ㄩㄣˊ", "ㄔㄨㄥˊ ㄩㄣˊ"][..]),
        ("樂雲", &["ㄌㄜˋ ㄩㄣˊ", "ㄩㄝˋ ㄩㄣˊ"]),
        ("橋子橋", &["ㄑㄧㄠˊ ㄗ˙ ㄑㄧㄠˊ", "ㄑㄧㄠˊ ㄗˇ ㄑㄧㄠˊ"]),
        ("重要橋", &["ㄓㄨㄥˋ ㄧㄠˋ ㄑㄧㄠˊ"]),
    ] {
        let mut expected: Vec<_> = readings.iter().map(|r| syl(r)).collect();
        expected.sort();
        let added = pack.data.added().iter();
        let found = added.filter(|(_, words)| words.iter().any(|w| w == word));
        let found: Vec<_> = found.map(|(syllables, _)| syllables.clone()).collect();
        assert_eq!(found, expected, "{word}");
    }
    // 念法再多也只算一個詞。
    assert_eq!(import_pack::distinct_words(&pack.data).len(), 6);
    assert!(out.contains("匯入 6 個詞\n"), "{out}");

    // 只有罕用字的讀音可能不對，說出來並記在檔案裡。
    let listed: Vec<&str> = out.lines().filter(|l| l.starts_with("  ")).collect();
    let line = |word: &str| listed.iter().find(|l| l.contains(word));
    assert!(line("薙切").expect("薙切").contains("罕用字"));
    let text = std::fs::read_to_string(env.store().path("我的清單")).unwrap();
    assert!(text.contains("# 待確認：薙切"), "{text}");
    for sure in ["伊拉橋", "重要橋", "重雲", "樂雲", "橋子橋"] {
        assert!(line(sure).is_none(), "{sure}: {out}");
    }
    // 標不出來的與略過的也要說，不能默默消失。
    assert!(line("凪切").expect("凪切").contains("查不到「凪」"));
    assert!(line("C4橋").is_some(), "{out}");
    for left in ["# 沒有匯入：凪切", "# 沒有匯入：C4橋"] {
        assert!(text.contains(left), "{text}");
    }
}

#[test]
fn surname_readings_are_added_only_at_the_start() {
    // 「單」當姓氏念 ㄕㄢˋ，在詞典裡是罕用讀音。
    let env = Env::new("surname");
    let (ok, _, err) = env.import("n.txt", "單雲橋\n橋單雲\n".as_bytes(), &[]);
    assert!(ok, "{err}");
    let packs = env.store().list();
    let data = &packs[0].pack.as_ref().unwrap().data;
    assert_eq!(data.phrases(&syl("ㄉㄢ ㄩㄣˊ ㄑㄧㄠˊ")), ["單雲橋"]);
    assert_eq!(data.phrases(&syl("ㄕㄢˋ ㄩㄣˊ ㄑㄧㄠˊ")), ["單雲橋"]);
    assert_eq!(data.added().len(), 3, "{data:?}");
}

#[test]
fn a_word_with_many_polyphones_gets_a_limited_number_of_readings() {
    let env = Env::new("many");
    let (ok, _, err) = env.import("n.txt", "重重重重重重\n".as_bytes(), &[]);
    assert!(ok, "{err}");
    let packs = env.store().list();
    let data = &packs[0].pack.as_ref().unwrap().data;
    assert_eq!(data.added().len(), 16, "{data:?}");
    assert_eq!(import_pack::distinct_words(data), ["重重重重重重"]);
}

#[test]
fn readings_in_the_input_are_kept_and_not_questioned() {
    let env = Env::new("readings");
    let list = "# 名稱：舊檔\n重雲\n重雲 ㄔㄨㄥˊ ㄩㄣˊ\n凪切 ㄓˇ ㄑㄧㄝ\n-橋雲 ㄑㄧㄠˊ ㄩㄣˊ\n";
    let (ok, out, err) = env.import("a.txt", list.as_bytes(), &["--name", "確認過"]);
    assert!(ok, "{err}");
    let packs = env.store().list();
    let data = &packs[0].pack.as_ref().unwrap().data;
    assert_eq!(packs[0].id, "確認過");
    assert_eq!(data.phrases(&syl("ㄔㄨㄥˊ ㄩㄣˊ")), ["重雲"]);
    assert_eq!(data.phrases(&syl("ㄓˇ ㄑㄧㄝ")), ["凪切"]);
    assert_eq!(data.added().len(), 2, "hidden words are not imported");
    assert!(!out.contains("破音字「"), "{out}");
}

#[test]
fn csv_column_can_be_chosen_by_header() {
    let env = Env::new("csv");
    let csv = "編號,名字,備註\r\n1,\"伊拉橋\",\"含,逗號\r\n與換行\"\r\n2,橋雲,x\r\n";
    // Excel 存的 UTF-8 CSV 開頭有 BOM。
    let bytes = [b"\xEF\xBB\xBF", csv.as_bytes()].concat();
    let (ok, _, err) = env.import("名單.csv", &bytes, &["--column", "名字"]);
    assert!(ok, "{err}");
    let packs = env.store().list();
    let data = &packs[0].pack.as_ref().unwrap().data;
    assert_eq!(data.added().len(), 2, "{data:?}");
    assert_eq!(data.phrases(&syl("ㄑㄧㄠˊ ㄩㄣˊ")), ["橋雲"]);

    // 沒指定欄位時，常見的標題不當成詞；儲存格裡寫好的讀音照用。
    let csv = "名稱,備註\n重雲 ㄔㄨㄥˊ ㄩㄣˊ,x\n橋雲,y\n";
    let (ok, out, err) = env.import("b.csv", csv.as_bytes(), &[]);
    assert!(ok, "{err}");
    let packs = env.store().list();
    let data = &packs[0].pack.as_ref().unwrap().data;
    assert_eq!(data.phrases(&syl("ㄔㄨㄥˊ ㄩㄣˊ")), ["重雲"]);
    assert_eq!(data.added().len(), 2, "{data:?}");
    assert!(!out.contains("名稱"), "{out}");

    let (ok, _, err) = env.import("名單.csv", &bytes, &["--name", "x", "--column", "沒有"]);
    assert!(!ok && err.contains("沒有") && err.contains("名字"), "{err}");
}

#[test]
fn utf16_is_read_and_other_encodings_get_a_clear_error() {
    let env = Env::new("encoding");
    let utf16: Vec<u8> = "\u{FEFF}伊拉橋\r\n"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let (ok, _, err) = env.import("u16.txt", &utf16, &[]);
    assert!(ok, "{err}");
    assert_eq!(env.store().enabled().len(), 1);

    // Big5 的「橋」。
    let (ok, _, err) = env.import("big5.txt", &[0xBE, 0xF4, b'\n'], &[]);
    assert!(!ok && err.contains("UTF-8"), "{err}");
}

#[test]
fn existing_pack_is_not_overwritten() {
    let env = Env::new("overwrite");
    assert!(env.import("a.txt", "伊拉橋\n".as_bytes(), &[]).0);
    let (ok, _, err) = env.import("a.txt", "橋雲\n".as_bytes(), &[]);
    assert!(!ok && err.contains("已經有"), "{err}");
    let packs = env.store().list();
    let data = &packs[0].pack.as_ref().unwrap().data;
    assert_eq!(data.phrases(&syl("ㄧ ㄌㄚ ㄑㄧㄠˊ")), ["伊拉橋"]);

    // 沒有任何詞可以匯入時也不留下空的主題詞庫。
    let (ok, _, _) = env.import("b.txt", b"hello\n", &[]);
    assert!(!ok);
    assert_eq!(env.store().list().len(), 1);
}

#[test]
fn packs_can_be_listed_with_metadata_and_switched() {
    let env = Env::new("switch");
    let extra = [
        "--version",
        "2026.12",
        "--source",
        "自己整理",
        "--license",
        "CC0 1.0",
    ];
    assert!(env.import("清單.txt", "伊拉橋\n".as_bytes(), &extra).0);
    let (ok, out, _) = env.run(&["packs"]);
    assert!(ok);
    for part in ["開", "清單", "1 個詞", "2026.12", "自己整理", "CC0 1.0"] {
        assert!(out.contains(part), "missing {part}: {out}");
    }

    assert!(env.run(&["disable-pack", "--name", "清單"]).0);
    assert!(env.store().enabled().is_empty());
    assert!(env.run(&["enable-pack", "--name", "清單"]).0);
    assert_eq!(env.store().enabled().len(), 1);
    let (ok, _, err) = env.run(&["enable-pack", "--name", "沒有這個"]);
    assert!(!ok && err.contains("沒有這個"), "{err}");
}

#[test]
fn a_pack_name_is_never_taken_twice() {
    let env = Env::new("names");
    assert!(env.import("清單.txt", "伊拉橋\n".as_bytes(), &[]).0);
    assert_eq!(import_pack::unused_name(&env.store(), "清單", 1), "清單 2");
    // 檔名不能用的字元會換掉。
    assert_eq!(import_pack::pack_id("a/b: c."), "a_b_ c");
}

#[test]
fn the_likely_csv_column_is_the_one_whose_cells_are_words() {
    // 說明欄可以切出更多詞，作品欄每格都是詞但一直重複，都不是要匯入的那一欄。
    let csv =
        "編號,作品,角色,說明\n1,原神,重雲,方士，練氣，吃冰\n2,原神,行秋,\"書香，世家，俠客\"\n";
    let words = |csv| {
        let words = import_pack::read_csv(csv, ',', None).unwrap();
        words.into_iter().map(|w| w.text).collect::<Vec<_>>()
    };
    assert_eq!(words(csv), ["重雲", "行秋"]);
    // 看不出來時是第一欄。
    assert_eq!(
        words("練氣，吃冰！,2\n方士？俠客,4\n"),
        ["練氣", "吃冰", "方士", "俠客"]
    );
}

#[test]
fn a_user_dictionary_of_another_input_method_is_recognized() {
    let env = Env::new("other-ime");
    let words = "伊拉橋 ㄧ-ㄌㄚ-ㄑㄧㄠˊ\n重雲 ㄔㄨㄥˊ-ㄩㄣˊ\n";
    let (ok, out, err) = env.import("data.txt", words.as_bytes(), &["--name", "小麥"]);
    assert!(ok, "{err}");
    assert!(out.contains("小麥注音或威注音的使用者詞庫"), "{out}");
    assert!(out.contains("匯入 2 個詞\n"), "{out}");
    let packs = env.store().list();
    let pack = packs[0].pack.as_ref().unwrap();
    // 原本就有讀音，不加其他念法。
    assert_eq!(pack.data.phrases(&syl("ㄔㄨㄥˊ ㄩㄣˊ")), ["重雲"]);
    assert_eq!(pack.data.added().len(), 2);

    let (ok, _, err) = env.import("TCEUDP.UPT", b"USERDEFP", &[]);
    assert!(!ok);
    assert!(err.contains("微軟注音的詞庫檔壞了"), "{err}");
}

#[test]
fn a_list_with_headings_becomes_a_group_of_small_packs() {
    let env = Env::new("sections");
    let list = "\
# 名稱：橋與雲
# 版本：3
# 來源：自己整理
# 授權：CC0 1.0

伊拉

## 版本：橋
# 代表詞：伊拉橋 沒有這個詞
伊拉橋 重要橋
重雲

## 只有單字
雲

## 雲
重雲 ㄔㄨㄥˊ ㄩㄣˊ
樂雲

## 版本：橋
橋子橋
";
    let (ok, out, err) = env.import("list.txt", list.as_bytes(), &[]);
    assert!(ok, "{err}");
    let store = env.store();
    let packs = store.list();
    let ids: Vec<_> = packs.iter().map(|p| (p.id.as_str(), p.enabled)).collect();
    let on = |id| (id, true);
    assert_eq!(ids, ["橋與雲-1", "橋與雲-2", "橋與雲-3"].map(on));
    let packs: Vec<_> = packs.iter().map(|p| p.pack.as_ref().unwrap()).collect();
    let names: Vec<_> = packs.iter().map(|p| p.meta.name.as_str()).collect();
    assert_eq!(names, ["版本：橋", "雲", "其他"]);
    let meta = &packs[0].meta;
    assert_eq!(
        [&meta.group, &meta.version, &meta.source, &meta.license],
        ["橋與雲", "3", "自己整理", "CC0 1.0"]
    );
    assert_eq!((&*meta.samples, &*meta.order), ("伊拉橋", "1"));
    assert_eq!(meta.group_id().as_deref(), Some("匯入/橋與雲"));

    let words = |i: usize| {
        let mut words = import_pack::distinct_words(&packs[i].data);
        words.sort();
        words
    };
    let mut bridge = ["伊拉橋", "重要橋", "重雲", "橋子橋"];
    bridge.sort();
    assert_eq!(words(0), bridge);
    // 另一段寫好的讀音也照用。
    assert!(packs[0].data.phrases(&syl("ㄓㄨㄥˋ ㄩㄣˊ")).is_empty());
    assert_eq!(packs[0].data.phrases(&syl("ㄔㄨㄥˊ ㄩㄣˊ")), ["重雲"]);
    // 沒收進去的詞，整段都沒有詞時也要說。
    assert!(out.contains("  雲\n"), "{out}");

    // 同一個名稱不能再匯入一次；換個名稱就可以。
    let (ok, _, err) = env.import("list.txt", list.as_bytes(), &[]);
    assert!(!ok && err.contains("橋與雲"), "{err}");
    assert_eq!(import_pack::unused_name(&store, "橋與雲", 3), "橋與雲 2");
    let (ok, _, err) = env.import("list.txt", list.as_bytes(), &["--name", "另一份"]);
    assert!(ok, "{err}");
    assert_eq!(store.list().len(), 6);
}

#[test]
fn one_section_is_a_plain_pack_and_a_failed_group_leaves_nothing_behind() {
    let env = Env::new("one-section");
    let (ok, _, err) = env.import(
        "a.txt",
        "## 橋\n伊拉橋\n## ====\n#### 註解\n".as_bytes(),
        &[],
    );
    assert!(ok, "{err}");
    let packs = env.store().list();
    assert_eq!(packs.len(), 1);
    assert_eq!(packs[0].id, "a");
    assert_eq!(packs[0].pack.as_ref().unwrap().meta.group, "");

    // 超過能同時開啟的數量。
    let many: String = (0..130).map(|n| format!("## 第{n}段\n伊拉橋\n")).collect();
    let (ok, _, err) = env.import("many.txt", many.as_bytes(), &[]);
    assert!(!ok && err.contains("最多同時開啟"), "{err}");
    assert_eq!(env.store().list().len(), 1);
}
