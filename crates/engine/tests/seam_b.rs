//! Seam B 整合測試：啟動真的引擎程序，假客戶端經 named pipe 握手、送按鍵、檢查效果。
#![cfg(windows)]

mod support;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use ime_core::{DictBuilder, Syllable, Variant};
use ime_protocol::client::Client;
use ime_protocol::{
    CandidateLayout, CandidateList, CannotReconvert, Chord, Effect, Key, KeyEvent, Lookup,
    Modifiers, Notice, Reading, Request, Response, Shortcuts, VERSION,
};
use support::{
    CONTEXT, Engine, char_key, command, key, key_event, percentile, spawn, type_sentence, unique,
};

fn test_dict() -> PathBuf {
    let syl =
        |s: &str| -> Vec<Syllable> { s.split_whitespace().map(|x| x.parse().unwrap()).collect() };
    let mut b = DictBuilder::new();
    b.add_phrase("你", &syl("ㄋㄧˇ"), -2.5, Variant::Primary);
    b.add_phrase("好", &syl("ㄏㄠˇ"), -2.4, Variant::Primary);
    b.add_phrase("你好", &syl("ㄋㄧˇ ㄏㄠˇ"), -4.0, Variant::Primary);
    b.add_phrase("是", &syl("ㄕˋ"), -1.5, Variant::Primary);
    b.add_phrase("市", &syl("ㄕˋ"), -3.5, Variant::Primary);
    b.add_phrase("場", &syl("ㄔㄤˇ"), -3.0, Variant::Primary);
    b.add_bigram("市", "場", -0.3);
    let path = std::env::temp_dir().join(format!("{}.dict", unique("dict")));
    std::fs::write(&path, b.build()).unwrap();
    path
}

#[test]
fn types_and_commits_a_sentence() {
    let dict = test_dict();
    let engine = Engine::start(&dict);
    let mut c = engine.session();

    let effects = key(&mut c, Key::Char('s'));
    let Some(Effect::Preedit(p)) = effects.last() else {
        panic!("{effects:?}")
    };
    assert_eq!(p.pending, "ㄋ");

    assert_eq!(type_sentence(&mut c, "u3cl3"), "你好");
    assert_eq!(type_sentence(&mut c, "g4t;3"), "市場");
    // 空組字區時，無關的鍵交還宿主。
    assert_eq!(key(&mut c, Key::Enter), vec![Effect::PassThrough]);
    drop(engine);
    let _ = std::fs::remove_file(dict);
}

#[test]
fn candidates_travel_over_the_pipe() {
    let dict = test_dict();
    let engine = Engine::start(&dict);
    let mut c = engine.session();
    for ch in "g4t;3".chars() {
        key(&mut c, Key::Char(ch));
    }
    key(&mut c, Key::Home);
    let effects = key(&mut c, Key::Down);
    let Some(Effect::Candidates(list)) = effects.last() else {
        panic!("{effects:?}")
    };
    assert_eq!(list.items[0].text, "市");
    assert_eq!(list.items[1].text, "是");
    assert_eq!(list.page_size, 10);
    let effects = key(&mut c, Key::Char('2'));
    assert!(effects.contains(&Effect::HideCandidates));
    assert_eq!(type_sentence(&mut c, ""), "是場");
    drop(engine);
    let _ = std::fs::remove_file(dict);
}

#[test]
fn a_rejected_choice_is_remembered_by_other_sessions() {
    let dict = test_dict();
    let engine = Engine::start(&dict);
    let mut c = engine.session();
    assert_eq!(type_sentence(&mut c, "su3cl3g4"), "你好是");
    for ch in "su3cl3g4".chars() {
        key(&mut c, Key::Char(ch));
    }
    key(&mut c, Key::Down);
    let effects = key_event(
        &mut c,
        KeyEvent {
            shift: true,
            ..KeyEvent::plain(Key::Delete)
        },
    );
    assert!(effects.contains(&Effect::Notice(Notice::Rejected("是".into()))));
    let list = effects.iter().find_map(|e| match e {
        Effect::Candidates(list) => Some(list),
        _ => None,
    });
    let list = list.expect("the window stays open");
    assert!(list.items[0].demoted && !list.items[1].demoted);
    assert_eq!(list.selected, 1);

    let mut other = engine.session();
    assert_eq!(type_sentence(&mut other, "su3cl3g4"), "你好市");
    drop(engine);
    let _ = std::fs::remove_file(dict);
}

#[test]
fn chosen_shortcuts_travel_with_the_key() {
    let dict = test_dict();
    let engine = Engine::start(&dict);
    let mut c = engine.session();
    let press = |c: &mut Client, key, modifiers: Modifiers| {
        key_event(
            c,
            KeyEvent {
                shift: modifiers.shift,
                ctrl: modifiers.ctrl,
                alt: modifiers.alt,
                shortcuts: Shortcuts {
                    reject: Chord {
                        key: Key::F(9),
                        modifiers: Modifiers::CTRL,
                    },
                    ..Shortcuts::DEFAULT
                },
                ..KeyEvent::plain(key)
            },
        )
    };
    for ch in "g4".chars() {
        press(&mut c, Key::Char(ch), Modifiers::NONE);
    }
    press(&mut c, Key::Down, Modifiers::NONE);
    let rejected = |effects: &[Effect]| {
        effects
            .iter()
            .any(|e| matches!(e, Effect::Notice(Notice::RejectedHere(w)) if w == "是"))
    };
    let effects = press(&mut c, Key::F(9), Modifiers::CTRL);
    assert!(rejected(&effects), "{effects:?}");
    drop(engine);
    let _ = std::fs::remove_file(dict);
}

#[test]
fn test_key_matches_key() {
    let dict = test_dict();
    let engine = Engine::start(&dict);
    let mut c = engine.session();
    // 依序送出，前面的鍵會改變狀態：'s' 之後組字區非空，連 '[' 也要吞下。
    for (k, accepted) in [
        (Key::Char('['), false),
        (Key::Enter, false),
        (Key::Char('s'), true),
        (Key::Char('['), true),
    ] {
        let resp = c
            .call(&Request::TestKey {
                context: CONTEXT,
                event: KeyEvent::plain(k),
            })
            .unwrap();
        assert_eq!(resp, Response::TestKey { accepted }, "{k:?}");
        let passed = key(&mut c, k) == vec![Effect::PassThrough];
        assert_eq!(passed, !accepted, "{k:?}");
    }
    drop(engine);
    let _ = std::fs::remove_file(dict);
}

#[test]
fn version_mismatch_is_reported_then_closed() {
    let dict = test_dict();
    let engine = Engine::start(&dict);
    // 不走 Client 的握手，自己送一個錯的版本。
    let mut c = engine.connect();
    match c
        .call(&Request::Hello {
            version: VERSION + 1,
        })
        .unwrap()
    {
        Response::Hello { version, .. } => assert_eq!(version, VERSION),
        other => panic!("{other:?}"),
    }
    // 引擎在回應後關閉連線。
    assert!(c.call(&Request::Reset { context: CONTEXT }).is_err());
    drop(engine);
    let _ = std::fs::remove_file(dict);
}

#[test]
fn second_engine_on_the_same_pipe_exits() {
    let dict = test_dict();
    let engine = Engine::start(&dict);
    drop(engine.connect()); // 確定第一個已經擁有 pipe。
    let second_user = std::env::temp_dir().join(format!("{}.txt", unique("user-dict")));
    let mut second = spawn(&dict, &second_user, &engine.pipe);
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(s) = second.try_wait().unwrap() {
            break s;
        }
        assert!(Instant::now() < deadline, "second engine kept running");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(status.success());
    // 第一個照常服務。
    let mut c = engine.session();
    assert_eq!(type_sentence(&mut c, "su3cl3"), "你好");
    drop(engine);
    let _ = std::fs::remove_file(dict);
}

#[test]
fn clients_are_served_concurrently() {
    let dict = test_dict();
    let engine = Engine::start(&dict);
    let mut a = engine.session();
    let mut b = engine.session();
    // 兩條連線各自的情境 1 互不干擾。
    key(&mut a, Key::Char('s'));
    assert_eq!(type_sentence(&mut b, "g4t;3"), "市場");
    assert_eq!(type_sentence(&mut a, "u3cl3"), "你好");
    drop(engine);
    let _ = std::fs::remove_file(dict);
}

#[test]
fn surrounding_text_is_accepted_per_context_and_never_written_down() {
    let dict = test_dict();
    let dir = std::env::temp_dir().join(unique("surrounding"));
    std::fs::create_dir_all(&dir).unwrap();
    let user_dict = dir.join("user_dict.txt");
    let pipe = format!(r"\\.\pipe\{}", unique("engine"));
    let log = dir.join("engine.log");
    let output = std::fs::File::create(&log).unwrap();
    let child = command(&dict, &user_dict, &pipe)
        .stdout(output.try_clone().unwrap())
        .stderr(output)
        .spawn()
        .unwrap();
    let engine = Engine { child, pipe };
    let mut c = engine.session();
    c.call(&Request::CreateContext { context: 2 }).unwrap();

    let secret = "絕不落地的周邊文字";
    for (context, text) in [(CONTEXT, secret), (2, "另一份文件")] {
        let text = text.to_owned();
        assert_eq!(
            c.call(&Request::SurroundingText { context, text }).unwrap(),
            Response::Ok
        );
    }
    // 兩個情境交錯打字，各自送出自己的句子。
    let second = |c: &mut Client, key: Key| {
        let event = KeyEvent::plain(key);
        c.call(&Request::Key { context: 2, event }).unwrap()
    };
    key(&mut c, Key::Char('s'));
    for ch in "g4t;3".chars() {
        second(&mut c, Key::Char(ch));
    }
    let unknown = Request::SurroundingText {
        context: 9,
        text: secret.into(),
    };
    assert!(matches!(c.call(&unknown).unwrap(), Response::Error(_)));
    // 錯誤的情境編號不影響正在進行的組字；加入使用者詞庫會寫檔，周邊文字不得跟著寫進去。
    for ch in "u3cl3".chars() {
        key(&mut c, Key::Char(ch));
    }
    let add = Request::Key {
        context: CONTEXT,
        event: KeyEvent {
            ctrl: true,
            ..KeyEvent::plain(Key::Char('2'))
        },
    };
    c.call(&add).unwrap();
    let Response::Effects(effects) = second(&mut c, Key::Enter) else {
        panic!("Enter must return effects")
    };
    assert_eq!(effects[0], Effect::Commit("市場".into()));
    assert_eq!(type_sentence(&mut c, ""), "你好");

    drop(engine);
    assert!(user_dict.exists(), "the added phrase was saved");
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            let bytes = std::fs::read(&path).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            assert!(!text.contains(secret), "{} : {text}", path.display());
        }
    }
    let _ = std::fs::remove_file(dict);
    let _ = std::fs::remove_dir_all(dir);
}

/// 請引擎重新轉換游標前的 `before`。
fn reconvert(c: &mut Client, before: &str) -> Result<Vec<Effect>, CannotReconvert> {
    reconvert_selection(c, before, "", "")
}

fn reconvert_selection(
    c: &mut Client,
    before: &str,
    selected: &str,
    after: &str,
) -> Result<Vec<Effect>, CannotReconvert> {
    reconvert_with(c, before, selected, after, true)
}

fn reconvert_with(
    c: &mut Client,
    before: &str,
    selected: &str,
    after: &str,
    lookup: bool,
) -> Result<Vec<Effect>, CannotReconvert> {
    let request = Request::Reconvert {
        context: CONTEXT,
        before: before.into(),
        selected: selected.into(),
        after: after.into(),
        lookup,
    };
    match c.call(&request).unwrap() {
        Response::Effects(e) => Ok(e),
        Response::CannotReconvert(reason) => Err(reason),
        other => panic!("unexpected response {other:?}"),
    }
}

#[test]
fn text_written_by_someone_else_can_be_reconverted() {
    let dict = test_dict();
    let dir = std::env::temp_dir().join(unique("reconvert-selection"));
    std::fs::create_dir_all(&dir).unwrap();
    let pipe = format!(r"\\.\pipe\{}", unique("engine"));
    let output = std::fs::File::create(dir.join("engine.log")).unwrap();
    let child = command(&dict, &dir.join("user_dict.txt"), &pipe)
        .stdout(output.try_clone().unwrap())
        .stderr(output)
        .spawn()
        .unwrap();
    let engine = Engine { child, pipe };
    let mut c = engine.session();
    // 沒打過任何字。
    let effects = reconvert_selection(&mut c, "你好", "市場", "你好").unwrap();
    assert_eq!(effects[0], Effect::Reclaim("市場".into()));
    let Effect::Preedit(p) = &effects[1] else {
        panic!("{effects:?}")
    };
    assert_eq!(p.display(), "市場");
    assert!(p.segments.iter().all(|s| s.pinned));
    assert_eq!(key(&mut c, Key::Enter)[0], Effect::Commit("市場".into()));

    for (selected, reason) in [
        ("hello", CannotReconvert::NoChinese),
        ("12.5", CannotReconvert::NoChinese),
        ("你好\n市場", CannotReconvert::MultipleLines),
        (&"市場".repeat(21), CannotReconvert::TooLong),
    ] {
        assert_eq!(reconvert_selection(&mut c, "", selected, ""), Err(reason));
    }

    // 選取的與前後的文字都不留在任何檔案裡。
    drop(engine);
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            let bytes = std::fs::read(&path).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            assert!(!text.contains("市場"), "{} : {text}", path.display());
            assert!(!text.contains("你好"), "{} : {text}", path.display());
        }
    }
    let _ = std::fs::remove_file(dict);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_readings_of_a_character_travel_over_the_pipe_unless_turned_off() {
    let dict = test_dict();
    let engine = Engine::start(&dict);
    let mut c = engine.session();
    let mut lookup = |on| {
        let effects = reconvert_with(&mut c, "", "好", "", on).unwrap();
        let Some(Effect::Candidates(list)) = effects.last() else {
            panic!("{effects:?}")
        };
        let lookup = list.lookup.clone();
        key(&mut c, Key::Esc);
        key(&mut c, Key::Esc);
        lookup
    };
    let expected = Lookup {
        text: "好".into(),
        readings: vec![Reading {
            zhuyin: "ㄏㄠˇ".into(),
            example: "你好".into(),
        }],
    };
    assert_eq!(lookup(true), Some(expected));
    assert_eq!(lookup(false), None);
    drop(engine);
    let _ = std::fs::remove_file(dict);
}

#[test]
fn the_last_sent_text_is_kept_in_memory_only() {
    let dict = test_dict();
    let dir = std::env::temp_dir().join(unique("reconvert"));
    std::fs::create_dir_all(&dir).unwrap();
    let user_dict = dir.join("user_dict.txt");
    let start = |log: &str| {
        let pipe = format!(r"\\.\pipe\{}", unique("engine"));
        let output = std::fs::File::create(dir.join(log)).unwrap();
        let child = command(&dict, &user_dict, &pipe)
            .stdout(output.try_clone().unwrap())
            .stderr(output)
            .spawn()
            .unwrap();
        Engine { child, pipe }
    };
    let engine = start("first.log");
    let mut c = engine.session();
    assert_eq!(type_sentence(&mut c, "su3cl3g4t;3"), "你好市場");
    // 別的連線（別的程式）拿不到。
    let nothing = Err(CannotReconvert::Nothing);
    assert_eq!(reconvert(&mut engine.session(), "你好市場"), nothing);

    let effects = reconvert(&mut c, "你好市場").unwrap();
    assert_eq!(effects[0], Effect::Reclaim("你好市場".into()));
    let Effect::Preedit(p) = &effects[1] else {
        panic!("{effects:?}")
    };
    assert_eq!((p.display().as_str(), p.cursor), ("你好市場", 4));
    assert_eq!(key(&mut c, Key::Esc)[0], Effect::Commit("你好市場".into()));

    // 資料夾裡（使用者詞庫、學習紀錄、引擎輸出）沒有任何檔案提到它。
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            let bytes = std::fs::read(&path).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            assert!(!text.contains("你好"), "{} : {text}", path.display());
            assert!(!text.contains("市場"), "{} : {text}", path.display());
        }
    }
    // 引擎重開就沒有了。
    drop(engine);
    let engine = start("second.log");
    assert_eq!(reconvert(&mut engine.session(), "你好市場"), nothing);
    drop(engine);
    let _ = std::fs::remove_file(dict);
    let _ = std::fs::remove_dir_all(dir);
}

/// 協定 fuzzing 在 `crates/fuzz`；這裡確認真的引擎收到亂位元組時只關掉那條連線。
#[test]
fn malformed_bytes_only_end_their_own_connection() {
    use std::io::{Read, Write};

    let dict = test_dict();
    let user_dict = std::env::temp_dir().join(format!("{}.txt", unique("user-dict")));
    let pipe = format!(r"\\.\pipe\{}", unique("engine"));
    let child = command(&dict, &user_dict, &pipe)
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut engine = Engine { child, pipe };
    let mut typing = engine.session();
    key(&mut typing, Key::Char('s'));

    let frame = |payload: &[u8]| [&(payload.len() as u32).to_le_bytes(), payload].concat();
    let hello = frame(&ime_protocol::encode_request(&Request::Hello {
        version: VERSION,
    }));
    for bytes in [
        frame(&[]),
        frame(&[0xFF; 64]),
        u32::MAX.to_le_bytes().to_vec(),
        // 握手之後才送壞的內容：未知的請求、被截斷的按鍵、不是字元的碼點。
        [hello.clone(), frame(&[200])].concat(),
        [hello.clone(), frame(&[6, 1, 0, 0, 0, 0])].concat(),
        [hello, frame(&[6, 1, 0, 0, 0, 0, 0, 0xD8, 0, 0, 0, 0, 0])].concat(),
    ] {
        // 正在等下一個客戶端的實例可能還沒換上，借 Client 等到 pipe 就緒。
        drop(engine.connect());
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut raw = loop {
            match std::fs::File::options()
                .read(true)
                .write(true)
                .open(&engine.pipe)
            {
                Ok(file) => break file,
                Err(e) => assert!(Instant::now() < deadline, "{e}"),
            }
        };
        raw.write_all(&bytes).unwrap();
        // 引擎回報錯誤後關閉連線，所以一定讀得到結尾。
        let mut reply = Vec::new();
        let _ = raw.read_to_end(&mut reply);
        assert!(!reply.is_empty(), "引擎要先回報錯誤：{bytes:?}");
    }

    // 組到一半的另一條連線不受影響。
    assert_eq!(type_sentence(&mut typing, "u3cl3"), "你好");
    let mut stderr = engine.child.stderr.take().unwrap();
    drop(engine);
    let mut log = String::new();
    stderr.read_to_string(&mut log).unwrap();
    assert!(!log.contains("panicked"), "{log}");
    let _ = std::fs::remove_file(dict);
}

/// 量一個按鍵的來回延遲（客戶端送出到收到效果），印出 p50 / p99。
fn measure(c: &mut Client, sentences: &[&str], rounds: usize) -> (Duration, Duration) {
    let mut samples = Vec::new();
    for _ in 0..rounds {
        for s in sentences {
            for ch in s.chars().chain(Some('\n')) {
                let k = char_key(ch);
                let start = Instant::now();
                key(c, k);
                samples.push(start.elapsed());
            }
        }
    }
    samples.sort();
    (percentile(&samples, 0.5), percentile(&samples, 0.99))
}

#[test]
fn key_round_trip_latency() {
    let dict = test_dict();
    let engine = Engine::start(&dict);
    let mut c = engine.session();
    measure(&mut c, &["su3cl3"], 50); // 暖身
    let (p50, p99) = measure(&mut c, &["su3cl3", "g4t;3"], 500);
    println!("Seam B 按鍵來回（測試詞庫）：p50 {p50:?}，p99 {p99:?}");

    // TestKey 幾乎不做事，量到的就是 IPC 本身的來回成本（ADR 0003 預算的對象）。
    let mut samples: Vec<Duration> = (0..5000)
        .map(|_| {
            let start = Instant::now();
            c.call(&Request::TestKey {
                context: CONTEXT,
                event: KeyEvent::plain(Key::Char('s')),
            })
            .unwrap();
            start.elapsed()
        })
        .collect();
    samples.sort();
    let (t50, t99) = (percentile(&samples, 0.5), percentile(&samples, 0.99));
    println!("Seam B IPC 來回（TestKey）：p50 {t50:?}，p99 {t99:?}");
    // 預算是 0.1 ms；CI 機器吵雜，這裡只擋明顯的退化，實際數字記在文件裡。
    assert!(p50 < Duration::from_millis(1), "p50 {p50:?}");
    drop(engine);
    let _ = std::fs::remove_file(dict);
}

/// 只有兩個同音字，n-gram 幾乎同分，`first` 略高。
fn near_tie_dict(first: &str) -> PathBuf {
    let shi: Syllable = "ㄕˋ".parse().unwrap();
    let mut b = DictBuilder::new();
    for text in ["市", "是"] {
        let score = if text == first { -2.0 } else { -2.0001 };
        b.add_phrase(text, &[shi], score, Variant::Primary);
    }
    let path = std::env::temp_dir().join(format!("{}.dict", unique("near-tie")));
    std::fs::write(&path, b.build()).unwrap();
    path
}

fn start_with_reranker(dict: &Path, model: &Path) -> Engine {
    let user_dict = std::env::temp_dir().join(format!("{}.txt", unique("user-dict")));
    let pipe = format!(r"\\.\pipe\{}", unique("engine"));
    let child = command(dict, &user_dict, &pipe)
        .arg("--reranker")
        .arg(model)
        .spawn()
        .unwrap();
    Engine { child, pipe }
}

/// 模型決定首選：不論 n-gram 偏好哪個字，載入模型後都選同一個。載入前打的字照 n-gram 首選。
#[test]
fn the_model_picks_the_first_choice_once_loaded() {
    let model = Path::new(env!("CARGO_MANIFEST_DIR")).join("../neural/tests/data/tiny.bin");
    let mut overruled = Vec::new();
    for first in ["市", "是"] {
        let dict = near_tie_dict(first);
        let engine = start_with_reranker(&dict, &model);
        let mut c = engine.session();
        // 模型在背景載入，多打幾次；兩份詞庫中必有一份的 n-gram 首選會被模型推翻。
        let changed = (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(2));
            type_sentence(&mut c, "g4") != first
        });
        overruled.push(changed);
        drop(engine);
        let _ = std::fs::remove_file(dict);
    }
    overruled.sort();
    assert_eq!(overruled, [false, true]);
}

#[test]
fn a_broken_model_never_interrupts_typing() {
    let dict = test_dict();
    let broken = std::env::temp_dir().join(format!("{}.bin", unique("broken-model")));
    std::fs::write(&broken, b"BCLM but not really").unwrap();
    for model in [&broken, Path::new("does/not/exist.bin")] {
        let engine = start_with_reranker(&dict, model);
        let mut c = engine.session();
        for _ in 0..5 {
            assert_eq!(type_sentence(&mut c, "su3cl3"), "你好");
        }
    }
    let _ = std::fs::remove_file(broken);
    let _ = std::fs::remove_file(dict);
}

#[test]
fn the_settings_see_whether_the_model_works_and_can_load_it_again() {
    use ime_protocol::ModelState;
    let tiny = Path::new(env!("CARGO_MANIFEST_DIR")).join("../neural/tests/data/tiny.bin");
    let dict = test_dict();
    let model = std::env::temp_dir().join(format!("{}.bin", unique("model")));
    std::fs::write(&model, b"BCLM but not really").unwrap();
    let engine = start_with_reranker(&dict, &model);
    let _typing = engine.session();
    let settles_as = |wanted| {
        (0..500).any(|_| {
            std::thread::sleep(Duration::from_millis(10));
            ime_protocol::client::model_state(&engine.pipe).unwrap() == wanted
        })
    };
    assert!(settles_as(ModelState::Missing));

    std::fs::copy(tiny, &model).unwrap();
    ime_protocol::client::reload(&engine.pipe).unwrap();
    assert!(settles_as(ModelState::Ready));

    drop(engine);
    let _ = std::fs::remove_file(model);
    let _ = std::fs::remove_file(dict);
}

#[test]
fn two_contexts_on_same_connection_do_not_interfere() {
    let dict = test_dict();
    let engine = Engine::start(&dict);
    let mut c = engine.session();
    const CTX_B: u32 = 2;
    assert_eq!(
        c.call(&Request::CreateContext { context: CTX_B }).unwrap(),
        Response::Ok
    );

    let send = |c: &mut Client, ctx: u32, ch: char| match c
        .call(&Request::Key {
            context: ctx,
            event: KeyEvent::plain(Key::Char(ch)),
        })
        .unwrap()
    {
        Response::Effects(e) => e,
        other => panic!("unexpected response {other:?}"),
    };
    let commit = |c: &mut Client, ctx: u32| -> String {
        match c
            .call(&Request::Key {
                context: ctx,
                event: KeyEvent::plain(Key::Enter),
            })
            .unwrap()
        {
            Response::Effects(e) => e
                .into_iter()
                .filter_map(|ef| match ef {
                    Effect::Commit(t) => Some(t),
                    _ => None,
                })
                .collect(),
            other => panic!("unexpected response {other:?}"),
        }
    };

    // 兩個情境交錯打字，彼此組字區完全獨立。
    send(&mut c, CONTEXT, 's');
    send(&mut c, CTX_B, 'g');
    send(&mut c, CONTEXT, 'u');
    send(&mut c, CTX_B, '4');
    send(&mut c, CONTEXT, '3');
    send(&mut c, CTX_B, 't');
    send(&mut c, CONTEXT, 'c');
    send(&mut c, CTX_B, ';');
    send(&mut c, CONTEXT, 'l');
    send(&mut c, CTX_B, '3');
    send(&mut c, CONTEXT, '3');

    assert_eq!(commit(&mut c, CTX_B), "市場");
    assert_eq!(commit(&mut c, CONTEXT), "你好");
    drop(engine);
    let _ = std::fs::remove_file(dict);
}

#[test]
fn engine_restart_after_forced_kill_resumes_typing() {
    let dict = test_dict();
    let mut engine = Engine::start(&dict);
    let pipe = engine.pipe.clone();
    let mut c = engine.session();
    assert_eq!(type_sentence(&mut c, "su3cl3"), "你好");

    // 強制結束引擎，舊連線立刻回報錯誤。
    engine.child.kill().unwrap();
    engine.child.wait().unwrap();
    assert!(
        c.call(&Request::Key {
            context: CONTEXT,
            event: KeyEvent::plain(Key::Char('s')),
        })
        .is_err()
    );

    // 在同一條管線重新啟動引擎，客戶端重連後可照常打字。
    let user_dict = std::env::temp_dir().join(format!("{}.txt", unique("user-dict")));
    engine.child = spawn(&dict, &user_dict, &pipe);
    let mut c2 = engine.session();
    assert_eq!(type_sentence(&mut c2, "g4t;3"), "市場");
    drop(engine);
    let _ = std::fs::remove_file(dict);
    let _ = std::fs::remove_file(user_dict);
}

#[test]
fn user_dict_hot_reloads_manual_edit() {
    let dict = test_dict();
    let dir = std::env::temp_dir().join(unique("ud-reload"));
    std::fs::create_dir_all(&dir).unwrap();
    let user_dict = dir.join("user_dict.txt");

    let engine = Engine::start_with_user_dict(&dict, &user_dict);
    let mut c = engine.session();
    assert_eq!(type_sentence(&mut c, "su3cl3"), "你好");

    // 手動編輯文字檔，不重啟引擎直接生效。
    std::fs::write(&user_dict, "擬好 ㄋㄧˇ ㄏㄠˇ\n").unwrap();
    assert_eq!(type_sentence(&mut c, "su3cl3"), "擬好");

    drop(engine);
    let _ = std::fs::remove_file(dict);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn corrupt_user_dict_is_quarantined_and_engine_keeps_working() {
    let dict = test_dict();
    let dir = std::env::temp_dir().join(unique("ud-corrupt"));
    std::fs::create_dir_all(&dir).unwrap();
    let user_dict = dir.join("user_dict.txt");
    let bad = "壞掉的一行 BAD_ZHUYIN\n";
    std::fs::write(&user_dict, bad).unwrap();

    let engine = Engine::start_with_user_dict(&dict, &user_dict);
    let mut c = engine.session();
    assert_eq!(type_sentence(&mut c, "su3cl3"), "你好");

    let backup = dir.join("user_dict.corrupt.txt");
    assert!(backup.exists(), "corrupt user dict should be quarantined");
    assert_eq!(std::fs::read_to_string(&backup).unwrap(), bad);

    drop(engine);
    let _ = std::fs::remove_file(dict);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn phrase_pack_applies_to_new_contexts_while_enabled() {
    let dict = test_dict();
    let dir = std::env::temp_dir().join(unique("packs"));
    let packs = dir.join("packs");
    std::fs::create_dir_all(&packs).unwrap();
    std::fs::write(packs.join("test.txt"), "郝橋 ㄏㄠˇ ㄑㄧㄠˊ\n").unwrap();
    let store = ime_learn::PackStore::open(&packs);

    // 主題詞庫資料夾預設在使用者詞庫旁邊；還沒開啟時沒有作用。
    let engine = Engine::start_with_user_dict(&dict, &dir.join("user_dict.txt"));
    let mut c = engine.session();
    assert_eq!(type_sentence(&mut c, "cl3ful6"), "好ㄑㄧㄠˊ");

    // 開關不必重啟引擎，下一個輸入情境就生效。
    store.set_enabled("test", true).unwrap();
    assert_eq!(type_sentence(&mut engine.session(), "cl3ful6"), "郝橋");
    store.set_enabled("test", false).unwrap();
    assert_eq!(type_sentence(&mut engine.session(), "cl3ful6"), "好ㄑㄧㄠˊ");

    drop(engine);
    let _ = std::fs::remove_file(dict);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn reload_switches_packs_in_contexts_that_are_already_open() {
    let dict = test_dict();
    let dir = std::env::temp_dir().join(unique("reload"));
    let packs = dir.join("packs");
    std::fs::create_dir_all(&packs).unwrap();
    std::fs::write(packs.join("test.txt"), "郝橋 ㄏㄠˇ ㄑㄧㄠˊ\n").unwrap();
    let store = ime_learn::PackStore::open(&packs);
    let engine = Engine::start_with_user_dict(&dict, &dir.join("user_dict.txt"));
    let mut typing = engine.session();
    assert_eq!(type_sentence(&mut typing, "cl3ful6"), "好ㄑㄧㄠˊ");

    // 設定介面是另一條連線，不必建立輸入情境。
    let mut settings = engine.connect();
    settings.handshake().unwrap();
    store.set_enabled("test", true).unwrap();
    assert_eq!(settings.call(&Request::Reload).unwrap(), Response::Ok);
    assert_eq!(type_sentence(&mut typing, "cl3ful6"), "郝橋");

    // 正在組的字不會中途改變，送出之後才換。
    for ch in "cl3ful".chars() {
        key(&mut typing, Key::Char(ch));
    }
    store.set_enabled("test", false).unwrap();
    assert_eq!(settings.call(&Request::Reload).unwrap(), Response::Ok);
    assert_eq!(type_sentence(&mut typing, "6"), "郝橋");
    assert_eq!(type_sentence(&mut typing, "cl3ful6"), "好ㄑㄧㄠˊ");

    drop(engine);
    let _ = std::fs::remove_file(dict);
    let _ = std::fs::remove_dir_all(dir);
}

/// 只有兩個同音詞的詞庫，`first` 是首選。
fn dict_preferring(first: &str, second: &str) -> Vec<u8> {
    let reading: Vec<Syllable> = vec!["ㄕˋ".parse().unwrap()];
    let mut b = DictBuilder::new();
    b.add_phrase(first, &reading, -1.5, Variant::Primary);
    b.add_phrase(second, &reading, -3.5, Variant::Primary);
    b.build()
}

#[test]
fn a_downloaded_dictionary_is_used_without_restarting() {
    let dir = std::env::temp_dir().join(unique("updates"));
    let updates = dir.join("updates");
    std::fs::create_dir_all(&dir).unwrap();
    let dict = dir.join("base.dict");
    std::fs::write(&dict, dict_preferring("是", "市")).unwrap();
    let start = || {
        let pipe = format!(r"\\.\pipe\{}", unique("engine"));
        let child = command(&dict, &dir.join("user_dict.txt"), &pipe)
            .arg("--updates-dir")
            .arg(&updates)
            .spawn()
            .unwrap();
        Engine { child, pipe }
    };
    let install = |serial, bytes: &[u8]| {
        ime_learn::install_data(&updates, serial, |to| {
            std::fs::write(to.join("base.dict"), bytes)
        })
        .unwrap();
    };
    let engine = start();
    let mut typing = engine.session();
    let mut updater = engine.connect();
    updater.handshake().unwrap();
    assert_eq!(type_sentence(&mut typing, "g4"), "是");

    // 正在組的字不會中途改變，送出之後才換。
    key(&mut typing, Key::Char('g'));
    install(1, &dict_preferring("事", "是"));
    assert_eq!(updater.call(&Request::Reload).unwrap(), Response::Ok);
    assert_eq!(type_sentence(&mut typing, "4"), "是");
    assert_eq!(type_sentence(&mut typing, "g4"), "事");
    assert_eq!(type_sentence(&mut engine.session(), "g4"), "事");

    // 讀不懂的新詞庫不會弄壞正在用的。
    install(2, b"not a dictionary");
    assert_eq!(updater.call(&Request::Reload).unwrap(), Response::Ok);
    assert_eq!(type_sentence(&mut typing, "g4"), "事");
    drop(engine);

    // 重新啟動時只剩隨程式安裝的可以用。
    let engine = start();
    assert_eq!(type_sentence(&mut engine.session(), "g4"), "是");
    drop(engine);

    // 換過之後，舊的可以刪掉。
    install(3, &dict_preferring("事", "是"));
    ime_learn::remove_old_data(&updates);
    assert!(!updates.join("1-1").exists() && !updates.join("2-1").exists());
    let engine = start();
    assert_eq!(type_sentence(&mut engine.session(), "g4"), "事");
    drop(engine);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn reload_picks_up_deleted_learned_records_immediately() {
    let dict = test_dict();
    let dir = std::env::temp_dir().join(unique("reload-learned"));
    std::fs::create_dir_all(&dir).unwrap();
    let user_dict = dir.join("user_dict.txt");
    let learned_path = ime_learn::learned_path_beside(&user_dict);
    let today = ime_learn::today();
    let mut learned = ime_core::Learned::new(today);
    learned.insert(
        vec!["ㄕˋ".parse().unwrap()],
        ime_core::learned::Preference {
            context: ime_core::learned::Context::After("你好".into()),
            word: "市".into(),
            picks: 3.0,
            uses: 0.0,
            rejections: 0.0,
            day: today,
        },
    );
    ime_learn::write_learned(&learned_path, &learned).unwrap();

    let engine = Engine::start_with_user_dict(&dict, &user_dict);
    let mut typing = engine.session();
    assert_eq!(type_sentence(&mut typing, "su3cl3g4"), "你好市");

    // 模擬設定介面刪除學習紀錄後立刻通知引擎重載（不等 1 秒的輪詢間隔）。
    learned.clear();
    ime_learn::write_learned(&learned_path, &learned).unwrap();
    let mut settings = engine.connect();
    settings.handshake().unwrap();
    assert_eq!(settings.call(&Request::Reload).unwrap(), Response::Ok);
    assert_eq!(type_sentence(&mut typing, "su3cl3g4"), "你好是");

    drop(engine);
    let _ = std::fs::remove_file(dict);
    let _ = std::fs::remove_dir_all(dir);
}

/// 打一句（先送周邊文字）後結束引擎，回傳它寫到 stderr 的紀錄。
fn stderr_after_typing(extra: &[&str]) -> String {
    let dict = test_dict();
    let user_dict = std::env::temp_dir().join(format!("{}.txt", unique("user-dict")));
    let pipe = format!(r"\\.\pipe\{}", unique("engine"));
    let child = command(&dict, &user_dict, &pipe)
        .args(extra)
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut engine = Engine { child, pipe };
    let mut c = engine.session();
    let resp = c
        .call(&Request::SurroundingText {
            context: CONTEXT,
            text: "私密前文".into(),
        })
        .unwrap();
    assert_eq!(resp, Response::Ok);
    assert_eq!(type_sentence(&mut c, "su3cl3"), "你好");
    let mut stderr = engine.child.stderr.take().unwrap();
    drop(engine);
    let mut log = String::new();
    std::io::Read::read_to_string(&mut stderr, &mut log).unwrap();
    log
}

#[test]
fn trace_records_keys_and_effects_but_not_the_surrounding_text() {
    let log = stderr_after_typing(&["--trace"]);
    assert!(log.contains("Enter"), "{log}");
    assert!(log.contains(r#"Commit("你好")"#), "{log}");
    assert!(log.contains("SurroundingText"), "{log}");
    assert!(!log.contains("私密"), "{log}");
}

#[test]
fn nothing_is_recorded_without_trace() {
    assert_eq!(stderr_after_typing(&[]), "");
}

/// 測試用的選項機碼，結束時刪掉。
struct OptionsKey(String);

impl Drop for OptionsKey {
    fn drop(&mut self) {
        let _ = windows_registry::CURRENT_USER.remove_tree(&self.0);
    }
}

#[test]
fn choices_are_kept_in_the_folder_the_user_chose_and_survive_a_restart() {
    let dict = test_dict();
    let dir = std::env::temp_dir().join(unique("user-folder"));
    let key_name = OptionsKey(format!(r"Software\{}", unique("options")));
    ime_options::Options::at(&key_name.0)
        .set_user_folder(Some(&dir))
        .unwrap();
    // 不給 --user-dict：位置來自選項。APPDATA 也換掉，不碰使用者真正的資料。
    let start = || {
        let pipe = format!(r"\\.\pipe\{}", unique("engine"));
        let child = Command::new(env!("CARGO_BIN_EXE_ime-engine"))
            .arg("--dict")
            .arg(&dict)
            .args(["--options-key", &key_name.0, "--pipe", &pipe])
            .env("APPDATA", dir.join("appdata"))
            .spawn()
            .unwrap();
        Engine { child, pipe }
    };

    let engine = start();
    let mut c = engine.session();
    for ch in "su3cl3g4".chars() {
        key(&mut c, Key::Char(ch));
    }
    key(&mut c, Key::Down);
    key(&mut c, Key::Char('2'));
    assert_eq!(type_sentence(&mut c, ""), "你好市");
    assert_eq!(type_sentence(&mut c, "su3cl3g4"), "你好市");

    // 幾秒內寫進檔案；之後引擎被強制結束也不會忘記。
    let file = dir.join("user_dict.learned.txt");
    let deadline = Instant::now() + Duration::from_secs(20);
    while !std::fs::read_to_string(&file).is_ok_and(|t| t.contains("市\tㄕˋ\t>你好\t1\t")) {
        assert!(Instant::now() < deadline, "the choice was never saved");
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(engine);
    let engine = start();
    assert_eq!(type_sentence(&mut engine.session(), "su3cl3g4"), "你好市");

    drop(engine);
    let _ = std::fs::remove_file(dict);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn emoji_and_quick_phrases_follow_the_file_and_the_switches_at_once() {
    let dir = std::env::temp_dir().join(unique("special-input"));
    std::fs::create_dir_all(&dir).unwrap();
    let dict = dir.join("base.dict");
    std::fs::rename(test_dict(), &dict).unwrap();
    std::fs::write(dir.join("emoji.txt"), "👋\t揮手\t你好 再見\n").unwrap();
    std::fs::write(dir.join("emoji-picks.txt"), "你好\t(´▽`)ﾉ\n").unwrap();
    let key_name = OptionsKey(format!(r"Software\{}", unique("options")));
    let options = ime_options::Options::at(&key_name.0);
    let pipe = format!(r"\\.\pipe\{}", unique("engine"));
    let child = command(&dict, &dir.join("user_dict.txt"), &pipe)
        .args(["--options-key", &key_name.0])
        .spawn()
        .unwrap();
    let engine = Engine { child, pipe };
    let mut c = engine.session();
    // 重新打「你好」、打開候選窗、再按 `：一般候選，以及表情層（沒有時是 `None`）。
    let mut open = || {
        c.call(&Request::Reset { context: CONTEXT }).unwrap();
        for ch in "su3cl3".chars() {
            key(&mut c, Key::Char(ch));
        }
        let mut list = |k| {
            key(&mut c, k).into_iter().find_map(|e| match e {
                Effect::Candidates(list) => Some(list),
                _ => None,
            })
        };
        let texts = |list: CandidateList| -> Vec<String> {
            list.items.into_iter().map(|c| c.text).collect()
        };
        let words = texts(list(Key::Down).expect("the window is open"));
        let title = "「你好」的表情".to_owned();
        let emoji = list(Key::Char('`'))
            .filter(|list| list.layout == CandidateLayout::EmojiGrid { title })
            .map(texts);
        (words, emoji)
    };
    let words = |all: &[&str]| -> Vec<String> { all.iter().map(|s| s.to_string()).collect() };
    let emoji = Some(words(&["(´▽`)ﾉ", "👋"]));
    assert_eq!(open(), (words(&["你好", "好"]), emoji.clone()));

    // 手動編輯檔案、在設定裡關掉，下一次打開候選窗就生效；兩個互不影響。
    std::fs::write(dir.join("quick_phrases.txt"), "你好 您好，請問\n").unwrap();
    let with_phrase = words(&["你好", "您好，請問", "好"]);
    assert_eq!(open(), (with_phrase.clone(), emoji.clone()));
    options.set_quick_phrases(false).unwrap();
    assert_eq!(open(), (words(&["你好", "好"]), emoji));
    options.set_quick_phrases(true).unwrap();
    options.set_emoji(false).unwrap();
    assert_eq!(open(), (with_phrase, None));

    drop(engine);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn glyph_preferences_follow_the_file_from_the_next_composition() {
    let dir = std::env::temp_dir().join(unique("glyphs"));
    std::fs::create_dir_all(&dir).unwrap();
    let dict = test_dict();
    let pipe = format!(r"\\.\pipe\{}", unique("engine"));
    let child = command(&dict, &dir.join("user_dict.txt"), &pipe)
        .spawn()
        .unwrap();
    let engine = Engine { child, pipe };
    let mut c = engine.session();
    assert_eq!(type_sentence(&mut c, "su3cl3"), "你好");
    // 手動編輯檔案，下一次開始組字就生效。
    std::fs::write(dir.join("glyphs.txt"), "你 妳\n").unwrap();
    assert_eq!(type_sentence(&mut c, "su3cl3"), "妳好");

    drop(engine);
    let _ = std::fs::remove_file(dict);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn numbers_and_dates_follow_their_switches_at_once() {
    let dir = std::env::temp_dir().join(unique("numbers"));
    std::fs::create_dir_all(&dir).unwrap();
    let dict = test_dict();
    let key_name = OptionsKey(format!(r"Software\{}", unique("options")));
    let options = ime_options::Options::at(&key_name.0);
    let pipe = format!(r"\\.\pipe\{}", unique("engine"));
    let child = command(&dict, &dir.join("user_dict.txt"), &pipe)
        .args(["--options-key", &key_name.0])
        .spawn()
        .unwrap();
    let engine = Engine { child, pipe };
    let mut c = engine.session();
    // 選取的文字的第二個候選；不能重新轉換時是 `None`。
    let mut second = |selected: &str| {
        c.call(&Request::Reset { context: CONTEXT }).unwrap();
        let effects = reconvert_selection(&mut c, "", selected, "").ok()?;
        effects.into_iter().find_map(|e| match e {
            Effect::Candidates(list) => list.items.into_iter().nth(1).map(|c| c.text),
            _ => None,
        })
    };
    // 沒有設定過就是開著。
    assert_eq!(second("1234").as_deref(), Some("壹仟貳佰參拾肆"));
    assert_eq!(second("2026/12/25").as_deref(), Some("民國115年12月25日"));
    options.set_numerals(false).unwrap();
    assert_eq!(second("1234"), None);
    assert_eq!(second("2026/12/25").as_deref(), Some("民國115年12月25日"));
    options.set_numerals(true).unwrap();
    options.set_dates(false).unwrap();
    assert_eq!(second("1234").as_deref(), Some("壹仟貳佰參拾肆"));
    assert_eq!(second("2026/12/25"), None);

    drop(engine);
    let _ = std::fs::remove_file(dict);
    let _ = std::fs::remove_dir_all(dir);
}
