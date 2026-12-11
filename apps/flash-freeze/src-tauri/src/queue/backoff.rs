//! Retry delays: exponential with jitter, capped, following Google's advice
//! for Drive (`min(2^n + random ms, maximum_backoff)`).

use std::time::Duration;

use rand::Rng;

/// The longest wait between retries. Event wifi comes back; keep trying.
pub const MAX_BACKOFF: Duration = Duration::from_secs(64);

/// Delay before retry number `attempt` (1 = first retry), without jitter.
pub fn base_delay(attempt: u32) -> Duration {
    let secs = 1u64.checked_shl(attempt.saturating_sub(1).min(16)).unwrap_or(u64::MAX);
    Duration::from_secs(secs).min(MAX_BACKOFF)
}

/// Delay with up to one second of random jitter, still capped.
pub fn delay(attempt: u32) -> Duration {
    let jitter = Duration::from_millis(rand::thread_rng().gen_range(0..1000));
    (base_delay(attempt) + jitter).min(MAX_BACKOFF)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doubles_then_caps() {
        let secs: Vec<u64> = (1..=9).map(|n| base_delay(n).as_secs()).collect();
        assert_eq!(secs, [1, 2, 4, 8, 16, 32, 64, 64, 64]);
        assert_eq!(base_delay(1000), MAX_BACKOFF, "no overflow on huge attempt counts");
    }

    #[test]
    fn jitter_stays_in_bounds() {
        for n in 1..12 {
            let d = delay(n);
            assert!(d >= base_delay(n).min(MAX_BACKOFF) && d <= MAX_BACKOFF, "{n}: {d:?}");
        }
    }
}
