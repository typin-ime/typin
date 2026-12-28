//! 執行真的更新程序，對著這台電腦上的假伺服器：看它連了什麼、送了什麼、裝了什麼。
#![cfg(windows)]

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ime_learn::{DataFiles, PackStore};
use ime_options::Options;
use ime_update::crypto::PrivateKey;
use ime_update::{Entry, MANIFEST, Manifest, Outcome, PackFile, Status};

type Files = BTreeMap<String, Vec<u8>>;

/// 收到請求時要做的事，參數是檔名。
type OnRequest = Box<dyn Fn(&str) + Send>;

struct Server {
    port: u16,
    files: Arc<Mutex<Files>>,
    /// 每個請求收到的全部內容。
    requests: Arc<Mutex<Vec<String>>>,
    on_request: Arc<Mutex<Option<OnRequest>>>,
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = Self {
            port: listener.local_addr().unwrap().port(),
            files: Arc::default(),
            requests: Arc::default(),
            on_request: Arc::default(),
        };
        let (files, requests) = (Arc::clone(&server.files), Arc::clone(&server.requests));
        let on_request = Arc::clone(&server.on_request);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let request = read_all(&mut stream);
                let path = request.split(' ').nth(1).unwrap_or_default();
                let name = path.trim_start_matches("/latest/").to_owned();
                requests.lock().unwrap().push(request);
                if let Some(act) = &*on_request.lock().unwrap() {
                    act(&name);
                }
                let body = files.lock().unwrap().get(&name).cloned();
                let (status, body) = match body {
                    Some(body) => ("200 OK", body),
                    None => ("404 Not Found", Vec::new()),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nSet-Cookie: who=you\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        server
    }

    /// 上次問過之後，要過哪些檔案。
    fn take_requested(&self) -> Vec<String> {
        let requests = std::mem::take(&mut *self.requests.lock().unwrap());
        let name = |r: &String| r.split(' ').nth(1).unwrap().replace("/latest/", "");
        requests.iter().map(name).collect()
    }
}

/// 讀到標頭結束之後再多等一下，請求後面夾帶任何內容都會看到。
fn read_all(stream: &mut TcpStream) -> String {
    let (mut received, mut chunk) = (Vec::new(), [0; 4096]);
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    while let Ok(n @ 1..) = stream.read(&mut chunk) {
        received.extend_from_slice(&chunk[..n]);
        if received.windows(4).any(|w| w == b"\r\n\r\n") {
            stream
                .set_read_timeout(Some(Duration::from_millis(20)))
                .unwrap();
        }
    }
    String::from_utf8_lossy(&received).into_owned()
}

struct Env {
    dir: PathBuf,
    options_key: String,
    options: Options,
    key: PrivateKey,
    server: Server,
}

impl Env {
    /// 已經打開自動更新，程式附的詞庫內容是 `installed`。
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let id = format!(
            "typin-updater-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let dir = std::env::temp_dir().join(&id);
        std::fs::create_dir_all(dir.join("program")).unwrap();
        std::fs::write(dir.join("program/base.dict"), "installed").unwrap();
        let options_key = format!(r"Software\Typin-test-{id}");
        let env = Self {
            dir,
            options: Options::at(&options_key),
            options_key,
            key: PrivateKey::generate().unwrap(),
            server: Server::start(),
        };
        env.options.set_auto_update(true).unwrap();
        env
    }

    /// 發布一次：清單與它列出的檔案都放上伺服器。
    fn publish(&self, serial: u64, files: &[(&str, &str)], packs: &[(&str, &str, &str)]) {
        let pack = |&(group, name, text): &(&str, &str, &str)| PackFile {
            group: group.into(),
            file: Entry::new(name, text.as_bytes()),
        };
        let manifest = Manifest {
            serial,
            files: (files.iter())
                .map(|(name, text)| Entry::new(name, text.as_bytes()))
                .collect(),
            packs: packs.iter().map(pack).collect(),
        };
        let mut served = Files::new();
        served.insert(MANIFEST.into(), manifest.sign(&self.key).unwrap().into());
        served.extend(files.iter().map(|&(n, t)| (n.into(), t.into())));
        served.extend(packs.iter().map(|&(_, n, t)| (n.into(), t.into())));
        *self.server.files.lock().unwrap() = served;
    }

    fn run(&self, command: &str) -> Output {
        Command::new(env!("CARGO_BIN_EXE_ime-updater"))
            .arg(command)
            .args(["--options-key", &self.options_key])
            .args(["--key", &self.key.public().to_string()])
            .args(["--pipe", r"\\.\pipe\typin-test-nobody-listens"])
            .arg("--from")
            .arg(format!("http://127.0.0.1:{}/latest", self.server.port))
            .arg("--dict")
            .arg(self.dir.join("program/base.dict"))
            .arg("--user-dict")
            .arg(self.dir.join("user/user_dict.txt"))
            .arg("--updates-dir")
            .arg(self.updates())
            .output()
            .unwrap()
    }

    /// 檢查一次，回傳記下的結果。
    fn check(&self) -> Option<Outcome> {
        self.run("check");
        Status::read(&self.updates()).map(|status| status.outcome)
    }

    fn updates(&self) -> PathBuf {
        self.dir.join("updates")
    }

    /// 引擎會讀到的內容。
    fn data(&self, name: &str) -> String {
        let dict = self.dir.join("program/base.dict");
        let files = DataFiles::locate(Some(dict), Some(self.updates())).unwrap();
        std::fs::read_to_string(files.current().path(name)).unwrap_or_default()
    }

    fn packs(&self) -> PackStore {
        PackStore::open(self.dir.join("user/packs"))
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
        let _ = windows_registry::CURRENT_USER.remove_tree(&self.options_key);
    }
}

fn pack(name: &str, word: &str) -> String {
    format!("# 名稱：{name}\n# 群組：動漫\n{word} ㄌㄧㄣˊ ㄎㄜˋ\n")
}

#[test]
fn nothing_connects_while_it_is_off() {
    let env = Env::new("off");
    env.publish(1, &[("base.dict", "new")], &[]);
    env.run("off");
    assert!(!env.options.auto_update());
    assert_eq!(env.check(), None);
    assert!(env.server.requests.lock().unwrap().is_empty());
    assert!(!env.updates().exists(), "什麼都沒留下");

    env.run("on");
    assert!(env.options.auto_update());
    assert!(
        env.server.requests.lock().unwrap().is_empty(),
        "打開本身也不連網"
    );
    assert_eq!(env.check(), Some(Outcome::Updated));
}

#[test]
fn only_what_changed_is_downloaded() {
    let env = Env::new("changed");
    let (zelda, mario) = (pack("薩爾達", "林克"), pack("瑪利歐", "林客"));
    let packs = [
        ("anime", "anime-zelda.txt", zelda.as_str()),
        ("anime", "anime-mario.txt", mario.as_str()),
    ];
    env.publish(
        1,
        &[("base.dict", "one"), ("reranker.bin", "model")],
        &packs,
    );
    assert_eq!(env.check(), Some(Outcome::Updated));
    assert_eq!(env.data("base.dict"), "one");
    assert_eq!(env.data("reranker.bin"), "model");
    assert_eq!(env.packs().list().len(), 2);
    assert!(
        env.packs().list().iter().all(|pack| !pack.enabled),
        "新的主題詞庫由使用者自己開"
    );
    assert_eq!(env.server.take_requested().len(), 5);

    assert_eq!(env.check(), Some(Outcome::UpToDate));
    assert_eq!(env.server.take_requested(), [MANIFEST]);

    env.packs().set_enabled("anime-zelda", true).unwrap();
    let newer = pack("薩爾達", "薩爾");
    let packs = [("anime", "anime-zelda.txt", newer.as_str()), packs[1]];
    env.publish(
        2,
        &[("base.dict", "one"), ("reranker.bin", "better")],
        &packs,
    );
    assert_eq!(env.check(), Some(Outcome::Updated));
    assert_eq!(
        env.server.take_requested(),
        [MANIFEST, "reranker.bin", "anime-zelda.txt"]
    );
    assert_eq!(env.data("base.dict"), "one");
    assert_eq!(env.data("reranker.bin"), "better");
    let enabled: Vec<_> = (env.packs().list().into_iter())
        .filter(|pack| pack.enabled)
        .map(|pack| pack.id)
        .collect();
    assert_eq!(enabled, ["anime-zelda"], "開關照舊");
    let installed = std::fs::read_to_string(env.packs().path("anime-zelda")).unwrap();
    assert_eq!(installed, newer);

    // 只多了編號，和安裝時一樣的檔案不必下載。
    env.publish(3, &[("base.dict", "installed")], &[]);
    assert_eq!(env.check(), Some(Outcome::Updated));
    assert_eq!(env.server.take_requested(), [MANIFEST, "base.dict"]);
}

#[test]
fn a_damaged_download_is_repaired_next_time() {
    let env = Env::new("repair");
    env.publish(1, &[("base.dict", "one")], &[]);
    env.check();
    std::fs::write(env.updates().join("1-1/base.dict"), "bad").unwrap();
    assert_eq!(env.check(), Some(Outcome::Updated));
    assert_eq!(env.data("base.dict"), "one");
}

#[test]
fn a_file_missing_from_the_program_is_downloaded_once() {
    let env = Env::new("missing-beside-program");
    std::fs::write(env.dir.join("program/data-version"), "1").unwrap();
    let files = [("base.dict", "installed"), ("anime.NOTICE.txt", "出處")];
    env.publish(1, &files, &[]);
    assert_eq!(env.check(), Some(Outcome::Updated));
    assert_eq!(env.data("anime.NOTICE.txt"), "出處");
    env.server.take_requested();

    assert_eq!(env.check(), Some(Outcome::UpToDate));
    assert_eq!(env.server.take_requested(), [MANIFEST]);
}

#[test]
fn requests_carry_nothing_but_the_file_name() {
    let env = Env::new("requests");
    let zelda = pack("薩爾達", "林克");
    env.publish(
        1,
        &[("base.dict", "one")],
        &[("anime", "anime-zelda.txt", &zelda)],
    );
    std::fs::create_dir_all(env.dir.join("user")).unwrap();
    std::fs::write(env.dir.join("user/user_dict.txt"), "祕密 ㄇㄧˋ ㄇㄧˋ\n").unwrap();
    env.check();
    env.check();
    let port = env.server.port;
    let requests = env.server.requests.lock().unwrap();
    assert_eq!(requests.len(), 4);
    for (request, name) in requests
        .iter()
        .zip([MANIFEST, "base.dict", "anime-zelda.txt", MANIFEST])
    {
        let (head, body) = request.split_once("\r\n\r\n").unwrap();
        assert_eq!(body, "", "GET 後面不能有內容");
        let mut lines: Vec<_> = head.lines().collect();
        assert_eq!(lines.remove(0), format!("GET /latest/{name} HTTP/1.1"));
        lines.sort_unstable();
        assert_eq!(
            lines,
            [
                "Connection: Keep-Alive".to_owned(),
                format!("Host: 127.0.0.1:{port}"),
                "User-Agent: Typin".to_owned(),
            ]
        );
    }
}

#[test]
fn tampered_files_are_never_installed() {
    let env = Env::new("tampered");
    let zelda = pack("薩爾達", "林克");
    env.publish(
        1,
        &[("base.dict", "one"), ("reranker.bin", "model")],
        &[("anime", "anime-zelda.txt", &zelda)],
    );
    let good = env.server.files.lock().unwrap().clone();
    let evil = pack("薩爾達", "林客");
    for (name, content) in [
        ("base.dict", "two"),
        ("base.dict", "longer than it should be"),
        ("reranker.bin", ""),
        ("anime-zelda.txt", evil.as_str()),
    ] {
        *env.server.files.lock().unwrap() = good.clone();
        let content = content.as_bytes().to_vec();
        let too_long = content.len() > good[name].len();
        env.server
            .files
            .lock()
            .unwrap()
            .insert(name.into(), content);
        // 比清單寫的長就不再收，當作下載失敗。
        let expected = if too_long {
            Outcome::Offline
        } else {
            Outcome::Rejected
        };
        assert_eq!(env.check(), Some(expected), "{name}");
        assert_eq!(env.data("base.dict"), "installed");
        assert!(env.packs().list().is_empty(), "{name}：全部都不裝");
    }
}

#[test]
fn unsigned_manifests_are_rejected() {
    let env = Env::new("unsigned");
    env.publish(1, &[("base.dict", "one")], &[]);
    let signed = env.server.files.lock().unwrap()[MANIFEST].clone();
    let text = String::from_utf8(signed).unwrap();
    let (_, body) = text.split_once('\n').unwrap();
    let other = PrivateKey::generate().unwrap();
    for forged in [
        body.to_owned(),
        text.replace("serial 1", "serial 2"),
        format!("signature {}\n{body}", other.sign(body.as_bytes()).unwrap()),
        "<html>請登入 Wi-Fi</html>".to_owned(),
    ] {
        env.server.take_requested();
        env.server
            .files
            .lock()
            .unwrap()
            .insert(MANIFEST.into(), forged.into());
        assert_eq!(env.check(), Some(Outcome::Rejected));
        assert_eq!(env.server.take_requested(), [MANIFEST], "不下載其他檔案");
        assert_eq!(env.data("base.dict"), "installed");
    }
}

#[test]
fn an_older_release_is_not_installed() {
    let env = Env::new("older");
    env.publish(2, &[("base.dict", "two")], &[]);
    env.check();
    env.publish(1, &[("base.dict", "one")], &[]);
    assert_eq!(env.check(), Some(Outcome::UpToDate));
    assert_eq!(env.data("base.dict"), "two");

    std::fs::write(env.dir.join("program/data-version"), "5").unwrap();
    env.publish(4, &[("base.dict", "four")], &[]);
    assert_eq!(env.check(), Some(Outcome::UpToDate));
    assert_eq!(env.data("base.dict"), "installed", "程式附的比較新");
}

#[test]
fn a_newer_format_needs_a_newer_program() {
    let env = Env::new("format");
    let body = "format 99\nsomething new\n";
    let signature = env.key.sign(body.as_bytes()).unwrap();
    let text = format!("signature {signature}\n{body}");
    let files = Files::from([(MANIFEST.into(), text.into())]);
    *env.server.files.lock().unwrap() = files;
    assert_eq!(env.check(), Some(Outcome::NeedsNewerProgram));
}

#[test]
fn a_missing_file_changes_nothing() {
    let env = Env::new("missing");
    env.publish(1, &[("base.dict", "one"), ("reranker.bin", "model")], &[]);
    env.server.files.lock().unwrap().remove("reranker.bin");
    assert_eq!(env.check(), Some(Outcome::Offline));
    assert_eq!(env.data("base.dict"), "installed");
    env.server.files.lock().unwrap().clear();
    assert_eq!(env.check(), Some(Outcome::Offline));
}

#[test]
fn turning_it_off_stops_a_running_download() {
    let env = Env::new("stop");
    env.publish(1, &[("base.dict", "one"), ("reranker.bin", "model")], &[]);
    let options = Options::at(&env.options_key);
    *env.server.on_request.lock().unwrap() = Some(Box::new(move |name| {
        if name == "base.dict" {
            options.set_auto_update(false).unwrap();
        }
    }));
    assert_eq!(env.check(), None, "不是失敗，不必記");
    assert_eq!(env.server.take_requested(), [MANIFEST, "base.dict"]);
    assert_eq!(env.data("base.dict"), "installed");
}

#[test]
fn progress_is_reported_up_to_the_end() {
    let env = Env::new("progress");
    let big = "x".repeat(3 << 20);
    env.publish(1, &[("base.dict", &big), ("reranker.bin", &big)], &[]);
    let output = env.run("check");
    let shown: Vec<f64> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| line.parse().unwrap())
        .collect();
    assert!(shown.len() > 5, "{shown:?}");
    assert!(shown.is_sorted());
    assert_eq!(shown.last(), Some(&1.0));
}
