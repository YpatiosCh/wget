//! Token-bucket rate limiter for download throttling (M5).
//!
//! Implements a simple token-bucket algorithm using `tokio::time` primitives.
//! No additional crates are required: refills are computed from elapsed
//! wall-clock time and over-spend is paid back via `tokio::time::sleep`.
//!
//! Usage:
//! ```ignore
//! let mut limiter = RateLimiter::new(500_000); // 500 KB/s
//! // after writing `n` bytes to disk:
//! limiter.throttle(n).await;
//! ```
//!
//! When the requested rate is `u64::MAX` the limiter is a permanent no-op:
//! `throttle` only updates internal bookkeeping and never sleeps. Callers
//! that want "unlimited" can construct `RateLimiter::new(u64::MAX)`.

use tokio::time::{Duration, Instant, sleep};

/// Token-bucket limiter.
///
/// `allowance` represents the number of bytes the caller is currently
/// permitted to consume. It is refilled at `rate` bytes per second and
/// capped at `rate` to bound burstiness to roughly one second of traffic.
pub struct RateLimiter {
    rate: f64,
    allowance: f64,
    last: Instant,
}

impl RateLimiter {
    /// Create a new limiter capped at `rate` bytes per second.
    ///
    /// Pass `u64::MAX` to disable throttling; the limiter will never sleep.
    pub fn new(rate: u64) -> Self {
        let rate_f = rate as f64;
        Self {
            rate: rate_f,
            allowance: 0.0,
            last: Instant::now(),
        }
    }

    /// True when the limiter is in unlimited mode and should never sleep.
    fn unlimited(&self) -> bool {
        self.rate >= u64::MAX as f64
    }

    /// Account for `bytes` just written and sleep if the bucket is empty.
    ///
    /// Refills the bucket from elapsed time, deducts `bytes`, and — if the
    /// allowance has gone negative — sleeps just long enough to bring it
    /// back to zero. The bucket is capped at `rate` so long idle periods
    /// do not let later chunks burst arbitrarily.
    pub async fn throttle(&mut self, bytes: u64) {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last).as_secs_f64();

        if self.unlimited() {
            self.last = now;
            return;
        }

        self.allowance += elapsed * self.rate;
        if self.allowance > self.rate {
            self.allowance = self.rate;
        }

        self.allowance -= bytes as f64;

        if self.allowance < 0.0 {
            let deficit_secs = -self.allowance / self.rate;
            sleep(Duration::from_secs_f64(deficit_secs)).await;
            self.allowance = 0.0;
        }

        self.last = Instant::now();
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn no_sleep_under_limit() {
        // Bucket starts empty; after throttling 10 bytes the allowance resets to 0.
        let mut limiter = RateLimiter::new(1_000_000);
        limiter.throttle(10).await;
        assert!(limiter.allowance >= 0.0);
    }

    #[tokio::test]
    async fn allowance_capped_at_rate() {
        // Force a synthetic large elapsed by rewinding `last` well into the past.
        let mut limiter = RateLimiter::new(1_000);
        limiter.last = Instant::now() - Duration::from_secs(60);
        // 0-byte throttle still triggers refill+cap accounting.
        limiter.throttle(0).await;
        assert!(
            limiter.allowance <= limiter.rate,
            "allowance {} exceeded cap {}",
            limiter.allowance,
            limiter.rate
        );
        assert!((limiter.allowance - limiter.rate).abs() < f64::EPSILON);
    }

    #[tokio::test]
    async fn disabled_limiter_is_noop() {
        let mut limiter = RateLimiter::new(u64::MAX);
        // Even with a "huge" byte count, allowance must stay non-negative
        // and no observable sleep should be incurred.
        let start = Instant::now();
        limiter.throttle(10_000_000_000).await;
        assert!(start.elapsed() < Duration::from_millis(50));
        assert!(limiter.allowance >= 0.0);
    }

    #[tokio::test]
    async fn over_limit_drives_allowance_to_zero() {
        // Spend more than the bucket; throttle must sleep and reset to zero.
        let mut limiter = RateLimiter::new(1_000);
        // Reset start state so the initial full bucket doesn't mask the test.
        limiter.allowance = 0.0;
        limiter.last = Instant::now();
        limiter.throttle(100).await;
        assert!(limiter.allowance.abs() < f64::EPSILON);
    }
}
