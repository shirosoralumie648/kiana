//! Statistical estimators for independently scored evaluation trials.

use std::collections::HashSet;
use std::hash::Hash;

use serde::{Deserialize, Serialize};

/// Probability of at least one pass in `k` draws without replacement: `1 - C(n-c,k)/C(n,k)`.
/// Returns `None` when there are too few scored trials or the counts are invalid.
pub fn pass_at_k(n: usize, c: usize, k: usize) -> Option<f64> {
    if c > n || k == 0 || k > n {
        return None;
    }
    if k > n - c {
        return Some(1.0);
    }
    // Summing log(1 - p) preserves small success rates. Swapping k and c
    // gives the same no-hit probability and takes fewer steps when c < k.
    let draws = k.min(c);
    let passes = k.max(c);
    let log_no_hit: f64 = (0..draws)
        .map(|draw| (-(passes as f64) / (n - draw) as f64).ln_1p())
        .sum();
    Some(if c == 0 { 0.0 } else { -log_no_hit.exp_m1() })
}

/// Probability that every draw passes in `k` draws without replacement: `C(c,k)/C(n,k)`.
/// Returns `None` when there are too few scored trials or the counts are invalid.
pub fn pass_pow_k(n: usize, c: usize, k: usize) -> Option<f64> {
    if c > n || k == 0 || k > n {
        return None;
    }
    if k > c {
        return Some(0.0);
    }
    // All draws pass exactly when they avoid every failure.
    let draws = k.min(n - c);
    let failures = k.max(n - c);
    Some(
        (0..draws)
            .map(|draw| (n - draw - failures) as f64 / (n - draw) as f64)
            .product(),
    )
}

/// Two-sided 95% Wilson score bounds for a binomial proportion.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct WilsonInterval {
    pub lower: f64,
    pub upper: f64,
}

/// Returns `None` if no observation was scored or `successes > trials`.
pub fn wilson_95(successes: usize, trials: usize) -> Option<WilsonInterval> {
    if trials == 0 || successes > trials {
        return None;
    }
    const Z_95: f64 = 1.959_963_984_540_054;
    let n = trials as f64;
    let p = successes as f64 / n;
    let z2 = Z_95.powi(2);
    let scale = 1.0 + z2 / n;
    let center = p + z2 / (2.0 * n);
    let radius = Z_95 * (p * (1.0 - p) / n + z2 / (4.0 * n * n)).sqrt();
    Some(WilsonInterval {
        lower: if successes == 0 {
            0.0
        } else {
            ((center - radius) / scale).clamp(0.0, 1.0)
        },
        upper: if successes == trials {
            1.0
        } else {
            ((center + radius) / scale).clamp(0.0, 1.0)
        },
    })
}

/// Exact set recall. Equality includes every field of a supplied identity.
/// Repeated observations do not increase recall. An empty truth set has no recall denominator.
pub fn exact_recall<T: Eq + Hash>(expected: &[T], observed: &[T]) -> Option<f64> {
    let expected: HashSet<_> = expected.iter().collect();
    let observed: HashSet<_> = observed.iter().collect();
    (!expected.is_empty())
        .then(|| expected.intersection(&observed).count() as f64 / expected.len() as f64)
}
