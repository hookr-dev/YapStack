// SPDX-License-Identifier: AGPL-3.0-only
//! Every earlier vault key of the account, sealed under the current one (CRYPTO_SPEC §16.3).

use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use super::{list_key, random_nonce, RotationError};
use crate::aead::{lp, open_committing, seal_committing};
use crate::VERSION;

const DOMAIN: &[u8] = b"yapstack.wrap.vault.keyring.v1";

/// The most a relay keeps.
pub const MAX_WRAPPED_KEYRING_BYTES: usize = 64 * 1024;

/// `epoch(u32be) || vault_key(32)`.
const ENTRY_BYTES: usize = 36;
type Entry = [u8; ENTRY_BYTES];

/// Earlier vault keys. Two can have the same epoch, so nothing here finds a key by its epoch:
/// try them (§16.3).
#[derive(Clone, Default)]
pub struct Keyring {
    /// Strictly ascending.
    entries: Zeroizing<Vec<Entry>>,
}

fn entry(epoch: u32, vault_key: &[u8; 32]) -> Zeroizing<Entry> {
    let mut entry = Zeroizing::new([0u8; ENTRY_BYTES]);
    entry[..4].copy_from_slice(&epoch.to_be_bytes());
    entry[4..].copy_from_slice(vault_key);
    entry
}

fn parts(entry: &Entry) -> (u32, &[u8; 32]) {
    let (epoch, key) = entry.split_first_chunk().expect("an entry has 36 bytes");
    let key = key.try_into().expect("an entry has 36 bytes");
    (u32::from_be_bytes(*epoch), key)
}

impl Keyring {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a key. One that is there already stays once.
    pub fn add(&mut self, epoch: u32, vault_key: &[u8; 32]) {
        self.add_entries(&[*entry(epoch, vault_key)]);
    }

    /// Add every key of `other`.
    pub fn add_all(&mut self, other: &Self) {
        self.add_entries(&other.entries);
    }

    fn add_entries(&mut self, new: &[Entry]) {
        // A new list, because growing the old one would leave a copy behind.
        let mut entries = Zeroizing::new(Vec::with_capacity(self.entries.len() + new.len()));
        entries.extend_from_slice(&self.entries);
        entries.extend_from_slice(new);
        entries.sort_unstable();
        entries.dedup();
        self.entries = entries;
    }

    /// Every key with its own epoch, newest first: the order to try them in after the current one.
    pub fn newest_first(&self) -> impl Iterator<Item = (u32, &[u8; 32])> {
        self.entries.iter().rev().map(parts)
    }

    pub(super) fn contains(&self, epoch: u32, vault_key: &[u8; 32]) -> bool {
        let wanted = entry(epoch, vault_key);
        self.entries.iter().any(|e| e.ct_eq(&*wanted).into())
    }

    /// Whether one of these keys signed the list an anchor was saved from. `anchor_key` is the
    /// anchor's `list_key` (§16.2).
    #[must_use]
    pub fn has_key_of_list(&self, anchor_key: &[u8; 32]) -> bool {
        self.newest_first()
            .any(|(_, key)| list_key(key) == *anchor_key)
    }

    /// Seal under the new current key.
    ///
    /// # Errors
    /// [`RotationError::CurrentKeyInKeyring`], [`RotationError::KeyringTooLarge`] or
    /// [`RotationError::Random`].
    pub fn seal(
        &self,
        vault_key: &[u8; 32],
        tenant_id: &[u8; 16],
        epoch: u32,
    ) -> Result<Vec<u8>, RotationError> {
        self.seal_with_nonce(vault_key, tenant_id, epoch, &random_nonce()?)
    }

    pub(super) fn seal_with_nonce(
        &self,
        vault_key: &[u8; 32],
        tenant_id: &[u8; 16],
        epoch: u32,
        nonce: &[u8; 24],
    ) -> Result<Vec<u8>, RotationError> {
        if self
            .newest_first()
            .any(|(_, key)| key.ct_eq(vault_key).into())
        {
            return Err(RotationError::CurrentKeyInKeyring);
        }
        let plain = Zeroizing::new(self.entries.concat());
        let sealed = seal_committing(vault_key, nonce, &plain, &aad(tenant_id, epoch))
            .map_err(|_| RotationError::Malformed)?;
        if sealed.len() > MAX_WRAPPED_KEYRING_BYTES {
            return Err(RotationError::KeyringTooLarge);
        }
        Ok(sealed)
    }

    /// Open the keyring of exactly this account and epoch.
    ///
    /// # Errors
    /// [`RotationError::KeyringTooLarge`], [`RotationError::Open`], or
    /// [`RotationError::Malformed`] if the entries aren't whole and strictly ascending.
    pub fn open(
        vault_key: &[u8; 32],
        wrapped: &[u8],
        tenant_id: &[u8; 16],
        epoch: u32,
    ) -> Result<Self, RotationError> {
        if wrapped.len() > MAX_WRAPPED_KEYRING_BYTES {
            return Err(RotationError::KeyringTooLarge);
        }
        let plain = open_committing(vault_key, wrapped, &aad(tenant_id, epoch))
            .map(Zeroizing::new)
            .map_err(|_| RotationError::Open)?;
        let mut entries = Zeroizing::new(Vec::with_capacity(plain.len() / ENTRY_BYTES));
        for chunk in plain.chunks(ENTRY_BYTES) {
            entries.push(Entry::try_from(chunk).map_err(|_| RotationError::Malformed)?);
        }
        if entries.windows(2).any(|pair| pair[0] >= pair[1]) {
            return Err(RotationError::Malformed);
        }
        Ok(Self { entries })
    }
}

fn aad(tenant_id: &[u8; 16], epoch: u32) -> Vec<u8> {
    lp(&[&[VERSION], DOMAIN, tenant_id, &epoch.to_be_bytes()])
}
