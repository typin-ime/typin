//! 向量運算。矩陣乘法在支援 AVX2＋FMA 的 CPU 上走手寫 kernel（執行時偵測），
//! 其餘用編譯器容易自動向量化的寫法；之後換成 INT8 時只動這裡。

const LANES: usize = 8;

/// 內積：分 8 條累加器，編譯器才肯向量化浮點加總。
#[inline]
pub fn dot(a: &[f32], b: &[f32]) -> f32 {
    debug_assert_eq!(a.len(), b.len());
    let mut acc = [0.0f32; LANES];
    let (ca, cb) = (a.chunks_exact(LANES), b.chunks_exact(LANES));
    let (ra, rb) = (ca.remainder(), cb.remainder());
    for (x, y) in ca.zip(cb) {
        for i in 0..LANES {
            acc[i] += x[i] * y[i];
        }
    }
    let mut sum: f32 = acc.iter().sum();
    for (x, y) in ra.iter().zip(rb) {
        sum += x * y;
    }
    sum
}

/// 權重一次取幾列：`BLOCK × input` 個 f32 要放得進 L2 快取（input 1024 時 128 KB）。
const BLOCK: usize = 32;

/// `y[r] = W · x[r] + b`。`x` 是 rows × input，`w` 是 output × input（PyTorch `Linear` 的排法），
/// `y` 是 rows × output。
///
/// 外層把 W 切成幾列一塊、內層跑所有的 x，每塊 W 從記憶體只讀一次；內積一次算 4 列 x。
/// 輸出層（字表 × dim，好幾 MB）也走這裡。
pub fn linear(x: &[f32], w: &[f32], b: &[f32], input: usize, y: &mut [f32]) {
    #[cfg(target_arch = "x86_64")]
    if input % 8 == 0 && is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma") {
        // SAFETY: 上面已確認 CPU 支援 AVX2 與 FMA。
        unsafe { avx2::linear(x, w, b, input, y) };
        return;
    }
    linear_portable(x, w, b, input, y);
}

fn linear_portable(x: &[f32], w: &[f32], b: &[f32], input: usize, y: &mut [f32]) {
    let output = b.len();
    let rows = x.len() / input;
    debug_assert_eq!(w.len(), output * input);
    debug_assert_eq!(y.len(), rows * output);
    for o0 in (0..output).step_by(BLOCK) {
        let o1 = (o0 + BLOCK).min(output);
        let mut r = 0;
        while r + 4 <= rows {
            let xs = [0, 1, 2, 3].map(|i| &x[(r + i) * input..][..input]);
            for o in o0..o1 {
                let d = dot4(xs, &w[o * input..][..input]);
                for (i, v) in d.into_iter().enumerate() {
                    y[(r + i) * output + o] = v + b[o];
                }
            }
            r += 4;
        }
        for r in r..rows {
            let xr = &x[r * input..][..input];
            for o in o0..o1 {
                y[r * output + o] = dot(xr, &w[o * input..][..input]) + b[o];
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
mod avx2 {
    use std::arch::x86_64::*;

    use super::BLOCK;

    /// 和 [`super::linear`] 相同；`input` 必須是 8 的倍數。
    ///
    /// 微核心一次算 4 列 x × 2 列 w：8 個累加暫存器，每 8 個數載入 6 次、做 8 次 FMA。
    /// 列數或輸出不足時重複最後一列，算出來的多餘結果丟掉。
    #[target_feature(enable = "avx2,fma")]
    pub fn linear(x: &[f32], w: &[f32], b: &[f32], input: usize, y: &mut [f32]) {
        let output = b.len();
        let rows = x.len() / input;
        assert!(input % 8 == 0 && w.len() == output * input && y.len() == rows * output);
        for o0 in (0..output).step_by(BLOCK) {
            let o1 = (o0 + BLOCK).min(output);
            for r in (0..rows).step_by(4) {
                let xr = [0, 1, 2, 3].map(|i| &x[(r + i).min(rows - 1) * input..][..input]);
                for o in (o0..o1).step_by(2) {
                    let ws = [
                        &w[o * input..][..input],
                        &w[(o + 1).min(o1 - 1) * input..][..input],
                    ];
                    let d = kernel(xr, ws);
                    for i in 0..4.min(rows - r) {
                        y[(r + i) * output + o] = d[i][0] + b[o];
                        if o + 1 < o1 {
                            y[(r + i) * output + o + 1] = d[i][1] + b[o + 1];
                        }
                    }
                }
            }
        }
    }

    #[target_feature(enable = "avx2,fma")]
    fn kernel(x: [&[f32]; 4], w: [&[f32]; 2]) -> [[f32; 2]; 4] {
        let n = w[0].len();
        let mut acc = [[_mm256_setzero_ps(); 2]; 4];
        let mut j = 0;
        while j + 8 <= n {
            // SAFETY: 每個切片長度都是 n，j + 8 <= n，讀取不越界；loadu 不要求對齊。
            unsafe {
                let w0 = _mm256_loadu_ps(w[0].as_ptr().add(j));
                let w1 = _mm256_loadu_ps(w[1].as_ptr().add(j));
                for i in 0..4 {
                    let xi = _mm256_loadu_ps(x[i].as_ptr().add(j));
                    acc[i][0] = _mm256_fmadd_ps(xi, w0, acc[i][0]);
                    acc[i][1] = _mm256_fmadd_ps(xi, w1, acc[i][1]);
                }
            }
            j += 8;
        }
        acc.map(|a| a.map(|v| hsum(v)))
    }

    #[target_feature(enable = "avx2,fma")]
    fn hsum(v: __m256) -> f32 {
        let s = _mm_add_ps(_mm256_castps256_ps128(v), _mm256_extractf128_ps::<1>(v));
        let s = _mm_add_ps(s, _mm_movehl_ps(s, s));
        let s = _mm_add_ss(s, _mm_shuffle_ps::<0b01>(s, s));
        _mm_cvtss_f32(s)
    }
}

/// 一列 w 對 4 列 x 的內積。用 chunks_exact 一起走，迴圈裡沒有邊界檢查，編譯器才會向量化。
#[inline]
fn dot4(xs: [&[f32]; 4], w: &[f32]) -> [f32; 4] {
    let mut acc = [[0.0f32; LANES]; 4];
    let chunks = w
        .chunks_exact(LANES)
        .zip(xs[0].chunks_exact(LANES))
        .zip(xs[1].chunks_exact(LANES))
        .zip(xs[2].chunks_exact(LANES))
        .zip(xs[3].chunks_exact(LANES));
    for ((((w8, a), b), c), d) in chunks {
        for i in 0..LANES {
            acc[0][i] += a[i] * w8[i];
            acc[1][i] += b[i] * w8[i];
            acc[2][i] += c[i] * w8[i];
            acc[3][i] += d[i] * w8[i];
        }
    }
    let tail = w.len() / LANES * LANES;
    let mut out = acc.map(|a| a.iter().sum::<f32>());
    for k in tail..w.len() {
        for (o, x) in out.iter_mut().zip(&xs) {
            *o += x[k] * w[k];
        }
    }
    out
}

/// LayerNorm（eps 1e-5，和 PyTorch 預設相同），原地改寫每一列。
pub fn layer_norm(x: &mut [f32], weight: &[f32], bias: &[f32]) {
    let dim = weight.len();
    for row in x.chunks_exact_mut(dim) {
        let mean = row.iter().sum::<f32>() / dim as f32;
        let var = row.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / dim as f32;
        let inv = 1.0 / (var + 1e-5).sqrt();
        for ((v, w), b) in row.iter_mut().zip(weight).zip(bias) {
            *v = (*v - mean) * inv * w + b;
        }
    }
}

/// `body` 用 AVX2 編譯一份、可攜版一份，執行時選。兩份都是同樣的純量運算，結果逐位元相同，
/// 差別只在編譯器能不能一次做 8 個。
macro_rules! vectorized {
    ($(#[$doc:meta])* fn $name:ident($($arg:ident: $ty:ty),*) $(-> $ret:ty)? $body:block) => {
        $(#[$doc])*
        pub fn $name($($arg: $ty),*) $(-> $ret)? {
            #[inline(always)]
            fn body($($arg: $ty),*) $(-> $ret)? $body
            #[cfg(target_arch = "x86_64")]
            #[target_feature(enable = "avx2")]
            fn avx2($($arg: $ty),*) $(-> $ret)? {
                body($($arg),*)
            }
            #[cfg(target_arch = "x86_64")]
            if is_x86_feature_detected!("avx2") {
                // SAFETY: 上面已確認 CPU 支援 AVX2。
                return unsafe { avx2($($arg),*) };
            }
            body($($arg),*)
        }
    };
}

vectorized! {
    /// GELU：x · Φ(x)，和 PyTorch `F.gelu` 預設一致（不是 tanh 近似）。
    ///
    /// erf 用 Abramowitz & Stegun 7.1.26（誤差 1.5e-7）：erf(z) = 1 − p·exp(−z²)，z ≥ 0。
    /// 代進去整理成 max(x, 0) − |x|/2·p·exp(−x²/2)，沒有相減抵銷，f32 就夠準。
    fn gelu(x: &mut [f32]) {
        for v in x {
            let a = v.abs();
            let t = 1.0 / (1.0 + 0.327_591_1 * std::f32::consts::FRAC_1_SQRT_2 * a);
            let p = t
                * (0.254_829_6
                    + t * (-0.284_496_72
                        + t * (1.421_413_8 + t * (-1.453_152_1 + t * 1.061_405_4))));
            let positive = if *v > 0.0 { *v } else { 0.0 };
            *v = positive - 0.5 * a * p * exp(-0.5 * a * a);
        }
    }
}

/// e^x，相對誤差約 1e-7。沒有分支也不呼叫函式庫，迴圈才能向量化。
/// x 夾在 ±87 之間，超出範圍回傳邊界的值（約 1e-38 或 6e37）。
#[inline(always)]
#[allow(clippy::excessive_precision)]
fn exp(x: f32) -> f32 {
    // x = n·ln2 + r，|r| ≤ ln2/2。加上 1.5·2^23 會把 n 四捨五入到最低的幾個位元。
    const ROUND: f32 = 12_582_912.0;
    let x = if x > -87.0 { x } else { -87.0 };
    let x = if x < 87.0 { x } else { 87.0 };
    let shifted = x * std::f32::consts::LOG2_E + ROUND;
    let n = shifted - ROUND;
    // ln2 拆成兩段，n·ln2 才不會損失精度。
    let r = x - n * 0.693_359_375 + n * 2.121_944_4e-4;
    // Cephes expf 的多項式。
    let p = 1.987_569_1e-4;
    let p = p * r + 1.398_199_9e-3;
    let p = p * r + 8.333_452e-3;
    let p = p * r + 4.166_579_6e-2;
    let p = p * r + 1.666_666_5e-1;
    let p = p * r + 0.5;
    let y = p * r * r + r + 1.0;
    y * f32::from_bits(shifted.to_bits().wrapping_add(127) << 23)
}

/// 最大值；分 [`LANES`] 條累加器才能向量化。
#[inline(always)]
fn max(x: &[f32]) -> f32 {
    let mut acc = [f32::NEG_INFINITY; LANES];
    let chunks = x.chunks_exact(LANES);
    let rest = chunks.remainder();
    for c in chunks {
        for i in 0..LANES {
            acc[i] = if c[i] > acc[i] { c[i] } else { acc[i] };
        }
    }
    acc.iter()
        .chain(rest)
        .copied()
        .fold(f32::NEG_INFINITY, f32::max)
}

/// 每個值換成 exp(v − max)，回傳總和。
#[inline(always)]
fn exp_in_place(x: &mut [f32], max: f32) -> f32 {
    let mut acc = [0.0f32; LANES];
    let mut chunks = x.chunks_exact_mut(LANES);
    for c in &mut chunks {
        for i in 0..LANES {
            c[i] = exp(c[i] - max);
            acc[i] += c[i];
        }
    }
    let mut sum: f32 = acc.iter().sum();
    for v in chunks.into_remainder() {
        *v = exp(*v - max);
        sum += *v;
    }
    sum
}

vectorized! {
    /// 對 `a` 接上 `b` 整串做 softmax，原地改寫。
    fn softmax(a: &mut [f32], b: &mut [f32]) {
        let max = max(a).max(max(b));
        let inv = 1.0 / (exp_in_place(a, max) + exp_in_place(b, max));
        a.iter_mut().for_each(|v| *v *= inv);
        b.iter_mut().for_each(|v| *v *= inv);
    }
}

vectorized! {
    fn log_sum_exp(x: &[f32]) -> f32 {
        let max = max(x);
        let mut acc = [0.0f32; LANES];
        let chunks = x.chunks_exact(LANES);
        let rest = chunks.remainder();
        for c in chunks {
            for i in 0..LANES {
                acc[i] += exp(c[i] - max);
            }
        }
        let sum = acc.iter().sum::<f32>() + rest.iter().map(|v| exp(v - max)).sum::<f32>();
        max + sum.ln()
    }
}

/// 原地 log-softmax。
pub fn log_softmax(x: &mut [f32]) {
    let lse = log_sum_exp(x);
    x.iter_mut().for_each(|v| *v -= lse);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_matches_naive_for_any_shape() {
        // input 19 走可攜版；24 在支援 AVX2 的 CPU 上走手寫 kernel。輸出 5 讓 2 列一組的微核心落單一列。
        for (input, output, rows) in [
            (19, 5, 1),
            (19, 5, 4),
            (19, 5, 6),
            (24, 5, 1),
            (24, 5, 6),
            (24, 33, 9),
        ] {
            check_linear(input, output, rows);
        }
    }

    fn check_linear(input: usize, output: usize, rows: usize) {
        let w: Vec<f32> = (0..input * output)
            .map(|i| ((i * 7 % 13) as f32 - 6.0) / 5.0)
            .collect();
        let b: Vec<f32> = (0..output).map(|i| i as f32 * 0.1).collect();
        {
            let x: Vec<f32> = (0..rows * input)
                .map(|i| ((i * 5 % 11) as f32 - 5.0) / 3.0)
                .collect();
            let mut y = vec![0.0; rows * output];
            linear(&x, &w, &b, input, &mut y);
            for r in 0..rows {
                for o in 0..output {
                    let naive: f32 = (0..input)
                        .map(|k| x[r * input + k] * w[o * input + k])
                        .sum::<f32>()
                        + b[o];
                    assert!(
                        (y[r * output + o] - naive).abs() < 1e-4,
                        "rows={rows} r={r} o={o}"
                    );
                }
            }
        }
    }

    #[test]
    fn exp_is_accurate() {
        for i in -8600..=8600 {
            let x = i as f32 / 100.0;
            let want = (x as f64).exp();
            assert!((exp(x) as f64 / want - 1.0).abs() < 3e-7, "exp({x})");
        }
        assert!(exp(-1000.0) < 1e-37 && exp(f32::NEG_INFINITY) < 1e-37);
    }

    #[test]
    fn gelu_matches_pytorch() {
        // torch.nn.functional.gelu（float64）的值。
        let cases = [
            (0.0, 0.0),
            (0.5, 0.345_731_23),
            (1.0, 0.841_344_8),
            (-1.0, -0.158_655_25),
            (-2.0, -0.045_500_264),
            (3.0, 2.995_950_3),
            (-20.0, 0.0),
            (20.0, 20.0),
            (-0.1, -0.046_017_216),
        ];
        let mut x = cases.map(|(x, _)| x);
        gelu(&mut x);
        for (got, (x, want)) in x.iter().zip(cases) {
            assert!((got - want).abs() < 5e-7, "gelu({x}) = {got}, want {want}");
        }
    }

    #[test]
    fn softmax_spans_both_slices() {
        let (mut a, mut b) = ([1.0, 2.0], [3.0]);
        softmax(&mut a, &mut b);
        let mut want = [1.0, 2.0, 3.0];
        log_softmax(&mut want);
        for (got, want) in a.iter().chain(&b).zip(want) {
            assert!((got - want.exp()).abs() < 1e-6);
        }
    }

    #[test]
    fn log_softmax_normalizes() {
        let mut x = [1.0, 2.0, 3.0];
        log_softmax(&mut x);
        assert!((x.iter().map(|v| v.exp()).sum::<f32>() - 1.0).abs() < 1e-6);
        assert!((log_sum_exp(&[1.0, 2.0, 3.0]) - 3.407_606).abs() < 1e-5);
    }
}

#[cfg(test)]
mod speed {
    use super::*;
    use std::time::Instant;

    /// `cargo test --release -p ime-neural speed -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn linear_throughput() {
        for (rows, input, output) in [
            (80, 256, 768),
            (80, 256, 1024),
            (80, 1024, 256),
            (80, 256, 5157),
            (1, 256, 5157),
        ] {
            let x = vec![0.5f32; rows * input];
            let w = vec![0.25f32; output * input];
            let b = vec![0.0f32; output];
            let mut y = vec![0.0f32; rows * output];
            let t = Instant::now();
            let reps = 20;
            for _ in 0..reps {
                linear(std::hint::black_box(&x), &w, &b, input, &mut y);
            }
            let s = t.elapsed().as_secs_f64() / reps as f64;
            println!(
                "{rows}×{input}→{output}: {:.2} ms, {:.1} GMAC/s",
                s * 1e3,
                (rows * input * output) as f64 / s / 1e9
            );
        }
    }
}
