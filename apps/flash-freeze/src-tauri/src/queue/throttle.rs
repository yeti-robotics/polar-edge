//! A shared bandwidth limit for uploads, for crowded venue wifi. Every upload
//! asks for permission before sending each piece; with no limit set it never
//! waits. The limit can change while uploads run.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use tokio::sync::Mutex;

/// How far ahead of schedule a sender may get, so short bursts are not chopped up.
const BURST: Duration = Duration::from_millis(250);

#[derive(Debug)]
pub struct Throttle {
    /// Bytes per second; 0 means no limit.
    rate: AtomicU64,
    next_free: Mutex<Option<Instant>>,
}

impl Default for Throttle {
    fn default() -> Self {
        Self::new(0)
    }
}

impl Throttle {
    pub fn new(bytes_per_sec: u64) -> Self {
        Self { rate: AtomicU64::new(bytes_per_sec), next_free: Mutex::new(None) }
    }

    pub fn set_rate(&self, bytes_per_sec: u64) {
        self.rate.store(bytes_per_sec, Ordering::Relaxed);
    }

    pub fn rate(&self) -> u64 {
        self.rate.load(Ordering::Relaxed)
    }

    /// Wait until `n` more bytes may be sent.
    pub async fn take(&self, n: usize) {
        let rate = self.rate();
        if rate == 0 || n == 0 {
            return;
        }
        let cost = Duration::from_secs_f64(n as f64 / rate as f64);
        let wait_until = {
            let mut next = self.next_free.lock().await;
            let now = Instant::now();
            let floor = now.checked_sub(BURST).unwrap_or(now);
            let start = next.map_or(now, |t| t.max(floor));
            *next = Some(start + cost);
            start
        };
        if wait_until > Instant::now() {
            tokio::time::sleep_until(wait_until.into()).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unlimited_never_waits() {
        let t = Throttle::new(0);
        let started = Instant::now();
        for _ in 0..1000 {
            t.take(1 << 20).await;
        }
        assert!(started.elapsed() < Duration::from_millis(50));
    }

    #[tokio::test]
    async fn limits_throughput() {
        // 1 MB/s, send 600 KB in 64 KB pieces: about 0.6 s minus the burst allowance.
        let t = Throttle::new(1_000_000);
        let started = Instant::now();
        for _ in 0..10 {
            t.take(60_000).await;
        }
        let took = started.elapsed();
        assert!(took >= Duration::from_millis(250), "too fast: {took:?}");
        assert!(took < Duration::from_millis(1500), "too slow: {took:?}");
    }
}
