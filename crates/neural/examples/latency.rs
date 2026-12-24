//! 量重排模型的延遲：`cargo run --release -p ime-neural --example latency -- <model.bin>`。
//!
//! 情境：周邊文字 0／64／128 字，10 個長 4／8／16 字的候選句。
//! - 「周邊文字」：算一次 [`Model::context`]（打字時只在周邊文字變了才需要）。
//! - 「候選句」：周邊文字已經算好，只算 10 個候選句（每次按鍵都要）。
//!
//! 候選句可以分給幾個執行緒各算一部分。

use std::time::{Duration, Instant};

use ime_neural::{Context, Model};

const TEXT: &str = "我們今天去市場買了一些新鮮的水果和蔬菜回家煮晚餐，順便把冰箱整理乾淨。";

fn sample(len: usize, offset: usize) -> String {
    TEXT.chars().cycle().skip(offset).take(len).collect()
}

fn percentiles(mut d: Vec<Duration>) -> (f64, f64) {
    d.sort();
    let ms = |x: Duration| x.as_secs_f64() * 1000.0;
    (ms(d[d.len() / 2]), ms(d[d.len() * 99 / 100]))
}

fn score_parallel(
    model: &Model,
    ctx: &Context,
    candidates: &[&str],
    threads: usize,
) -> Vec<Option<f32>> {
    if threads == 1 {
        return model.score(ctx, candidates);
    }
    let per = candidates.len().div_ceil(threads);
    std::thread::scope(|s| {
        let parts: Vec<_> = candidates
            .chunks(per)
            .map(|c| s.spawn(move || model.score(ctx, c)))
            .collect();
        parts.into_iter().flat_map(|p| p.join().unwrap()).collect()
    })
}

fn main() {
    let path = std::env::args().nth(1).expect("用法：latency <model.bin>");
    let t = Instant::now();
    let model = Model::load(&path).unwrap();
    println!("載入 {path}：{:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
    let ctx = model.context("今天放晴，", 48);
    println!(
        "檢查：「今天放晴，」+「我們去市場吧」= {:.4}",
        model.score(&ctx, &["我們去市場吧"])[0].unwrap()
    );

    let iters = 100;
    for ctx_len in [0, 64, 128] {
        let surrounding = sample(ctx_len, 3);
        let times: Vec<Duration> = (0..iters / 4)
            .map(|_| {
                let t = Instant::now();
                std::hint::black_box(model.context(&surrounding, 48));
                t.elapsed()
            })
            .collect();
        let (p50, p99) = percentiles(times);
        println!("周邊文字 {ctx_len:3} 字：算周邊文字 p50 {p50:6.2} ms、p99 {p99:6.2} ms");
        let ctx = model.context(&surrounding, 48);
        for cand_len in [4, 8, 16] {
            let owned: Vec<String> = (0..10).map(|i| sample(cand_len, i * 5)).collect();
            let candidates: Vec<&str> = owned.iter().map(String::as_str).collect();
            let mut line = format!("  10 個 {cand_len:2} 字候選句：");
            for threads in [1, 2, 4] {
                let times: Vec<Duration> = (0..iters)
                    .map(|_| {
                        let t = Instant::now();
                        std::hint::black_box(score_parallel(&model, &ctx, &candidates, threads));
                        t.elapsed()
                    })
                    .collect();
                let (p50, p99) = percentiles(times);
                line += &format!("  {threads} 執行緒 p50 {p50:6.2} / p99 {p99:6.2} ms");
            }
            println!("{line}");
        }
    }
}
