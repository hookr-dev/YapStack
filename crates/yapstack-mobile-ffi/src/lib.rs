//! The Rust crates the Apple apps call, exported through UniFFI as one
//! static library. Cargo features pick what a build carries: `polish` for
//! the keyboard extension, `full` for the app.

uniffi::setup_scaffolding!();

#[cfg(feature = "polish")]
mod polish;

#[cfg(feature = "full")]
mod chat;
#[cfg(feature = "sync")]
mod convert;
#[cfg(feature = "full")]
mod dictations;
#[cfg(feature = "full")]
mod library;
#[cfg(feature = "full")]
mod write;
#[cfg(feature = "full")]
mod writer;
