//! Thread-safe in-memory TTL cache for fetched web pages.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::backend::PageContent;

/// Clock function used by [`PageCache`] so tests can advance time without sleeping.
pub type ClockFn = Arc<dyn Fn() -> Instant + Send + Sync>;

struct CacheEntry {
    page: PageContent,
    expires_at: Instant,
    inserted_at: Instant,
}

/// In-memory cache of fetched pages keyed by requested URL.
pub struct PageCache {
    ttl: Duration,
    capacity: usize,
    clock: ClockFn,
    entries: Mutex<HashMap<String, CacheEntry>>,
}

impl PageCache {
    /// Create a new cache using the system monotonic clock (`Instant::now`).
    pub fn new(ttl: Duration, capacity: usize) -> Self {
        Self::with_clock(ttl, capacity, Arc::new(Instant::now))
    }

    /// Create a new cache with a custom clock function (for deterministic tests).
    pub fn with_clock(ttl: Duration, capacity: usize, clock: ClockFn) -> Self {
        Self {
            ttl,
            capacity: capacity.max(1),
            clock,
            entries: Mutex::new(HashMap::new()),
        }
    }

    /// Look up a cached page for `url`, returning `None` if absent or expired.
    pub fn get(&self, url: &str) -> Option<PageContent> {
        if self.ttl.is_zero() {
            return None;
        }
        let now = (self.clock)();
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = guard.get(url) {
            if now < entry.expires_at {
                return Some(entry.page.clone());
            }
        }
        guard.remove(url);
        None
    }

    /// Store `page` under `url` for the configured TTL.
    pub fn insert(&self, url: String, page: PageContent) {
        if self.ttl.is_zero() {
            return;
        }
        let now = (self.clock)();
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());

        // Evict expired entries first.
        guard.retain(|_, entry| now < entry.expires_at);

        // If still at capacity and inserting a new key, drop the oldest entry.
        if !guard.contains_key(&url) && guard.len() >= self.capacity {
            if let Some(oldest_key) = guard
                .iter()
                .min_by_key(|(_, entry)| entry.inserted_at)
                .map(|(k, _)| k.clone())
            {
                guard.remove(&oldest_key);
            }
        }

        guard.insert(
            url,
            CacheEntry {
                page,
                expires_at: now + self.ttl,
                inserted_at: now,
            },
        );
    }

    /// Return the number of currently stored (possibly unexpired) entries.
    pub fn len(&self) -> usize {
        let guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        guard.len()
    }

    /// Return `true` if the cache has no entries.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
