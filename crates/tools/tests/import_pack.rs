//! 個人匯入 CLI：輸入檔 → 主題詞庫檔與待確認清單。

use std::path::{Path, PathBuf};
use std::process::Command;

use ime_core::{BaseDict, DictBuilder, Syllable, Variant};
use ime_learn::{PackStore, PhrasePack};
use ime_tools::g2p::G2p;
use ime_tools::import_pack::{self, Correction};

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
fn word_list_becomes_an_enabled_pack_and_only_doubtful_readings_are_listed() {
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
    let words: usize = pack.data.added().values().map(Vec::len).sum();
    assert_eq!(words, 6, "{:?}", pack.data);

    // 只有破音字與罕用字請使用者看；「重要」是詞典裡的詞，讀音確定，不必問。
    let pending: Vec<&str> = out.lines().filter(|l| l.starts_with("  ")).collect();
    let line = |word: &str| pending.iter().find(|l| l.contains(word));
    let chong = line("重雲").expect("重雲");
    assert!(chong.contains("破音字") && chong.contains("ㄔㄨㄥˊ") && chong.contains("ㄓㄨㄥˋ"));
    assert!(line("薙切").expect("薙切").contains("罕用字"));
    assert!(line("樂雲").expect("樂雲").contains("ㄩㄝˋ"));
    // 「橋子」在詞典裡念輕聲，但在人名裡多半念 ㄗˇ，所以要問。
    assert!(line("橋子橋").expect("橋子橋").contains("ㄗ˙／ㄗˇ"));
    for sure in ["伊拉橋", "重要橋"] {
        assert!(line(sure).is_none(), "{sure}: {out}");
    }
    // 還沒確認的詞也記在檔案裡，之後看得到。
    let text = std::fs::read_to_string(env.store().path("我的清單")).unwrap();
    assert!(text.contains("# 待確認：重雲"), "{text}");
    // 標不出來的與略過的也要說，不能默默消失。
    assert!(line("凪切").expect("凪切").contains("查不到「凪」"));
    assert!(line("C4橋").is_some(), "{out}");
}

#[test]
fn surname_readings_are_questioned_only_at_the_start() {
    // 「樂」當姓氏念 ㄩㄝˋ；「單」的 ㄕㄢˋ 在詞典裡是罕用讀音，仍要問。
    let env = Env::new("surname");
    let (ok, out, err) = env.import("n.txt", "單雲橋\n橋單雲\n".as_bytes(), &[]);
    assert!(ok, "{err}");
    let line = |w: &str| out.lines().find(|l| l.trim_start().starts_with(w));
    assert!(
        line("單雲橋").expect("單雲橋").contains("ㄉㄢ／ㄕㄢˋ"),
        "{out}"
    );
    assert!(line("橋單雲").is_none(), "{out}");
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

/// 設定介面的匯入流程：預覽 → 使用者確認讀音 → 存成主題詞庫。
#[test]
fn confirmed_readings_are_saved_and_can_be_reviewed_again() {
    let env = Env::new("confirm");
    let bytes = std::fs::read(env.dir.join("base.dict")).unwrap();
    let g2p = G2p::from_base(&BaseDict::from_bytes(&bytes).unwrap());
    let store = env.store();
    let input = Path::new("我的清單.txt");

    let mut import = import_pack::import(&g2p, &import_pack::read_text("重雲\n伊拉橋\n"));
    assert_eq!(import.pending.len(), 1);
    let guessed = import.pending[0].syllables.clone();
    let other = import.pending[0].doubts[0].readings[1];
    let corrected = vec![other, guessed[1]];
    import.set_reading(0, corrected.clone());
    let name = import_pack::unused_name(&store, "我的清單");
    let meta = import_pack::personal_meta(&name, input);
    let id = import_pack::save(&store, meta, import.data, "").unwrap();
    assert_eq!(id, "我的清單");

    let saved = store.list().remove(0);
    assert!(saved.enabled);
    let data = &saved.pack.as_ref().unwrap().data;
    assert_eq!(data.phrases(&corrected), ["重雲"]);
    assert!(data.phrases(&guessed).is_empty());

    // 再確認一次時，預選的是存下來的讀音，不是自動標的那個。
    let pending = import_pack::review(&g2p, data);
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].syllables, corrected);
    assert_eq!(pending[0].doubts[0].readings[0], other);
    assert!(pending[0].doubts[0].readings.contains(&guessed[0]));

    // 同名時換一個名稱，不覆寫；檔名不能用的字元會換掉。
    assert_eq!(import_pack::unused_name(&store, "我的清單"), "我的清單 2");
    assert_eq!(import_pack::pack_id("a/b: c."), "a_b_ c");
}

#[test]
fn corrections_change_only_the_reading_and_drop_pending_notes() {
    let file = "# 名稱：清單\n# 我的筆記\n重雲 ㄓㄨㄥˋ ㄩㄣˊ\n重雲 ㄔㄨㄥˊ ㄩㄥˊ\n-橋雲 ㄑㄧㄠˊ ㄩㄣˊ\n# 待確認：重雲  ㄓㄨㄥˋ ㄩㄣˊ\n";
    let fixed = import_pack::apply_corrections(
        file,
        &[Correction {
            text: "重雲".into(),
            from: syl("ㄓㄨㄥˋ ㄩㄣˊ"),
            to: syl("ㄔㄨㄥˊ ㄩㄣˊ"),
        }],
    );
    assert_eq!(
        fixed,
        "# 名稱：清單\n# 我的筆記\n重雲 ㄔㄨㄥˊ ㄩㄣˊ\n重雲 ㄔㄨㄥˊ ㄩㄥˊ\n-橋雲 ㄑㄧㄠˊ ㄩㄣˊ\n"
    );
    assert!(PhrasePack::parse(fixed.as_bytes()).is_ok());
}

#[test]
fn csv_columns_can_be_picked_by_position() {
    let csv = "編號,角色\n1,重雲\n2,橋雲\n";
    assert_eq!(import_pack::first_row(csv, ','), ["編號", "角色"]);
    let words = |csv: &str, column, header| -> Vec<String> {
        import_pack::read_csv_column(csv, ',', column, header)
            .into_iter()
            .map(|w| w.text)
            .collect()
    };
    assert_eq!(words(csv, 1, true), ["重雲", "橋雲"]);
    // 欄名不在常見標題裡時，由呼叫端說第一列是不是欄名。
    let csv = "角色,作品\n重雲,原神\n";
    assert_eq!(words(csv, 0, true), ["重雲"]);
    assert_eq!(words(csv, 0, false), ["角色", "重雲"]);
}

#[test]
fn the_likely_csv_column_is_the_one_whose_cells_are_words() {
    // 說明欄可以切出更多詞，作品欄每格都是詞但一直重複，都不是要匯入的那一欄。
    let csv =
        "編號,作品,角色,說明\n1,原神,重雲,方士，練氣，吃冰\n2,原神,行秋,\"書香，世家，俠客\"\n";
    assert_eq!(import_pack::likely_column(csv, ','), 2);
    // 看不出來時是第一欄。
    assert_eq!(import_pack::likely_column("1,2\n3,4\n", ','), 0);
}
