use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
struct Bucket {
    /// Below zero, this many requests wait for their turn.
    tokens: f64,
    capacity: f64,
    refill_per_sec: f64,
    last_refill: Instant,
}

impl Bucket {
    fn new(capacity: f64, refill_per_sec: f64) -> Self {
        Self { tokens: capacity, capacity, refill_per_sec, last_refill: Instant::now() }
    }

    /// Take the next free place and return how long it is until its turn.
    fn take(&mut self) -> Duration {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_refill).as_secs_f64();
        self.tokens = (self.tokens + elapsed * self.refill_per_sec).min(self.capacity) - 1.0;
        self.last_refill = now;
        Duration::from_secs_f64((-self.tokens).max(0.0) / self.refill_per_sec)
    }
}

/// Async per-host token-bucket rate limiter protecting store APIs (e.g. Modrinth 300 req/min).
#[derive(Default)]
pub struct HostRateLimiter {
    buckets: Mutex<HashMap<String, Bucket>>,
}

/// A place somebody waits for. Whoever gives up leaves it to others.
struct Place<'a> {
    limiter: &'a HostRateLimiter,
    host: String,
    is_used: bool,
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        if !self.is_used
            && let Some(bucket) = self.limiter.lock().get_mut(&self.host)
        {
            bucket.tokens += 1.0;
        }
    }
}

impl HostRateLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Wait until a request slot is available for `host`.
    pub async fn acquire(&self, host: &str) {
        let host = host.to_ascii_lowercase();
        let wait = self
            .lock()
            .entry(host.clone())
            .or_insert_with(|| {
                let (capacity, per_sec) = host_limits(&host);
                Bucket::new(capacity, per_sec)
            })
            .take();
        if !wait.is_zero() {
            let mut place = Place { limiter: self, host, is_used: false };
            tokio::time::sleep(wait).await;
            place.is_used = true;
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Bucket>> {
        self.buckets.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn host_limits(host: &str) -> (f64, f64) {
    match host {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parallel_requests_wait_one_after_the_other() {
        let mut bucket = Bucket::new(20.0, 4.5);
        let waits: Vec<f64> = (0..100).map(|_| bucket.take().as_secs_f64()).collect();
        assert!(waits[..20].iter().all(|wait| *wait == 0.0));
        assert!(waits[20..].windows(2).all(|pair| pair[1] - pair[0] > 0.1), "{waits:?}");
        // 80 requests more than fit at once, at 4.5 per second.
        assert!(waits[99] > 17.0, "{waits:?}");
    }

    #[tokio::test]
    async fn whoever_gives_up_takes_no_place() {
        let limiter = HostRateLimiter::new();
        for _ in 0..10 {
            limiter.acquire("api.github.com").await;
        }
        let waiting = (0..50).map(|_| limiter.acquire("api.github.com"));
        let all = futures_util::future::join_all(waiting);
        assert!(tokio::time::timeout(Duration::from_millis(20), all).await.is_err());
        let next = limiter.lock().get_mut("api.github.com").expect("bucket").take();
        assert!(next < Duration::from_secs(2), "{next:?}");
    }
}
