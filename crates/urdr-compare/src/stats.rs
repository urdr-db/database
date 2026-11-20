//! Percentiles of timings.

use std::time::Duration;

/// The `p` quantile (0 to 1) of `samples` in milliseconds, by the
/// nearest-rank method on the sorted samples; 0 for no samples.
#[must_use]
pub fn percentile_ms(samples: &[Duration], p: f64) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut v = samples.to_vec();
    v.sort();
    let i = ((v.len() as f64 - 1.0) * p.clamp(0.0, 1.0)).round() as usize;
    v[i].as_secs_f64() * 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles() {
        let s: Vec<Duration> = (1..=100).map(Duration::from_millis).collect();
        assert!((percentile_ms(&s, 0.5) - 51.0).abs() < 1e-9);
        assert!((percentile_ms(&s, 0.99) - 99.0).abs() < 1e-9);
        assert!((percentile_ms(&s, 1.0) - 100.0).abs() < 1e-9);
        assert!(percentile_ms(&[], 0.5).abs() < 1e-9);
    }
}
