// SPDX-License-Identifier: AGPL-3.0-only
//! The part of the sync client that every app shares: what the apps say to a relay and how
//! they check its answers. It sits above `yapstack-sync`, which holds the engine.
//!
//! Nothing here knows which app it is in. The app passes its own version to the functions that
//! compare versions, and its own store for the saved secrets ([`secrets::SecretStore`]).

pub mod cache;
pub mod device_list;
pub mod durable;
pub mod identity;
pub mod key_follow;
pub mod keys;
pub mod probe;
pub mod relay;
pub mod secrets;
pub mod session_file;
pub mod sign_in;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
pub mod types;
pub mod version;

pub const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;
