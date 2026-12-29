// SPDX-License-Identifier: AGPL-3.0-only
//! The new vault key, sealed to one device (CRYPTO_SPEC §16.4), and the X25519 form of a
//! device's Ed25519 key.

use ed25519_dalek::{SigningKey, VerifyingKey};
use snow::Builder;
use zeroize::Zeroizing;

use super::{next_epoch, Key, RotationError};
use crate::aead::lp;
use crate::hkdf;
use crate::pairing::dh;

const NOISE_PATTERN: &str = "Noise_Npsk0_25519_ChaChaPoly_SHA256";
const PSK_INFO: &[u8] = b"yapstack.rotate.psk.v1";
const PROLOGUE_DOMAIN: &[u8] = b"yapstack.rotate.envelope.v1";

/// `e(32) || key(32) || tag(16)`.
pub const ENVELOPE_BYTES: usize = 80;

/// A device the user confirmed (§16.8), with the key from the list.
#[derive(Clone, Copy)]
pub struct Recipient<'a> {
    pub client_id: &'a [u8; 16],
    pub public_key: &'a [u8; 32],
}

/// `x_pub`. Refuses a key that doesn't decode, or is outside the main subgroup. `is_weak`
/// refuses every key of small order. It is needed for the identity, which is in the subgroup.
pub(super) fn x25519_public(ed25519_pub: &[u8; 32]) -> Result<[u8; 32], RotationError> {
    let key = VerifyingKey::from_bytes(ed25519_pub).map_err(|_| RotationError::DeviceKey)?;
    if key.is_weak() || !key.to_edwards().is_torsion_free() {
        return Err(RotationError::DeviceKey);
    }
    Ok(key.to_montgomery().to_bytes())
}

/// `x_priv`, clamped.
pub(super) fn x25519_private(device_seed: &[u8; 32]) -> Key {
    let mut key = Zeroizing::new(SigningKey::from_bytes(device_seed).to_scalar_bytes());
    key[0] &= 248;
    key[31] &= 127;
    key[31] |= 64;
    key
}

pub(super) fn psk(from_key: &[u8; 32]) -> Key {
    let okm = Zeroizing::new(hkdf::expand(from_key, PSK_INFO, 32));
    let mut psk = Key::default();
    psk.copy_from_slice(&okm);
    psk
}

pub(super) fn prologue(
    tenant_id: &[u8; 16],
    from_epoch: u32,
    to: &Recipient<'_>,
) -> Result<Vec<u8>, RotationError> {
    Ok(lp(&[
        PROLOGUE_DOMAIN,
        tenant_id,
        &from_epoch.to_be_bytes(),
        &next_epoch(from_epoch)?.to_be_bytes(),
        to.client_id,
        to.public_key,
    ]))
}

fn noise<'a>() -> Builder<'a> {
    let pattern = NOISE_PATTERN.parse().expect("the pattern is a constant");
    Builder::with_resolver(pattern, Box::new(dh::Resolver))
}

/// Seal `to_key`, the key after `from_key`, so that only this device can open it.
///
/// # Errors
/// [`RotationError::DeviceKey`], [`RotationError::LastEpoch`], or [`RotationError::Random`].
pub fn seal_envelope(
    tenant_id: &[u8; 16],
    from_epoch: u32,
    from_key: &[u8; 32],
    to_key: &[u8; 32],
    to: &Recipient<'_>,
) -> Result<[u8; ENVELOPE_BYTES], RotationError> {
    seal_with(noise(), tenant_id, from_epoch, from_key, to_key, to)
}

pub(super) fn seal_with(
    builder: Builder<'_>,
    tenant_id: &[u8; 16],
    from_epoch: u32,
    from_key: &[u8; 32],
    to_key: &[u8; 32],
    to: &Recipient<'_>,
) -> Result<[u8; ENVELOPE_BYTES], RotationError> {
    let remote = x25519_public(to.public_key)?;
    let prologue = prologue(tenant_id, from_epoch, to)?;
    let psk = psk(from_key);
    let mut out = [0u8; ENVELOPE_BYTES];
    // The inputs are checked above, so all that is left to fail is the random source.
    builder
        .remote_public_key(&remote)
        .and_then(|b| b.psk(0, &psk))
        .and_then(|b| b.prologue(&prologue))
        .and_then(Builder::build_initiator)
        .and_then(|mut state| state.write_message(to_key, &mut out))
        .map_err(|_| RotationError::Random)?;
    Ok(out)
}

#[cfg(test)]
pub(super) fn builder_with_ephemeral(key: &[u8; 32]) -> Builder<'_> {
    noise().fixed_ephemeral_key_for_testing_only(key)
}

/// Open this device's own envelope with the key it has, `from_key`.
///
/// # Errors
/// [`RotationError::Malformed`], [`RotationError::LastEpoch`] or [`RotationError::Open`].
pub fn open_envelope(
    tenant_id: &[u8; 16],
    from_epoch: u32,
    from_key: &[u8; 32],
    client_id: &[u8; 16],
    device_seed: &[u8; 32],
    envelope: &[u8],
) -> Result<Key, RotationError> {
    if envelope.len() != ENVELOPE_BYTES {
        return Err(RotationError::Malformed);
    }
    let public_key = SigningKey::from_bytes(device_seed)
        .verifying_key()
        .to_bytes();
    let me = Recipient {
        client_id,
        public_key: &public_key,
    };
    let prologue = prologue(tenant_id, from_epoch, &me)?;
    let private = x25519_private(device_seed);
    let psk = psk(from_key);
    let mut key = Key::default();
    noise()
        .local_private_key(private.as_slice())
        .and_then(|b| b.psk(0, &psk))
        .and_then(|b| b.prologue(&prologue))
        .and_then(Builder::build_responder)
        .and_then(|mut state| state.read_message(envelope, key.as_mut_slice()))
        .map_err(|_| RotationError::Open)?;
    Ok(key)
}
