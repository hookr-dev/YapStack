// SPDX-License-Identifier: AGPL-3.0-only
//! The two wraps of the vault key (CRYPTO_SPEC §4.2, §16.2).

use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use super::{check_list_signature, random_nonce, Key, RotationError};
use crate::aead::{lp, open_committing, seal_committing};
use crate::roster::SignedRoster;
use crate::VERSION;

/// `version || commitment(32) || nonce(24) || key(32) || tag(16)`.
pub const WRAP_BYTES: usize = 105;

/// Which secret the vault key is wrapped under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultWrap {
    /// `master_key` (§2.3).
    Password,
    /// `recovery_key` (§6.2).
    Recovery,
}

impl VaultWrap {
    /// Epoch 0 has the v1 wrap, and a v1 wrap always means epoch 0.
    fn aad(self, tenant_id: &[u8; 16], epoch: u32) -> Vec<u8> {
        let v1: &[u8] = match self {
            Self::Password => b"yapstack.wrap.vault.pw.v1",
            Self::Recovery => b"yapstack.wrap.vault.rec.v1",
        };
        let v2: &[u8] = match self {
            Self::Password => b"yapstack.wrap.vault.pw.v2",
            Self::Recovery => b"yapstack.wrap.vault.rec.v2",
        };
        if epoch == 0 {
            lp(&[&[VERSION], v1])
        } else {
            lp(&[&[VERSION], v2, tenant_id, &epoch.to_be_bytes()])
        }
    }
}

/// Wrap the vault key of `epoch`.
///
/// # Errors
/// [`RotationError::Random`].
pub fn seal_vault_key(
    kind: VaultWrap,
    wrapping_key: &[u8; 32],
    vault_key: &[u8; 32],
    tenant_id: &[u8; 16],
    epoch: u32,
) -> Result<[u8; WRAP_BYTES], RotationError> {
    seal_with_nonce(
        kind,
        wrapping_key,
        vault_key,
        tenant_id,
        epoch,
        &random_nonce()?,
    )
}

pub(super) fn seal_with_nonce(
    kind: VaultWrap,
    wrapping_key: &[u8; 32],
    vault_key: &[u8; 32],
    tenant_id: &[u8; 16],
    epoch: u32,
    nonce: &[u8; 24],
) -> Result<[u8; WRAP_BYTES], RotationError> {
    seal_committing(wrapping_key, nonce, vault_key, &kind.aad(tenant_id, epoch))
        .ok()
        .and_then(|wrap| wrap.try_into().ok())
        .ok_or(RotationError::Malformed)
}

/// Open a wrap as the one of exactly this account and epoch.
///
/// # Errors
/// [`RotationError::Malformed`] or [`RotationError::Open`].
pub fn open_vault_key(
    kind: VaultWrap,
    wrapping_key: &[u8; 32],
    wrap: &[u8],
    tenant_id: &[u8; 16],
    epoch: u32,
) -> Result<Key, RotationError> {
    if wrap.len() != WRAP_BYTES {
        return Err(RotationError::Malformed);
    }
    let plain = open_committing(wrapping_key, wrap, &kind.aad(tenant_id, epoch))
        .map(Zeroizing::new)
        .map_err(|_| RotationError::Open)?;
    let mut key = Key::default();
    key.copy_from_slice(&plain);
    Ok(key)
}

/// A sign-in or recovery: open the wrap for the epoch **the served list names**, and check that
/// the list is signed with the key inside (§16.2).
///
/// # Errors
/// As [`open_vault_key`], or [`RotationError::ListSignature`].
pub fn open_vault_key_for_list(
    kind: VaultWrap,
    wrapping_key: &[u8; 32],
    wrap: &[u8],
    tenant_id: &[u8; 16],
    list: &SignedRoster,
    signature: &[u8; 64],
) -> Result<Key, RotationError> {
    let key = open_vault_key(kind, wrapping_key, wrap, tenant_id, list.vault_key_epoch)?;
    check_list_signature(&key, list, signature)?;
    Ok(key)
}

/// Whether the wrap opens to the key this device holds. If the password is right and this is
/// false, the device isn't on the account's key (§16.6).
#[must_use]
pub fn wrap_holds(
    kind: VaultWrap,
    wrapping_key: &[u8; 32],
    wrap: &[u8],
    tenant_id: &[u8; 16],
    epoch: u32,
    vault_key: &[u8; 32],
) -> bool {
    open_vault_key(kind, wrapping_key, wrap, tenant_id, epoch)
        .is_ok_and(|key| key.ct_eq(vault_key).into())
}
