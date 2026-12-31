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
use yapstack_crypto::pairing::{self as pc, PairError};
use zeroize::Zeroizing;

use crate::cache::{load_identity, load_session};
use crate::identity::DeviceIdentity;
use crate::relay::base_url;
use crate::renewal::{refresh_access_token, RenewalHost, SIGN_IN_EXPIRED, UNREACHABLE};
use crate::secrets::{SecretStore, SessionStore, DELETE_REASON_PAIRING_RECORD};
use crate::sign_in;
use crate::types::Session;
use crate::B64;

/// Work that goes on by itself.
pub type Background = Pin<Box<dyn Future<Output = ()> + Send>>;

/// What pairing needs from the app.
///
/// What the app does itself:
///
/// - Start sync after a Yes ([`crate::new_device::answer_yes`]).
/// - Call [`crate::new_device::drop_staged_for_sign_in`] after every sign-in with a password, a
///   recovery code or a new account.
/// - Run the sync loop ([`crate::drain::spawn_drain`]), which reads the account's device list when
///   it starts and every 15 minutes (§15.9).
///
/// For an app on a phone:
///
/// - **Settle the staged record at every start**, before sync starts
///   ([`crate::new_device::apply_start_rules`]). While the storage can't be read it changes
///   nothing, so call it again once it can.
/// - **Being suspended can cut work in the background short.** Two things run there. One ends a
///   sign-in at the relay that this device has already dropped: if that is lost, the sign-in ends
///   when its 30 days are over. The other is the pairing itself
///   ([`crate::new_device::accept_relay`]). While the app is suspended it stands still, and when
///   the app goes on, so does it, until its limit or the relay's ends it. If the app is ended
///   before the record is staged, nothing of the pairing is left but the id made for it, and the
///   next code uses that id again. The other computer may have added this device by then, and says
///   that it didn't finish. If the relay had signed this device in already, that sign-in can stay
///   open there for up to 30 days (§15.4).
/// - **Keep the staged record on the device**, as the sign-in: not in a backup, and with its key
///   in the same store. Mark the folder, not the file: each write replaces the file.
pub struct PairingHost<S: 'static, F: 'static> {
    pub renewal: &'static RenewalHost<S, F>,
    /// The file of the staged record, next to the sign-in's.
    pub staged_path: fn() -> Result<PathBuf, String>,
    /// Starts work in the background. Called with `session_store_lock` held, and at start also
    /// outside any runtime, so it must only start it.
    pub spawn: fn(Background),
    /// This device's name, as the other one will show it. Asked in the background, once a pairing
    /// starts.
    pub device_name: fn() -> String,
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

/// Every `/pair/` request names the session here, so proxy access logs don't collect it.
const PAIR_SESSION_HEADER: &str = "x-yapstack-pair-session";

/// Each side's limit, from the moment the code is made or read.
pub const SESSION_LIMIT: Duration = Duration::from_secs(5 * 60);

/// A request that failed on the way is sent again with the same bytes, at most this often.
const SEND_TRIES: usize = 3;

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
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

// ----- One pairing at the relay -----

/// The relay's answer to the account password.
pub enum PasswordAnswer {
    Wrap(Vec<u8>),
    Wrong,
    Stop(String),
}

/// What ended a pairing, in words for the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairStop(pub String);

impl PairStop {
    pub fn new(said: &str) -> Self {
        Self(said.to_string())
    }
}

/// In T's words: it makes the codes.
pub const MAKE_A_NEW_CODE: &str = "Pairing stopped. Make a new code.";
pub const TIMED_OUT: &str = "Pairing took too long. Make a new code.";
/// In N's words: the other computer makes the codes.
pub(crate) const NEW_CODE_THERE: &str = "Pairing stopped. Make a new code on your other computer.";
pub(crate) const TIMED_OUT_THERE: &str =
    "Pairing took too long. Make a new code on your other computer.";

/// In T's words. N has `stopped_on_n` in [`crate::pairing_new`].
impl From<PairError> for PairStop {
    fn from(e: PairError) -> Self {
        match e {
            PairError::WrongDigits => {
                Self::new("The number didn't match, so pairing stopped. Make a new code.")
            }
            _ => Self::new(MAKE_A_NEW_CODE),
        }
    }
}

/// Why a request of T's got no answer.
enum NoAnswer {
    /// It, or its reply, was lost on the way.
    Lost,
    /// T's sign-in couldn't be read or renewed, and this says why.
    SignIn(PairStop),
}

impl From<NoAnswer> for PairStop {
    fn from(why: NoAnswer) -> Self {
        match why {
            NoAnswer::Lost => Self::new(UNREACHABLE),
            NoAnswer::SignIn(why) => why,
        }
    }
}

pub fn relay_said(status: reqwest::StatusCode, body: &str) -> String {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("code")?.as_str().map(str::to_owned))
        .unwrap_or_else(|| status.as_u16().to_string())
}

/// Renews T's access token, or says why that failed.
pub async fn renew(
    app: &PairingHost<impl SessionStore, impl Fn(&Session, &str)>,
) -> Result<(), PairStop> {
    match refresh_access_token(app.renewal).await {
        Ok(_) => Ok(()),
        Err(failure) => Err(PairStop(sign_in::not_renewed(failure))),
    }
}

/// One pairing session at the relay.
pub struct Mailbox<S: 'static, F: 'static> {
    app: &'static PairingHost<S, F>,
    http: reqwest::Client,
    base: String,
    session: String,
    /// T's slots need its access token, read from the session for every request because the
    /// sync loop renews it. N's slots need none.
    opener: bool,
}

// Not derived: that would ask the same of `S` and `F`.
impl<S, F> Clone for Mailbox<S, F> {
    fn clone(&self) -> Self {
        Self {
            app: self.app,
            http: self.http.clone(),
            base: self.base.clone(),
            session: self.session.clone(),
            opener: self.opener,
        }
    }
}

impl<S: SessionStore, F: Fn(&Session, &str)> Mailbox<S, F> {
    pub fn new(
        app: &'static PairingHost<S, F>,
        server_url: &str,
        session_id: &[u8; 16],
        opener: bool,
    ) -> Result<Self, String> {
        Ok(Self {
            app,
            http: pair_http()?,
            base: base_url(server_url),
            session: hex(session_id),
            opener,
        })
    }

    fn stopped(&self) -> PairStop {
        PairStop::new(if self.opener {
            MAKE_A_NEW_CODE
        } else {
            NEW_CODE_THERE
        })
    }

    fn timed_out(&self) -> PairStop {
        PairStop::new(if self.opener {
            TIMED_OUT
        } else {
            TIMED_OUT_THERE
        })
    }

    /// The error is that the sign-in can't be read, or that it is another one by now: T waits for
    /// the last message for up to five minutes, and may sign out and in elsewhere meanwhile. Then
    /// nothing is sent, and that sign-in isn't renewed.
    fn request(
        &self,
        method: reqwest::Method,
        path: &str,
    ) -> Result<reqwest::RequestBuilder, PairStop> {
        let req = self
            .http
            .request(method, format!("{}{path}", self.base))
            .header(PAIR_SESSION_HEADER, &self.session);
        if !self.opener {
            return Ok(req);
        }
        match load_session(&self.app.renewal.store).map_err(PairStop)? {
            Some(s) if base_url(&s.server_url) == self.base => Ok(req.bearer_auth(s.bearer)),
            Some(_) => Err(PairStop::new(SIGN_IN_EXPIRED)),
            None => Ok(req),
        }
    }

    /// Sends what `make` builds. If T's access token ran out, renews it once and sends the same
    /// request again (§15.8).
    async fn send_renewing(
        &self,
        make: impl Fn() -> Result<reqwest::RequestBuilder, PairStop>,
    ) -> Result<reqwest::Response, NoAnswer> {
        let send = || async {
            let sent = make().map_err(NoAnswer::SignIn)?.send().await;
            sent.map_err(|_| NoAnswer::Lost)
        };
        let resp = send().await?;
        if self.opener && resp.status() == reqwest::StatusCode::UNAUTHORIZED {
            renew(self.app).await.map_err(NoAnswer::SignIn)?;
            return send().await;
        }
        Ok(resp)
    }

    /// `POST /pair/session`: T opens the session its code names.
    pub async fn open(&self) -> Result<(), PairStop> {
        let resp = self
            .send_renewing(|| self.request(reqwest::Method::POST, "/pair/session"))
            .await?;
        if resp.status().is_success() {
            return Ok(());
        }
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        Err(match status.as_u16() {
            401 => PairStop::new(SIGN_IN_EXPIRED),
            429 => PairStop::new("Too many pairing attempts. Wait a few minutes and try again."),
            _ => {
                tracing::warn!(
                    code = %relay_said(status, &body),
                    "pairing: the relay refused to open the session"
                );
                PairStop::new("Your Relay refused to start pairing. Try again later.")
            }
        })
    }

    /// `POST /pair/password`: the relay checks the account password typed on T and returns
    /// the password wrap (§15.8). A wrong password is 403 `wrong_password`; a 401 is T's
    /// access token, renewed once like every other request T makes.
    pub async fn password_wrap(&self, auth_key_b64: &str) -> PasswordAnswer {
        let body = serde_json::json!({ "auth_key": auth_key_b64 });
        let sent = self
            .send_renewing(|| {
                let req = self.request(reqwest::Method::POST, "/pair/password")?;
                Ok(req.json(&body))
            })
            .await;
        let resp = match sent {
            Ok(resp) => resp,
            Err(why) => return PasswordAnswer::Stop(PairStop::from(why).0),
        };
        match resp.status().as_u16() {
            200 => {}
            401 => return PasswordAnswer::Stop(SIGN_IN_EXPIRED.to_string()),
            403 => {
                let status = resp.status();
                let said = capped_body(resp, MAX_REPLY_BYTES)
                    .await
                    .map(|b| String::from_utf8_lossy(&b).into_owned())
                    .unwrap_or_default();
                let code = serde_json::from_str::<serde_json::Value>(&said)
                    .ok()
                    .and_then(|v| v["code"].as_str().map(str::to_string));
                if code.as_deref() == Some("wrong_password") {
                    return PasswordAnswer::Wrong;
                }
                tracing::warn!(
                    code = %relay_said(status, &said),
                    "pairing: the relay refused the password check"
                );
                return PasswordAnswer::Stop(
                    "Your Relay refused the password check. Try again later.".to_string(),
                );
            }
            429 => {
                return PasswordAnswer::Stop(
                    "Too many tries. Wait a few minutes and try again.".to_string(),
                )
            }
            404 => return PasswordAnswer::Stop(MAKE_A_NEW_CODE.to_string()),
            _ => return PasswordAnswer::Stop(UNREACHABLE.to_string()),
        }
        let wrap = capped_body(resp, MAX_REPLY_BYTES)
            .await
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .and_then(|v| {
                B64.decode(v["wrapped_vault_key_password"].as_str()?.as_bytes())
                    .ok()
            });
        match wrap {
            Some(wrap) => PasswordAnswer::Wrap(wrap),
            None => PasswordAnswer::Stop(UNREACHABLE.to_string()),
        }
    }

    /// `DELETE /pair/session`. Nothing to do if it fails: the relay ends it at its own limit.
    pub async fn cancel(&self) {
        if let Ok(req) = self.request(reqwest::Method::DELETE, "/pair/session") {
            let _ = req.timeout(Duration::from_secs(10)).send().await;
        }
    }

    /// `PUT /pair/message?slot=`. A lost reply is retried with the same bytes, which the relay
    /// counts once.
    pub async fn write(&self, slot: u8, message: &[u8]) -> Result<(), PairStop> {
        for _ in 0..SEND_TRIES {
            let sent = self
                .send_renewing(|| {
                    let path = format!("/pair/message?slot={slot}");
                    Ok(self
                        .request(reqwest::Method::PUT, &path)?
                        .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
                        .body(message.to_vec()))
                })
                .await;
            match sent {
                Ok(resp) if resp.status().is_success() => return Ok(()),
                Ok(_) => return Err(self.stopped()),
                Err(NoAnswer::Lost) => continue,
                Err(NoAnswer::SignIn(why)) => return Err(why),
            }
        }
        Err(PairStop::new(UNREACHABLE))
    }

    /// `GET /pair/message?slot=`, asked again until the message is there or `deadline` passes.
    /// Stops reading a reply at [`pc::MAX_MESSAGE_BYTES`].
    pub async fn read(&self, slot: u8, deadline: Instant) -> Result<Vec<u8>, PairStop> {
        let mut failures = 0;
        loop {
            if now() >= deadline {
                return Err(self.timed_out());
            }
            let sent = self
                .request(reqwest::Method::GET, &format!("/pair/message?slot={slot}"))?
                .send()
                .await;
            let mut resp = match sent {
                Ok(resp) => resp,
                Err(_) if failures < SEND_TRIES => {
                    failures += 1;
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    continue;
                }
                Err(_) => return Err(PairStop::new(UNREACHABLE)),
            };
            match resp.status().as_u16() {
                // The relay holds a read for up to 25 seconds; this only spaces out a relay
                // that answers at once.
                204 => {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    continue;
                }
                200 => {}
                _ => return Err(self.stopped()),
            }
            if resp
                .content_length()
                .is_some_and(|n| n > pc::MAX_MESSAGE_BYTES as u64)
            {
                return Err(self.stopped());
            }
            let mut message = Vec::new();
            while let Some(chunk) = resp.chunk().await.map_err(|_| PairStop::new(UNREACHABLE))? {
                if message.len() + chunk.len() > pc::MAX_MESSAGE_BYTES {
                    return Err(self.stopped());
                }
                message.extend_from_slice(&chunk);
            }
            return Ok(message);
        }
    }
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
pub(crate) fn new_pairing_identity(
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
pub(crate) fn pairing_identity(store: &impl SessionStore) -> Result<PairingIdentity, String> {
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
pub(crate) fn forget_pairing_identity(store: &impl SecretStore) {
    if matches!(store.get(PAIRING_IDENTITY_ENTRY), Ok(None)) {
        return;
    }
    let _ = store.delete(PAIRING_IDENTITY_ENTRY, DELETE_REASON_PAIRING_RECORD);
}

/// Test seam: what only the pairing itself does.
#[cfg(any(test, feature = "test-support"))]
pub mod unchecked {
    use super::*;

    pub fn forget_pairing_identity(store: &impl SecretStore) {
        super::forget_pairing_identity(store)
    }
}
