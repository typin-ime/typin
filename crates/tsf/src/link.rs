//! 薄殼與引擎程序之間的連線：找不到引擎就啟動它、握手、轉送按鍵。
//!
//! 任何錯誤（連不上、版本不符、引擎中途結束、單次呼叫超過 `CALL_TIMEOUT`）都讓連線暫時停用：
//! 這時的按鍵一律交還宿主，宿主照常能打英文。之後的按鍵會再試著連上：引擎中途結束時下一個鍵
//! 就試，連線失敗後至少隔 `RETRY_COOLDOWN` 才再試，免得每個按鍵都卡在等引擎。沒有按鍵時由
//! [`Link::restore`] 重連，免得引擎早就好了，指示器還顯示降級。

use std::io;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use ime_protocol::client::{Client, Handshake, pipe_name};
use ime_protocol::{CannotReconvert, Effect, KeyEvent, Request, Response};

/// 每個文字服務實例只用一個輸入情境。
const CONTEXT: u32 = 1;
const ENGINE_EXE: &str = "ime-engine.exe";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
/// 剛啟動的引擎要載入詞庫，給它一點時間建立 pipe。
const SPAWN_WAIT: Duration = Duration::from_secs(3);
/// 等待引擎回應的上限；超過就把按鍵交還宿主，不讓宿主卡住。
pub const CALL_TIMEOUT: Duration = Duration::from_millis(50);

/// 重新轉換要掃過整個詞庫替選取的文字標音，40 個字在 P 核上約 13 ms、E 核上慢兩倍以上。
/// 它是偶爾才按一次的指令，不是打字，多等一點也不會覺得卡。
const RECONVERT_TIMEOUT: Duration = Duration::from_millis(250);

/// 連線失敗後，至少隔這麼久才再試一次。
pub const RETRY_COOLDOWN: Duration = Duration::from_secs(5);

/// 斷線這麼久還連不回來才顯示警示。剛開機時引擎讀檔慢，第一次常常連不上，下一次就好了。
const WARN_AFTER: Duration = Duration::from_secs(10);

/// 跟引擎一問一答；測試用假的引擎。
pub trait Engine {
    fn call(&mut self, req: &Request) -> io::Result<Response>;
}

impl Engine for Client {
    fn call(&mut self, req: &Request) -> io::Result<Response> {
        self.set_timeout(Some(match req {
            Request::Reconvert { .. } => RECONVERT_TIMEOUT,
            _ => CALL_TIMEOUT,
        }));
        Client::call(self, req)
    }
}

/// 要重新轉換的文字；`selected` 是空的表示沒有選取。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Target {
    pub before: String,
    pub selected: String,
    pub after: String,
}

/// 連上引擎並建立輸入情境；連不上或版本不符時回傳 `None`。參數是引擎不在、剛啟動它時，
/// 願意等它就緒多久。
type Open<E> = Box<dyn FnMut(Duration) -> Option<E>>;

enum State<E> {
    /// 連著；記下連上的時刻，用來分辨偶發斷線和一啟動就當掉。
    Connected { engine: E, since: Instant },
    /// 斷了，按鍵交還宿主；到 `retry_at` 之後的下一個鍵再試著連。`restore_at` 是
    /// [`Link::restore`] 最早可以再試的時刻，分開記才不會拖慢按鍵的重連。
    Down {
        retry_at: Instant,
        restore_at: Instant,
    },
    /// 不連、也不再試（文字服務已停用）。
    Off,
}

impl<E> State<E> {
    fn down(retry_at: Instant) -> Self {
        Self::Down {
            retry_at,
            restore_at: retry_at,
        }
    }
}

pub struct Link<E = Client> {
    state: State<E>,
    open: Open<E>,
    /// 連線斷了、還沒被文字服務取走的通知。
    dropped: bool,
    /// 從什麼時候起沒連上；連著時是 `None`。
    down_since: Option<Instant>,
    /// 沒連上的這段期間，有按鍵因此交還宿主。
    missed_key: bool,
}

impl Link {
    /// 連上這個工作階段的引擎；還沒有引擎時從 `dir` 啟動一個。之後斷線會自己重連。
    pub fn connect(dir: PathBuf, now: Instant) -> Self {
        Self::new(
            Box::new(move |wait| open(&pipe_name(), &dir, wait).ok().flatten()),
            now,
        )
    }

    /// 不連引擎、也不會再試：文字服務停用時用。
    pub fn off() -> Self {
        Self {
            state: State::Off,
            open: Box::new(|_| None),
            dropped: false,
            down_since: None,
            missed_key: false,
        }
    }
}

impl<E: Engine> Link<E> {
    /// 立刻試著連一次。
    pub fn new(open: Open<E>, now: Instant) -> Self {
        let mut link = Self {
            state: State::down(now),
            open,
            dropped: false,
            down_since: None,
            missed_key: false,
        };
        link.connected(now);
        link
    }

    /// 上次取走之後，連線是否斷過。斷過時宿主裡的組字區已經和引擎對不上，要收掉。
    pub fn take_dropped(&mut self) -> bool {
        std::mem::take(&mut self.dropped)
    }

    pub fn test_key(&mut self, event: KeyEvent, now: Instant) -> bool {
        let req = Request::TestKey {
            context: CONTEXT,
            event,
        };
        let resp = self.call(&req, now);
        self.missed_key |= resp.is_none();
        matches!(resp, Some(Response::TestKey { accepted: true }))
    }

    /// 回傳 `None` 表示這個鍵交還宿主。
    pub fn key(&mut self, event: KeyEvent, now: Instant) -> Option<Vec<Effect>> {
        let req = Request::Key {
            context: CONTEXT,
            event,
        };
        let resp = self.call(&req, now);
        self.missed_key |= resp.is_none();
        match resp {
            Some(Response::Effects(effects)) if !effects.contains(&Effect::PassThrough) => {
                Some(effects)
            }
            _ => None,
        }
    }

    /// 丟掉引擎端的組字區（宿主結束了組字）。沒連上時不必為此重連：新的連線本來就是空的。
    pub fn reset(&mut self, now: Instant) {
        if self.is_up() {
            self.call(&Request::Reset { context: CONTEXT }, now);
        }
    }

    /// 把游標前的文字交給引擎，在開始組字的那個按鍵之前呼叫。沒連上時不為此重連。
    pub fn surrounding_text(&mut self, text: String, now: Instant) {
        if self.is_up() {
            let req = Request::SurroundingText {
                context: CONTEXT,
                text,
            };
            self.call(&req, now);
        }
    }

    /// 請引擎把選取的文字放回組字區，沒有選取時是游標前剛送出的那一段；不能轉時回傳原因。
    /// `lookup`：只有一個字時附上它的所有讀音。
    pub fn reconvert(
        &mut self,
        target: Target,
        lookup: bool,
        now: Instant,
    ) -> Result<Vec<Effect>, CannotReconvert> {
        let Target {
            before,
            selected,
            after,
        } = target;
        let req = Request::Reconvert {
            context: CONTEXT,
            before,
            selected,
            after,
            lookup,
        };
        match self.call(&req, now) {
            Some(Response::Effects(effects)) => Ok(effects),
            Some(Response::CannotReconvert(reason)) => Err(reason),
            _ => Err(CannotReconvert::Nothing),
        }
    }

    /// 告訴引擎模式切換了，回傳要套用到宿主的效果（候選窗開著時會關掉）。
    /// 沒連上時沒有組字區要處理，也不為此重連。
    pub fn mode_changed(&mut self, now: Instant) -> Vec<Effect> {
        if !self.is_up() {
            return Vec::new();
        }
        match self.call(&Request::ModeChanged { context: CONTEXT }, now) {
            Some(Response::Effects(effects)) => effects,
            _ => Vec::new(),
        }
    }

    /// 目前連著引擎（沒連上時按鍵交還宿主）。
    pub fn is_up(&self) -> bool {
        matches!(self.state, State::Connected { .. })
    }

    /// 該讓使用者知道連不上：已經影響到打字，或過了 `WARN_AFTER` 還沒好。
    pub fn in_trouble(&self, now: Instant) -> bool {
        self.down_since
            .is_some_and(|since| self.missed_key || now.duration_since(since) >= WARN_AFTER)
    }

    fn enter(&mut self, state: State<E>, now: Instant) {
        self.state = state;
        if self.is_up() {
            self.down_since = None;
            self.missed_key = false;
        } else {
            self.down_since.get_or_insert(now);
        }
    }

    /// 斷線時在沒有按鍵的情況下試著連回來。引擎不在就啟動它，但不等它就緒，宿主不會卡住；
    /// 連不上時隔 `RETRY_COOLDOWN` 才再試，不影響下一個按鍵何時重連。
    pub fn restore(&mut self, now: Instant) {
        if let State::Down {
            retry_at,
            restore_at,
        } = self.state
            && now >= restore_at
        {
            let state = match (self.open)(Duration::ZERO) {
                Some(engine) => State::Connected { engine, since: now },
                None => State::Down {
                    retry_at,
                    restore_at: now + RETRY_COOLDOWN,
                },
            };
            self.enter(state, now);
        }
    }

    /// 連著就回傳引擎；斷了而且到了可以再試的時候，先試著連一次。
    fn connected(&mut self, now: Instant) -> Option<&mut E> {
        if let State::Down { retry_at, .. } = self.state {
            if now < retry_at {
                return None;
            }
            let state = match (self.open)(SPAWN_WAIT) {
                Some(engine) => State::Connected { engine, since: now },
                None => State::down(now + RETRY_COOLDOWN),
            };
            self.enter(state, now);
        }
        match &mut self.state {
            State::Connected { engine, .. } => Some(engine),
            _ => None,
        }
    }

    fn call(&mut self, req: &Request, now: Instant) -> Option<Response> {
        let resp = self.connected(now)?.call(req);
        match resp {
            Ok(Response::Error(_)) | Err(_) => {
                let timed_out = matches!(&resp, Err(e) if e.kind() == io::ErrorKind::TimedOut);
                // 引擎中途結束、逾時或狀態錯亂：這個鍵交還宿主。
                // 逾時代表引擎可能仍佔著管線但無回應，直接進冷卻免得下一個鍵又卡住；
                // 用了一陣子才斷線的，下一個鍵就重連；剛連上就斷的等冷卻。
                let State::Connected { since, .. } = self.state else {
                    return None;
                };
                let retry_at = if timed_out {
                    now + RETRY_COOLDOWN
                } else if now.duration_since(since) < RETRY_COOLDOWN {
                    since + RETRY_COOLDOWN
                } else {
                    now
                };
                self.enter(State::down(retry_at), now);
                self.dropped = true;
                None
            }
            Ok(resp) => Some(resp),
        }
    }
}

const ERROR_FILE_NOT_FOUND: i32 = 2;

/// 連上引擎並握手；版本不符時回傳 `None`。
fn open(name: &str, dir: &Path, wait: Duration) -> io::Result<Option<Client>> {
    match Client::connect(name, Duration::ZERO) {
        Ok(client) => return greet(client, CALL_TIMEOUT),
        // 只有找不到管線（引擎不在）才啟動並等它就緒；管線忙碌代表引擎卡住，不該再啟動並阻塞 3 秒。
        Err(e) if e.raw_os_error() == Some(ERROR_FILE_NOT_FOUND) => {}
        Err(e) => return Err(e),
    }
    if ime_options::installing::in_progress() {
        return Err(io::Error::other("安裝程式正在換檔案"));
    }
    spawn(&dir.join(ENGINE_EXE))?;
    let ready_by = Instant::now() + wait;
    let client = Client::connect(name, wait)?;
    // 引擎先建立管線、再讀詞庫，讀完才會回話。剛開機時讀得慢，不能只等一般按鍵的時間。
    let left = ready_by.saturating_duration_since(Instant::now());
    greet(client, left.max(CALL_TIMEOUT))
}

/// 握手並建立輸入情境，每一步最多等 `wait`；版本不符時回傳 `None`。
fn greet(mut client: Client, wait: Duration) -> io::Result<Option<Client>> {
    client.set_timeout(Some(wait));
    match client.handshake()? {
        Handshake::Ready { .. } => {}
        Handshake::Mismatch { .. } => return Ok(None),
    }
    match client.call(&Request::CreateContext { context: CONTEXT })? {
        Response::Ok => Ok(Some(client)),
        other => Err(io::Error::other(format!("CreateContext: {other:?}"))),
    }
}

/// 啟動引擎。它要比宿主活得久，所以盡量脫離宿主的 job；不允許脫離時退而求其次。
/// 同一工作階段已有引擎時，新的那個會自己結束。
fn spawn(exe: &Path) -> io::Result<()> {
    let start = |flags: u32| {
        Command::new(exe)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(flags)
            .spawn()
    };
    start(CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB)
        .or_else(|_| start(CREATE_NO_WINDOW))
        .map(drop)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use ime_protocol::{Key, Response};

    use super::*;

    /// 假引擎：每個按鍵都吃下並回一個空的效果；`dead` 之後每次呼叫都失敗。
    struct Fake {
        dead: Rc<Cell<bool>>,
    }

    impl Engine for Fake {
        fn call(&mut self, _req: &Request) -> io::Result<Response> {
            if self.dead.get() {
                return Err(io::Error::other("引擎結束了"));
            }
            Ok(Response::Effects(vec![Effect::Commit(String::new())]))
        }
    }

    /// 記錄連線次數；`up` 為假時連不上。
    struct World {
        up: Rc<Cell<bool>>,
        dead: Rc<Cell<bool>>,
        opens: Rc<Cell<u32>>,
    }

    impl World {
        fn new(up: bool) -> Self {
            Self {
                up: Rc::new(Cell::new(up)),
                dead: Rc::new(Cell::new(false)),
                opens: Rc::new(Cell::new(0)),
            }
        }

        fn link(&self, now: Instant) -> Link<Fake> {
            let (up, dead, opens) = (self.up.clone(), self.dead.clone(), self.opens.clone());
            Link::new(
                Box::new(move |_| {
                    opens.set(opens.get() + 1);
                    up.get().then(|| {
                        dead.set(false);
                        Fake { dead: dead.clone() }
                    })
                }),
                now,
            )
        }
    }

    fn a() -> KeyEvent {
        KeyEvent::plain(Key::Char('a'))
    }

    #[test]
    fn an_engine_that_was_not_up_is_retried_after_the_cooldown_but_not_before() {
        let world = World::new(false);
        let t0 = Instant::now();
        let mut link = world.link(t0);
        assert_eq!(world.opens.get(), 1);

        world.up.set(true);
        // 冷卻期間的按鍵交還宿主，也不再試著連線。
        assert!(link.key(a(), t0 + Duration::from_secs(4)).is_none());
        assert_eq!(world.opens.get(), 1);

        assert!(link.key(a(), t0 + RETRY_COOLDOWN).is_some());
        assert_eq!(world.opens.get(), 2);
    }

    #[test]
    fn a_retry_that_fails_waits_another_cooldown() {
        let world = World::new(false);
        let t0 = Instant::now();
        let mut link = world.link(t0);
        assert!(!link.test_key(a(), t0 + RETRY_COOLDOWN));
        assert_eq!(world.opens.get(), 2);
        assert!(!link.test_key(a(), t0 + RETRY_COOLDOWN + Duration::from_secs(1)));
        assert_eq!(world.opens.get(), 2);
    }

    #[test]
    fn an_engine_that_dies_is_reconnected_on_the_next_key_without_waiting() {
        let world = World::new(true);
        let t0 = Instant::now();
        let mut link = world.link(t0);
        assert!(link.key(a(), t0).is_some());

        // 用了一陣子之後引擎被結束：當下這個鍵交還宿主。
        let later = t0 + RETRY_COOLDOWN;
        world.dead.set(true);
        assert!(link.key(a(), later).is_none());
        // 下一個鍵立刻重連（新引擎），不用等冷卻。
        assert!(link.key(a(), later).is_some());
        assert_eq!(world.opens.get(), 2);
    }

    #[test]
    fn an_engine_that_keeps_dying_right_after_connecting_waits_the_cooldown() {
        let world = World::new(true);
        let t0 = Instant::now();
        let mut link = world.link(t0);
        // 剛連上就當掉：不是偶發的斷線，不能每隔一個鍵就重啟一次引擎。
        world.dead.set(true);
        assert!(link.key(a(), t0 + Duration::from_secs(1)).is_none());
        assert!(link.key(a(), t0 + Duration::from_secs(2)).is_none());
        assert_eq!(world.opens.get(), 1);
        assert!(
            link.key(a(), t0 + Duration::from_secs(1) + RETRY_COOLDOWN)
                .is_some()
        );
        assert_eq!(world.opens.get(), 2);
    }

    #[test]
    fn a_dropped_connection_is_reported_once() {
        let world = World::new(true);
        let t0 = Instant::now() + RETRY_COOLDOWN;
        let mut link = world.link(t0);
        assert!(!link.take_dropped());
        world.dead.set(true);
        assert!(link.key(a(), t0 + RETRY_COOLDOWN).is_none());
        // 文字服務要知道斷線了，才能把宿主裡已經對不上的組字區收掉。
        assert!(link.take_dropped());
        assert!(!link.take_dropped());
    }

    #[test]
    fn resetting_or_sending_text_on_a_disconnected_link_does_not_reconnect() {
        let world = World::new(false);
        let t0 = Instant::now();
        let mut link = world.link(t0);
        world.up.set(true);
        link.reset(t0 + RETRY_COOLDOWN);
        link.surrounding_text("前文".into(), t0 + RETRY_COOLDOWN);
        assert_eq!(world.opens.get(), 1);
    }

    #[test]
    fn a_link_that_dropped_between_keys_comes_back_without_a_key() {
        let world = World::new(true);
        let t0 = Instant::now();
        let mut link = world.link(t0);
        // 引擎重新啟動過，切換視窗時才發現舊的連線已經斷了。
        let later = t0 + RETRY_COOLDOWN;
        world.dead.set(true);
        link.reset(later);
        assert!(!link.is_up());
        link.restore(later);
        assert!(link.is_up());
    }

    #[test]
    fn restoring_waits_a_cooldown_after_failing_but_never_delays_the_next_key() {
        let world = World::new(true);
        let t0 = Instant::now();
        let mut link = world.link(t0);
        let later = t0 + RETRY_COOLDOWN;
        world.dead.set(true);
        world.up.set(false);
        link.reset(later);
        link.restore(later);
        assert_eq!(world.opens.get(), 2);
        link.restore(later + Duration::from_secs(1));
        assert_eq!(world.opens.get(), 2);

        world.up.set(true);
        assert!(link.key(a(), later + Duration::from_secs(1)).is_some());
        assert_eq!(world.opens.get(), 3);
    }

    #[test]
    fn restoring_respects_the_cooldown_of_a_stuck_engine() {
        let world = World::new(false);
        let t0 = Instant::now();
        let mut link = world.link(t0);
        world.up.set(true);
        link.restore(t0 + Duration::from_secs(1));
        assert_eq!(world.opens.get(), 1);
        link.restore(t0 + RETRY_COOLDOWN);
        assert!(link.is_up());
    }

    #[test]
    fn a_slow_start_is_not_shown_unless_it_lasts_or_swallows_a_key() {
        // 剛開機：第一次連不上，沒有人按鍵，之後自己接上。
        let world = World::new(false);
        let t0 = Instant::now();
        let mut link = world.link(t0);
        assert!(!link.is_up() && !link.in_trouble(t0));
        world.up.set(true);
        link.restore(t0 + RETRY_COOLDOWN);
        assert!(link.is_up() && !link.in_trouble(t0 + WARN_AFTER * 2));

        // 一直連不上。
        let world = World::new(false);
        let mut link = world.link(t0);
        link.restore(t0 + RETRY_COOLDOWN);
        assert!(!link.in_trouble(t0 + RETRY_COOLDOWN));
        link.restore(t0 + WARN_AFTER);
        assert!(link.in_trouble(t0 + WARN_AFTER));

        // 按了鍵卻沒有作用，馬上說。
        let world = World::new(false);
        let mut link = world.link(t0);
        assert!(!link.test_key(a(), t0));
        assert!(link.in_trouble(t0));
        world.up.set(true);
        link.restore(t0 + RETRY_COOLDOWN);
        assert!(!link.in_trouble(t0 + RETRY_COOLDOWN));
    }

    /// 假的引擎程序：管線馬上就有，`delay` 之後才回話，像是還在讀詞庫。
    fn slow_engine(name: &str, delay: Duration) -> std::thread::JoinHandle<()> {
        use std::os::windows::io::FromRawHandle;
        use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
        use windows::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, PIPE_TYPE_BYTE};

        let name = windows_core::HSTRING::from(name);
        // SAFETY: 名稱有效；handle 交給 `File` 負責關閉。
        let mut pipe = unsafe {
            let pipe = CreateNamedPipeW(
                &name,
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE,
                1,
                4096,
                4096,
                0,
                None,
            );
            assert!(!pipe.is_invalid());
            std::fs::File::from_raw_handle(pipe.0)
        };
        std::thread::spawn(move || {
            use std::os::windows::io::AsRawHandle;
            // SAFETY: handle 有效；客戶端先連上時會回報錯誤，一樣可以用。
            let _ = unsafe {
                ConnectNamedPipe(
                    windows::Win32::Foundation::HANDLE(pipe.as_raw_handle()),
                    None,
                )
            };
            std::thread::sleep(delay);
            while let Ok(req) = ime_protocol::recv_request(&mut pipe) {
                let resp = match req {
                    Request::Hello { version } => Response::Hello {
                        version,
                        engine: "test".into(),
                    },
                    _ => Response::Ok,
                };
                if ime_protocol::send_response(&mut pipe, &resp).is_err() {
                    return;
                }
            }
        })
    }

    #[test]
    fn a_new_engine_may_answer_later_than_a_key_is_allowed_to_wait() {
        let connect = |wait| {
            let name = format!(r"\\.\pipe\typin-test-slow-{}-{wait:?}", std::process::id());
            let engine = slow_engine(&name, CALL_TIMEOUT * 4);
            let client = Client::connect(&name, Duration::from_secs(1)).unwrap();
            let greeted = greet(client, wait);
            let ready = matches!(greeted, Ok(Some(_)));
            drop(greeted);
            engine.join().unwrap();
            ready
        };
        assert!(!connect(CALL_TIMEOUT));
        assert!(connect(SPAWN_WAIT));
    }

    #[test]
    fn a_link_that_is_off_never_connects() {
        let mut link = Link::off();
        link.restore(Instant::now() + RETRY_COOLDOWN * 10);
        assert!(!link.is_up());
        assert!(
            link.key(a(), Instant::now() + RETRY_COOLDOWN * 10)
                .is_none()
        );
    }

    #[test]
    fn timeout_hands_key_to_host_and_waits_cooldown() {
        struct StallingEngine;
        impl Engine for StallingEngine {
            fn call(&mut self, _req: &Request) -> io::Result<Response> {
                Err(io::Error::new(io::ErrorKind::TimedOut, "timed out"))
            }
        }
        let opens = Rc::new(Cell::new(0u32));
        let opens_ref = Rc::clone(&opens);
        let t0 = Instant::now();
        let mut link = Link::new(
            Box::new(move |_| {
                opens_ref.set(opens_ref.get() + 1);
                Some(StallingEngine)
            }),
            t0,
        );
        assert!(link.is_up());
        let t1 = t0 + RETRY_COOLDOWN * 2;
        assert!(link.key(a(), t1).is_none());
        assert!(!link.is_up());
        assert!(link.take_dropped());
        // 逾時後進入冷卻，下一個鍵不會立刻重連再卡一次。
        assert!(link.key(a(), t1 + Duration::from_secs(1)).is_none());
        assert_eq!(opens.get(), 1);
        // 冷卻過後才會再嘗試重連。
        assert!(link.key(a(), t1 + RETRY_COOLDOWN).is_none());
        assert_eq!(opens.get(), 2);
    }
}
