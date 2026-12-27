//! 移除的視窗（docs/design/mockups/2026-12-installer.html 的 `remove-1a` 起）。
//!
//! Windows「已安裝的應用程式」的「解除安裝」會打開它：先問要不要留著使用者的詞和設定，再由
//! Windows Installer 移除程式檔。用法：`ime-uninstaller [--rehearse remove|fail --user-dict PATH --options-key KEY]`。
//! `--rehearse` 走過每一步而不移除程式檔，但選擇刪除時，指定的使用者詞庫旁邊與登錄機碼真的會刪掉。
//!
//! 沒有系統管理員權限：需要時由 Windows 自己詢問，所以刪的一定是打開這個視窗的人自己的檔案。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;

use ime_learn::UserFiles;
use ime_options::Options;
use ime_setup::user::User;
use serde::Serialize;
use tauri::{Manager, RunEvent, State, WebviewUrl, WebviewWindow, WindowEvent};

use crate::msi::{self, Installed};
use crate::package::{Program, Rehearsal, Stopped};
use crate::window::{self, Outcome, Progress, send};

struct App {
    program: Box<dyn Program>,
    mine: Mine,
    /// 正在移除；這時不能關視窗。
    removing: AtomicBool,
}

/// 屬於使用者的東西。
struct Mine {
    files: UserFiles,
    options: Options,
    /// 下載的資料與設定視窗的暫存檔；演練時沒有，免得刪到真的。
    downloads: Option<User>,
}

impl Mine {
    /// 刪掉全部，回傳刪不掉的說明。
    fn remove(&self) -> Vec<String> {
        let mut problems: Vec<String> = self
            .files
            .remove()
            .into_iter()
            .map(|(path, e)| format!("{}（{e}）", path.display()))
            .collect();
        if let Err(e) = self.options.remove() {
            problems.push(format!("設定（{e}）"));
        }
        // 移除程式檔時已經刪過；設定視窗剛被關掉時可能刪不乾淨，再試一次。
        if let Some(Err(e)) = self.downloads.as_ref().map(User::remove_program_files) {
            problems.push(format!("下載的資料（{e}）"));
        }
        problems
    }
}

impl App {
    fn from_args(args: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut args = args.peekable();
        let rehearsing = args.peek().is_some();
        let (mut fails, mut user_dict, mut key) = (None, None, None);
        while let Some(flag) = args.next() {
            let value = args.next().ok_or_else(|| format!("{flag} 需要一個值"))?;
            match (flag.as_str(), value.as_str()) {
                ("--user-dict", _) => user_dict = Some(PathBuf::from(value)),
                ("--options-key", _) => key = Some(value),
                ("--rehearse", "remove") => fails = Some(false),
                ("--rehearse", "fail") => fails = Some(true),
                _ => return Err(format!("不認得的參數 {flag} {value}")),
            }
        }
        let (program, files, options, downloads): (Box<dyn Program>, _, _, _) = if rehearsing {
            let (Some(fails), Some(user_dict), Some(key)) = (fails, user_dict, key) else {
                return Err("--rehearse、--user-dict 與 --options-key 要一起給".into());
            };
            let program = Rehearsal {
                installed: true,
                fails,
                pace: Duration::from_millis(150),
            };
            let files = UserFiles::locate(Some(user_dict), None);
            (Box::new(program), files, Options::at(key), None)
        } else {
            let options = Options::default();
            let files = UserFiles::locate(None, options.user_folder());
            (Box::new(Installed), files, options, User::current())
        };
        Ok(Self {
            program,
            mine: Mine {
                files: files.ok_or("找不到 %APPDATA%")?,
                options,
                downloads,
            },
            removing: AtomicBool::new(false),
        })
    }
}

/// 第一個畫面要知道的事。
#[derive(Serialize)]
struct Start {
    /// 使用者自己加的和常選的詞共有幾個。
    words: usize,
}

#[tauri::command(async)]
fn start(app: State<App>) -> Start {
    Start {
        words: app.mine.files.words(),
    }
}

/// `erase` 是連使用者的詞和設定一起刪掉。
#[tauri::command(async)]
fn remove(window: WebviewWindow, app: State<App>, erase: bool) -> Outcome {
    // 畫面不會按兩次；真的發生時第二次不能動到第一次。
    if app.removing.swap(true, Relaxed) {
        return Outcome::Failed("已經在移除了。".into());
    }
    msi::ask_in_front_of(&window);
    let outcome = run(&*app.program, &app.mine, erase, &|p| {
        send(&window, "removing", &p);
    });
    app.removing.store(false, Relaxed);
    outcome
}

/// 程式檔移除成功了才刪使用者的東西：沒有按「是」或失敗時，什麼都不會少。
fn run(program: &dyn Program, mine: &Mine, erase: bool, progress: &dyn Fn(Progress)) -> Outcome {
    let report = |value, item| progress(Progress { value, item });
    let program_share = if erase { 0.95 } else { 1.0 };
    report(0.0, Some("輸入法"));
    match program.remove(&|value| report(value * program_share, None)) {
        Ok(()) => {}
        Err(Stopped::Cancelled) => return Outcome::Cancelled,
        Err(Stopped::Failed(reason)) => return Outcome::Failed(reason),
    }
    if erase {
        report(program_share, Some("你的詞和設定"));
        let problems = mine.remove();
        if !problems.is_empty() {
            return Outcome::DoneExcept(problems.join("、"));
        }
    }
    report(1.0, None);
    Outcome::Done
}

pub fn main() {
    let app = match App::from_args(std::env::args().skip(1)) {
        Ok(app) => app,
        Err(e) => {
            eprintln!("ime-uninstaller: {e}");
            std::process::exit(2);
        }
    };
    // 從安裝資料夾啟動時，目前的資料夾就是它，會刪不掉。
    let temp = std::env::temp_dir();
    let _ = std::env::set_current_dir(&temp);
    if tauri::webview_version().is_err() {
        // 畫不出視窗就不能問，所以留著使用者的詞。
        let done = msi::remove_without_window();
        std::process::exit(if done { 0 } else { 1 });
    }
    let webview = temp.join(format!("typin-remove-{}", std::process::id()));
    window::keep_webview_in(&webview);

    let mut context = window::context();
    let config = context.config_mut();
    // 和安裝視窗不同，兩個才不會被當成同一個程式。
    config.identifier = "io.github.typin-ime.uninstaller".into();
    config.app.windows[0].title = "移除 Typin".into();
    config.app.windows[0].url = WebviewUrl::App("remove.html".into());

    window::builder()
        .manage(app)
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event
                && window.state::<App>().removing.load(Relaxed)
            {
                api.prevent_close();
            }
        })
        .invoke_handler(tauri::generate_handler![
            start,
            remove,
            window::minimize,
            window::close,
            window::fit
        ])
        .build(context)
        .expect("failed to start the uninstaller window")
        .run(move |_, event| {
            if let RunEvent::Exit = event {
                window::remove_folder(&webview);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Env {
        dir: PathBuf,
        mine: Mine,
    }

    impl Env {
        fn new(tag: &str) -> Self {
            let id = format!("typin-remove-run-{tag}-{}", std::process::id());
            let dir = std::env::temp_dir().join(&id);
            std::fs::create_dir_all(dir.join("packs")).unwrap();
            for name in ["user_dict.txt", "quick_phrases.txt", "packs/slang.txt"] {
                std::fs::write(dir.join(name), "母湯 ㄇㄨˇ ㄊㄤ\n").unwrap();
            }
            let options = Options::at(format!(r"Software\Typin-test-{id}"));
            options.set_fuzzy_sounds(true).unwrap();
            let files = UserFiles::locate(Some(dir.join("user_dict.txt")), None).unwrap();
            let mine = Mine {
                files,
                options,
                downloads: None,
            };
            Self { dir, mine }
        }

        fn run(&self, fails: bool, erase: bool) -> (Outcome, Vec<(f64, Option<String>)>) {
            let program = Rehearsal {
                installed: true,
                fails,
                pace: Duration::ZERO,
            };
            let seen = RefCell::new(Vec::new());
            let outcome = run(&program, &self.mine, erase, &|p| {
                seen.borrow_mut().push((p.value, p.item.map(str::to_owned)));
            });
            (outcome, seen.into_inner())
        }

        fn untouched(&self) -> bool {
            self.dir.join("user_dict.txt").exists()
                && self.dir.join("quick_phrases.txt").exists()
                && self.dir.join("packs/slang.txt").exists()
                && self.mine.options.fuzzy_sounds()
        }
    }

    impl Drop for Env {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
            let _ = self.mine.options.remove();
        }
    }

    #[test]
    fn keeping_touches_nothing_of_the_user() {
        let env = Env::new("keep");
        let (outcome, seen) = env.run(false, false);
        assert_eq!(outcome, Outcome::Done);
        assert!(env.untouched());
        assert!(seen.is_sorted_by(|a, b| a.0 <= b.0), "{seen:?}");
        assert_eq!(seen.last().unwrap().0, 1.0);
    }

    #[test]
    fn erasing_removes_everything_of_the_user() {
        let env = Env::new("erase");
        let (outcome, seen) = env.run(false, true);
        assert_eq!(outcome, Outcome::Done);
        assert!(!env.dir.exists());
        assert!(!env.mine.options.fuzzy_sounds());
        assert!(seen.is_sorted_by(|a, b| a.0 <= b.0), "{seen:?}");
        let items: Vec<_> = seen.iter().filter_map(|(_, i)| i.as_deref()).collect();
        assert_eq!(items, ["輸入法", "你的詞和設定"]);
    }

    #[test]
    fn a_failure_never_erases() {
        let env = Env::new("fail");
        let (outcome, _) = env.run(true, true);
        assert!(matches!(outcome, Outcome::Failed(_)), "{outcome:?}");
        assert!(env.untouched());
    }

    #[test]
    fn what_cannot_be_erased_is_reported() {
        let env = Env::new("except");
        // 放主題詞庫的位置是一個檔案，不是資料夾。
        std::fs::remove_dir_all(env.dir.join("packs")).unwrap();
        std::fs::write(env.dir.join("packs"), "").unwrap();
        let (outcome, _) = env.run(false, true);
        let Outcome::DoneExcept(message) = outcome else {
            panic!("{outcome:?}");
        };
        assert!(message.contains("packs"), "{message}");
        assert!(!env.dir.join("user_dict.txt").exists(), "其他的照樣刪");
    }

    /// 真的移除並刪掉這個帳號的詞與設定，所以平常略過；由 `scripts/test-installer.ps1` 在 CI 執行。
    #[test]
    #[ignore = "removes the program and everything of the user"]
    fn the_window_erases() {
        assert!(std::env::var_os("CI").is_some(), "只能在 CI 執行");
        let app = App::from_args(std::iter::empty()).ok().unwrap();
        assert_eq!(run(&*app.program, &app.mine, true, &|_| ()), Outcome::Done);
    }

    #[test]
    fn a_rehearsal_needs_its_own_files() {
        let parse = |args: &str| App::from_args(args.split_whitespace().map(str::to_owned));
        assert!(parse("--rehearse remove").is_err());
        assert!(parse("--rehearse remove --user-dict a.txt").is_err());
        assert!(parse("--user-dict a.txt --options-key x").is_err());
        assert!(parse("--quiet yes").is_err());
        let app = parse(r"--rehearse fail --user-dict a/b.txt --options-key Software\Typin-x");
        let app = app.ok().unwrap();
        assert!(app.mine.downloads.is_none());
        assert_eq!(app.mine.files.packs_dir, PathBuf::from("a/packs"));
    }
}
