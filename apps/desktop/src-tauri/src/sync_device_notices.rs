//! Declining a device that asks to join, what a declined device sees, ending this device's
//! sign-in at the relay, and the notice that a device was added (CRYPTO_SPEC §15.9, §15.10).

use super::*;

// ----- What the relay offers -----

/// The optional routes a relay lists in `GET /sync/info`. Older relays list neither.
#[derive(Debug, Default, Deserialize)]
struct RelayRoutes {
    #[serde(default)]
    decline: u32,
}

/// How long the answer is kept. A relay is updated rarely, and a stale "no" only hides
/// Decline for a while.
const ROUTES_KEPT: Duration = Duration::from_secs(15 * 60);

static ROUTES: Mutex<Option<(String, Instant, bool)>> = Mutex::new(None);

/// Whether the relay at `server_url` has `POST /devices/decline`. `false` when it can't be
/// asked, so Decline is only offered where it works.
pub(super) async fn relay_offers_decline(server_url: &str) -> bool {
    let server_url = base_url(server_url);
    if let Some((url, at, offers)) = ROUTES.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        if url == server_url && at.elapsed() < ROUTES_KEPT {
            return offers;
        }
    }
    let url = format!("{server_url}/sync/info");
    let answer = reqwest::Client::new()
        .get(&url)
        .timeout(Duration::from_secs(10))
        .send()
        .await;
    let Ok(resp) = answer else { return false };
    if !resp.status().is_success() {
        return false;
    }
    let offers = resp
        .json::<RelayRoutes>()
        .await
        .is_ok_and(|r| r.decline >= 1);
    *ROUTES.lock().unwrap_or_else(|e| e.into_inner()) = Some((server_url, Instant::now(), offers));
    offers
}

#[cfg(test)]
pub(super) fn forget_relay_routes() {
    *ROUTES.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

// ----- Declining -----

fn fingerprint_of(ed25519_pub_b64: &str) -> String {
    sha256_fingerprint(&B64.decode(ed25519_pub_b64.as_bytes()).unwrap_or_default())
}

/// Whether the device list this install saved for the session's account lists `fingerprint`.
/// A waiting device on it was approved before, for example on a relay that was later restored
/// from a backup, so it isn't offered Decline; and a decline of this device itself is the
/// relay's mistake.
pub(super) fn on_saved_list(s: &Session, fingerprint: &str) -> Result<bool, String> {
    let (members, _) = saved_members(&s.server_url, &s.email, Some(s.tenant_id))?;
    Ok(members
        .unwrap_or_default()
        .iter()
        .any(|m| m.fingerprint == fingerprint))
}

/// The `code` of a relay error that `send_json` reported, if it has one.
fn relay_code(error: &str) -> Option<String> {
    let body = error.split_once(": ")?.1;
    serde_json::from_str::<serde_json::Value>(body)
        .ok()?
        .get("code")?
        .as_str()
        .map(str::to_owned)
}

const REQUEST_GONE: &str = "That request is gone. It may have been approved or cancelled.";

/// Why a decline was refused, in words. `None` for an answer that means it worked.
fn decline_refused(error: &str) -> Option<String> {
    let said = match relay_code(error).as_deref() {
        // Declined already, on another device or by an earlier try whose reply was lost.
        Some("device_declined") => return None,
        Some("request_changed") => "It asked again since you looked. Check the list again.",
        Some("already_approved") => "It was already approved on another device.",
        Some("recovering") => "It signed in with the recovery code, so it can't be declined.",
        _ if error.starts_with("relay error 404") => REQUEST_GONE,
        _ => return Some(error.to_string()),
    };
    Some(said.to_string())
}

async fn post_decline(session: &Session, client_id: Uuid, request_id: Uuid) -> Result<(), String> {
    let url = format!("{}/devices/decline", base_url(&session.server_url));
    let resp = reqwest::Client::new()
        .post(&url)
        .timeout(Duration::from_secs(30))
        .bearer_auth(&session.bearer)
        .json(&serde_json::json!({ "client_id": client_id, "request_id": request_id }))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = resp.status();
    if status.is_success() {
        return Ok(());
    }
    let body = resp.text().await.unwrap_or_default();
    Err(format!("relay error {}: {}", status.as_u16(), body.trim()))
}

/// Decline the waiting device the person chose, naming the request they saw (§15.10).
pub(super) async fn decline_device(
    fingerprint: &str,
    request_id: &str,
) -> Result<SyncStatusDto, String> {
    let session = load_session()?.ok_or_else(|| "Sign in first.".to_string())?;
    let request_id = Uuid::parse_str(request_id).map_err(|_| REQUEST_GONE.to_string())?;
    let devices = devices_for_status(&session).await?;
    let target = devices
        .devices
        .into_iter()
        .find(|d| d.client_id != session.client_id && fingerprint_of(&d.ed25519_pub) == fingerprint)
        .ok_or_else(|| REQUEST_GONE.to_string())?;
    if target.status == "active" {
        return Err("It was already approved on another device.".to_string());
    }
    if target.status != "pending" && !target.declined {
        return Err(REQUEST_GONE.to_string());
    }
    if on_saved_list(&session, fingerprint)? {
        return Err(
            "That device is on your signed device list, so it can't be declined. Remove it \
             instead."
                .to_string(),
        );
    }
    let mut session = load_session()?.unwrap_or(session);
    let mut result = post_decline(&session, target.client_id, request_id).await;
    if result
        .as_ref()
        .is_err_and(|e| e.starts_with("relay error 401"))
    {
        let bearer = refresh_access_token().await.map_err(|e| match e {
            RefreshFailure::Rejected(_) => SIGN_IN_EXPIRED.to_string(),
            RefreshFailure::Network(e) | RefreshFailure::Transient(e) => e,
        })?;
        session.bearer = bearer;
        result = post_decline(&session, target.client_id, request_id).await;
    }
    if let Err(error) = result {
        if let Some(said) = decline_refused(&error) {
            return Err(said);
        }
    }
    Ok(build_status_dto(&load_session()?.unwrap_or(session)).await)
}

/// What an approval of a declined request says.
pub(super) const DECLINED_ON_ANOTHER_DEVICE: &str =
    "It was declined on another device. To join, it has to ask again.";

/// The `code` of a relay refusal's body, if it has one.
fn refusal_code(body: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()?
        .get("code")?
        .as_str()
        .map(str::to_owned)
}

/// Whether a relay refusal says the request was declined.
pub(super) fn refused_as_declined(body: &str) -> bool {
    refusal_code(body).as_deref() == Some("device_declined")
}

// ----- A declined device -----

pub(super) fn account_entry(prefix: &str, server_url: &str, email: &str) -> String {
    let anchor = anchor_account_name(server_url, email);
    format!(
        "{prefix}{}",
        anchor
            .strip_prefix(KEYCHAIN_ACCOUNT_ANCHOR_PREFIX)
            .unwrap_or(&anchor)
    )
}

/// Remembers that the relay refused this device's renewal because its request was declined,
/// so that the page still says so once the sign-in is gone, and after a restart.
pub(super) fn mark_declined(s: &Session) -> Result<(), String> {
    store_set(
        &account_entry(DECLINED_PREFIX, &s.server_url, &s.email),
        &s.client_id.to_string(),
    )
}

pub(super) fn was_declined(s: &Session) -> Result<bool, String> {
    Ok(
        store_get(&account_entry(DECLINED_PREFIX, &s.server_url, &s.email))?
            .is_some_and(|id| id == s.client_id.to_string()),
    )
}

/// A new sign-in is a new request.
pub(super) fn clear_declined(server_url: &str, email: &str) -> Result<(), String> {
    store_delete(
        &account_entry(DECLINED_PREFIX, server_url, email),
        DELETE_REASON_OVERWRITE,
    )
}

const DECLINED_PREFIX: &str = "declined-v1:";

// ----- A removed device -----

/// Remembers that this device was removed by another device (SYNC_SPEC §15.D), so that the
/// page still says so once its sign-in can't be renewed, and after a restart.
pub(super) fn mark_removed(s: &Session) -> Result<(), String> {
    store_set(
        &account_entry(REMOVED_PREFIX, &s.server_url, &s.email),
        &s.client_id.to_string(),
    )
}

pub(super) fn was_removed(s: &Session) -> Result<bool, String> {
    Ok(
        store_get(&account_entry(REMOVED_PREFIX, &s.server_url, &s.email))?
            .is_some_and(|id| id == s.client_id.to_string()),
    )
}

pub(super) fn clear_removed(server_url: &str, email: &str) -> Result<(), String> {
    store_delete(
        &account_entry(REMOVED_PREFIX, server_url, email),
        DELETE_REASON_OVERWRITE,
    )
}

const REMOVED_PREFIX: &str = "removed-v1:";

/// A new sign-in is a new request: it was neither declined nor removed.
pub(super) fn clear_refusals(server_url: &str, email: &str) -> Result<(), String> {
    clear_declined(server_url, email)?;
    clear_removed(server_url, email)
}

/// Forgetting an account on this device also forgets that it was declined or removed there
/// which devices it noticed, and what it knew of the recovery code.
pub(super) fn forget_notices(server_url: &str, email: &str) -> Result<(), String> {
    clear_refusals(server_url, email)?;
    recovery_code::forget_recovery_code_notices(server_url, email)?;
    store_delete(
        &account_entry(ADDED_PREFIX, server_url, email),
        DELETE_REASON_OVERWRITE,
    )
}

/// The relay refused a renewal. If it says another device removed this one, remember that.
/// If it says the request was declined, and the signed list doesn't hold this device's own
/// key, remember that.
pub(super) fn note_refused_renewal(s: &Session, body: &str) {
    match refusal_code(body).as_deref() {
        Some("device_removed") => {
            let _ = mark_removed(s);
            return;
        }
        Some("device_declined") => {}
        _ => return,
    }
    let listed = s
        .device_fingerprint
        .as_deref()
        .is_some_and(|fp| on_saved_list(s, fp).unwrap_or(false));
    if !listed {
        let _ = mark_declined(s);
    }
}

// ----- Signing out at the relay -----

/// End this device's sign-in at the relay (§15.8). Signing out on the device never waits for
/// this: the relay may be out of reach, and it answers the same whatever the token was.
pub(super) fn sign_out_at_relay(s: &Session) {
    let Some(refresh_token) = s.refresh_token.clone() else {
        return;
    };
    let url = format!("{}/auth/sign-out", base_url(&s.server_url));
    let send = async move {
        let _ = reqwest::Client::new()
            .post(&url)
            .timeout(Duration::from_secs(10))
            .json(&serde_json::json!({ "refresh_token": refresh_token }))
            .send()
            .await;
    };
    tauri::async_runtime::spawn(send);
}

// ----- A device was added -----

/// A device that appeared on a verified list since the one before it, until the person
/// dismisses it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AddedDevice {
    pub name: String,
    pub fingerprint: String,
}

const ADDED_PREFIX: &str = "added-devices-v1:";

pub(super) fn added_devices(s: &Session) -> Result<Vec<AddedDevice>, String> {
    store_get(&account_entry(ADDED_PREFIX, &s.server_url, &s.email))?
        .map(|json| serde_json::from_str(&json).map_err(|e| e.to_string()))
        .transpose()
        .map(Option::unwrap_or_default)
}

fn store_added(s: &Session, added: &[AddedDevice]) -> Result<(), String> {
    let name = account_entry(ADDED_PREFIX, &s.server_url, &s.email);
    if added.is_empty() {
        return store_delete(&name, DELETE_REASON_OVERWRITE);
    }
    store_set(
        &name,
        &serde_json::to_string(added).map_err(|e| e.to_string())?,
    )
}

/// After a list read from the relay was verified and saved: every member that the list saved
/// before it didn't have gets a notice. With no members saved before, as on the first read after
/// an update and on a new device's own first read, nothing is shown. Lists this device signed
/// itself don't come here.
pub(super) fn note_added(
    s: &Session,
    before: Option<&[AnchorMember]>,
    now: &[AnchorMember],
) -> Result<(), String> {
    let Some(before) = before else {
        return Ok(());
    };
    let mut added = added_devices(s)?;
    let len = added.len();
    for m in now {
        let new = !before.iter().any(|b| b.fingerprint == m.fingerprint);
        let own = s.device_fingerprint.as_deref() == Some(m.fingerprint.as_str());
        if new && !own && !added.iter().any(|a| a.fingerprint == m.fingerprint) {
            added.push(AddedDevice {
                name: m.label.clone(),
                fingerprint: m.fingerprint.clone(),
            });
        }
    }
    if added.len() == len {
        return Ok(());
    }
    store_added(s, &added)
}

pub(super) fn dismiss_added(fingerprint: &str) -> Result<(), String> {
    let s = load_session()?.ok_or_else(|| "Sign in first.".to_string())?;
    // Under the lock that saving a list takes, so a notice noted meanwhile isn't lost.
    let _guard = session_store_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut added = added_devices(&s)?;
    added.retain(|a| a.fingerprint != fingerprint);
    store_added(&s, &added)
}

/// When sync starts and every 15 minutes while it runs: read and verify the signed list, so a
/// device added elsewhere is noticed (§15.9). Pairing adds devices that never wait.
pub(super) struct ListWatch {
    next: Option<Instant>,
    in_flight: Option<tokio::task::JoinHandle<()>>,
}

/// A read that takes longer is dropped; the next one is due 15 minutes later.
const LIST_READ_LIMIT: Duration = Duration::from_secs(60);

pub(super) const LIST_WATCH_INTERVAL: Duration = Duration::from_secs(15 * 60);

impl ListWatch {
    pub(super) fn new() -> Self {
        Self {
            next: None,
            in_flight: None,
        }
    }

    /// Whether a read is running.
    #[cfg(test)]
    pub(super) fn reading(&self) -> bool {
        self.in_flight.as_ref().is_some_and(|h| !h.is_finished())
    }

    /// Whether a read is due now, at the first tick and then every interval.
    pub(super) fn due(&mut self, now: Instant) -> bool {
        if self.next.is_some_and(|next| now < next) {
            return false;
        }
        self.next = Some(now + LIST_WATCH_INTERVAL);
        true
    }

    /// Starts a read when one is due and none is running. Never waits on the network, so a
    /// relay that stops answering can't hold up the sync loop, sign-out or turning sync off.
    pub(super) fn tick(&mut self, rt: &tokio::runtime::Runtime, now: Instant) {
        if self.in_flight.as_ref().is_some_and(|h| !h.is_finished()) {
            return;
        }
        if !self.due(now) {
            return;
        }
        self.in_flight = Some(rt.spawn(async {
            match tokio::time::timeout(LIST_READ_LIMIT, read_list()).await {
                Ok(Err(e)) => tracing::warn!("sync: couldn't check the device list: {e}"),
                Err(_) => tracing::warn!("sync: checking the device list took too long"),
                Ok(Ok(())) => {}
            }
        }));
    }
}

pub(super) async fn read_list() -> Result<(), String> {
    let Some(mut session) = load_session()? else {
        return Ok(());
    };
    let vault_key = session.vault_key()?;
    reanchor_roster(&mut session, &vault_key).await?;
    recovery_code::remember_after_joining(&session).await;
    Ok(())
}
