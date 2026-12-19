//! 在真的 TSF 宿主（RichEdit，記事本用的同一個元件）裡按一串鍵，停在那個畫面，給 PR 截圖用。
//! 需要已安裝的輸入法。
//!
//! 腳本：一般字元照大千鍵位，功能鍵寫成 `{down}`、`{left}`、`{home}`、`{pgdn}`、`{enter}`…
//!
//! - `real_host dry "<腳本>"`：不開視窗，直接送給引擎，印出每個鍵之後的組字區與候選，
//!   用來先確認腳本會停在想要的狀態。
//! - `real_host show "<腳本>" [dark] [字級 pt] [秒數]`：開宿主、按完腳本，印出內容區在螢幕上的
//!   `x y 寬 高`，停留指定秒數讓外部截圖，再關掉。

#[cfg(windows)]
#[path = "support/host.rs"]
mod host;

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map(String::as_str).unwrap_or("");
    let script = args.get(2).cloned().unwrap_or_default();
    match mode {
        "dry" => dry(&script),
        "show" => show(&script, &args[3..]),
        _ => eprintln!("用法：real_host dry|show \"<腳本>\" [dark] [字級] [秒數]"),
    }
}

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn keys(script: &str) -> Vec<(String, ime_protocol::Key)> {
    use ime_protocol::Key;
    let mut out = Vec::new();
    let mut chars = script.chars();
    while let Some(ch) = chars.next() {
        if ch == '{' {
            let name: String = chars.by_ref().take_while(|&c| c != '}').collect();
            let key = match name.as_str() {
                "down" => Key::Down,
                "up" => Key::Up,
                "left" => Key::Left,
                "right" => Key::Right,
                "home" => Key::Home,
                "end" => Key::End,
                "pgdn" => Key::PageDown,
                "pgup" => Key::PageUp,
                "enter" => Key::Enter,
                "esc" => Key::Esc,
                "tab" => Key::Tab,
                _ => panic!("不認得的鍵 {{{name}}}"),
            };
            out.push((format!("{{{name}}}"), key));
        } else if ch == ' ' {
            out.push(("␣".into(), Key::Space));
        } else {
            out.push((ch.to_string(), Key::Char(ch)));
        }
    }
    out
}

#[cfg(windows)]
fn dry(script: &str) {
    use std::time::Duration;

    use ime_protocol::client::{Client, Handshake, pipe_name};
    use ime_protocol::{Effect, KeyEvent, Request, Response};

    let mut c = Client::connect(&pipe_name(), Duration::from_secs(2)).expect("連不上引擎");
    assert!(matches!(c.handshake().unwrap(), Handshake::Ready { .. }));
    let ctx = 9_002;
    c.call(&Request::CreateContext { context: ctx }).unwrap();
    for (label, key) in keys(script) {
        let r = c
            .call(&Request::Key {
                context: ctx,
                event: KeyEvent::plain(key),
            })
            .unwrap();
        let Response::Effects(effects) = r else {
            panic!("{r:?}")
        };
        for e in effects {
            match e {
                Effect::Preedit(p) => {
                    let marks = ime_tsf::present::marks(&p, None);
                    let segs: Vec<_> = p
                        .segments
                        .iter()
                        .map(|s| format!("{}{}", s.text, if s.pinned { "*" } else { "" }))
                        .collect();
                    println!(
                        "{label:>7} 段={segs:?} 注音={:?} 游標={} 底線={:?}",
                        p.pending, p.cursor, marks.underlines
                    );
                }
                Effect::Candidates(l) => {
                    let page: Vec<_> = l.page_items().iter().map(|c| c.text.clone()).collect();
                    println!("        候選 選={} {page:?}", l.selected);
                }
                Effect::Commit(t) => println!("{label:>7} 送出 {t:?}"),
                _ => {}
            }
        }
    }
    c.call(&Request::DestroyContext { context: ctx }).unwrap();
}

#[cfg(windows)]
fn show(script: &str, rest: &[String]) {
    use std::io::Write;
    use std::time::Duration;

    use host::{Host, Look};

    // 跟記事本一樣是 per-monitor 感知，印出的座標才是實際像素。
    // SAFETY: 沒有前置條件；在建立任何視窗之前呼叫。
    unsafe {
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
    }
    let dark = rest.iter().any(|a| a == "dark");
    let mut numbers = rest.iter().filter_map(|a| a.parse::<f64>().ok());
    let points = numbers.next().unwrap_or(16.0) as i32;
    let seconds = numbers.next().unwrap_or(3.0);
    let look = Look {
        dark,
        points,
        width: 900,
        height: 300,
    };
    let host = Host::open("Typin 測試宿主（自動輸入中，請勿操作）", look);
    host.activate_ime();
    if !host.bring_to_front() {
        eprintln!("拿不到前景視窗，SendInput 打不進去。");
        host.close();
        std::process::exit(1);
    }
    // 輸入法剛啟用時要先連上引擎，太早按的鍵會直接打進宿主。
    host::settle(Duration::from_millis(800));
    if !host::type_script(&host, script) {
        eprintln!("測試視窗失去前景，停止按鍵、不截圖。");
        host.close();
        std::process::exit(2);
    }
    host::settle(Duration::from_millis(400));
    if !host.is_foreground() {
        eprintln!("測試視窗失去前景，不截圖。");
        host.close();
        std::process::exit(2);
    }
    let (x, y, w, h) = host.client_on_screen();
    println!("{x} {y} {w} {h}");
    let _ = std::io::stdout().flush();
    // 停留期間被別的視窗蓋住時以錯誤結束，截圖的人就知道那張不能用（可能截到別的畫面）。
    let lost = host::pump_until(Duration::from_secs_f64(seconds), || !host.is_foreground());
    host.close();
    if lost.is_some() {
        eprintln!("停留期間測試視窗失去前景，這次的截圖不能用。");
        std::process::exit(3);
    }
}
