//! The desktop's store passed to `yapstack_sync_client::saved_list`, which keeps what this install
//! remembers about an account's signed device list.

use super::*;
pub(super) use yapstack_sync_client::remembered::anchor_account_name;
use yapstack_sync_client::saved_list;
pub use yapstack_sync_client::saved_list::RefusedDeviceListDto;
pub(super) use yapstack_sync_client::saved_list::{
    accept_refused_list, refused_device_list, ListNotRead, PairedAccountRefused,
};
#[cfg(test)]
pub(super) use yapstack_sync_client::saved_list::{ListRefused, ServedDeviceMark};

pub(super) fn fill_list_key() -> Result<(), String> {
    saved_list::fill_list_key(&DesktopStore)
}

pub(super) fn knows_account(s: &Session) -> Result<bool, String> {
    saved_list::knows_account(&DesktopStore, s)
}

pub(super) fn forget_account_anchor(server_url: &str, email: &str) -> Result<(), String> {
    saved_list::forget_account_anchor(&DesktopStore, server_url, email)
}

/// Delete every anchor of the account, for tests that start from nothing.
#[cfg(test)]
pub(super) fn clear_account_anchor(server_url: &str, email: &str) -> Result<(), String> {
    for name in anchor_names(server_url, email) {
        store_delete(&name, DELETE_REASON_SIGN_OUT)?;
    }
    Ok(())
}

pub(super) fn saved_members(
    server_url: &str,
    email: &str,
    tenant: Option<Uuid>,
) -> Result<(Option<Vec<AnchorMember>>, Vec<AnchorMember>), String> {
    saved_list::saved_members(&DesktopStore, server_url, email, tenant)
}

pub(super) fn store_anchor(s: &Session, roster: Option<&SignedRoster>) -> Result<(), String> {
    saved_list::store_anchor(&DesktopStore, s, roster)
}

#[cfg(test)]
pub(super) fn salt_is_unexpected(
    server_url: &str,
    email: &str,
    served: &[u8],
) -> Result<bool, String> {
    saved_list::salt_is_unexpected(&DesktopStore, server_url, email, served)
}

pub(super) fn store_session_and_cache_locked(s: &Session) -> Result<(), String> {
    saved_list::store_session_and_cache_locked(&DesktopStore, s)
}

#[cfg(test)]
pub(super) fn store_account_anchor(
    server_url: &str,
    email: &str,
    anchor: &AccountAnchor,
) -> Result<(), String> {
    let json = serde_json::to_string(anchor).map_err(|e| e.to_string())?;
    store_set(&anchor_account_name(server_url, email), &json)
}

#[cfg(test)]
pub(super) fn load_account_anchor(
    server_url: &str,
    email: &str,
) -> Result<Option<AccountAnchor>, String> {
    store_get(&anchor_account_name(server_url, email))?
        .map(|json| serde_json::from_str(&json).map_err(|e| e.to_string()))
        .transpose()
}

pub(super) async fn reanchor_roster(session: &mut Session) -> Result<SignedRoster, String> {
    saved_list::reanchor_roster(&DesktopStore, session).await
}

pub(super) async fn reanchor_following(session: &mut Session) -> Result<SignedRoster, String> {
    saved_list::reanchor_following(&DesktopStore, session).await
}

pub(super) async fn read_and_save_list(session: &mut Session) -> Result<SignedRoster, ListNotRead> {
    saved_list::read_and_save_list(&DesktopStore, session).await
}

pub(super) fn save_uploaded_list(
    session: &mut Session,
    roster: &SignedRoster,
    fingerprint: &str,
) -> Result<(), String> {
    saved_list::save_uploaded_list(&DesktopStore, session, roster, fingerprint)
}

pub(super) fn persist_account_anchor(s: &Session) -> Result<(), String> {
    saved_list::persist_account_anchor(&DesktopStore, s)
}

pub(super) fn rename_account_anchor(s: &Session) -> Result<(), String> {
    saved_list::rename_account_anchor(&DesktopStore, s)
}

#[cfg(test)]
pub(super) fn store_signed_in(
    session: &Session,
    roster: &SignedRoster,
    first_list: bool,
) -> Result<(), String> {
    saved_list::store_signed_in(&DesktopStore, session, roster, first_list, after_sign_in)
        .map(|_| ())
}

pub(super) fn check_paired_account_locked(
    session: &Session,
    roster: &SignedRoster,
) -> Result<(), PairedAccountRefused> {
    saved_list::check_paired_account_locked(&DesktopStore, session, roster)
}
