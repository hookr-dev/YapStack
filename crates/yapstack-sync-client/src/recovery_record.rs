// SPDX-License-Identifier: AGPL-3.0-only
//! What a device remembers about the account's recovery codes, and what that tells the person. A
//! stored [`Record`] names the codes that were shown and sent here, by the hash of their wrap, and
//! the relay's answers name the one that counts the same way.

use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use yapstack_common::auth::RecoveryCodeInfo;

use crate::remembered::account_entry;
use crate::secrets::{SecretStore, DELETE_REASON_OVERWRITE};
use crate::types::Session;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum LastRecoveryCode {
    /// It was never sent to the relay, so it isn't active.
    NeverSent,
    /// It, or one shown here before it, was sent, and no answer settled it. Keep them and the one
    /// before them. While `waiting`, trying again settles it. Otherwise making another code does.
    Unconfirmed,
}

/// Something to tell the person until they dismiss it with `sync_dismiss_recovery_code_notice`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RecoveryCodeNotice {
    /// Another device replaced the code. `device` is `None` when it isn't on the list any more.
    ChangedElsewhere {
        device: Option<String>,
        version: u32,
        /// The account's encryption key was changed too.
        #[serde(rename = "keyChanged")]
        key_changed: bool,
    },
    /// The relay has an earlier code again, for example after it was restored from a backup.
    WentBack { version: u32 },
    /// The last code shown here is the active one, though its confirmation never arrived.
    LastCodeActive { version: u32 },
    /// The last code shown here is not active. One shown here before it is: it was sent, and its
    /// confirmation never arrived. Codes from before that one no longer work.
    EarlierCodeActive { version: u32 },
    /// The last code shown here is not active, and won't be.
    LastCodeNotActive { version: u32 },
}

const RECORD_PREFIX: &str = "recovery-code-v1:";

/// Names one recovery code without saying anything about it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeId {
    pub version: u64,
    pub wrap_hash: String,
}

impl CodeId {
    pub fn of(info: &RecoveryCodeInfo) -> Self {
        Self {
            version: info.version,
            wrap_hash: info.wrap_hash.clone(),
        }
    }
}

/// The code that counts, as far as the person knows.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Known {
    /// The one from sign-up.
    #[default]
    First,
    /// Whichever counts when this device, new to the account, first asks.
    Joined,
    Code(CodeId),
}

/// What this device remembers about the account's recovery codes. Never a code.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub known: Known,
    /// The epoch of the key this device had when the person learned of `known`.
    #[serde(default)]
    pub known_epoch: u32,
    /// The last code shown here, until the person knows what became of it.
    pub shown: Option<CodeId>,
    /// Codes that may be active. Written before the request goes out, so nothing that happens
    /// later can lose one.
    pub sent: Vec<CodeId>,
    /// What the relay had when it was last asked for a notice.
    pub told: Option<CodeId>,
}

impl Record {
    /// Whether a code that was sent may still become active: always without an answer from the
    /// relay (`now`), and otherwise while its version isn't taken.
    pub fn unsettled(&self, now: Option<&CodeId>) -> bool {
        self.sent
            .iter()
            .any(|c| now.is_none_or(|now| c.version > now.version))
    }

    pub fn never_sent(&self) -> bool {
        self.shown.as_ref().is_some_and(|c| !self.sent.contains(c))
    }

    pub fn last_code(&self, now: Option<&CodeId>) -> Option<LastRecoveryCode> {
        if self.unsettled(now) {
            Some(LastRecoveryCode::Unconfirmed)
        } else {
            self.never_sent().then_some(LastRecoveryCode::NeverSent)
        }
    }

    /// `epoch` is that of the key this device has now.
    pub fn notice(&self, now: &CodeId, epoch: u32, waiting: bool) -> Option<RecoveryCodeNotice> {
        let version = u32::try_from(now.version).unwrap_or(u32::MAX);
        if self.sent.contains(now) {
            return if self.shown.as_ref() == Some(now) {
                Some(RecoveryCodeNotice::LastCodeActive { version })
            } else if self.unsettled(Some(now)) {
                None
            } else {
                Some(RecoveryCodeNotice::EarlierCodeActive { version })
            };
        }
        let changed = RecoveryCodeNotice::ChangedElsewhere {
            device: None,
            version,
            key_changed: epoch > self.known_epoch,
        };
        match &self.known {
            Known::Code(known) if now.version < known.version => {
                Some(RecoveryCodeNotice::WentBack { version })
            }
            Known::Code(known) if now != known => Some(changed),
            Known::First if now.version > 0 => Some(changed),
            _ if self.shown.is_some() && !waiting && !self.unsettled(Some(now)) => {
                Some(RecoveryCodeNotice::LastCodeNotActive { version })
            }
            _ => None,
        }
    }

    pub fn joined(&mut self, now: &CodeId, epoch: u32) {
        if self.known == Known::Joined {
            self.known_epoch = epoch;
            self.known = Known::Code(now.clone());
        }
    }

    /// The person knows that `now` counts. What that settles is done with.
    pub fn learned(&mut self, now: CodeId, epoch: u32) {
        self.known_epoch = epoch;
        self.sent.retain(|c| c.version > now.version);
        self.known = Known::Code(now);
        self.told = None;
    }

    /// The last code shown is dropped, so the one `before` it is the last one again, unless the
    /// person learned meanwhile what became of it.
    pub fn put_back(&mut self, before: Option<&CodeId>) {
        let known = match &self.known {
            Known::Code(known) => known.version,
            Known::First | Known::Joined => 0,
        };
        self.shown = before
            .filter(|c| self.sent.contains(c) || c.version > known)
            .cloned();
    }
}

fn entry(s: &Session) -> String {
    account_entry(RECORD_PREFIX, &s.server_url, &s.email)
}

pub fn record(store: &impl SecretStore, s: &Session) -> Result<Record, String> {
    store.get(&entry(s))?.map_or(Ok(Record::default()), |json| {
        serde_json::from_str(&json).map_err(|e| e.to_string())
    })
}

pub fn change<T>(
    store: &impl SecretStore,
    s: &Session,
    f: impl FnOnce(&mut Record) -> T,
) -> Result<T, String> {
    static CHANGE: Mutex<()> = Mutex::new(());
    let _one = CHANGE.lock().unwrap_or_else(|e| e.into_inner());
    let before = record(store, s)?;
    let mut after = before.clone();
    let out = f(&mut after);
    if after != before {
        let json = serde_json::to_string(&after).map_err(|e| e.to_string())?;
        store.set(&entry(s), &json)?;
    }
    Ok(out)
}

/// [`change`] once the outcome is known. A record that stays behind claims less, not more.
pub fn settle(store: &impl SecretStore, s: &Session, f: impl FnOnce(&mut Record)) {
    if let Err(e) = change(store, s, f) {
        tracing::warn!("recovery code: couldn't update the record: {e}");
    }
}

/// This device is new to the account: whatever code counts now is not news to it, and what is
/// stored for this address and email belongs to another account. The code is asked for later,
/// because a device that waits for approval can't ask yet.
pub fn note_joined(store: &impl SecretStore, s: &Session) {
    settle(store, s, |r| {
        *r = Record {
            known: Known::Joined,
            ..Record::default()
        }
    });
}

/// Part of forgetting an account on this device.
pub fn forget_recovery_code_notices(
    store: &impl SecretStore,
    server_url: &str,
    email: &str,
) -> Result<(), String> {
    let name = account_entry(RECORD_PREFIX, server_url, email);
    if store.get(&name)?.is_none() {
        return Ok(());
    }
    store.delete(&name, DELETE_REASON_OVERWRITE)
}
