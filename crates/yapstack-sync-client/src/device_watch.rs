// SPDX-License-Identifier: AGPL-3.0-only
//! Reading the account's device list while sync runs, so that a device added elsewhere is noticed
//! (CRYPTO_SPEC §15.9). The sync loop does it; what an app adds is in [`crate::drain::DrainHost`].

use std::time::{Duration, Instant};

use crate::cache::load_session;
use crate::device_list::LIST_NOT_SIGNED_BY_KEY;
use crate::key_check::check_key_again;
use crate::pairing::Background;
use crate::saved_list::reanchor_roster;
use crate::secrets::SessionStore;
use crate::types::Session;

/// When sync starts and every 15 minutes while it runs: read and verify the signed list, so a
/// device added elsewhere is noticed (§15.9). Pairing adds devices that never wait.
pub struct ListWatch {
    next: Option<Instant>,
    in_flight: Option<tokio::task::JoinHandle<()>>,
}

/// A read that takes longer is dropped; the next one is due 15 minutes later.
const LIST_READ_LIMIT: Duration = Duration::from_secs(60);

pub const LIST_WATCH_INTERVAL: Duration = Duration::from_secs(15 * 60);

impl ListWatch {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self {
            next: None,
            in_flight: None,
        }
    }

    /// Whether a read is running.
    #[cfg(any(test, feature = "test-support"))]
    pub fn reading(&self) -> bool {
        self.in_flight.as_ref().is_some_and(|h| !h.is_finished())
    }

    /// Whether a read is due now, at the first tick and then every interval.
    pub fn due(&mut self, now: Instant) -> bool {
        if self.next.is_some_and(|next| now < next) {
            return false;
        }
        self.next = Some(now + LIST_WATCH_INTERVAL);
        true
    }

    /// Starts a read when one is due and none is running. Never waits on the network, so a
    /// relay that stops answering can't hold up the sync loop, sign-out or turning sync off.
    pub fn tick(
        &mut self,
        rt: &tokio::runtime::Runtime,
        store: &'static (impl SessionStore + Sync),
        after_list_read: fn(Session) -> Background,
        now: Instant,
    ) {
        if self.in_flight.as_ref().is_some_and(|h| !h.is_finished()) {
            return;
        }
        if !self.due(now) {
            return;
        }
        self.in_flight = Some(rt.spawn(async move {
            match tokio::time::timeout(LIST_READ_LIMIT, read_list(store, after_list_read)).await {
                Ok(Err(e)) => tracing::warn!("sync: couldn't check the device list: {e}"),
                Err(_) => tracing::warn!("sync: checking the device list took too long"),
                Ok(Ok(())) => {}
            }
        }));
    }
}

pub async fn read_list(
    store: &impl SessionStore,
    after_list_read: fn(Session) -> Background,
) -> Result<(), String> {
    let Some(mut session) = load_session(store)? else {
        return Ok(());
    };
    if let Err(e) = reanchor_roster(store, &mut session).await {
        // Another device may have changed the account's key (CRYPTO_SPEC §16.9).
        if e == LIST_NOT_SIGNED_BY_KEY {
            check_key_again();
        }
        return Err(e);
    }
    after_list_read(session).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_read_at_the_start_and_every_fifteen_minutes() {
        let mut watch = ListWatch::new();
        let start = Instant::now();
        assert!(watch.due(start));
        assert!(!watch.due(start + Duration::from_secs(60)));
        assert!(watch.due(start + LIST_WATCH_INTERVAL));
    }
}
