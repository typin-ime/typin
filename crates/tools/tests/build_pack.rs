//! 官方主題詞庫產生器 CLI：來源快照 → 主題詞庫檔與待確認清單。

use std::path::PathBuf;
use std::process::Command;

use ime_core::{DictBuilder, Syllable, Variant};
use ime_learn::PhrasePack;

fn syl(s: &str) -> Vec<Syllable> {
    s.split_whitespace().map(|x| x.parse().unwrap()).collect()
}

/// 測試用快照。`items` 每列：編號（`C` 開頭的是角色）、條目名稱、ja、en、zh-tw、zh-hant、zh、zh-hans、zh-cn；
/// `rules` 每列：頁面、修訂版本、範圍（page／group）、段落、原文、轉換規則。
struct Env {
    dir: PathBuf,
}

impl Env {
    fn new(tag: &str, items: &[[&str; 9]], rules: &[[&str; 6]]) -> Self {
        let dir = std::env::temp_dir().join(format!("ime-build-pack-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let source = dir.join("source");
        std::fs::create_dir_all(&source).unwrap();
        let tsv = |rows: Vec<String>| rows.concat();
        let write = |name: &str, text: String| std::fs::write(source.join(name), text).unwrap();
        write(
            "items.tsv",
            tsv(items
                .iter()
                .map(|r| {
                    let kind = if r[0].starts_with('C') {
                        "character"
                    } else {
                        "other"
                    };
                    format!("{kind}\t{}\n", r.join("\t"))
                })
                .collect()),
        );
        write(
            "rules.tsv",
            tsv(rules.iter().map(|r| r.join("\t") + "\n").collect()),
        );
        write("series.tsv", String::new());
        write("surnames.txt", "竈門\n龍\n高町\n小野\n小野寺\n".into());
        write(
            "source.tsv",
            "date\t2026-12-24\nseries\t2026-12-25\nopencc\tver.1.4.2\nsha256\t0123abcd\n".into(),
        );
        // OpenCC 的格式：詞、Tab、以空白分隔的對應，第一個優先。
        write(
            "STCharacters.txt",
            "龙\t龍\n剑\t劍\n灵\t靈\n梦\t夢\n宝\t寶\n灭\t滅\n里\t里 裏\n里\t裏 里\n飞\t飛\n贝\t貝\n鬼\t鬼\n".into(),
        );
        write("STPhrases.txt", "梦里\t夢裏\n".into());
        write("TWVariants.txt", "裏\t裡\n".into());

        // 基礎詞庫：每個用到的字一個讀音，加上破音字「重」。
        let mut b = DictBuilder::new();
        for (text, zhuyin) in [
            ("達", "ㄉㄚˊ"),
            ("爾", "ㄦˇ"),
            ("貝", "ㄅㄟˋ"),
            ("吉", "ㄐㄧˊ"),
            ("塔", "ㄊㄚˇ"),
            ("寶", "ㄅㄠˇ"),
            ("可", "ㄎㄜˇ"),
            ("夢", "ㄇㄥˋ"),
            ("精", "ㄐㄧㄥ"),
            ("靈", "ㄌㄧㄥˊ"),
            ("龍", "ㄌㄨㄥˊ"),
            ("劍", "ㄐㄧㄢˋ"),
            ("飛", "ㄈㄟ"),
            ("路", "ㄌㄨˋ"),
            ("蒙", "ㄇㄥˊ"),
            ("其", "ㄑㄧˊ"),
            ("奇", "ㄑㄧˊ"),
            ("魯", "ㄌㄨˇ"),
            ("夫", "ㄈㄨ"),
            ("鬼", "ㄍㄨㄟˇ"),
            ("滅", "ㄇㄧㄝˋ"),
            ("之", "ㄓ"),
            ("刃", "ㄖㄣˋ"),
            ("竈", "ㄗㄠˋ"),
            ("門", "ㄇㄣˊ"),
            ("炭", "ㄊㄢˋ"),
            ("治", "ㄓˋ"),
            ("郎", "ㄌㄤˊ"),
            ("裡", "ㄌㄧˇ"),
            ("小", "ㄒㄧㄠˇ"),
            ("野", "ㄧㄝˇ"),
            ("寺", "ㄙˋ"),
            ("律", "ㄌㄩˋ"),
            ("重", "ㄓㄨㄥˋ"),
            ("重", "ㄔㄨㄥˊ"),
            ("雲", "ㄩㄣˊ"),
            ("人", "ㄖㄣˊ"),
            ("馬", "ㄇㄚˇ"),
            ("里", "ㄌㄧˇ"),
            ("奧", "ㄠˋ"),
            // 基礎詞庫已經有的多字詞。
            ("大河", "ㄉㄚˋ ㄏㄜˊ"),
            ("大和", "ㄉㄚˋ ㄏㄜˊ"),
        ] {
            b.add_phrase(text, &syl(zhuyin), -4.0, Variant::Primary);
        }
        std::fs::write(dir.join("base.dict"), b.build()).unwrap();
        Self { dir }
    }

    /// 執行 `ime-tools build-pack`，回傳所有小詞庫合起來的詞。
    fn build(&self) -> PhrasePack {
        self.build_parts("other\t其他作品\t依作品\t\t\t\t\n");
        self.part("other")
    }

    fn part(&self, id: &str) -> PhrasePack {
        PhrasePack::parse(self.read(&format!("pack-{id}.txt")).as_bytes()).unwrap()
    }

    /// 照 `parts` 這份清單切開。
    fn build_parts(&self, parts: &str) {
        std::fs::write(self.dir.join("parts.tsv"), parts).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_ime-tools"))
            .current_dir(&self.dir)
            .args(["build-pack", "--source", "source", "--dict", "base.dict"])
            .args(["--parts", "parts.tsv"])
            .args(["--name", "動漫與遊戲", "--out", "out/pack"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn read(&self, file: &str) -> String {
        std::fs::read_to_string(self.dir.join("out/pack").join(file)).unwrap()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// 主題詞庫裡的所有詞，已排序。
fn words(pack: &PhrasePack) -> Vec<&str> {
    let mut words: Vec<&str> = pack
        .data
        .added()
        .values()
        .flatten()
        .map(String::as_str)
        .collect();
    words.sort_unstable();
    words
}

/// 期望值也排序，寫測試時不必管字碼順序。
fn sorted<'a>(expected: &[&'a str]) -> Vec<&'a str> {
    let mut v = expected.to_vec();
    v.sort_unstable();
    v
}

#[test]
fn taiwan_labels_become_a_pack_that_records_versions_and_licenses() {
    let env = Env::new(
        "labels",
        &[
            [
                "Q180916",
                "",
                "ベジータ",
                "Vegeta",
                "達爾",
                "",
                "貝吉塔",
                "达尔",
                "贝吉塔",
            ],
            // 沒有 zh-tw，用 zh-hant。
            ["Q1", "", "", "", "", "龍劍", "", "龙剑", ""],
        ],
        &[],
    );
    let pack = env.build();

    assert_eq!(words(&pack), sorted(&["達爾", "龍劍"]));
    assert_eq!(pack.data.phrases(&syl("ㄉㄚˊ ㄦˇ")), ["達爾"]);
    assert_eq!(pack.meta.group, "動漫與遊戲");
    assert_eq!(pack.meta.version, "2026-12-25");
    for part in ["Wikidata", "CC0", "維基百科", "ver.1.4.2", "0123abcd"] {
        assert!(pack.meta.source.contains(part), "{:?}", pack.meta);
    }
    assert!(pack.meta.license.contains("CC BY-SA 4.0"));

    // 同一份快照每次產生同樣的檔案。
    let first = env.read("pack-other.txt");
    env.build();
    assert_eq!(env.read("pack-other.txt"), first);
}

#[test]
fn names_only_convertible_from_simplified_are_listed_as_pending_not_published() {
    let env = Env::new(
        "pending",
        &[
            // 詞組優先於單字、再換成台灣字形：「梦里」→「夢裏」→「夢裡」。
            ["Q1", "", "", "", "", "", "", "梦里飞龙", ""],
            // zh 沒有說是哪裡的用字，一樣要確認。
            ["Q2", "", "", "", "", "", "靈劍", "", ""],
            // 標成 zh-hant、zh-tw 但其實是簡體字，不能當成台灣譯名。
            ["Q3", "", "", "", "灵龙", "宝剑", "", "", ""],
            ["Q4", "", "", "", "", "龍劍", "", "", ""],
        ],
        &[],
    );
    let pack = env.build();

    assert_eq!(words(&pack), ["龍劍"]);
    let pending = env.read("pack.pending.tsv");
    let rows: Vec<&str> = pending.lines().filter(|l| !l.starts_with('#')).collect();
    let names: Vec<&str> = rows.iter().map(|l| l.split('\t').next().unwrap()).collect();
    assert_eq!(names, sorted(&["夢裡飛龍", "靈劍", "靈龍"]), "{pending}");
    assert!(
        rows.iter()
            .any(|r| r.contains("Q1") && r.contains("梦里飞龙"))
    );
    assert!(!env.read("pack-other.txt").contains("夢裡飛龍"));
}

#[test]
fn licensed_taiwan_names_win_and_mainland_names_never_get_in() {
    let group = |section, original, rule| {
        [
            "Module:CGroup/OnePiece",
            "111",
            "group",
            section,
            original,
            rule,
        ]
    };
    let env = Env::new(
        "licensed",
        &[
            // 條目的轉換規則寫明台灣譯名：連 zh-tw 標籤也以它為準。
            ["Q1", "龍劍 (動畫)", "", "", "龍劍", "龍劍", "", "", "龙剑"],
            // zh-hant 其實是中國譯名（路飛、蒙奇）。
            ["Q2", "", "", "", "", "蒙奇·D·路飛", "", "", ""],
            // 只有中國譯名，但轉換規則查得到台灣譯名。
            ["Q3", "", "", "", "", "", "", "", "精灵宝可梦"],
            // 名稱裡夾著中國譯名。
            ["Q4", "", "", "", "", "精靈寶可夢飛龍", "", "", ""],
            // 達爾的中國譯名是貝吉塔，別的項目也不能把它帶進來。
            ["Q5", "", "", "", "達爾", "", "", "", "贝吉塔"],
            ["Q6", "", "", "", "", "貝吉塔", "", "", ""],
            ["Q7", "", "", "", "", "貝塔", "", "", ""],
        ],
        &[
            [
                "龍劍 (動畫)",
                "222",
                "page",
                "",
                "",
                "zh-cn:龙剑;zh-tw:飛龍劍;",
            ],
            group("人物", "", "zh-hant:蒙奇;zh-cn:蒙奇;zh-tw:蒙其;zh-hk:莫奇;"),
            group("人物", "ルフィ", "zh-hant:路飛;zh-hans:路飞;zh-tw:魯夫;"),
            group("作品", "ポケモン", "zh-cn:精灵宝可梦; zh-tw:寶可夢;"),
            // 一般用語只用來換字，不是名稱。
            group("術語", "", "zh-cn:小人;zh-tw:小野人;"),
            // 單向規則沒有說這是台灣譯名。
            group("人物", "", "鬼人=>zh-cn:鬼;"),
        ],
    );
    let pack = env.build();

    assert_eq!(
        words(&pack),
        sorted(&["飛龍劍", "蒙其", "魯夫", "寶可夢", "達爾", "貝塔"])
    );
    let pending = env.read("pack.pending.tsv");
    for id in ["Q2", "Q4", "Q6"] {
        assert!(pending.contains(id), "{id}: {pending}");
    }

    // CC BY-SA 要標明出處：用到的頁面與修訂版本。
    let notice = env.read("pack.NOTICE.txt");
    for part in [
        "CC BY-SA 4.0",
        "Module:CGroup/OnePiece",
        "111",
        "龍劍 (動畫)",
        "222",
    ] {
        assert!(notice.contains(part), "{notice}");
    }
}

#[test]
fn names_are_cut_into_words_people_actually_type() {
    let env = Env::new(
        "pieces",
        &[
            ["Q1", "", "", "", "龍劍（動畫）", "", "", "", ""],
            ["Q2", "", "", "", "魯夫·D·達爾", "", "", "", ""],
            // 切掉數字後剩下的不是詞；夾著假名的不是中文名。
            ["Q3", "", "", "", "7人之刃", "", "", "", ""],
            ["Q4", "", "", "", "おジャ飛龍", "", "", "", ""],
            // 日文姓名也收只有名字的部分；姓氏以最長的為準，名字只有一個字時不拆。
            ["C5", "", "竈門炭治郎", "", "竈門炭治郎", "", "", "", ""],
            ["C6", "", "小野寺律", "", "小野寺律", "", "", "", ""],
            // 音譯的名字開頭剛好是日文姓氏的字，不拆。
            ["C7", "", "オノジ", "", "小野治郎", "", "", "", ""],
            ["Q8", "", "", "", "重雲", "", "", "", ""],
            // 一個字的姓氏太容易誤切（「龍宮」不是姓龍）。
            ["C10", "", "龍門レナ", "", "龍門奇夫", "", "", "", ""],
            // 作品名不是姓名。
            ["Q9", "", "小野飛龍", "", "小野飛龍", "", "", "", ""],
        ],
        &[],
    );
    let pack = env.build();

    assert_eq!(
        words(&pack),
        sorted(&[
            "龍劍",
            "魯夫",
            "達爾",
            "竈門炭治郎",
            "炭治郎",
            "小野寺律",
            "小野治郎",
            "重雲",
            "小野飛龍",
            "龍門奇夫"
        ])
    );
    // 讀音沒有把握的詞另外列出，方便校對。
    let readings = env.read("pack.readings.txt");
    assert!(
        readings.contains("重雲") && !readings.contains("龍劍"),
        "{readings}"
    );
}

#[test]
fn weaker_evidence_cannot_launder_a_mainland_name() {
    let group = |original, rule| {
        [
            "Module:CGroup/Games",
            "111",
            "group",
            "作品",
            original,
            rule,
        ]
    };
    let env = Env::new(
        "launder",
        &[
            // zh-tw 標籤是志工填的，也會填到中國譯名。
            ["Q1", "", "", "", "貝吉塔飛龍", "", "", "", ""],
            ["Q2", "", "", "", "達爾", "", "", "", ""],
        ],
        &[
            group("ベジータ", "zh-cn:贝吉塔;zh-tw:達爾;"),
            // 別的規則剛好只寫 zh-hant，不代表它在台灣這樣叫。
            group("Map", "zh-hans:飞龙;zh-hant:貝吉塔;"),
            // 台灣譯名的副標題切開後，剛好是另一個作品的中國譯名。
            group("ベジータ7", "zh-cn:贝吉塔7;zh-tw:達爾7 貝吉塔;"),
            // 台灣譯名只是多了副標題，簡短的寫法不算別的地方的譯名。
            group("", "zh-hk:路飛人;zh-tw:路飛人！重雲;"),
            // 只寫 zh-hant、又沒有相反證據的照收。
            group("", "zh-cn:龙;zh-hant:寶劍;"),
        ],
    );

    assert_eq!(
        words(&env.build()),
        sorted(&["達爾", "寶劍", "路飛人", "重雲"])
    );
    let pending = env.read("pack.pending.tsv");
    assert!(pending.contains("貝吉塔飛龍\t其他地區的譯名"), "{pending}");
}

#[test]
fn words_the_base_model_already_has_are_left_out() {
    // 收了只會改變和同音詞（大河）的先後，不會讓任何新的詞打得出來。
    let env = Env::new(
        "base",
        &[
            ["Q1", "", "", "", "大和", "", "", "", ""],
            ["Q2", "", "", "", "龍劍", "", "", "", ""],
            // 已經知道是台灣譯名，也不用再確認。
            ["Q3", "", "", "", "", "", "大和", "", ""],
        ],
        &[],
    );
    assert_eq!(words(&env.build()), ["龍劍"]);
    assert!(!env.read("pack.pending.tsv").contains("大和"));
}

#[test]
fn mainland_names_known_from_one_item_are_caught_in_the_others() {
    let env = Env::new(
        "duplicates",
        &[
            // 同一個作品的重複項目：只有第一個連到條目，條目的規則寫明台灣譯名。
            ["Q1", "達爾", "", "", "", "", "", "", "贝吉塔"],
            ["Q2", "", "", "", "貝吉塔", "", "", "", ""],
            // 系列名從副標題前面那一段看得出來，別的集數只有 zh-hant 時也要擋。
            ["Q3", "", "", "", "魯夫夫：飛龍", "", "", "", "路飞飞：飞龙"],
            ["Q4", "", "", "", "", "路飛飛：寶劍", "", "", ""],
            ["Q5", "", "", "", "", "路飛飛治郎", "", "", ""],
            // 來源沒有規則可以證明、我們自己列出的中國舊譯。
            ["Q6", "", "", "", "", "馬里奧飛龍", "", "", ""],
        ],
        &[["達爾", "222", "page", "", "", "zh-cn:贝吉塔;zh-tw:達爾;"]],
    );
    assert_eq!(words(&env.build()), sorted(&["達爾", "魯夫夫", "飛龍"]));
    let pending = env.read("pack.pending.tsv");
    for id in ["Q2", "Q4", "Q5", "Q6"] {
        assert!(pending.contains(id), "{id}: {pending}");
    }
}

#[test]
fn one_snapshot_is_divided_by_kind_and_by_series() {
    let env = Env::new(
        "parts",
        &[
            ["Q1", "", "", "", "龍劍", "", "", "", ""],
            // 角色 → 作品 → 系列，隔一層也算。
            ["C2", "", "竈門炭治郎", "", "竈門炭治郎", "", "", "", ""],
            // 沒有關聯，但名稱裡有系列的名稱。
            ["Q3", "", "", "", "寶可夢：飛龍", "", "", "", ""],
            // 招式不是作品。
            ["Q4", "", "", "", "鬼滅", "", "", "", ""],
            ["C5", "", "", "", "魯夫", "", "", "", ""],
        ],
        &[[
            "Module:CGroup/OnePiece",
            "111",
            "group",
            "人物",
            "",
            "zh-cn:路飞;zh-tw:達爾;",
        ]],
    );
    std::fs::write(
        env.dir.join("source/series.tsv"),
        "Q4\tP31\tQ99\nC2\tP1441\tQ1\nQ1\tP179\tQ900\nQ900\tP8345\tQ901\nQ901\tP361\tQ900\n",
    )
    .unwrap();
    env.build_parts(
        "# 註解\n\
         works\t作品名稱\t依類型\t龍劍|寶可夢|飛龍\t\t\t\n\
         characters\t角色名稱\t依類型\t魯夫|炭治郎|竈門炭治郎\t\t\t\n\
         sword\t龍劍\t依作品\t龍劍|炭治郎|竈門炭治郎\tQ901\t\t\n\
         mixed\t寶可夢與航海王\t依作品\t寶可夢|飛龍|達爾\t\t寶可夢\tOnePiece\n\
         other\t其他作品\t依作品\t鬼滅|魯夫\t\t\t\n",
    );
    let parts = ["works", "characters", "sword", "mixed", "other"].map(|id| env.part(id));

    assert_eq!(words(&parts[0]), sorted(&["龍劍", "寶可夢", "飛龍"]));
    assert_eq!(words(&parts[1]), sorted(&["魯夫", "炭治郎", "竈門炭治郎"]));
    assert_eq!(words(&parts[2]), sorted(&["龍劍", "炭治郎", "竈門炭治郎"]));
    assert_eq!(words(&parts[3]), sorted(&["寶可夢", "飛龍", "達爾"]));
    assert_eq!(words(&parts[4]), sorted(&["鬼滅", "魯夫"]));
    let meta = &parts[2].meta;
    assert_eq!(
        [&meta.name, &meta.category, &meta.order, &meta.samples],
        ["龍劍", "依作品", "3", "龍劍 炭治郎 竈門炭治郎"]
    );
}

/// 漏列的主題詞庫不會經過「不得變錯」閘門，也不會有錯誤訊息。
#[test]
fn the_gate_covers_every_official_pack() {
    let list = include_str!("../packs/anime-games.tsv");
    let rows = list.lines().filter(|l| !l.starts_with('#'));
    let mut expected: Vec<String> = rows
        .filter_map(|row| row.split_once('\t'))
        .map(|(id, _)| format!("data/packs/anime-games/anime-games-{id}.txt"))
        .chain(
            ["taiwan-places/taiwan-places", "slang/slang"].map(|id| format!("data/packs/{id}.txt")),
        )
        .collect();
    let config = include_str!("../../../gold/packs/official.json");
    let quoted = config.split('"').filter(|s| s.ends_with(".txt"));
    let mut listed: Vec<String> = quoted.map(str::to_owned).collect();
    expected.sort();
    listed.sort();
    assert_eq!(listed, expected);
}
