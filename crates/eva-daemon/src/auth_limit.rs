//! Per-client sliding-window brute-force rate limiter for bearer authentication.
//!
//! Zero external dependencies beyond `std` and `axum`'s HTTP types.

use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::extract::ConnectInfo;
use axum::http::{Extensions, HeaderMap};

/// Default failed bearer attempts allowed within `DEFAULT_WINDOW` before returning 429.
pub const DEFAULT_MAX_FAILURES: usize = 20;

/// Default sliding window duration for tracking failed bearer attempts.
pub const DEFAULT_WINDOW: Duration = Duration::from_secs(60);

/// Hard cap on distinct tracked client keys to bound memory under spoofed headers.
const MAX_TRACKED_CLIENTS: usize = 4096;

/// Sliding-window failed-authentication rate limiter keyed by client identifier.
pub struct AuthRateLimiter {
    max_failures: usize,
    window: Duration,
    buckets: Mutex<HashMap<String, VecDeque<Instant>>>,
}

impl Default for AuthRateLimiter {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_FAILURES, DEFAULT_WINDOW)
    }
}

impl AuthRateLimiter {
    /// Creates a new limiter that triggers `429` once `max_failures` failed attempts
    /// occur within `window`.
    pub fn new(max_failures: usize, window: Duration) -> Self {
        Self {
            max_failures: max_failures.max(1),
            window,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    /// Returns `Some(retry_after_secs)` if `client_key` is currently rate-limited.
    pub fn check_limited(&self, client_key: &str) -> Option<u64> {
        self.check_limited_at(client_key, Instant::now())
    }

    /// Deterministic variant of [`Self::check_limited`] for tests.
    pub fn check_limited_at(&self, client_key: &str, now: Instant) -> Option<u64> {
        let mut map = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        let queue = map.get_mut(client_key)?;
        prune_expired(queue, now, self.window);
        if queue.is_empty() {
            map.remove(client_key);
            return None;
        }
        if queue.len() >= self.max_failures {
            Some(retry_after_secs(queue.front().copied(), now, self.window))
        } else {
            None
        }
    }

    /// Records a failed bearer auth attempt for `client_key`.
    /// Returns `Some(retry_after_secs)` if this failure reaches or exceeds the threshold.
    pub fn record_failure(&self, client_key: &str) -> Option<u64> {
        self.record_failure_at(client_key, Instant::now())
    }

    /// Deterministic variant of [`Self::record_failure`] for tests.
    pub fn record_failure_at(&self, client_key: &str, now: Instant) -> Option<u64> {
        let mut map = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() >= MAX_TRACKED_CLIENTS && !map.contains_key(client_key) {
            // Reclaim expired entries first.
            map.retain(|_, q| {
                prune_expired(q, now, self.window);
                !q.is_empty()
            });
            // If still at cap, evict the least-recently-active bucket.
            if map.len() >= MAX_TRACKED_CLIENTS {
                if let Some(stale_key) = map
                    .iter()
                    .min_by_key(|(_, q)| q.back().copied())
                    .map(|(k, _)| k.clone())
                {
                    map.remove(&stale_key);
                }
            }
        }

        let queue = map.entry(client_key.to_string()).or_default();
        prune_expired(queue, now, self.window);
        queue.push_back(now);

        if queue.len() >= self.max_failures {
            Some(retry_after_secs(queue.front().copied(), now, self.window))
        } else {
            None
        }
    }

    /// Clears all recorded failures for `client_key` after a successful authentication.
    pub fn record_success(&self, client_key: &str) {
        let mut map = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        map.remove(client_key);
    }
}

fn prune_expired(queue: &mut VecDeque<Instant>, now: Instant, window: Duration) {
    while let Some(&oldest) = queue.front() {
        if now.saturating_duration_since(oldest) >= window {
            queue.pop_front();
        } else {
            break;
        }
    }
}

fn retry_after_secs(oldest: Option<Instant>, now: Instant, window: Duration) -> u64 {
    let Some(oldest) = oldest else {
        return 1;
    };
    let elapsed = now.saturating_duration_since(oldest);
    let remaining = window.saturating_sub(elapsed);
    let secs = remaining.as_secs() + u64::from(remaining.subsec_nanos() > 0);
    secs.max(1)
}

/// Who is asking, for the sign-in limit.
///
/// A caller is counted under the address its connection really comes from. The
/// `CF-Connecting-IP` and `X-Forwarded-For` headers are believed only when the connection
/// itself comes from this machine: loopback, the address Eva listens on (`listen_ip`), or the
/// local socket. That is where a tunnel or proxy running beside Eva connects from. Anyone can
/// write those headers, so believing them from elsewhere would let a caller dodge the limit
/// with a new made-up address each try, or lock a real user out by using theirs.
///
/// From a trusted connection: `CF-Connecting-IP`, else the last hop of `X-Forwarded-For`
/// (the hop the proxy itself added; earlier hops are written by the caller), else the peer.
pub fn client_key(headers: &HeaderMap, extensions: &Extensions, listen_ip: Option<IpAddr>) -> String {
    let peer = extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(addr)| addr.ip().to_canonical());
    let from_this_machine = match peer {
        None => true,
        Some(ip) => {
            ip.is_loopback()
                || listen_ip
                    .map(|l| l.to_canonical())
                    .is_some_and(|l| !l.is_unspecified() && l == ip)
        }
    };
    if from_this_machine {
        if let Some(ip) = headers
            .get("cf-connecting-ip")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return ip.to_string();
        }
        if let Some(last_hop) = headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit(',').next())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return last_hop.to_string();
        }
    }
    match peer {
        Some(ip) => ip.to_string(),
        None => "local".to_string(),
    }
}

/// The address part of Eva's `bind` setting, when it names one address.
pub fn listen_ip(bind: &str) -> Option<IpAddr> {
    bind.parse::<SocketAddr>()
        .ok()
        .map(|a| a.ip())
        .filter(|ip| !ip.is_unspecified())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[test]
    fn below_threshold_stays_allowed_for_401_and_crossing_triggers_429_with_retry_after() {
        let limiter = AuthRateLimiter::new(5, Duration::from_secs(60));
        let t0 = Instant::now();

        for i in 0..4 {
            assert_eq!(limiter.check_limited_at("192.0.2.10", t0 + Duration::from_secs(i)), None);
            assert_eq!(
                limiter.record_failure_at("192.0.2.10", t0 + Duration::from_secs(i)),
                None,
                "attempt {} should remain below threshold (401)",
                i + 1
            );
        }

        // 5th failure crosses the threshold -> 429 with Retry-After.
        let retry = limiter.record_failure_at("192.0.2.10", t0 + Duration::from_secs(10));
        assert_eq!(retry, Some(50));

        // Subsequent check within window stays limited with shrinking Retry-After.
        assert_eq!(
            limiter.check_limited_at("192.0.2.10", t0 + Duration::from_secs(25)),
            Some(35)
        );
    }

    #[test]
    fn window_expiry_resets_rate_limit() {
        let limiter = AuthRateLimiter::new(3, Duration::from_secs(30));
        let t0 = Instant::now();

        assert_eq!(limiter.record_failure_at("192.0.2.11", t0), None);
        assert_eq!(limiter.record_failure_at("192.0.2.11", t0 + Duration::from_secs(1)), None);
        assert_eq!(
            limiter.record_failure_at("192.0.2.11", t0 + Duration::from_secs(2)),
            Some(28)
        );
        assert!(limiter.check_limited_at("192.0.2.11", t0 + Duration::from_secs(29)).is_some());

        // Once the oldest entry ages past the 30s window, client is unblocked.
        assert_eq!(limiter.check_limited_at("192.0.2.11", t0 + Duration::from_secs(30)), None);
        // Full window expiry clears all prior failures.
        assert_eq!(limiter.record_failure_at("192.0.2.11", t0 + Duration::from_secs(35)), None);
        assert_eq!(limiter.record_failure_at("192.0.2.11", t0 + Duration::from_secs(36)), None);
    }

    #[test]
    fn valid_auth_resets_failure_counter() {
        let limiter = AuthRateLimiter::new(3, Duration::from_secs(60));
        let t0 = Instant::now();

        assert_eq!(limiter.record_failure_at("192.0.2.12", t0), None);
        assert_eq!(limiter.record_failure_at("192.0.2.12", t0 + Duration::from_secs(1)), None);

        // Successful auth clears the counter.
        limiter.record_success("192.0.2.12");

        // Two more failures should stay below threshold again.
        assert_eq!(limiter.record_failure_at("192.0.2.12", t0 + Duration::from_secs(2)), None);
        assert_eq!(limiter.record_failure_at("192.0.2.12", t0 + Duration::from_secs(3)), None);
        assert!(limiter
            .record_failure_at("192.0.2.12", t0 + Duration::from_secs(4))
            .is_some());
    }

    #[test]
    fn distinct_clients_do_not_block_each_other() {
        let limiter = AuthRateLimiter::new(2, Duration::from_secs(60));
        let t0 = Instant::now();

        assert_eq!(limiter.record_failure_at("192.0.2.20", t0), None);
        assert!(limiter.record_failure_at("192.0.2.20", t0).is_some());
        assert!(limiter.check_limited_at("192.0.2.20", t0).is_some());

        // Another client is unaffected.
        assert_eq!(limiter.check_limited_at("192.0.2.21", t0), None);
        assert_eq!(limiter.record_failure_at("192.0.2.21", t0), None);
    }

    fn peer(ext: &mut Extensions, ip: IpAddr) {
        ext.insert(ConnectInfo(SocketAddr::new(ip, 43210)));
    }

    fn forwarded(cf: Option<&'static str>, xff: Option<&'static str>) -> HeaderMap {
        let mut headers = HeaderMap::new();
        if let Some(v) = xff {
            headers.insert("x-forwarded-for", HeaderValue::from_static(v));
        }
        if let Some(v) = cf {
            headers.insert("cf-connecting-ip", HeaderValue::from_static(v));
        }
        headers
    }

    #[test]
    fn client_key_from_this_machine_reads_the_proxy_headers() {
        // The local socket has no peer address.
        let ext = Extensions::new();
        assert_eq!(client_key(&HeaderMap::new(), &ext, None), "local");
        assert_eq!(client_key(&forwarded(None, Some("198.51.100.7")), &ext, None), "198.51.100.7");

        // A tunnel or proxy beside Eva connects over loopback.
        let mut ext = Extensions::new();
        peer(&mut ext, IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_eq!(client_key(&HeaderMap::new(), &ext, None), "127.0.0.1");
        // The last hop is the one the proxy added; the first is whatever the caller wrote.
        assert_eq!(
            client_key(&forwarded(None, Some("10.9.9.9, 198.51.100.7")), &ext, None),
            "198.51.100.7"
        );
        assert_eq!(
            client_key(&forwarded(Some("203.0.113.9"), Some("198.51.100.7")), &ext, None),
            "203.0.113.9"
        );

        // IPv6 loopback, and IPv4 loopback written the IPv6 way.
        let mut ext = Extensions::new();
        peer(&mut ext, IpAddr::V6(Ipv6Addr::LOCALHOST));
        assert_eq!(client_key(&forwarded(Some("203.0.113.9"), None), &ext, None), "203.0.113.9");
        let mut ext = Extensions::new();
        peer(&mut ext, IpAddr::V6(Ipv4Addr::LOCALHOST.to_ipv6_mapped()));
        assert_eq!(client_key(&forwarded(Some("203.0.113.9"), None), &ext, None), "203.0.113.9");

        // A proxy on this machine that reaches Eva on the address Eva listens on.
        let lan = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 55));
        let mut ext = Extensions::new();
        peer(&mut ext, lan);
        assert_eq!(client_key(&forwarded(Some("203.0.113.9"), None), &ext, Some(lan)), "203.0.113.9");
    }

    #[test]
    fn client_key_from_elsewhere_ignores_made_up_addresses() {
        let caller = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 77));
        let listen = Some(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 55)));
        let mut ext = Extensions::new();
        peer(&mut ext, caller);

        // Whatever the caller writes, it is counted under its own address.
        for headers in [
            HeaderMap::new(),
            forwarded(None, Some("198.51.100.1")),
            forwarded(None, Some("198.51.100.2, 127.0.0.1")),
            forwarded(Some("203.0.113.9"), None),
            forwarded(Some("127.0.0.1"), Some("127.0.0.1")),
        ] {
            assert_eq!(client_key(&headers, &ext, listen), "192.0.2.77");
            assert_eq!(client_key(&headers, &ext, None), "192.0.2.77");
        }

        // So a new made-up address each try still reaches the limit, and using someone
        // else's address does not lock them out.
        let limiter = AuthRateLimiter::new(3, Duration::from_secs(60));
        let t0 = Instant::now();
        let mut limited = None;
        for (i, made_up) in ["198.51.100.1", "198.51.100.2", "198.51.100.3"].into_iter().enumerate() {
            let mut headers = HeaderMap::new();
            headers.insert("x-forwarded-for", HeaderValue::from_str(made_up).unwrap());
            let key = client_key(&headers, &ext, listen);
            limited = limiter.record_failure_at(&key, t0 + Duration::from_secs(i as u64));
        }
        assert!(limited.is_some(), "three wrong tries from one caller reach the limit");
        assert_eq!(limiter.check_limited_at("198.51.100.1", t0 + Duration::from_secs(3)), None);
    }

    #[test]
    fn listen_ip_reads_one_address_only() {
        assert_eq!(listen_ip("192.0.2.55:4310"), Some(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 55))));
        assert_eq!(listen_ip("127.0.0.1:4310"), Some(IpAddr::V4(Ipv4Addr::LOCALHOST)));
        assert_eq!(listen_ip("[::1]:4310"), Some(IpAddr::V6(Ipv6Addr::LOCALHOST)));
        // "Every address" names no single one, and a host name is not looked up.
        assert_eq!(listen_ip("0.0.0.0:4310"), None);
        assert_eq!(listen_ip("[::]:4310"), None);
        assert_eq!(listen_ip("localhost:4310"), None);
    }
}
