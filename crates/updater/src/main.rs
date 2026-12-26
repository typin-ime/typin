//! 更新程序（ADR 0007）：整個專案只有它會連網，而且只下載。
//!
//! 用法：`ime-updater on|off|check [--dict PATH] [--user-dict PATH] [--updates-dir PATH] [--pipe NAME]
//! [--options-key KEY] [--from URL] [--key PUBLIC_KEY]`。
//!
//! - `on`、`off`：開關自動更新，並建立或移除每天執行一次 `check` 的排程工作。換了 `--options-key`
//!   是在測試，只改選項，不動排程。
//! - `check`：檢查並安裝一次更新，結果寫在 [`ime_update::Status`]，下載的進度（0 到 1）一行一個寫到
//!   stdout。自動更新關著時什麼都不做，一個連線都沒有。
//!
//! 後面的參數和引擎相同；`--from` 與 `--key` 給測試用，換掉下載的網址與認得的公鑰。
#![windows_subsystem = "windows"]

#[cfg(windows)]
mod net;
#[cfg(windows)]
mod run;
#[cfg(windows)]
mod task;

use std::process::ExitCode;

#[cfg(not(windows))]
fn main() -> ExitCode {
    eprintln!("ime-updater: only Windows is supported for now");
    ExitCode::FAILURE
}

#[cfg(windows)]
fn main() -> ExitCode {
    match windows::main() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ime-updater: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
mod windows {
    use std::cell::Cell;
    use std::fs::File;
    use std::io::Write;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use ime_learn::{DataFiles, PackStore, UserFiles};
    use ime_options::Options;
    use ime_update::crypto::PublicKey;
    use ime_update::{Outcome, RELEASE_KEYS, Status};

    use crate::run::{Stopped, Updater};
    use crate::task;

    /// 官方資料最新的一次發布。
    const RELEASES: &str = "https://github.com/typin-ime/typin-data/releases/latest/download";

    type Error = Box<dyn std::error::Error>;

    struct Args {
        command: String,
        options: Options,
        /// 用使用者真正的設定，不是測試。
        real: bool,
        dict: Option<PathBuf>,
        user_dict: Option<PathBuf>,
        updates: Option<PathBuf>,
        pipe: String,
        from: String,
        keys: Vec<PublicKey>,
    }

    impl Args {
        fn parse() -> Result<Self, Error> {
            let mut args = std::env::args().skip(1);
            let mut parsed = Self {
                command: args.next().ok_or("要指定 on、off 或 check")?,
                options: Options::default(),
                real: true,
                dict: None,
                user_dict: None,
                updates: None,
                pipe: ime_protocol::client::pipe_name(),
                from: RELEASES.into(),
                keys: RELEASE_KEYS
                    .iter()
                    .map(|key| key.parse())
                    .collect::<Result<_, _>>()?,
            };
            while let Some(flag) = args.next() {
                let value = args.next().ok_or_else(|| format!("{flag} needs a value"))?;
                match flag.as_str() {
                    "--dict" => parsed.dict = Some(value.into()),
                    "--user-dict" => parsed.user_dict = Some(value.into()),
                    "--updates-dir" => parsed.updates = Some(value.into()),
                    "--pipe" => parsed.pipe = value,
                    "--options-key" => {
                        parsed.real = value.eq_ignore_ascii_case(ime_options::KEY);
                        parsed.options = Options::at(value);
                    }
                    "--from" => parsed.from = value,
                    "--key" => parsed.keys = vec![value.parse()?],
                    _ => return Err(format!("unknown argument {flag}").into()),
                }
            }
            Ok(parsed)
        }
    }

    pub fn main() -> Result<(), Error> {
        let args = Args::parse()?;
        match args.command.as_str() {
            "on" => {
                if args.real {
                    task::create(task::NAME, &std::env::current_exe()?)?;
                }
                Ok(args.options.set_auto_update(true)?)
            }
            "off" => {
                // 先關選項：就算排程移不掉，它執行時也會什麼都不做。
                args.options.set_auto_update(false)?;
                if args.real {
                    task::delete(task::NAME)?;
                }
                Ok(())
            }
            "check" => check(args),
            other => Err(format!("unknown command {other}").into()),
        }
    }

    fn check(args: Args) -> Result<(), Error> {
        let wanted = || args.options.auto_update();
        if !wanted() {
            return Ok(());
        }
        let files = DataFiles::locate(args.dict, args.updates)?;
        let updates = files.updates_dir();
        let updates = updates.ok_or("不知道要放在哪裡，請用 --updates-dir 指定")?;
        let updates = updates.to_owned();
        let user = UserFiles::locate(args.user_dict, args.options.user_folder());
        let user = user.ok_or("找不到 %APPDATA%")?;
        std::fs::create_dir_all(&updates)?;
        let Some(_only) = wait_for_turn(&updates, &wanted)? else {
            return Ok(());
        };

        let shown = Cell::new(0);
        let updater = Updater {
            from: args.from,
            keys: args.keys,
            files,
            updates: updates.clone(),
            packs: PackStore::open(&user.packs_dir),
            wanted: &wanted,
            progress: &|done| {
                let percent = (done * 100.0) as u32;
                if percent > shown.replace(percent) {
                    // 沒有人在看時寫不出去，不影響更新。
                    let _ = writeln!(std::io::stdout(), "{done:.2}");
                }
            },
        };
        let (outcome, problem) = match updater.run() {
            Ok(outcome) => (outcome, None),
            Err(Stopped::TurnedOff) => return Ok(()),
            Err(Stopped::Failed(outcome, why)) => (outcome, Some(why)),
        };
        if outcome == Outcome::Updated {
            // 引擎沒在跑就不必通知，它啟動時會讀到新的；其他失敗也最晚下次啟動生效。
            let _ = ime_protocol::client::reload(&args.pipe);
        }
        let checked = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        Status { checked, outcome }.write(&updates)?;
        match problem {
            Some(why) => Err(why.into()),
            None => Ok(()),
        }
    }

    /// 一次只更新一個：每天的檢查和使用者按的可能同時發生。等到自動更新被關掉就放棄。
    fn wait_for_turn(updates: &Path, wanted: &dyn Fn() -> bool) -> std::io::Result<Option<File>> {
        const ERROR_SHARING_VIOLATION: i32 = 32;
        loop {
            // 不分享的檔案只有一個程序開得起來，程序結束就自動放開。
            let file = File::options()
                .write(true)
                .create(true)
                .truncate(false)
                .share_mode(0)
                .open(updates.join("lock"));
            match file {
                Err(e) if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION) => {
                    if !wanted() {
                        return Ok(None);
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
                file => return file.map(Some),
            }
        }
    }
}
