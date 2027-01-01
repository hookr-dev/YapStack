// SPDX-License-Identifier: AGPL-3.0-only
//! Creating an account, signing in, recovering it with the recovery code, and changing its
//! password (CRYPTO_SPEC §3, §4.3, §6 and §7).
//!
//! All key derivation is on the device. A relay gets only `auth_key` or `recovery_auth_key`, the
//! wrapped keys and the signed device list.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use ed25519_dalek::SigningKey;
use rand::rngs::OsRng;
use rand::RngCore;
use uuid::Uuid;

use yapstack_common::auth::{
    ChangePasswordRequest, LoginBeginRequest, LoginBeginResponse, LoginFinishRequest,
    LoginFinishResponse, RecoverRequest, RecoverResponse, RosterEnvelope, RosterUploadRequest,
    SignupRequest, TokenResponse,
};
use yapstack_crypto::roster::{RosterDeviceEntry, SignedRoster};
use yapstack_crypto::rotation::{seal_vault_key, VaultWrap};
use zeroize::Zeroizing;

use crate::cache::*;
use crate::device_list::*;
use crate::identity::*;
use crate::key_stop::note_sign_in_failed;
use crate::keys::*;
use crate::recovery_record::forget_recovery_code_notices;
use crate::relay::*;
use crate::renewal::*;
use crate::saved_list::*;
use crate::secrets::*;
use crate::types::*;
use crate::B64;

#[derive(Clone)]
struct PendingLogin {
    server_url: String,
    email: String,
    salt_enc: Vec<u8>,
    /// A10 proof-of-possession nonce from `login/begin` — 32 bytes, valid 5 minutes.
    nonce: Vec<u8>,
    /// When the nonce was issued (local clock), so a stale one is refreshed transparently.
    issued_at: Instant,
}

/// Decode the relay's A10 login nonce, failing closed when it is absent or malformed.
fn decode_login_nonce(nonce_b64: Option<&str>) -> Result<Vec<u8>, String> {
    let Some(n) = nonce_b64 else {
        return Err(
            "This relay didn't issue a sign-in challenge. It is older than this app — \
             update the relay (deploy/), then try again."
                .to_string(),
        );
    };
    let bytes = B64
        .decode(n.as_bytes())
        .map_err(|_| "relay nonce: invalid base64".to_string())?;
    if bytes.len() != 32 {
        return Err("relay nonce: expected 32 bytes".to_string());
    }
    Ok(bytes)
}

/// Nonces are valid for 5 minutes relay-side; refresh ours before it gets close.
const LOGIN_NONCE_MAX_AGE: Duration = Duration::from_secs(4 * 60);

/// A10 proof of possession: `(nonce_b64, proof_b64)` for a login/recover request.
fn login_pop(
    nonce: &[u8],
    dev_seed: &[u8; 32],
    client_id: Uuid,
    dev_pub: &[u8; 32],
    email: &str,
) -> (Option<String>, Option<String>) {
    let msg = yapstack_crypto::sign::login_pop_message(
        nonce,
        client_id.as_bytes(),
        dev_pub,
        &email.to_lowercase(),
    );
    let sig = yapstack_crypto::sign::sign_login_pop(dev_seed, &msg);
    (Some(B64.encode(nonce)), Some(B64.encode(sig)))
}

/// Re-run `login/begin` for a pending login to obtain a fresh nonce. The served salt MUST
/// equal the one the pending login stretched under (C3 hard-stop otherwise — a changed salt
/// mid-login is a substitution, not a refresh).
async fn refresh_login_nonce(pending: &PendingLogin) -> Result<Vec<u8>, String> {
    let url = format!("{}/auth/login/begin", pending.server_url);
    let resp: LoginBeginResponse =
        send_json(reqwest::Client::new().post(&url).json(&LoginBeginRequest {
            email: pending.email.clone(),
        }))
        .await?;
    let served_salt = B64
        .decode(resp.salt_enc.as_bytes())
        .map_err(|_| "relay salt_enc: invalid base64".to_string())?;
    if served_salt != pending.salt_enc {
        return Err(
            "Your Relay returned a different encryption salt mid sign-in — stopping for \
             your safety."
                .to_string(),
        );
    }
    decode_login_nonce(resp.nonce.as_deref())
}

fn pending_login_cell() -> &'static Mutex<Option<PendingLogin>> {
    static CELL: OnceLock<Mutex<Option<PendingLogin>>> = OnceLock::new();
    CELL.get_or_init(|| Mutex::new(None))
}

/// A relay ties this install to one account. Say so, instead of the refusal it sends for a
/// second one. Creating an account can also get a bare 500 for that, which only means it when
/// this install has had an account before.
fn explain_second_account(error: String, creating: bool, had_account: bool) -> String {
    if error.contains("already enrolled under a different account") {
        "This device already has another account on this Relay. Sign in to that one, or use \
         another Relay."
            .to_string()
    } else if creating && had_account && error.starts_with("relay error 500") {
        "Your Relay couldn't create the account. If this device already has one there, sign in \
         to that one or use another Relay."
            .to_string()
    } else {
        error
    }
}

/// Create the account (§3.2 signup). Derives auth+master keys from the password, mints a
/// random vault key and a CSPRNG recovery code, wraps the vault key under BOTH the master
/// key and the recovery key (committing envelopes, §4.2/§6.2), authors the epoch-0 signed
/// roster (§7.5 first-device self-enrollment), and POSTs the verifier inputs + wraps +
/// roster. Returns the one-time recovery code (for forced capture) + this device's
/// fingerprint. NEVER sends the password / master_key / vault_key / recovery code.
///
/// `device_name` is the label other devices see. `after` is what the app itself does once the
/// account is stored.
pub async fn sign_up(
    store: &impl SessionStore,
    device_name: fn() -> String,
    req: SignupArgs,
    after: impl FnOnce(),
) -> Result<SignupResultDto, String> {
    // It would replace the saved keys.
    if load_session(store)?.is_some() {
        return Err("This device is already signed in to sync.".to_string());
    }
    let server_url = base_url(&req.server_url);

    // §2.3 client stretch → auth/master split.
    let mut salt_enc = [0u8; 16];
    OsRng.fill_bytes(&mut salt_enc);
    let stretch = yapstack_crypto::kdf::client_stretch(req.password.as_bytes(), &salt_enc)
        .map_err(|e| e.to_string())?;
    let (auth_key, master_key_v) = yapstack_crypto::kdf::split_keys(&stretch);
    let master_key: [u8; 32] = master_key_v
        .as_slice()
        .try_into()
        .map_err(|_| "master_key length".to_string())?;

    // §4.1 random vault key.
    let mut vault_key = [0u8; 32];
    OsRng.fill_bytes(&mut vault_key);

    // §6.1 recovery code (160-bit CSPRNG) → wrap key + auth key (§6.2).
    let mut recovery_bytes = [0u8; 20];
    OsRng.fill_bytes(&mut recovery_bytes);
    let (recovery_key, recovery_auth_key) = recovery_key_and_auth(&recovery_bytes);

    // §4.2/§6.2 committing wraps of the vault key.
    let wrapped_pw = wrap_vault_key(&master_key, &vault_key, WRAP_VAULT_PW_DOMAIN)?;
    let wrapped_rec = wrap_vault_key(&recovery_key, &vault_key, WRAP_VAULT_REC_DOMAIN)?;

    // §7.1 device identity (persistent, survives sign-out) + §7.5 first-device self-enrolled
    // roster (counter 0, epoch 0). Sourcing from the identity entry means a re-login on this
    // same install later presents the SAME client_id and is recognised, not re-enrolled.
    let had_account = load_identity(store)?.is_some();
    let (dev_seed, client_id) = load_or_create_device_identity(store)?;
    let dev_pub = SigningKey::from_bytes(&dev_seed).verifying_key().to_bytes();
    let dev_pub_b64 = B64.encode(dev_pub);
    let label = device_name();
    let added_at = chrono::Utc::now().to_rfc3339();
    // The server assigns the workspace/tenant id at signup, so it is not known here; the
    // epoch-0 roster is signed with tenant_id=nil and re-anchored to the real tenant when
    // an existing device first re-signs (approval, §7.5). Client verification checks the
    // Ed25519 signature + §7.4 counter, not tenant equality, so this is sound for v1.
    let roster = SignedRoster {
        version: 1,
        tenant_id: Uuid::nil(),
        vault_key_epoch: 0,
        counter: 0,
        devices: vec![RosterDeviceEntry {
            client_id,
            ed25519_pub: dev_pub_b64.clone(),
            label: label.clone(),
            added_at,
        }],
    };
    let (device_list_value, signature_b64, roster_fp) =
        sign_roster_for_upload(&roster, &vault_key)?;

    let body = SignupRequest {
        email: req.email.clone(),
        auth_key: B64.encode(auth_key),
        recovery_auth_key: B64.encode(recovery_auth_key),
        salt_enc: B64.encode(salt_enc),
        wrapped_vault_key_password: B64.encode(&wrapped_pw),
        wrapped_vault_key_recovery: B64.encode(&wrapped_rec),
        device_list: RosterEnvelope {
            device_list: device_list_value,
            signature: signature_b64,
            counter: 0,
            vault_key_epoch: 0,
            client_id,
            ed25519_pub: dev_pub_b64,
            label,
            platform: std::env::consts::OS.to_string(),
        },
    };

    let url = format!("{server_url}/auth/signup");
    let tokens: TokenResponse = send_json(reqwest::Client::new().post(&url).json(&body))
        .await
        .map_err(|e| explain_second_account(e, true, had_account))?;

    let device_fingerprint = sha256_fingerprint(&dev_pub);
    let session = Session {
        server_url,
        email: req.email,
        vault_key_b64: B64.encode(vault_key),
        epoch: 0,
        tenant_id: tokens.tenant_id,
        bearer: tokens.access_token,
        refresh_token: Some(tokens.refresh_token),
        device_fingerprint: Some(device_fingerprint.clone()),
        sync_enabled: false,
        client_id,
        device_sk_b64: B64.encode(dev_seed),
        salt_enc_b64: Some(B64.encode(salt_enc)),
        roster_counter: 0,
        roster_fingerprint: Some(roster_fp),
        keyring_b64: None,
    };
    store_session(store, &session)?;
    // A new account: its anchor replaces any that this address and email had before.
    replace_account_anchor(store, &session, &roster)?;
    if let Err(e) = forget_recovery_code_notices(store, &session.server_url, &session.email) {
        tracing::warn!("recovery code: couldn't clear an earlier account's records: {e}");
    }
    after();

    // The recovery code is displayed once and never persisted (§6.1). base32, ungrouped;
    // the UI groups it 8×4.
    Ok(SignupResultDto {
        recovery_code: data_encoding::BASE32_NOPAD.encode(&recovery_bytes),
        device_fingerprint,
    })
}

/// Round 1 of two-round login (§3.2): fetch `salt_enc`, run the §3.2-C3 known-device
/// salt-mismatch check (a changed salt for an established account = hostile-relay signal),
/// and cache the round-1 state for [`login_finish`].
pub async fn login_begin(
    store: &impl SessionStore,
    server_url: String,
    email: String,
) -> Result<LoginBeginResultDto, String> {
    let server_url = base_url(&server_url);
    let url = format!("{server_url}/auth/login/begin");
    let resp: LoginBeginResponse =
        send_json(reqwest::Client::new().post(&url).json(&LoginBeginRequest {
            email: email.clone(),
        }))
        .await?;
    let served_salt = B64
        .decode(resp.salt_enc.as_bytes())
        .map_err(|_| "relay salt_enc: invalid base64".to_string())?;

    // §3.2-C3: on a known device, a changed salt is a tamper/downgrade signal. Item 1: read the
    // baseline salt from the PER-ACCOUNT ANCHOR (survives sign-out) first, falling back to the
    // live session — so a routine sign-out no longer reverts a known device to silent TOFU.
    let salt_mismatch = salt_is_unexpected(store, &server_url, &email, &served_salt)?;

    // A10: the relay MUST issue a nonce. Fail closed — a relay (or a relay-in-the-middle)
    // that omits it would otherwise silently downgrade this sign-in to a device-less token
    // that can never sync. There are no pre-A10 relays to stay compatible with.
    let nonce = decode_login_nonce(resp.nonce.as_deref())?;
    *pending_login_cell()
        .lock()
        .map_err(|_| "login state lock".to_string())? = Some(PendingLogin {
        server_url,
        email,
        salt_enc: served_salt,
        nonce,
        issued_at: Instant::now(),
    });
    Ok(LoginBeginResultDto { salt_mismatch })
}

/// Round 2 of login (§3.2): derive `auth_key`, present this device's Ed25519 pubkey +
/// client_id (so an unknown device enrolls PENDING, §7.5 step 1), authenticate, unwrap the
/// vault key, VERIFY the served roster signature (§7.5 step 2), and store the session. A
/// device not yet in the roster is PENDING and surfaces as such (needs approval).
///
/// Failing over a live sign-in can say why sync stopped ([`crate::key_stop`]).
pub async fn login_finish(
    store: &impl SessionStore,
    device_name: fn() -> String,
    password: String,
    after: impl FnOnce(),
) -> Result<Session, String> {
    noting_stop(
        store,
        finish_login(store, device_name, password, after).await,
    )
}

fn noting_stop<T>(store: &impl SessionStore, signed_in: Result<T, String>) -> Result<T, String> {
    if let Err(said) = &signed_in {
        note_sign_in_failed(load_session(store).ok().flatten().as_ref(), said);
    }
    signed_in
}

async fn finish_login(
    store: &impl SessionStore,
    device_name: fn() -> String,
    password: String,
    after: impl FnOnce(),
) -> Result<Session, String> {
    let pending = pending_login_cell()
        .lock()
        .map_err(|_| "login state lock".to_string())?
        .clone()
        .ok_or_else(|| "Call login_begin first.".to_string())?;

    let stretch = yapstack_crypto::kdf::client_stretch(password.as_bytes(), &pending.salt_enc)
        .map_err(|e| e.to_string())?;
    let (auth_key, master_key_v) = yapstack_crypto::kdf::split_keys(&stretch);
    let master_key: [u8; 32] = master_key_v
        .as_slice()
        .try_into()
        .map_err(|_| "master_key length".to_string())?;

    let (dev_seed, client_id) = load_or_create_device_identity(store)?;
    let dev_pub = SigningKey::from_bytes(&dev_seed).verifying_key().to_bytes();

    // A10 proof of possession over the login/begin nonce (device key, never the vault key).
    // A nonce older than ~4 min (the user paused on the password field) is refreshed
    // transparently — re-running begin with the C3 salt check against the salt we already
    // stretched under — and a 401 is retried once the same way before it is attributed to
    // the password. A wrong password never consumes the nonce (verifier fails first).
    let url = format!("{}/auth/login/finish", pending.server_url);
    let auth_key_b64 = B64.encode(auth_key);
    let mut nonce = pending.nonce.clone();
    if pending.issued_at.elapsed() > LOGIN_NONCE_MAX_AGE {
        nonce = refresh_login_nonce(&pending).await?;
    }
    let mut attempts = 0;
    let resp: LoginFinishResponse = loop {
        attempts += 1;
        let (nonce_b64, proof_b64) =
            login_pop(&nonce, &dev_seed, client_id, &dev_pub, &pending.email);
        let sent = reqwest::Client::new()
            .post(&url)
            .json(&LoginFinishRequest {
                email: pending.email.clone(),
                auth_key: auth_key_b64.clone(),
                client_id: Some(client_id),
                ed25519_pub: Some(B64.encode(dev_pub)),
                label: Some(device_name()),
                platform: Some(std::env::consts::OS.to_string()),
                nonce: nonce_b64,
                proof: proof_b64,
            })
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let status = sent.status();
        if status == reqwest::StatusCode::UNAUTHORIZED && attempts < 2 {
            nonce = refresh_login_nonce(&pending).await?;
            continue;
        }
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err("That password is wrong.".to_string());
        }
        if !status.is_success() {
            let body = sent.text().await.unwrap_or_default();
            let error = format!("relay error {}: {}", status.as_u16(), body.trim());
            return Err(explain_second_account(error, false, true));
        }
        break sent.json().await.map_err(|e| e.to_string())?;
    };

    // §7.5 step 2: verify the roster with the vault-derived key we just unwrapped.
    let (vault_key, roster, roster_fp) = open_served_vault_key(
        VaultWrap::Password,
        &master_key,
        &resp.wrapped_vault_key_password,
        resp.tenant_id,
        resp.device_list.as_ref(),
        resp.signature.as_deref(),
    )?;
    let earlier = open_served_keyring(
        &vault_key,
        resp.wrapped_keyring.as_deref(),
        resp.tenant_id,
        roster.vault_key_epoch,
    )?;
    let first_list = check_roster_names_account(&roster, resp.tenant_id)?;
    let (epoch, counter) = (roster.vault_key_epoch, roster.counter);
    let this_active = roster.devices.iter().any(|d| d.client_id == client_id);

    let served_salt = B64
        .decode(resp.salt_enc.as_bytes())
        .map_err(|_| "relay salt_enc: invalid base64".to_string())?;
    let device_fingerprint = sha256_fingerprint(&dev_pub);
    let mut session = Session {
        server_url: pending.server_url,
        email: pending.email,
        vault_key_b64: B64.encode(*vault_key),
        epoch,
        tenant_id: resp.tenant_id,
        bearer: resp.access_token,
        refresh_token: Some(resp.refresh_token),
        device_fingerprint: Some(device_fingerprint),
        // A newly-enrolled device is PENDING (not yet a roster member) and must not run
        // the drain until approved; keep sync disabled until this device is active.
        sync_enabled: keeps_sync_on(
            load_session(store)?.as_ref(),
            resp.tenant_id,
            client_id,
            this_active,
        ),
        client_id,
        device_sk_b64: B64.encode(dev_seed),
        salt_enc_b64: Some(B64.encode(served_salt)),
        roster_counter: counter as i64,
        roster_fingerprint: Some(roster_fp),
        keyring_b64: None,
    };
    session.set_keyring(&earlier);
    // Compared with what this install saved for the account, and saved with its anchor.
    store_signed_in(store, &session, &roster, first_list, after)
}

/// Recover access with the base32 recovery code (§6.2) when the password is lost:
/// authenticate via `recovery_auth_key`, receive `wrapped_vault_key_recovery`, unwrap the
/// vault key with the recovery key, verify the roster, and store the session (vault key →
/// keychain). The raw recovery code and recovery key never leave this process.
///
/// Failing over a live sign-in can say why sync stopped ([`crate::key_stop`]).
pub async fn recover(
    app: &RenewalHost<impl SessionStore, impl Fn(&Session, &str)>,
    device_name: fn() -> String,
    server_url: String,
    email: String,
    recovery_code: String,
    after: impl FnOnce(),
) -> Result<Session, String> {
    let recovered = recover_with(app, device_name, server_url, email, recovery_code, after).await;
    noting_stop(&app.store, recovered)
}

async fn recover_with(
    app: &RenewalHost<impl SessionStore, impl Fn(&Session, &str)>,
    device_name: fn() -> String,
    server_url: String,
    email: String,
    recovery_code: String,
    after: impl FnOnce(),
) -> Result<Session, String> {
    let server_url = base_url(&server_url);
    let normalized: String = recovery_code
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .flat_map(char::to_uppercase)
        .collect();
    let decoded = data_encoding::BASE32_NOPAD
        .decode(normalized.as_bytes())
        .map_err(|_| "recovery code: not valid base32".to_string())?;
    let recovery_bytes: [u8; 20] = decoded
        .as_slice()
        .try_into()
        .map_err(|_| "recovery code: expected 160 bits".to_string())?;
    let (recovery_key, recovery_auth_key) = recovery_key_and_auth(&recovery_bytes);

    // A7: present this device's identity so the relay enrols it (pending + a one-shot
    // recovery grant) and binds `client_id` into the tokens — the recovery code proves we
    // hold the vault key, so this device may admit itself to the roster below.
    let (dev_seed, client_id) = load_or_create_device_identity(&app.store)?;
    let dev_pub = SigningKey::from_bytes(&dev_seed).verifying_key().to_bytes();

    // A10: fetch a fresh nonce (login/begin also serves the salt, unused here) and prove
    // possession of this device's key; a relay that issues no nonce is refused (A10).
    let begin_url = format!("{server_url}/auth/login/begin");
    let begin: LoginBeginResponse = send_json(reqwest::Client::new().post(&begin_url).json(
        &LoginBeginRequest {
            email: email.clone(),
        },
    ))
    .await?;
    let nonce_bytes = decode_login_nonce(begin.nonce.as_deref())?;
    let (nonce_b64, proof_b64) = login_pop(&nonce_bytes, &dev_seed, client_id, &dev_pub, &email);
    let url = format!("{server_url}/auth/recover");
    let resp: RecoverResponse =
        send_json(reqwest::Client::new().post(&url).json(&RecoverRequest {
            email: email.clone(),
            recovery_auth_key: B64.encode(recovery_auth_key),
            client_id: Some(client_id),
            ed25519_pub: Some(B64.encode(dev_pub)),
            label: Some(device_name()),
            platform: Some(std::env::consts::OS.to_string()),
            nonce: nonce_b64,
            proof: proof_b64,
        }))
        .await
        .map_err(|e| explain_second_account(e, false, true))?;

    let (vault_key, prev_roster, prev_fp) = open_served_vault_key(
        VaultWrap::Recovery,
        &recovery_key,
        &resp.wrapped_vault_key_recovery,
        resp.tenant_id,
        resp.device_list.as_ref(),
        resp.signature.as_deref(),
    )?;
    let earlier = open_served_keyring(
        &vault_key,
        resp.wrapped_keyring.as_deref(),
        resp.tenant_id,
        prev_roster.vault_key_epoch,
    )?;
    let first_list = check_roster_names_account(&prev_roster, resp.tenant_id)?;
    let epoch = prev_roster.vault_key_epoch;
    let already_member = prev_roster.devices.iter().any(|d| d.client_id == client_id);

    let served_salt = B64
        .decode(resp.salt_enc.as_bytes())
        .map_err(|_| "relay salt_enc: invalid base64".to_string())?;
    let mut session = Session {
        server_url,
        email,
        vault_key_b64: B64.encode(*vault_key),
        epoch,
        tenant_id: resp.tenant_id,
        bearer: resp.access_token,
        refresh_token: Some(resp.refresh_token),
        device_fingerprint: Some(sha256_fingerprint(&dev_pub)),
        sync_enabled: keeps_sync_on(
            load_session(&app.store)?.as_ref(),
            resp.tenant_id,
            client_id,
            already_member,
        ),
        client_id,
        device_sk_b64: B64.encode(dev_seed),
        salt_enc_b64: Some(B64.encode(served_salt)),
        roster_counter: prev_roster.counter as i64,
        roster_fingerprint: Some(prev_fp),
        keyring_b64: None,
    };

    // The session is stored FIRST: the recovery sign-in itself succeeded, so even if the
    // self-admission below cannot complete (an older relay that enrols nothing, a
    // concurrent approval) the user is signed in and the honest state shows — pending
    // (wizard approval step) or "not enrolled" (`sync_enable`).
    session.set_keyring(&earlier);
    session = store_signed_in(&app.store, &session, &prev_roster, first_list, after)?;

    // A7 recovery re-bootstrap: if this device is not a roster member, admit it ourselves.
    // The verified membership is carried forward verbatim (no eviction), this device is
    // appended, the counter advances by exactly one at the SAME epoch, and the roster is
    // signed with the vault-derived key we just unwrapped. The relay accepts this single
    // upload from a still-pending caller only because the recovery login set its one-shot
    // grant; the security code changes, and any surviving device sees an ordinary
    // counter advance. A 409 means a concurrent approval moved the counter: surface it
    // (the user can simply sign in again with the code) rather than skipping ahead.
    // An older relay ignores the identity fields and enrols nothing; `GET /devices` then
    // lacks this device, and we skip the upload it would refuse. A device that is already
    // a roster member has nothing to admit and never consults the index.
    let enrolled_here = if already_member {
        false
    } else {
        http_get_devices(&session)
            .await?
            .devices
            .iter()
            .any(|d| d.client_id == client_id)
    };
    if !already_member && !enrolled_here {
        tracing::warn!(
            "sync recover: relay did not enrol this device (older relay?) — signed in, \
             cannot self-admit; another device must approve it"
        );
    }
    if !already_member && enrolled_here {
        let mut entries = prev_roster.devices.clone();
        entries.push(RosterDeviceEntry {
            client_id,
            ed25519_pub: B64.encode(dev_pub),
            label: device_name(),
            added_at: chrono::Utc::now().to_rfc3339(),
        });
        let active_ids: Vec<Uuid> = entries.iter().map(|e| e.client_id).collect();
        let new_counter = prev_roster.counter as i64 + 1;
        let roster = SignedRoster {
            version: 1,
            tenant_id: resp.tenant_id,
            vault_key_epoch: epoch,
            counter: new_counter as u64,
            devices: entries,
        };
        let (device_list_value, signature_b64, roster_fp) =
            sign_roster_for_upload(&roster, &vault_key)?;
        let put = http_put_roster(
            &session,
            &prev_roster,
            &RosterUploadRequest {
                device_list: device_list_value,
                signature: signature_b64,
                counter: new_counter,
                vault_key_epoch: epoch as i64,
                active_devices: active_ids,
                revoked_devices: Vec::new(),
                current_auth_key: None,
            },
            app.timeout,
        )
        .await;
        match put {
            Ok(RosterPutOutcome::Ok(_)) => {
                save_uploaded_list(&app.store, &mut session, &roster, &roster_fp)?;
            }
            Ok(RosterPutOutcome::Conflict) => {
                return Err(
                    "Another device changed the device list while this one was recovering. \
                     Enter the recovery code again to retry."
                        .to_string(),
                );
            }
            // No grant for this device: it was REMOVED from the account (re-enrolled pending,
            // must be approved again) or the relay is older. Signed in, not self-admitted —
            // the status shows pending and the wizard's approval step takes over.
            Err(e) if e.starts_with("relay error 403") => {
                tracing::warn!(
                    "sync recover: relay refused self-admission ({e}); waiting for approval"
                );
            }
            Err(e) => return Err(e),
        }
    }

    Ok(session)
}

/// What to say to someone who waits, when the sign-in couldn't be renewed.
pub fn not_renewed(failure: RefreshFailure) -> String {
    match failure {
        RefreshFailure::Rejected(_) => SIGN_IN_EXPIRED.to_string(),
        RefreshFailure::Transient(e) if e == STORAGE_UNREADABLE => e,
        RefreshFailure::Network(e) | RefreshFailure::Transient(e) => {
            tracing::warn!("sync: the sign-in couldn't be renewed: {e}");
            UNREACHABLE.to_string()
        }
    }
}

/// Change the account password (CRYPTO_SPEC §4.3 as amended by A9). Re-derives the
/// auth/master split from the NEW password under the account's EXISTING `salt_enc` (so
/// every known device's C3 salt baseline stays valid), re-wraps the vault key under the
/// new master key, and uploads the new second-hash input + wrap. `current_password` is
/// required for re-authentication except within 15 minutes of a recovery-code sign-in
/// (the forgotten-password case). Nothing changes locally except a renewed sign-in, and a new
/// account key if another device changed that: then the password is changed under the new one.
/// The salt stays. A lost reply or an ended sign-in is sorted out
/// by `change_password_renewing`. NEVER sends the password / master_key / vault_key.
pub async fn change_password(
    app: &RenewalHost<impl SessionStore, impl Fn(&Session, &str)>,
    current_password: Option<String>,
    new_password: String,
) -> Result<(), String> {
    let mut session = load_session(&app.store)?.ok_or_else(|| "Sign in first.".to_string())?;
    let salt_b64 = session
        .salt_enc_b64
        .clone()
        .ok_or_else(|| "Sign in again first.".to_string())?;
    let salt_enc = B64
        .decode(salt_b64.as_bytes())
        .map_err(|_| "corrupt cached salt".to_string())?;

    let stretch = yapstack_crypto::kdf::client_stretch(new_password.as_bytes(), &salt_enc)
        .map_err(|e| e.to_string())?;
    let (auth_key, master_key_v) = yapstack_crypto::kdf::split_keys(&stretch);
    let master_key: [u8; 32] = master_key_v
        .as_slice()
        .try_into()
        .map_err(|_| "master_key length".to_string())?;

    let (current_auth_key, current_master_key) = match current_password {
        Some(cur) => {
            let s = yapstack_crypto::kdf::client_stretch(cur.as_bytes(), &salt_enc)
                .map_err(|e| e.to_string())?;
            let (cur_auth, cur_master) = yapstack_crypto::kdf::split_keys(&s);
            let cur_master: [u8; 32] = cur_master
                .as_slice()
                .try_into()
                .map_err(|_| "master_key length".to_string())?;
            (Some(B64.encode(cur_auth)), Some(Zeroizing::new(cur_master)))
        }
        None => (None, None),
    };
    let master_keys = current_master_key.as_deref().map(|cur| [cur, &master_key]);

    let recovered = current_auth_key.is_none();
    let change = |s: &Session| -> Result<ChangePasswordRequest, String> {
        let vault_key = Zeroizing::new(s.vault_key()?);
        let wrapped_pw = seal_vault_key(
            VaultWrap::Password,
            &master_key,
            &vault_key,
            s.tenant_id.as_bytes(),
            s.epoch,
        )
        .map_err(|e| e.to_string())?;
        Ok(ChangePasswordRequest {
            current_auth_key: current_auth_key.clone(),
            auth_key: B64.encode(&auth_key),
            wrapped_vault_key_password: B64.encode(wrapped_pw),
            vault_key_epoch: s.epoch,
        })
    };
    let mut said = change_password_renewing(app, &session, &change(&session)?, master_keys)
        .await
        .map_err(not_renewed)?;
    // The account's key was changed on another device. The refused change did nothing.
    let key_changed = match &said {
        PasswordChange::Refused(status, body) => is_key_epoch_stale(*status, body),
        PasswordChange::KeyNotHeld(why) => *why == PasswordRefused::Wrong,
        _ => false,
    };
    if key_changed && follow_for_command(&app.store, &mut session).await? {
        said = change_password_renewing(app, &session, &change(&session)?, master_keys)
            .await
            .map_err(not_renewed)?;
    }
    match said {
        PasswordChange::Done => Ok(()),
        PasswordChange::NoReply => Err(UNREACHABLE.to_string()),
        PasswordChange::KeyNotHeld(_) => Err(OTHER_KEY_IN_PLACE.to_string()),
        PasswordChange::NotAuthorized if !recovered => {
            Err("The current password is wrong.".to_string())
        }
        PasswordChange::NotAuthorized => Err(
            "The 15-minute window after a recovery sign-in has passed. Sign in with your \
             recovery code again to set a new password, or enter your current password."
                .to_string(),
        ),
        PasswordChange::Refused(reqwest::StatusCode::FORBIDDEN, _) => Err(
            "This device isn't approved yet. Approve it from another device, then change \
             the password from Settings → Sync."
                .to_string(),
        ),
        PasswordChange::Refused(status, body) => {
            Err(format!("relay error {}: {}", status.as_u16(), body.trim()))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::sync::Arc;

    use serde_json::{json, Value};

    use yapstack_common::auth::{AccountKeysResponse, VaultKeyEnvelope};
    use yapstack_crypto::rotation::open_vault_key;

    use super::*;
    use crate::cache::tests::{empty_cache, Flaky};
    use crate::remembered::anchor_account_name;

    const EMAIL: &str = "a@b.com";
    const PASSWORD: &str = "a password";
    /// The account the relay below has.
    const TENANT: Uuid = Uuid::from_u128(9);

    /// What a relay with one account knows.
    #[derive(Default)]
    struct Relay {
        account: Option<SignupRequest>,
        list: Value,
        signature: String,
        /// The device that asked to sign in last.
        asking: Option<(Uuid, String)>,
        /// Uploads of a device list are answered with this instead of being stored.
        refuses_lists: Option<&'static str>,
        /// The epoch of the account's key, and what `GET /account/keys` says.
        epoch: u32,
        keys: Option<AccountKeysResponse>,
        /// The password changes it was asked for.
        passwords: Vec<ChangePasswordRequest>,
        /// Everything it was sent.
        heard: String,
    }

    impl Relay {
        fn answer(&mut self, route: &str, body: Value) -> (&'static str, Value) {
            self.heard += &body.to_string();
            let get = |name: &str| body[name].as_str().unwrap_or_default().to_string();
            let nonce = B64.encode([3u8; 32]);
            let mut signed_in = json!({
                "access_token": "access", "refresh_token": "refresh", "tenant_id": TENANT,
                "device_list": self.list, "signature": self.signature,
            });
            if route == "POST /auth/signup" {
                if self.account.is_some() {
                    return (
                        "409 Conflict",
                        json!({ "message": "email already registered" }),
                    );
                }
                let account: SignupRequest = serde_json::from_value(body).unwrap();
                self.list = account.device_list.device_list.clone();
                self.signature = account.device_list.signature.clone();
                self.account = Some(account);
                return ("200 OK", signed_in);
            }
            let account = self.account.as_ref().unwrap();
            signed_in["salt_enc"] = json!(account.salt_enc);
            if let Some(keys) = &self.keys {
                signed_in["wrapped_keyring"] = json!(keys.wrapped_keyring);
            }
            match route {
                "POST /auth/login/begin" => (
                    "200 OK",
                    json!({ "salt_enc": account.salt_enc, "nonce": nonce }),
                ),
                "POST /auth/login/finish" if get("auth_key") == account.auth_key => {
                    signed_in["wrapped_vault_key_password"] =
                        json!(account.wrapped_vault_key_password);
                    ("200 OK", signed_in)
                }
                "POST /auth/recover" if get("recovery_auth_key") == account.recovery_auth_key => {
                    self.asking = Some((get("client_id").parse().unwrap(), get("ed25519_pub")));
                    signed_in["wrapped_vault_key_recovery"] =
                        json!(account.wrapped_vault_key_recovery);
                    ("200 OK", signed_in)
                }
                "GET /devices" => {
                    let (id, key) = self.asking.clone().unwrap();
                    let device = json!({
                        "client_id": id, "ed25519_pub": key, "label": "", "status": "pending",
                        "added_at": "",
                    });
                    ("200 OK", json!({ "devices": [device] }))
                }
                "POST /auth/refresh" => ("200 OK", signed_in),
                "POST /auth/password/check" if get("auth_key") == account.auth_key => {
                    let wrap = &account.wrapped_vault_key_password;
                    ("200 OK", json!({ "wrapped_vault_key_password": wrap }))
                }
                "POST /auth/password/check" => {
                    ("403 Forbidden", json!({ "code": "wrong_password" }))
                }
                "PUT /auth/password" => {
                    let asked: ChangePasswordRequest = serde_json::from_value(body).unwrap();
                    let stale = asked.vault_key_epoch != self.epoch;
                    self.passwords.push(asked);
                    if stale {
                        let why = json!({
                            "code": "key_epoch_stale", "message": "",
                            "vault_key_epoch": self.epoch,
                        });
                        return ("409 Conflict", why);
                    }
                    ("200 OK", json!({}))
                }
                _ if route.starts_with("GET /account/keys") && self.keys.is_some() => {
                    ("200 OK", json!(self.keys))
                }
                "PUT /devices/roster" => {
                    if let Some(refusal) = self.refuses_lists {
                        return (refusal, json!({}));
                    }
                    (self.list, self.signature) = (body["device_list"].clone(), get("signature"));
                    let counter = body["counter"].clone();
                    (
                        "200 OK",
                        json!({ "counter": counter, "vault_key_epoch": 0 }),
                    )
                }
                _ => ("401 Unauthorized", json!({})),
            }
        }
    }

    fn relay() -> (String, Arc<Mutex<Relay>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let relay = Arc::new(Mutex::new(Relay::default()));
        let shared = relay.clone();
        std::thread::spawn(move || {
            for sock in listener.incoming() {
                let mut sock = BufReader::new(sock.unwrap());
                let (mut head, mut length) = (String::new(), 0);
                while !head.ends_with("\r\n\r\n") {
                    let start = head.len();
                    if sock.read_line(&mut head).unwrap() == 0 {
                        break;
                    }
                    let line = head[start..].to_lowercase();
                    if let Some(n) = line.strip_prefix("content-length:") {
                        length = n.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; length];
                sock.read_exact(&mut body).unwrap();
                let route = head.split(" HTTP/").next().unwrap();
                let body = serde_json::from_slice(&body).unwrap_or_default();
                let (status, reply) = shared.lock().unwrap().answer(route, body);
                let reply = reply.to_string();
                let _ = write!(
                    sock.get_mut(),
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{reply}",
                    reply.len()
                );
            }
        });
        (url, relay)
    }

    fn run<T>(test: impl std::future::Future<Output = T>) -> T {
        let mut rt = tokio::runtime::Builder::new_current_thread();
        rt.enable_all().build().unwrap().block_on(test)
    }

    fn name() -> String {
        "Phone".into()
    }

    fn account(url: &str) -> SignupArgs {
        SignupArgs {
            server_url: url.into(),
            email: EMAIL.into(),
            password: PASSWORD.into(),
        }
    }

    /// The saved sign-in and the account's anchor, as they are stored.
    fn stored(store: &Flaky, url: &str) -> (Option<String>, Option<String>) {
        let anchor = store.get(&anchor_account_name(url, EMAIL)).unwrap();
        (store.get("session").unwrap(), anchor)
    }

    async fn sign_in(
        store: &Flaky,
        url: &str,
        password: &str,
        after: impl FnOnce(),
    ) -> Result<Session, String> {
        let begun = login_begin(store, url.into(), EMAIL.into()).await?;
        assert!(!begun.salt_mismatch);
        login_finish(store, name, password.into(), after).await
    }

    #[test]
    fn an_account_or_sign_in_is_stored_only_if_the_relay_and_its_list_are_right() {
        let _turn = empty_cache();
        let (url, relay) = relay();
        let store = Flaky::default();
        let serve = |list: Value, signature: String| {
            let mut relay = relay.lock().unwrap();
            (relay.list, relay.signature) = (list, signature);
        };
        let mut told = 0;

        let made = run(sign_up(&store, name, account(&url), || told += 1)).unwrap();
        assert_eq!(told, 1);
        let new = store.load_session_from_store().unwrap().unwrap();
        assert_eq!((new.tenant_id, new.sync_enabled), (TENANT, false));
        assert_eq!(
            new.device_fingerprint.as_ref(),
            Some(&made.device_fingerprint)
        );
        let first = {
            let relay = relay.lock().unwrap();
            assert_eq!(relay.account.as_ref().unwrap().device_list.label, "Phone");
            for secret in [PASSWORD, &made.recovery_code, &new.vault_key_b64] {
                assert!(!relay.heard.contains(secret), "a secret was sent");
            }
            (relay.list.clone(), relay.signature.clone())
        };

        // A second account at the same address, or a wrong password, changes nothing.
        let before = stored(&store, &url);
        assert!(before.0.is_some() && before.1.is_some());
        let again = run(sign_up(&store, name, account(&url), || told += 1));
        assert_eq!(
            again.err().unwrap(),
            "This device is already signed in to sync."
        );
        let elsewhere = Flaky::default();
        let session = std::mem::take(&mut *cred_cache().write().unwrap());
        let again = run(sign_up(&elsewhere, name, account(&url), || told += 1));
        assert!(again.err().unwrap().starts_with("relay error 409"));
        *cred_cache().write().unwrap() = session;
        let wrong = run(sign_in(&store, &url, "another", || told += 1));
        assert_eq!(wrong.err().unwrap(), "That password is wrong.");
        assert_eq!((told, stored(&store, &url)), (1, before));

        // A newer list is taken, and then the one before it no more.
        let mut newer: SignedRoster = serde_json::from_value(first.0.clone()).unwrap();
        (newer.counter, newer.tenant_id) = (1, TENANT);
        let key = new.vault_key().unwrap();
        let (list, signature, _) = sign_roster_for_upload(&newer, &key).unwrap();
        serve(list, signature);
        let session = run(sign_in(&store, &url, PASSWORD, || told += 1)).unwrap();
        assert_eq!((told, session.roster_counter), (2, 1));
        let before = stored(&store, &url);
        serve(first.0, first.1);
        let refused = run(sign_in(&store, &url, PASSWORD, || told += 1));
        assert_eq!(refused.err().unwrap(), ListRefused::Older.sentence());
        assert_eq!((told, stored(&store, &url)), (2, before));
    }

    #[test]
    fn a_recovered_device_adds_itself_or_stays_signed_in_and_waits() {
        let _turn = empty_cache();
        let (url, relay) = relay();
        let first = Flaky::default();
        let made = run(sign_up(&first, name, account(&url), || {})).unwrap();

        // The first upload is refused, as for a device that was removed. The second is taken.
        for (refusal, counter, listed) in [(Some("403 Forbidden"), 0, 1), (None, 1, 2)] {
            *cred_cache().write().unwrap() = CredCacheInner::default();
            relay.lock().unwrap().refuses_lists = refusal;
            let app = RenewalHost {
                store: Flaky::default(),
                timeout: Duration::from_secs(5),
                on_refused: |_: &Session, _: &str| {},
            };
            let mut told = 0;
            let code = made.recovery_code.to_lowercase();
            let session = run(recover(&app, name, url.clone(), EMAIL.into(), code, || {
                told += 1
            }))
            .unwrap();
            assert_eq!((told, session.roster_counter), (1, counter));
            let saved = app.store.load_session_from_store().unwrap().unwrap();
            assert_eq!(saved.roster_counter, counter);
            assert_ne!(
                saved.device_fingerprint,
                Some(made.device_fingerprint.clone())
            );
            let list = relay.lock().unwrap().list.clone();
            let list: SignedRoster = serde_json::from_value(list).unwrap();
            assert_eq!(list.devices.len(), listed);
            assert_eq!(list.devices.last().unwrap().label, "Phone");
        }

        // A wrong code stores nothing.
        *cred_cache().write().unwrap() = CredCacheInner::default();
        let app = RenewalHost {
            store: Flaky::default(),
            timeout: Duration::from_secs(5),
            on_refused: |_: &Session, _: &str| {},
        };
        let code = data_encoding::BASE32_NOPAD.encode(&[1; 20]);
        let after = || panic!("nothing was stored");
        let wrong = run(recover(&app, name, url.clone(), EMAIL.into(), code, after));
        assert!(wrong.err().unwrap().starts_with("relay error 401"));
        assert_eq!(stored(&app.store, &url), (None, None));
    }

    const NEW_KEY: [u8; 32] = [77; 32];

    /// Another device changes the account's key. Only the wrap for `password` is made anew.
    fn change_key(relay: &Mutex<Relay>, s: &Session, password: &str) {
        let tenant = TENANT.as_bytes();
        let mut relay = relay.lock().unwrap();
        let mut list: SignedRoster = serde_json::from_value(relay.list.clone()).unwrap();
        (list.counter, list.tenant_id, list.vault_key_epoch) = (list.counter + 1, TENANT, 1);
        let (device_list, signature, _) = sign_roster_for_upload(&list, &NEW_KEY).unwrap();
        let old = s.vault_key().unwrap();
        let mut earlier = yapstack_crypto::rotation::Keyring::new();
        earlier.add(0, &old);
        let seed: [u8; 32] = B64.decode(&s.device_sk_b64).unwrap().try_into().unwrap();
        let me = yapstack_crypto::rotation::Recipient {
            client_id: s.client_id.as_bytes(),
            public_key: &SigningKey::from_bytes(&seed).verifying_key().to_bytes(),
        };
        let envelope =
            yapstack_crypto::rotation::seal_envelope(tenant, 0, &old, &NEW_KEY, &me).unwrap();
        relay.keys = Some(AccountKeysResponse {
            vault_key_epoch: 1,
            device_list: device_list.clone(),
            signature: signature.clone(),
            wrapped_keyring: Some(B64.encode(earlier.seal(&NEW_KEY, tenant, 1).unwrap())),
            envelopes: vec![VaultKeyEnvelope {
                from_epoch: 0,
                to_epoch: 1,
                envelope: B64.encode(envelope),
            }],
        });
        (relay.list, relay.signature, relay.epoch) = (device_list, signature, 1);
        let account = relay.account.as_mut().unwrap();
        let (_, master) = password_keys(password, &account.salt_enc);
        let wrap = seal_vault_key(VaultWrap::Password, &master, &NEW_KEY, tenant, 1).unwrap();
        account.wrapped_vault_key_password = B64.encode(wrap);
    }

    fn password_keys(password: &str, salt_b64: &str) -> (String, [u8; 32]) {
        let salt = B64.decode(salt_b64).unwrap();
        let stretched = yapstack_crypto::kdf::client_stretch(password.as_bytes(), &salt).unwrap();
        let (auth, master) = yapstack_crypto::kdf::split_keys(&stretched);
        (B64.encode(auth), master.try_into().unwrap())
    }

    #[test]
    fn a_password_is_changed_under_the_accounts_new_key() {
        // Without the current password only the relay's refusal tells of the new key. With it, the
        // account's wrap doesn't open before anything is sent.
        changes_a_password_after_a_key_change(None, 2);
        changes_a_password_after_a_key_change(Some(PASSWORD.into()), 1);
    }

    fn changes_a_password_after_a_key_change(current: Option<String>, behind: usize) {
        let _turn = empty_cache();
        let (url, relay) = relay();
        let app = RenewalHost {
            store: Flaky::default(),
            timeout: Duration::from_secs(5),
            on_refused: |_: &Session, _: &str| {},
        };
        run(sign_up(&app.store, name, account(&url), || {})).unwrap();
        let before = app.store.load_session_from_store().unwrap().unwrap();
        let old = before.vault_key().unwrap();
        change_key(&relay, &before, PASSWORD);

        for asked in [behind, 1] {
            let change = change_password(&app, current.clone(), "a new one".into());
            run(change).unwrap();
            let now = app.store.load_session_from_store().unwrap().unwrap();
            assert_eq!((now.epoch, now.vault_key().unwrap()), (1, NEW_KEY));
            let passwords = std::mem::take(&mut relay.lock().unwrap().passwords);
            assert_eq!(
                passwords.len(),
                asked,
                "sent again once, and only if needed"
            );
            for sent in &passwords {
                let salt = before.salt_enc_b64.as_deref().unwrap();
                let (auth_key, master) = password_keys("a new one", salt);
                assert_eq!(sent.auth_key, auth_key);
                let wrap = B64.decode(&sent.wrapped_vault_key_password).unwrap();
                let (tenant, epoch) = (TENANT.as_bytes(), sent.vault_key_epoch);
                let kind = VaultWrap::Password;
                let key = open_vault_key(kind, &master, &wrap, tenant, epoch).unwrap();
                assert_eq!(*key, if epoch == 0 { old } else { NEW_KEY });
            }
            assert_eq!(passwords.last().unwrap().vault_key_epoch, 1);
        }

        // A change this device can't follow says why, and nothing is sent again.
        {
            let mut relay = relay.lock().unwrap();
            relay.epoch = 3;
            relay.keys.as_mut().unwrap().vault_key_epoch = 3;
        }
        let change = change_password(&app, current.clone(), "a new one".into());
        let told = run(change).unwrap_err();
        assert_eq!(told, crate::key_stop::KeyStopKind::NotConfirmed.sentence());
        assert_eq!(relay.lock().unwrap().passwords.len(), 1);
        let now = app.store.load_session_from_store().unwrap().unwrap();
        assert_eq!(now.vault_key().unwrap(), NEW_KEY);
    }

    /// The relay compares only the number of the key, so a device on a separate history could
    /// replace the account's wrap with one of its own key, and the password would open no account.
    #[test]
    fn a_password_is_not_changed_by_a_device_with_another_key() {
        let _turn = empty_cache();
        let (url, relay) = relay();
        let app = RenewalHost {
            store: Flaky::default(),
            timeout: Duration::from_secs(5),
            on_refused: |_: &Session, _: &str| {},
        };
        run(sign_up(&app.store, name, account(&url), || {})).unwrap();
        let before = app.store.load_session_from_store().unwrap().unwrap();
        for epoch in [0, 1] {
            if epoch == 1 {
                change_key(&relay, &before, PASSWORD);
            }
            let mut other = before.clone();
            (other.vault_key_b64, other.epoch) = (B64.encode([66u8; 32]), epoch);
            store_session(&app.store, &other).unwrap();
            // Also when an earlier try made the new password the account's.
            for current in [PASSWORD, "the one before"] {
                let change = change_password(&app, Some(current.into()), PASSWORD.into());
                assert_eq!(run(change).unwrap_err(), OTHER_KEY_IN_PLACE);
            }
            let now = app.store.load_session_from_store().unwrap().unwrap();
            assert_eq!(now.vault_key().unwrap(), [66u8; 32]);
        }
        assert!(relay.lock().unwrap().passwords.is_empty(), "nothing sent");
    }

    /// Both ways to sign in open the new wrap and bring the earlier keys, or change nothing.
    #[test]
    fn signing_in_after_a_key_change_brings_every_key() {
        let _turn = empty_cache();
        let (url, relay) = relay();
        let store = Flaky::default();
        let made = run(sign_up(&store, name, account(&url), || {})).unwrap();
        let before = store.load_session_from_store().unwrap().unwrap();
        change_key(&relay, &before, PASSWORD);
        {
            let code = data_encoding::BASE32_NOPAD
                .decode(made.recovery_code.replace(['-', ' '], "").as_bytes())
                .unwrap();
            let code: [u8; 20] = code.try_into().unwrap();
            let (recovery_key, _) = yapstack_crypto::kdf::recovery_split(&code);
            let (kind, tenant) = (VaultWrap::Recovery, TENANT.as_bytes());
            let wrap = seal_vault_key(kind, &recovery_key, &NEW_KEY, tenant, 1).unwrap();
            let mut relay = relay.lock().unwrap();
            let account = relay.account.as_mut().unwrap();
            account.wrapped_vault_key_recovery = B64.encode(wrap);
        }
        let keys = |s: &Session| {
            let earlier = s.keyring().unwrap();
            let earlier: Vec<_> = earlier.newest_first().map(|(e, k)| (e, *k)).collect();
            (s.epoch, s.vault_key().unwrap(), earlier)
        };
        let every_key = (1, NEW_KEY, vec![(0, before.vault_key().unwrap())]);

        let served = relay.lock().unwrap().keys.clone().unwrap();
        let saved = stored(&store, &url);
        relay.lock().unwrap().keys.as_mut().unwrap().wrapped_keyring = None;
        let told = run(sign_in(&store, &url, PASSWORD, || {})).err().unwrap();
        assert_eq!(told, crate::keys::EARLIER_KEYS_UNREADABLE);
        assert_eq!(stored(&store, &url), saved);

        relay.lock().unwrap().keys = Some(served);
        let session = run(sign_in(&store, &url, PASSWORD, || {})).unwrap();
        assert_eq!(keys(&session), every_key);
        let on_disk = store.load_session_from_store().unwrap().unwrap();
        assert_eq!(keys(&on_disk), every_key);

        *cred_cache().write().unwrap() = CredCacheInner::default();
        let app = RenewalHost {
            store: Flaky::default(),
            timeout: Duration::from_secs(5),
            on_refused: |_: &Session, _: &str| {},
        };
        let code = made.recovery_code;
        let session = run(recover(&app, name, url, EMAIL.into(), code, || {})).unwrap();
        assert_eq!(keys(&session), every_key);
        // It added itself to the list, under the new key.
        let relay = relay.lock().unwrap();
        let list = Some(&relay.list);
        let (list, _) = verify_roster_signed(list, Some(&relay.signature), &NEW_KEY).unwrap();
        assert_eq!((list.vault_key_epoch, list.devices.len()), (1, 2));
    }

    #[test]
    fn a_second_account_on_one_server_is_explained() {
        let refused = || {
            "relay error 409: {\"code\":\"conflict\",\"message\":\"client_id is already enrolled \
             under a different account\"}"
                .to_string()
        };
        let broken = || "relay error 500: {\"code\":\"internal\"}".to_string();
        for creating in [true, false] {
            let told = explain_second_account(refused(), creating, true);
            assert!(
                told.starts_with("This device already has another account"),
                "{told}"
            );
        }
        let told = explain_second_account(broken(), true, true);
        assert!(
            told.contains("If this device already has one there"),
            "{told}"
        );
        // Anything else is the server's own problem, and stays as it was.
        assert_eq!(explain_second_account(broken(), true, false), broken());
        assert_eq!(explain_second_account(broken(), false, true), broken());
        let taken = "relay error 409: {\"message\":\"email already registered\"}".to_string();
        assert_eq!(explain_second_account(taken.clone(), true, true), taken);
    }
}
