//! 評測基準 CLI（ADR 0008）。
//!
//! - `keys <大千按鍵>`：檢查按鍵如何被組成音節
//! - `lookup [--dict <詞庫檔>] <音節>...`：查詢一段音節序列對應的詞與分數
//! - `type [--dict <詞庫檔>] <大千按鍵>`：走完整的組字狀態機，最後按 Enter，印出送出的文字
//! - `run [--dict <詞庫檔>] [--config <組態.json>] [--gold <檔案或資料夾>]... [--out <結果.json>] [--baseline <前次.json>] [--tones typed|space|omitted] [--mistakes none|slip|fuzzy]`：
//!   評測黃金集與自動標註集；`--tones` 模擬漏打聲調（都按空白鍵，或完全不按），
//!   `--mistakes` 模擬每句一個鍵按到隔壁，或分不清模糊音
//! - `compare [--dict <詞庫檔>] [--before <組態.json>] [--after <組態.json>] [--gold <檔案或資料夾>]...`：
//!   「不得變錯」比較，兩種組態各跑一次，有任何一句原本對、後來錯就以非零結束
//! - `month [--dict <詞庫檔>] [--usage <檔案或資料夾>]... [--personal <檔案>] [--gold <檔案或資料夾>]... [--days <天數>] [--per-day <句數>] [--sample <第幾份>] [--reject] [--save <學習紀錄>] [--config <組態.json>]`：
//!   模擬使用一個月讓使用者層學習，再做「不得變錯」比較，規則同 `compare`
//! - `context [--dict <詞庫檔>] [--config <組態.json>] [--gold <檔案或資料夾>]... [--out-without <結果.json>] [--out-with <結果.json>]`：
//!   上下文評測集，同一份評測句分別報告沒有與有周邊文字的成績
//! - `diff <前次.json> <這次.json>`：比較兩次評測結果，各子集分開做配對檢定
//! - `oracle [--dict <詞庫檔>] [--gold <檔案或資料夾>]... [--n <最大名次>] [--out <結果.json>]`：
//!   選字天花板實驗，正確句子在 N-best 中的名次
//! - `nbest [--dict <詞庫檔>] [--gold <檔案或資料夾>]... [--n <名次>] --out <nbest.jsonl>`：
//!   匯出每一句的前 N 名候選句，給外部模型打分
//! - `rerank --nbest <nbest.jsonl> --scores <分數.jsonl> [--n <名次>] [--weight <n-gram 權重>]... [--out <結果.json>]`：
//!   用外部模型的分數重排；多個 `--weight` 會各報一次
//! - `rerank-latency --model <重排模型檔> [--int8] [--dict <詞庫檔>] [--gold <檔案或資料夾>]... [--n <名次>] [--context <字數>]... [--sentences <句數>] [--limit <字數>] [--background]`：
//!   神經重排在打字時（每打完一個音節）的延遲
//! - `annotate [--dict <詞庫檔>] [--gold <檔案或資料夾>]... [--show <錯例數>]`：
//!   重新轉換時依上下文替文字標音（沒有當時打的音節），和評測句的音節比較
//! - `score --model <重排模型檔> [--int8] --nbest <nbest.jsonl> --out <分數.jsonl>`：
//!   用 `ime-neural` 替 N-best 打分（沒有周邊文字），輸出 `rerank` 讀的分數檔

use ime_bench::config::{EngineConfig, Layers};
use ime_bench::month;
use ime_bench::run::{RunResult, Typing};
use ime_bench::{
    CONTEXT_GOLD, DEFAULT_GOLD, read_jsonl, read_result, rerank, rerank_latency, run, write_jsonl,
    write_result,
};
use ime_core::gold::Sentence;
use ime_core::{
    BaseDict, Composer, Dictionary, Effect, Key, KeyResult, Piece, Syllable, SyllableEditor,
    Variant, annotate,
};
use std::process::ExitCode;
use std::time::{Duration, Instant};

const USAGE: &str = "usage:
  ime-bench keys <大千按鍵序列>
  ime-bench lookup [--dict <詞庫檔>] <音節>...
  ime-bench type [--dict <詞庫檔>] <大千按鍵序列>
  ime-bench run [--dict <詞庫檔>] [--config <組態.json>] [--gold <檔案或資料夾>]... [--out <結果.json>] [--baseline <前次.json>] [--tones typed|space|omitted] [--mistakes none|slip|fuzzy] [--show <錯例數>]
  ime-bench compare [--dict <詞庫檔>] [--before <組態.json>] [--after <組態.json>] [--gold <檔案或資料夾>]... [--out-before <結果.json>] [--out-after <結果.json>]
  ime-bench month [--dict <詞庫檔>] [--usage <檔案或資料夾>]... [--personal <檔案>] [--gold <檔案或資料夾>]... [--days <天數>] [--per-day <句數>] [--sample <第幾份>] [--reject] [--save <學習紀錄>] [--config <組態.json>]
  ime-bench context [--dict <詞庫檔>] [--config <組態.json>] [--gold <檔案或資料夾>]... [--out-without <結果.json>] [--out-with <結果.json>]
  ime-bench diff <前次.json> <這次.json>
  ime-bench oracle [--dict <詞庫檔>] [--gold <檔案或資料夾>]... [--n <最大名次>] [--out <結果.json>] [--show <錯例數>]
  ime-bench nbest [--dict <詞庫檔>] [--gold <檔案或資料夾>]... [--n <名次>] --out <nbest.jsonl>
  ime-bench rerank --nbest <nbest.jsonl> --scores <分數.jsonl> [--n <名次>] [--weight <n-gram 權重>]... [--out <結果.json>]
  ime-bench rerank-latency --model <重排模型檔> [--int8] [--dict <詞庫檔>] [--gold <檔案或資料夾>]... [--n <名次>] [--context <字數>]... [--sentences <句數>] [--limit <字數>] [--background]
  ime-bench annotate [--dict <詞庫檔>] [--gold <檔案或資料夾>]... [--show <錯例數>]
  ime-bench score --model <重排模型檔> [--int8] --nbest <nbest.jsonl> --out <分數.jsonl>";
const DEFAULT_DICT: &str = "data/base.dict";
/// `compare` 預設只看黃金集：「不得變錯」閘門以黃金集把關（ADR 0008 再補充）。
const COMPARE_GOLD: &str = "gold";
/// `month` 的模擬使用紀錄：日常句子，以及自己常打的句子與每天打幾句。
const EVERYDAY_USAGE: &str = "data/gold";
const PERSONAL_USAGE: &str = "gold/usage/personal.tsv";
const PERSONAL_PER_DAY: usize = 5;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("keys") if args.len() == 2 => {
            println!("{}", keys_to_syllables(&args[1]).join(" "));
            Ok(())
        }
        Some("lookup") => lookup(&args[1..]),
        Some("type") => type_keys(&args[1..]),
        Some("run") => run_bench(&args[1..]),
        Some("compare") => match compare_bench(&args[1..]) {
            Ok(true) => Ok(()),
            // 報告已經印出變錯的句子；以非零結束讓閘門失敗。
            Ok(false) => return ExitCode::FAILURE,
            Err(e) => Err(e),
        },
        Some("month") => match month_bench(&args[1..]) {
            Ok(true) => Ok(()),
            Ok(false) => return ExitCode::FAILURE,
            Err(e) => Err(e),
        },
        Some("context") => context_bench(&args[1..]),
        Some("nbest") => nbest_export(&args[1..]),
        Some("rerank") => rerank_bench(&args[1..]),
        Some("rerank-latency") => rerank_latency_bench(&args[1..]),
        Some("annotate") => annotate_bench(&args[1..]),
        Some("score") => neural_score(&args[1..]),
        Some("oracle") => oracle_bench(&args[1..]),
        Some("diff") => match &args[1..] {
            [old, new] => diff_files(old, new),
            _ => Err(USAGE.into()),
        },
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn keys_to_syllables(keys: &str) -> Vec<String> {
    let mut editor = SyllableEditor::new();
    keys.chars()
        .filter_map(|k| match editor.key(k) {
            KeyResult::Completed(s) => Some(s.to_string()),
            _ => None,
        })
        .collect()
}

type Error = Box<dyn std::error::Error>;

fn diff_files(old: &str, new: &str) -> Result<(), Error> {
    print!("{}", run::diff(&read_result(old)?, &read_result(new)?));
    Ok(())
}

/// 讀取評測句；`gold` 沒指定時用 `default`。
fn load_sentences(
    gold: &[String],
    default: &[&str],
) -> Result<(Vec<Sentence>, Vec<String>), Error> {
    let gold: Vec<String> = if gold.is_empty() {
        default.iter().map(|s| s.to_string()).collect()
    } else {
        gold.to_vec()
    };
    let (sentences, files) = run::load(&gold)?;
    if sentences.is_empty() {
        return Err(format!("找不到評測句（{}）", gold.join("、")).into());
    }
    Ok((sentences, files))
}

/// 以一份引擎組態評測（`None` 是預設組態：只有 `dict_flag` 指定的基礎詞庫）。
///
/// `run` 與 `compare` 都經由這裡呼叫 [`run::run`]，走同一個組字狀態機 seam。
fn bench_config(
    dict_flag: &str,
    config: Option<EngineConfig>,
    typing: Typing,
    sentences: &[Sentence],
    files: &[String],
) -> Result<(RunResult, Duration), Error> {
    let default = EngineConfig::default();
    let effective = config.as_ref().unwrap_or(&default);
    let dict_path = effective.dict_path(dict_flag).to_owned();
    let layers = effective.load_layers()?;
    let map = map_dict(&dict_path)?;
    let dict = BaseDict::from_bytes(&map)?;

    let start = Instant::now();
    let mut result = run::run_typing(dict, &layers, typing, sentences);
    let elapsed = start.elapsed();
    result.dict = dict_path;
    result.config = config;
    result.gold_files = files.to_vec();
    Ok((result, elapsed))
}

/// 「不得變錯」比較：同一份評測句用兩種組態各跑一次。回傳是否沒有任何一句變錯。
fn compare_bench(args: &[String]) -> Result<bool, Error> {
    let mut dict_path = DEFAULT_DICT.to_owned();
    let mut gold: Vec<String> = Vec::new();
    let mut before = None;
    let mut after = None;
    let mut out_before = None;
    let mut out_after = None;
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let value = it
            .next()
            .ok_or_else(|| format!("{flag} needs a value\n{USAGE}"))?
            .clone();
        match flag.as_str() {
            "--dict" => dict_path = value,
            "--gold" => gold.push(value),
            "--before" => before = Some(EngineConfig::load(&value)?),
            "--after" => after = Some(EngineConfig::load(&value)?),
            "--out-before" => out_before = Some(value),
            "--out-after" => out_after = Some(value),
            _ => return Err(format!("unknown flag {flag}\n{USAGE}").into()),
        }
    }
    if before.is_none() && after.is_none() {
        return Err(format!("compare 至少要指定 --before 或 --after 其中一份組態\n{USAGE}").into());
    }
    let (sentences, files) = load_sentences(&gold, &[COMPARE_GOLD])?;
    let (a, _) = bench_config(&dict_path, before, Typing::default(), &sentences, &files)?;
    let (b, _) = bench_config(&dict_path, after, Typing::default(), &sentences, &files)?;
    println!("{} 句（{}）", sentences.len(), files.join("、"));
    print!("{}", run::compare_report(&a, &b));
    for (path, result) in [(&out_before, &a), (&out_after, &b)] {
        if let Some(path) = path {
            write_result(path, result)?;
            println!("結果已存到 {path}");
        }
    }
    Ok(run::regressions(&a, &b).is_empty())
}

/// 重新轉換的反向標音：每一句當成別人寫的文字，標出來的音節和評測句的音節比較。
fn annotate_bench(args: &[String]) -> Result<(), Error> {
    let mut dict_path = DEFAULT_DICT.to_owned();
    let mut gold: Vec<String> = Vec::new();
    let mut show = 10usize;
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let value = it
            .next()
            .ok_or_else(|| format!("{flag} needs a value\n{USAGE}"))?
            .clone();
        match flag.as_str() {
            "--dict" => dict_path = value,
            "--gold" => gold.push(value),
            "--show" => show = value.parse().map_err(|_| format!("--show: {value}"))?,
            _ => return Err(format!("unknown flag {flag}\n{USAGE}").into()),
        }
    }
    // 自動標註集的音節本身就是用詞庫標的，拿來比沒有意義；預設只看人工校對的黃金集。
    let (sentences, files) = load_sentences(&gold, &[COMPARE_GOLD])?;
    let map = map_dict(&dict_path)?;
    let dict = BaseDict::from_bytes(&map)?;

    let (mut right, mut total, mut whole) = (0, 0, 0);
    let mut times = Vec::with_capacity(sentences.len());
    let mut wrong = Vec::new();
    for s in &sentences {
        let mut composer = Composer::new(dict);
        let start = Instant::now();
        // 太長或查不到的句子放不回來，仍然比較標音。
        let _ = composer.reconvert_selection("", &s.text, "");
        times.push(start.elapsed());
        let pieces = annotate(&dict, "", &s.text, "");
        let mut syllables = Vec::new();
        for piece in &pieces {
            match piece {
                Piece::Word { reading, .. } => syllables.extend(reading.iter().map(Some)),
                Piece::Literal(_) => syllables.push(None),
            }
        }
        let chars = s.text.chars().zip(&syllables).zip(&s.syllables);
        let misses: Vec<String> = chars
            .filter(|((_, got), want)| **got != Some(*want))
            .map(|((c, got), want)| {
                let got = got.map_or("（查不到）".to_owned(), Syllable::to_string);
                format!("{c} {got}（應為 {want}）")
            })
            .collect();
        total += s.syllables.len();
        right += s.syllables.len() - misses.len();
        if misses.is_empty() {
            whole += 1;
        } else {
            wrong.push(format!("{}　{}", s.text, misses.join("、")));
        }
    }
    times.sort_unstable();
    let percent = |n: usize, of: usize| 100.0 * n as f64 / of as f64;
    println!("{} 句（{}）", sentences.len(), files.join("、"));
    println!(
        "音節 {right}/{total}（{:.2}%），整句 {whole}/{}（{:.2}%）",
        percent(right, total),
        sentences.len(),
        percent(whole, sentences.len()),
    );
    println!(
        "放回組字區每句 P50 {:.1?}、P99 {:.1?}",
        times[times.len() / 2],
        times[times.len() * 99 / 100]
    );
    for line in wrong.iter().take(show) {
        println!("  {line}");
    }
    Ok(())
}

fn run_bench(args: &[String]) -> Result<(), Error> {
    let mut dict_path = DEFAULT_DICT.to_owned();
    let mut config = None;
    let mut gold: Vec<String> = Vec::new();
    let mut out = None;
    let mut baseline = None;
    let mut typing = Typing::default();
    let mut show = 10usize;
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let value = it
            .next()
            .ok_or_else(|| format!("{flag} needs a value\n{USAGE}"))?
            .clone();
        match flag.as_str() {
            "--dict" => dict_path = value,
            "--config" => config = Some(EngineConfig::load(&value)?),
            "--gold" => gold.push(value),
            "--out" => out = Some(value),
            "--baseline" => baseline = Some(value),
            "--tones" => typing.tones = value.parse().map_err(|e| format!("--tones {e}"))?,
            "--mistakes" => {
                typing.mistakes = value.parse().map_err(|e| format!("--mistakes {e}"))?
            }
            "--show" => show = value.parse().map_err(|_| format!("--show: {value}"))?,
            _ => return Err(format!("unknown flag {flag}\n{USAGE}").into()),
        }
    }
    if cfg!(debug_assertions) {
        eprintln!("警告：這是 debug 建置，延遲數字沒有參考價值；請用 cargo run --release。");
    }

    let (sentences, files) = load_sentences(&gold, &DEFAULT_GOLD)?;
    let (result, elapsed) = bench_config(&dict_path, config, typing, &sentences, &files)?;

    if let Some(c) = &result.config {
        println!("組態 {}", c.name);
    }
    println!(
        "詞庫 {}；{} 句，耗時 {elapsed:.1?}（{} 建置）",
        result.dict,
        sentences.len(),
        result.profile
    );
    print!("{}", run::report(&result, show));
    if let Some(path) = &baseline {
        println!("\n與 {path} 比較：");
        print!("{}", run::diff(&read_result(path)?, &result));
    }
    if let Some(path) = &out {
        write_result(path, &result)?;
        println!("結果已存到 {path}");
    }
    Ok(())
}

/// 模擬一個月的使用，再比較學習前後。回傳是否沒有任何一句變錯。
fn month_bench(args: &[String]) -> Result<bool, Error> {
    let mut dict_path = DEFAULT_DICT.to_owned();
    let mut usage: Vec<String> = Vec::new();
    let mut personal = PERSONAL_USAGE.to_owned();
    let mut gold: Vec<String> = Vec::new();
    let mut days = 30usize;
    let mut per_day = 100usize;
    let mut sample = 1usize;
    let mut reject = false;
    let mut save = None;
    let mut config = EngineConfig::default();
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        if flag == "--reject" {
            reject = true;
            continue;
        }
        let value = it
            .next()
            .ok_or_else(|| format!("{flag} needs a value\n{USAGE}"))?
            .clone();
        match flag.as_str() {
            "--dict" => dict_path = value,
            "--config" => config = EngineConfig::load(&value)?,
            "--usage" => usage.push(value),
            "--personal" => personal = value,
            "--gold" => gold.push(value),
            "--days" => days = value.parse().map_err(|_| format!("--days: {value}"))?,
            "--per-day" => per_day = value.parse().map_err(|_| format!("--per-day: {value}"))?,
            "--sample" => {
                sample = value
                    .parse()
                    .ok()
                    .filter(|&n| n > 0)
                    .ok_or_else(|| format!("--sample: {value}"))?;
            }
            "--save" => save = Some(value),
            _ => return Err(format!("unknown flag {flag}\n{USAGE}").into()),
        }
    }
    let (everyday, _) = load_sentences(&usage, &[EVERYDAY_USAGE])?;
    let (personal, _) = load_sentences(&[personal], &[])?;
    let (exam, files) = load_sentences(&gold, &[COMPARE_GOLD])?;
    let map = map_dict(config.dict_path(&dict_path))?;
    let dict = BaseDict::from_bytes(&map)?;

    let skip = (sample - 1) * days * per_day;
    let diary = month::diary(
        &everyday,
        &personal,
        &exam,
        skip,
        days,
        per_day,
        PERSONAL_PER_DAY,
    );
    if diary
        .iter()
        .any(|day| day.len() < per_day + PERSONAL_PER_DAY.min(personal.len()))
    {
        return Err(format!("日常句子不夠排第 {sample} 份 {days} 天的紀錄").into());
    }
    let start = Instant::now();
    // 組態在這個月裡和學習前後的比較都掛著；學習紀錄由這次模擬產生，組態裡的會被取代。
    let base = Layers {
        learned: None,
        ..config.load_layers()?
    };
    let lived = month::live(dict, &diary, base.reranker.clone(), reject);
    println!(
        "模擬 {days} 天（第 {sample} 份紀錄）：{} 句，不選字就對 {} 句，選字 {} 次，按「別再這樣選」{} 次，錯著送出 {} 句；記住 {} 筆偏好，耗時 {:.1?}",
        lived.sentences,
        lived.first_try,
        lived.choices,
        lived.rejections,
        lived.sent_wrong,
        lived.learned.len(),
        start.elapsed(),
    );
    if let Some(path) = &save {
        if let Some(dir) = std::path::Path::new(path).parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, ime_learn::format_learned(&lived.learned))?;
        println!("學習紀錄已存到 {path}");
    }

    let after = Layers {
        learned: Some(lived.learned),
        ..base.clone()
    };
    let compare = |sentences: &[Sentence]| {
        let a = run::run(dict, &base, sentences);
        let mut b = run::run(dict, &after, sentences);
        b.config = Some(EngineConfig {
            name: format!("學習 {days} 天之後"),
            ..EngineConfig::default()
        });
        (a, b)
    };
    // 學習有沒有用：自己常打的句子，以及這個月打過的日常句子，重打一次。
    let typed: Vec<Sentence> = everyday
        .iter()
        .filter(|s| diary.iter().flatten().any(|d| d.id == s.id))
        .cloned()
        .collect();
    for (title, sentences) in [
        ("自己常打的句子", &personal),
        ("這個月打過的日常句子", &typed),
    ] {
        let (a, b) = compare(sentences);
        println!(
            "{title}重打一次：{} 句中對 {} → {} 句（變錯 {} 句）",
            sentences.len(),
            sentences.len() - a.failures.len(),
            sentences.len() - b.failures.len(),
            run::regressions(&a, &b).len(),
        );
    }
    let (a, b) = compare(&exam);
    println!("\n{} 句（{}）", exam.len(), files.join("、"));
    print!("{}", run::compare_report(&a, &b));
    for (name, m) in &b.subsets {
        println!(
            "{}：學習後每鍵 p99 {:.1} µs（學習前 {:.1} µs）",
            run::subset_label(name),
            m.latency_p99_us,
            a.subsets[name].latency_p99_us
        );
    }
    Ok(run::regressions(&a, &b).is_empty())
}

/// 上下文評測集：同一份評測句不給、給周邊文字各跑一次，分開報告並做配對檢定。
fn context_bench(args: &[String]) -> Result<(), Error> {
    let mut dict_flag = DEFAULT_DICT.to_owned();
    let mut config = None;
    let mut gold: Vec<String> = Vec::new();
    let mut out_without = None;
    let mut out_with = None;
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let value = it
            .next()
            .ok_or_else(|| format!("{flag} needs a value\n{USAGE}"))?
            .clone();
        match flag.as_str() {
            "--dict" => dict_flag = value,
            "--config" => config = Some(EngineConfig::load(&value)?),
            "--gold" => gold.push(value),
            "--out-without" => out_without = Some(value),
            "--out-with" => out_with = Some(value),
            _ => return Err(format!("unknown flag {flag}\n{USAGE}").into()),
        }
    }
    let (mut sentences, files) = load_sentences(&gold, &CONTEXT_GOLD)?;
    let total = sentences.len();
    sentences.retain(|s| !s.surrounding.is_empty());
    if sentences.is_empty() {
        return Err(format!("{} 裡沒有任何一句有周邊文字", files.join("、")).into());
    }
    let effective = config.clone().unwrap_or_default();
    let dict_path = effective.dict_path(&dict_flag).to_owned();
    let layers = effective.load_layers()?;
    let map = map_dict(&dict_path)?;
    let (mut without, mut with) =
        run::run_context(BaseDict::from_bytes(&map)?, &layers, &sentences);

    println!(
        "詞庫 {dict_path}；{} 句有周邊文字（{}）",
        sentences.len(),
        files.join("、")
    );
    if total > sentences.len() {
        println!("略過 {} 句沒有周邊文字的句子", total - sentences.len());
    }
    if layers.reranker.is_none() {
        println!("這份組態沒有重排器，不會讀周邊文字，兩邊的選字必然相同");
    }
    for (title, result, out) in [
        ("沒有上下文", &mut without, &out_without),
        ("有上下文", &mut with, &out_with),
    ] {
        result.dict.clone_from(&dict_path);
        result.config.clone_from(&config);
        result.gold_files.clone_from(&files);
        println!("\n【{title}】");
        print!("{}", run::report(result, 0));
        if let Some(path) = out {
            write_result(path, result)?;
            println!("結果已存到 {path}");
        }
    }
    println!("\n【上下文的效果】沒有 → 有");
    print!("{}", run::diff(&without, &with));
    Ok(())
}

/// 選字天花板實驗：N-best 中正確句子的名次，以及不在前 N 名的原因。
fn oracle_bench(args: &[String]) -> Result<(), Error> {
    let mut dict_path = DEFAULT_DICT.to_owned();
    let mut gold: Vec<String> = Vec::new();
    let mut out = None;
    let mut max_n = 50usize;
    let mut show = 5usize;
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let value = it
            .next()
            .ok_or_else(|| format!("{flag} needs a value\n{USAGE}"))?
            .clone();
        match flag.as_str() {
            "--dict" => dict_path = value,
            "--gold" => gold.push(value),
            "--out" => out = Some(value),
            "--n" => max_n = value.parse().map_err(|_| format!("--n: {value}"))?,
            "--show" => show = value.parse().map_err(|_| format!("--show: {value}"))?,
            _ => return Err(format!("unknown flag {flag}\n{USAGE}").into()),
        }
    }
    if gold.is_empty() {
        gold = DEFAULT_GOLD.iter().map(|s| s.to_string()).collect();
    }
    let (sentences, files) = run::load(&gold)?;
    if sentences.is_empty() {
        return Err(format!("找不到評測句（{}）", gold.join("、")).into());
    }
    let map = map_dict(&dict_path)?;
    let dict = BaseDict::from_bytes(&map)?;

    let start = Instant::now();
    let mut result = ime_bench::oracle::run(&dict, &sentences, max_n);
    let elapsed = start.elapsed();
    result.dict = dict_path.clone();
    result.gold_files = files;
    println!(
        "詞庫 {dict_path}；{} 句、前 {max_n} 名，耗時 {elapsed:.1?}",
        sentences.len()
    );
    print!("{}", ime_bench::oracle::report(&result, show));
    if let Some(path) = &out {
        write_result(path, &result)?;
        println!("結果已存到 {path}");
    }
    Ok(())
}

/// 匯出 N-best，給外部模型打分。
fn nbest_export(args: &[String]) -> Result<(), Error> {
    let mut dict_path = DEFAULT_DICT.to_owned();
    let mut gold: Vec<String> = Vec::new();
    let mut n = 20usize;
    let mut out = None;
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let value = it
            .next()
            .ok_or_else(|| format!("{flag} needs a value\n{USAGE}"))?
            .clone();
        match flag.as_str() {
            "--dict" => dict_path = value,
            "--gold" => gold.push(value),
            "--n" => n = value.parse().map_err(|_| format!("--n: {value}"))?,
            "--out" => out = Some(value),
            _ => return Err(format!("unknown flag {flag}\n{USAGE}").into()),
        }
    }
    let out = out.ok_or_else(|| format!("nbest 需要 --out\n{USAGE}"))?;
    let (sentences, _) = load_sentences(&gold, &DEFAULT_GOLD)?;
    let map = map_dict(&dict_path)?;
    let entries = rerank::export(&BaseDict::from_bytes(&map)?, &sentences, n);
    write_jsonl(&out, &entries)?;
    let candidates: usize = entries.iter().map(|e| e.candidates.len()).sum();
    println!("{} 句、{candidates} 個候選句已存到 {out}", entries.len());
    Ok(())
}

/// 神經重排在打字時的延遲。
fn rerank_latency_bench(args: &[String]) -> Result<(), Error> {
    let mut dict_path = DEFAULT_DICT.to_owned();
    let mut gold: Vec<String> = Vec::new();
    let mut model_path = None;
    let mut n = 10usize;
    let mut contexts: Vec<usize> = Vec::new();
    let mut limit = 500usize;
    let mut new_chars = ime_neural::MAX_NEW_CHARS;
    let mut int8 = false;
    let mut background = false;
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        match flag.as_str() {
            "--int8" => {
                int8 = true;
                continue;
            }
            "--background" => {
                background = true;
                continue;
            }
            _ => {}
        }
        let value = it
            .next()
            .ok_or_else(|| format!("{flag} needs a value\n{USAGE}"))?
            .clone();
        let number = |v: &str| v.parse::<usize>().map_err(|_| format!("{flag}: {v}"));
        match flag.as_str() {
            "--dict" => dict_path = value,
            "--gold" => gold.push(value),
            "--model" => model_path = Some(value),
            "--n" => n = number(&value)?,
            "--context" => contexts.push(number(&value)?),
            "--sentences" => limit = number(&value)?,
            "--limit" => new_chars = number(&value)?,
            _ => return Err(format!("unknown flag {flag}\n{USAGE}").into()),
        }
    }
    let model_path = model_path.ok_or_else(|| format!("rerank-latency 需要 --model\n{USAGE}"))?;
    if contexts.is_empty() {
        contexts = vec![0, 128];
    }
    let (mut sentences, _) = load_sentences(&gold, &DEFAULT_GOLD)?;
    sentences.truncate(limit);
    let map = map_dict(&dict_path)?;
    let dict = BaseDict::from_bytes(&map)?;
    let model = load_neural(&model_path, int8)?;
    // 引擎會在重排的 thread 上關掉省電；--background 量不關的情況（Windows 多半排到 E-core）。
    let speed = !background && ime_neural::prefer_speed();
    println!(
        "{} 句、N = {n}、每次最多新算 {new_chars} 字、單執行緒、{}",
        sentences.len(),
        if speed {
            "已關掉省電"
        } else {
            "系統預設排程"
        }
    );
    for context in contexts {
        let r = rerank_latency::measure(&dict, &model, &sentences, n, context, new_chars);
        let p = rerank_latency::percentile_ms;
        let mean = |v: &[usize]| v.iter().sum::<usize>() as f64 / v.len().max(1) as f64;
        println!("周邊文字最多 {context} 字：");
        println!(
            "  算周邊文字（每句一次）     p50 {:6.2} ms、p99 {:6.2} ms",
            p(&r.context, 50.0),
            p(&r.context, 99.0)
        );
        println!(
            "  每個音節的重排（{} 次）  p50 {:6.2} ms、p99 {:6.2} ms、最慢 {:6.2} ms",
            r.rerank.len(),
            p(&r.rerank, 50.0),
            p(&r.rerank, 99.0),
            p(&r.rerank, 100.0)
        );
        let over = |ms: f64| {
            let n = r
                .rerank
                .iter()
                .filter(|d| d.as_secs_f64() * 1000.0 > ms)
                .count();
            100.0 * n as f64 / r.rerank.len().max(1) as f64
        };
        println!(
            "  超過 2 ms 的比例 {:.1}%、超過 3 ms 的比例 {:.1}%",
            over(2.0),
            over(3.0)
        );
        println!(
            "  每句第一次重排（樹是空的） p50 {:6.2} ms、p99 {:6.2} ms",
            p(&r.first, 50.0),
            p(&r.first, 99.0)
        );
        println!(
            "  每次重排平均算 {:.1} 個字（候選句共 {:.1} 字）",
            mean(&r.computed),
            mean(&r.candidate_chars)
        );
    }
    Ok(())
}

fn load_neural(path: &str, int8: bool) -> Result<ime_neural::Model, Error> {
    let mut model = ime_neural::Model::load(path)?;
    if int8 {
        model.quantize();
    }
    println!(
        "重排模型 {path}（{}，權重 {:.1} MB）",
        if int8 { "int8" } else { "f32" },
        model.weight_bytes() as f64 / 1e6
    );
    Ok(model)
}

/// 用 `ime-neural` 替 N-best 打分。
fn neural_score(args: &[String]) -> Result<(), Error> {
    let (mut model_path, mut nbest, mut out, mut int8) = (None, None, None, false);
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        if flag == "--int8" {
            int8 = true;
            continue;
        }
        let value = it
            .next()
            .ok_or_else(|| format!("{flag} needs a value\n{USAGE}"))?
            .clone();
        match flag.as_str() {
            "--model" => model_path = Some(value),
            "--nbest" => nbest = Some(value),
            "--out" => out = Some(value),
            _ => return Err(format!("unknown flag {flag}\n{USAGE}").into()),
        }
    }
    let (Some(model_path), Some(nbest), Some(out)) = (model_path, nbest, out) else {
        return Err(format!("score 需要 --model、--nbest 與 --out\n{USAGE}").into());
    };
    let model = load_neural(&model_path, int8)?;
    let entries: Vec<rerank::NbestEntry> = read_jsonl(&nbest)?;
    let start = Instant::now();
    let context = model.context("", 48);
    let scores: Vec<rerank::ScoreEntry> = entries
        .iter()
        .map(|e| {
            let texts: Vec<&str> = e.candidates.iter().map(|c| c.text.as_str()).collect();
            let scores = model.score(&context, &texts);
            rerank::ScoreEntry {
                id: e.id.clone(),
                scores: texts
                    .iter()
                    .zip(scores)
                    .map(|(t, s)| (t.to_string(), s.map_or(f64::NEG_INFINITY, f64::from)))
                    .collect(),
            }
        })
        .collect();
    write_jsonl(&out, &scores)?;
    println!(
        "{} 句已打分（{:.1?}），存到 {out}",
        scores.len(),
        start.elapsed()
    );
    Ok(())
}

/// 用外部模型的分數重排 N-best。
fn rerank_bench(args: &[String]) -> Result<(), Error> {
    let mut nbest = None;
    let mut scores = None;
    let mut n = 20usize;
    let mut weights: Vec<f64> = Vec::new();
    let mut out = None;
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let value = it
            .next()
            .ok_or_else(|| format!("{flag} needs a value\n{USAGE}"))?
            .clone();
        match flag.as_str() {
            "--nbest" => nbest = Some(value),
            "--scores" => scores = Some(value),
            "--n" => n = value.parse().map_err(|_| format!("--n: {value}"))?,
            "--weight" => weights.push(value.parse().map_err(|_| format!("--weight: {value}"))?),
            "--out" => out = Some(value),
            _ => return Err(format!("unknown flag {flag}\n{USAGE}").into()),
        }
    }
    let (Some(nbest), Some(scores_path)) = (nbest, scores) else {
        return Err(format!("rerank 需要 --nbest 與 --scores\n{USAGE}").into());
    };
    if weights.is_empty() {
        weights.push(0.0);
    }
    if out.is_some() && weights.len() > 1 {
        return Err("--out 只能搭配一個 --weight".into());
    }
    let entries: Vec<rerank::NbestEntry> = read_jsonl(&nbest)?;
    let scores: Vec<rerank::ScoreEntry> = read_jsonl(&scores_path)?;
    for w in weights {
        let mut result = rerank::rerank(&entries, &scores, n, w)?;
        for (name, m) in &result.subsets {
            println!(
                "N = {n}、n-gram 權重 {w}　{}：首選正確率 {:.2}%（{}/{}）、字錯誤率 {:.2}%",
                run::subset_label(name),
                m.sentence_accuracy * 100.0,
                m.correct,
                m.sentences,
                m.cer * 100.0
            );
        }
        if let Some(path) = &out {
            result.engine =
                format!("rerank n={n} ngram-weight={w} nbest={nbest} scores={scores_path}");
            write_result(path, &result)?;
            println!("結果已存到 {path}");
        }
    }
    Ok(())
}

/// 拆出開頭的 `--dict <路徑>`。
fn dict_arg(args: &[String]) -> (&str, &[String]) {
    match args {
        [flag, path, rest @ ..] if flag == "--dict" => (path.as_str(), rest),
        _ => (DEFAULT_DICT, args),
    }
}

fn map_dict(path: &str) -> Result<memmap2::Mmap, Error> {
    let file = std::fs::File::open(path).map_err(|e| format!("{path}: {e}"))?;
    // SAFETY: 詞庫檔在執行期間不會被修改；若被外部改寫，最壞情況是查詢結果錯誤或 panic。
    Ok(unsafe { memmap2::Mmap::map(&file)? })
}

/// 把大千按鍵字串變成按鍵事件（空白是第一聲），最後加上 Enter，回傳送出的文字。
fn type_sentence<D: Dictionary>(composer: &mut Composer<D>, keys: &str) -> (String, Vec<Duration>) {
    let mut committed = String::new();
    let mut latencies = Vec::new();
    let events = keys
        .chars()
        .map(|c| if c == ' ' { Key::Space } else { Key::Char(c) })
        .chain([Key::Enter]);
    for key in events {
        let start = Instant::now();
        let effects = composer.key(key);
        latencies.push(start.elapsed());
        for effect in effects {
            if let Effect::Commit(text) = effect {
                committed.push_str(&text);
            }
        }
    }
    (committed, latencies)
}

fn type_keys(args: &[String]) -> Result<(), Error> {
    let (dict_path, rest) = dict_arg(args);
    let [keys] = rest else {
        return Err(USAGE.into());
    };
    let map = map_dict(dict_path)?;
    let mut composer = Composer::new(BaseDict::from_bytes(&map)?);

    // 先看 Enter 之前的組字區，印出斷詞邊界。
    let mut last = None;
    for c in keys.chars() {
        let key = if c == ' ' { Key::Space } else { Key::Char(c) };
        if let Some(Effect::Preedit(p)) = composer.key(key).pop() {
            last = Some(p);
        }
    }
    composer.key(Key::Esc);
    if let Some(p) = last {
        let segments: Vec<_> = p.segments.iter().map(|s| s.text.as_str()).collect();
        eprintln!("斷詞：{}", segments.join("｜"));
    }

    let (committed, latencies) = type_sentence(&mut composer, keys);
    println!("{committed}");
    let max = latencies.iter().max().copied().unwrap_or_default();
    let avg = latencies.iter().sum::<Duration>() / latencies.len().max(1) as u32;
    eprintln!(
        "{} 個按鍵；每鍵平均 {avg:.1?}、最慢 {max:.1?}",
        latencies.len()
    );
    Ok(())
}

fn lookup(args: &[String]) -> Result<(), Error> {
    let (dict_path, rest) = dict_arg(args);
    if rest.is_empty() {
        return Err(USAGE.into());
    }
    let syllables = rest
        .iter()
        .map(|s| s.parse::<Syllable>().map_err(|e| format!("{s}: {e}")))
        .collect::<Result<Vec<_>, _>>()?;

    let start = Instant::now();
    let map = map_dict(dict_path)?;
    let dict = BaseDict::from_bytes(&map)?;
    let loaded = start.elapsed();

    let start = Instant::now();
    let phrases = dict.phrases(&syllables);
    let cold = start.elapsed();
    const WARM_RUNS: u32 = 10_000;
    let start = Instant::now();
    for _ in 0..WARM_RUNS {
        std::hint::black_box(dict.phrases(std::hint::black_box(&syllables)));
    }
    let warm = start.elapsed() / WARM_RUNS;

    for p in &phrases {
        let variant = match p.variant {
            Variant::Primary => "",
            Variant::Secondary => "（次要讀音）",
            Variant::Uncommon => "（罕用讀音）",
        };
        println!("{:>8.3}  {}{}", p.log_prob, p.text, variant);
    }
    if phrases.is_empty() {
        println!("（查無此詞）");
    }
    eprintln!(
        "詞庫 {}：{} 詞、{} 詞條、{} bigram；載入與驗證 {:.1?}，首次查詢 {:.1?}，暖機後平均 {:.1?}",
        dict_path,
        dict.word_count(),
        dict.entry_count(),
        dict.bigram_count(),
        loaded,
        cold,
        warm
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn syl(s: &str) -> Vec<Syllable> {
        s.split_whitespace().map(|x| x.parse().unwrap()).collect()
    }

    /// 以真實詞庫做冒煙測試；沒有先執行 `ime-tools build-dict` 時略過。
    #[test]
    fn real_dictionary_smoke() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../", "data/base.dict");
        let Ok(bytes) = std::fs::read(path) else {
            eprintln!("skipped: {path} not found (run ime-tools build-dict)");
            return;
        };
        let dict = BaseDict::from_bytes(&bytes).unwrap();
        let first = |s: &str| dict.phrases(&syl(s)).first().map(|p| p.text.to_owned());
        assert_eq!(first("ㄋㄧˇ ㄏㄠˇ").as_deref(), Some("你好"));
        assert_eq!(first("ㄅㄢˇ ㄅㄣˇ").as_deref(), Some("版本"));
        assert_eq!(first("ㄖˋ ㄔㄤˊ").as_deref(), Some("日常"));
        assert!(!dict.phrases(&syl("ㄧ ㄍㄜ˙")).is_empty());
        assert!(!dict.phrases(&syl("ㄧˊ ㄍㄜ˙")).is_empty());
        assert!(dict.phrases(&syl("ㄅㄚ ㄅㄚ ㄅㄚ")).is_empty());
        assert!(dict.bigram_count() > 1_000_000);

        let mut composer = Composer::new(dict);
        assert_eq!(type_sentence(&mut composer, "su3cl3").0, "你好");
    }

    #[test]
    fn keys_become_syllables() {
        assert_eq!(keys_to_syllables("su3cl3"), ["ㄋㄧˇ", "ㄏㄠˇ"]);
    }
}
