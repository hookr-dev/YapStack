// SPDX-License-Identifier: AGPL-3.0-only
//! In-process rolling-window rate limiter per `(workspace_id, ip)` for push
//! (SYNC_SPEC §9.4). Single-process only; horizontal scale needs a shared store
//! (Redis) — noted, not a v1 blocker. This gates INGESTION only, never reads.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use uuid::Uuid;

/// The network a client address belongs to, for limits that one customer must not get around
/// by changing address: an IPv6 address is its /64, which one customer usually gets whole and
/// can pick any address in. IPv4 addresses, also written as IPv6, stay as they are. Anything
/// that doesn't parse is returned unchanged.
#[must_use]
pub fn network_of(ip: &str) -> String {
    match ip.parse::<IpAddr>() {
        Ok(IpAddr::V6(v6)) => match v6.to_ipv4_mapped() {
            Some(v4) => v4.to_string(),
            None => format!("{}/64", Ipv6Addr::from(u128::from(v6) & (u128::MAX << 64))),
        },
        Ok(IpAddr::V4(v4)) => v4.to_string(),
        Err(_) => ip.to_string(),
    }
}

/// Fixed number of allowed hits per rolling 60s window.
struct Bucket {
    window_start: Instant,
    count: u32,
}

pub struct RateLimiter {
    per_minute: u32,
    buckets: Mutex<HashMap<(Uuid, String), Bucket>>,
}

impl RateLimiter {
    #[must_use]
    pub fn new(per_minute: u32) -> Self {
        Self {
            per_minute,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    /// Record a hit; returns `true` if allowed, `false` if the window is exhausted.
    /// A `per_minute` of 0 disables limiting (always allowed).
    #[must_use]
    pub fn check(&self, workspace_id: Uuid, ip: &str) -> bool {
        if self.per_minute == 0 {
            return true;
        }
        let now = Instant::now();
        let window = Duration::from_secs(60);
        let mut map = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        // Opportunistic cleanup so the map can't grow unbounded across many IPs.
        if map.len() > 10_000 {
            map.retain(|_, b| now.duration_since(b.window_start) < window);
        }
        let key = (workspace_id, ip.to_string());
        let bucket = map.entry(key).or_insert(Bucket {
            window_start: now,
            count: 0,
        });
        if now.duration_since(bucket.window_start) >= window {
            bucket.window_start = now;
            bucket.count = 0;
        }
        if bucket.count >= self.per_minute {
            return false;
        }
        bucket.count += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_up_to_limit_then_blocks() {
        let rl = RateLimiter::new(3);
        let ws = Uuid::new_v4();
        assert!(rl.check(ws, "1.1.1.1"));
        assert!(rl.check(ws, "1.1.1.1"));
        assert!(rl.check(ws, "1.1.1.1"));
        assert!(!rl.check(ws, "1.1.1.1")); // 4th in-window is blocked
    }

    #[test]
    fn separate_keys_have_separate_budgets() {
        let rl = RateLimiter::new(1);
        let ws = Uuid::new_v4();
        assert!(rl.check(ws, "1.1.1.1"));
        assert!(!rl.check(ws, "1.1.1.1"));
        assert!(rl.check(ws, "2.2.2.2")); // different ip, own budget
        assert!(rl.check(Uuid::new_v4(), "1.1.1.1")); // different tenant, own budget
    }

    #[test]
    fn zero_disables_limiting() {
        let rl = RateLimiter::new(0);
        let ws = Uuid::new_v4();
        for _ in 0..100 {
            assert!(rl.check(ws, "9.9.9.9"));
        }
    }

    #[test]
    fn an_ipv6_address_counts_as_its_64() {
        assert_eq!(network_of("2001:db8:1:2::1"), "2001:db8:1:2::/64");
        assert_eq!(
            network_of("2001:db8:1:2:ffff:ffff:ffff:ffff"),
            "2001:db8:1:2::/64"
        );
        assert_ne!(network_of("2001:db8:1:3::1"), network_of("2001:db8:1:2::1"));
        assert_eq!(network_of("::ffff:198.51.100.7"), "198.51.100.7");
        assert_eq!(network_of("198.51.100.7"), "198.51.100.7");
        assert_ne!(network_of("198.51.100.8"), network_of("198.51.100.7"));
    }
}
