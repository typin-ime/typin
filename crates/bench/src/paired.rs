//! 逐句配對的顯著性檢定：同一批句子由兩個引擎各打一次，差距有多可信。

use crate::run::percentile;

/// bootstrap 重抽的次數。
pub const RESAMPLES: usize = 10_000;

/// 固定的亂數種子：同樣的兩份結果每次都得到同樣的區間。
const SEED: u64 = 0x5EED_0054;

/// 配對檢定的結果。差距都是「後者 − 前者」的首選正確率（0–1）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PairedTest {
    pub difference: f64,
    /// 差距的 bootstrap 95% 信賴區間（百分位法）。
    pub ci_low: f64,
    pub ci_high: f64,
    /// McNemar 精確檢定（雙尾）的 p 值。
    pub p_value: f64,
}

/// 比較同一批 `sentences` 句的兩次結果：`fixed` 句前者錯、後者對，`broken` 句前者對、後者錯。
///
/// 兩邊都對或都錯的句子對差距沒有貢獻，所以只需要這三個數字。
pub fn paired_test(sentences: usize, fixed: usize, broken: usize) -> PairedTest {
    assert!(
        fixed + broken <= sentences,
        "more discordant pairs than pairs"
    );
    let (ci_low, ci_high) = bootstrap_interval(sentences, fixed, broken);
    PairedTest {
        difference: mean_difference(sentences, fixed, broken),
        ci_low,
        ci_high,
        p_value: mcnemar_exact(fixed, broken),
    }
}

fn mean_difference(sentences: usize, fixed: usize, broken: usize) -> f64 {
    if sentences == 0 {
        return 0.0;
    }
    (fixed as f64 - broken as f64) / sentences as f64
}

/// McNemar 精確檢定：兩者一樣好的話，不一致的句子落在哪一邊像擲硬幣，
/// p 值是二項分布 B(n, 1/2) 兩尾的機率。句數少（黃金集）時也成立，不必靠卡方近似。
fn mcnemar_exact(fixed: usize, broken: usize) -> f64 {
    let n = fixed + broken;
    let smaller = fixed.min(broken);
    // 尾端最大的一項 C(n, smaller) / 2^n；取對數以免 n 大時溢位。
    let ln_largest = (0..smaller)
        .map(|k| ((n - k) as f64 / (k + 1) as f64).ln())
        .sum::<f64>()
        - n as f64 * std::f64::consts::LN_2;
    // 其餘各項相對於最大項的比例：C(n, k−1) = C(n, k) × k / (n − k + 1)。
    let mut term = 1.0;
    let mut tail = 1.0;
    for k in (1..=smaller).rev() {
        term *= k as f64 / (n - k + 1) as f64;
        tail += term;
    }
    (2.0 * ln_largest.exp() * tail).min(1.0)
}

/// 以句子為單位重抽 [`RESAMPLES`] 次，取差距的 2.5 與 97.5 百分位數。
fn bootstrap_interval(sentences: usize, fixed: usize, broken: usize) -> (f64, f64) {
    let mut rng = SplitMix64(SEED);
    let mut differences: Vec<f64> = (0..RESAMPLES)
        .map(|_| {
            let (mut f, mut b) = (0, 0);
            for _ in 0..sentences {
                // 句子的順序不影響結果：前 `fixed` 句當作改對，接著 `broken` 句當作改錯。
                let i = rng.below(sentences);
                if i < fixed {
                    f += 1;
                } else if i < fixed + broken {
                    b += 1;
                }
            }
            mean_difference(sentences, f, b)
        })
        .collect();
    differences.sort_by(f64::total_cmp);
    (
        percentile(&differences, 0.025),
        percentile(&differences, 0.975),
    )
}

/// SplitMix64 亂數產生器；重抽不需要密碼學強度，不為此多一個相依套件。
struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// 0 到 `n` − 1 的均勻亂數。
    fn below(&mut self, n: usize) -> usize {
        ((u128::from(self.next()) * n as u128) >> 64) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(got: f64, want: f64, tolerance: f64) {
        assert!((got - want).abs() <= tolerance, "got {got}, want {want}");
    }

    #[test]
    fn mcnemar_matches_exact_binomial() {
        // 2 × (C(10,0) + C(10,1)) / 2^10 = 22/1024
        close(paired_test(50, 9, 1).p_value, 22.0 / 1024.0, 1e-12);
        close(paired_test(50, 1, 9).p_value, 22.0 / 1024.0, 1e-12);
        // 差不多一樣多，或完全沒有不一致的句子：沒有證據說兩者不同。
        close(paired_test(50, 5, 5).p_value, 1.0, 1e-12);
        close(paired_test(50, 0, 0).p_value, 1.0, 1e-12);
    }

    #[test]
    fn mcnemar_handles_large_counts() {
        // 參考值以 Python 的 fractions 精確計算。
        close(
            paired_test(686, 360, 326).p_value,
            0.207_656_531_216_019_96,
            1e-9,
        );
        let tiny = paired_test(2_500, 2_000, 500).p_value;
        assert!((0.0..1e-100).contains(&tiny), "{tiny}");
    }

    #[test]
    fn bootstrap_interval_matches_normal_approximation() {
        // 1000 句、改對 80、改錯 30：差距 5 個百分點，標準誤 sqrt(110/1000 − 0.05²)/sqrt(1000) = 1.037 個百分點。
        let c = paired_test(1_000, 80, 30);
        close(c.difference, 0.05, 1e-12);
        close(c.ci_low, 0.05 - 1.96 * 0.010_37, 0.002);
        close(c.ci_high, 0.05 + 1.96 * 0.010_37, 0.002);
    }

    #[test]
    fn same_input_gives_same_interval() {
        assert_eq!(paired_test(200, 20, 8), paired_test(200, 20, 8));
    }

    #[test]
    fn identical_results_have_zero_width_interval() {
        let c = paired_test(100, 0, 0);
        assert_eq!((c.difference, c.ci_low, c.ci_high), (0.0, 0.0, 0.0));
    }
}
