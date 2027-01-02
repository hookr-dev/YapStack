// SPDX-License-Identifier: AGPL-3.0-only
//! The new device's side of pairing (CRYPTO_SPEC §15.4): it reads the code, shows the number and
//! signs in. What it receives goes into a staged record ([`crate::pairing_staged`]) until the
//! question in step 14 is answered; nothing reaches the session, identity or anchors before then.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use yapstack_crypto::pairing::{
    self as pc, GrantReply, NewShowing, PairError, PairingCode, Refusal, RelayAddress,
};
use yapstack_crypto::roster::SignedRoster;
use yapstack_crypto::rotation::Keyring;
use zeroize::Zeroizing;

use crate::cache::load_session;
use crate::device_list::{sha256_fingerprint, verify_roster_signed};
use crate::keys::open_served_keyring;
use crate::pairing::*;
use crate::pairing_staged::{
    apply_start_rules, has_staged, stage, unix_now, StageRefused, StagedQuestionDto, StagedRecord,
};
use crate::relay::base_url;
use crate::renewal::UNREACHABLE;
use crate::secrets::{SecretStore, SessionStore};
use crate::types::Session;
use crate::B64;

// ----- Used codes -----

const USED_SESSIONS: &str = "pair-used-sessions-v1";
const USED_KEPT: Duration = Duration::from_secs(60 * 60);

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn used_sessions(store: &impl SecretStore) -> Vec<(String, u64)> {
    let now = now_secs();
    store
        .get(USED_SESSIONS)
        .ok()
        .flatten()
        .and_then(|json| serde_json::from_str::<Vec<(String, u64)>>(&json).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, at)| now.saturating_sub(*at) < USED_KEPT.as_secs())
        .collect()
}

/// N refuses a session id it used in the last hour, across restarts (§15.4).
pub fn session_was_used(store: &impl SecretStore, session_id: &[u8; 16]) -> bool {
    let id = hex(session_id);
    used_sessions(store).iter().any(|(used, _)| *used == id)
}

/// Remembered before N sends anything for it.
pub fn remember_session(store: &impl SecretStore, session_id: &[u8; 16]) -> Result<(), String> {
    let mut used = used_sessions(store);
    used.push((hex(session_id), now_secs()));
    store.set(
        USED_SESSIONS,
        &serde_json::to_string(&used).map_err(|e| e.to_string())?,
    )
}

// ----- N: the device that reads the code -----

/// N's words for a stop. `?` alone would take T's.
fn stopped_on_n(_: PairError) -> PairStop {
    PairStop::new(NEW_CODE_THERE)
}

/// Where N's side of a pairing is, for the screen.
/// Has no derived `Debug`: it carries the number. Fields with more than one word are renamed
/// one by one, as on [`TrustedPairingDto`].
#[derive(Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase", tag = "phase")]
pub enum NewPairingDto {
    /// The code was read. N shows the relay and waits for the person to accept it.
    Read {
        relay: String,
        #[serde(rename = "plainHttp")]
        plain_http: bool,
    },
    /// Talking to the other computer.
    Connecting,
    /// The number to type on the other computer, and this device's name as it will show there.
    Showing {
        number: String,
        name: String,
    },
    /// Signed in, checked, and staged; the question in step 14 comes next.
    Joined {
        number: String,
        name: String,
        email: String,
        relay: String,
    },
    /// A saved anchor at this address and email names another account (CRYPTO_SPEC §15.4).
    /// Nothing was staged. The way out is "Forget this account on this device", then a new
    /// code.
    KnowsAnotherAccount {
        relay: String,
        /// The saved address the account is known under, for "Forget this account".
        #[serde(rename = "serverUrl")]
        server_url: String,
        email: String,
    },
    /// The other computer couldn't add this device: its id belongs to another account here.
    /// With `own_id`, the id is this device's own, and "Start again as a new device" is the
    /// way on. Otherwise the id was made for pairing and is replaced already, so a new code
    /// works.
    OtherAccount {
        #[serde(rename = "ownId")]
        own_id: bool,
    },
    Stopped {
        reason: String,
    },
}

/// Only the phase, never the number.
impl std::fmt::Debug for NewPairingDto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Read { .. } => "Read",
            Self::Connecting => "Connecting",
            Self::Showing { .. } => "Showing",
            Self::Joined { .. } => "Joined",
            Self::KnowsAnotherAccount { .. } => "KnowsAnotherAccount",
            Self::OtherAccount { .. } => "OtherAccount",
            Self::Stopped { .. } => "Stopped",
        })
    }
}

struct NewSession {
    session_id: [u8; 16],
    code: Option<PairingCode>,
    started: Instant,
    shown: NewPairingDto,
    /// Set when the person leaves, reads another code, or the five minutes end. The task then
    /// stops before signing in and before staging, and ends any sign-in it already has. Once
    /// the record is staged, leaving is "Not now".
    cancelled: Arc<AtomicBool>,
}

impl NewSession {
    fn end(self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }
}

/// "Start again as a new device" (PC15), after the other computer said this device's own id
/// belongs to another account. A fresh id is made and saved for the next pairing, so the
/// choice holds across a restart.
pub fn start_as_new_device(store: &impl SecretStore) -> Result<(), String> {
    forget_pairing_identity(store);
    new_pairing_identity(store, true).map(|_| ())
}

/// Test seam: the point of the pairing at which its task stands still, as if the app had ended
/// there. 0 is nowhere.
#[cfg(any(test, feature = "test-support"))]
pub static END_AT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
#[cfg(any(test, feature = "test-support"))]
pub static ENDED: AtomicBool = AtomicBool::new(false);

async fn ends_at(point: u8) {
    #[cfg(any(test, feature = "test-support"))]
    if END_AT.load(Ordering::SeqCst) == point {
        ENDED.store(true, Ordering::SeqCst);
        std::future::pending::<()>().await;
    }
    #[cfg(not(any(test, feature = "test-support")))]
    let _ = point;
}

static NEW: tokio::sync::Mutex<Option<NewSession>> = tokio::sync::Mutex::const_new(None);

/// Step 3: read a pasted or scanned code. N sends nothing yet.
pub async fn read_code(
    app: &PairingHost<impl SessionStore, impl Fn(&Session, &str)>,
    text: &str,
) -> Result<NewPairingDto, String> {
    if load_session(&app.renewal.store)?.is_some() {
        return Err("This device is already signed in to sync.".to_string());
    }
    // A record left by a stop is settled first, as at start.
    apply_start_rules(app);
    if has_staged(app) {
        return Err("Answer the question about the last pairing on this device first.".to_string());
    }
    let code = PairingCode::parse(text.trim()).map_err(|e| match e {
        PairError::UnsupportedVersion => {
            "This code is from a newer version. Update YapStack and try again.".to_string()
        }
        _ => "That isn't a pairing code. Copy the whole code from your other computer.".to_string(),
    })?;
    let session_id = *code.session_id();
    if session_was_used(&app.renewal.store, &session_id) {
        return Err(
            "This code was used already. Make a new code on your other computer.".to_string(),
        );
    }
    let dto = NewPairingDto::Read {
        relay: code.relay().shown().to_string(),
        plain_http: code.relay().is_plain_http(),
    };
    let old = NEW.lock().await.replace(NewSession {
        session_id,
        code: Some(code),
        started: now(),
        shown: dto.clone(),
        cancelled: Arc::new(AtomicBool::new(false)),
    });
    if let Some(old) = old {
        old.end();
    }
    Ok(dto)
}

/// Steps 4 to 13, once the person accepted the relay.
pub async fn accept_relay<S, F>(app: &'static PairingHost<S, F>) -> Result<NewPairingDto, String>
where
    S: SessionStore + Sync,
    F: Fn(&Session, &str) + Sync,
{
    let (code, session_id, started, cancelled) = {
        let mut slot = NEW.lock().await;
        let n = slot.as_mut().ok_or_else(|| NEW_CODE_THERE.to_string())?;
        let code = n.code.take().ok_or_else(|| NEW_CODE_THERE.to_string())?;
        n.shown = NewPairingDto::Connecting;
        (code, n.session_id, n.started, n.cancelled.clone())
    };
    remember_session(&app.renewal.store, &session_id)?;
    let server_url = code.relay().as_str().to_string();
    let mailbox = Mailbox::new(app, &server_url, &session_id, false)?;
    (app.spawn)(Box::pin(async move {
        let identity = match pairing_identity(&app.renewal.store) {
            Ok(identity) => identity,
            Err(e) => {
                if let Some(n) = NEW.lock().await.as_mut() {
                    n.shown = NewPairingDto::Stopped { reason: e };
                }
                return;
            }
        };
        let existed = identity.existed;
        let result = new_flow(
            app,
            code,
            &mailbox,
            started + SESSION_LIMIT,
            session_id,
            identity,
            (app.device_name)(),
            cancelled.clone(),
        )
        .await;
        let mut slot = NEW.lock().await;
        let current = slot
            .as_mut()
            .filter(|n| n.session_id == session_id && !cancelled.load(Ordering::SeqCst));
        let Some(n) = current else {
            // Nobody waits for this result any more. A staged record stays for the question
            // at the next start, as after "Not now"; anything earlier ended its own sign-in.
            return;
        };
        let relay = |url: &str| {
            RelayAddress::from_saved(url)
                .map(|a| a.shown().to_string())
                .unwrap_or_default()
        };
        match result {
            Ok(Flow::Staged(q)) => {
                n.shown = NewPairingDto::Joined {
                    number: q.number,
                    name: q.name,
                    email: q.email,
                    relay: q.relay,
                };
            }
            Ok(Flow::KnowsAnotherAccount { server_url, email }) => {
                n.shown = NewPairingDto::KnowsAnotherAccount {
                    relay: relay(&server_url),
                    server_url,
                    email,
                }
            }
            Ok(Flow::OtherAccount) => {
                // An id made for pairing that another account knows is no use: the next
                // attempt makes a new one.
                if !existed {
                    forget_pairing_identity(&app.renewal.store);
                }
                n.shown = NewPairingDto::OtherAccount { own_id: existed }
            }
            Err(why) => n.shown = NewPairingDto::Stopped { reason: why.0 },
        }
    }));
    Ok(NewPairingDto::Connecting)
}

pub enum Flow {
    /// Staged; the question comes next.
    Staged(StagedQuestionDto),
    /// The other computer's relay refused: this id belongs to another account there.
    OtherAccount,
    /// This device's saved anchors name another account at this address.
    KnowsAnotherAccount { server_url: String, email: String },
}

#[allow(clippy::too_many_arguments)]
pub async fn new_flow<S: SessionStore, F: Fn(&Session, &str)>(
    app: &PairingHost<S, F>,
    code: PairingCode,
    mailbox: &Mailbox<S, F>,
    deadline: Instant,
    session_id: [u8; 16],
    identity: PairingIdentity,
    label: String,
    cancelled: Arc<AtomicBool>,
) -> Result<Flow, PairStop> {
    let PairingIdentity {
        seed,
        client_id,
        existed,
        started_with,
    } = identity;
    let server_url = code.relay().as_str().to_string();
    let (m1, waiting) = pc::NewWaiting::start(code).map_err(stopped_on_n)?;
    ends_at(1).await;
    mailbox.write(1, &m1).await?;
    let m2 = mailbox.read(2, deadline).await?;
    let identity = pc::DeviceIdentity {
        client_id: *client_id.as_bytes(),
        signing_seed: &seed,
        label: &label,
        platform: std::env::consts::OS,
    };
    ends_at(2).await;
    let (m3, committed) = waiting
        .read_commitment(&m2, &identity)
        .map_err(stopped_on_n)?;
    mailbox.write(3, &m3).await?;
    ends_at(3).await;
    let m4 = mailbox.read(4, deadline).await?;
    ends_at(4).await;
    let showing: NewShowing = committed.read_reveal(&m4).map_err(stopped_on_n)?;
    let number = showing.digits().to_string();
    let name = shown_device_name(showing.device_name());
    {
        let mut slot = NEW.lock().await;
        if let Some(n) = slot.as_mut().filter(|n| n.session_id == session_id) {
            n.shown = NewPairingDto::Showing {
                number: number.clone(),
                name: name.clone(),
            };
        }
    }
    let m5 = mailbox.read(5, deadline).await?;
    ends_at(5).await;
    let granted = match showing.read_grant(&m5).map_err(stopped_on_n)? {
        GrantReply::Granted(g) => g,
        GrantReply::Refused(Refusal::OtherAccount) => return Ok(Flow::OtherAccount),
    };
    if cancelled.load(Ordering::SeqCst) || now() >= deadline {
        return Err(PairStop::new(NEW_CODE_THERE));
    }
    let proof = granted.signin_proof();
    let finished = pair_finish(
        &server_url,
        &granted.grant().email,
        &session_id,
        client_id,
        &proof,
        deadline,
        &cancelled,
    )
    .await?;
    ends_at(6).await;
    let public_key = SigningKey::from_bytes(&seed).verifying_key().to_bytes();
    let checked = check_against_grant(granted.grant(), &finished, client_id, &public_key);
    let (roster, roster_fingerprint, earlier) = match checked {
        Ok(ok) => ok,
        Err(why) => {
            end_sign_in(&server_url, &finished.refresh_token).await;
            return Err(why);
        }
    };
    let (m6, grant) = match granted.finish() {
        Ok(done) => done,
        Err(e) => {
            end_sign_in(&server_url, &finished.refresh_token).await;
            return Err(stopped_on_n(e));
        }
    };
    // Left meanwhile: nothing is staged, and the other computer must not hear that setup
    // finished.
    if cancelled.load(Ordering::SeqCst) {
        end_sign_in(&server_url, &finished.refresh_token).await;
        return Err(PairStop::new(NEW_CODE_THERE));
    }
    let email = grant.email.clone();
    let mut record = StagedRecord {
        session: Session {
            server_url: server_url.clone(),
            email: email.clone(),
            vault_key_b64: B64.encode(*grant.vault_key),
            epoch: grant.vault_key_epoch,
            tenant_id: Uuid::from_bytes(grant.tenant_id),
            bearer: finished.access_token.to_string(),
            refresh_token: Some(finished.refresh_token.to_string()),
            device_fingerprint: Some(sha256_fingerprint(&public_key)),
            sync_enabled: false,
            client_id,
            device_sk_b64: B64.encode(*seed),
            salt_enc_b64: Some(B64.encode(grant.salt_enc)),
            roster_counter: roster.counter as i64,
            roster_fingerprint: Some(roster_fingerprint),
            keyring_b64: None,
        },
        roster,
        number: number.clone(),
        name: name.clone(),
        started_with,
        new_identity: !existed,
        confirmed: false,
        renewed_at: unix_now(),
    };
    record.session.set_keyring(&earlier);
    // Step 12 ends with the staged record; M6 goes only after it (§15.4).
    ends_at(7).await;
    match stage(app, &record) {
        Ok(()) => {}
        Err(refused) => {
            end_sign_in(&server_url, &finished.refresh_token).await;
            return match refused {
                StageRefused::KnowsAnotherAccount => {
                    Ok(Flow::KnowsAnotherAccount { server_url, email })
                }
                StageRefused::Stop(why) => Err(PairStop(why)),
            };
        }
    }
    ends_at(8).await;
    let _ = mailbox.write(6, &m6).await;
    ends_at(9).await;
    Ok(Flow::Staged(StagedQuestionDto {
        number,
        name,
        email,
        relay: RelayAddress::from_saved(&server_url)
            .map(|a| a.shown().to_string())
            .unwrap_or_default(),
        server_url,
    }))
}

/// The relay's answer to `POST /auth/pair/finish`.
#[derive(Deserialize)]
pub struct PairFinished {
    pub access_token: Zeroizing<String>,
    pub refresh_token: Zeroizing<String>,
    pub tenant_id: Uuid,
    pub email: String,
    pub salt_enc: String,
    pub device_list: serde_json::Value,
    pub signature: String,
    /// The account's earlier keys. Absent at epoch 0.
    pub wrapped_keyring: Option<String>,
}

/// The first pause when the relay is busy and doesn't say for how long. Each one after it is twice
/// as long, up to [`LONGEST_BUSY_PAUSE`].
const BUSY_PAUSE: Duration = Duration::from_secs(2);
const LONGEST_BUSY_PAUSE: Duration = Duration::from_secs(15);
/// The shortest pause, also when the relay says 0.
const SHORTEST_BUSY_PAUSE: Duration = Duration::from_secs(1);

/// Waits until the relay may be asked again, and stops when the person leaves or the pairing's time
/// is over.
async fn wait_while_busy(
    pause: Duration,
    deadline: Instant,
    cancelled: &AtomicBool,
) -> Result<(), PairStop> {
    let asked = now();
    loop {
        if cancelled.load(Ordering::SeqCst) {
            return Err(PairStop::new(NEW_CODE_THERE));
        }
        if now() >= deadline {
            return Err(PairStop::new(TIMED_OUT_THERE));
        }
        if now().saturating_duration_since(asked) >= pause {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Signs N in. A relay that is busy (429) didn't look at the request, so the same one is sent again
/// while the pairing has time left.
async fn pair_finish(
    server_url: &str,
    email: &str,
    session_id: &[u8; 16],
    client_id: Uuid,
    proof: &[u8; 64],
    deadline: Instant,
    cancelled: &AtomicBool,
) -> Result<PairFinished, PairStop> {
    let http = pair_http().map_err(PairStop)?;
    let mut pause = BUSY_PAUSE;
    let resp = loop {
        let resp = http
            .post(format!("{}/auth/pair/finish", base_url(server_url)))
            .json(&serde_json::json!({
                "email": email,
                "session_id": hex(session_id),
                "client_id": client_id,
                "proof": B64.encode(proof),
            }))
            .send()
            .await
            .map_err(|_| PairStop::new(UNREACHABLE))?;
        if resp.status() != reqwest::StatusCode::TOO_MANY_REQUESTS {
            break resp;
        }
        let asked_for = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok()?.trim().parse().ok())
            .map(Duration::from_secs);
        let wait = asked_for.unwrap_or(pause).max(SHORTEST_BUSY_PAUSE);
        wait_while_busy(wait, deadline, cancelled).await?;
        pause = (pause * 2).min(LONGEST_BUSY_PAUSE);
    };
    if !resp.status().is_success() {
        return Err(PairStop::new(NEW_CODE_THERE));
    }
    let body = capped_body(resp, MAX_REPLY_BYTES)
        .await
        .ok_or_else(|| PairStop::new(NEW_CODE_THERE))?;
    serde_json::from_slice(&body).map_err(|_| PairStop::new(NEW_CODE_THERE))
}

/// §15.7: the relay's sign-in answer against the grant. Any difference stops the pairing. Returns
/// the list, its fingerprint and the account's earlier keys.
pub fn check_against_grant(
    grant: &pc::Grant,
    finished: &PairFinished,
    client_id: Uuid,
    public_key: &[u8; 32],
) -> Result<(SignedRoster, String, Keyring), PairStop> {
    let stop = || PairStop::new(NEW_CODE_THERE);
    if finished.tenant_id.as_bytes() != &grant.tenant_id {
        return Err(stop());
    }
    let salt = B64
        .decode(finished.salt_enc.as_bytes())
        .map_err(|_| stop())?;
    if salt.as_slice() != grant.salt_enc.as_slice() {
        return Err(stop());
    }
    if finished.email.to_lowercase() != grant.email.to_lowercase() {
        return Err(stop());
    }
    let signature = B64
        .decode(finished.signature.as_bytes())
        .map_err(|_| stop())?;
    if signature.as_slice() != grant.roster_signature.as_slice() {
        return Err(stop());
    }
    let (roster, fingerprint) = verify_roster_signed(
        Some(&finished.device_list),
        Some(&finished.signature),
        &grant.vault_key,
    )
    .map_err(|_| stop())?;
    if roster.tenant_id.as_bytes() != &grant.tenant_id
        || roster.vault_key_epoch != grant.vault_key_epoch
    {
        return Err(stop());
    }
    let own = B64.encode(public_key);
    if !roster
        .devices
        .iter()
        .any(|d| d.client_id == client_id && d.ed25519_pub == own)
    {
        return Err(stop());
    }
    // A new code wouldn't help here, so this says what a sign-in says.
    let earlier = open_served_keyring(
        &grant.vault_key,
        finished.wrapped_keyring.as_deref(),
        finished.tenant_id,
        grant.vault_key_epoch,
    )
    .map_err(PairStop)?;
    Ok((roster, fingerprint, earlier))
}

/// Where N is.
pub async fn new_status() -> Option<NewPairingDto> {
    let mut slot = NEW.lock().await;
    let n = slot.as_mut()?;
    let waiting = matches!(
        n.shown,
        NewPairingDto::Read { .. } | NewPairingDto::Connecting | NewPairingDto::Showing { .. }
    );
    if waiting && now().saturating_duration_since(n.started) >= SESSION_LIMIT {
        n.cancelled.store(true, Ordering::SeqCst);
        n.shown = NewPairingDto::Stopped {
            reason: TIMED_OUT_THERE.to_string(),
        };
    }
    Some(n.shown.clone())
}

/// Leave the pairing screen. The task stops before signing in or staging, and ends any
/// sign-in it already has. A record that is already staged stays, as after "Not now".
pub async fn cancel_new() {
    let taken = NEW.lock().await.take();
    if let Some(n) = taken {
        n.end();
    }
}

/// Test seam: the new device's side as `accept_relay` starts it, without the signed-out check
/// (the test process is signed in as the trusted device).
#[cfg(any(test, feature = "test-support"))]
pub async fn begin_new(session_id: [u8; 16]) {
    *NEW.lock().await = Some(NewSession {
        session_id,
        code: None,
        started: now(),
        shown: NewPairingDto::Connecting,
        cancelled: Arc::new(AtomicBool::new(false)),
    });
}

/// Test seam: drop the pairing without stopping its task.
#[cfg(any(test, feature = "test-support"))]
pub async fn forget_new() {
    *NEW.lock().await = None;
}
