//! The desktop's side of declining a device, a refused renewal, signing out at the relay, and what
//! this install remembers of them, which is in `yapstack_sync_client` (`device_notices`,
//! `device_watch` and `remembered`).

use super::*;
use yapstack_sync_client::device_notices;
#[cfg(test)]
pub(super) use yapstack_sync_client::device_notices::forget_relay_routes;
pub(super) use yapstack_sync_client::device_notices::relay_offers_decline;
#[cfg(test)]
pub(super) use yapstack_sync_client::relay::DECLINED_ON_ANOTHER_DEVICE;
#[cfg(test)]
pub(super) use yapstack_sync_client::remembered::account_entry;

// ----- The shared functions with what they need from the desktop -----

pub(super) fn on_saved_list(s: &Session, fingerprint: &str) -> Result<bool, String> {
    device_notices::on_saved_list(&DesktopStore, s, fingerprint)
}

pub(super) async fn decline_device(
    fingerprint: &str,
    request_id: &str,
) -> Result<SyncStatusDto, String> {
    let session = device_notices::decline_device(&RENEWAL, fingerprint, request_id).await?;
    Ok(build_status_dto(&session).await)
}

pub(super) fn note_refused_renewal(s: &Session, body: &str) {
    device_notices::note_refused_renewal(&DesktopStore, s, body)
}

pub(super) fn sign_out_at_relay(s: &Session) {
    device_notices::sign_out_at_relay(s, pairing_staged::PAIRING.spawn)
}

// ----- What is remembered: the shared functions on this app's store -----

pub(super) fn mark_declined(s: &Session) -> Result<(), String> {
    remembered::mark_declined(&DesktopStore, s)
}

pub(super) fn was_declined(s: &Session) -> Result<bool, String> {
    remembered::was_declined(&DesktopStore, s)
}

pub(super) fn mark_removed(s: &Session) -> Result<(), String> {
    remembered::mark_removed(&DesktopStore, s)
}

pub(super) fn was_removed(s: &Session) -> Result<bool, String> {
    remembered::was_removed(&DesktopStore, s)
}

pub(super) fn clear_removed(server_url: &str, email: &str) -> Result<(), String> {
    remembered::clear_removed(&DesktopStore, server_url, email)
}

pub(super) fn clear_refusals(server_url: &str, email: &str) -> Result<(), String> {
    remembered::clear_refusals(&DesktopStore, server_url, email)
}

pub(super) fn forget_notices(server_url: &str, email: &str) -> Result<(), String> {
    remembered::forget_notices(&DesktopStore, server_url, email)
}

pub(super) fn added_devices(s: &Session) -> Result<Vec<AddedDevice>, String> {
    remembered::added_devices(&DesktopStore, s)
}

pub(super) fn note_added(
    s: &Session,
    before: Option<&[AnchorMember]>,
    now: &[AnchorMember],
) -> Result<(), String> {
    remembered::note_added(&DesktopStore, s, before, now)
}

pub(super) fn dismiss_added(fingerprint: &str) -> Result<(), String> {
    remembered::dismiss_added(&DesktopStore, fingerprint)
}

// ----- A device was added: the sync loop reads the list, tests do it here -----

#[cfg(test)]
pub(super) async fn read_list() -> Result<(), String> {
    yapstack_sync_client::device_watch::read_list(&DesktopStore, drain_host().after_list_read).await
}
