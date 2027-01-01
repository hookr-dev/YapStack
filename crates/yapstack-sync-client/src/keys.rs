// SPDX-License-Identifier: AGPL-3.0-only
//! Wrapping the vault key under a password or a recovery code (CRYPTO_SPEC §4.2, §6.2).

use base64::Engine as _;
use rand::rngs::OsRng;
use rand::RngCore;
use subtle::ConstantTimeEq;
use uuid::Uuid;
use yapstack_crypto::roster::SignedRoster;
use yapstack_crypto::rotation::{open_vault_key, Keyring, VaultWrap};
use zeroize::Zeroizing;

use crate::device_list::*;
use crate::types::Session;
use crate::B64;

/// AAD domain for the password-wrapped vault key (CRYPTO_SPEC §4.2).
pub const WRAP_VAULT_PW_DOMAIN: &[u8] = b"yapstack.wrap.vault.pw.v1";

/// AAD domain for the recovery-wrapped vault key (CRYPTO_SPEC §4.2/§6.2).
pub const WRAP_VAULT_REC_DOMAIN: &[u8] = b"yapstack.wrap.vault.rec.v1";

/// Split the 160-bit recovery code into the recovery WRAP key and the recovery AUTH
/// key by HKDF-Expand over the `yapstack.recovery.v1` PRK (§6.2). Block 1 (`[0..32]`)
/// is byte-identical to `kdf::recovery_key` (the vault-wrap key); block 2 (`[32..64]`)
/// is the domain-separated `recovery_auth_key` sent to `/auth/recover`, mirroring the
/// password path's auth/master split (§2.3) so the code's wrap key is never exposed as
/// an auth token. Delegates to the shared `kdf::recovery_split` primitive so this ceremony
/// and the §13.7 KAT vectors can never drift (no local crypto).
pub fn recovery_key_and_auth(recovery_bytes: &[u8; 20]) -> ([u8; 32], [u8; 32]) {
    yapstack_crypto::kdf::recovery_split(recovery_bytes)
}

/// Committing-envelope wrap of the vault key under `k_root` (master or recovery key),
/// AAD = `LP(version, domain)` (§4.2, C1 version-first).
pub fn wrap_vault_key(
    k_root: &[u8; 32],
    vault_key: &[u8; 32],
    domain: &[u8],
) -> Result<Vec<u8>, String> {
    let mut nonce = [0u8; 24];
    OsRng.fill_bytes(&mut nonce);
    let aad = yapstack_crypto::aead::lp(&[&[yapstack_crypto::VERSION], domain]);
    yapstack_crypto::aead::seal_committing(k_root, &nonce, vault_key, &aad)
        .map_err(|e| e.to_string())
}

/// Unwrap a committing-envelope vault key blob (§4.2). Decrypt failure = quarantine
/// (§11.3), surfaced verbatim; the caller never proceeds with a forged key.
pub fn unwrap_vault_key(k_root: &[u8; 32], blob: &[u8], domain: &[u8]) -> Result<[u8; 32], String> {
    let aad = yapstack_crypto::aead::lp(&[&[yapstack_crypto::VERSION], domain]);
    let pt =
        yapstack_crypto::aead::open_committing(k_root, blob, &aad).map_err(|e| e.to_string())?;
    pt.try_into()
        .map_err(|_| "unwrapped vault key has wrong length".to_string())
}

/// A sign-in or recovery on an account of any epoch (§16.2): open the wrap for the epoch the
/// served list names, and check that the list is this account's and signed with the key inside.
/// Returns the key, the list and its fingerprint.
///
/// # Errors
/// If the wrap doesn't open for that epoch, or the list fails a check.
pub fn open_served_vault_key(
    kind: VaultWrap,
    wrapping_key: &[u8; 32],
    wrap_b64: &str,
    tenant_id: Uuid,
    device_list: Option<&serde_json::Value>,
    signature_b64: Option<&str>,
) -> Result<(Zeroizing<[u8; 32]>, SignedRoster, String), String> {
    let (Some(device_list), Some(signature_b64)) = (device_list, signature_b64) else {
        return Err(NO_SIGNED_LIST.to_string());
    };
    // Not checked yet: only its epoch is used before its signature is.
    let named: SignedRoster = serde_json::from_value(device_list.clone())
        .map_err(|e| format!("malformed roster JSON: {e}"))?;
    let wrap = B64.decode(wrap_b64).map_err(|e| e.to_string())?;
    let epoch = named.vault_key_epoch;
    let key =
        open_vault_key(kind, wrapping_key, &wrap, tenant_id.as_bytes(), epoch).map_err(|e| {
            tracing::warn!("sync: the served key doesn't open for epoch {epoch}: {e}");
            LIST_DOESNT_FIT_KEY.to_string()
        })?;
    let (list, fingerprint) = verify_roster_signed(Some(device_list), Some(signature_b64), &key)
        .map_err(|e| {
            if e == LIST_NOT_SIGNED_BY_KEY {
                LIST_DOESNT_FIT_KEY.to_string()
            } else {
                e
            }
        })?;
    check_roster_names_account(&list, tenant_id)?;
    Ok((key, list, fingerprint))
}

/// Why the wrap of a password the relay accepted doesn't count.
#[derive(Debug, PartialEq, Eq)]
pub enum PasswordRefused {
    /// It doesn't open for the epoch of this device's key.
    Wrong,
    /// It opens, to another vault key than the one held here.
    OtherKey,
}

/// CRYPTO_SPEC §16.6: a password counts only if the account's wrap opens to the vault key this
/// device holds, so a relay that waves any password through gains nothing.
pub fn check_password_wrap(
    session: &Session,
    master_key: &[u8; 32],
    wrap: &[u8],
) -> Result<(), PasswordRefused> {
    let (kind, tenant_id) = (VaultWrap::Password, session.tenant_id.as_bytes());
    let opened = open_vault_key(kind, master_key, wrap, tenant_id, session.epoch)
        .map_err(|_| PasswordRefused::Wrong)?;
    let held = session
        .vault_key()
        .map(Zeroizing::new)
        .map_err(|_| PasswordRefused::OtherKey)?;
    if bool::from(opened.ct_eq(&*held)) {
        Ok(())
    } else {
        Err(PasswordRefused::OtherKey)
    }
}

/// The account's earlier keys are missing from a sign-in, or don't open under its key.
pub const EARLIER_KEYS_UNREADABLE: &str = "Your account's earlier keys on the Relay can't be \
     opened. Nothing was changed. Ask whoever runs the Relay.";

/// The earlier keys that come with a sign-in or recovery (§16.3). An account at epoch 0 has none.
///
/// # Errors
/// [`EARLIER_KEYS_UNREADABLE`].
pub fn open_served_keyring(
    vault_key: &[u8; 32],
    wrapped_b64: Option<&str>,
    tenant_id: Uuid,
    epoch: u32,
) -> Result<Keyring, String> {
    let Some(b64) = wrapped_b64 else {
        return if epoch == 0 {
            Ok(Keyring::new())
        } else {
            Err(EARLIER_KEYS_UNREADABLE.to_string())
        };
    };
    B64.decode(b64)
        .ok()
        .and_then(|wrapped| Keyring::open(vault_key, &wrapped, tenant_id.as_bytes(), epoch).ok())
        .ok_or_else(|| EARLIER_KEYS_UNREADABLE.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_served_wrap_opens_only_for_the_epoch_its_list_names() {
        use crate::device_list::sign_roster_for_upload;
        use yapstack_crypto::rotation::seal_vault_key;

        let (root, key, tenant) = ([1u8; 32], [2u8; 32], Uuid::from_u128(7));
        let served = |epoch: u32, tenant_id: Uuid, signer: [u8; 32]| {
            let list = SignedRoster {
                version: 1,
                tenant_id,
                vault_key_epoch: epoch,
                counter: 4,
                devices: Vec::new(),
            };
            sign_roster_for_upload(&list, &signer).unwrap()
        };
        for (kind, v1) in [
            (VaultWrap::Password, WRAP_VAULT_PW_DOMAIN),
            (VaultWrap::Recovery, WRAP_VAULT_REC_DOMAIN),
        ] {
            let open = |wrap: &[u8], (list, signature, _): (serde_json::Value, String, String)| {
                {
                    let (list, signature) = (Some(&list), Some(signature.as_str()));
                    open_served_vault_key(kind, &root, &B64.encode(wrap), tenant, list, signature)
                }
                .map(|(key, list, _)| (*key, list.vault_key_epoch))
            };
            let old = wrap_vault_key(&root, &key, v1).unwrap();
            let new = seal_vault_key(kind, &root, &key, tenant.as_bytes(), 1).unwrap();
            assert_eq!(open(&old, served(0, tenant, key)), Ok((key, 0)));
            assert_eq!(open(&new, served(1, tenant, key)), Ok((key, 1)));
            assert!(open(&old, served(1, tenant, key)).is_err());
            assert!(open(&new, served(0, tenant, key)).is_err());
            assert!(open(&new, served(2, tenant, key)).is_err());
            assert!(open(&new, served(1, tenant, [3; 32])).is_err());
            assert!(open(&new, served(1, Uuid::from_u128(8), key)).is_err());
            // What alpha.15 opens at epoch 0 is what this version writes there.
            let zero = seal_vault_key(kind, &root, &key, tenant.as_bytes(), 0).unwrap();
            assert_eq!(unwrap_vault_key(&root, &zero, v1), Ok(key));
        }
    }

    #[test]
    fn earlier_keys_are_whole_or_an_error() {
        let (key, tenant) = ([2u8; 32], Uuid::from_u128(7));
        let mut keyring = Keyring::new();
        keyring.add(0, &[1; 32]);
        let sealed = keyring.seal(&key, tenant.as_bytes(), 1).unwrap();
        let open = |wrapped: Option<&str>, epoch| {
            open_served_keyring(&key, wrapped, tenant, epoch).map(|k| k.newest_first().count())
        };
        assert_eq!(open(None, 0), Ok(0));
        // After a restore the number can be 0 again (CRYPTO_SPEC §16.2).
        let at_0 = keyring.seal(&key, tenant.as_bytes(), 0).unwrap();
        assert_eq!(open(Some(&B64.encode(&at_0)), 0), Ok(1));
        assert_eq!(open(Some(&B64.encode(&sealed)), 1), Ok(1));
        let bad = || Err(EARLIER_KEYS_UNREADABLE.to_string());
        assert_eq!(open(None, 1), bad());
        assert_eq!(open(Some("?"), 1), bad());
        assert_eq!(open(Some(&B64.encode(&sealed)), 2), bad());
        assert_eq!(open(Some(&B64.encode(&sealed[1..])), 1), bad());
    }

    #[test]
    fn recovery_wrap_block_matches_kdf_recovery_key() {
        // Block 1 of the 64-byte HKDF expansion MUST equal kdf::recovery_key (the vault
        // wrap key), so the recovery code still unwraps a vault key wrapped under it.
        let rb = [7u8; 20];
        let (wrap, auth) = recovery_key_and_auth(&rb);
        assert_eq!(wrap.to_vec(), yapstack_crypto::kdf::recovery_key(&rb));
        // The auth key is domain-separated (block 2), never equal to the wrap key.
        assert_ne!(wrap, auth);
    }

    #[test]
    fn recovery_key_and_auth_matches_13_7_literal_vectors() {
        // Pin this stack's ceremony split to the SAME LOCKED §13.7 literals the crypto-crate
        // KAT asserts (input 000102..13), so the two stacks can never silently drift apart.
        let rb: [u8; 20] = [
            0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d,
            0x0e, 0x0f, 0x10, 0x11, 0x12, 0x13,
        ];
        let (wrap, auth) = recovery_key_and_auth(&rb);
        let to_hex = |b: &[u8; 32]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        assert_eq!(
            to_hex(&wrap),
            "39684df2364fab3f87645c80ad59c9eec298ea212c84f3fbb7c49f303f6557c5",
            "recovery_key drifted from the LOCKED §13.7 vector"
        );
        assert_eq!(
            to_hex(&auth),
            "1e5ad1dbc106f5791bb28d514097f462fece2837b3b5a02b6708364d6655db8b",
            "recovery_auth_key drifted from the LOCKED §13.7 vector"
        );
    }
}
