// SPDX-License-Identifier: AGPL-3.0-only
//! The proof a device signs to replace the account's recovery code (CRYPTO_SPEC §16.7, A14).

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use sha2::{Digest, Sha256};

use crate::aead::lp;
use crate::CryptoError;

const REPLACE_DOMAIN: &[u8] = b"yapstack.recovery.replace.v1";

/// What a device signs when it replaces the recovery code, so that a stolen access token alone
/// can't. Has no `Debug`: `recovery_auth_key` is secret.
#[derive(Clone, Copy)]
pub struct ReplaceClaim<'a> {
    pub tenant_id: &'a [u8; 16],
    pub client_id: &'a [u8; 16],
    /// The version this replacement makes: the current one + 1.
    pub version: u64,
    pub vault_key_epoch: u32,
    pub wrapped_vault_key_recovery: &'a [u8],
    pub recovery_auth_key: &'a [u8],
}

impl ReplaceClaim<'_> {
    /// Sign with the device's 32-byte Ed25519 seed (§7.1).
    #[must_use]
    pub fn sign(&self, device_seed: &[u8; 32]) -> [u8; 64] {
        SigningKey::from_bytes(device_seed)
            .sign(&self.message())
            .to_bytes()
    }

    /// Check a proof against the **stored** key of the device, strictly (A10).
    ///
    /// # Errors
    /// [`CryptoError::Signature`] if the key or the signature is not valid.
    pub fn verify(
        &self,
        device_public_key: &[u8; 32],
        proof: &[u8; 64],
    ) -> Result<(), CryptoError> {
        VerifyingKey::from_bytes(device_public_key)
            .and_then(|key| key.verify_strict(&self.message(), &Signature::from_bytes(proof)))
            .map_err(|_| CryptoError::Signature)
    }

    fn message(&self) -> Vec<u8> {
        lp(&[
            REPLACE_DOMAIN,
            self.tenant_id,
            self.client_id,
            &self.version.to_be_bytes(),
            &self.vault_key_epoch.to_be_bytes(),
            &Sha256::digest(self.wrapped_vault_key_recovery),
            &Sha256::digest(self.recovery_auth_key),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEED: [u8; 32] = [7; 32];
    const TENANT: [u8; 16] = [0x11; 16];
    const CLIENT: [u8; 16] = [0x22; 16];
    const WRAP: [u8; 105] = [0x33; 105];
    const AUTH: [u8; 32] = [0x44; 32];

    fn claim() -> ReplaceClaim<'static> {
        ReplaceClaim {
            tenant_id: &TENANT,
            client_id: &CLIENT,
            version: 5,
            vault_key_epoch: 0,
            wrapped_vault_key_recovery: &WRAP,
            recovery_auth_key: &AUTH,
        }
    }

    /// The bytes and the signature, computed outside this crate from the text of §16.7 (Node's
    /// `crypto`). A change in the order, a width or the domain breaks every app and relay pair.
    #[test]
    fn the_proof_matches_its_vector() {
        assert_eq!(hex::encode(claim().message()), "0000001c796170737461636b2e7265636f766572792e7265706c6163652e763100000010111111111111111111111111111111110000001022222222222222222222222222222222000000080000000000000005000000040000000000000020072c8ad1f593d776177717f6042bac0250fe309b4f087923bfad6bb53eb4423900000020bb391415c05e39d77ca17381d3be3f7d0cd5e5332e5a579311adaa0aa62106e9");
        assert_eq!(hex::encode(claim().sign(&SEED)), "e1ce1b7250c7a96ee909f0b39ae6aa4784053030f1017a8aa5d354cf91f78396627080bc722076391feb946f2e9048241e691969c6d1e4a29f87de084b797c01");
    }

    #[test]
    fn a_proof_holds_for_exactly_what_was_signed() {
        let key = SigningKey::from_bytes(&SEED).verifying_key().to_bytes();
        let proof = claim().sign(&SEED);
        claim().verify(&key, &proof).unwrap();

        let refused = |c: ReplaceClaim| c.verify(&key, &proof).is_err();
        let c = claim();
        assert!(refused(ReplaceClaim {
            tenant_id: &CLIENT,
            ..c
        }));
        assert!(refused(ReplaceClaim {
            client_id: &TENANT,
            ..c
        }));
        assert!(refused(ReplaceClaim { version: 6, ..c }));
        assert!(refused(ReplaceClaim {
            vault_key_epoch: 1,
            ..c
        }));
        assert!(refused(ReplaceClaim {
            wrapped_vault_key_recovery: &[0x34; 105],
            ..c
        }));
        assert!(refused(ReplaceClaim {
            recovery_auth_key: &[0x45; 32],
            ..c
        }));
        let other = SigningKey::from_bytes(&[8; 32]).verifying_key().to_bytes();
        assert!(c.verify(&other, &proof).is_err());
    }
}
