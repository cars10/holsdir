//! Token-bucket rate limiter. The rate can change at any time; 0 means unlimited.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::time::Instant;

pub struct Bucket {
    /// Bytes per second; 0 = unlimited.
    rate: AtomicU64,
    /// Available tokens (may go negative: callers then sleep off the debt) and last refill.
    state: Mutex<(f64, Instant)>,
}

impl Bucket {
    pub fn new(rate: u64) -> Self {
        Self {
            rate: AtomicU64::new(rate),
            state: Mutex::new((0.0, Instant::now())),
        }
    }

    pub fn set_rate(&self, rate: u64) {
        self.rate.store(rate, Ordering::Relaxed);
    }

    pub fn rate(&self) -> u64 {
        self.rate.load(Ordering::Relaxed)
    }

    /// Takes `n` bytes worth of tokens, sleeping if the bucket is in debt.
    pub async fn acquire(&self, n: usize) {
        let rate = self.rate() as f64;
        if rate == 0.0 {
            return;
        }
        let wait = {
            let mut s = self.state.lock().unwrap();
            let now = Instant::now();
            // Allow at most a quarter second of burst so limits feel immediate.
            let burst = rate / 4.0;
            s.0 = (s.0 + now.duration_since(s.1).as_secs_f64() * rate).min(burst);
            s.1 = now;
            s.0 -= n as f64;
            if s.0 < 0.0 { -s.0 / rate } else { 0.0 }
        };
        if wait > 0.0 {
            tokio::time::sleep(Duration::from_secs_f64(wait.min(5.0))).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn limits_throughput() {
        let b = Bucket::new(100_000);
        let start = tokio::time::Instant::now();
        for _ in 0..50 {
            b.acquire(10_000).await; // 500 KB total at 100 KB/s
        }
        let secs = start.elapsed().as_secs_f64();
        assert!((4.5..5.5).contains(&secs), "took {secs}s");
    }

    #[tokio::test(start_paused = true)]
    async fn unlimited_never_waits() {
        let b = Bucket::new(0);
        let start = tokio::time::Instant::now();
        b.acquire(1 << 30).await;
        assert_eq!(start.elapsed(), Duration::ZERO);
    }
}
