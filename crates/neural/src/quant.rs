//! INT8 矩陣乘法（ADR 0005）。
//!
//! 權重每一列各自對稱量化成 int8（scale = 該列最大絕對值 / 127），輸入每一列也在乘之前各自量化。
//! 內積用 int32 累加，最後乘回兩邊的 scale。權重只有 f32 的四分之一大，從記憶體讀得快。
//!
//! 三條路徑，整數內積完全相同，所以結果逐位元一致：
//! - CPU 支援 AVX-VNNI：權重打包成 [`vnni`] 的排法，`vpdpbusd` 一個指令做 32 個乘加。
//! - 只支援 AVX2：列優先排法，權重擴成 int16 用 `madd`。
//! - 其他：純量。

/// 每列對稱量化成 int8 的矩陣（rows × cols）。
pub struct QMatrix {
    /// 列優先；`packed` 有值時改存 [`vnni`] 的打包排法。
    q: Vec<i8>,
    scale: Vec<f32>,
    rows: usize,
    cols: usize,
    packed: Option<Packed>,
}

/// 打包排法另外需要的資料，長度補到整組輸出。
struct Packed {
    /// 128 × 該列權重總和，扣掉輸入平移 128 多算的部分。
    corr: Vec<i32>,
    /// 補齊的列 scale 為 1。
    scale: Vec<f32>,
}

/// AVX2 路徑權重一次取幾列：`BLOCK × cols` 個 int8 要放得進 L2 快取。
const BLOCK: usize = 64;

impl QMatrix {
    /// 量化並選擇這顆 CPU 最快的排法。
    pub fn quantize(m: &[f32], cols: usize) -> QMatrix {
        let mut q = QMatrix::row_major(m, cols);
        #[cfg(target_arch = "x86_64")]
        if vnni::available(cols) {
            q.pack();
        }
        q
    }

    /// 只用列優先排法（AVX2 或純量路徑）。
    pub(crate) fn row_major(m: &[f32], cols: usize) -> QMatrix {
        let mut q = Vec::with_capacity(m.len());
        let scale: Vec<f32> = m
            .chunks_exact(cols)
            .map(|row| quantize_row(row, &mut q))
            .collect();
        QMatrix {
            q,
            rows: scale.len(),
            scale,
            cols,
            packed: None,
        }
    }

    /// 改成 AVX-VNNI 的打包排法。呼叫端要先確認 [`vnni::available`]。
    #[cfg(target_arch = "x86_64")]
    pub(crate) fn pack(&mut self) {
        let (rows, cols) = (self.rows, self.cols);
        let padded = rows.div_ceil(vnni::GROUP) * vnni::GROUP;
        let mut q = vec![0i8; padded * cols];
        let mut corr = vec![0i32; padded];
        for o in 0..rows {
            let row = &self.q[o * cols..][..cols];
            for (k, &w) in row.iter().enumerate() {
                q[vnni::index(o, k, cols)] = w;
            }
            corr[o] = 128 * row.iter().map(|&w| w as i32).sum::<i32>();
        }
        let mut scale = self.scale.clone();
        scale.resize(padded, 1.0);
        self.q = q;
        self.packed = Some(Packed { corr, scale });
    }

    /// 佔多少位元組。
    pub fn bytes(&self) -> usize {
        let packed = self
            .packed
            .as_ref()
            .map_or(0, |p| p.corr.len() * 4 + p.scale.len() * 4);
        self.q.len() + self.scale.len() * 4 + packed
    }

    /// 第 `o` 列第 `k` 個權重。
    fn weight(&self, o: usize, k: usize) -> i8 {
        match self.packed {
            #[cfg(target_arch = "x86_64")]
            Some(_) => self.q[vnni::index(o, k, self.cols)],
            _ => self.q[o * self.cols + k],
        }
    }

    /// 一列 x 對第 `o` 列的內積，和 [`QMatrix::linear`] 同樣量化 x（結果逐位元相同）。
    pub fn dot(&self, x: &[f32], o: usize) -> f32 {
        let mut xq = Vec::with_capacity(x.len());
        let xs = quantize_row(x, &mut xq);
        let acc: i32 = xq
            .iter()
            .enumerate()
            .map(|(k, &a)| a as i32 * self.weight(o, k) as i32)
            .sum();
        acc as f32 * xs * self.scale[o]
    }

    /// `y[r] = W · x[r] + b`，和 [`crate::math::linear`] 相同的排法。
    pub fn linear(&self, x: &[f32], b: &[f32], y: &mut [f32]) {
        let (input, output) = (self.cols, self.rows);
        let rows = x.len() / input;
        assert!(b.len() == output && y.len() == rows * output);
        let mut xq8 = Vec::with_capacity(x.len());
        let xs: Vec<f32> = x
            .chunks_exact(input)
            .map(|r| quantize_row(r, &mut xq8))
            .collect();

        #[cfg(target_arch = "x86_64")]
        if let Some(p) = &self.packed {
            // SAFETY: 只有 vnni::available 為真時才會打包，CPU 支援 AVX2 與 AVX-VNNI。
            unsafe { vnni::linear(&xq8, &xs, self, p, b, y) };
            return;
        }
        // 輸入擴成 int16，乘的時候不必每次再擴。
        let xq: Vec<i16> = xq8.iter().map(|&v| v as i16).collect();
        #[cfg(target_arch = "x86_64")]
        if input % 16 == 0 && is_x86_feature_detected!("avx2") {
            // SAFETY: 上面已確認 CPU 支援 AVX2。
            unsafe { avx2::linear(&xq, &xs, self, b, y) };
            return;
        }
        for r in 0..rows {
            let xr = &xq[r * input..][..input];
            for o in 0..output {
                let wr = &self.q[o * input..][..input];
                let acc: i32 = xr.iter().zip(wr).map(|(&a, &w)| a as i32 * w as i32).sum();
                y[r * output + o] = acc as f32 * xs[r] * self.scale[o] + b[o];
            }
        }
    }
}

/// 把一列量化後附加到 `out`，回傳 scale。全是 0 的列 scale 為 1。
fn quantize_row(row: &[f32], out: &mut Vec<i8>) -> f32 {
    let max = row.iter().fold(0.0f32, |m, v| m.max(v.abs()));
    let scale = if max > 0.0 { max / 127.0 } else { 1.0 };
    out.extend(
        row.iter()
            .map(|v| (v / scale).round().clamp(-127.0, 127.0) as i8),
    );
    scale
}

/// AVX-VNNI 路徑。
///
/// `vpdpbusd` 把 4 個 u8 × 4 個 i8 的乘積加進一個 i32，256 位元一次 8 個 i32、32 個乘加。
/// 輸入是有號的，所以先加 128 變成 u8，最後扣掉 128 × Σw；整數運算沒有誤差，和 `madd` 路徑相同。
///
/// 權重以 [`GROUP`] = 24 個輸出為一組，每 4 個輸入為一格：一格是 3 個向量，每個向量 8 個輸出
/// 各 4 個權重。這樣累加器每個 lane 就是一個輸出，不必水平加總，收尾也能 8 個一起做。
/// 一次算 4 列輸入 × 24 個輸出，12 個累加器蓋掉指令 5 個 cycle 的延遲，剛好用滿 16 個暫存器。
#[cfg(target_arch = "x86_64")]
mod vnni {
    use std::arch::x86_64::*;

    use super::{Packed, QMatrix};

    const LANES: usize = 8;
    const VECTORS: usize = 3;
    pub const GROUP: usize = LANES * VECTORS;
    /// 一格（一組輸出 × 4 個輸入）的位元組數。
    const CELL: usize = GROUP * 4;

    /// CPU 支援 AVX2 與 AVX-VNNI，且 `cols` 是 4 的倍數。
    pub fn available(cols: usize) -> bool {
        cols % 4 == 0 && is_x86_feature_detected!("avx2") && has_avx_vnni()
    }

    /// AVX-VNNI 是 CPUID leaf 7 subleaf 1 的 EAX bit 4。`is_x86_feature_detected!("avxvnni")`
    /// 要 Rust 1.89，這裡自己查以維持 MSRV 1.85；它用 VEX 編碼的 ymm，作業系統的支援已由 AVX2 確認。
    // 新版 Rust 的 __cpuid 是安全函式，1.85 還要 unsafe。
    #[allow(unused_unsafe)]
    fn has_avx_vnni() -> bool {
        // SAFETY: x86_64 一定有 CPUID；leaf 7 不存在時各暫存器回傳 0。
        let max = unsafe { __cpuid(0) }.eax;
        max >= 7 && unsafe { __cpuid_count(7, 1) }.eax & (1 << 4) != 0
    }

    /// `acc += Σ x(u8) × w(i8)`，每 4 個一組加進一個 i32 lane。intrinsic 要 Rust 1.89，
    /// 所以用 inline asm；`{vex}` 選 AVX-VNNI 的 VEX 編碼（不是 AVX-512 的 EVEX）。
    ///
    /// # Safety
    /// CPU 必須支援 AVX-VNNI（[`available`]）。
    #[target_feature(enable = "avx2")]
    #[inline]
    unsafe fn dpbusd(acc: __m256i, x: __m256i, w: __m256i) -> __m256i {
        let mut acc = acc;
        // SAFETY: 呼叫端保證 CPU 支援 AVX-VNNI；指令只動這三個暫存器。
        unsafe {
            std::arch::asm!(
                "{{vex}} vpdpbusd {acc}, {x}, {w}",
                acc = inout(ymm_reg) acc,
                x = in(ymm_reg) x,
                w = in(ymm_reg) w,
                options(pure, nomem, nostack, preserves_flags),
            );
        }
        acc
    }

    /// 第 `o` 列第 `k` 個權重在打包排法裡的位置。
    pub fn index(o: usize, k: usize, cols: usize) -> usize {
        let (group, vector, lane) = (o / GROUP, o % GROUP / LANES, o % LANES);
        ((group * (cols / 4) + k / 4) * VECTORS + vector) * 32 + lane * 4 + k % 4
    }

    /// # Safety
    /// CPU 必須支援 AVX2 與 AVX-VNNI（[`available`]）。
    #[target_feature(enable = "avx2")]
    pub unsafe fn linear(xq: &[i8], xs: &[f32], w: &QMatrix, p: &Packed, b: &[f32], y: &mut [f32]) {
        let (input, output) = (w.cols, w.rows);
        let rows = xs.len();
        let cells = input / 4;
        let xu: Vec<u8> = xq.iter().map(|&v| (v as i16 + 128) as u8).collect();
        for g in 0..output.div_ceil(GROUP) {
            let wg = &w.q[g * cells * CELL..][..cells * CELL];
            for r in (0..rows).step_by(4) {
                let rs = [0, 1, 2, 3].map(|i| (r + i).min(rows - 1));
                // SAFETY: 呼叫端保證 CPU 支援 AVX-VNNI。
                let acc = unsafe { tile(rs.map(|i| &xu[i * input..][..input]), wg) };
                for (i, &ri) in rs.iter().enumerate().take(rows - r) {
                    for (v, &a) in acc[i].iter().enumerate() {
                        let o = g * GROUP + v * LANES;
                        if o >= output {
                            break;
                        }
                        // SAFETY: corr 與 scale 補到整組，o + 8 不越界；y 與 b 只在 o + 8 <= output 時整段讀寫。
                        unsafe {
                            let corr = _mm256_loadu_si256(p.corr.as_ptr().add(o).cast());
                            let f = _mm256_cvtepi32_ps(_mm256_sub_epi32(a, corr));
                            let f = _mm256_mul_ps(f, _mm256_set1_ps(xs[ri]));
                            let f = _mm256_mul_ps(f, _mm256_loadu_ps(p.scale.as_ptr().add(o)));
                            let out = &mut y[(r + i) * output + o..];
                            if o + LANES <= output {
                                let f = _mm256_add_ps(f, _mm256_loadu_ps(b.as_ptr().add(o)));
                                _mm256_storeu_ps(out.as_mut_ptr(), f);
                            } else {
                                let mut t = [0.0f32; LANES];
                                _mm256_storeu_ps(t.as_mut_ptr(), f);
                                for l in 0..output - o {
                                    out[l] = t[l] + b[o + l];
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// 4 列輸入（加過 128 的 u8）× 一組 24 個輸出的整數內積，每個 lane 一個輸出。
    ///
    /// # Safety
    /// CPU 必須支援 AVX-VNNI（[`available`]）。
    #[target_feature(enable = "avx2")]
    unsafe fn tile(x: [&[u8]; 4], w: &[i8]) -> [[__m256i; VECTORS]; 4] {
        let cells = x[0].len() / 4;
        assert!(w.len() == cells * CELL && x.iter().all(|r| r.len() == cells * 4));
        let mut acc = [[_mm256_setzero_si256(); VECTORS]; 4];
        for c in 0..cells {
            // SAFETY: 上面已確認 w 有 cells 格、每列 x 有 cells × 4 個值，讀取不越界；loadu 不要求對齊；
            // 呼叫端保證 CPU 支援 AVX-VNNI。
            unsafe {
                let base = w.as_ptr().add(c * CELL);
                let wv = [0, 1, 2].map(|v| _mm256_loadu_si256(base.add(v * 32).cast()));
                for i in 0..4 {
                    let four = x[i].as_ptr().add(c * 4).cast::<i32>().read_unaligned();
                    let xb = _mm256_set1_epi32(four);
                    for v in 0..VECTORS {
                        acc[i][v] = dpbusd(acc[i][v], xb, wv[v]);
                    }
                }
            }
        }
        acc
    }
}

#[cfg(target_arch = "x86_64")]
mod avx2 {
    use std::arch::x86_64::*;

    use super::{BLOCK, QMatrix};

    /// 微核心一次算 4 列 x × 2 列 w：權重 16 個 int8 擴成 int16，`madd` 一次做 16 個乘加。
    /// 列數或輸出不足時重複最後一列，多算的結果丟掉。`cols` 必須是 16 的倍數。
    #[target_feature(enable = "avx2")]
    pub fn linear(xq: &[i16], xs: &[f32], w: &QMatrix, b: &[f32], y: &mut [f32]) {
        let (input, output) = (w.cols, w.rows);
        let rows = xs.len();
        assert!(input % 16 == 0 && xq.len() == rows * input);
        for o0 in (0..output).step_by(BLOCK) {
            let o1 = (o0 + BLOCK).min(output);
            for r in (0..rows).step_by(4) {
                let rs = [0, 1, 2, 3].map(|i| (r + i).min(rows - 1));
                let xr = rs.map(|i| &xq[i * input..][..input]);
                for o in (o0..o1).step_by(2) {
                    let os = [o, (o + 1).min(o1 - 1)];
                    let wr = os.map(|i| &w.q[i * input..][..input]);
                    let acc = kernel(xr, wr);
                    for i in 0..4.min(rows - r) {
                        for (k, &oo) in os.iter().enumerate().take(o1 - o) {
                            y[(r + i) * output + oo] =
                                acc[i][k] as f32 * xs[rs[i]] * w.scale[oo] + b[oo];
                        }
                    }
                }
            }
        }
    }

    #[target_feature(enable = "avx2")]
    fn kernel(x: [&[i16]; 4], w: [&[i8]; 2]) -> [[i32; 2]; 4] {
        let n = w[0].len();
        let mut acc = [[_mm256_setzero_si256(); 2]; 4];
        let mut j = 0;
        while j + 16 <= n {
            // SAFETY: 每個切片長度都是 n，j + 16 <= n，讀取不越界；loadu 不要求對齊。
            unsafe {
                let w0 = _mm256_cvtepi8_epi16(_mm_loadu_si128(w[0].as_ptr().add(j).cast()));
                let w1 = _mm256_cvtepi8_epi16(_mm_loadu_si128(w[1].as_ptr().add(j).cast()));
                for i in 0..4 {
                    let xi = _mm256_loadu_si256(x[i].as_ptr().add(j).cast());
                    acc[i][0] = _mm256_add_epi32(acc[i][0], _mm256_madd_epi16(xi, w0));
                    acc[i][1] = _mm256_add_epi32(acc[i][1], _mm256_madd_epi16(xi, w1));
                }
            }
            j += 16;
        }
        acc.map(|a| a.map(|v| hsum(v)))
    }

    #[target_feature(enable = "avx2")]
    fn hsum(v: __m256i) -> i32 {
        let s = _mm_add_epi32(_mm256_castsi256_si128(v), _mm256_extracti128_si256::<1>(v));
        let s = _mm_add_epi32(s, _mm_shuffle_epi32::<0b01_00_11_10>(s));
        let s = _mm_add_epi32(s, _mm_shuffle_epi32::<0b10_11_00_01>(s));
        _mm_cvtsi128_si32(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::linear;

    fn matrix(n: usize, seed: usize) -> Vec<f32> {
        (0..n)
            .map(|i| (((i * 7919 + seed * 104_729) % 2001) as f32 - 1000.0) / 700.0)
            .collect()
    }

    #[test]
    fn int8_linear_is_close_to_f32() {
        // cols 32 在支援 AVX2 的 CPU 上走手寫 kernel，24 走可攜版；輸出 5 讓 2 列一組落單。
        for (input, output, rows) in [(32, 5, 1), (32, 5, 6), (32, 70, 9), (24, 5, 3)] {
            let w = matrix(input * output, 1);
            let x = matrix(input * rows, 2);
            let b: Vec<f32> = (0..output).map(|i| i as f32 * 0.1).collect();
            let mut want = vec![0.0; rows * output];
            linear(&x, &w, &b, input, &mut want);
            let mut got = vec![0.0; rows * output];
            QMatrix::quantize(&w, input).linear(&x, &b, &mut got);
            let scale = want.iter().fold(0.0f32, |m, v| m.max(v.abs()));
            for (g, w) in got.iter().zip(&want) {
                assert!(
                    (g - w).abs() < 0.02 * scale,
                    "{input}×{output}×{rows}: {g} vs {w}"
                );
            }
        }
    }

    /// 打包的 AVX-VNNI 路徑和列優先路徑逐位元相同，dot 也一樣。
    /// 輸出 5、30、70 讓最後一組只有部分輸出；列數 1、6、9 讓 4 列一組落單；cols 20 不是 16 的倍數。
    #[test]
    #[cfg(target_arch = "x86_64")]
    fn vnni_matches_row_major_exactly() {
        for (input, output, rows) in [(32, 5, 1), (32, 30, 6), (256, 70, 9), (20, 24, 4)] {
            if !vnni::available(input) {
                eprintln!("這顆 CPU 不支援 AVX-VNNI，略過");
                return;
            }
            let w = matrix(input * output, 3);
            let x = matrix(input * rows, 4);
            let b: Vec<f32> = (0..output).map(|i| i as f32 * 0.1 - 1.0).collect();
            let plain = QMatrix::row_major(&w, input);
            let mut packed = QMatrix::row_major(&w, input);
            packed.pack();
            let (mut want, mut got) = (vec![0.0; rows * output], vec![0.0; rows * output]);
            plain.linear(&x, &b, &mut want);
            packed.linear(&x, &b, &mut got);
            assert_eq!(got, want, "{input}×{output}×{rows}");
            for o in 0..output {
                assert_eq!(packed.dot(&x[..input], o), plain.dot(&x[..input], o));
            }
        }
    }

    /// 打字時每次約 11 個字。`cargo test --release -p ime-neural int8_throughput -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn int8_throughput() {
        crate::prefer_speed();
        for (input, output) in [(256, 768), (256, 1024), (1024, 256), (256, 5157)] {
            let rows = 11;
            let m = QMatrix::quantize(&matrix(input * output, 1), input);
            let x = matrix(input * rows, 2);
            let b = vec![0.0; output];
            let mut y = vec![0.0; rows * output];
            let reps = 2000;
            let t = std::time::Instant::now();
            for _ in 0..reps {
                m.linear(std::hint::black_box(&x), &b, &mut y);
            }
            let s = t.elapsed().as_secs_f64() / reps as f64;
            println!(
                "{rows}×{input}→{output}（{}）: {:.4} ms, {:.1} GMAC/s",
                if m.packed.is_some() {
                    "VNNI"
                } else {
                    "AVX2／純量"
                },
                s * 1e3,
                (rows * input * output) as f64 / s / 1e9
            );
        }
    }

    #[test]
    fn zero_rows_quantize_without_dividing_by_zero() {
        let m = QMatrix::quantize(&[0.0; 32], 16);
        let mut y = [9.0; 2];
        m.linear(&[0.0; 16], &[0.5, -0.5], &mut y);
        assert_eq!(y, [0.5, -0.5]);
    }
}
