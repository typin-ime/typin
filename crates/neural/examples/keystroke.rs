//! 典型一次按鍵的重排延遲：10 個候選句已在字首快取裡，各多一個字。
//! `cargo run --release -p ime-neural --example keystroke -- <model.bin>`
//!
//! f32 與 int8 交錯量，報最小值與中位數（機器忙的時候最小值比較可靠）。

use std::time::{Duration, Instant};

use ime_neural::{Model, PrefixCache};

const TEXT: &str = "我們今天去市場買了一些新鮮的水果和蔬菜回家煮晚餐，順便把冰箱整理乾淨。";

fn sample(len: usize, offset: usize) -> String {
    TEXT.chars().cycle().skip(offset).take(len).collect()
}

fn main() {
    let path = std::env::args()
        .nth(1)
        .expect("用法：keystroke <model.bin>");
    let f32_model = Model::load(&path).unwrap();
    let mut int8_model = Model::load(&path).unwrap();
    int8_model.quantize();
    let models = [("f32", &f32_model), ("int8", &int8_model)];
    for ctx_len in [0, 128] {
        let surrounding = sample(ctx_len, 3);
        for len in [4, 8, 16] {
            // 每輪：先讓快取有 10 個長 len 的候選句，再量各多一個字的那一次。
            let before: Vec<String> = (0..10).map(|i| sample(len, i * 7)).collect();
            let b: Vec<&str> = before.iter().map(String::as_str).collect();
            let mut times = [Vec::new(), Vec::new()];
            let caches: Vec<_> = models
                .iter()
                .map(|(_, m)| m.context(&surrounding, 48))
                .collect();
            let mut caches: Vec<PrefixCache> = caches.into_iter().map(PrefixCache::new).collect();
            for round in 0..200 {
                // 每輪接不同的字，上一輪新增的節點才不會剛好被重用。
                let after: Vec<String> = before
                    .iter()
                    .enumerate()
                    .map(|(i, s)| format!("{s}{}", sample(1, round * 11 + i)))
                    .collect();
                let a: Vec<&str> = after.iter().map(String::as_str).collect();
                for (k, (_, m)) in models.iter().enumerate() {
                    caches[k].score(m, &b);
                    let t = Instant::now();
                    std::hint::black_box(caches[k].score(m, &a));
                    times[k].push(t.elapsed());
                    assert!(caches[k].computed() > 0, "這一次應該有新字要算");
                }
            }
            let mut line = format!("周邊 {ctx_len:3} 字、候選 {len:2}→{} 字：", len + 1);
            for (k, (name, _)) in models.iter().enumerate() {
                let t: &mut Vec<Duration> = &mut times[k];
                t.sort();
                let ms = |d: Duration| d.as_secs_f64() * 1000.0;
                line += &format!(
                    "  {name} 最小 {:.2} / 中位 {:.2} ms",
                    ms(t[0]),
                    ms(t[t.len() / 2])
                );
            }
            println!("{line}");
        }
    }
}
