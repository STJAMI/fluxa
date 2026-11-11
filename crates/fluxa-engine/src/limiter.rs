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
                available_tokens: rate as f64,
                last_refill: Instant::now(),
            })),
        }
    }

    pub fn set_limit(&self, limit_bps: Option<u64>) {
        let rate = limit_bps.unwrap_or(0);
        self.rate_bps.store(rate, Ordering::SeqCst);
        let mut guard = self.inner.lock();
        guard.available_tokens = (rate as f64).min(guard.available_tokens);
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
        loop {
            let rate = self.rate_bps.load(Ordering::Relaxed);
            if rate == 0 {
                return;
            }
            let wait_dur = {
                let mut guard = self.inner.lock();
                let now = Instant::now();
                let elapsed = now.duration_since(guard.last_refill).as_secs_f64();
                guard.last_refill = now;
                let max_burst = (rate as f64).max(bytes as f64);
                guard.available_tokens =
                    (guard.available_tokens + elapsed * (rate as f64)).min(max_burst);

                let needed = bytes as f64;
                if guard.available_tokens >= needed {
                    guard.available_tokens -= needed;
                    None
                } else {
                    let deficit = needed - guard.available_tokens;
                    guard.available_tokens = 0.0;
                    Some(Duration::from_secs_f64((deficit / (rate as f64)).min(0.25)))
                }
            };

            match wait_dur {
                None => return,
                Some(d) => tokio::time::sleep(d).await,
            }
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
