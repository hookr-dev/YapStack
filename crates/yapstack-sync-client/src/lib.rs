// SPDX-License-Identifier: AGPL-3.0-only
//! The part of the sync client that every app shares: what the apps say to a relay and how
//! they check its answers. It sits above `yapstack-sync`, which holds the engine.
//!
//! Nothing here knows which app it is in. The app passes its own version to the functions that
//! compare versions, and its own store for the saved secrets ([`secrets::SecretStore`]).

pub mod binding;
pub mod cache;
mod cutover;
pub mod device_list;
pub mod device_notices;
// The sync loop reads the list. Only tests reach this from outside.
#[cfg(not(any(test, feature = "test-support")))]
mod device_watch;
#[cfg(any(test, feature = "test-support"))]
pub mod device_watch;
pub mod drain;
pub mod durable;
pub mod identity;
pub mod key_check;
pub mod key_follow;
pub mod key_stop;
pub mod keys;
pub mod library;
pub mod new_device;
pub mod pairing;
// The inside of the new device's side of pairing. An app uses it through [`new_device`]; only
// tests reach it from outside.
#[cfg(not(any(test, feature = "test-support")))]
mod pairing_new;
#[cfg(any(test, feature = "test-support"))]
pub mod pairing_new;
#[cfg(not(any(test, feature = "test-support")))]
mod pairing_staged;
#[cfg(any(test, feature = "test-support"))]
pub mod pairing_staged;
pub mod probe;
pub mod recovery_record;
pub mod relay;
pub mod remembered;
pub mod removed;
pub mod renewal;
pub mod saved_list;
pub mod secrets;
pub mod session_file;
pub mod sign_in;
pub mod status;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
pub mod types;
pub mod version;
pub mod wake;

pub use cutover::{discard_legacy_sync_copy, perform_cutover, recover_interrupted_cutover};

pub const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;
