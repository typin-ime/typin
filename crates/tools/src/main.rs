//! ime-tools：資料管線 CLI。

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

const USAGE: &str = "usage: ime-tools build-dict [--source <dict/chewing_v4 資料夾>] [--out <詞庫檔>] [--rev <來源 commit>]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("build-dict") => match build_dict(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        },
        _ => {
            eprintln!("{USAGE}");
            ExitCode::FAILURE
        }
    }
}

fn build_dict(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let mut source = PathBuf::from("data/libchewing-data/dict/chewing_v4");
    let mut out = PathBuf::from("data/base.dict");
    let mut rev = String::from("(unknown)");
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let value = it
            .next()
            .ok_or_else(|| format!("{flag} needs a value\n{USAGE}"))?;
        match flag.as_str() {
            "--source" => source = value.into(),
            "--out" => out = value.into(),
            "--rev" => rev = value.clone(),
            _ => return Err(format!("unknown flag {flag}\n{USAGE}").into()),
        }
    }

    let start = Instant::now();
    let conversion = ime_tools::libchewing::convert(&source)?;
    let r = &conversion.report;
    std::fs::write(&out, &conversion.bytes)?;
    let notice_path = out.with_extension("dict.NOTICE.txt");
    std::fs::write(&notice_path, ime_tools::libchewing::notice(r, &rev))?;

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
    println!("以 LM 補 unigram {}", r.filled_from_lm);
    println!("缺 unigram 抽樣 {}", r.missing_samples.join(" "));
    println!("授權說明     {}", notice_path.display());
    println!("耗時         {:.1?}", start.elapsed());
    Ok(())
}
