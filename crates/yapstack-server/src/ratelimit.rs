// SPDX-License-Identifier: AGPL-3.0-only
//! In-process rolling-window rate limiter per `(workspace_id, network)`: a client's network
//! is its IPv4 address, or the /64 of its IPv6 one ([`network_of`]). Used for push
//! (SYNC_SPEC §9.4), sign-up, sign-in and the other routes that write. Single-process only;
//! horizontal scale needs a shared store (Redis) — noted, not a v1 blocker. This gates
//! INGESTION only, never reads.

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

/// Keys one limiter holds at most. Each is a few hundred bytes at most, so a full map is tens
/// of MiB. A client that is new while the map is full is refused until room is made.
pub const MAX_KEYS: usize = 100_000;
/// Above this many keys, expired ones are swept out, but at most once in [`SWEEP_EVERY`].
const SWEEP_ABOVE: usize = 10_000;
const SWEEP_EVERY: Duration = Duration::from_secs(10);
const WINDOW: Duration = Duration::from_secs(60);

struct Buckets {
    map: HashMap<(Uuid, String), Bucket>,
    swept_at: Option<Instant>,
    sweeps: usize,
    /// When the log last said the map was full.
    full_warned_at: Option<Instant>,
}

pub struct RateLimiter {
    /// Which limiter this is, for the log.
    name: &'static str,
    per_minute: u32,
    max_keys: usize,
    buckets: Mutex<Buckets>,
}

impl RateLimiter {
    #[must_use]
    pub fn new(per_minute: u32) -> Self {
        Self::with_max_keys(per_minute, MAX_KEYS)
    }

    /// The name the log gives this limiter.
    #[must_use]
    pub fn named(mut self, name: &'static str) -> Self {
        self.name = name;
        self
    }

    fn with_max_keys(per_minute: u32, max_keys: usize) -> Self {
        Self {
            name: "rate limit",
            per_minute,
            max_keys,
            buckets: Mutex::new(Buckets {
                map: HashMap::new(),
                swept_at: None,
                sweeps: 0,
                full_warned_at: None,
            }),
        }
    }

    /// Record a hit; returns `true` if allowed, `false` if the window is exhausted.
    /// A `per_minute` of 0 disables limiting (always allowed).
    ///
    /// The client is keyed by its network ([`network_of`]): an IPv6 client counts as its /64,
    /// so changing address within it neither gives it a fresh budget nor adds keys.
    #[must_use]
    pub fn check(&self, workspace_id: Uuid, ip: &str) -> bool {
        self.check_at(Instant::now(), workspace_id, ip)
    }

    fn check_at(&self, now: Instant, workspace_id: Uuid, ip: &str) -> bool {
        if self.per_minute == 0 {
            return true;
        }
        let key = (workspace_id, network_of(ip));
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(bucket) = buckets.map.get_mut(&key) {
            if now.duration_since(bucket.window_start) >= WINDOW {
                bucket.window_start = now;
                bucket.count = 0;
            }
            if bucket.count >= self.per_minute {
                return false;
            }
            bucket.count += 1;
            return true;
        }
        // A new key. Sweeping walks the whole map under the lock, so it runs at most once in
        // SWEEP_EVERY, however many new clients arrive.
        let due = buckets
            .swept_at
            .is_none_or(|t| now.duration_since(t) >= SWEEP_EVERY);
        if buckets.map.len() > SWEEP_ABOVE.min(self.max_keys.saturating_sub(1)) && due {
            buckets
                .map
                .retain(|_, b| now.duration_since(b.window_start) < WINDOW);
            buckets.swept_at = Some(now);
            buckets.sweeps += 1;
        }
        if buckets.map.len() >= self.max_keys {
            // Once in each sweep window, so a stream of new clients doesn't flood the log.
            let warn = buckets
                .full_warned_at
                .is_none_or(|t| now.duration_since(t) >= SWEEP_EVERY);
            if warn {
                buckets.full_warned_at = Some(now);
                tracing::warn!(
                    limiter = self.name,
                    keys = self.max_keys,
                    "rate limit full: new clients wait until older entries expire"
                );
            }
            return false;
        }
        buckets.map.insert(
            key,
            Bucket {
                window_start: now,
                count: 1,
            },
        );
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
    fn an_ipv6_client_is_one_key_for_its_whole_64() {
        let rl = RateLimiter::new(2);
        let ws = Uuid::nil();
        assert!(rl.check(ws, "2001:db8:1:2::1"));
        assert!(rl.check(ws, "2001:db8:1:2::2"));
        assert!(!rl.check(ws, "2001:db8:1:2:ffff::3"));
        for n in 0..1000 {
            let _ = rl.check(ws, &format!("2001:db8:1:2::{n:x}"));
        }
        assert_eq!(rl.buckets.lock().unwrap().map.len(), 1);
        assert!(rl.check(ws, "2001:db8:1:3::1"));
    }

    /// A full map refuses clients it doesn't know, without walking the map for each, and
    /// keeps counting the ones it knows. Room is made once their minute is over.
    #[test]
    fn a_full_map_refuses_new_clients_and_sweeps_at_most_every_ten_seconds() {
        let rl = RateLimiter::with_max_keys(5, 4);
        let ws = Uuid::nil();
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        for n in 0..4 {
            assert!(rl.check_at(at(0), ws, &format!("198.51.100.{n}")));
        }
        let sweeps = || rl.buckets.lock().unwrap().sweeps;
        // Full: the first new client sweeps (nothing has expired) and is refused; the next
        // ones within ten seconds are refused without another sweep.
        for n in 0..100 {
            assert!(!rl.check_at(at(1), ws, &format!("203.0.113.{}", n % 250)));
        }
        assert_eq!(sweeps(), 1);
        assert!(rl.check_at(at(1), ws, "198.51.100.0"));
        assert!(!rl.check_at(at(5), ws, "203.0.113.1"));
        assert_eq!(sweeps(), 1);
        // Ten seconds on, a new client may sweep again, but the keys are still in their minute.
        assert!(!rl.check_at(at(11), ws, "203.0.113.1"));
        assert_eq!(sweeps(), 2);
        // Once their minute is over the sweep makes room.
        assert!(rl.check_at(at(61), ws, "203.0.113.1"));
        assert_eq!(sweeps(), 3);
        assert_eq!(rl.buckets.lock().unwrap().map.len(), 1);
    }

    /// A map of the largest size is swept quickly enough to hold the lock for it.
    /// While the map is full the log says so, naming the limiter, once in each sweep window.
    #[test]
    fn a_full_map_is_logged_once_per_sweep_window() {
        crate::test_log::read_log();
        let rl = RateLimiter::with_max_keys(5, 2).named("a test limiter");
        let ws = Uuid::nil();
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        assert!(rl.check_at(at(0), ws, "198.51.100.1"));
        assert!(rl.check_at(at(0), ws, "198.51.100.2"));
        let full = "limiter=\"a test limiter\"";
        assert_eq!(crate::test_log::warnings(full), 0);
        for n in 0..50 {
            assert!(!rl.check_at(at(1), ws, &format!("203.0.113.{n}")));
        }
        assert_eq!(crate::test_log::warnings(full), 1);
        assert!(!rl.check_at(at(5), ws, "203.0.113.99"));
        assert_eq!(crate::test_log::warnings(full), 1);
        assert!(!rl.check_at(at(11), ws, "203.0.113.99"));
        assert_eq!(crate::test_log::warnings(full), 2);
    }

    #[test]
    fn many_new_clients_cost_one_sweep_per_ten_seconds() {
        let rl = RateLimiter::new(5);
        let ws = Uuid::nil();
        let t0 = Instant::now();
        for n in 0..MAX_KEYS + 1000 {
            let ip = format!("10.{}.{}.{}", n >> 16, (n >> 8) & 255, n & 255);
            let _ = rl.check_at(t0, ws, &ip);
        }
        let buckets = rl.buckets.lock().unwrap();
        assert_eq!(buckets.map.len(), MAX_KEYS);
        assert_eq!(buckets.sweeps, 1);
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
