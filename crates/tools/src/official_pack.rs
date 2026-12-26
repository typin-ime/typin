//! 官方主題詞庫產生器：來源快照 → 主題詞庫（ADR 0012）。
//!
//! 快照由 `scripts/fetch-pack-sources.py` 從 Wikidata（CC0）、中文維基百科（CC BY-SA）與
//! OpenCC 的字典（Apache-2.0）產生，格式見 `docs/official-packs.md`。這裡只讀檔、不連網，
//! 同一份快照與基礎詞庫一定產生同樣的結果。
//!
//! 台灣譯名的優先順序（前面有就不看後面）：
//!
//! 1. 條目自己的字詞轉換規則明寫的 `zh-tw` 用字。
//! 2. Wikidata 的 `zh-tw` 標籤，但不能夾著已知的中國或香港譯名（三個字以上才比對）。
//! 3. 公共轉換組（CGroup）中，原文或中國譯名和這個項目相同的規則的 `zh-tw` 用字。
//! 4. Wikidata 的 `zh-hant` 標籤，但不能是、也不能夾著已知的中國或香港譯名。
//! 5. 都沒有：以 OpenCC 轉換，列為「待確認」，不進主題詞庫。
//!
//! 公共轉換組的台灣用字本身也收進主題詞庫；一般用語的段落除外。只寫 `zh-hant` 的規則
//! 照第 4 條檢查。
//!
//! 收下的詞再照 [`Division`] 分進小詞庫；一個詞可以在好幾個裡，沒有歸到任何系列的在
//! 「其他作品」，所以不會漏。

use crate::g2p::{G2p, han_clauses, is_han};
use crate::import_pack::{self, Import, SourceWord};
use crate::opencc::OpenCc;
use ime_core::UserDictData;
use ime_core::decoder::MAX_WORD_SYLLABLES;
use ime_learn::{PackMeta, PhrasePack};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;

/// 從這個字數起，名稱才夠獨特：可以跨作品比對，或在別的名稱裡面找。
const DISTINCTIVE_CHARS: usize = 3;

/// 來源裡沒有規則可以證明、但確定不是台灣譯名的寫法。發現漏網的就加在這裡。
const KNOWN_FOREIGN: [&str; 2] = ["口袋妖怪", "馬里奧"];

/// 一個小詞庫收哪些詞；依類型的和其他作品由代號決定，其餘是系列。
enum Kind {
    Works,
    Characters,
    /// 沒有歸到任何系列的。
    Other,
    Series(Series),
}

/// 怎麼認出屬於這個系列的詞，符合一項就算。
struct Series {
    /// Wikidata 上的系列或媒體企劃；項目直接或間接連到它。
    roots: Vec<String>,
    /// 名稱裡有這些字。
    titles: Vec<String>,
    /// 維基百科的公共轉換組，不含 `CGroup/`。
    groups: Vec<String>,
}

/// 切出來的一個小詞庫。
struct Part {
    id: String,
    name: String,
    category: String,
    samples: Vec<String>,
    kind: Kind,
}

/// 一個官方主題詞庫切成哪些小詞庫，依畫面上的順序。
pub struct Division(Vec<Part>);

impl Division {
    /// 清單的格式見 `crates/tools/packs/anime-games.tsv`。
    pub fn parse(file: &str, text: &str) -> Result<Self, String> {
        let list = |cell: &str| -> Vec<String> {
            let values = cell.split('|').filter(|v| !v.is_empty());
            values.map(str::to_owned).collect()
        };
        let mut parts: Vec<Part> = Vec::new();
        for [id, name, category, samples, roots, titles, groups] in rows::<7>(file, text)? {
            if parts.iter().any(|p| p.id == id) {
                return Err(format!("{file}：代號 {id} 重複"));
            }
            parts.push(Part {
                id: id.to_owned(),
                name: name.to_owned(),
                category: category.to_owned(),
                samples: list(samples),
                kind: match id {
                    "works" => Kind::Works,
                    "characters" => Kind::Characters,
                    "other" => Kind::Other,
                    _ => Kind::Series(Series {
                        roots: list(roots),
                        titles: list(titles),
                        groups: list(groups),
                    }),
                },
            });
        }
        if !parts.iter().any(|p| matches!(p.kind, Kind::Other)) {
            return Err(format!("{file}：要有 other，才不會漏詞"));
        }
        Ok(Self(parts))
    }

    fn series(&self) -> impl Iterator<Item = (usize, &Series)> {
        let parts = self.0.iter().enumerate();
        parts.filter_map(|(i, p)| match &p.kind {
            Kind::Series(series) => Some((i, series)),
            _ => None,
        })
    }
}

/// 一個詞從哪裡來，用來決定放進哪些小詞庫。
#[derive(Debug, Clone, Default)]
struct Origin {
    work: bool,
    character: bool,
    /// [`Division`] 裡的第幾個。
    series: BTreeSet<usize>,
}

impl Origin {
    fn belongs(&self, index: usize, kind: &Kind) -> bool {
        match kind {
            Kind::Works => self.work,
            Kind::Characters => self.character,
            Kind::Other => self.series.is_empty(),
            Kind::Series(_) => self.series.contains(&index),
        }
    }

    fn merge(&mut self, other: &Self) {
        self.work |= other.work;
        self.character |= other.character;
        self.series.extend(&other.series);
    }
}

/// 收下的詞與它們的來源。
type Words = BTreeMap<String, Origin>;

fn collect<'a>(words: &mut Words, pieces: impl Iterator<Item = &'a str>, origin: &Origin) {
    for piece in pieces {
        words.entry(piece.to_owned()).or_default().merge(origin);
    }
}

/// 一個 Wikidata 項目（作品、角色或招式）；沒有的欄位是空字串。
struct Item {
    /// 角色；作品與招式的名稱不能當姓名拆開。
    character: bool,
    id: String,
    /// 中文維基百科的條目名稱。
    page: String,
    ja: String,
    en: String,
    zh_tw: String,
    zh_hant: String,
    /// 沒有說是哪裡用字的標籤。
    zh: String,
    zh_hans: String,
    zh_cn: String,
}

/// 維基百科的一條字詞轉換規則：同一個名稱在各地的寫法。
struct Rule {
    page: String,
    revision: String,
    /// 公共轉換組的規則；否則只屬於 `page` 這個條目。
    group: bool,
    /// 一般用語的段落，不是作品或角色的名稱。
    term: bool,
    original: String,
    /// 明寫 `zh-tw`；否則只有 `zh-hant`，不能證明台灣這樣叫，也不能證明其他寫法不是台灣的。
    explicit: bool,
    taiwan: String,
    /// 其他地區的寫法，已轉成台灣字形；和台灣相同、或只是少了副標題的不列。
    foreign: Vec<String>,
    /// 所有寫法，已轉成台灣字形。
    all: Vec<String>,
}

/// 來源快照。
pub struct Snapshot {
    items: Vec<Item>,
    rules: Vec<Rule>,
    /// 項目 → 它出自的作品、所屬的系列等。
    related: HashMap<String, Vec<String>>,
    /// 招式與能力，不是作品的名稱。
    moves: HashSet<String>,
    /// 日文姓氏的漢字寫法。
    surnames: HashSet<String>,
    opencc: OpenCc,
    date: String,
    /// 作品關聯的取得日期。
    series_date: String,
    opencc_version: String,
    sha256: String,
}

/// 為什麼一個名稱還不能發布。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// 沒有台灣或正體標籤，由 OpenCC 轉換。
    Converted,
    /// 有正體標籤，但用的是、或夾著已知的其他地區譯名。
    Foreign,
}

/// 沒有把握是台灣譯名的名稱，不進主題詞庫。
pub struct Unconfirmed {
    pub name: String,
    pub why: Why,
    /// 來源的 Wikidata 編號與原本的標籤。
    pub id: String,
    pub label: String,
}

pub struct Build {
    pub import: Import,
    origins: Words,
    pub unconfirmed: Vec<Unconfirmed>,
    /// 用到的維基百科頁面與修訂版本。
    pub pages: BTreeMap<String, String>,
}

impl Snapshot {
    pub fn load(dir: &Path) -> Result<Self, String> {
        let read = |name: &str| {
            let path = dir.join(name);
            std::fs::read_to_string(&path).map_err(|e| {
                format!(
                    "{}: {e}（先執行 python scripts/fetch-pack-sources.py）",
                    path.display()
                )
            })
        };
        let opencc = OpenCc::new(
            &read("STPhrases.txt")?,
            &read("STCharacters.txt")?,
            &read("TWVariants.txt")?,
        );
        let items = rows::<10>("items.tsv", &read("items.tsv")?)?
            .into_iter()
            .map(|row| {
                let [kind, id, page, ja, en, zh_tw, zh_hant, zh, zh_hans, zh_cn] =
                    row.map(str::to_owned);
                Item {
                    character: kind == "character",
                    id,
                    page,
                    ja,
                    en,
                    zh_tw,
                    zh_hant,
                    zh,
                    zh_hans,
                    zh_cn,
                }
            })
            .collect();
        let rules = rows::<6>("rules.tsv", &read("rules.tsv")?)?
            .into_iter()
            .filter_map(|row| Rule::parse(row, &opencc))
            .collect();
        let mut related: HashMap<String, Vec<String>> = HashMap::new();
        let mut moves = HashSet::new();
        for [item, property, target] in rows::<3>("series.tsv", &read("series.tsv")?)? {
            if property == "P31" {
                moves.insert(item.to_owned());
            } else {
                let targets = related.entry(item.to_owned()).or_default();
                targets.push(target.to_owned());
            }
        }
        let source = read("source.tsv")?;
        let source = rows::<2>("source.tsv", &source)?;
        let field = |key: &str| {
            let row = source.iter().find(|[k, _]| *k == key);
            row.map(|[_, v]| (*v).to_owned())
                .ok_or_else(|| format!("source.tsv 沒有 {key}"))
        };
        Ok(Self {
            items,
            rules,
            related,
            moves,
            surnames: read("surnames.txt")?.lines().map(str::to_owned).collect(),
            date: field("date")?,
            series_date: field("series")?,
            opencc_version: field("opencc")?,
            sha256: field("sha256")?,
            opencc,
        })
    }

    /// 寫進每個小詞庫的中繼資料：來源版本與授權。
    fn meta(&self, group: &str) -> PackMeta {
        PackMeta {
            version: self.series_date.clone(),
            source: format!(
                "Wikidata（CC0 1.0）、中文維基百科（CC BY-SA 4.0）、OpenCC {}（Apache-2.0）；{} 取得，作品關聯 {} 取得，快照 SHA-256 {}",
                self.opencc_version, self.date, self.series_date, self.sha256
            ),
            license: "CC BY-SA 4.0".to_owned(),
            group: group.to_owned(),
            ..PackMeta::default()
        }
    }

    /// 把 `build` 的詞分進 `division` 的小詞庫，回傳代號與內容。代表詞不在裡面是錯誤。
    pub fn divide(
        &self,
        group: &str,
        build: &Build,
        division: &Division,
    ) -> Result<Vec<(String, PhrasePack)>, String> {
        let mut packs = Vec::new();
        let mut errors = Vec::new();
        for (index, part) in division.0.iter().enumerate() {
            let mut data = UserDictData::new();
            for (syllables, texts) in build.import.data.added() {
                for text in texts {
                    if build.origins[text].belongs(index, &part.kind) {
                        data.insert_added(syllables.clone(), text.clone());
                    }
                }
            }
            let words: HashSet<&String> = data.added().values().flatten().collect();
            let missing = part.samples.iter().filter(|s| !words.contains(s));
            let missing: Vec<&str> = missing.map(String::as_str).collect();
            if !missing.is_empty() {
                errors.push(format!(
                    "「{}」裡沒有這些代表詞：{}",
                    part.name,
                    missing.join("、")
                ));
            }
            let meta = PackMeta {
                name: part.name.clone(),
                category: part.category.clone(),
                order: (index + 1).to_string(),
                samples: part.samples.join(" "),
                ..self.meta(group)
            };
            let data = Arc::new(data);
            packs.push((part.id.clone(), PhrasePack { meta, data }));
        }
        if !errors.is_empty() {
            return Err(errors.join("\n"));
        }
        Ok(packs)
    }

    /// 依台灣譯名原則挑詞並標注音。
    pub fn build(&self, g2p: &G2p, division: &Division) -> Build {
        let mut words = Words::new();
        let membership = Membership::new(self, division);
        let mut pages = BTreeMap::new();
        let mut cite = |rule: &Rule| {
            pages.insert(rule.page.clone(), rule.revision.clone());
        };
        let names = Names::new(self);
        for rule in self.rules.iter().filter(|r| r.group && !r.term) {
            if rule.explicit || !names.is_foreign(&rule.taiwan) {
                let origin = membership.of_rule(rule);
                collect(&mut words, pieces(&rule.taiwan), &origin);
                cite(rule);
            }
        }

        // 先決定有明確台灣譯名的項目，才知道哪些寫法是其他地區的。
        let mut rest = Vec::new();
        let mut taiwan = HashSet::new();
        let mut foreign = HashSet::new();
        for item in &self.items {
            let name = if let Some(rule) = names.licensed(item) {
                cite(rule);
                &rule.taiwan
            } else if self.is_traditional(&item.zh_tw)
                && !contains_any(&names.foreign, &self.key(&item.zh_tw))
            {
                &item.zh_tw
            } else {
                rest.push(item);
                continue;
            };
            self.accept(item, name, &membership, &mut words);
            let name = self.key(name);
            for label in [&item.zh_hans, &item.zh_cn].map(|n| self.key(n)) {
                foreign.extend(series_names(&name, &label));
                foreign.insert(label);
            }
            taiwan.extend(han_clauses(&name).map(str::to_owned));
            taiwan.insert(name);
        }
        foreign.retain(|n| !n.is_empty() && !taiwan.contains(n));

        let mut unconfirmed = Vec::new();
        for item in rest {
            if let Some(rule) = names.grouped(item) {
                cite(rule);
                self.accept(item, &rule.taiwan, &membership, &mut words);
                continue;
            }
            let hant = &item.zh_hant;
            let key = self.key(hant);
            let is_foreign =
                foreign.contains(&key) || contains_any(&foreign, &key) || names.is_foreign(hant);
            if self.is_traditional(hant) && !is_foreign {
                self.accept(item, hant, &membership, &mut words);
                continue;
            }
            let labels = [&item.zh_tw, hant, &item.zh_hans, &item.zh_cn, &item.zh];
            if let Some(label) = labels.into_iter().find(|l| !l.is_empty()) {
                let traditional = [&item.zh_tw, hant].iter().any(|n| self.is_traditional(n));
                unconfirmed.push(Unconfirmed {
                    name: self.opencc.convert(label),
                    why: if traditional {
                        Why::Foreign
                    } else {
                        Why::Converted
                    },
                    id: item.id.clone(),
                    label: label.clone(),
                });
            }
        }
        // 別的項目已經證明是台灣譯名的，不必再確認。
        unconfirmed.retain(|u: &Unconfirmed| {
            let mut parts = pieces(&u.name).peekable();
            parts.peek().is_some() && !parts.all(|p| words.contains_key(p))
        });
        unconfirmed.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));

        // 最後一道檢查：台灣譯名切開後的一段，也不能是其他地區的譯名（《惡靈古堡7 生化危機》）。
        // 基礎模型有的詞本來就打得出來；再加分只會改變它和同音詞的先後（「大和」與「大河」）。
        let source: Vec<SourceWord> = words
            .keys()
            .filter(|w| !g2p.has_word(w) && !names.is_foreign_word(w))
            .map(|text| SourceWord {
                text: text.clone(),
                reading: None,
            })
            .collect();
        Build {
            import: import_pack::import(g2p, &source),
            origins: words,
            unconfirmed,
            pages,
        }
    }

    /// 收下一個項目的台灣譯名；日文姓名另外收只有名字的部分（「竈門炭治郎」的「炭治郎」）。
    fn accept(&self, item: &Item, name: &str, membership: &Membership, words: &mut Words) {
        let origin = membership.of_item(item, name);
        let name = bare(name);
        collect(words, pieces(name), &origin);
        if !item.character || !name.chars().all(is_han) {
            return;
        }
        // 只看日文寫法也以漢字姓氏開頭的，否則「馬力歐」會被當成姓馬。一個字的姓不拆，
        // 因為姓氏表不完整時會切錯（「龍宮」不是姓龍）。
        let ja: Vec<char> = item.ja.chars().collect();
        let surname = (2..=ja.len())
            .rev()
            .find(|&n| self.surnames.contains(&ja[..n].iter().collect::<String>()));
        if let Some(n) = surname {
            let given: String = name.chars().skip(n).collect();
            collect(words, pieces(&given), &origin);
        }
    }

    /// 真的是正體字的標籤；有些標成正體的其實是簡體。
    fn is_traditional(&self, label: &str) -> bool {
        !label.is_empty() && !self.opencc.has_simplified(label)
    }

    /// 比對用的寫法：去掉消歧義的括號、轉成台灣字形。
    fn key(&self, name: &str) -> String {
        self.opencc.convert(bare(name))
    }

    /// 隨主題詞庫散佈的授權與出處說明。
    pub fn notice(&self, name: &str, build: &Build) -> String {
        let mut out = format!(
            "主題詞庫「{name}」（{}）由 ime-tools build-pack 產生。\n\n\
             授權：CC BY-SA 4.0（https://creativecommons.org/licenses/by-sa/4.0/deed.zh-hant）\n\n\
             來源：\n\
             - Wikidata（https://www.wikidata.org/），CC0 1.0，{} 取得，作品關聯 {} 取得\n\
             - OpenCC {}（https://github.com/BYVoid/OpenCC），Apache-2.0，只用來比對與轉換字形\n\
             - 中文維基百科，CC BY-SA 4.0；取出下列頁面的字詞轉換規則中的台灣用字，並標上注音。\n  \
             各頁面的作者見其編輯歷史，原文在 https://zh.wikipedia.org/w/index.php?oldid=<修訂版本>\n\n\
             修訂版本\t頁面\n",
            self.series_date, self.date, self.series_date, self.opencc_version
        );
        for (page, revision) in &build.pages {
            let _ = writeln!(out, "{revision}\t{page}");
        }
        out
    }
}

/// 判斷一個項目或一條規則屬於哪些系列。
struct Membership<'s> {
    snapshot: &'s Snapshot,
    /// 系列的 Wikidata 編號 → 第幾個小詞庫。
    roots: HashMap<&'s str, usize>,
    /// 公共轉換組 → 第幾個小詞庫。
    groups: HashMap<&'s str, usize>,
    /// 名稱裡的字，已轉成比對用的寫法。
    titles: Vec<(String, usize)>,
}

impl<'s> Membership<'s> {
    fn new(snapshot: &'s Snapshot, division: &'s Division) -> Self {
        let (mut roots, mut groups, mut titles) = (HashMap::new(), HashMap::new(), Vec::new());
        for (i, series) in division.series() {
            roots.extend(series.roots.iter().map(|r| (r.as_str(), i)));
            groups.extend(series.groups.iter().map(|g| (g.as_str(), i)));
            titles.extend(
                series
                    .titles
                    .iter()
                    .map(|t| (snapshot.opencc.convert(t), i)),
            );
        }
        Self {
            snapshot,
            roots,
            groups,
            titles,
        }
    }

    fn of_item(&self, item: &Item, name: &str) -> Origin {
        let mut series = self.of_name(name);
        let mut seen = HashSet::from([item.id.as_str()]);
        let mut next = vec![item.id.as_str()];
        while let Some(id) = next.pop() {
            series.extend(self.roots.get(id));
            for target in self.snapshot.related.get(id).into_iter().flatten() {
                if seen.insert(target) {
                    next.push(target);
                }
            }
        }
        Origin {
            work: !item.character && !self.snapshot.moves.contains(&item.id),
            character: item.character,
            series,
        }
    }

    fn of_rule(&self, rule: &Rule) -> Origin {
        let mut series = self.of_name(&rule.taiwan);
        let group = rule.page.split_once("CGroup/").map_or("", |(_, name)| name);
        series.extend(self.groups.get(group));
        Origin {
            series,
            ..Origin::default()
        }
    }

    fn of_name(&self, name: &str) -> BTreeSet<usize> {
        let key = self.snapshot.key(name);
        let found = self.titles.iter().filter(|(t, _)| key.contains(t.as_str()));
        found.map(|(_, i)| *i).collect()
    }
}

/// 從轉換規則查台灣譯名與其他地區的譯名。
struct Names<'s> {
    snapshot: &'s Snapshot,
    /// 條目名稱 → 條目自己的規則。
    by_page: HashMap<&'s str, Vec<&'s Rule>>,
    /// 原文或其他地區的譯名 → 公共轉換組的規則。
    by_name: HashMap<&'s str, &'s Rule>,
    /// 規則裡其他地區的譯名：公共轉換組，以及條目為自己的名稱寫的規則。剛好也是
    /// 台灣譯名的不算。
    foreign: HashSet<String>,
}

impl<'s> Names<'s> {
    fn new(snapshot: &'s Snapshot) -> Self {
        let mut by_page: HashMap<_, Vec<_>> = HashMap::new();
        let mut by_name = HashMap::new();
        let mut foreign = HashSet::from(KNOWN_FOREIGN.map(|n| snapshot.key(n)));
        let distinctive = |n: &&str| n.chars().count() >= DISTINCTIVE_CHARS;
        for rule in snapshot.rules.iter().filter(|r| r.explicit) {
            if !rule.group {
                by_page.entry(rule.page.as_str()).or_default().push(rule);
                continue;
            }
            foreign.extend(rule.foreign.iter().cloned());
            if !rule.term {
                let names = rule.foreign.iter().chain([&rule.original]);
                for name in names.map(String::as_str).filter(distinctive) {
                    by_name.entry(name).or_insert(rule);
                }
            }
        }
        let mut names = Self {
            snapshot,
            by_page,
            by_name,
            foreign,
        };
        let licensed: Vec<&Rule> = snapshot
            .items
            .iter()
            .filter_map(|item| names.licensed(item))
            .collect();
        for rule in &licensed {
            names.foreign.extend(rule.foreign.iter().cloned());
        }
        let groups = snapshot.rules.iter().filter(|r| r.group && r.explicit);
        for rule in groups.chain(licensed) {
            names.foreign.remove(&snapshot.key(&rule.taiwan));
        }
        names
    }

    /// 條目自己的規則裡，寫的就是這個項目的名稱的那一條。
    fn licensed(&self, item: &Item) -> Option<&'s Rule> {
        let rules = self.by_page.get(item.page.as_str())?;
        let names = [
            &item.page,
            &item.zh_tw,
            &item.zh_hant,
            &item.zh,
            &item.zh_hans,
            &item.zh_cn,
        ]
        .map(|n| self.snapshot.key(n));
        let is_name = |v: &String| names.contains(v);
        rules.iter().copied().find(|r| r.all.iter().any(is_name))
    }

    /// 公共轉換組裡，原文或其他地區的譯名和這個項目相同的規則。
    fn grouped(&self, item: &Item) -> Option<&'s Rule> {
        let original = [bare(&item.ja), bare(&item.en)];
        let foreign = [&item.zh_cn, &item.zh_hans, &item.zh].map(|n| self.snapshot.key(n));
        let mut names = original
            .into_iter()
            .chain(foreign.iter().map(String::as_str));
        names.find_map(|n| self.by_name.get(n).copied())
    }

    /// 名稱是其他地區的譯名，或夾著一個。
    fn is_foreign(&self, name: &str) -> bool {
        let key = self.snapshot.key(name);
        han_clauses(&key).any(|piece| self.foreign.contains(piece))
            || contains_any(&self.foreign, &key)
    }

    /// 整個詞就是一個夠獨特的其他地區譯名。
    fn is_foreign_word(&self, word: &str) -> bool {
        word.chars().count() >= DISTINCTIVE_CHARS && self.foreign.contains(&self.snapshot.key(word))
    }
}

/// `text` 裡有 `names` 的任何一個。兩個字的名稱不算，太容易和別的作品的角色同名。
fn contains_any(names: &HashSet<String>, text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    (DISTINCTIVE_CHARS..=chars.len()).any(|n| {
        chars
            .windows(n)
            .any(|part| names.contains(&part.iter().collect::<String>()))
    })
}

/// 台灣譯名與其他地區的譯名分段相同時，不一樣的那幾段（「極速快感：…」與「極品飛車：…」的
/// 「極品飛車」），用來認出同系列的其他作品。
fn series_names(taiwan: &str, foreign: &str) -> Vec<String> {
    let taiwan: Vec<&str> = han_clauses(taiwan).collect();
    let foreign: Vec<&str> = han_clauses(foreign).collect();
    if taiwan.len() != foreign.len() {
        return Vec::new();
    }
    let differs = |(t, f): &(&str, &str)| !t.contains(f) && f.chars().count() >= DISTINCTIVE_CHARS;
    let pairs = taiwan.into_iter().zip(foreign);
    pairs.filter(differs).map(|(_, f)| f.to_owned()).collect()
}

impl Rule {
    /// 沒有台灣用字的規則回傳 `None`。單向規則（`甲=>zh-tw:乙`）只說怎麼換字，不採用。
    fn parse(
        [page, revision, scope, section, original, rule]: [&str; 6],
        opencc: &OpenCc,
    ) -> Option<Self> {
        let variants: Vec<(&str, &str)> = rule
            .split(';')
            .filter(|part| !part.contains("=>"))
            .filter_map(|part| part.split_once(':'))
            .map(|(lang, text)| (lang.trim(), text.trim()))
            .filter(|(_, text)| !text.is_empty())
            .collect();
        let find = |lang| variants.iter().find(|(l, _)| *l == lang).map(|(_, t)| *t);
        let explicit = find("zh-tw");
        let taiwan = explicit.or_else(|| find("zh-hant"))?;
        if opencc.has_simplified(taiwan) {
            return None;
        }
        let taiwan_key = opencc.convert(taiwan);
        let all: Vec<String> = variants.iter().map(|(_, t)| opencc.convert(t)).collect();
        Some(Self {
            page: page.to_owned(),
            revision: revision.to_owned(),
            group: scope == "group",
            term: ["術語", "用語", "术语", "用语"]
                .iter()
                .any(|t| section.contains(t)),
            original: original.to_owned(),
            explicit: explicit.is_some(),
            taiwan: taiwan.to_owned(),
            foreign: all
                .iter()
                .filter(|t| !taiwan_key.contains(t.as_str()))
                .cloned()
                .collect(),
            all,
        })
    }
}

/// 「待確認」清單的內容（TSV）。
pub fn unconfirmed_tsv(list: &[Unconfirmed]) -> String {
    let mut out = String::from(
        "# 待確認：沒有把握是台灣譯名的名稱，不在主題詞庫裡\n# 欄位：台灣字形的名稱\t原因\tWikidata 編號\t原本的標籤\n",
    );
    for u in list {
        let why = match u.why {
            Why::Converted => "沒有正體標籤",
            Why::Foreign => "其他地區的譯名",
        };
        let _ = writeln!(out, "{}\t{why}\t{}\t{}", u.name, u.id, u.label);
    }
    out
}

/// 讀音要校對的詞：收進主題詞庫但沒有把握的，以及查不到讀音而沒收的。
pub fn readings_report(import: &Import) -> String {
    let mut out = String::from("# 已收進主題詞庫，注音沒有把握\n");
    out.push_str(&import_pack::pending_comments(&import.pending));
    out.push_str("# 沒有收：有字查不到讀音\n");
    for (text, chars) in &import.unreadable {
        let _ = writeln!(out, "{text}\t{chars}");
    }
    out
}

/// 去掉名稱後面消歧義的括號。
fn bare(name: &str) -> &str {
    let end = name.find(['(', '（']).filter(|&i| i > 0);
    name[..end.unwrap_or(name.len())].trim()
}

/// 名稱裡打得出來的詞：在標點、空白與英數字處切開。
///
/// 緊接在數字後面的不收（「7人之刃」的「人之刃」），夾著假名的名稱整個不收。
fn pieces(name: &str) -> impl Iterator<Item = &str> {
    let name = if name.chars().any(is_kana) {
        ""
    } else {
        bare(name)
    };
    han_clauses(name).filter(move |p| {
        let before = &name[..p.as_ptr() as usize - name.as_ptr() as usize];
        (2..=MAX_WORD_SYLLABLES).contains(&p.chars().count())
            && !before.ends_with(|c: char| c.is_ascii_digit())
    })
}

/// 平假名與片假名；中文名字的間隔號有時寫成片假名的「・」，不算。
fn is_kana(c: char) -> bool {
    matches!(c, '\u{3041}'..='\u{30FF}') && c != '・'
}

/// 讀 TSV；`#` 開頭的行是註解。
pub(crate) fn rows<'a, const N: usize>(
    file: &str,
    text: &'a str,
) -> Result<Vec<[&'a str; N]>, String> {
    text.lines()
        .enumerate()
        .filter(|(_, line)| !line.is_empty() && !line.starts_with('#'))
        .map(|(i, line)| {
            let cells: Vec<&str> = line.split('\t').collect();
            let count = cells.len();
            cells
                .try_into()
                .map_err(|_| format!("{file} 第 {} 行有 {count} 欄，應為 {N} 欄", i + 1))
        })
        .collect()
}
