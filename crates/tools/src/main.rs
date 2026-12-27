//! ime-tools：資料管線 CLI。

use ime_learn::{PackStore, PhrasePack, default_user_dict_path, packs_dir_beside};
use ime_tools::{
    autogold, context, emoji, g2p::G2p, import_pack, libchewing, official_pack, other_ime, places,
    review,
};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Instant;

const USAGE: &str = "usage:
  ime-tools build-dict [--source <dict/chewing_v4 資料夾>] [--out <詞庫檔>] [--rev <來源 commit>]
  ime-tools build-gold [--lexicon <dict/chewing_v4 資料夾>] [--corpus <Common Voice zh-TW 資料夾>] [--out <評測句檔>] [--rev <語料 commit>]
  ime-tools build-context [--lexicon <dict/chewing_v4 資料夾>] [--list <條目清單>] [--corpus <條目文字資料夾>] [--out <評測句檔>] [--per-article <每篇最多幾句>]
  ime-tools review-gold [--lexicon <dict/chewing_v4 資料夾>] [--input <自動標註集 TSV>] [--out <黃金集 TSV>] [--rejected <略過清單>] [--sample <目標句數>] [--port <埠號>]
  ime-tools build-pack [--source <來源快照資料夾>] [--name <群組名稱>] [--parts <小詞庫清單>] [--dict <基礎詞庫檔>] [--out <輸出資料夾>]
  ime-tools build-places [--source <來源快照資料夾>] [--dict <基礎詞庫檔>] [--out <輸出資料夾>]
  ime-tools build-emoji [--source <zh_Hant.xml 與 emoji-test.txt 所在資料夾>] [--cldr <CLDR 版本>] [--out <表情資料檔>]
  ime-tools import-pack --input <文字檔、CSV、TSV 或其他輸入法的使用者詞庫> [--name <名稱>] [--column <欄名或第幾欄>] [--version <版本>] [--source <來源>] [--license <授權>] [--dict <基礎詞庫檔>] [--dir <主題詞庫資料夾>]
  ime-tools install-packs --from <一個群組的資料夾> [--dir <主題詞庫資料夾>]
  ime-tools packs [--dir <主題詞庫資料夾>]
  ime-tools enable-pack --name <主題詞庫> [--dir <主題詞庫資料夾>]
  ime-tools disable-pack --name <主題詞庫> [--dir <主題詞庫資料夾>]
  ime-tools update-key --out <存私鑰的檔案>
  ime-tools build-update --key <私鑰檔> --serial <編號，例如 2026122601> --packs <typin-data 的 packs 資料夾> [--data <資料檔資料夾>] [--out <輸出資料夾>]
  ime-tools build-msi --files <要安裝的檔案> --actions <ime_setup.dll> [--icon <圖示>] [--out <MSI 檔>] [--version <版本>] [--fail true]
  ime-tools build-cab --files <資料夾> --out <CAB 檔>
主題詞庫資料夾預設是 %APPDATA%\\Typin\\packs（引擎讀取的位置）。";

type Error = Box<dyn std::error::Error>;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("build-dict") => build_dict(&args[1..]),
        Some("build-gold") => build_gold(&args[1..]),
        Some("build-context") => build_context(&args[1..]),
        Some("review-gold") => review_gold(&args[1..]),
        Some("build-pack") => build_official_pack(&args[1..]),
        Some("build-places") => build_places(&args[1..]),
        Some("build-emoji") => build_emoji(&args[1..]),
        Some("import-pack") => import_personal_pack(&args[1..]),
        Some("install-packs") => install_packs(&args[1..]),
        Some("packs") => list_packs(&args[1..]),
        Some("enable-pack") => switch_pack(&args[1..], true),
        Some("disable-pack") => switch_pack(&args[1..], false),
        #[cfg(windows)]
        Some("update-key") => new_update_key(&args[1..]),
        #[cfg(windows)]
        Some("build-update") => build_update(&args[1..]),
        #[cfg(windows)]
        Some("build-msi") => build_msi(&args[1..]),
        #[cfg(windows)]
        Some("build-cab") => build_cab(&args[1..]),
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// 解析 `--flag value` 形式的參數；`defaults` 列出所有允許的旗標與預設值。
fn flags(args: &[String], defaults: &[(&str, &str)]) -> Result<HashMap<String, String>, Error> {
    let mut values: HashMap<String, String> = defaults
        .iter()
        .map(|&(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let name = flag.strip_prefix("--").unwrap_or(flag);
        if !values.contains_key(name) {
            return Err(format!("unknown flag {flag}\n{USAGE}").into());
        }
        let value = it
            .next()
            .ok_or_else(|| format!("{flag} needs a value\n{USAGE}"))?;
        values.insert(name.to_owned(), value.clone());
    }
    Ok(values)
}

#[cfg(windows)]
fn new_update_key(args: &[String]) -> Result<(), Error> {
    let f = flags(args, &[("out", "")])?;
    let out = required(&f, "out")?;
    let public = ime_tools::release::new_key(Path::new(out))?;
    println!("私鑰已存到 {out}");
    println!("遺失或外流都很麻煩：備份一份，不要放進 repo，也不要傳給別人。");
    println!("公鑰（可以公開，寫進 crates/update/src/lib.rs 的 RELEASE_KEYS）：");
    println!("{public}");
    Ok(())
}

#[cfg(windows)]
fn build_update(args: &[String]) -> Result<(), Error> {
    use ime_tools::release;
    let f = flags(
        args,
        &[
            ("key", ""),
            ("serial", ""),
            ("packs", ""),
            ("data", "data"),
            ("out", "target/update"),
        ],
    )?;
    let key = release::read_key(Path::new(required(&f, "key")?))?;
    let serial = required(&f, "serial")?.parse()?;
    let (packs, out) = (required(&f, "packs")?, &f["out"]);
    let manifest = release::build(
        Path::new(&f["data"]),
        Path::new(packs),
        serial,
        &key,
        Path::new(out),
    )?;
    let files = manifest.files.iter();
    let bytes: usize = files
        .chain(manifest.packs.iter().map(|pack| &pack.file))
        .map(|file| file.size)
        .sum();
    println!(
        "{out}：編號 {serial}，資料檔 {} 個、主題詞庫 {} 個，共 {:.1} MB",
        manifest.files.len(),
        manifest.packs.len(),
        bytes as f64 / 1e6
    );
    if !release::is_release_key(&key.public()) {
        println!("注意：RELEASE_KEYS 裡沒有這把公鑰，正式的程式不會接受這次更新");
    }
    Ok(())
}

/// 平常用 `scripts/build-installer.ps1`，它會先準備好檔案。
#[cfg(windows)]
fn build_msi(args: &[String]) -> Result<(), Error> {
    use ime_tools::msi;
    let f = flags(
        args,
        &[
            ("files", ""),
            ("actions", ""),
            ("icon", "settings/icons/icon.ico"),
            ("out", "target/installer/Typin.msi"),
            ("version", ime_setup::VERSION),
            ("fail", ""),
        ],
    )?;
    let sources = msi::Sources {
        files: Path::new(required(&f, "files")?),
        actions: Path::new(required(&f, "actions")?),
        icon: Path::new(&f["icon"]),
        version: &f["version"],
        fails: f["fail"] == "true",
    };
    msi::build(&sources, Path::new(&f["out"]))?;
    println!("{}", f["out"]);
    Ok(())
}

#[cfg(windows)]
fn build_cab(args: &[String]) -> Result<(), Error> {
    let f = flags(args, &[("files", ""), ("out", "")])?;
    let (files, out) = (required(&f, "files")?, required(&f, "out")?);
    ime_tools::msi::cab_folder(Path::new(files), Path::new(out))?;
    Ok(())
}

/// 沒有預設值、一定要給的旗標。
#[cfg(windows)]
fn required<'a>(flags: &'a HashMap<String, String>, name: &str) -> Result<&'a str, Error> {
    match flags[name].as_str() {
        "" => Err(format!("--{name} is required\n{USAGE}").into()),
        value => Ok(value),
    }
}

fn build_dict(args: &[String]) -> Result<(), Error> {
    let f = flags(
        args,
        &[
            ("source", "data/libchewing-data/dict/chewing_v4"),
            ("out", "data/base.dict"),
            ("rev", "(unknown)"),
        ],
    )?;
    let out = PathBuf::from(&f["out"]);

    let start = Instant::now();
    let conversion = libchewing::convert(Path::new(&f["source"]))?;
    let r = &conversion.report;
    std::fs::write(&out, &conversion.bytes)?;
    let notice_path = out.with_extension("dict.NOTICE.txt");
    std::fs::write(&notice_path, libchewing::notice(r, &f["rev"]))?;

    println!("詞庫版本     {}", r.lexicon_version);
    println!("詞條         {}", r.entries);
    println!("補充詞       {}", r.added);
    println!("略過的記錄   {}", r.skipped_records);
    println!(
        "缺 unigram   {}（使用 {:.2}）",
        r.missing_unigram, r.floor_log_prob
    );
    println!(
        "bigram       保留 {}、略過 {}",
        r.bigrams_kept, r.bigrams_skipped
    );
    println!(
        "輸出         {} ({:.1} MB)",
        out.display(),
        conversion.bytes.len() as f64 / 1e6
    );
    println!("以 tsi 補 unigram {}", r.filled_from_tsi);
    println!("缺 unigram 抽樣 {}", r.missing_samples.join(" "));
    println!("授權說明     {}", notice_path.display());
    println!("耗時         {:.1?}", start.elapsed());
    Ok(())
}

/// 由新酷音 v4 詞庫建立 G2P，並回傳詞庫版本。
fn load_g2p(lexicon: &str) -> Result<(G2p, String), Error> {
    let lexicon = Path::new(lexicon);
    let mut lex_report = libchewing::Report::default();
    let entries = libchewing::read_entries(&lexicon.join("dictionary"), &mut lex_report)?;
    let unigrams = libchewing::read_unigrams(&lexicon.join("tsi_unigram.arpa"))?;
    let floor = unigrams.values().copied().fold(0.0, f32::min) - 1.0;
    let g2p = G2p::new(&entries, &unigrams, floor);
    Ok((g2p, lex_report.lexicon_version))
}

fn build_gold(args: &[String]) -> Result<(), Error> {
    let f = flags(
        args,
        &[
            ("lexicon", "data/libchewing-data/dict/chewing_v4"),
            ("corpus", "data/corpora/common-voice/server/data/zh-TW"),
            ("out", "data/gold/auto-commonvoice.tsv"),
            ("rev", "(unknown)"),
        ],
    )?;
    let start = Instant::now();
    let (g2p, lexicon_version) = load_g2p(&f["lexicon"])?;

    // 所有 .txt，略過 singleword-benchmark（單字清單，沒有句子）。
    let corpus = Path::new(&f["corpus"]);
    let mut files: Vec<PathBuf> = std::fs::read_dir(corpus)
        .map_err(|e| format!("{}: {e}", corpus.display()))?
        .map(|e| e.map(|e| e.path()))
        .collect::<Result<_, _>>()?;
    files.retain(|p| {
        p.extension().is_some_and(|x| x == "txt") && !p.to_string_lossy().contains("benchmark")
    });
    files.sort();

    let mut report = autogold::Report::default();
    let mut seen = HashSet::new();
    let mut sentences = Vec::new();
    for path in &files {
        let text = std::fs::read_to_string(path)?;
        let name = path.file_name().unwrap().to_string_lossy();
        let source = format!("commonvoice-zh-TW/{name}");
        sentences.extend(autogold::build(
            &g2p,
            text.lines(),
            "cv",
            &source,
            &mut seen,
            &mut report,
        ));
    }

    let mut out = String::new();
    writeln!(
        out,
        "# 自動標註集：Mozilla Common Voice zh-TW 句子（CC0 1.0）"
    )?;
    writeln!(
        out,
        "# 語料：https://github.com/common-voice/common-voice/tree/{}/server/data/zh-TW",
        f["rev"]
    )?;
    writeln!(
        out,
        "# 注音：ime-tools build-gold，以新酷音 v4 詞庫（{}）做斷詞與讀音；未經人工校對",
        lexicon_version
    )?;
    writeln!(out, "# 欄位：id\tstatus\ttext\tzhuyin\tsource\tnote")?;
    for s in &sentences {
        writeln!(out, "{s}")?;
    }
    let out_path = PathBuf::from(&f["out"]);
    if let Some(dir) = out_path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&out_path, out)?;

    println!("語料檔       {}", files.len());
    println!("行數         {}", report.lines);
    println!("子句         {}", report.clauses);
    println!(
        "略過         長度或重複 {}、含詞典沒有的字 {}",
        report.skipped_length_or_duplicate, report.skipped_unknown_chars
    );
    println!("寫入         {}", report.written);
    println!(
        "含讀音歧義詞 {}（{:.1}%）",
        report.with_ambiguous_words,
        100.0 * report.with_ambiguous_words as f64 / report.written.max(1) as f64
    );
    println!("輸出         {}", out_path.display());
    println!("耗時         {:.1?}", start.elapsed());
    Ok(())
}

fn build_context(args: &[String]) -> Result<(), Error> {
    let f = flags(
        args,
        &[
            ("lexicon", "data/libchewing-data/dict/chewing_v4"),
            ("list", "gold/context/zhwiki-revisions.txt"),
            ("corpus", "data/corpora/zhwiki"),
            ("out", "data/context/auto-zhwiki.tsv"),
            ("per-article", "10"),
        ],
    )?;
    let per_article: usize = f["per-article"]
        .parse()
        .map_err(|_| format!("--per-article 須為正整數：{}", f["per-article"]))?;
    let start = Instant::now();
    let (g2p, lexicon_version) = load_g2p(&f["lexicon"])?;
    let list = std::fs::read_to_string(&f["list"]).map_err(|e| format!("{}: {e}", f["list"]))?;
    let articles = context::parse_list(&list).map_err(|e| format!("{}: {e}", f["list"]))?;

    let mut seen = HashSet::new();
    let mut report = context::Report::default();
    let mut sentences = Vec::new();
    for a in &articles {
        let path = Path::new(&f["corpus"]).join(format!("{}.txt", a.revision));
        let text = std::fs::read_to_string(&path).map_err(|e| {
            format!(
                "{}: {e}（先執行 python scripts/fetch-context-corpus.py）",
                path.display()
            )
        })?;
        sentences.extend(context::build(
            &g2p,
            &text,
            &a.source(),
            per_article,
            &mut seen,
            &mut report,
        ));
    }

    let mut out = String::from(
        "# 上下文評測集（自動標註）：中文維基百科優良條目，台灣正體\n\
         # 授權：CC BY-SA 4.0；每句的 source 欄是「zhwiki/條目名稱@修訂版本」\n",
    );
    writeln!(
        out,
        "# 注音：ime-tools build-context，以新酷音 v4 詞庫（{lexicon_version}）標註；未經人工校對"
    )?;
    writeln!(
        out,
        "# 欄位：id\tstatus\ttext\tzhuyin\tsource\tnote\tsurrounding"
    )?;
    for s in &sentences {
        writeln!(out, "{s}")?;
    }
    let out_path = PathBuf::from(&f["out"]);
    if let Some(dir) = out_path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&out_path, out)?;

    println!("條目         {}", articles.len());
    println!("可用子句     {}", report.eligible);
    println!(
        "略過         重複 {}、含詞典沒有的字 {}",
        report.duplicates, report.unknown_chars
    );
    println!("寫入         {}", sentences.len());
    println!("輸出         {}", out_path.display());
    println!("耗時         {:.1?}", start.elapsed());
    Ok(())
}

fn review_gold(args: &[String]) -> Result<(), Error> {
    let f = flags(
        args,
        &[
            ("lexicon", "data/libchewing-data/dict/chewing_v4"),
            ("input", "data/gold/auto-commonvoice.tsv"),
            ("out", "gold/verified.tsv"),
            ("rejected", "data/gold/review-rejected.txt"),
            ("sample", "2000"),
            ("port", "3847"),
        ],
    )?;

    let target: usize = f["sample"]
        .parse()
        .map_err(|_| format!("--sample 須為正整數：{}", f["sample"]))?;
    let port: u16 = f["port"]
        .parse()
        .map_err(|_| format!("--port 須為 0–65535：{}", f["port"]))?;

    let start = Instant::now();
    let (g2p, _) = load_g2p(&f["lexicon"])?;

    let input_path = Path::new(&f["input"]);
    let candidates = if input_path.exists() {
        let content = std::fs::read_to_string(input_path)?;
        ime_core::gold::parse(&content)?
    } else {
        eprintln!(
            "警告：找不到 {}，僅載入既有黃金集（可用 build-gold 產生自動標註集）",
            input_path.display()
        );
        Vec::new()
    };

    let store = review::ReviewStore::load(
        g2p,
        candidates,
        PathBuf::from(&f["out"]),
        PathBuf::from(&f["rejected"]),
        target,
    )?;

    let verified = store
        .items
        .iter()
        .filter(|i| i.status == review::ReviewStatus::Verified)
        .count();
    let pending = store
        .items
        .iter()
        .filter(|i| i.status == review::ReviewStatus::Pending)
        .count();

    let listener = review::bind(port)?;
    let addr = listener.local_addr()?;
    println!("黃金集校對工具已啟動（載入耗時 {:.1?}）", start.elapsed());
    println!("網址         http://{addr}");
    println!("輸出檔案     {}", f["out"]);
    println!("目前進度     已確認 {verified} / 目標 {target}（待校對 {pending}）");
    println!("按 Ctrl+C 結束（每次確認皆已即時寫入磁碟）");

    review::serve(listener, Arc::new(Mutex::new(store)));
    Ok(())
}

/// 由來源快照產生官方主題詞庫（ADR 0012）。
fn build_official_pack(args: &[String]) -> Result<(), Error> {
    let f = flags(
        args,
        &[
            ("source", "data/corpora/anime-games"),
            ("name", "動漫與遊戲"),
            ("parts", "crates/tools/packs/anime-games.tsv"),
            ("dict", "data/base.dict"),
            ("out", "data/packs/anime-games"),
        ],
    )?;
    let snapshot = official_pack::Snapshot::load(Path::new(&f["source"]))?;
    let dict_bytes = std::fs::read(&f["dict"]).map_err(|e| format!("{}: {e}", f["dict"]))?;
    let g2p = G2p::from_base(&ime_core::BaseDict::from_bytes(&dict_bytes)?);
    let parts = std::fs::read_to_string(&f["parts"]).map_err(|e| format!("{}: {e}", f["parts"]))?;
    let division = official_pack::Division::parse(&f["parts"], &parts)?;
    let build = snapshot.build(&g2p, &division);
    let packs = snapshot.divide(&f["name"], &build, &division)?;

    let out = PathBuf::from(&f["out"]);
    let prefix = out.file_name().ok_or("--out 要是資料夾")?.to_string_lossy();
    let file = |suffix: &str| out.join(format!("{prefix}{suffix}"));
    std::fs::create_dir_all(&out)?;
    // 清單裡拿掉的小詞庫不留在資料夾裡。
    for entry in std::fs::read_dir(&out)? {
        let path = entry?.path();
        let old = std::fs::read(&path)
            .ok()
            .and_then(|b| PhrasePack::parse(&b).ok());
        if old.is_some_and(|p| p.meta.group == f["name"]) {
            std::fs::remove_file(&path)?;
        }
    }
    let pending = file(".pending.tsv");
    let readings = file(".readings.txt");
    let notice = file(".NOTICE.txt");
    std::fs::write(&pending, official_pack::unconfirmed_tsv(&build.unconfirmed))?;
    std::fs::write(&readings, official_pack::readings_report(&build.import))?;
    std::fs::write(&notice, snapshot.notice(&f["name"], &build))?;
    println!("收進主題詞庫 {} 個詞", build.import.words);
    println!(
        "待確認       {} 個名稱，不在主題詞庫裡：{}",
        build.unconfirmed.len(),
        pending.display()
    );
    println!(
        "讀音沒有把握 {} 個詞；查不到讀音而沒收的 {} 個：{}",
        build.import.pending.len(),
        build.import.unreadable.len(),
        readings.display()
    );
    println!("授權說明     {}", notice.display());
    println!("小詞庫       {} 個", packs.len());
    for (id, pack) in packs {
        let words: usize = pack.data.added().values().map(Vec::len).sum();
        println!("  {words:>6} {}", pack.meta.name);
        std::fs::write(file(&format!("-{id}.txt")), pack.to_text())?;
    }
    println!("輸出         {}", out.display());
    Ok(())
}

/// 由政府開放資料的快照產生官方主題詞庫「台灣地名與路名」。
fn build_places(args: &[String]) -> Result<(), Error> {
    let f = flags(
        args,
        &[
            ("source", "data/corpora/taiwan-places"),
            ("dict", "data/base.dict"),
            ("out", "data/packs/taiwan-places"),
        ],
    )?;
    let snapshot = places::Snapshot::load(Path::new(&f["source"]))?;
    let dict_bytes = std::fs::read(&f["dict"]).map_err(|e| format!("{}: {e}", f["dict"]))?;
    let dict = ime_core::BaseDict::from_bytes(&dict_bytes)?;
    let build = snapshot.build(&G2p::from_base(&dict), &dict);
    let pack = snapshot.pack(&build)?;

    let out = PathBuf::from(&f["out"]);
    let file = |suffix: &str| out.join(format!("taiwan-places{suffix}"));
    std::fs::create_dir_all(&out)?;
    std::fs::write(file(".txt"), pack.to_text())?;
    std::fs::write(file(".NOTICE.txt"), snapshot.notice())?;
    std::fs::write(file(".dropped.tsv"), places::dropped_tsv(&build.dropped))?;
    let readings = official_pack::readings_report(&build.import);
    std::fs::write(file(".readings.txt"), readings)?;
    println!("收進主題詞庫 {} 個詞", build.import.words);
    println!("沒有收       {} 個", build.dropped.len());
    println!("讀音沒有把握 {} 個詞", build.import.pending.len());
    println!("查不到讀音   {} 個", build.import.unreadable.len());
    println!("輸出         {}", out.display());
    Ok(())
}

/// 安裝或更新一整個群組的官方主題詞庫。
fn install_packs(args: &[String]) -> Result<(), Error> {
    let f = flags(args, &[("from", ""), ("dir", "")])?;
    if f["from"].is_empty() {
        return Err(format!("install-packs 需要 --from\n{USAGE}").into());
    }
    let count = pack_store(&f["dir"])?.install_group(Path::new(&f["from"]))?;
    println!("已安裝 {count} 個小詞庫");
    Ok(())
}

/// 由 CLDR 與 emoji-test.txt 產生表情符號的中文關鍵字檔（來源網址見 data/emoji.NOTICE.txt）。
fn build_emoji(args: &[String]) -> Result<(), Error> {
    let f = flags(
        args,
        &[
            ("source", "data/corpora/emoji"),
            ("cldr", "48"),
            ("out", "data/emoji.txt"),
        ],
    )?;
    let read = |name: &str| {
        let path = Path::new(&f["source"]).join(name);
        std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))
    };
    let (emoji, report) = emoji::build(&read("zh_Hant.xml")?, &read("emoji-test.txt")?);
    std::fs::write(&f["out"], emoji::to_text(&emoji, &f["cldr"]))?;
    println!("表情         {}", emoji.len());
    println!("沒有中文名稱 {}", report.unnamed.join(" "));
    println!("輸出         {}", f["out"]);
    Ok(())
}

/// 主題詞庫資料夾：`--dir`，省略時是引擎預設讀取的那個。
fn pack_store(dir: &str) -> Result<PackStore, Error> {
    if !dir.is_empty() {
        return Ok(PackStore::open(dir));
    }
    let user_dict = default_user_dict_path().ok_or("找不到 %APPDATA%，請用 --dir 指定資料夾")?;
    Ok(PackStore::open(packs_dir_beside(&user_dict)))
}

fn import_personal_pack(args: &[String]) -> Result<(), Error> {
    let f = flags(
        args,
        &[
            ("input", ""),
            ("name", ""),
            ("column", ""),
            ("version", ""),
            ("source", ""),
            ("license", ""),
            ("dict", "data/base.dict"),
            ("dir", ""),
        ],
    )?;
    if f["input"].is_empty() {
        return Err(format!("import-pack 需要 --input\n{USAGE}").into());
    }
    let input = Path::new(&f["input"]);
    let stem = input.file_stem().unwrap_or_default().to_string_lossy();
    let store = pack_store(&f["dir"])?;

    let dict_bytes = std::fs::read(&f["dict"]).map_err(|e| format!("{}: {e}", f["dict"]))?;
    let g2p = G2p::from_base(&ime_core::BaseDict::from_bytes(&dict_bytes)?);

    let failed = |e: &dyn std::fmt::Display| format!("{}: {e}", input.display());
    let list: import_pack::List =
        if let Some(mut found) = other_ime::read(input).map_err(|e| failed(&e))? {
            let known = found.keep_new(&g2p);
            println!("{}的使用者詞庫", found.ime.name());
            if known > 0 {
                println!("{known} 個詞本來就打得出來，不用匯入");
            }
            found.words.into()
        } else {
            let bytes = std::fs::read(input).map_err(|e| failed(&e))?;
            let text = import_pack::decode(&bytes).map_err(|e| failed(&e))?;
            let column = Some(f["column"].as_str()).filter(|c| !c.is_empty());
            match import_pack::delimiter(input) {
                Some(delimiter) => import_pack::read_csv(&text, delimiter, column)?.into(),
                None if column.is_some() => return Err("--column 只能用在 .csv 或 .tsv".into()),
                None => import_pack::read_text(&text),
            }
        };
    let name = [f["name"].trim(), &list.meta.name, stem.trim()]
        .into_iter()
        .find(|name| !name.is_empty())
        .unwrap_or_default();
    let mut meta = import_pack::list_meta(name, input, &list.meta);
    for (field, value) in [
        (&mut meta.version, &f["version"]),
        (&mut meta.source, &f["source"]),
        (&mut meta.license, &f["license"]),
    ] {
        if !value.is_empty() {
            field.clone_from(value);
        }
    }

    let parts = import_pack::import_sections(&g2p, list.sections);
    let empty = parts.iter().all(|part| part.import.words == 0);
    if !empty && import_pack::unused_name(&store, name, parts.len()) != name {
        let message = format!("已經有主題詞庫「{name}」；請用 --name 換一個名稱，或先移走它");
        return Err(message.into());
    }
    let mut doubtful = false;
    for part in &parts {
        if parts.len() > 1 {
            println!("{}", part.name);
        }
        print!("{}", import_pack::report(&part.import));
        doubtful |= !import_pack::import_comments(&part.import).is_empty();
    }
    if empty {
        return Err("沒有可以匯入的詞".into());
    }
    match import_pack::save_parts(&store, &meta, parts)? {
        import_pack::Saved::Pack(id) => {
            println!("主題詞庫     {}（已開啟）", store.path(&id).display());
        }
        import_pack::Saved::Group(_) => {
            println!("主題詞庫     {name}（已開啟），每個小詞庫一個檔案");
        }
    }
    if doubtful {
        println!("要更正注音，直接編輯檔案；上面列出的詞也寫在檔案最後");
    }
    Ok(())
}

fn list_packs(args: &[String]) -> Result<(), Error> {
    let f = flags(args, &[("dir", "")])?;
    let packs = pack_store(&f["dir"])?.list();
    if packs.is_empty() {
        println!("沒有主題詞庫");
    }
    for entry in packs {
        println!("[{}] {}", if entry.enabled { "開" } else { "關" }, entry.id);
        match entry.pack {
            Ok(pack) => {
                println!(
                    "     {} 個詞",
                    import_pack::distinct_words(&pack.data).len()
                );
                for (label, value) in pack.meta.fields() {
                    let value = if value.is_empty() {
                        "（沒有寫）"
                    } else {
                        value
                    };
                    println!("     {label} {value}");
                }
            }
            Err(e) => println!("     讀不進來：{e}"),
        }
    }
    Ok(())
}

fn switch_pack(args: &[String], on: bool) -> Result<(), Error> {
    let f = flags(args, &[("name", ""), ("dir", "")])?;
    if f["name"].is_empty() {
        return Err(format!("需要 --name\n{USAGE}").into());
    }
    pack_store(&f["dir"])?.set_enabled(&f["name"], on)?;
    println!("已{} {}", if on { "開啟" } else { "關閉" }, f["name"]);
    Ok(())
}
