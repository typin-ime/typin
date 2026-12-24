//! 在真的 TSF 宿主（RichEdit，記事本用的同一個元件）裡按一串鍵，停在那個畫面，給 PR 截圖用。
//! 需要已安裝的輸入法。
//!
//! 腳本：一般字元照大千鍵位，功能鍵寫成 `{down}`、`{left}`、`{home}`、`{pgdn}`、`{enter}`…，
//! `{reconvert}` 是重新轉換（Win+/），`{selectall}` 是 Ctrl+A（只有 `show` 認得）。
//!
//! - `real_host dry "<腳本>"`：不開視窗，直接送給引擎，印出每個鍵之後的組字區與候選，
//!   用來先確認腳本會停在想要的狀態。
//! - `real_host show "<腳本>" [dark] [字級 pt] [秒數]`：開宿主、按完腳本，印出內容區在螢幕上的
//!   `x y 寬 高`，停留指定秒數讓外部截圖，再關掉。
//! - `real_host switch [輪數]`：反覆在 Typin 與英文鍵盤之間切換，每次切回來確認打得出中文。
//! - `real_host mode`：驗證 Shift、Caps Lock、候選窗與中英混合組字。
//! - `real_host revive`：組字到一半時結束引擎，確認打好的字留著、之後會自己重連。
//!
//! 會開測試視窗並模擬按鍵，執行期間別操作電腦；測試視窗一失去前景就停止按鍵。
//! Caps Lock 開著時會暫時關掉，結束時恢復。

#[cfg(windows)]
#[path = "support/engine.rs"]
mod engine;
#[cfg(windows)]
#[path = "support/host.rs"]
mod host;

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map(String::as_str).unwrap_or("");
    let script = args.get(2).cloned().unwrap_or_default();
    match mode {
        "mode" => mode_test().unwrap_or_else(|e| {
            eprintln!("{e}");
            std::process::exit(1)
        }),
        "dry" => dry(&script),
        "show" => show(&script, &args[3..]),
        "switch" => switch(script.parse().unwrap_or(20)),
        "revive" => revive(),
        _ => eprintln!(
            "用法：real_host dry \"<腳本>\" | show \"<腳本>\" [dark] [字級] [秒數] | switch [輪數] | revive | mode"
        ),
    }
}

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn mode_test() -> Result<(), String> {
    use ime_tsf::mode;
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    use windows::Win32::UI::TextServices::{CLSID_TF_ThreadMgr, ITfThreadMgr};

    let host = host::start("Typin 中英切換測試", host::Look::default()).ok_or("拿不到前景視窗")?;
    let result = (|| {
        // SAFETY: 宿主已在這條執行緒初始化 COM；Activate 和 Deactivate 成對。
        let tm: ITfThreadMgr =
            unsafe { CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER) }
                .map_err(|e| e.to_string())?;
        let c = mode::compartment(&tm, &mode::GUID_MODE).ok_or("拿不到全域中英模式")?;
        let id = unsafe { tm.Activate() }.map_err(|e| e.to_string())?;
        let original = mode::read(&c);
        mode::write(&c, id, false);
        host::settle(std::time::Duration::from_millis(100));
        let result = check_mode(&host);
        mode::write(&c, id, original);
        let restored = mode::read(&c) == original;
        // SAFETY: 對應上方成功的 Activate。
        unsafe { tm.Deactivate() }.map_err(|e| e.to_string())?;
        if !restored {
            return Err("未能還原全域中英模式".into());
        }
        result
    })();
    host.close();
    result
}

#[cfg(windows)]
fn check_mode(host: &host::Host) -> Result<(), String> {
    let send = |script| {
        if host::type_script(host, script) {
            Ok(())
        } else {
            Err("測試視窗失去前景".to_string())
        }
    };
    let expect = |expected: &str| {
        let actual = host.text();
        if actual == expected {
            Ok(())
        } else {
            Err(format!("預期 {expected:?}，實際 {actual:?}"))
        }
    };
    send("{shift}a")?;
    expect("a")?;
    host.clear();
    send("{shift}rup ")?;
    let word = host.text();
    if !host::has_chinese(&word) {
        return Err(format!("切回中文後得到 {word:?}"));
    }
    send("{down}")?;
    if !host::candidates_visible() {
        return Err("候選窗未開啟".into());
    }
    send("{shift}")?;
    if host::candidates_visible() {
        return Err("切英文後候選窗仍開著".into());
    }
    expect(&word)?;
    send("ok{enter}")?;
    expect(&format!("{word}ok"))?;
    host.clear();
    send("{shift}{caps}a{caps}rup {enter}")?;
    expect(&format!("A{word}"))?;
    println!("Shift 切換、關閉候選窗、混合組字與 Caps Lock 通過。");
    Ok(())
}

#[cfg(windows)]
fn dry(script: &str) {
    use std::time::Duration;

    use ime_protocol::client::{Client, Handshake, pipe_name};
    use ime_protocol::{Effect, Request, Response};
    use ime_tsf::keys::{Modifiers, key_event};

    let mut c = Client::connect(&pipe_name(), Duration::from_secs(2)).expect("連不上引擎");
    assert!(matches!(c.handshake().unwrap(), Handshake::Ready { .. }));
    let ctx = 9_002;
    c.call(&Request::CreateContext { context: ctx }).unwrap();
    let mut english = false;
    let mut modifiers = Modifiers::default();
    let mut chars = script.chars();
    while let Some(ch) = chars.next() {
        let (label, vk) = if ch == '{' {
            let name: String = chars.by_ref().take_while(|&c| c != '}').collect();
            (
                format!("{{{name}}}"),
                host::named(&name).expect("不認得的功能鍵"),
            )
        } else {
            (ch.to_string(), host::vk_of(ch))
        };
        let request = match label.as_str() {
            "{shift}" => {
                english = !english;
                Request::ModeChanged { context: ctx }
            }
            "{caps}" => {
                modifiers.caps_lock = !modifiers.caps_lock;
                continue;
            }
            _ => Request::Key {
                context: ctx,
                event: key_event(
                    vk.0,
                    modifiers,
                    ime_tsf::keys::Mode {
                        english,
                        fullwidth: false,
                        halfwidth_punctuation: false,
                        ctrl_punctuation: false,
                        strict_tones: false,
                        strict_keys: false,
                        fuzzy: 0,
                        mixed_english: false,
                        shortcuts: ime_protocol::Shortcuts::DEFAULT,
                    },
                )
                .expect("不認得的鍵"),
            },
        };
        let r = c.call(&request).unwrap();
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

    // 只結束已安裝的那個引擎。
    let installed = std::path::PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_default())
        .join("Typin")
        .join("ime-engine.exe");
    let killed = engine::stop_running(&installed);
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
