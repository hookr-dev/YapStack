// SPDX-License-Identifier: AGPL-3.0-only
//! What the rotator signs with its device key (CRYPTO_SPEC §16.6). The relay checks it.

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use sha2::{Digest, Sha256};

use super::{next_epoch, RotationError, ENVELOPE_BYTES, WRAP_BYTES};
use crate::aead::lp;

const DOMAIN: &[u8] = b"yapstack.rotate.v1";

/// One device's envelope, as the request carries it. Has no `Debug`: it holds the envelope.
#[derive(Clone, Copy)]
pub struct DeviceEnvelope {
    pub client_id: [u8; 16],
    pub envelope: [u8; ENVELOPE_BYTES],
}

/// Everything a rotation changes. Has no `Debug`: `recovery_auth_key` is secret.
#[derive(Clone, Copy)]
pub struct RotateClaim<'a> {
    pub tenant_id: &'a [u8; 16],
    /// The rotator's.
    pub client_id: &'a [u8; 16],
    pub from_epoch: u32,
    /// Of the new device list, which covers its epoch, counter and devices.
    pub list_signature: &'a [u8; 64],
    pub wrapped_vault_key_password: &'a [u8; WRAP_BYTES],
    pub wrapped_vault_key_recovery: &'a [u8; WRAP_BYTES],
    pub recovery_auth_key: &'a [u8],
    pub wrapped_keyring: &'a [u8],
    /// Strictly ascending by client id.
    pub envelopes: &'a [DeviceEnvelope],
}

impl RotateClaim<'_> {
    /// Sign with the rotator's 32-byte Ed25519 seed (§7.1).
    ///
    /// # Errors
    /// [`RotationError::EnvelopeOrder`] or [`RotationError::LastEpoch`].
    pub fn sign(&self, device_seed: &[u8; 32]) -> Result<[u8; 64], RotationError> {
        let message = self.message()?;
        Ok(SigningKey::from_bytes(device_seed)
            .sign(&message)
            .to_bytes())
    }

    /// Check a proof against the **stored** key of the rotator, strictly (A10).
    ///
    /// # Errors
    /// As [`RotateClaim::sign`], or [`RotationError::Proof`].
    pub fn verify(
        &self,
        device_public_key: &[u8; 32],
        proof: &[u8; 64],
    ) -> Result<(), RotationError> {
        let message = self.message()?;
        VerifyingKey::from_bytes(device_public_key)
            .and_then(|key| key.verify_strict(&message, &Signature::from_bytes(proof)))
            .map_err(|_| RotationError::Proof)
    }

    pub(super) fn message(&self) -> Result<Vec<u8>, RotationError> {
        if self
            .envelopes
            .windows(2)
            .any(|pair| pair[0].client_id >= pair[1].client_id)
        {
            return Err(RotationError::EnvelopeOrder);
        }
        let from_epoch = self.from_epoch.to_be_bytes();
        let to_epoch = next_epoch(self.from_epoch)?.to_be_bytes();
        let recovery_hash = Sha256::digest(self.recovery_auth_key);
        let keyring_hash = Sha256::digest(self.wrapped_keyring);
        let mut fields: Vec<&[u8]> = vec![
            DOMAIN,
            self.tenant_id,
            self.client_id,
            &from_epoch,
            &to_epoch,
            self.list_signature,
            self.wrapped_vault_key_password,
            self.wrapped_vault_key_recovery,
            &recovery_hash,
            &keyring_hash,
        ];
        for device in self.envelopes {
            fields.push(&device.client_id);
            fields.push(&device.envelope);
        }
        Ok(lp(&fields))
    }
}
