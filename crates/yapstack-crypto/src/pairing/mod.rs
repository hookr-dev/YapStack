// SPDX-License-Identifier: AGPL-3.0-only
//! Device pairing (CRYPTO_SPEC §15.3 to §15.7): the code, the channel, the four digits,
//! the grant and the proofs. This module does no networking and stores nothing.
//!
//! T is the trusted device that shows the code, N is the new device that reads it.
//!
//! ```text
//! T  TrustedWaiting ──M1──▶ TrustedGreeted ──M3──▶ TrustedReceived ──▶ TrustedComparing
//!      ──digits──▶ TrustedMatched ──M5──▶ TrustedGranted ──M6──▶ done
//! N  NewWaiting ──M2──▶ NewCommitted ──M4──▶ NewShowing ──M5──▶ NewGranted ──▶ done
//! ```
//!
//! Every step takes the state by value and returns the next one, so a step can't run twice
//! or out of order, and any error drops the session. Retrying needs a new code.
//!
//! What the caller still has to do, because it needs the relay, the roster or a disk
//! (§15.4, §15.7):
//!
//! - T: no code if [`RelayAddress::is_this_computer`], and the five-minute limit.
//! - T and N: warn if [`RelayAddress::is_plain_http`], and follow no redirect.
//! - T: the identity check, once, after the digits match and before
//!   [`TrustedMatched::enrol_proof`], tied to this session and this device's key.
//! - T: right before signing, and again on a retry, check that the verified roster lists T's
//!   own id with T's own key.
//! - T: check N's id against the roster before [`TrustedReceived::reveal`].
//! - T: if N is already listed, put [`PairedDevice::name`] in its entry before signing.
//! - T: upload the roster, and build [`AcceptedRoster`] only when the relay has it. Read the
//!   id and key from the accepted list, not from [`TrustedMatched::device`].
//! - N: refuse a session id it has used before, show [`RelayAddress::shown`] for the user to
//!   accept, and keep its own five-minute limit.
//! - N: save or stage its own id and key before M3 is sent.
//! - N: before [`NewGranted::signin_proof`], compare the [`Grant`] with a kept session, which
//!   must be the same account at the same epoch.
//! - N: take only the roster that carries [`Grant::roster_signature`], check the rest of the
//!   relay's answer against the [`Grant`], and compare with an older anchor.
//! - N: keep everything in one staged record, which nothing else uses, until the user has
//!   answered the question in step 14 with yes.
//!
//! # Memory
//!
//! Secrets held by these types are erased on drop, and the types have no `Debug`. `snow`
//! erases nothing: its copies of the one-time private keys, the code secret, the chaining
//! key and the message keys stay in freed memory until something overwrites them (§15.12).
//! The compiler may also leave copies of moved values on the stack.
//!
//! A session can't be driven out of order. The digits don't exist before the commitment
//! has been checked:
//!
//! ```
//! # use yapstack_crypto::pairing::*;
//! fn show(n: NewCommitted, m4: &[u8]) -> Result<String, PairError> {
//!     Ok(n.read_reveal(m4)?.digits().to_owned())
//! }
//! ```
//! ```compile_fail
//! # use yapstack_crypto::pairing::*;
//! fn show(n: NewCommitted, m4: &[u8]) -> Result<String, PairError> {
//!     Ok(n.digits().to_owned())
//! }
//! ```
//!
//! The grant can't be sent before the digits match:
//!
//! ```
//! # use yapstack_crypto::pairing::*;
//! fn send(t: TrustedComparing, typed: TypedDigits, r: &AcceptedRoster, a: &AccountToShare) -> Result<Vec<u8>, PairError> {
//!     Ok(t.compare(&typed)?.grant(r, a)?.0)
//! }
//! ```
//! ```compile_fail
//! # use yapstack_crypto::pairing::*;
//! fn send(t: TrustedComparing, typed: TypedDigits, r: &AcceptedRoster, a: &AccountToShare) -> Result<Vec<u8>, PairError> {
//!     Ok(t.grant(r, a)?.0)
//! }
//! ```
//!
//! There is one try at the digits:
//!
//! ```compile_fail
//! # use yapstack_crypto::pairing::*;
//! fn twice(t: TrustedComparing, a: TypedDigits, b: TypedDigits) -> bool {
//!     t.compare(&a).is_ok() || t.compare(&b).is_ok()
//! }
//! ```
//!
//! A code starts one session on N:
//!
//! ```compile_fail
//! # use yapstack_crypto::pairing::*;
//! fn twice(code: PairingCode) -> bool {
//!     NewWaiting::start(code).is_ok() || NewWaiting::start(code).is_ok()
//! }
//! ```
//!
//! And secrets, emails and device names can't be printed by accident:
//!
//! ```
//! # use yapstack_crypto::pairing::*;
//! fn print(e: PairError) -> String { format!("{e:?}") }
//! ```
//! ```compile_fail
//! # use yapstack_crypto::pairing::*;
//! fn print(code: PairingCode) -> String { format!("{code:?}") }
//! ```
//! ```compile_fail
//! # use yapstack_crypto::pairing::*;
//! fn print(grant: Grant) -> String { format!("{grant:?}") }
//! ```
//! ```compile_fail
//! # use yapstack_crypto::pairing::*;
//! fn print(device: PairedDevice) -> String { format!("{device:?}") }
//! ```
//! ```compile_fail
//! # use yapstack_crypto::pairing::*;
//! fn print(claim: SigninClaim) -> String { format!("{claim:?}") }
//! ```
//! ```compile_fail
//! # use yapstack_crypto::pairing::*;
//! fn print(claim: EnrolClaim) -> String { format!("{claim:?}") }
//! ```

mod address;
mod code;
mod dh;
mod flow;
mod proofs;
mod wire;

#[cfg(test)]
mod tests;

pub use address::{AddressProblem, RelayAddress};
pub use code::PairingCode;
pub use flow::{
    AcceptedRoster, AccountToShare, DeviceIdentity, GrantReply, NewCommitted, NewGranted,
    NewShowing, NewWaiting, PairedDevice, TrustedComparing, TrustedGranted, TrustedGreeted,
    TrustedMatched, TrustedReceived, TrustedWaiting, TypedDigits,
};
pub use proofs::{verify_enrol_proof, verify_signin_proof, EnrolClaim, SigninClaim};
pub use wire::{Grant, Refusal};

/// Why a pairing step failed. No variant carries data, so an error can be logged (§15.12).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PairError {
    #[error("made by a newer version of the app")]
    UnsupportedVersion,
    #[error("not a valid pairing code")]
    MalformedCode,
    #[error("a pairing message could not be read")]
    BadMessage,
    #[error("the other device changed its committed value")]
    Commitment,
    #[error("the digits do not match")]
    WrongDigits,
    #[error("a value given by the caller is not valid")]
    InvalidInput,
    #[error("the system random source failed")]
    Random,
}
