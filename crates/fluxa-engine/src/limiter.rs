//! Hierarchical speed limiter (global + per-download) using absolute-schedule pacing.
//! Blueprint §4.4: "Speed limiter: token bucket, global and per-download, plus scheduled limits."

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

/// Maximum burst credit (~2 Windows timer ticks of 15.625 ms) so idle buckets cannot
/// dump a large unthrottled burst, while any single timer-tick sleep overshoot self-corrects
/// against the absolute schedule on the next slice.
const MAX_BURST_WINDOW: Duration = Duration::from_millis(32);

#[derive(Debug, Default)]
struct BucketInner {
    /// Absolute instant at which the next byte is scheduled to be transmitted without debt.
    next_allowed: Option<Instant>,
}

#[derive(Debug, Clone)]
pub struct TokenBucketLimiter {
    /// Rate in bytes/sec (`0` means unlimited).
    rate_bps: Arc<AtomicU64>,
    inner: Arc<Mutex<BucketInner>>,
}

impl Default for TokenBucketLimiter {
    fn default() -> Self {
        Self::new(None)
    }
}

impl TokenBucketLimiter {
    pub fn new(limit_bps: Option<u64>) -> Self {
        let rate = limit_bps.unwrap_or(0);
        Self {
            rate_bps: Arc::new(AtomicU64::new(rate)),
            inner: Arc::new(Mutex::new(BucketInner { next_allowed: None })),
        }
    }

    pub fn set_limit(&self, limit_bps: Option<u64>) {
        let rate = limit_bps.unwrap_or(0);
        self.rate_bps.store(rate, Ordering::SeqCst);
        let mut guard = self.inner.lock();
        guard.next_allowed = None;
    }

    pub fn limit(&self) -> Option<u64> {
        let r = self.rate_bps.load(Ordering::Relaxed);
        if r == 0 {
            None
        } else {
            Some(r)
        }
    }

    pub async fn acquire(&self, bytes: usize) {
        if bytes == 0 {
            return;
        }
        let mut remaining = bytes;
        while remaining > 0 {
            let rate = self.rate_bps.load(Ordering::Relaxed);
            if rate == 0 {
                return;
            }
            // Slice large acquisitions into ~50 ms quanta so concurrent workers interleave
            // smoothly and dynamic rate changes take effect promptly.
            let slice_cap = ((rate as usize) / 20).clamp(1024, 64 * 1024);
            let step = remaining.min(slice_cap);

            let wait_until = {
                let mut guard = self.inner.lock();
                let now = Instant::now();
                let next = guard.next_allowed.get_or_insert(now);
                let min_allowed = now.checked_sub(MAX_BURST_WINDOW).unwrap_or(now);
                if *next < min_allowed {
                    *next = min_allowed;
                }
                let step_dur = Duration::from_secs_f64((step as f64) / (rate as f64));
                *next += step_dur;
                if *next > now {
                    Some(*next)
                } else {
                    None
                }
            };

            if let Some(target) = wait_until {
                tokio::time::sleep_until(tokio::time::Instant::from_std(target)).await;
            }

            remaining -= step;
        }
    }
}

/// Combines global, optional per-queue, and per-download limiters.
#[derive(Debug, Clone, Default)]
pub struct HierarchicalLimiter {
    pub global: TokenBucketLimiter,
    pub queue: Option<TokenBucketLimiter>,
    pub local: TokenBucketLimiter,
}

impl HierarchicalLimiter {
    pub fn new(global: TokenBucketLimiter, local_limit_bps: Option<u64>) -> Self {
        Self {
            global,
            queue: None,
            local: TokenBucketLimiter::new(local_limit_bps),
        }
    }

    pub fn with_queue_and_local(
        global: TokenBucketLimiter,
        queue: Option<TokenBucketLimiter>,
        local: TokenBucketLimiter,
    ) -> Self {
        Self {
            global,
            queue,
            local,
        }
    }

    pub async fn acquire(&self, bytes: usize) {
        self.local.acquire(bytes).await;
        if let Some(ref q) = self.queue {
            q.acquire(bytes).await;
        }
        self.global.acquire(bytes).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn speed_limiter_holds_configured_rate_within_ten_percent() {
        let target_rate_bps = 500_000u64; // 500 KB/s
        let total_bytes = 500_000usize; // 500 KB -> expected ~1.0s
        let limiter = TokenBucketLimiter::new(Some(target_rate_bps));

        let start = Instant::now();
        let mut sent = 0usize;
        while sent < total_bytes {
            let chunk = (total_bytes - sent).min(25_000);
            limiter.acquire(chunk).await;
            sent += chunk;
        }
        let elapsed = start.elapsed().as_secs_f64();
        let measured_rate = (total_bytes as f64) / elapsed;
        let ratio = measured_rate / (target_rate_bps as f64);
        assert!(
            (0.90..=1.10).contains(&ratio),
            "expected rate within 10% of {target_rate_bps} B/s, got {measured_rate:.1} B/s (ratio {ratio:.3}, elapsed {elapsed:.3}s)"
        );
    }
}
