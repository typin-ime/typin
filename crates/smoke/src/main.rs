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
mod app;
#[cfg(windows)]
mod browser;
#[cfg(windows)]
mod console;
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
mod office;
#[cfg(windows)]
mod scenarios;
#[cfg(windows)]
mod screenshot;
#[cfg(windows)]
mod shell;
#[cfg(windows)]
#[path = "../../tsf/examples/support/engine.rs"]
mod stop_engine;
#[cfg(windows)]
mod vscode;

#[cfg(not(windows))]
fn main() {
    eprintln!("ime-smoke: only Windows is supported");
    std::process::exit(1);
}

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    use std::process::ExitCode;

    // `edit` 與 `terminal` 宿主裡的程序，由我們自己啟動。
    let mut args = std::env::args().skip(1);
    let served = match args.next().as_deref() {
        Some(edit::COMMAND) => Some(edit::serve()),
        Some(console::COMMAND) => Some(console::serve(&args.next().unwrap_or_default())),
        _ => None,
    };
    if let Some(result) = served {
        return match result {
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

    use crate::app::is_elevated;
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
        /// 以系統管理員身分執行的那一半，由 `run` 自己啟動：引擎已經開好，只跑情境。
        Elevated {
            hosts: Vec<&'static HostKind>,
            out: PathBuf,
        },
    }

    /// 重新以系統管理員身分啟動自己時用的子命令。
    const ELEVATED: &str = "elevated";
    /// 提權的那一半全部通過時，報告的最後一行。只看結束碼的話，拿不到時會誤當成功。
    const PASSED: &str = "passed";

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
            ELEVATED => Ok(Command::Elevated {
                hosts,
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
            Command::Elevated { hosts, out } => {
                prepare_process();
                if !is_elevated()? {
                    return Err("沒有取得系統管理員權限".into());
                }
                let mut passed = true;
                for kind in hosts {
                    let mut report = Report::new(kind, &out);
                    open_and_run(kind, None, &mut report);
                    passed &= report.failures == 0;
                    if report.failures == 0 {
                        report.lines.push(PASSED.into());
                    }
                    // 最後才寫：檔案不在就表示中途當掉了。
                    std::fs::write(elevated_report(&out, kind), report.lines.join("\n"))
                        .map_err(|e| e.to_string())?;
                }
                Ok(passed)
            }
        }
    }

    fn elevated_report(out: &Path, kind: &HostKind) -> PathBuf {
        out.join(format!("{}-report.txt", kind.name))
    }

    fn prepare_process() {
        // SAFETY: 沒有前置條件；在建立任何視窗之前呼叫。座標要是實際像素，截圖才對得準。
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
    }

    fn run(hosts: &[&HostKind], engine: &Path, out: &Path) -> Result<bool, String> {
        prepare_process();
        // 提權的程序工作目錄不同，路徑要是絕對的。
        let out = &std::path::absolute(out).map_err(|e| e.to_string())?;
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
        /// 印過的每一行；提權的程序靠它把結果交回來。
        lines: Vec<String>,
    }

    impl<'a> Report<'a> {
        fn new(kind: &HostKind, out: &'a Path) -> Self {
            Self {
                host: kind.name,
                out,
                failures: 0,
                lines: Vec::new(),
            }
        }

        fn say(&mut self, line: String) {
            println!("{line}");
            self.lines.push(line);
        }

        /// 記錄並回傳是否成功。`window` 是要截圖的視窗，沒有就截整個螢幕。
        fn check(&mut self, step: &str, result: Result<(), String>, window: Option<HWND>) -> bool {
            let Err(error) = result else { return true };
            self.failures += 1;
            self.say(format!("  ✗ {step}：{error}"));
            let path = self.out.join(format!("{}-{step}.png", self.host));
            if let Err(e) = screenshot::save(window, &path) {
                self.say(format!("    截圖失敗：{e}"));
            }
            false
        }
    }

    /// 在一個宿主裡跑全部情境，回傳失敗數。
    fn run_host(kind: &HostKind, engine: &Path, out: &Path) -> usize {
        println!("{}", kind.name);
        let mut report = Report::new(kind, out);
        let started = (kind.check)().and_then(|()| Engine::start(engine, out, kind.name));
        let mut engine = match started {
            Ok(engine) => engine,
            Err(e) => {
                report.check("開啟", Err(e), None);
                return report.failures;
            }
        };
        if kind.elevated {
            // 引擎留在一般權限，只有宿主與按鍵提權：這才是平常的樣子，也才測得到跨權限連線。
            report.check("以系統管理員身分執行", run_elevated(kind, out), None);
            report.check("引擎", engine.check(), None);
        } else {
            open_and_run(kind, Some(&mut engine), &mut report);
        }
        report.failures
    }

    /// 開宿主、跑全部情境、關掉。
    fn open_and_run(kind: &HostKind, engine: Option<&mut Engine>, report: &mut Report) {
        match (kind.open)() {
            Ok(host) => {
                run_scenarios(host.as_ref(), engine, report);
                report.check("關閉", host.close(), None);
            }
            Err(e) => {
                report.check("開啟", Err(e), None);
            }
        }
    }

    /// 跳 UAC，以系統管理員身分重新啟動自己來跑 `kind`。一般權限的程式不能對提權的視窗送按鍵。
    fn run_elevated(kind: &HostKind, out: &Path) -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        println!("  （要按 UAC 的「是」）");
        std::process::Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                "$ErrorActionPreference = 'Stop'; \
                 $p = Start-Process $env:SMOKE_EXE -Verb RunAs -WindowStyle Hidden -Wait -PassThru \
                 -ArgumentList $env:SMOKE_ARGS; exit $p.ExitCode",
            ])
            .env("SMOKE_EXE", exe)
            .env(
                "SMOKE_ARGS",
                format!(
                    "{ELEVATED} --host {} --out \"{}\"",
                    kind.name,
                    out.display()
                ),
            )
            .stderr(std::process::Stdio::null())
            .status()
            .map_err(|e| e.to_string())?;
        let lines = std::fs::read_to_string(elevated_report(out, kind))
            .map_err(|_| "沒有結果：UAC 沒有按「是」，或程式中途當掉".to_string())?;
        if let Some(lines) = lines.strip_suffix(PASSED) {
            println!("{}", lines.trim_end());
            return Ok(());
        }
        println!("{lines}");
        Err("上面的情境有失敗".into())
    }

    /// 返回時已還原使用者原本的輸入法。
    fn run_scenarios(host: &dyn Host, mut engine: Option<&mut Engine>, report: &mut Report) {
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
            if !(s.applies)(host.traits()) {
                report.say(format!("  - {}（這個宿主不適用）", s.name));
                continue;
            }
            if report.check(s.name, (s.run)(&driver), window) {
                report.say(format!("  ✓ {}", s.name));
            }
            let after = driver
                .reset()
                .and_then(|()| engine.as_mut().map_or(Ok(()), |e| e.check()));
            if !report.check(&format!("{}之後", s.name), after, window) {
                return;
            }
        }
    }
}
