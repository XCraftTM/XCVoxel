use std::collections::HashMap;
use std::time::{Duration, Instant};

use tokio::sync::Mutex;

#[derive(Debug, Clone)]
struct Bucket {
    tokens: f64,
    capacity: f64,
    refill_per_sec: f64,
    last_refill: Instant,
}

impl Bucket {
    fn new(capacity: f64, refill_per_sec: f64) -> Self {
        Self { tokens: capacity, capacity, refill_per_sec, last_refill: Instant::now() }
    }

    fn take_or_wait(&mut self) -> Duration {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_refill).as_secs_f64();
        self.tokens = (self.tokens + elapsed * self.refill_per_sec).min(self.capacity);
        self.last_refill = now;

        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            Duration::ZERO
        } else {
            let needed = 1.0 - self.tokens;
            self.tokens = 0.0;
            Duration::from_secs_f64(needed / self.refill_per_sec)
        }
    }
}

/// Async per-host token-bucket rate limiter protecting store APIs (e.g. Modrinth 300 req/min).
#[derive(Default)]
pub struct HostRateLimiter {
    buckets: Mutex<HashMap<String, Bucket>>,
}

impl HostRateLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Wait until a request slot is available for `host`.
    pub async fn acquire(&self, host: &str) {
        let wait = {
            let mut guard = self.buckets.lock().await;
            let bucket = guard.entry(host.to_ascii_lowercase()).or_insert_with(|| {
                let (capacity, per_sec) = host_limits(host);
                Bucket::new(capacity, per_sec)
            });
            bucket.take_or_wait()
        };

        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
    }
}

fn host_limits(host: &str) -> (f64, f64) {
    match host.to_ascii_lowercase().as_str() {
        // Modrinth allows 300 req/min -> pace conservatively at 270 req/min (4.5/s) with burst 20.
        "api.modrinth.com" => (20.0, 4.5),
        // CurseForge Core API -> pace smoothly at 180 req/min (3.0/s) with burst 15.
        "api.curseforge.com" => (15.0, 3.0),
        // GitHub API unauthenticated limit -> conservative burst.
        "api.github.com" => (10.0, 1.0),
        // Mojang / Adoptium CDNs handle high parallelism cleanly.
        _ => (64.0, 64.0),
    }
}
