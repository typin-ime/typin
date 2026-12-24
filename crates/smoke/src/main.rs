//! 宿主冒煙測試（Seam C，ADR 0013）：開真的宿主程式，用 SendInput 打字，以 UI Automation 讀回
//! 文字比對。平常由 `scripts/smoke.ps1` 呼叫（它負責安裝與移除），說明見 `docs/smoke-tests.md`。
//!
//! 用法：
//!
//! - `ime-smoke check [--host 名稱]...`：只檢查宿主現在能不能測，不開視窗也不按鍵。
//! - `ime-smoke run --engine <ime-engine.exe> --out <資料夾> [--host 名稱]...`：跑全部情境。
//!   有情境失敗時結束碼是 1，截圖與引擎紀錄留在 `--out`；全部通過就刪掉那個資料夾。
//!
//! 執行期間會模擬按鍵，別操作電腦；測試視窗一失去前景就停止按鍵。

#[cfg(windows)]
mod driver;
#[cfg(windows)]
mod edit;
#[cfg(windows)]
mod engine;
#[cfg(windows)]
mod host;
#[cfg(windows)]
mod ime;
#[cfg(windows)]
#[path = "../../tsf/examples/support/input.rs"]
mod input;
#[cfg(windows)]
mod notepad;
#[cfg(windows)]
mod scenarios;
#[cfg(windows)]
mod screenshot;
#[cfg(windows)]
#[path = "../../tsf/examples/support/engine.rs"]
mod stop_engine;

#[cfg(not(windows))]
fn main() {
    eprintln!("ime-smoke: only Windows is supported");
    std::process::exit(1);
}

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    use std::process::ExitCode;

    // `edit` 宿主的視窗程序，由我們自己啟動。
    if std::env::args().nth(1).as_deref() == Some(edit::COMMAND) {
        return match edit::serve() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("ime-smoke: {e}");
                ExitCode::FAILURE
            }
        };
    }
    match cli::parse(std::env::args().skip(1)).and_then(cli::execute) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("ime-smoke: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
mod cli {
    use std::path::{Path, PathBuf};

    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
    };

    use crate::driver::Driver;
    use crate::engine::Engine;
    use crate::host::{HOSTS, Host, HostKind};
    use crate::ime::ImeSession;
    use crate::scenarios::SCENARIOS;
    use crate::screenshot;

    pub enum Command {
        Check {
            hosts: Vec<&'static HostKind>,
        },
        Run {
            hosts: Vec<&'static HostKind>,
            engine: PathBuf,
            out: PathBuf,
        },
    }

    pub fn parse(mut args: impl Iterator<Item = String>) -> Result<Command, String> {
        let command = args.next().unwrap_or_default();
        let (mut hosts, mut engine, mut out) = (Vec::new(), None, None);
        while let Some(flag) = args.next() {
            let value = args.next().ok_or_else(|| format!("{flag} 後面要有值"))?;
            match flag.as_str() {
                "--host" => hosts.push(find_host(&value)?),
                "--engine" => engine = Some(PathBuf::from(value)),
                "--out" => out = Some(PathBuf::from(value)),
                _ => return Err(format!("不認得的參數 {flag}")),
            }
        }
        if hosts.is_empty() {
            hosts = HOSTS.iter().collect();
        }
        match command.as_str() {
            "check" => Ok(Command::Check { hosts }),
            "run" => Ok(Command::Run {
                hosts,
                engine: engine.ok_or("要用 --engine 指定 ime-engine.exe")?,
                out: out.ok_or("要用 --out 指定輸出資料夾")?,
            }),
            _ => Err("用法：ime-smoke check|run，見 docs/smoke-tests.md".into()),
        }
    }

    fn find_host(name: &str) -> Result<&'static HostKind, String> {
        HOSTS.iter().find(|h| h.name == name).ok_or_else(|| {
            let known: Vec<_> = HOSTS.iter().map(|h| h.name).collect();
            format!("沒有叫 {name} 的宿主；有：{}", known.join("、"))
        })
    }

    /// 回傳是否全部通過。
    pub fn execute(command: Command) -> Result<bool, String> {
        match command {
            Command::Check { hosts } => {
                for host in hosts {
                    (host.check)()?;
                }
                Ok(true)
            }
            Command::Run { hosts, engine, out } => run(&hosts, &engine, &out),
        }
    }

    fn run(hosts: &[&HostKind], engine: &Path, out: &Path) -> Result<bool, String> {
        // SAFETY: 沒有前置條件；在建立任何視窗之前呼叫。座標要是實際像素，截圖才對得準。
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
        let failures: usize = hosts.iter().map(|h| run_host(h, engine, out)).sum();

        if failures == 0 {
            // 引擎紀錄裡有打的字，沒有要查的問題就不留。
            let _ = std::fs::remove_dir_all(out);
            println!("全部通過。");
        } else {
            println!("{failures} 項失敗；截圖與引擎紀錄在 {}", out.display());
        }
        Ok(failures == 0)
    }

    /// 記下一個宿主的失敗：印出原因、當場截圖。
    struct Report<'a> {
        host: &'static str,
        out: &'a Path,
        failures: usize,
    }

    impl Report<'_> {
        /// 記錄並回傳是否成功。`window` 是要截圖的視窗，沒有就截整個螢幕。
        fn check(&mut self, step: &str, result: Result<(), String>, window: Option<HWND>) -> bool {
            let Err(error) = result else { return true };
            self.failures += 1;
            println!("  ✗ {step}：{error}");
            let path = self.out.join(format!("{}-{step}.png", self.host));
            if let Err(e) = screenshot::save(window, &path) {
                println!("    截圖失敗：{e}");
            }
            false
        }
    }

    /// 在一個宿主裡跑全部情境，回傳失敗數。
    fn run_host(kind: &HostKind, engine: &Path, out: &Path) -> usize {
        println!("{}", kind.name);
        let mut report = Report {
            host: kind.name,
            out,
            failures: 0,
        };
        let opened = (kind.check)()
            .and_then(|()| Engine::start(engine, out, kind.name))
            .and_then(|engine| Ok((engine, (kind.open)()?)));
        let (mut engine, host) = match opened {
            Ok(opened) => opened,
            Err(e) => {
                report.check("開啟", Err(e), None);
                return report.failures;
            }
        };
        run_scenarios(host.as_ref(), &mut engine, &mut report);
        report.check("關閉", host.close(), None);
        report.failures
    }

    /// 返回時已還原使用者原本的輸入法。
    fn run_scenarios(host: &dyn Host, engine: &mut Engine, report: &mut Report) {
        let window = Some(host.window());
        let driver = Driver::new(host);
        if !report.check("取得焦點", driver.focus(), window) {
            return;
        }
        let _ime = match ImeSession::start() {
            Ok(ime) => ime,
            Err(e) => {
                report.check("啟用輸入法", Err(e), window);
                return;
            }
        };
        if !report.check("準備", driver.prepare(), window) {
            return;
        }
        for s in SCENARIOS {
            if report.check(s.name, (s.run)(&driver), window) {
                println!("  ✓ {}", s.name);
            }
            let after = driver.reset().and_then(|()| engine.check());
            if !report.check(&format!("{}之後", s.name), after, window) {
                return;
            }
        }
    }
}
