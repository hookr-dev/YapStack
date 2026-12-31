//! The desktop's side of `yapstack_sync_client::pairing_staged`: the new device's staged pairing
//! (CRYPTO_SPEC §15.4).

use super::*;
use yapstack_sync_client::pairing::PairingHost;
use yapstack_sync_client::pairing_staged as staged;
#[cfg(test)]
pub(super) use yapstack_sync_client::pairing_staged::{unix_now, FAIL_AT};
pub use yapstack_sync_client::pairing_staged::{PairedYesRefusedDto, StagedQuestionDto};
pub(super) use yapstack_sync_client::pairing_staged::{StageRefused, StagedRecord, YesStopped};

pub(super) static PAIRING: PairingHost<DesktopStore, fn(&Session, &str)> = PairingHost {
    renewal: &RENEWAL,
    staged_path: || Ok(session_enc_path()?.with_file_name(staged::STAGED_FILENAME)),
    spawn: |work| {
        tauri::async_runtime::spawn(work);
    },
    device_name: device_label,
    // A paired device that is confirmed saves the enrolled set (PD1).
    after_yes: pairing_check::save_enrolled_set,
};

#[cfg(test)]
pub(super) fn load_staged() -> Result<Option<StagedRecord>, String> {
    staged::unchecked::load_staged(&PAIRING)
}

#[cfg(test)]
pub(super) fn write_staged(record: &StagedRecord) -> Result<(), String> {
    staged::unchecked::write_staged(&PAIRING, record)
}

#[cfg(test)]
pub(super) fn delete_staged() -> Result<(), String> {
    staged::unchecked::delete_staged(&PAIRING)
}

#[cfg(test)]
pub(super) fn write_unreadable_staged() {
    staged::write_unreadable_staged(&PAIRING)
}

pub(super) fn has_staged() -> bool {
    staged::has_staged(&PAIRING)
}

pub(super) fn stage(record: &StagedRecord) -> Result<(), StageRefused> {
    staged::stage(&PAIRING, record)
}

pub(super) fn staged_question() -> Result<Option<StagedQuestionDto>, String> {
    staged::staged_question(&PAIRING)
}

pub(super) fn apply_start_rules() {
    staged::apply_start_rules(&PAIRING)
}

pub(super) fn drop_staged_for_sign_in() {
    staged::drop_staged_for_sign_in(&PAIRING)
}

pub(super) async fn answer_yes() -> Result<(), YesStopped> {
    staged::answer_yes(&PAIRING).await
}

pub(super) async fn answer_no() {
    staged::answer_no(&PAIRING).await
}
