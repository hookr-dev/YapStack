// SPDX-License-Identifier: AGPL-3.0-only
//! Holding the lanes still while the relay says that another device removed this one.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use uuid::Uuid;
use yapstack_common::auth::DeviceInfo;

use crate::cache::load_session;
use crate::renewal::*;
use crate::secrets::SessionStore;
use crate::status::*;
use crate::types::Session;
use crate::wake::drain_wake;

/// Whether the relay's latest device list says another device removed this one. The lanes hold
/// still while it does. Never saved: a wrong list lasts until the next one, or a restart.
pub static REMOVED: PubCell<bool> = PubCell::new();

/// How often a held drain asks for the device list again.
pub const REMOVED_RECHECK: Duration = Duration::from_secs(60);

/// Take what a fresh device list says about this device, and hold or resume the lanes.
pub fn note_if_removed(devices: &[DeviceInfo], client_id: Uuid) -> bool {
    // A declined request is told apart from a removal (§15.10).
    let removed = devices
        .iter()
        .any(|d| d.client_id == client_id && d.status == "revoked" && !d.declined);
    if REMOVED.set_if_changed(removed) {
        tracing::info!(
            removed,
            "sync: the relay's device list changed for this device"
        );
        drain_wake().notify_one();
    }
    removed
}

/// Ask the relay whether this device was removed.
pub async fn check_if_removed(
    app: &RenewalHost<impl SessionStore, impl Fn(&Session, &str)>,
) -> Result<bool, String> {
    let Some(session) = load_session(&app.store)? else {
        return Ok(false);
    };
    let list = devices_renewing(app, &session).await?;
    Ok(note_if_removed(&list.devices, session.client_id))
}

/// Keep the SSE lane still while this device is removed, or until it must stop. Waits on the
/// lane's runtime, which also closes the stream it just dropped.
pub async fn hold_while_removed(stop: &AtomicBool) {
    while REMOVED.get() && !stop.load(Ordering::SeqCst) {
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// Keep the drain still while this device is removed, asking for the device list now and then
/// in case that was wrong. `Err` when the sign-in can't be renewed either.
async fn hold_drain_while_removed(
    app: &RenewalHost<impl SessionStore, impl Fn(&Session, &str)>,
    recheck_every: Duration,
    stop: &AtomicBool,
) -> Result<(), String> {
    let mut recheck = tokio::time::Instant::now() + recheck_every;
    while REMOVED.get() && !stop.load(Ordering::SeqCst) {
        tokio::select! {
            () = drain_wake().notified() => {}
            () = tokio::time::sleep_until(recheck) => {
                match check_if_removed(app).await {
                    Err(e) if e == SIGN_IN_EXPIRED => return Err(e),
                    Err(e) => tracing::debug!("sync drain: device list: {e}"),
                    Ok(_) => {}
                }
                recheck = tokio::time::Instant::now() + recheck_every;
            }
        }
    }
    Ok(())
}

/// [`hold_drain_while_removed`], and when the sign-in can't be renewed either, end the session
/// and remember the removal, so a restart without a sign-in still says it was removed. `Err`
/// means the drain stops.
pub async fn hold_drain_or_end_while_removed(
    app: &RenewalHost<impl SessionStore, impl Fn(&Session, &str)>,
    recheck_every: Duration,
    mark_removed: impl Fn(&Session) -> Result<(), String>,
    stop: &AtomicBool,
) -> Result<(), String> {
    let held = hold_drain_while_removed(app, recheck_every, stop).await;
    if held.is_err() {
        if let Ok(Some(s)) = load_session(&app.store) {
            let _ = mark_removed(&s);
        }
        expire_session_terminally(&app.store);
    }
    held
}
