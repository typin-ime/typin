//! 評測基準 CLI（ADR 0008）。
//!
//! - `keys <大千按鍵>`：檢查按鍵如何被組成音節
//! - `lookup [--dict <詞庫檔>] <音節>...`：查詢一段音節序列對應的詞與分數
//! - `type [--dict <詞庫檔>] <大千按鍵>`：走完整的組字狀態機，最後按 Enter，印出送出的文字
//!
//! 黃金集評測會在之後加上。

use ime_core::{
    BaseDict, Composer, Dictionary, Effect, Key, KeyResult, Syllable, SyllableEditor, Variant,
};
use std::process::ExitCode;
use std::time::{Duration, Instant};

const USAGE: &str = "usage:\n  ime-bench keys <大千按鍵序列>\n  ime-bench lookup [--dict <詞庫檔>] <音節>...\n  ime-bench type [--dict <詞庫檔>] <大千按鍵序列>";
const DEFAULT_DICT: &str = "data/base.dict";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("keys") if args.len() == 2 => {
            println!("{}", keys_to_syllables(&args[1]).join(" "));
            Ok(())
        }
        Some("lookup") => lookup(&args[1..]),
        Some("type") => type_keys(&args[1..]),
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
