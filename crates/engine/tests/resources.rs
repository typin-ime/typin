//! 資源閘門（ADR 0013）：真的引擎程序配真實大小的詞庫、重排模型與主題詞庫，
//! 量冷啟動、每鍵延遲與常駐記憶體，超過上限就失敗。
//!
//! 要用 release 量，也要先有 `data/base.dict`，所以平常的 `cargo test` 不跑：
//! `cargo test --release -p ime-engine --test resources -- --ignored --nocapture`。
//! 說明見 `docs/resource-gates.md`。
#![cfg(windows)]

mod support;

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ime_core::gold::{self, Sentence};
use ime_protocol::client::Client;
use ime_protocol::{Effect, Key, Request, Response};
use support::{CONTEXT, Engine, char_key, command, key, memory, percentile, type_sentence, unique};

const MAX_MEMORY: usize = 150_000_000;
const MAX_KEY_P99: Duration = Duration::from_millis(3);
const MAX_COLD_START: Duration = Duration::from_millis(500);
/// 有設這個環境變數時每鍵 p99 只報告：CI 的機器快慢差到兩倍，改由 `scripts/compare-latency.ps1`
/// 和同一台機器上的基準版本比。
const P99_REPORT_ONLY: &str = "IME_P99_REPORT_ONLY";

/// 引擎最多等重排 16 ms（`rerank.rs` 的 `BUDGET`），等到這麼久就是放棄了。
const STALL: Duration = Duration::from_millis(15);
/// 放棄之後，那次計算跑完以前的按鍵都不等，所以重排很慢時 p99 反而看不出來，要另外數。
/// 容許幾次是排程的雜訊；一輪有上萬個按鍵。
const MAX_STALLS: usize = 3;

const COLD_STARTS: usize = 11;
/// 雜訊只會讓延遲變長，退步則每一輪都會變慢，所以取最好的一輪來比。
const ROUNDS: usize = 5;
/// 有間隔、有周邊文字的那一輪打幾句；每鍵都要等，所以少一點。
const PACED_SENTENCES: usize = 40;
/// 有間隔時每鍵隔多久。
const KEY_GAP: Duration = Duration::from_millis(5);
/// 開始組字後的間隔：引擎這時在背景算周邊文字，人的下一鍵不會比這更快。
const FIRST_KEY_GAP: Duration = Duration::from_millis(40);

/// 官方主題詞庫「動漫與遊戲」加「台灣地名與路名」大約的詞數與檔案數。每個詞出現兩次，比實際多一些。
const PACK_WORDS: usize = 45_117;
const PACKS: usize = 39;
/// 只有主題詞庫有的詞，讀音是三個 `ㄘㄟˋ`；打得出來才表示主題詞庫真的載入了。
const PACK_PROBE: &str = "丁丁丁";
const PACK_PROBE_KEYS: &str = "ho4";

#[test]
#[ignore = "要 release 與 data/base.dict，見檔頭"]
fn resources_stay_within_the_limits() {
    if cfg!(debug_assertions) {
        panic!("要加 --release，debug 的數字沒有意義");
    }
    let setup = Setup::new();
    let sentences = sentences();

    let mut starts: Vec<ColdStart> = (0..COLD_STARTS).map(|_| cold_start(&setup)).collect();
    starts.sort_by_key(|s| s.first_char);
    let cold = &starts[COLD_STARTS / 2];

    let engine = setup.start(&setup.model);
    let mut client = engine.session();
    assert_eq!(
        type_sentence(&mut client, &PACK_PROBE_KEYS.repeat(3)),
        PACK_PROBE,
        "主題詞庫沒有載入，記憶體會少算"
    );
    wait_until_reranking(&setup, &mut client, &sentences);
    let rounds: Vec<Latency> = (0..ROUNDS)
        .map(|_| measure(&mut client, &sentences, Pace::BackToBack))
        .collect();
    let paced = measure(&mut client, &sentences[..PACED_SENTENCES], Pace::LikeTyping);
    let best = rounds.iter().min_by_key(|r| r.p99).unwrap();
    let stalls = rounds.iter().map(|r| r.stalls).min().unwrap();
    let (peak, private) = memory(&engine.child);

    let gate_p99 = std::env::var_os(P99_REPORT_ONLY).is_none();
    let every = |show: &dyn Fn(&Latency) -> String| {
        let all: Vec<String> = rounds.iter().map(show).collect();
        format!("連續打 {ROUNDS} 輪：{}", all.join("、"))
    };
    let rows = [
        Row {
            name: "常駐記憶體（工作集最高值）",
            value: mb(peak),
            limit: format!("≤ {}", mb(MAX_MEMORY)),
            ok: Some(peak <= MAX_MEMORY),
            note: format!("私有 {}", mb(private)),
        },
        Row {
            name: "冷啟動到選出第一個字",
            value: ms(cold.first_char),
            limit: format!("≤ {}", ms(MAX_COLD_START)),
            ok: Some(cold.first_char <= MAX_COLD_START),
            note: format!(
                "{COLD_STARTS} 次的中位數，最慢 {}；到第一個按鍵有回應 {}",
                ms(starts.last().unwrap().first_char),
                ms(cold.first_key)
            ),
        },
        Row {
            name: "每鍵 p50",
            value: ms(best.p50),
            limit: "—".to_owned(),
            ok: None,
            note: "p99 最低的那一輪".to_owned(),
        },
        Row {
            name: "每鍵 p99",
            value: ms(best.p99),
            limit: if gate_p99 {
                format!("< {}", ms(MAX_KEY_P99))
            } else {
                "和基準版本比".to_owned()
            },
            ok: gate_p99.then_some(best.p99 < MAX_KEY_P99),
            note: every(&|r| ms(r.p99)),
        },
        Row {
            name: "等不到重排的按鍵",
            value: stalls.to_string(),
            limit: format!("≤ {MAX_STALLS}"),
            ok: Some(stalls <= MAX_STALLS),
            note: every(&|r| r.stalls.to_string()),
        },
        Row {
            name: "每鍵 p99（有間隔與周邊文字）",
            value: ms(paced.p99),
            limit: "只報告".to_owned(),
            ok: None,
            note: format!("每鍵隔 {}，p50 {}", ms(KEY_GAP), ms(paced.p50)),
        },
    ];
    report(setup.model_kind, &rows);
    assert!(
        rows.iter().all(|row| row.ok != Some(false)),
        "超過 ADR 0013 的上限，見上表"
    );
}

fn ms(d: Duration) -> String {
    format!("{:.2} ms", d.as_secs_f64() * 1e3)
}

fn mb(bytes: usize) -> String {
    format!("{:.1} MB", bytes as f64 / 1e6)
}

/// 報告裡的一列；`ok` 是 `None` 表示只報告、不和上限比。
struct Row {
    name: &'static str,
    value: String,
    limit: String,
    ok: Option<bool>,
    note: String,
}

/// 印出表格；在 GitHub Actions 上也寫進 job 的摘要。
fn report(model_kind: &str, rows: &[Row]) {
    let mut report = format!(
        "### 資源閘門（ADR 0013）\n\n重排模型：{model_kind}\n\nCPU：{}\n\n| 項目 | 量到 | 上限 | 結果 | 備註 |\n|---|---|---|---|---|\n",
        cpu_name()
    );
    for Row {
        name,
        value,
        limit,
        ok,
        note,
    } in rows
    {
        let ok = match ok {
            Some(true) => "通過",
            Some(false) => "**超過**",
            None => "—",
        };
        writeln!(report, "| {name} | {value} | {limit} | {ok} | {note} |").unwrap();
    }
    println!("{report}");
    if let Some(summary) = std::env::var_os("GITHUB_STEP_SUMMARY") {
        use std::io::Write as _;
        let mut file = std::fs::File::options()
            .append(true)
            .create(true)
            .open(summary)
            .unwrap();
        writeln!(file, "{report}").unwrap();
    }
}

/// CPU 的型號；延遲要知道是哪種機器量的才看得懂。
fn cpu_name() -> String {
    windows_registry::LOCAL_MACHINE
        .open(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0")
        .and_then(|key| key.get_string("ProcessorNameString"))
        .map_or_else(|_| "不明".to_owned(), |name| name.trim().to_owned())
}

/// 引擎要讀的檔案；結束時刪掉暫存的部分。
struct Setup {
    dir: PathBuf,
    dict: PathBuf,
    model: PathBuf,
    model_kind: &'static str,
}

impl Setup {
    fn new() -> Self {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let dict = data.join("base.dict");
        assert!(
            dict.exists(),
            "沒有 {}，先照 docs/development.md 的「詞庫」建好",
            dict.display()
        );
        let dir = std::env::temp_dir().join(unique("resources"));
        std::fs::create_dir_all(dir.join("packs")).unwrap();
        let packs = ime_learn::PackStore::open(dir.join("packs"));
        for (i, text) in small_packs().iter().enumerate() {
            packs.write(&format!("pack-{i}"), text).unwrap();
            packs.set_enabled(&format!("pack-{i}"), true).unwrap();
        }
        let real = data.join("reranker.bin");
        let (model, model_kind) = if real.exists() {
            (real, "data/reranker.bin")
        } else {
            let path = dir.join("reranker.bin");
            std::fs::write(&path, random_model(&common_chars(&dict))).unwrap();
            (path, "結構和 v1 相同、權重是亂數")
        };
        Self {
            dir,
            dict,
            model,
            model_kind,
        }
    }

    fn start(&self, model: &Path) -> Engine {
        let pipe = format!(r"\\.\pipe\{}", unique("engine"));
        let child = command(&self.dict, &self.dir.join("user_dict.txt"), &pipe)
            .arg("--packs-dir")
            .arg(self.dir.join("packs"))
            .arg("--reranker")
            .arg(model)
            .spawn()
            .unwrap();
        Engine { child, pipe }
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// 黃金集的句子，按鍵的分布才像真的在打字。
fn sentences() -> Vec<Sentence> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../gold/verified.tsv");
    let mut sentences = gold::parse(&std::fs::read_to_string(path).unwrap()).unwrap();
    sentences.retain(|s| s.syllables.len() <= ime_core::composer::MAX_SYLLABLES);
    assert!(sentences.len() >= 400, "句子太少，p99 不可靠");
    sentences
}

fn keys(sentence: &Sentence) -> String {
    sentence
        .syllables
        .iter()
        .map(ime_core::daqian_keys)
        .collect()
}

struct ColdStart {
    first_key: Duration,
    first_char: Duration,
}

/// 從啟動程序量到第一個按鍵有回應，以及用 n-gram 選出第一個字。這時模型還在背景載入。
fn cold_start(setup: &Setup) -> ColdStart {
    let start = Instant::now();
    let engine = setup.start(&setup.model);
    let mut client = engine.session();
    key(&mut client, Key::Char('s'));
    let first_key = start.elapsed();
    key(&mut client, Key::Char('u'));
    let effects = key(&mut client, Key::Char('3'));
    let first_char = start.elapsed();
    assert!(
        matches!(&effects[..], [Effect::Preedit(p), ..] if p.layout().0 == "你"),
        "{effects:?}"
    );
    assert_eq!(type_sentence(&mut client, "cl3"), "你好");
    ColdStart {
        first_key,
        first_char,
    }
}

/// 等到模型真的在重排：有一句的首選和只用 n-gram 時不同。否則量到的是沒有重排的延遲。
fn wait_until_reranking(setup: &Setup, client: &mut Client, sentences: &[Sentence]) {
    let ngram_only = setup.start(Path::new("no-model.bin"));
    let mut plain = ngram_only.session();
    let expected: Vec<(String, String)> = sentences
        .iter()
        .map(|s| {
            let keys = keys(s);
            let text = type_sentence(&mut plain, &keys);
            (keys, text)
        })
        .collect();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !expected
        .iter()
        .any(|(keys, text)| type_sentence(client, keys) != *text)
    {
        assert!(Instant::now() < deadline, "重排模型一直沒有生效");
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Pace {
    /// 一收到回應就打下一鍵，沒有周邊文字。結果最穩定，拿來和上限比。
    BackToBack,
    /// 每鍵之間有空檔，前面打過的句子當作周邊文字。比較像真人，但受 CPU 省電與排程影響很大。
    LikeTyping,
}

struct Latency {
    p50: Duration,
    p99: Duration,
    /// 等了 [`STALL`] 以上的按鍵數。
    stalls: usize,
}

/// 逐鍵打完這些句子，量每鍵的來回。
fn measure(client: &mut Client, sentences: &[Sentence], pace: Pace) -> Latency {
    let mut samples = Vec::new();
    let mut surrounding = String::new();
    for sentence in sentences {
        if pace == Pace::LikeTyping {
            let request = Request::SurroundingText {
                context: CONTEXT,
                text: surrounding.clone(),
            };
            assert_eq!(client.call(&request).unwrap(), Response::Ok);
        }
        for (i, c) in keys(sentence).chars().chain(['\n']).enumerate() {
            let pressed = char_key(c);
            let start = Instant::now();
            key(client, pressed);
            samples.push(start.elapsed());
            if pace == Pace::LikeTyping {
                std::thread::sleep(if i == 0 { FIRST_KEY_GAP } else { KEY_GAP });
            }
        }
        surrounding.push_str(&sentence.text);
        surrounding.push('，');
    }
    samples.sort();
    Latency {
        p50: percentile(&samples, 0.5),
        p99: percentile(&samples, 0.99),
        stalls: samples.iter().filter(|&&d| d >= STALL).count(),
    }
}

/// 每次都一樣的亂數。
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// 和官方主題詞庫一樣多詞、一樣多個的小詞庫，每個詞三個字。前兩個依類型分，其餘依作品分。
fn small_packs() -> Vec<String> {
    let syllables: Vec<String> = sentences()
        .iter()
        .flat_map(|s| s.syllables.iter().map(ToString::to_string))
        .collect();
    let mut random = Random(0x1234_5678_9ABC_DEF1);
    let mut packs = vec![String::new(); PACKS];
    writeln!(packs[0], "{PACK_PROBE} ㄘㄟˋ ㄘㄟˋ ㄘㄟˋ").unwrap();
    for i in 1..PACK_WORDS {
        let chars =
            [i / 1000, i / 30 % 1000, i % 1000].map(|n| char::from_u32(0x4E00 + n as u32).unwrap());
        let reading = [(); 3].map(|()| syllables[random.below(syllables.len())].as_str());
        let line = format!("{} {}\n", String::from_iter(chars), reading.join(" "));
        packs[i % 2].push_str(&line);
        packs[2 + i % (PACKS - 2)].push_str(&line);
    }
    packs
}

/// 詞庫裡最常用的 5,157 個字，和重排模型 v1 的字表一樣多。字表外的字編號都相同，
/// 會讓字首快取多命中、量出來偏快，所以不能隨便挑。
fn common_chars(dict: &Path) -> Vec<char> {
    let bytes = std::fs::read(dict).unwrap();
    let dict = ime_core::BaseDict::from_bytes(&bytes).unwrap();
    let mut chars: Vec<(char, f32)> = dict
        .entries()
        .filter_map(|(_, phrase)| {
            let mut text = phrase.text.chars();
            let c = text.next()?;
            text.next().is_none().then_some((c, phrase.log_prob))
        })
        .collect();
    chars.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut seen = std::collections::HashSet::new();
    chars.retain(|(c, _)| seen.insert(*c));
    assert!(chars.len() >= 5157);
    chars[..5157].iter().map(|(c, _)| *c).collect()
}

/// 結構和重排模型 v1（docs/experiments/2026-12-24-reranker-v1.md）相同、權重是亂數的模型檔。
/// 時間與記憶體只看結構，所以沒有真的模型（不進版控）時也量得到。格式見 `export.py`。
fn random_model(chars: &[char]) -> Vec<u8> {
    const SPECIALS: u32 = 3;
    const ENDS: u32 = 11;
    let [dim, layers, heads, ff, max_len] = [256, 5, 4, 1024, 192];
    let count = chars.len() as u32;
    let vocab = count + SPECIALS;
    let mut words = vec![1, vocab, dim, layers, heads, ff, max_len, count];
    words.extend(chars.iter().map(|&c| u32::from(c)));
    words.push(ENDS);
    words.extend((0..ENDS).map(|i| i + SPECIALS));

    let mut out = b"BCLM".to_vec();
    out.extend(words.iter().flat_map(|w| w.to_le_bytes()));
    let mut random = Random(0x0FED_CBA9_8765_4321);
    let mut weights = |count: u32| {
        out.extend((0..count).flat_map(|_| {
            let unit = random.below(20_001) as f32 / 10_000.0 - 1.0;
            (unit * 0.2).to_le_bytes()
        }));
    };
    weights(vocab * dim + max_len * dim);
    let layer_norm = 2 * dim;
    let linear = |output: u32, input: u32| output * input + output;
    for _ in 0..layers {
        weights(layer_norm + linear(3 * dim, dim) + linear(dim, dim));
        weights(layer_norm + linear(ff, dim) + linear(dim, ff));
    }
    weights(layer_norm);
    out
}
