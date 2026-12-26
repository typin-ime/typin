//! 官方主題詞庫「台灣地名與路名」的產生器：來源快照 → 主題詞庫。
//!
//! 快照由 `scripts/fetch-place-sources.py` 從政府開放資料產生，格式見 `docs/official-packs.md`。
//! 這裡只讀檔、不連網，同一份快照與基礎詞庫一定產生同樣的結果。
//!
//! 地名很多、又常和一般詞或彼此同音，全部收進來會讓原本打對的句子變錯，所以：
//!
//! 1. 異體字統一成現在通用的寫法，見 [`VARIANTS`]。
//! 2. 兩個字的只收縣市與鄉鎮市區，其他的太容易在一般句子裡湊出來。
//! 3. 基礎模型有同音詞的不收（「員山」與「圓山」），「公路」的同音詞也不收。
//! 4. 「某某里」和「某某裡」同音。「某某」是一般的詞時，基礎模型看過它後面接「里」比接「裡」
//!    多才收：收「中正里」，不收「布袋里」。
//! 5. 地名彼此同音時只收一個：最多鄉鎮市區在用的，一樣多時取比較常用的字。

use crate::g2p::{Doubt, G2p, Reason};
use crate::import_pack::{Import, Pending, is_word};
use crate::official_pack::rows;
use ime_core::{BaseDict, Dictionary, Syllable, WordId};
use ime_learn::{PackMeta, PhrasePack};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;

const NAME: &str = "台灣地名與路名";
const LICENSE: &str = "政府資料開放授權條款第 1 版";
const LICENSE_URL: &str = "https://data.gov.tw/license";

/// 設定介面顯示的代表詞：不開這個主題詞庫會打錯的。一定要在主題詞庫裡。
const SAMPLES: [&str; 5] = ["福興路", "漁港路", "茄苳路", "員集路", "北勢里"];

/// 同一個地名在官方資料裡的不同寫法 → 現在通用的字。意思不同的字（庄與莊、裡與里）不列。
const VARIANTS: [(char, char); 22] = [
    ('臺', '台'),
    ('脚', '腳'),
    ('舘', '館'),
    ('恒', '恆'),
    ('猪', '豬'),
    ('塩', '鹽'),
    ('双', '雙'),
    ('売', '殼'),
    ('壳', '殼'),
    ('庒', '莊'),
    ('豊', '豐'),
    ('啓', '啟'),
    ('邨', '村'),
    ('内', '內'),
    ('鷄', '雞'),
    ('凉', '涼'),
    ('卧', '臥'),
    ('温', '溫'),
    ('峯', '峰'),
    ('梹', '檳'),
    ('\u{2011E}', '二'),
    // 注音符號的ㄧ，看起來像「一」。
    ('ㄧ', '一'),
];

/// 詞典沒有或標錯的地名用字，不管在哪裡都這樣念。
const CORRECTED: [(char, &str); 4] = [
    ('荖', "ㄌㄠˇ"),
    ('槺', "ㄎㄤ"),
    ('磘', "ㄧㄠˊ"),
    ('嵵', "ㄕˊ"),
];

/// 破音字落單時，在地名裡怎麼念。常有兩種念法的都收，怎麼打都對。
const IN_PLACE_NAMES: [(&str, &str); 14] = [
    ("一庄", "ㄧ ㄓㄨㄤ"),
    ("長重", "ㄔㄤˊ ㄔㄨㄥˊ"),
    ("中興和華溪", "ㄓㄨㄥ ㄒㄧㄥ ㄏㄜˊ ㄏㄨㄚˊ ㄒㄧ"),
    ("埔尾場橫圳", "ㄆㄨˇ ㄨㄟˇ ㄔㄤˇ ㄏㄥˊ ㄗㄨㄣˋ"),
    ("埤隘墘澄屏", "ㄆㄧˊ ㄞˋ ㄑㄧㄢˊ ㄔㄥˊ ㄆㄧㄥˊ"),
    ("樂盛勝強行", "ㄌㄜˋ ㄕㄥˋ ㄕㄥˋ ㄑㄧㄤˊ ㄒㄧㄥˊ"),
    ("朝虎結好角", "ㄔㄠˊ ㄏㄨˇ ㄐㄧㄝˊ ㄏㄠˇ ㄐㄧㄠˇ"),
    ("地都間什燕", "ㄉㄧˋ ㄉㄨ ㄐㄧㄢ ㄕˊ ㄧㄢˋ"),
    ("得校會家舍", "ㄉㄜˊ ㄒㄧㄠˋ ㄏㄨㄟˋ ㄐㄧㄚ ㄕㄜˋ"),
    ("曾分教龜麗", "ㄗㄥ ㄈㄣ ㄐㄧㄠˋ ㄍㄨㄟ ㄌㄧˋ"),
    ("梧丁大多施", "ㄨˊ ㄉㄧㄥ ㄉㄚˋ ㄉㄨㄛ ㄕ"),
    ("子頭仔崗茄", "ㄗˇ ㄊㄡˊ ㄗˇ ㄍㄤ ㄐㄧㄚ"),
    ("芎蚵柏亞濟", "ㄑㄩㄥ ㄜˊ ㄅㄛˊ ㄧㄚˋ ㄐㄧˋ"),
    ("寧省雪法思", "ㄋㄧㄥˊ ㄕㄥˇ ㄒㄩㄝˇ ㄈㄚˇ ㄙ"),
];

/// [`IN_PLACE_NAMES`] 裡另外一種也常聽到的念法。
const ALSO: [(char, &str); 13] = [
    ('子', "ㄗ˙"),
    ('仔', "ㄗㄞˇ"),
    ('頭', "ㄊㄡ˙"),
    ('重', "ㄓㄨㄥˋ"),
    ('圳', "ㄓㄣˋ"),
    ('埤', "ㄅㄟ"),
    ('崗', "ㄍㄤˇ"),
    ('茄', "ㄑㄧㄝˊ"),
    ('蚵', "ㄎㄜ"),
    ('柏', "ㄅㄞˇ"),
    ('亞', "ㄧㄚˇ"),
    ('濟', "ㄐㄧˇ"),
    ('隘', "ㄜˋ"),
];

/// 就算詞典的詞已經標了讀音，也要照 [`IN_PLACE_NAMES`] 兩種都收的字。
const ALWAYS_BOTH: [char; 3] = ['埤', '圳', '子'];

/// 詞的分數（log10）高於這個值就算常用。
const COMMON_WORD: f64 = -5.0;

/// 不收的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    /// 兩個字，不是縣市或鄉鎮市區。
    Short,
    /// 和這個一般的詞同音。
    Common(String),
    /// 和這個更多地方在用的地名同音。
    Rarer(String),
    /// 有打不出來的字，或太長。
    Unusable,
}

pub struct Build {
    pub import: Import,
    pub dropped: BTreeMap<String, Why>,
}

/// 來源快照。
pub struct Snapshot {
    /// 地名 → 有這個地名的鄉鎮市區。
    names: BTreeMap<String, BTreeSet<String>>,
    /// 縣市與鄉鎮市區，連同去掉「縣」「鄉」等字的叫法。
    districts: HashSet<String>,
    date: String,
    roads: String,
    sha256: String,
}

impl Snapshot {
    pub fn load(dir: &Path) -> Result<Self, String> {
        let read = |name: &str| {
            let path = dir.join(name);
            std::fs::read_to_string(&path).map_err(|e| {
                format!(
                    "{}: {e}（先執行 python scripts/fetch-place-sources.py）",
                    path.display()
                )
            })
        };
        let source = read("source.tsv")?;
        let source = rows::<2>("source.tsv", &source)?;
        let field = |key: &str| {
            let row = source.iter().find(|[k, _]| *k == key);
            row.map(|[_, v]| (*v).to_owned())
                .ok_or_else(|| format!("source.tsv 沒有 {key}"))
        };
        let mut out = Self {
            names: BTreeMap::new(),
            districts: HashSet::new(),
            date: field("date")?,
            roads: field("roads")?,
            sha256: field("sha256")?,
        };
        for [county, town, village] in rows::<3>("places.tsv", &read("places.tsv")?)? {
            let place = format!("{county}{town}");
            out.add(village, &place);
            for name in [county, town] {
                out.add_district(name, &place);
                // 「太麻里鄉」平常只說「太麻里」；「東區」這種去掉就只剩一個字。
                let mut short = name.chars();
                short.next_back();
                if short.clone().count() >= 2 {
                    out.add_district(short.as_str(), &place);
                }
            }
        }
        for [_, place, road] in rows::<3>("roads.tsv", &read("roads.tsv")?)? {
            out.add(road, place);
        }
        Ok(out)
    }

    fn add(&mut self, name: &str, place: &str) {
        let places = self.names.entry(usual(name)).or_default();
        places.insert(place.to_owned());
    }

    fn add_district(&mut self, name: &str, place: &str) {
        self.add(name, place);
        self.districts.insert(usual(name));
    }

    pub fn build(&self, g2p: &G2p, dict: &BaseDict<'_>) -> Build {
        let readings = Readings::new(g2p, dict);
        let mut import = Import::default();
        let mut dropped = BTreeMap::new();
        let mut by_reading: BTreeMap<Vec<Syllable>, Vec<&str>> = BTreeMap::new();
        let mut taken: HashMap<Vec<Syllable>, String> = HashMap::new();
        for name in self.names.keys().map(String::as_str) {
            // 基礎模型有的詞本來就打得出來；再加分只會改變它和同音詞的先後。
            if g2p.has_word(name) {
                continue;
            }
            if !is_word(name) {
                dropped.insert(name.to_owned(), Why::Unusable);
                continue;
            }
            if self.is_too_short(name) {
                dropped.insert(name.to_owned(), Why::Short);
                continue;
            }
            let (all, doubts) = match readings.of(name) {
                Ok(found) => found,
                Err(unknown) => {
                    import.unreadable.push((name.to_owned(), unknown));
                    continue;
                }
            };
            let first = all[0].clone();
            let mut clash = None;
            for reading in all {
                if let Some(word) = readings.common_word(name, &reading) {
                    // 比它少見的同音地名也不收：不收「中德里」，就不能冒出「忠德里」。
                    taken.insert(reading, word.clone());
                    clash = Some(word);
                } else {
                    by_reading.entry(reading).or_default().push(name);
                }
            }
            if let Some(word) = clash {
                dropped.insert(name.to_owned(), Why::Common(word));
            }
            if !doubts.is_empty() {
                import.pending.push(Pending {
                    text: name.to_owned(),
                    syllables: first,
                    doubts,
                });
            }
        }

        let mut kept = HashSet::new();
        for (reading, mut names) in by_reading {
            if let Some(word) = taken.get(&reading) {
                let common = |n: &str| (n.to_owned(), Why::Common(word.clone()));
                dropped.extend(names.into_iter().map(common));
                continue;
            }
            names.sort_by(|a, b| {
                let rank = |n: &str| (self.districts.contains(n), self.names[n].len());
                let score = |n: &str| g2p.score(n).unwrap_or(f64::MIN);
                let order = rank(b).cmp(&rank(a));
                order
                    .then_with(|| score(b).total_cmp(&score(a)))
                    .then(a.cmp(b))
            });
            let best = names[0];
            kept.insert(best);
            import.data.insert_added(reading, best.to_owned());
            for name in &names[1..] {
                dropped.insert((*name).to_owned(), Why::Rarer(best.to_owned()));
            }
        }
        // 只要有一種念法收了就算有收。
        dropped.retain(|name, _| !kept.contains(name.as_str()));
        import.pending.retain(|p| kept.contains(p.text.as_str()));
        import.words = kept.len();
        Build { import, dropped }
    }

    fn is_too_short(&self, name: &str) -> bool {
        name.chars().count() == 2 && !self.districts.contains(name)
    }

    /// 只有一個詞庫的群組：名稱和群組相同，設定介面顯示成一般的一包。
    pub fn pack(&self, build: &Build) -> Result<PhrasePack, String> {
        let words: HashSet<&str> = build
            .import
            .data
            .added()
            .values()
            .flatten()
            .map(String::as_str)
            .collect();
        let missing: Vec<&str> = SAMPLES.into_iter().filter(|s| !words.contains(s)).collect();
        if !missing.is_empty() {
            return Err(format!("沒有這些代表詞：{}", missing.join("、")));
        }
        Ok(PhrasePack {
            meta: PackMeta {
                name: NAME.to_owned(),
                version: self.date.clone(),
                source: format!(
                    "內政部戶政司、內政部國土測繪中心；{} 取得，全國路名資料 {} 年版，快照 SHA-256 {}",
                    self.date, self.roads, self.sha256
                ),
                license: LICENSE.to_owned(),
                group: NAME.to_owned(),
                samples: SAMPLES.join(" "),
                ..PackMeta::default()
            },
            data: Arc::new(build.import.data.clone()),
        })
    }

    /// 隨主題詞庫散佈的出處說明；授權要求照這個格式標示提供機關。
    pub fn notice(&self) -> String {
        let year = &self.date[..4];
        format!(
            "主題詞庫「{NAME}」（{}）由 ime-tools build-places 產生：取出地名，統一異體字並標上注音。\n\n\
             來源：\n\
             - 內政部戶政司 {year} 全國路名資料（{} 年版）\n  https://data.gov.tw/dataset/35321\n\
             - 內政部國土測繪中心 {year} 代碼服務－縣市、鄉鎮市區與村里清單（{} 取得）\n  \
             https://data.gov.tw/dataset/102011、https://data.gov.tw/dataset/102017\n\n\
             此開放資料依政府資料開放授權條款 (Open Government Data License) 進行公眾釋出，\
             使用者於遵守本條款各項規定之前提下，得利用之。\n\
             政府資料開放授權條款：{LICENSE_URL}\n",
            self.date, self.roads, self.date
        )
    }
}

/// 地名的讀音，以及它們和一般詞的衝突。
struct Readings<'g> {
    g2p: &'g G2p,
    dict: &'g BaseDict<'g>,
    /// 基礎模型裡的詞。
    ids: HashMap<&'g str, WordId>,
    /// 破音字落單時在地名裡的念法，第一個最常用。
    lone: HashMap<char, Vec<Syllable>>,
    highway: Vec<Syllable>,
}

impl<'g> Readings<'g> {
    fn new(g2p: &'g G2p, dict: &'g BaseDict<'g>) -> Self {
        let mut lone: HashMap<char, Vec<Syllable>> = HashMap::new();
        for (chars, zhuyin) in IN_PLACE_NAMES {
            for (c, s) in chars.chars().zip(zhuyin.split(' ')) {
                lone.entry(c).or_default().push(syllable(s));
            }
        }
        for (c, s) in ALSO {
            lone.entry(c).or_default().push(syllable(s));
        }
        Self {
            g2p,
            dict,
            ids: dict.entries().map(|(_, p)| (p.text, p.word)).collect(),
            lone,
            highway: ["ㄍㄨㄥ", "ㄌㄨˋ"].map(syllable).into(),
        }
    }

    /// 所有要收的讀音（第一個最常用）與還沒有把握的字；有字查不到讀音時回傳那些字。
    fn of(&self, name: &str) -> Result<(Vec<Vec<Syllable>>, Vec<Doubt>), String> {
        let corrected = |c: char| CORRECTED.iter().find(|(k, _)| *k == c).map(|(_, s)| *s);
        // 詞典沒有的字先換成一定有的，標完再換回來。
        let known: String = name
            .chars()
            .map(|c| corrected(c).map_or(c, |_| '里'))
            .collect();
        let Some((syllables, mut doubts)) = self.g2p.annotate(&known) else {
            let unknown = |c: &char| self.g2p.char_readings(*c).is_empty();
            return Err(known.chars().filter(unknown).collect());
        };
        let mut all = vec![syllables];
        for (i, c) in name.chars().enumerate() {
            if let Some(s) = corrected(c) {
                all.iter_mut().for_each(|r| r[i] = syllable(s));
            }
        }
        for (index, c) in name.chars().enumerate() {
            if ALWAYS_BOTH.contains(&c) && doubts.iter().all(|d| d.index != index) {
                doubts.push(Doubt {
                    index,
                    reason: Reason::Polyphone,
                    readings: Vec::new(),
                });
            }
        }
        doubts.retain(|doubt| {
            let c = name.chars().nth(doubt.index).expect("within the name");
            let Some(choices) = self.lone.get(&c) else {
                return corrected(c).is_none();
            };
            all = choices
                .iter()
                .flat_map(|&s| {
                    all.iter().map(move |r| {
                        let mut r = r.clone();
                        r[doubt.index] = s;
                        r
                    })
                })
                .collect();
            false
        });
        Ok((all, doubts))
    }

    /// 這個地名這樣念時，會蓋掉哪個一般的詞。
    fn common_word(&self, name: &str, reading: &[Syllable]) -> Option<String> {
        if let Some(phrase) = self.dict.phrases(reading).first() {
            return Some(phrase.text.to_owned());
        }
        if let Some(stem) = name.strip_suffix('里') {
            return self.is_said_inside(stem).then(|| format!("{stem}裡"));
        }
        // 「新北橫公路」不能變成「新北恆公路」，「中豐公路」不能變成「中豐功路」；
        // 前兩個字本身很常用的（「成功路」）不會這樣。
        let common_stem = |stem| self.g2p.score(stem).is_some_and(|s| s > COMMON_WORD);
        let clash = reading.ends_with(&self.highway)
            && !name.strip_suffix('路').is_some_and(common_stem)
            && (!name.ends_with("公路") || reading.len() <= self.highway.len() + 1);
        clash.then(|| "公路".to_owned())
    }

    /// `stem` 是一般的詞，而且沒有證據說後面多半接「里」。
    fn is_said_inside(&self, stem: &str) -> bool {
        let Some(&stem) = self.ids.get(stem) else {
            return false;
        };
        let after = |next| {
            let next = self.ids.get(next)?;
            self.dict.bigram(stem, *next)
        };
        match (after("里"), after("裡")) {
            (Some(village), Some(inside)) => village <= inside,
            (village, _) => village.is_none(),
        }
    }
}

fn syllable(zhuyin: &str) -> Syllable {
    zhuyin.parse().expect("valid zhuyin")
}

/// 沒有收的地名與原因（TSV）。
pub fn dropped_tsv(dropped: &BTreeMap<String, Why>) -> String {
    let mut out = String::from("# 沒有收進主題詞庫的地名\n# 欄位：地名\t原因\n");
    for (name, why) in dropped {
        let why = match why {
            Why::Short => "只有兩個字".to_owned(),
            Why::Common(word) => format!("和「{word}」同音"),
            Why::Rarer(place) => format!("和更多地方在用的「{place}」同音"),
            Why::Unusable => "有打不出來的字，或字數不合".to_owned(),
        };
        let _ = writeln!(out, "{name}\t{why}");
    }
    out
}

/// 現在通用的寫法。
fn usual(name: &str) -> String {
    let replace = |c| VARIANTS.iter().find(|(from, _)| *from == c);
    name.chars()
        .map(|c| replace(c).map_or(c, |(_, to)| *to))
        .collect()
}
