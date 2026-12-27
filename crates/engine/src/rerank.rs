//! 引擎的神經重排器：一條專用 thread 載入模型並打分，打字的連線最多等它 [`BUDGET`]。
//!
//! - 模型在背景載入，載完前、載入失敗或 thread 意外結束時都不重排，首選就是 n-gram 首選（ADR 0013）。
//! - 開始組字時先算周邊文字（128 字約 11 ms），第一個音節打完時通常已經算好。
//! - 等不到結果時這次用 n-gram 首選，讓那次計算繼續跑完、留下快取；在它跑完之前其他重排都不等，
//!   所以同一個按鍵最多只會等一次，離薄殼的呼叫上限（50 ms）還很遠。
//! - 周邊文字只留在記憶體，閒置 [`FORGET_AFTER`] 後丟掉（GLOSSARY「周邊文字」）。

use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use ime_core::Reranker;
use ime_core::decoder::Hypothesis;
use ime_neural::{Candidate, Model, N_BEST, Ranker};

/// 每次重排最多等多久。平常約 1 ms；系統計時器較粗，實際可能多等一個刻度。
const BUDGET: Duration = Duration::from_millis(16);
const FORGET_AFTER: Duration = Duration::from_secs(10);

enum Job {
    Prepare(String),
    Rank {
        id: u64,
        surrounding: String,
        candidates: Vec<Candidate>,
        reply: SyncSender<Option<usize>>,
    },
    Order {
        id: u64,
        surrounding: String,
        candidates: Vec<Candidate>,
        reply: SyncSender<Option<Vec<usize>>>,
    },
}

#[derive(Default)]
struct Progress {
    ready: AtomicBool,
    /// 編號最大的、沒等到結果的打分。
    given_up: AtomicU64,
    /// 編號最大的、已經算完的打分。
    done: AtomicU64,
}

impl Progress {
    /// 有一次沒等到的打分還沒算完，現在排進去也得等它。
    fn stuck(&self) -> bool {
        self.given_up.load(Ordering::Acquire) > self.done.load(Ordering::Acquire)
    }
}

pub struct BackgroundReranker {
    jobs: Sender<Job>,
    next_id: AtomicU64,
    progress: Arc<Progress>,
    budget: Duration,
}

impl BackgroundReranker {
    /// 立刻回傳，模型在背景載入。
    pub fn load(path: PathBuf) -> Self {
        Self::spawn(BUDGET, move || {
            let model = Model::load(&path).map(|mut model| {
                model.quantize();
                Ranker::new(Arc::new(model))
            });
            match model {
                Ok(ranker) => Some(ranker),
                Err(e) => {
                    eprintln!("ime-engine: {}: {e}；不重排", path.display());
                    None
                }
            }
        })
    }

    fn spawn<R: Rank>(budget: Duration, load: impl FnOnce() -> Option<R> + Send + 'static) -> Self {
        let (jobs, inbox) = mpsc::channel();
        let progress = Arc::new(Progress::default());
        let worker = Arc::clone(&progress);
        std::thread::spawn(move || {
            // 不論正常結束或 panic 都收回 ready，之後的按鍵不必再做 N-best 搜尋。
            struct Unready(Arc<Progress>);
            impl Drop for Unready {
                fn drop(&mut self) {
                    self.0.ready.store(false, Ordering::Release);
                }
            }
            let guard = Unready(worker);
            if let Some(ranker) = load() {
                ime_neural::prefer_speed();
                guard.0.ready.store(true, Ordering::Release);
                work(ranker, &inbox, &guard.0);
            }
        });
        Self {
            jobs,
            next_id: AtomicU64::new(1),
            progress,
            budget,
        }
    }

    /// 排一件事進去，最多等它 [`BUDGET`]；沒等到就記下來，算完之前不再排新的。
    fn ask<T>(&self, job: impl FnOnce(u64, SyncSender<Option<T>>) -> Job) -> Option<T> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (reply, answer) = mpsc::sync_channel(1);
        self.jobs.send(job(id, reply)).ok()?;
        match answer.recv_timeout(self.budget) {
            Ok(answer) => answer,
            Err(_) => {
                self.progress.given_up.fetch_max(id, Ordering::AcqRel);
                None
            }
        }
    }
}

/// 專用 thread 上做的事；測試換成假的。
trait Rank: 'static {
    fn prepare(&mut self, surrounding: &str);
    fn pick(&mut self, surrounding: &str, candidates: &[Candidate]) -> Option<usize>;
    fn order(&mut self, surrounding: &str, candidates: &[Candidate]) -> Option<Vec<usize>>;
    /// 回覆之後補算 `pick` 跳過的候選句。
    fn finish(&mut self);
    fn forget(&mut self);
}

impl Rank for Ranker {
    fn prepare(&mut self, surrounding: &str) {
        Ranker::prepare(self, surrounding);
    }

    fn pick(&mut self, surrounding: &str, candidates: &[Candidate]) -> Option<usize> {
        Ranker::pick(self, surrounding, candidates)
    }

    fn order(&mut self, surrounding: &str, candidates: &[Candidate]) -> Option<Vec<usize>> {
        Ranker::order(self, surrounding, candidates)
    }

    fn finish(&mut self) {
        Ranker::finish(self);
    }

    fn forget(&mut self) {
        Ranker::forget(self);
    }
}

fn work(mut ranker: impl Rank, inbox: &Receiver<Job>, progress: &Progress) {
    let mut remembers = false;
    loop {
        let job = if remembers {
            match inbox.recv_timeout(FORGET_AFTER) {
                Ok(job) => job,
                Err(RecvTimeoutError::Timeout) => {
                    ranker.forget();
                    remembers = false;
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        } else {
            match inbox.recv() {
                Ok(job) => job,
                Err(_) => return,
            }
        };
        remembers = true;
        match job {
            Job::Prepare(surrounding) => ranker.prepare(&surrounding),
            Job::Rank {
                id,
                surrounding,
                candidates,
                reply,
            } => {
                let choice = ranker.pick(&surrounding, &candidates);
                progress.done.fetch_max(id, Ordering::AcqRel);
                // 對方可能已經不等了。
                let _ = reply.try_send(choice);
                ranker.finish();
            }
            Job::Order {
                id,
                surrounding,
                candidates,
                reply,
            } => {
                let order = ranker.order(&surrounding, &candidates);
                progress.done.fetch_max(id, Ordering::AcqRel);
                let _ = reply.try_send(order);
            }
        }
    }
}

impl fmt::Debug for BackgroundReranker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("BackgroundReranker")
    }
}

impl Reranker for BackgroundReranker {
    fn n_best(&self) -> usize {
        if self.progress.ready.load(Ordering::Acquire) && !self.progress.stuck() {
            N_BEST
        } else {
            0
        }
    }

    fn prepare(&self, surrounding: &str) {
        if self.progress.ready.load(Ordering::Acquire) {
            let _ = self.jobs.send(Job::Prepare(surrounding.to_owned()));
        }
    }

    fn rerank(&self, surrounding: &str, candidates: &[Hypothesis]) -> Option<usize> {
        self.ask(|id, reply| Job::Rank {
            id,
            surrounding: surrounding.to_owned(),
            candidates: candidates.iter().map(Candidate::from).collect(),
            reply,
        })
    }

    fn order(&self, surrounding: &str, candidates: &[Hypothesis]) -> Option<Vec<usize>> {
        self.ask(|id, reply| Job::Order {
            id,
            surrounding: surrounding.to_owned(),
            candidates: candidates.iter().map(Candidate::from).collect(),
            reply,
        })
    }
}

/// 可以換掉的重排器：更新下載了新模型時，所有輸入情境一起換過去，舊的模型立刻釋放。
#[derive(Debug)]
pub struct Replaceable(RwLock<Arc<dyn Reranker>>);

impl Replaceable {
    pub fn new(reranker: Arc<dyn Reranker>) -> Self {
        Self(RwLock::new(reranker))
    }

    pub fn replace(&self, reranker: Arc<dyn Reranker>) {
        *self.0.write().expect("reranker lock") = reranker;
    }

    /// 不拿著鎖打分，換模型時不必等。
    fn now(&self) -> Arc<dyn Reranker> {
        Arc::clone(&self.0.read().expect("reranker lock"))
    }
}

impl Reranker for Replaceable {
    fn n_best(&self) -> usize {
        self.now().n_best()
    }

    fn prepare(&self, surrounding: &str) {
        self.now().prepare(surrounding);
    }

    fn rerank(&self, surrounding: &str, candidates: &[Hypothesis]) -> Option<usize> {
        self.now().rerank(surrounding, candidates)
    }

    fn order(&self, surrounding: &str, candidates: &[Hypothesis]) -> Option<Vec<usize>> {
        self.now().order(surrounding, candidates)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::Instant;

    /// 收到放行才回答、永遠挑第二句的假模型；記下做過的事。
    struct Fake {
        gate: Receiver<()>,
        log: Arc<Mutex<Vec<String>>>,
    }

    impl Rank for Fake {
        fn prepare(&mut self, surrounding: &str) {
            self.log
                .lock()
                .unwrap()
                .push(format!("prepare {surrounding}"));
        }

        fn pick(&mut self, surrounding: &str, _: &[Candidate]) -> Option<usize> {
            self.gate.recv().expect("測試要它當掉");
            self.log.lock().unwrap().push(format!("pick {surrounding}"));
            Some(1)
        }

        fn order(&mut self, surrounding: &str, _: &[Candidate]) -> Option<Vec<usize>> {
            self.gate.recv().expect("測試要它當掉");
            self.log
                .lock()
                .unwrap()
                .push(format!("order {surrounding}"));
            Some(vec![1, 0])
        }

        fn finish(&mut self) {
            self.log.lock().unwrap().push("finish".to_owned());
        }

        fn forget(&mut self) {}
    }

    fn fake(budget: Duration) -> (BackgroundReranker, Sender<()>, Arc<Mutex<Vec<String>>>) {
        let (open, gate) = mpsc::channel();
        let log = Arc::new(Mutex::new(Vec::new()));
        let fake = Fake {
            gate,
            log: Arc::clone(&log),
        };
        let r = BackgroundReranker::spawn(budget, move || Some(fake));
        wait_until(|| r.n_best() == N_BEST);
        (r, open, log)
    }

    fn wait_until(mut done: impl FnMut() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(10), "等太久了");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    const LONG: Duration = Duration::from_secs(10);
    const SHORT: Duration = Duration::from_millis(5);

    #[test]
    fn answers_after_preparing_the_surrounding_text_and_finishes_after_answering() {
        let (r, open, log) = fake(LONG);
        r.prepare("前文");
        open.send(()).unwrap();
        assert_eq!(r.rerank("前文", &[]), Some(1));
        wait_until(|| log.lock().unwrap().len() == 3);
        assert_eq!(
            *log.lock().unwrap(),
            ["prepare 前文", "pick 前文", "finish"]
        );
    }

    #[test]
    fn orders_the_candidates_of_the_window() {
        let (r, open, _) = fake(LONG);
        open.send(()).unwrap();
        let r = Replaceable::new(Arc::new(r));
        assert_eq!(r.order("前文", &[]), Some(vec![1, 0]));
    }

    #[test]
    fn a_slow_order_falls_back_and_later_keys_do_not_wait() {
        let (r, open, _) = fake(SHORT);
        assert_eq!(r.order("", &[]), None);
        assert_eq!(r.n_best(), 0);
        open.send(()).unwrap();
        wait_until(|| r.n_best() == N_BEST);
    }

    #[test]
    fn a_slow_answer_falls_back_once_and_recovers_when_it_finishes() {
        let (r, open, _) = fake(SHORT);
        assert_eq!(r.rerank("", &[]), None, "沒等到就用 n-gram 首選");
        assert_eq!(r.n_best(), 0, "卡住時後面的按鍵不再等");
        open.send(()).unwrap();
        wait_until(|| r.n_best() == N_BEST);
    }

    #[test]
    fn a_dead_worker_turns_reranking_off() {
        let (r, open, _) = fake(LONG);
        drop(open);
        assert_eq!(r.rerank("", &[]), None);
        wait_until(|| r.n_best() == 0);
        assert_eq!(r.rerank("", &[]), None);
    }

    #[test]
    fn no_model_means_no_reranking() {
        let r = BackgroundReranker::load("does/not/exist.bin".into());
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(r.n_best(), 0);
        r.prepare("前文");
    }
}
