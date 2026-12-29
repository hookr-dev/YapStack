// SPDX-License-Identifier: AGPL-3.0-only
//! Changing the account's vault key (CRYPTO_SPEC §16, A13): the wraps, the keyring, the envelope
//! for each device, the rotator's proof, and what a receiver checks. This module does no
//! networking and stores nothing. The relay checks the rotator's proof with it; no app calls it
//! yet.
//!
//! What the caller still has to do:
//!
//! - The rotator seals to the devices the user confirmed, and to no other (§16.8).
//! - The rotator opens both wraps, the keyring and its own envelope again, from the exact bytes
//!   it is about to send (§16.6).
//! - A receiver retries a network error, and stops sync on any error from [`Receiver::adopt`].
//!   It saves nothing from a failed one (§16.5).
//!
//! Secrets held by these types are erased on drop, and the types have no `Debug`. `snow` erases
//! nothing, as in [`crate::pairing`].
//!
//! ```
//! # use yapstack_crypto::rotation::*;
//! fn print(e: RotationError) -> String { format!("{e:?}") }
//! ```
//! ```compile_fail
//! # use yapstack_crypto::rotation::*;
//! fn print(k: Keyring) -> String { format!("{k:?}") }
//! ```
//! ```compile_fail
//! # use yapstack_crypto::rotation::*;
//! fn print(a: Adopted) -> String { format!("{a:?}") }
//! ```
//! ```compile_fail
//! # use yapstack_crypto::rotation::*;
//! fn print(r: Receiver) -> String { format!("{r:?}") }
//! ```
//! ```compile_fail
//! # use yapstack_crypto::rotation::*;
//! fn print(k: AccountKeys) -> String { format!("{k:?}") }
//! ```
//! ```compile_fail
//! # use yapstack_crypto::rotation::*;
//! fn print(e: ReceivedEnvelope) -> String { format!("{e:?}") }
//! ```
//! ```compile_fail
//! # use yapstack_crypto::rotation::*;
//! fn print(e: DeviceEnvelope) -> String { format!("{e:?}") }
//! ```
//! ```compile_fail
//! # use yapstack_crypto::rotation::*;
//! fn print(c: RotateClaim) -> String { format!("{c:?}") }
//! ```

mod envelope;
mod keyring;
mod proof;
mod receive;
mod wrap;

#[cfg(test)]
mod tests;

pub use envelope::{open_envelope, seal_envelope, Recipient, ENVELOPE_BYTES};
pub use keyring::{Keyring, MAX_WRAPPED_KEYRING_BYTES};
pub use proof::{DeviceEnvelope, RotateClaim};
pub use receive::{AccountKeys, Adopted, ReceivedEnvelope, Receiver};
pub use wrap::{
    open_vault_key, open_vault_key_for_list, seal_vault_key, wrap_holds, VaultWrap, WRAP_BYTES,
};

use rand_core::{OsRng, RngCore};
use zeroize::Zeroizing;

use crate::roster::{self, SignedRoster};
use crate::sign;

/// A 32-byte key, erased on drop.
pub type Key = Zeroizing<[u8; 32]>;

/// Why a step failed. No variant carries data, so an error can be logged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RotationError {
    #[error("the key number can't go any higher")]
    LastEpoch,
    #[error("sealed data has the wrong length or layout")]
    Malformed,
    #[error("sealed data doesn't open with this key, account and epoch")]
    Open,
    #[error("a device key can't be used to receive a key")]
    DeviceKey,
    #[error("the keyring holds the key it is sealed under")]
    CurrentKeyInKeyring,
    #[error("the keyring is too large")]
    KeyringTooLarge,
    #[error("the envelopes are not in ascending order of client id")]
    EnvelopeOrder,
    #[error("the proof is not valid")]
    Proof,
    #[error("the envelopes don't lead from this device's key to the current one")]
    Chain,
    #[error("the device list is not signed with this key")]
    ListSignature,
    #[error("the device list names another epoch")]
    ListEpoch,
    #[error("the device list is for another account")]
    ListAccount,
    #[error("the device list doesn't have this device with its own key")]
    NotListed,
    #[error("the device list is not newer than the saved one")]
    ListCounter,
    #[error("the device list brings back a removed device")]
    BringsBackRemoved,
    #[error("the keyring lacks a key that came before")]
    KeyringIncomplete,
    #[error("the system random source failed")]
    Random,
}

/// The epoch a rotation from `from_epoch` makes (§16.3).
///
/// # Errors
/// [`RotationError::LastEpoch`] at `u32::MAX`.
pub fn next_epoch(from_epoch: u32) -> Result<u32, RotationError> {
    from_epoch.checked_add(1).ok_or(RotationError::LastEpoch)
}

fn random_nonce() -> Result<[u8; 24], RotationError> {
    let mut nonce = [0u8; 24];
    OsRng
        .try_fill_bytes(&mut nonce)
        .map_err(|_| RotationError::Random)?;
    Ok(nonce)
}

/// §7.2: the list is signed with the key derived from this vault key.
fn check_list_signature(
    vault_key: &[u8; 32],
    list: &SignedRoster,
    signature: &[u8; 64],
) -> Result<(), RotationError> {
    let bytes = roster::canonical_bytes(list).map_err(|_| RotationError::Malformed)?;
    sign::verify_roster(&list_key(vault_key), &bytes, signature)
        .map_err(|_| RotationError::ListSignature)
}

fn list_key(vault_key: &[u8; 32]) -> [u8; 32] {
    sign::roster_signing_key(vault_key)
        .verifying_key()
        .to_bytes()
}
