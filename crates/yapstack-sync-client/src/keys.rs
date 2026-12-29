// SPDX-License-Identifier: AGPL-3.0-only
//! Wrapping the vault key under a password or a recovery code (CRYPTO_SPEC §4.2, §6.2).

use rand::rngs::OsRng;
use rand::RngCore;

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

#[cfg(test)]
mod tests {
    use super::*;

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
