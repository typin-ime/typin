//! 在真的 TSF 宿主（RichEdit，記事本用的同一個元件）裡按一串鍵，停在那個畫面，給 PR 截圖用。
//! 需要已安裝的輸入法。
//!
//! 腳本：一般字元照大千鍵位，功能鍵寫成 `{down}`、`{left}`、`{home}`、`{pgdn}`、`{enter}`…
//!
//! - `real_host dry "<腳本>"`：不開視窗，直接送給引擎，印出每個鍵之後的組字區與候選，
//!   用來先確認腳本會停在想要的狀態。
//! - `real_host show "<腳本>" [dark] [字級 pt] [秒數]`：開宿主、按完腳本，印出內容區在螢幕上的
//!   `x y 寬 高`，停留指定秒數讓外部截圖，再關掉。
//! - `real_host switch [輪數]`：反覆在 Typin 與英文鍵盤之間切換，每次切回來確認打得出中文。
//! - `real_host revive`：組字到一半時結束引擎，確認打好的字留著、之後會自己重連。
//!
//! 會開測試視窗並模擬按鍵，執行期間別操作電腦；測試視窗一失去前景就停止按鍵。
//! Caps Lock 開著時會暫時關掉，結束時恢復。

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
        "switch" => switch(script.parse().unwrap_or(20)),
        "revive" => revive(),
        _ => eprintln!(
            "用法：real_host dry \"<腳本>\" | show \"<腳本>\" [dark] [字級] [秒數] | switch [輪數] | revive"
        ),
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

/// 反覆在 Typin 與英文鍵盤之間切換，每次切回來都打「ㄐㄧㄣ」，看還打不打得出中文。
#[cfg(windows)]
fn switch(rounds: usize) {
    use std::time::Duration;

    let Some(host) = host::start(
        "Typin 切換測試（自動輸入中，請勿操作）",
        host::Look::default(),
    ) else {
        eprintln!("拿不到前景視窗。");
        std::process::exit(1);
    };
    let mut broken = 0;
    for round in 1..=rounds {
        host.clear();
        if !host::type_script(&host, "rup ") {
            eprintln!("第 {round} 輪：測試視窗失去前景，停止。");
            break;
        }
        host::settle(Duration::from_millis(100));
        let chinese = host.text();
        // 首選是哪個字看詞庫，只要是中文就算成功。
        let ok = host::has_chinese(&chinese);
        if !ok {
            broken += 1;
        }
        host::type_script(&host, "{esc}");
        host.clear();
        let english = host.activate_english();
        host::settle(Duration::from_millis(200));
        if !host::type_script(&host, "a") {
            eprintln!("第 {round} 輪：測試視窗失去前景，停止。");
            break;
        }
        host::settle(Duration::from_millis(100));
        println!(
            "第 {round:>2} 輪：中文 {:?} {}　英文鍵盤 {:?}{}",
            chinese,
            if ok { "✓" } else { "✗" },
            host.text(),
            english
                .err()
                .map(|e| format!("（切換失敗：{e}）"))
                .unwrap_or_default()
        );
        host.clear();
        host.activate_ime();
    }
    println!("壞掉的輪數：{broken}/{rounds}");
    host.close();
}

/// 組字到一半時結束引擎：打好的字要留在文件裡，之後的按鍵要自己重連、打得出中文。
#[cfg(windows)]
fn revive() {
    use std::time::{Duration, Instant};

    let Some(host) = host::start(
        "Typin 重連測試（自動輸入中，請勿操作）",
        host::Look::default(),
    ) else {
        eprintln!("拿不到前景視窗。");
        std::process::exit(1);
    };
    // 打「金」但不送出，組字區還開著。
    let mut typed = host::type_script(&host, "rup ");
    let before = host.text();
    println!("結束引擎前（組字中）：{before:?}");
    // 連上不滿冷卻時間（5 秒）就斷，會被當成一直當掉而等冷卻；
    // 這裡測的是「用一陣子後斷線」，所以先等連線夠久。
    host::settle(Duration::from_millis(5500));

    let killed = std::process::Command::new("taskkill")
        .args(["/IM", "ime-engine.exe", "/F"])
        .output()
        .is_ok_and(|o| o.status.success());
    println!("結束引擎：{}", if killed { "成功" } else { "失敗" });
    host::settle(Duration::from_millis(300));

    // 第一個鍵發現斷線、交還宿主；之後的鍵重連。
    let t = Instant::now();
    typed = typed && host::type_script(&host, "rup ");
    host::settle(Duration::from_millis(200));
    let after = host.text();
    let kept = after.starts_with(&before);
    let revived = host::has_chinese(&after[before.len().min(after.len())..]);
    println!(
        "結束引擎後：{after:?}\n  組字中的字{}；之後{}（打這 4 個鍵花了 {:.0} ms）",
        if kept { "留著" } else { "不見了" },
        if revived {
            "重連成功、打得出中文"
        } else {
            "沒有中文"
        },
        t.elapsed().as_secs_f64() * 1000.0
    );
    if !typed {
        eprintln!("測試視窗失去前景，結果不完整。");
    }
    host.close();
}

#[cfg(windows)]
fn show(script: &str, rest: &[String]) {
    use std::io::Write;
    use std::time::Duration;

    use host::Look;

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
    let Some(host) = host::start("Typin 測試宿主（自動輸入中，請勿操作）", look)
    else {
        eprintln!("拿不到前景視窗，SendInput 打不進去。");
        std::process::exit(1);
    };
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
