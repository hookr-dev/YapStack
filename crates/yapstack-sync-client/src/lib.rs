// SPDX-License-Identifier: AGPL-3.0-only
//! The part of the sync client that every app shares: what the apps say to a relay and how
//! they check its answers. It sits above `yapstack-sync`, which holds the engine.
//!
//! Nothing here reads or writes saved credentials, and nothing here knows which app it is in:
//! the app passes its own version to the functions that compare versions.

pub mod device_list;
pub mod keys;
pub mod probe;
pub mod relay;
pub mod sign_in;
pub mod types;
pub mod version;

pub const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;
