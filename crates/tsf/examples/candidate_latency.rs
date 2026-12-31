//! 量候選窗出來要多久。需要已安裝的輸入法與執行中的引擎。
//!
//! `cargo run --release -p ime-tsf --example candidate_latency -- [次數] [window [外觀]]`
//!
//! 加上 `window` 只量第 3 項：不模擬按鍵，也不需要輸入法與引擎；
//! 外觀的寫法同登錄值 `CandidateLook`，不給就用目前的設定。
//!
//! 1. 端到端：開一個 RichEdit 測試視窗，只在這個程序啟用 Typin，用 SendInput
//!    打「大家好」再按 ↓，量「送出按鍵」到「候選窗可見且畫完」。
//! 2. 引擎：↓ 一個來回（具名管道）。
//! 3. 候選窗：建立、第一次繪製、之後每次繪製（同一個程序裡直接呼叫）。
//!
//! 不含 DWM 把畫面送上螢幕的時間（最多一個螢幕更新週期，60 Hz 約 16.7 ms）。

#[cfg(windows)]
fn main() {
    let runs: usize = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(30);
    if std::env::args().nth(2).is_some_and(|part| part == "window") {
        return window::measure(runs, &window::sample());
    }
    // 端到端先跑：裝好後引擎還沒啟動時，由輸入法 DLL 把它叫起來。
    end_to_end::measure(runs);
    let list = engine::measure(runs);
    window::measure(runs, &list);
}

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn report(label: &str, samples: &mut [f64]) {
    if samples.is_empty() {
        println!("{label:<28} 沒有資料");
        return;
    }
    samples.sort_by(f64::total_cmp);
    let at = |q: f64| samples[((samples.len() - 1) as f64 * q).round() as usize];
    println!(
        "{label:<28} n={:<3} 最小 {:>6.2}  中位 {:>6.2}  p95 {:>6.2}  最大 {:>6.2} ms",
        samples.len(),
        samples[0],
        at(0.5),
        at(0.95),
        samples[samples.len() - 1]
    );
}

#[cfg(windows)]
fn ms(d: std::time::Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// 「大家好」的大千鍵位。
#[cfg(windows)]
const TYPED: &str = "284ru8 cl3";

#[cfg(windows)]
mod engine {
    use std::time::{Duration, Instant};

    use ime_protocol::client::{Client, Handshake, pipe_name};
    use ime_protocol::{CandidateList, Effect, Key, KeyEvent, Request, Response};

    pub fn measure(runs: usize) -> CandidateList {
        // 引擎可能剛被輸入法叫起來，給它一點時間。
        let started = Instant::now();
        let mut c = loop {
            match Client::connect(&pipe_name(), Duration::from_secs(2)) {
                Ok(c) => break c,
                Err(e) if started.elapsed() > Duration::from_secs(5) => {
                    panic!("連不上引擎：{e}")
                }
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        };
        assert!(matches!(c.handshake().unwrap(), Handshake::Ready { .. }));
        let ctx = 9_001;
        c.call(&Request::CreateContext { context: ctx }).unwrap();
        let mut key = |key: Key| -> (f64, Option<CandidateList>) {
            let t = Instant::now();
            let r = c
                .call(&Request::Key {
                    context: ctx,
                    event: KeyEvent::plain(key),
                })
                .unwrap();
            let elapsed = super::ms(t.elapsed());
            let Response::Effects(effects) = r else {
                panic!("{r:?}")
            };
            let list = effects.into_iter().find_map(|e| match e {
                Effect::Candidates(l) => Some(l),
                _ => None,
            });
            (elapsed, list)
        };
        let mut typing = Vec::new();
        for ch in super::TYPED.chars() {
            typing.push(key(if ch == ' ' { Key::Space } else { Key::Char(ch) }).0);
        }
        let mut open = Vec::new();
        let mut moves = Vec::new();
        let mut list = None;
        for _ in 0..runs {
            let (t, l) = key(Key::Down);
            open.push(t);
            list = list.or(l);
            moves.push(key(Key::Down).0);
            key(Key::Esc);
        }
        c.call(&Request::DestroyContext { context: ctx }).unwrap();
        println!("== 引擎（具名管道來回）");
        super::report("打注音的一個鍵", &mut typing);
        super::report("↓ 開候選", &mut open);
        super::report("↓ 移動選取", &mut moves);
        list.expect("↓ 沒有出候選")
    }
}

#[cfg(windows)]
mod window {
    use std::time::Instant;

    use ime_options::look::Look;
    use ime_protocol::{Candidate, CandidateLayout, CandidateList};
    use ime_tsf::candidate::{CandidateWindow, Style};
    use ime_tsf::present::Bounds;

    /// 三頁候選，不用引擎。
    pub fn sample() -> CandidateList {
        let words = [
            "版本", "板本", "坂本", "阪本", "版", "板", "闆", "坂", "阪", "舨",
        ];
        let items = words.iter().cycle().take(30).map(|text| Candidate {
            text: (*text).into(),
            hint: String::new(),
            start: 0,
            syllables: text.chars().count() as u32,
            demoted: false,
        });
        CandidateList {
            items: items.collect(),
            selected: 0,
            page_size: 10,
            layout: CandidateLayout::Words,
            lookup: None,
        }
    }

    pub fn measure(runs: usize, list: &CandidateList) {
        let at = Bounds {
            left: 400,
            top: 300,
            right: 460,
            bottom: 330,
        };
        let look = std::env::args().nth(3).map(|text| Look::parse(&text));
        // 讀登錄檔的時間也算在內，再換成指定的外觀。
        let style = || {
            let mut style = Style::system();
            if let Some(look) = &look {
                style.look = look.clone();
            }
            style
        };
        let t = Instant::now();
        let window = CandidateWindow::new(None).expect("建立候選窗");
        let create = super::ms(t.elapsed());
        let t = Instant::now();
        window.show_with(list, at.left, at, style()).unwrap();
        let first = super::ms(t.elapsed());
        let mut shows = Vec::new();
        let mut styles = Vec::new();
        let mut moved = list.clone();
        for i in 0..runs {
            moved.selected = (i % moved.items.len().min(10)) as u32;
            let t = Instant::now();
            let _ = Style::system();
            styles.push(super::ms(t.elapsed()));
            let t = Instant::now();
            window.show_with(&moved, at.left, at, style()).unwrap();
            shows.push(super::ms(t.elapsed()));
        }
        window.hide();
        let mut reopen = Vec::new();
        for _ in 0..runs {
            let t = Instant::now();
            window.show_with(list, at.left, at, style()).unwrap();
            reopen.push(super::ms(t.elapsed()));
            window.hide();
        }
        println!("== 候選窗（程序內直接呼叫）");
        super::report("建立視窗與 D2D 工廠", &mut [create]);
        super::report("第一次顯示（含字型）", &mut [first]);
        super::report("移動選取重畫", &mut shows);
        super::report("關掉再開", &mut reopen);
        super::report("  其中讀系統外觀", &mut styles);
    }
}

#[cfg(windows)]
#[path = "support/host.rs"]
mod host;

#[cfg(windows)]
mod end_to_end {
    use std::time::{Duration, Instant};

    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_DOWN, VK_ESCAPE};

    use super::host::{self, Host, Look};

    pub fn measure(runs: usize) {
        println!("== 端到端（SendInput → 候選窗可見且畫完）");
        let host = Host::open("Typin 速度測試（自動輸入中，請勿操作）", Look::default());
        // 先啟用輸入法：就算搶不到前景，引擎也會被叫起來，後面的量測照樣能跑。
        host.activate_ime();
        if !host.bring_to_front() {
            println!("拿不到前景視窗，SendInput 打不進去；略過端到端量測。");
            host.close();
            return;
        }
        host::settle(Duration::from_millis(800));
        if !host::type_script(&host, super::TYPED) {
            println!("測試視窗失去前景，停止按鍵；略過端到端量測。");
            host.close();
            return;
        }
        host::settle(Duration::from_millis(200));

        let mut cold = Vec::new();
        let mut warm = Vec::new();
        let mut misses = 0;
        for i in 0..=runs {
            if !host.is_foreground() {
                println!("測試視窗失去前景，提早結束。");
                break;
            }
            let t = Instant::now();
            host::press(VK_DOWN);
            match host::pump_until(Duration::from_secs(2), host::candidates_visible) {
                Some(at) => {
                    let ms = super::ms(at - t);
                    if i == 0 { &mut cold } else { &mut warm }.push(ms);
                }
                None => misses += 1,
            }
            host::settle(Duration::from_millis(30));
            if !host.is_foreground() {
                println!("測試視窗失去前景，提早結束。");
                break;
            }
            host::press(VK_ESCAPE);
            host::pump_until(Duration::from_secs(1), || !host::candidates_visible());
            host::settle(Duration::from_millis(30));
        }
        super::report("第一次 ↓（建立候選窗）", &mut cold);
        super::report("之後的 ↓", &mut warm);
        if misses > 0 {
            println!("有 {misses} 次 2 秒內沒看到候選窗（可能是英數模式或沒打進去）。");
        }
        host.close();
    }
}
