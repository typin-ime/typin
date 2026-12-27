//! 安裝與首次使用的視窗（docs/design/mockups/2026-12-installer.html）。
//!
//! 用法：`ime-installer [--packs DIR] [--user-dict PATH] [--options-key KEY] [--rehearse install|update|fail]`。
//! 程式檔與官方主題詞庫都包在執行檔裡，由 `scripts/build-installer.ps1` 放進去。`--packs` 改用別的主題詞庫，
//! 一包一個資料夾。`--rehearse` 走過每一步而不裝程式檔，但選好的功能與主題詞庫會真的存下來；
//! 試的時候另外給 `--user-dict` 與 `--options-key`。
//!
//! 這個程式不連網，也不需要系統管理員權限：選擇寫在使用者自己的登錄與資料夾。

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;

use crate::choices::{Choices, FeatureChoice, Pack};
use crate::msi::{self, Msi};
use crate::package::{Missing, Package, Rehearsal, Stopped};
use crate::payload::Payload;
use crate::window::{self, Outcome, Progress, send};
use ime_learn::{PackStore, UserFiles};
use ime_options::Options;
use serde::Serialize;
use tauri::{Manager, RunEvent, State, WebviewWindow, WindowEvent};

struct App {
    package: Box<dyn Package>,
    choices: Choices,
    payload: Option<Payload>,
    /// 演練：不會真的重新啟動電腦。
    rehearsing: bool,
    /// 正在安裝；這時關視窗要先問。
    installing: AtomicBool,
    /// 使用者按了停止。
    stop: AtomicBool,
}

impl App {
    fn from_args() -> Result<Self, String> {
        let payload = Payload::embedded();
        let mut official = payload.as_ref().map(Payload::packs).unwrap_or_default();
        let mut user_dict = None;
        let mut options = Options::default();
        let mut package: Box<dyn Package> = match &payload {
            Some(payload) => Box::new(Msi {
                path: payload.msi(),
            }),
            None => Box::new(Missing),
        };
        let mut rehearsing = false;
        let mut args = std::env::args().skip(1);
        while let Some(flag) = args.next() {
            let value = args.next().ok_or_else(|| format!("{flag} 需要一個值"))?;
            match flag.as_str() {
                "--packs" => official = value.into(),
                "--user-dict" => user_dict = Some(value.into()),
                "--options-key" => options = Options::at(value),
                "--rehearse" if ["install", "update", "fail"].contains(&value.as_str()) => {
                    rehearsing = true;
                    package = Box::new(Rehearsal {
                        installed: value == "update",
                        fails: value == "fail",
                        pace: Duration::from_millis(250),
                    });
                }
                _ => return Err(format!("不認得的參數 {flag} {value}")),
            }
        }
        let files = UserFiles::locate(user_dict, options.user_folder())
            .ok_or("找不到 %APPDATA%，請用 --user-dict 指定使用者詞庫")?;
        Ok(Self {
            package,
            choices: Choices {
                options,
                store: PackStore::open(files.packs_dir),
                official,
            },
            payload,
            rehearsing,
            installing: AtomicBool::new(false),
            stop: AtomicBool::new(false),
        })
    }
}

/// 第一個畫面要知道的事。
#[derive(Serialize)]
struct Start {
    /// 已經裝過，這次是更新：不問功能與主題詞庫。
    update: bool,
    features: Vec<FeatureChoice>,
    packs: Vec<Pack>,
}

#[tauri::command(async)]
fn start(app: State<App>) -> Start {
    // 解不開時主題詞庫是空的，安裝也會說失敗，所以這裡不用另外處理。
    if let Some(payload) = &app.payload {
        let _ = payload.unpack();
    }
    Start {
        update: app.package.installed(),
        features: app.choices.features(),
        packs: app.choices.packs(),
    }
}

/// 更新時 `features` 與 `packs` 不用，維持原本的選擇。
#[tauri::command(async)]
fn install(
    window: WebviewWindow,
    app: State<App>,
    features: Vec<FeatureChoice>,
    packs: Vec<String>,
) -> Outcome {
    // 畫面不會按兩次；真的發生時第二次不能動到第一次。
    if app.installing.swap(true, Relaxed) {
        return Outcome::Failed("已經在安裝了。".into());
    }
    app.stop.store(false, Relaxed);
    msi::ask_in_front_of(&window);
    let outcome = run(
        &*app.package,
        &app.choices,
        &features,
        &packs,
        &app.stop,
        &|p| {
            send(&window, "installing", &p);
        },
    );
    app.installing.store(false, Relaxed);
    outcome
}

/// 程式檔占的進度；剩下的是主題詞庫與設定。
const PROGRAM_SHARE: f64 = 0.85;

/// 先裝程式檔，成功了才動使用者的檔案，所以取消或失敗時什麼都沒留下。
fn run(
    package: &dyn Package,
    choices: &Choices,
    features: &[FeatureChoice],
    chosen: &[String],
    stop: &AtomicBool,
    progress: &dyn Fn(Progress),
) -> Outcome {
    let update = package.installed();
    progress(Progress {
        value: 0.0,
        item: Some("輸入法"),
    });
    let installed = package.install(
        &|value| {
            progress(Progress {
                value: value * PROGRAM_SHARE,
                item: None,
            });
        },
        stop,
    );
    match installed {
        Ok(()) => {}
        Err(Stopped::Cancelled) => return Outcome::Cancelled,
        Err(Stopped::Failed(reason)) => return Outcome::Failed(reason),
    }

    // 更新時主題詞庫已經跟著程式檔換好，選擇也都留著。
    if update {
        return Outcome::Done;
    }
    let mut problems = Vec::new();
    let packs = choices.packs();
    let steps = packs.len() as f64 + 1.0;
    let value = |step: usize| PROGRAM_SHARE + (1.0 - PROGRAM_SHARE) * step as f64 / steps;
    for (i, pack) in packs.iter().enumerate() {
        let on = chosen.contains(&pack.name);
        progress(Progress {
            value: value(i),
            // 沒選的也會放進去，但不說，免得以為選錯了。
            item: on.then_some(pack.name.as_str()),
        });
        if let Err(e) = choices.install_pack(pack, on) {
            problems.push(format!("{}：{e}", pack.name));
        }
    }
    progress(Progress {
        value: value(packs.len()),
        item: Some("你的設定"),
    });
    if let Err(e) = choices.save_features(features) {
        problems.push(format!("功能：{e}"));
    }
    progress(Progress {
        value: 1.0,
        item: None,
    });
    match &problems[..] {
        [] => Outcome::Done,
        problems => Outcome::DoneExcept(problems.join("；")),
    }
}

/// 停止安裝；`install` 復原之後才回傳。
#[tauri::command]
fn stop(app: State<App>) {
    app.stop.store(true, Relaxed);
}

/// 重新啟動電腦，然後關掉視窗。
#[tauri::command(async)]
fn restart(window: WebviewWindow, app: State<App>) -> Result<(), String> {
    if !app.rehearsing {
        window::restart_computer().map_err(|e| e.to_string())?;
    }
    let _ = window.close();
    Ok(())
}

pub fn main() {
    let app = match App::from_args() {
        Ok(app) => app,
        Err(e) => {
            eprintln!("ime-installer: {e}");
            std::process::exit(2);
        }
    };
    if let Some(payload) = &app.payload {
        if tauri::webview_version().is_err() {
            let done = msi::install_without_window(payload);
            std::process::exit(if done { 0 } else { 1 });
        }
        window::keep_webview_in(&payload.webview());
    }
    window::builder()
        .manage(app)
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event
                && window.state::<App>().installing.load(Relaxed)
            {
                api.prevent_close();
                if let Some(page) = window.get_webview_window("main") {
                    send(&page, "closing", &());
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            start,
            install,
            stop,
            restart,
            window::minimize,
            window::close,
            window::fit
        ])
        .build(window::context())
        .expect("failed to start the installer window")
        .run(|app, event| {
            if let RunEvent::Exit = event
                && let Some(payload) = &app.state::<App>().payload
            {
                payload.remove();
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::path::PathBuf;

    use crate::choices::Feature;

    struct Env {
        dir: PathBuf,
        key: String,
        choices: Choices,
    }

    impl Env {
        fn new(tag: &str) -> Self {
            let id = format!("typin-install-run-{tag}-{}", std::process::id());
            let dir = std::env::temp_dir().join(&id);
            let pack = dir.join("official/slang");
            std::fs::create_dir_all(&pack).unwrap();
            let text = "# 名稱：流行語\n# 群組：流行語\n# 代表詞：母湯\n母湯 ㄇㄨˇ ㄊㄤ\n";
            std::fs::write(pack.join("slang.txt"), text).unwrap();
            let key = format!(r"Software\Typin-test-{id}");
            let choices = Choices {
                options: Options::at(&key),
                store: PackStore::open(dir.join("packs")),
                official: dir.join("official"),
            };
            Self { dir, key, choices }
        }

        fn run(&self, package: &dyn Package, stop: bool) -> (Outcome, Vec<(f64, Option<String>)>) {
            let seen = RefCell::new(Vec::new());
            let feature = FeatureChoice {
                id: Feature::FuzzySounds,
                on: true,
            };
            let outcome = run(
                package,
                &self.choices,
                &[feature],
                &["流行語".into()],
                &AtomicBool::new(stop),
                &|p| seen.borrow_mut().push((p.value, p.item.map(str::to_owned))),
            );
            (outcome, seen.into_inner())
        }

        fn untouched(&self) -> bool {
            self.choices.store.list().is_empty() && !self.choices.options.fuzzy_sounds()
        }
    }

    impl Drop for Env {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
            let _ = windows_registry::CURRENT_USER.remove_tree(&self.key);
        }
    }

    fn rehearsal(installed: bool, fails: bool) -> Rehearsal {
        Rehearsal {
            installed,
            fails,
            pace: Duration::ZERO,
        }
    }

    #[test]
    fn choices_are_saved_after_the_program_is_installed() {
        let env = Env::new("done");
        let (outcome, seen) = env.run(&rehearsal(false, false), false);
        assert_eq!(outcome, Outcome::Done);
        assert!(env.choices.options.fuzzy_sounds());
        assert!(env.choices.store.list()[0].enabled);
        assert!(seen.is_sorted_by(|a, b| a.0 <= b.0), "{seen:?}");
        assert_eq!(seen.last().unwrap().0, 1.0);
        let items: Vec<&str> = seen
            .iter()
            .filter_map(|(_, item)| item.as_deref())
            .collect();
        assert_eq!(items, ["輸入法", "流行語", "你的設定"]);
    }

    #[test]
    fn nothing_is_left_after_a_cancel_or_a_failure() {
        let env = Env::new("stopped");
        assert_eq!(
            env.run(&rehearsal(false, false), true).0,
            Outcome::Cancelled
        );
        let failed =
            |package: &dyn Package| matches!(env.run(package, false).0, Outcome::Failed(_));
        assert!(failed(&rehearsal(false, true)));
        assert!(failed(&Missing));
        assert!(env.untouched());
    }

    #[test]
    fn an_update_ignores_the_choices() {
        let env = Env::new("update");
        assert_eq!(env.run(&rehearsal(true, false), false).0, Outcome::Done);
        assert!(!env.choices.options.fuzzy_sounds());
        assert!(env.untouched());
    }

    #[test]
    fn a_choice_that_cannot_be_saved_is_reported() {
        let env = Env::new("except");
        // 放主題詞庫的位置被一個檔案占住。
        std::fs::write(env.dir.join("packs"), "").unwrap();
        let (outcome, _) = env.run(&rehearsal(false, false), false);
        assert!(matches!(outcome, Outcome::DoneExcept(_)), "{outcome:?}");
        assert!(env.choices.options.fuzzy_sounds(), "其他的照樣存");
    }
}
