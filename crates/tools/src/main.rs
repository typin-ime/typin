//! ime-tools：資料管線 CLI。

use ime_tools::{autogold, g2p::G2p, libchewing, review};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Instant;

const USAGE: &str = "usage:
  ime-tools build-dict [--source <dict/chewing_v4 資料夾>] [--out <詞庫檔>] [--rev <來源 commit>]
  ime-tools build-gold [--lexicon <dict/chewing_v4 資料夾>] [--corpus <Common Voice zh-TW 資料夾>] [--out <評測句檔>] [--rev <語料 commit>]
  ime-tools review-gold [--lexicon <dict/chewing_v4 資料夾>] [--input <自動標註集 TSV>] [--out <黃金集 TSV>] [--rejected <略過清單>] [--sample <目標句數>] [--port <埠號>]";

type Error = Box<dyn std::error::Error>;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("build-dict") => build_dict(&args[1..]),
        Some("build-gold") => build_gold(&args[1..]),
        Some("review-gold") => review_gold(&args[1..]),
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
    let lexicon = Path::new(&f["lexicon"]);
    let mut lex_report = libchewing::Report::default();
    let entries = libchewing::read_entries(&lexicon.join("dictionary"), &mut lex_report)?;
    let unigrams = libchewing::read_unigrams(&lexicon.join("tsi_unigram.arpa"))?;
    let floor = unigrams.values().copied().fold(0.0, f32::min) - 1.0;
    let g2p = G2p::new(&entries, &unigrams, floor);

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
        lex_report.lexicon_version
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
    let lexicon = Path::new(&f["lexicon"]);
    let mut lex_report = libchewing::Report::default();
    let entries = libchewing::read_entries(&lexicon.join("dictionary"), &mut lex_report)?;
    let unigrams = libchewing::read_unigrams(&lexicon.join("tsi_unigram.arpa"))?;
    let floor = unigrams.values().copied().fold(0.0, f32::min) - 1.0;
    let g2p = G2p::new(&entries, &unigrams, floor);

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
