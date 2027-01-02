// SPDX-License-Identifier: AGPL-3.0-only
//! Following a change of the account's vault key (CRYPTO_SPEC §16.5, §16.9), and the earlier
//! keys a sign-in keeps.

use std::time::Duration;

use base64::Engine as _;
use reqwest::StatusCode;
use uuid::Uuid;
use yapstack_common::auth::AccountKeysResponse;
use yapstack_crypto::fingerprint::DeviceFingerprint;
use yapstack_crypto::roster::SignedRoster;
use yapstack_crypto::rotation::{
    AccountKeys, Keyring, ReceivedEnvelope, Receiver, RotationError, ENVELOPE_BYTES,
};
use yapstack_sync::crypto::ChangesetCipher;
use yapstack_sync::{CRSQLITE_ENGINE_VERSION, SYNC_SCHEMA_VERSION};
use zeroize::Zeroizing;

use crate::cache::{cred_cache, load_session};
use crate::device_list::{
    check_roster_names_account, verify_roster_signed, LIST_NOT_SIGNED_BY_KEY,
};
use crate::identity::DeviceIdentity;
use crate::probe::can_change_keys;
use crate::relay::{base_url, refusal_code, relay_client};
use crate::secrets::SessionStore;
use crate::session_file::session_store_lock;
use crate::types::Session;
use crate::B64;

/// What the app saved of the account's lists, beyond what is in the [`Session`].
pub struct SavedLists {
    /// The highest counter.
    pub counter: i64,
    pub removed: RemovedDevices,
}

/// Every device this app saw removed from the account (§7.4), forgotten anchors included.
pub enum RemovedDevices {
    /// The app looked, and there is none.
    Nobody,
    /// An empty list is an error, because it looks the same as one that wasn't loaded.
    These(Vec<DeviceFingerprint>),
}

/// After either `Current` or `Changed` the app compares the list with the one it saved, as it
/// does with every list from the relay, saves it, and says which devices were added. `Current`
/// comes with a list whose counter wasn't compared. After a stop between the two saves, the next
/// call says `Current` and the app's saved list is still the one from before the change. Has no
/// `Debug`: it holds the sign-in.
pub enum Followed {
    /// There was nothing to ask for: this relay can't change keys, or it has no device list of the
    /// account, which every key change needs. The sign-in is on the account's first key.
    Unsupported(Session),
    /// The sign-in is on the account's key. It is saved again only if it lacked an earlier key.
    Current(Session, SignedRoster),
    /// The sign-in took the account's new key, and is saved.
    Changed(Session, SignedRoster),
}

impl Followed {
    /// The sign-in, on the account's key.
    pub(crate) fn session(&self) -> &Session {
        let (Self::Unsupported(s) | Self::Current(s, _) | Self::Changed(s, _)) = self;
        s
    }

    /// What the next drain seals and opens with. Only right after the relay gave every key of the
    /// account may that drain drop an unsent entry that no key opens (CRYPTO_SPEC §16.9).
    ///
    /// # Errors
    /// If a key in the sign-in can't be read.
    pub fn cipher(&self) -> Result<ChangesetCipher, String> {
        let cipher = self.session().cipher()?;
        Ok(match self {
            Self::Unsupported(_) => cipher,
            Self::Current(..) | Self::Changed(..) => cipher.with_every_key(),
        })
    }
}

/// Why a device can't go on. It keeps every key it has. Nothing was saved, except that after
/// `Storage` the account's new key may be: then the next call goes on from there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FollowError {
    /// No answer that says anything. Ask again later.
    TryLater(NoAnswer),
    /// The access token isn't accepted. Renew it, then ask again.
    Unauthorized,
    /// This device isn't approved on the account (any more).
    NotAllowed,
    NotSignedIn,
    /// The sign-in, or what the app saved of the account's lists, couldn't be read or saved.
    Storage(String),
    /// The relay is on an earlier key than this device: it was restored from before the change
    /// (§16.9). Not a change to follow. Sync stops.
    RelayWentBack {
        relay: u32,
        device: u32,
    },
    /// A check of §16.5 failed. Sync stops.
    Refused(RotationError),
    /// The account is on its first key, as this device is, and what the relay sends with it doesn't
    /// fit. Not a key change.
    NoChange(RotationError),
}

/// Why an answer said nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoAnswer {
    pub why: String,
    /// Nobody was there, or nothing came back in time.
    pub unreachable: bool,
    /// How long the relay, or a proxy before it, asked to be left alone.
    pub wait: Option<Duration>,
}

impl std::fmt::Display for NoAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}

impl From<String> for NoAnswer {
    fn from(why: String) -> Self {
        Self {
            why,
            unreachable: false,
            wait: None,
        }
    }
}

impl From<&str> for NoAnswer {
    fn from(why: &str) -> Self {
        why.to_string().into()
    }
}

impl From<reqwest::Error> for NoAnswer {
    fn from(e: reqwest::Error) -> Self {
        let e = e.without_url();
        Self {
            why: e.to_string(),
            unreachable: e.is_connect() || e.is_timeout(),
            wait: None,
        }
    }
}

impl FollowError {
    fn without_a_change(self) -> Self {
        match self {
            Self::Refused(e) => Self::NoChange(e),
            e => e,
        }
    }
}

impl From<RotationError> for FollowError {
    fn from(e: RotationError) -> Self {
        Self::Refused(e)
    }
}

impl Session {
    /// Seals with this sign-in's key, and opens with its earlier ones too.
    ///
    /// # Errors
    /// If a key can't be read.
    pub fn cipher(&self) -> Result<ChangesetCipher, String> {
        Ok(ChangesetCipher::new(
            self.vault_key()?,
            self.epoch,
            self.tenant_id,
            SYNC_SCHEMA_VERSION,
            CRSQLITE_ENGINE_VERSION,
        )
        .with_older_keys(self.keyring()?))
    }

    /// The account's earlier vault keys.
    ///
    /// # Errors
    /// If what is saved isn't a list of keys.
    pub fn keyring(&self) -> Result<Keyring, String> {
        let mut keyring = Keyring::new();
        let Some(b64) = &self.keyring_b64 else {
            return Ok(keyring);
        };
        let bad = || "the saved earlier keys can't be read".to_string();
        let bytes = Zeroizing::new(B64.decode(b64).map_err(|_| bad())?);
        for entry in bytes.chunks(36) {
            let (epoch, key) = entry.split_first_chunk::<4>().ok_or_else(bad)?;
            let key: &[u8; 32] = key.try_into().map_err(|_| bad())?;
            keyring.add(u32::from_be_bytes(*epoch), key);
        }
        Ok(keyring)
    }

    /// Replaces the earlier keys, so the caller adds to [`Self::keyring`] first (§16.3).
    pub fn set_keyring(&mut self, keyring: &Keyring) {
        let mut bytes = Zeroizing::new(Vec::with_capacity(36 * keyring.newest_first().count()));
        for (epoch, key) in keyring.newest_first() {
            bytes.extend_from_slice(&epoch.to_be_bytes());
            bytes.extend_from_slice(key);
        }
        self.keyring_b64 = (!bytes.is_empty()).then(|| B64.encode(&*bytes));
    }
}

/// How often to start again when another part of the app changed the sign-in meanwhile.
const ATTEMPTS: usize = 3;

/// Compare the sign-in's key with the account's, take a newer one, and fetch the earlier ones.
///
/// Call it when the sync lanes start and whenever the relay names another epoch, before that
/// page or list is used. When nothing changed it costs one request and writes nothing, and two
/// calls at once are fine. After `Current` or `Changed` the sign-in holds every key of the
/// account's keyring.
///
/// `saved_lists` reads what the app saved for the account of the sign-in it is given. It is asked
/// only when there is a change to follow: an install that lost its record of the account goes on
/// under the same key.
///
/// # Errors
/// [`FollowError`]. On any of them the caller must not go on under the old key in this cycle.
pub async fn follow_key_change<S: SessionStore>(
    store: &S,
    saved_lists: impl Fn(&Session) -> Result<SavedLists, String>,
) -> Result<Followed, FollowError> {
    let mut before = signed_in(store)?;
    for _ in 0..ATTEMPTS {
        let served = match fetch(&before).await? {
            Answer::Keys(served) => served,
            Answer::NoRoute => {
                no_route(&before)?;
                return Ok(Followed::Unsupported(before));
            }
            Answer::NoList(_) if before.epoch == 0 => return Ok(Followed::Unsupported(before)),
            Answer::NoList(why) => return Err(FollowError::TryLater(why)),
        };
        let lists = || saved_lists(&before).map_err(FollowError::Storage);
        let checked = match check(&before, lists, &served) {
            Ok(checked) => checked,
            // Another caller may have followed the same change and saved its list already.
            Err(e) => match as_saved(store)? {
                now if state(&now) != state(&before) => {
                    before = now;
                    continue;
                }
                _ if served.vault_key_epoch == 0 => return Err(e.without_a_change()),
                _ => return Err(e),
            },
        };
        match save(store, &before, &checked)? {
            Saved::Done(s) if checked.epoch == before.epoch => {
                return Ok(Followed::Current(s, checked.list))
            }
            Saved::Done(s) => return Ok(Followed::Changed(s, checked.list)),
            Saved::Moved(s) => before = s,
        }
    }
    Err(FollowError::TryLater(
        "the sign-in kept changing meanwhile".into(),
    ))
}

/// The same for a pairing that waits for Yes (CRYPTO_SPEC §15.4): `s` isn't the app's sign-in, so
/// nothing is saved and the cache isn't touched. Returns `s` with the account's key, every earlier
/// key and the current list, or `None` if this relay can't change keys. The list is always compared,
/// also under the same key.
///
/// # Errors
/// [`FollowError`]. After `TryLater`, `Unauthorized` and `NotAllowed` nothing was compared.
pub(crate) async fn follow_for_pairing(
    s: &Session,
    lists: &SavedLists,
) -> Result<Option<(Session, SignedRoster)>, FollowError> {
    let served = match fetch(s).await? {
        Answer::Keys(served) => served,
        Answer::NoRoute => return no_route(s).map(|()| None),
        Answer::NoList(why) => return Err(FollowError::TryLater(why)),
    };
    let checked = check(s, || Ok(lists), &served)?;
    let staged_list = s.roster_fingerprint.as_ref() == Some(&checked.list_fingerprint);
    if checked.epoch == s.epoch && !staged_list {
        let signature = decode(&served.signature)?;
        as_receiver(s, lists, &checked.vault_key, &checked.keyring, |receiver| {
            receiver.check_list_under_same_key(&checked.list, &signature)
        })?;
    }
    let mut now = s.clone();
    now.set_keyring(&checked.keyring);
    checked.put_key_and_list(&mut now)?;
    Ok(Some((now, checked.list)))
}

/// A relay that changed a key has the route.
fn no_route(s: &Session) -> Result<(), FollowError> {
    if s.epoch == 0 {
        return Ok(());
    }
    Err(FollowError::RelayWentBack {
        relay: 0,
        device: s.epoch,
    })
}

/// The cache says "nobody" also when the store couldn't be read, so then the store has to say it.
fn signed_in<S: SessionStore>(store: &S) -> Result<Session, FollowError> {
    if let Some(s) = load_session(store).map_err(FollowError::Storage)? {
        return Ok(s);
    }
    as_saved(store)
}

fn as_saved<S: SessionStore>(store: &S) -> Result<Session, FollowError> {
    store
        .load_session_from_store()
        .map_err(FollowError::Storage)?
        .ok_or(FollowError::NotSignedIn)
}

pub(crate) enum Answer {
    Keys(AccountKeysResponse),
    /// The relay is too old to have the route.
    NoRoute,
    /// It has no device list of the account.
    NoList(NoAnswer),
}

/// `GET /account/keys`.
pub(crate) async fn fetch(s: &Session) -> Result<Answer, FollowError> {
    let url = format!("{}/account/keys", base_url(&s.server_url));
    let later = |e: reqwest::Error| FollowError::TryLater(e.into());
    let answer = relay_client()
        .get(&url)
        .query(&[("after", s.epoch)])
        .bearer_auth(&s.bearer)
        .send()
        .await
        .map_err(later)?;
    match answer.status() {
        status if status.is_success() => answer.json().await.map(Answer::Keys).map_err(later),
        StatusCode::UNAUTHORIZED => Err(FollowError::Unauthorized),
        StatusCode::FORBIDDEN => Err(FollowError::NotAllowed),
        status => {
            let asked = answer.headers().get(reqwest::header::RETRY_AFTER);
            let wait = asked
                .and_then(|v| v.to_str().ok()?.trim().parse().ok())
                .map(Duration::from_secs)
                .filter(|_| status == StatusCode::TOO_MANY_REQUESTS);
            let body = answer.text().await.map_err(later)?;
            let code = refusal_code(&body);
            let no_answer = NoAnswer {
                why: format!("relay error {}: {}", status.as_u16(), body.trim()),
                unreachable: false,
                wait,
            };
            // The route's own 404 has a code.
            // A proxy in front of a relay that is down answers without one too.
            if status != StatusCode::NOT_FOUND {
                return Err(FollowError::TryLater(no_answer));
            }
            if code.as_deref() == Some("not_found") {
                return Ok(Answer::NoList(no_answer));
            }
            if code.is_none()
                && !can_change_keys(&relay_client(), &s.server_url)
                    .await
                    .map_err(|e| FollowError::TryLater(e.into()))?
            {
                return Ok(Answer::NoRoute);
            }
            Err(FollowError::TryLater(no_answer))
        }
    }
}

/// An answer that passed every check. Has no `Debug`: it holds keys.
struct Checked {
    epoch: u32,
    vault_key: Zeroizing<[u8; 32]>,
    keyring: Keyring,
    list: SignedRoster,
    list_fingerprint: String,
}

impl Checked {
    fn put_key_and_list(&self, s: &mut Session) -> Result<(), RotationError> {
        s.vault_key_b64 = B64.encode(*self.vault_key);
        s.epoch = self.epoch;
        s.roster_counter =
            i64::try_from(self.list.counter).map_err(|_| RotationError::Malformed)?;
        s.roster_fingerprint = Some(self.list_fingerprint.clone());
        Ok(())
    }
}

fn check<L: std::borrow::Borrow<SavedLists>>(
    s: &Session,
    lists: impl FnOnce() -> Result<L, FollowError>,
    served: &AccountKeysResponse,
) -> Result<Checked, FollowError> {
    let relay = served.vault_key_epoch;
    if relay < s.epoch {
        return Err(FollowError::RelayWentBack {
            relay,
            device: s.epoch,
        });
    }
    let vault_key = Zeroizing::new(s.vault_key().map_err(FollowError::Storage)?);
    let keyring = s.keyring().map_err(FollowError::Storage)?;
    let wrapped_keyring = match &served.wrapped_keyring {
        Some(b64) => Some(B64.decode(b64).map_err(|_| RotationError::Malformed)?),
        None => None,
    };
    let (vault_key, keyring) = if relay == s.epoch {
        let mut all = keyring;
        // Restores what an earlier version of the app dropped. Epoch 0 has none.
        match wrapped_keyring {
            Some(wrapped) => all.add_all(&Keyring::open(
                &vault_key,
                &wrapped,
                s.tenant_id.as_bytes(),
                relay,
            )?),
            None if relay == 0 => {}
            None => return Err(RotationError::KeyringIncomplete.into()),
        }
        (vault_key, all)
    } else {
        adopt(
            s,
            lists()?.borrow(),
            served,
            &vault_key,
            &keyring,
            &wrapped_keyring.ok_or(RotationError::KeyringIncomplete)?,
        )?
    };
    let (list, list_fingerprint) = verify_roster_signed(
        Some(&served.device_list),
        Some(&served.signature),
        &vault_key,
    )
    .map_err(|e| match e.as_str() {
        LIST_NOT_SIGNED_BY_KEY => RotationError::ListSignature,
        _ => RotationError::Malformed,
    })?;
    if list.vault_key_epoch != relay {
        return Err(RotationError::ListEpoch.into());
    }
    check_roster_names_account(&list, s.tenant_id).map_err(|_| RotationError::ListAccount)?;
    Ok(Checked {
        epoch: relay,
        vault_key,
        keyring,
        list,
        list_fingerprint,
    })
}

fn adopt(
    s: &Session,
    lists: &SavedLists,
    served: &AccountKeysResponse,
    vault_key: &[u8; 32],
    keyring: &Keyring,
    wrapped_keyring: &[u8],
) -> Result<(Zeroizing<[u8; 32]>, Keyring), FollowError> {
    let envelopes: Vec<[u8; ENVELOPE_BYTES]> = served
        .envelopes
        .iter()
        .map(|e| decode(&e.envelope))
        .collect::<Result<_, _>>()?;
    let envelopes: Vec<ReceivedEnvelope<'_>> = served
        .envelopes
        .iter()
        .zip(&envelopes)
        .map(|(e, envelope)| ReceivedEnvelope {
            from_epoch: e.from_epoch,
            to_epoch: e.to_epoch,
            envelope,
        })
        .collect();
    let list =
        serde_json::from_value(served.device_list.clone()).map_err(|_| RotationError::Malformed)?;
    let list_signature = decode(&served.signature)?;
    let adopted = as_receiver(s, lists, vault_key, keyring, |receiver| {
        receiver.adopt(&AccountKeys {
            vault_key_epoch: served.vault_key_epoch,
            list: &list,
            list_signature: &list_signature,
            wrapped_keyring,
            envelopes: &envelopes,
        })
    })?;
    Ok((adopted.vault_key, adopted.keyring))
}

/// `check` with this device and what it holds.
fn as_receiver<T>(
    s: &Session,
    lists: &SavedLists,
    vault_key: &[u8; 32],
    keyring: &Keyring,
    check: impl FnOnce(&Receiver<'_>) -> Result<T, RotationError>,
) -> Result<T, FollowError> {
    let removed_devices: &[DeviceFingerprint] = match &lists.removed {
        RemovedDevices::Nobody => &[],
        RemovedDevices::These(devices) if devices.is_empty() => {
            return Err(FollowError::Storage(
                "the removed devices weren't loaded".into(),
            ))
        }
        RemovedDevices::These(devices) => devices,
    };
    // The key this sign-in's device is listed with.
    let device = DeviceIdentity {
        client_id: s.client_id,
        device_sk_b64: s.device_sk_b64.clone(),
    };
    let seed = Zeroizing::new(device.seed().map_err(FollowError::Storage)?);
    Ok(check(&Receiver {
        tenant_id: s.tenant_id.as_bytes(),
        client_id: s.client_id.as_bytes(),
        device_seed: &seed,
        epoch: s.epoch,
        vault_key,
        keyring,
        list_counter: s.roster_counter.max(lists.counter).max(0).unsigned_abs(),
        removed_devices,
    })?)
}

fn decode<const N: usize>(b64: &str) -> Result<[u8; N], RotationError> {
    B64.decode(b64)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(RotationError::Malformed)
}

enum Saved {
    Done(Session),
    /// It is another sign-in now, or its keys or its list moved: this one has to be checked.
    Moved(Session),
}

/// Save the keys in the sign-in as it is now, which may have a renewed token since `before`.
fn save<S: SessionStore>(
    store: &S,
    before: &Session,
    checked: &Checked,
) -> Result<Saved, FollowError> {
    let _guard = session_store_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut same = before.clone();
    same.set_keyring(&checked.keyring);
    let nothing_new = checked.epoch == before.epoch && same.keyring_b64 == before.keyring_b64;
    let mut s = match as_saved(store) {
        // There is nothing to save then, and the sign-in in memory has the account's key.
        Err(FollowError::Storage(e)) if nothing_new => {
            tracing::warn!("sync: the sign-in can't be read again: {e}");
            return Ok(Saved::Done(before.clone()));
        }
        saved => saved?,
    };
    if state(&s) != state(before) {
        return Ok(Saved::Moved(s));
    }
    s.set_keyring(&checked.keyring);
    let changed = checked.epoch != s.epoch;
    if changed {
        checked.put_key_and_list(&mut s)?;
    }
    if changed || s.keyring_b64 != before.keyring_b64 {
        if let Err(e) = store.store_session_to_store_locked(&s) {
            // The file may have the new key already, so memory must not keep the old one.
            if let Ok(saved) = as_saved(store) {
                remember(&saved);
            }
            return Err(FollowError::Storage(e));
        }
    }
    // Also when nothing had to be written: memory can be behind the file.
    remember(&s);
    Ok(Saved::Done(s))
}

/// The caller holds [`session_store_lock`].
fn remember(s: &Session) {
    let mut cache = cred_cache().write().unwrap_or_else(|e| e.into_inner());
    cache.session = Some(s.clone());
}

/// What an answer was checked against.
fn state(s: &Session) -> (&str, Uuid, Uuid, u32, &str, i64, Option<&str>) {
    (
        &s.server_url,
        s.tenant_id,
        s.client_id,
        s.epoch,
        &s.vault_key_b64,
        s.roster_counter,
        s.keyring_b64.as_deref(),
    )
}
