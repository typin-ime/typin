//! 「台灣地名與路名」產生器 CLI：來源快照 → 主題詞庫檔與沒收的清單。

use std::path::PathBuf;
use std::process::Command;

use ime_core::{DictBuilder, Syllable, Variant};
use ime_learn::PhrasePack;

fn syl(s: &str) -> Vec<Syllable> {
    s.split_whitespace().map(|x| x.parse().unwrap()).collect()
}

struct Built {
    dir: PathBuf,
}

impl Built {
    /// 代表詞一定要在裡面，所以每次都加上。
    fn new(tag: &str, places: &str, roads: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("ime-build-places-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let source = dir.join("source");
        std::fs::create_dir_all(&source).unwrap();
        let write = |name: &str, text: String| std::fs::write(source.join(name), text).unwrap();
        write("places.tsv", format!("甲縣\t乙鄉\t北勢里\n{places}"));
        let samples = ["福興路", "漁港路", "茄苳路", "員集路"];
        let samples = samples.map(|s| format!("甲縣\t甲縣乙鄉\t{s}\n"));
        write("roads.tsv", samples.concat() + roads);
        write(
            "source.tsv",
            "date\t2026-12-26\nroads\t115\nsha256\t0123abcd\n".into(),
        );

        let mut b = DictBuilder::new();
        let chars = "福ㄈㄨˊ 興ㄒㄧㄥ 路ㄌㄨˋ 漁ㄩˊ 港ㄍㄤˇ 苳ㄉㄨㄥ 員ㄩㄢˊ 集ㄐㄧˊ 北ㄅㄟˇ 勢ㄕˋ \
                     里ㄌㄧˇ 甲ㄐㄧㄚˇ 乙ㄧˇ 縣ㄒㄧㄢˋ 鄉ㄒㄧㄤ 民ㄇㄧㄣˊ 全ㄑㄩㄢˊ 權ㄑㄩㄢˊ 街ㄐㄧㄝ \
                     山ㄕㄢ 腳ㄐㄧㄠˇ 台ㄊㄞˊ 西ㄒㄧ 中ㄓㄨㄥ 忠ㄓㄨㄥ 正ㄓㄥˋ 布ㄅㄨˋ 袋ㄉㄞˋ 不ㄅㄨˋ \
                     功ㄍㄨㄥ 公ㄍㄨㄥ 豐ㄈㄥ 成ㄔㄥˊ 冬ㄉㄨㄥ 子ㄗ˙ 子ㄗˇ 茄ㄑㄧㄝˊ 茄ㄐㄧㄚ 長ㄓㄤˇ 長ㄔㄤˊ \
                     埔ㄆㄨˇ 新ㄒㄧㄣ 德ㄉㄜˊ";
        for entry in chars.split_whitespace() {
            let c = entry.chars().next().unwrap();
            let zhuyin = &entry[c.len_utf8()..];
            b.add_phrase(&c.to_string(), &syl(zhuyin), -4.0, Variant::Primary);
        }
        for (text, zhuyin, log_prob) in [
            ("裡", "ㄌㄧˇ", -3.0),
            ("中正", "ㄓㄨㄥ ㄓㄥˋ", -4.7),
            ("中德", "ㄓㄨㄥ ㄉㄜˊ", -5.5),
            ("布袋", "ㄅㄨˋ ㄉㄞˋ", -5.5),
            ("東山", "ㄉㄨㄥ ㄕㄢ", -5.0),
            ("公路", "ㄍㄨㄥ ㄌㄨˋ", -4.0),
            ("成功", "ㄔㄥˊ ㄍㄨㄥ", -3.5),
            ("豐功", "ㄈㄥ ㄍㄨㄥ", -7.0),
            ("台西鄉", "ㄊㄞˊ ㄒㄧ ㄒㄧㄤ", -6.0),
        ] {
            b.add_phrase(text, &syl(zhuyin), log_prob, Variant::Primary);
        }
        b.add_bigram("中正", "里", -2.0);
        b.add_bigram("布袋", "裡", -2.0);
        std::fs::write(dir.join("base.dict"), b.build()).unwrap();

        let out = Command::new(env!("CARGO_BIN_EXE_ime-tools"))
            .arg("build-places")
            .arg("--source")
            .arg(&source)
            .arg("--dict")
            .arg(dir.join("base.dict"))
            .arg("--out")
            .arg(dir.join("out"))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        Self { dir }
    }

    fn read(&self, suffix: &str) -> String {
        std::fs::read_to_string(self.dir.join(format!("out/taiwan-places{suffix}"))).unwrap()
    }

    fn pack(&self) -> PhrasePack {
        PhrasePack::parse(self.read(".txt").as_bytes()).unwrap()
    }

    fn has(&self, word: &str) -> bool {
        self.pack()
            .data
            .added()
            .values()
            .flatten()
            .any(|w| w == word)
    }

    fn readings(&self, word: &str) -> Vec<String> {
        let pack = self.pack();
        let of_word = pack
            .data
            .added()
            .iter()
            .filter(|(_, w)| w.iter().any(|w| w == word));
        let text = |r: &Vec<Syllable>| r.iter().map(ToString::to_string).collect::<Vec<_>>();
        of_word.map(|(r, _)| text(r).join(" ")).collect()
    }
}

impl Drop for Built {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn the_name_more_towns_use_wins_over_its_homophones() {
    let roads = "甲縣\t甲縣乙鄉\t民全街\n甲縣\t甲縣乙鄉\t民權街\n甲縣\t甲縣丙鄉\t民權街\n";
    let built = Built::new("homophones", "", roads);
    assert!(built.has("民權街"));
    assert!(!built.has("民全街"));
    let dropped = built.read(".dropped.tsv");
    assert!(
        dropped.contains("民全街\t和更多地方在用的「民權街」同音"),
        "{dropped}"
    );
}

#[test]
fn variant_characters_become_the_usual_ones() {
    let built = Built::new(
        "variants",
        "",
        "甲縣\t甲縣乙鄉\t臺西路\n甲縣\t甲縣乙鄉\t山脚路\n",
    );
    assert!(built.has("台西路") && !built.has("臺西路"));
    assert!(built.has("山腳路") && !built.has("山脚路"));
}

#[test]
fn villages_do_not_replace_the_word_for_inside() {
    let places = "甲縣\t乙鄉\t中正里\n甲縣\t乙鄉\t布袋里\n甲縣\t乙鄉\t中德里\n甲縣\t乙鄉\t忠德里\n";
    let built = Built::new("inside", places, "");
    assert!(built.has("中正里"), "後面只看過「里」");
    assert!(!built.has("布袋里"), "後面只看過「裡」");
    assert!(!built.has("中德里"), "沒有證據");
    assert!(!built.has("忠德里"), "和不收的「中德里」同音");
}

#[test]
fn names_that_sound_like_common_words_are_left_out() {
    let roads = "甲縣\t甲縣乙鄉\t豐功路\n甲縣\t甲縣乙鄉\t成功路\n甲縣\t甲縣乙鄉\t新埔\n";
    let built = Built::new("common", "甲縣\t冬山鄉\t北勢里\n", roads);
    assert!(built.has("成功路"));
    assert!(!built.has("豐功路"), "和「公路」同音");
    assert!(built.has("冬山鄉"));
    assert!(!built.has("冬山"), "和「東山」同音");
    assert!(!built.has("新埔"), "兩個字，不是鄉鎮市區");
}

#[test]
fn place_readings_are_used_for_characters_with_several() {
    let built = Built::new(
        "readings",
        "",
        "甲縣\t甲縣乙鄉\t長興街\n甲縣\t甲縣乙鄉\t山子腳\n",
    );
    assert_eq!(built.readings("長興街"), ["ㄔㄤˊ ㄒㄧㄥ ㄐㄧㄝ"]);
    assert_eq!(built.readings("山子腳").len(), 2, "ㄗˇ 與 ㄗ˙ 都收");
}

#[test]
fn the_pack_is_a_group_of_its_own_and_names_its_sources() {
    let built = Built::new("meta", "", "");
    let meta = built.pack().meta;
    assert_eq!(meta.name, meta.group);
    assert_eq!(meta.version, "2026-12-26");
    let notice = built.read(".NOTICE.txt");
    for part in [
        "內政部戶政司 2026",
        "內政部國土測繪中心 2026",
        "https://data.gov.tw/license",
    ] {
        assert!(notice.contains(part), "{notice}");
    }
}
