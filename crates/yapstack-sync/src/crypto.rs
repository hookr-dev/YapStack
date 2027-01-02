// SPDX-License-Identifier: AGPL-3.0-only
//! Changeset encryption per CRYPTO_SPEC §4 (envelope hierarchy) and §5 (AAD).
//!
//! Every changeset gets a FRESH random 32-byte data key (§4.1), wrapped under the
//! account `vault_key` with the COMMITTING envelope (§4.2,
//! `AAD = LP(version, "yapstack.wrap.data.v1", epoch_u32)`), and the serialized
//! changeset is sealed under that data key with the STANDARD envelope and the
//! changeset AAD (§5.2,
//! `LP(version, "yapstack.changeset.v1", tenant_id, client_id, client_seq,
//! schema_version, engine_version)`). The outbox blob is `wrapped_data_key ||
//! sealed_changeset`. The relay never sees plaintext or a bare data key.
//!
//! All crypto is delegated to `yapstack-crypto`; this module only builds AADs and
//! composes the two envelopes.

use rand::RngCore;
use uuid::Uuid;
use yapstack_crypto::aead::{lp, open_committing, open_standard, seal_committing, seal_standard};
use yapstack_crypto::rotation::Keyring;
use yapstack_crypto::sign::roster_signing_key;
use yapstack_crypto::{CryptoError, DOMAIN_CHANGESET, VERSION};

use crate::SyncError;

/// Domain string for the per-changeset data-key wrap (§4.2).
const WRAP_DATA_DOMAIN: &[u8] = b"yapstack.wrap.data.v1";

/// Domain string for the snapshot data-key wrap (§4.2). Distinct from the changeset
/// wrap so a snapshot data key can never be confused with a changeset one.
const WRAP_SNAPSHOT_DOMAIN: &[u8] = b"yapstack.wrap.snapshot.v1";

/// Domain string binding the snapshot payload envelope (§5, R2). A snapshot is the
/// seed device's compact CRR database file — it is encrypted exactly like a changeset
/// (fresh random data key wrapped under the vault key, payload sealed under the data
/// key) but with its OWN AAD domain and a `generation` counter instead of
/// `(client_id, client_seq)`. The relay stores it as an opaque blob and never reads it.
const SNAPSHOT_DOMAIN: &[u8] = b"yapstack.snapshot.v1";

/// Fixed length of a committing envelope wrapping a 32-byte key:
/// `version(1) + commitment(32) + nonce(24) + ct(32) + tag(16)`.
pub(crate) const WRAPPED_KEY_LEN: usize = 1 + 32 + 24 + 32 + 16;

/// The two-envelope compose/decompose shared by every cipher in this module
/// (§4.1/§4.2): a fresh random data key wrapped under the account `vault_key`, the
/// payload sealed under that data key, concatenated as `wrapped_data_key || sealed`.
///
/// The implementor supplies its OWN wrap AAD by name, so only the payload AAD is
/// ever passed positionally — the two AADs cannot be transposed at a call site, which
/// would silently move a §5.2 payload binding onto the key wrap.
trait TwoEnvelope {
    /// The current vault key and its epoch.
    fn current(&self) -> (u32, &[u8; 32]);
    fn wrap_aad(&self, epoch: u32) -> Vec<u8>;

    /// Earlier vault keys that may open a blob. Nothing is sealed under them.
    fn older(&self) -> Option<&Keyring> {
        None
    }

    fn seal(&self, payload_aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, SyncError> {
        let mut data_key = [0u8; 32];
        let mut wrap_nonce = [0u8; 24];
        let mut ct_nonce = [0u8; 24];
        let mut rng = rand::thread_rng();
        rng.fill_bytes(&mut data_key);
        rng.fill_bytes(&mut wrap_nonce);
        rng.fill_bytes(&mut ct_nonce);

        let (epoch, vault_key) = self.current();
        let wrapped = seal_committing(vault_key, &wrap_nonce, &data_key, &self.wrap_aad(epoch))?;
        debug_assert_eq!(wrapped.len(), WRAPPED_KEY_LEN);
        let sealed = seal_standard(&data_key, &ct_nonce, plaintext, payload_aad)?;

        let mut out = Vec::with_capacity(wrapped.len() + sealed.len());
        out.extend_from_slice(&wrapped);
        out.extend_from_slice(&sealed);
        Ok(out)
    }

    fn open(&self, payload_aad: &[u8], blob: &[u8]) -> Result<Vec<u8>, SyncError> {
        if blob.len() < WRAPPED_KEY_LEN {
            return Err(SyncError::Crypto(CryptoError::Malformed));
        }
        let (wrapped, sealed) = blob.split_at(WRAPPED_KEY_LEN);
        // The blob carries no epoch, and two keys can share one, so the keys are tried (§16.3).
        let open = |(epoch, key)| open_committing(key, wrapped, &self.wrap_aad(epoch));
        let data_key_vec = open(self.current()).or_else(|e| {
            self.older()
                .and_then(|older| older.newest_first().find_map(|k| open(k).ok()))
                .ok_or(e)
        })?;
        let data_key: [u8; 32] = data_key_vec
            .as_slice()
            .try_into()
            .map_err(|_| SyncError::Crypto(CryptoError::Malformed))?;
        let pt = open_standard(&data_key, sealed, payload_aad)?;
        Ok(pt)
    }
}

/// Immutable per-account/device crypto context for changesets.
#[derive(Clone)]
pub struct ChangesetCipher {
    vault_key: [u8; 32],
    epoch: u32,
    older: Keyring,
    has_every_key: bool,
    checked_earlier: bool,
    tenant_id: Uuid,
    schema_version: u32,
    engine_version: u32,
}

impl ChangesetCipher {
    pub fn new(
        vault_key: [u8; 32],
        epoch: u32,
        tenant_id: Uuid,
        schema_version: u32,
        engine_version: u32,
    ) -> Self {
        Self {
            vault_key,
            epoch,
            older: Keyring::new(),
            has_every_key: false,
            checked_earlier: false,
            tenant_id,
            schema_version,
            engine_version,
        }
    }

    /// Also open what was sealed under the account's earlier vault keys (§16.3).
    #[must_use]
    pub fn with_older_keys(mut self, older: Keyring) -> Self {
        self.older = older;
        self
    }

    /// The older keys are all that the account's keyring holds, from a fetch that has just
    /// succeeded. Only then may an unsent entry that no key opens be dropped (§16.9).
    #[must_use]
    pub fn with_every_key(mut self) -> Self {
        self.has_every_key = true;
        self
    }

    /// The key was compared with the account's before an earlier cycle, not before this one. The
    /// account can have another key with the same number by now, if the relay was restored. So no
    /// relay recovery begins or ends under it ([`SyncError::KeyNotCompared`], §16.9).
    pub fn set_checked_earlier(&mut self) {
        self.checked_earlier = true;
    }

    pub(crate) fn may_recover(&self) -> Result<(), SyncError> {
        if self.checked_earlier {
            return Err(SyncError::KeyNotCompared);
        }
        Ok(())
    }

    /// Names the keys this opens with and gives none away: for each one its epoch and the public
    /// key that checks the device lists it signs (§7.2). `None` without an earlier key.
    pub(crate) fn key_names(&self) -> Option<String> {
        self.older.newest_first().next()?;
        let names = std::iter::once(self.current())
            .chain(self.older.newest_first())
            .map(|(epoch, key)| {
                let public = roster_signing_key(key).verifying_key().to_bytes();
                let hex: String = public.iter().map(|b| format!("{b:02x}")).collect();
                format!("{epoch}:{hex} ")
            })
            .collect();
        Some(names)
    }

    /// The number of the key it seals with.
    #[must_use]
    pub fn epoch(&self) -> u32 {
        self.epoch
    }

    pub fn has_every_key(&self) -> bool {
        self.has_every_key
    }

    /// Whether an entry starting with `wrapped`, its wrapped data key, is under the current key.
    pub(crate) fn is_under_current_key(&self, wrapped: &[u8]) -> bool {
        open_committing(&self.vault_key, wrapped, &self.wrap_aad(self.epoch)).is_ok()
    }

    fn changeset_aad(&self, client_id: Uuid, client_seq: i64) -> Vec<u8> {
        lp(&[
            &[VERSION],
            DOMAIN_CHANGESET,
            self.tenant_id.as_bytes(),
            client_id.as_bytes(),
            &(client_seq as u64).to_be_bytes(),
            &self.schema_version.to_be_bytes(),
            &self.engine_version.to_be_bytes(),
        ])
    }

    /// Encrypt one changeset for `(client_id, client_seq)`. Returns the opaque
    /// outbox blob `wrapped_data_key || sealed_changeset`.
    pub fn encrypt(
        &self,
        client_id: Uuid,
        client_seq: i64,
        plaintext: &[u8],
    ) -> Result<Vec<u8>, SyncError> {
        self.seal(&self.changeset_aad(client_id, client_seq), plaintext)
    }

    /// Decrypt an outbox blob authored by `(client_id, client_seq)`.
    ///
    /// A tampered or version-mismatched blob returns an error (a §11.3 quarantine
    /// path — never a panic on attacker bytes).
    pub fn decrypt(
        &self,
        client_id: Uuid,
        client_seq: i64,
        blob: &[u8],
    ) -> Result<Vec<u8>, SyncError> {
        self.open(&self.changeset_aad(client_id, client_seq), blob)
    }
}

impl TwoEnvelope for ChangesetCipher {
    fn current(&self) -> (u32, &[u8; 32]) {
        (self.epoch, &self.vault_key)
    }

    fn wrap_aad(&self, epoch: u32) -> Vec<u8> {
        lp(&[&[VERSION], WRAP_DATA_DOMAIN, &epoch.to_be_bytes()])
    }

    fn older(&self) -> Option<&Keyring> {
        Some(&self.older)
    }
}

/// Encrypts/decrypts a DB SNAPSHOT (R2 bootstrap artifact). Same two-envelope
/// construction as [`ChangesetCipher`] — a fresh random data key wrapped under the
/// account `vault_key`, the (large) snapshot payload sealed under that data key — but
/// bound to the snapshot AAD domain and a monotonic `generation` instead of a
/// `(client_id, client_seq)`. The relay stores the resulting blob opaquely (§9-style
/// blob store) and can never open it: it holds no vault key.
#[derive(Clone)]
pub struct SnapshotCipher {
    vault_key: [u8; 32],
    epoch: u32,
    tenant_id: Uuid,
}

impl SnapshotCipher {
    pub fn new(vault_key: [u8; 32], epoch: u32, tenant_id: Uuid) -> Self {
        Self {
            vault_key,
            epoch,
            tenant_id,
        }
    }

    fn payload_aad(&self, generation: u64) -> Vec<u8> {
        lp(&[
            &[VERSION],
            SNAPSHOT_DOMAIN,
            self.tenant_id.as_bytes(),
            &generation.to_be_bytes(),
        ])
    }

    /// Encrypt a snapshot payload for `generation`. Returns the opaque blob
    /// `wrapped_data_key || sealed_snapshot`.
    pub fn encrypt(&self, generation: u64, plaintext: &[u8]) -> Result<Vec<u8>, SyncError> {
        self.seal(&self.payload_aad(generation), plaintext)
    }

    /// Decrypt a snapshot blob for `generation`. A tampered/wrong-generation/wrong-key
    /// blob returns an error (never a panic on attacker bytes, §11.3).
    pub fn decrypt(&self, generation: u64, blob: &[u8]) -> Result<Vec<u8>, SyncError> {
        self.open(&self.payload_aad(generation), blob)
    }
}

impl TwoEnvelope for SnapshotCipher {
    fn current(&self) -> (u32, &[u8; 32]) {
        (self.epoch, &self.vault_key)
    }

    fn wrap_aad(&self, epoch: u32) -> Vec<u8> {
        lp(&[&[VERSION], WRAP_SNAPSHOT_DOMAIN, &epoch.to_be_bytes()])
    }
}
