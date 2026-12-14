// SPDX-License-Identifier: AGPL-3.0-only
//! Device pairing (CRYPTO_SPEC §15). Only the proofs the relay checks are here so far;
//! `proofs.rs` is a byte-for-byte copy of the one in #324, which brings the rest.

#[allow(dead_code)] // The signing half is used by the rest of the module, which #324 brings.
mod proofs;

pub use proofs::{verify_enrol_proof, verify_signin_proof, EnrolClaim, SigninClaim};
