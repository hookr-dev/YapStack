// SPDX-License-Identifier: AGPL-3.0-only
//! Ed25519 proofs used by pairing (CRYPTO_SPEC §15.4, §15.8). The relay uses the two
//! `verify_` functions and nothing else from this module.

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};

use crate::aead::lp;
use crate::CryptoError;

const DEVICE_DOMAIN: &[u8] = b"yapstack.pair.device.v1";
const ENROL_DOMAIN: &[u8] = b"yapstack.pair.enrol.v1";
const SIGNIN_DOMAIN: &[u8] = b"yapstack.pair.signin.v1";

/// What T signs when it uploads a roster that adds a paired device. Has no `Debug`: it holds
/// the session id.
#[derive(Clone, Copy)]
pub struct EnrolClaim<'a> {
    pub session_id: &'a [u8; 16],
    /// Of the Noise handshake that T and the new device made. It names this exchange even if a
    /// session id is ever used twice.
    pub handshake_hash: &'a [u8; 32],
    pub tenant_id: &'a [u8; 16],
    pub approver_client_id: &'a [u8; 16],
    pub client_id: &'a [u8; 16],
    pub public_key: &'a [u8; 32],
    /// SHA-256 of the roster's canonical bytes (§7.2) in the same upload. The relay can't check
    /// the roster's signature, so it checks this, and takes the counter, epoch and members from
    /// that same roster.
    pub roster_digest: &'a [u8; 32],
    /// Signature on the roster in the same upload (§7.2). It names exactly one roster, and it
    /// covers the roster's counter.
    pub roster_signature: &'a [u8; 64],
}

impl EnrolClaim<'_> {
    pub(super) fn sign(&self, approver_key: &SigningKey) -> [u8; 64] {
        approver_key.sign(&self.message()).to_bytes()
    }

    fn message(&self) -> Vec<u8> {
        lp(&[
            ENROL_DOMAIN,
            self.session_id,
            self.handshake_hash,
            self.tenant_id,
            self.approver_client_id,
            self.client_id,
            self.public_key,
            self.roster_digest,
            self.roster_signature,
        ])
    }
}

/// What N signs to sign in once with its device key. Has no `Debug`: it holds the
/// session id.
#[derive(Clone, Copy)]
pub struct SigninClaim<'a> {
    pub session_id: &'a [u8; 16],
    /// The one the relay stored from T's enrolment.
    pub handshake_hash: &'a [u8; 32],
    pub tenant_id: &'a [u8; 16],
    pub client_id: &'a [u8; 16],
}

impl SigninClaim<'_> {
    pub(super) fn sign(&self, device_key: &SigningKey) -> [u8; 64] {
        device_key.sign(&self.message()).to_bytes()
    }

    fn message(&self) -> Vec<u8> {
        lp(&[
            SIGNIN_DOMAIN,
            self.session_id,
            self.handshake_hash,
            self.tenant_id,
            self.client_id,
        ])
    }
}

/// Check an enrolment against the **stored** key of the approving device.
///
/// # Errors
/// [`CryptoError::Signature`] if the key or the signature is not valid.
pub fn verify_enrol_proof(
    approver_public_key: &[u8; 32],
    claim: &EnrolClaim<'_>,
    proof: &[u8; 64],
) -> Result<(), CryptoError> {
    verify(approver_public_key, &claim.message(), proof)
}

/// Check a device-key sign-in against the **stored** key of the device.
///
/// # Errors
/// [`CryptoError::Signature`] if the key or the signature is not valid.
pub fn verify_signin_proof(
    device_public_key: &[u8; 32],
    claim: &SigninClaim<'_>,
    proof: &[u8; 64],
) -> Result<(), CryptoError> {
    verify(device_public_key, &claim.message(), proof)
}

/// M3's signature, tied to this session by the handshake hash.
pub(super) fn device_message(
    handshake_hash: &[u8; 32],
    client_id: &[u8; 16],
    public_key: &[u8; 32],
    label: &str,
    platform: &str,
) -> Vec<u8> {
    lp(&[
        DEVICE_DOMAIN,
        handshake_hash,
        client_id,
        public_key,
        label.as_bytes(),
        platform.as_bytes(),
    ])
}

pub(super) fn verify(
    public_key: &[u8; 32],
    message: &[u8],
    signature: &[u8; 64],
) -> Result<(), CryptoError> {
    VerifyingKey::from_bytes(public_key)
        .and_then(|key| key.verify_strict(message, &Signature::from_bytes(signature)))
        .map_err(|_| CryptoError::Signature)
}
