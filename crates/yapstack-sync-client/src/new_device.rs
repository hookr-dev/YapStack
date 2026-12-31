// SPDX-License-Identifier: AGPL-3.0-only
//! What an app uses of the new device's side of pairing (CRYPTO_SPEC §15.4). What the app does
//! itself is listed at [`crate::pairing::PairingHost`].

pub use crate::pairing_new::{
    accept_relay, cancel_new, new_status, read_code, start_as_new_device, NewPairingDto,
};
pub use crate::pairing_staged::{
    answer_no, answer_yes, apply_start_rules, drop_staged_for_sign_in, has_staged, staged_question,
    PairedYesRefusedDto, StagedQuestionDto, YesStopped, STAGED_FILENAME,
};
