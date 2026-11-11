//! Hierarchical token-bucket speed limiter (global + per-download).
//! Blueprint §4.4: "Speed limiter: token bucket, global and per-download, plus scheduled limits."

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

#[derive(Debug)]
struct BucketInner {
    available_tokens: f64,
    last_refill: Instant,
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
            inner: Arc::new(Mutex::new(BucketInner {
                available_tokens: 0.0,
                last_refill: Instant::now(),
            })),
        }
    }

    pub fn set_limit(&self, limit_bps: Option<u64>) {
        let rate = limit_bps.unwrap_or(0);
        self.rate_bps.store(rate, Ordering::SeqCst);
        let mut guard = self.inner.lock();
        guard.available_tokens = 0.0;
        guard.last_refill = Instant::now();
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
        // Break large acquisitions into smaller slices so token refill stays smooth and accurate.
        let mut remaining = bytes;
        while remaining > 0 {
            let rate = self.rate_bps.load(Ordering::Relaxed);
            if rate == 0 {
                return;
            }
            let slice_cap = ((rate as usize) / 20).clamp(1024, 32 * 1024);
            let step = remaining.min(slice_cap);

            loop {
                let rate_now = self.rate_bps.load(Ordering::Relaxed);
                if rate_now == 0 {
                    return;
                }
                let wait_dur = {
                    let mut guard = self.inner.lock();
                    let now = Instant::now();
                    let elapsed = now.duration_since(guard.last_refill).as_secs_f64();
                    guard.last_refill = now;
                    let max_burst = ((rate_now as f64) * 0.05).max(step as f64);
                    guard.available_tokens =
                        (guard.available_tokens + elapsed * (rate_now as f64)).min(max_burst);

                    let needed = step as f64;
                    if guard.available_tokens >= needed {
                        guard.available_tokens -= needed;
                        None
                    } else {
                        let deficit = needed - guard.available_tokens;
                        Some(Duration::from_secs_f64((deficit / (rate_now as f64)).min(0.1)))
                    }
                };

                match wait_dur {
                    None => break,
                    Some(d) => tokio::time::sleep(d).await,
                }
            }

            remaining -= step;
        }
    }
}

/// Combines global and per-download token buckets.
#[derive(Debug, Clone, Default)]
pub struct HierarchicalLimiter {
    pub global: TokenBucketLimiter,
    pub local: TokenBucketLimiter,
}

impl HierarchicalLimiter {
    pub fn new(global: TokenBucketLimiter, local_limit_bps: Option<u64>) -> Self {
        Self {
            global,
            local: TokenBucketLimiter::new(local_limit_bps),
        }
    }

    pub async fn acquire(&self, bytes: usize) {
        self.local.acquire(bytes).await;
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
