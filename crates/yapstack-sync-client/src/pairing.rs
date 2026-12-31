// SPDX-License-Identifier: AGPL-3.0-only
//! What both sides of pairing share (CRYPTO_SPEC §15): the requests to the relay, the clock of the
//! time limits, how a device's name is shown, and the id and key made for pairing.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::time::{Duration, Instant};

use base64::Engine;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::cache::load_identity;
use crate::identity::DeviceIdentity;
use crate::relay::base_url;
use crate::renewal::RenewalHost;
use crate::secrets::{SecretStore, SessionStore, DELETE_REASON_PAIRING_RECORD};
use crate::B64;

/// Work that goes on by itself.
pub type Background = Pin<Box<dyn Future<Output = ()> + Send>>;

/// What pairing needs from the app.
///
/// What the app does itself:
///
/// - Start sync after a Yes ([`crate::pairing_staged::answer_yes`]).
/// - Call [`crate::pairing_staged::drop_staged_for_sign_in`] after every sign-in with a password, a
///   recovery code or a new account.
/// - Before it reads a code: [`crate::pairing_staged::apply_start_rules`], then refuse while
///   signed in or [`crate::pairing_staged::has_staged`].
/// - Remember used codes, keep the five-minute limit, and end a sign-in that stops between
///   `/auth/pair/finish` and [`crate::pairing_staged::stage`]. These are still in the desktop's code.
/// - Read the account's device list when sync starts and every 15 minutes (§15.9).
///
/// For an app on a phone:
///
/// - **Settle the staged record at every start**, before sync starts
///   ([`crate::pairing_staged::apply_start_rules`]). While the storage can't be read it changes
///   nothing, so call it again once it can.
/// - **Being suspended can cut work in the background short.** All it does today is end a sign-in
///   at the relay that this device has already dropped. If that is lost, the sign-in ends when
///   its 30 days are over.
/// - **Keep the staged record on the device**, as the sign-in: not in a backup, and with its key
///   in the same store. Mark the folder, not the file: each write replaces the file.
pub struct PairingHost<S: 'static, F: 'static> {
    pub renewal: &'static RenewalHost<S, F>,
    /// The file of the staged record, next to the sign-in's.
    pub staged_path: fn() -> Result<PathBuf, String>,
    /// Starts work in the background. Called with `session_store_lock` held, and at start also
    /// outside any runtime, so it must only start it.
    pub spawn: fn(Background),
    /// Called when the person said Yes and the sign-in was saved, with `session_store_lock` held:
    /// taking that lock here would wait forever. The desktop saves the enrolled fingerprints.
    pub after_yes: fn(),
}

// ----- The relay -----

/// The longest a mailbox read waits at the relay, plus room for the network.
const READ_WAIT: Duration = Duration::from_secs(35);

/// Pairing requests follow no redirect (§15.3): one could take a token to another address than
/// the one shown.
pub fn pair_http() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(READ_WAIT)
        .build()
        .map_err(|e| e.to_string())
}

/// The clock pairing's time limits use. Tests move it forward.
pub fn now() -> Instant {
    #[cfg(any(test, feature = "test-support"))]
    {
        Instant::now() + Duration::from_secs(SKEW.load(std::sync::atomic::Ordering::SeqCst))
    }
    #[cfg(not(any(test, feature = "test-support")))]
    {
        Instant::now()
    }
}

/// How far tests moved the clock; nothing outside tests.
pub fn clock_skew() -> Duration {
    #[cfg(any(test, feature = "test-support"))]
    {
        Duration::from_secs(SKEW.load(std::sync::atomic::Ordering::SeqCst))
    }
    #[cfg(not(any(test, feature = "test-support")))]
    {
        Duration::ZERO
    }
}

#[cfg(any(test, feature = "test-support"))]
static SKEW: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Moves pairing's clock forward, for tests of the time limits.
#[cfg(any(test, feature = "test-support"))]
pub fn skew_clock(by: Duration) {
    SKEW.store(by.as_secs(), std::sync::atomic::Ordering::SeqCst);
}

/// The longest answer read from `/sync/info`, a roster upload or `/auth/pair/finish`.
pub const MAX_REPLY_BYTES: usize = 1024 * 1024;

/// A reply's body, refused past `max` bytes whether or not it says its length.
pub async fn capped_body(mut resp: reqwest::Response, max: usize) -> Option<Vec<u8>> {
    if resp.content_length().is_some_and(|n| n > max as u64) {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.ok()? {
        if body.len() + chunk.len() > max {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    Some(body)
}

/// Every stop after `pair/finish` ends that sign-in at the relay.
pub async fn end_sign_in(server_url: &str, refresh_token: &str) {
    let Ok(http) = pair_http() else { return };
    let _ = http
        .post(format!("{}/auth/sign-out", base_url(server_url)))
        .timeout(Duration::from_secs(10))
        .json(&serde_json::json!({ "refresh_token": refresh_token }))
        .send()
        .await;
}

// ----- The device's name -----

/// The control and direction characters a device name loses (§15.4, "The device's name").
fn is_direction_or_control(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// Characters that show nothing.
fn is_invisible(c: char) -> bool {
    c.is_whitespace()
        || matches!(c,
            '\u{00AD}' | '\u{034F}' | '\u{115F}' | '\u{1160}' | '\u{17B4}' | '\u{17B5}'
            | '\u{180B}'..='\u{180F}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}' | '\u{3164}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}'
            | '\u{FFA0}' | '\u{FFF0}'..='\u{FFF8}' | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}' | '\u{E0000}'..='\u{E0FFF}')
}

/// How a paired or waiting device's name is shown, on both devices: the same characters
/// removed, and "Unnamed device" when nothing visible is left.
pub fn shown_device_name(label: &str) -> String {
    let kept: String = label
        .chars()
        .filter(|c| !is_direction_or_control(*c))
        .collect();
    if kept.chars().all(is_invisible) {
        return "Unnamed device".to_string();
    }
    kept
}

// ----- The id and key made for pairing -----

/// The identity N pairs with. Erased on drop.
pub struct PairingIdentity {
    pub seed: Zeroizing<[u8; 32]>,
    pub client_id: Uuid,
    /// N had this identity before; otherwise it was made for this pairing.
    pub existed: bool,
    /// The device's own id when pairing began, also when it pairs as a new device: the
    /// starting point that Yes and the start-up rules check (§15.4).
    pub started_with: Option<Uuid>,
}

/// The id and key made for pairing, as saved until Yes copies them.
#[derive(Serialize, Deserialize)]
struct SavedPairingIdentity {
    #[serde(flatten)]
    identity: DeviceIdentity,
    /// Saved by "Start again as a new device": pairing uses this id in place of the device's
    /// own, which Yes then replaces. Kept across restarts, and forgotten with the id.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    as_new_device: bool,
}

fn saved_pairing_identity(
    store: &impl SecretStore,
) -> Result<Option<SavedPairingIdentity>, String> {
    store
        .get(PAIRING_IDENTITY_ENTRY)?
        .map(|json| {
            serde_json::from_str(&json)
                .map_err(|_| "This device's pairing key couldn't be read.".to_string())
        })
        .transpose()
}

/// Makes and saves a new id and key for pairing.
pub fn new_pairing_identity(
    store: &impl SecretStore,
    as_new_device: bool,
) -> Result<DeviceIdentity, String> {
    let mut seed = Zeroizing::new([0u8; 32]);
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, seed.as_mut());
    let saved = SavedPairingIdentity {
        identity: DeviceIdentity {
            client_id: Uuid::new_v4(),
            device_sk_b64: B64.encode(*seed),
        },
        as_new_device,
    };
    store.set(
        PAIRING_IDENTITY_ENTRY,
        &serde_json::to_string(&saved).map_err(|e| e.to_string())?,
    )?;
    Ok(saved.identity)
}

/// The identity N pairs with: its own if it has one, or one made for pairing and saved.
pub fn pairing_identity(store: &impl SessionStore) -> Result<PairingIdentity, String> {
    // A key that is there but can't be read is a fault to show, not a reason to become a new
    // device.
    let own = load_identity(store)?;
    let started_with = own.as_ref().map(|id| id.client_id);
    // With an id of its own, a pairing entry that can't be read is dropped below, not shown.
    let saved = match own {
        Some(_) => saved_pairing_identity(store).ok().flatten(),
        None => saved_pairing_identity(store)?,
    };
    let as_new_device = saved.as_ref().is_some_and(|s| s.as_new_device);
    if let Some(id) = own.filter(|_| !as_new_device) {
        forget_pairing_identity(store);
        let seed = id
            .seed()
            .map_err(|_| "This device's key couldn't be read.".to_string())?;
        return Ok(PairingIdentity {
            seed: Zeroizing::new(seed),
            client_id: id.client_id,
            existed: true,
            started_with,
        });
    }
    // An id and key made for an earlier attempt are used again, so that the entry the other
    // computer added then is reused (§15.4 step 6). They are saved before M3 and kept apart
    // from the device's identity until Yes.
    let id = match saved {
        Some(saved) => saved.identity,
        None => new_pairing_identity(store, false)?,
    };
    let seed = id
        .seed()
        .map_err(|_| "This device's pairing key couldn't be read.".to_string())?;
    Ok(PairingIdentity {
        seed: Zeroizing::new(seed),
        client_id: id.client_id,
        existed: false,
        started_with,
    })
}

/// The id and key made for pairing a device that had none, until Yes copies them.
const PAIRING_IDENTITY_ENTRY: &str = "pairing-identity-v1";

/// Forget the id and key made for pairing: Yes copied them, No drops them, or the device has
/// its own. Deleted only when there is one: every sign-in comes here, and a credential delete
/// is logged.
pub fn forget_pairing_identity(store: &impl SecretStore) {
    if matches!(store.get(PAIRING_IDENTITY_ENTRY), Ok(None)) {
        return;
    }
    let _ = store.delete(PAIRING_IDENTITY_ENTRY, DELETE_REASON_PAIRING_RECORD);
}
