// SPDX-License-Identifier: AGPL-3.0-only
//! Checks a relay's replies against what was asked, before anything is stored from them. A
//! wrong reply would otherwise mark a change as sent that never was, or skip one that was
//! never delivered.

use std::collections::HashSet;

use uuid::Uuid;
use yapstack_common::sync::{PullResponse, PushResponse};

use crate::SyncError;

fn ensure(holds: bool, problem: impl FnOnce() -> String) -> Result<(), SyncError> {
    if holds {
        Ok(())
    } else {
        Err(SyncError::BadReply(problem()))
    }
}

/// Exactly one ack for each change sent, each at its own number.
pub(crate) fn check_acks(me: Uuid, sent: &[i64], reply: &PushResponse) -> Result<(), SyncError> {
    let acked: HashSet<i64> = reply
        .acks
        .iter()
        .filter(|a| a.client_id == me)
        .map(|a| a.client_seq)
        .collect();
    let same_changes = reply.acks.len() == sent.len()
        && acked.len() == sent.len()
        && sent.iter().all(|seq| acked.contains(seq));
    ensure(same_changes, || {
        "it confirmed different changes from the ones this device sent".into()
    })?;
    let numbers: HashSet<i64> = reply.acks.iter().map(|a| a.changeset_seq).collect();
    let possible = numbers.len() == sent.len()
        && numbers
            .iter()
            .all(|n| (1..=reply.max_changeset_seq).contains(n));
    ensure(possible, || {
        "it confirmed changes under numbers that can't be right".into()
    })
}

/// The changes that follow `since`, with none left out, and a cursor at the last one.
pub(crate) fn check_page(since: i64, page: &PullResponse) -> Result<(), SyncError> {
    let in_order = page
        .changes
        .iter()
        .zip(since + 1..)
        .all(|(change, expected)| change.changeset_seq == expected);
    ensure(in_order, || {
        format!("the changes after number {since} are out of order or incomplete")
    })?;
    match page.changes.last() {
        Some(last) => ensure(page.next_seq == last.changeset_seq, || {
            format!(
                "its changes end at number {}, but it says {}",
                last.changeset_seq, page.next_seq
            )
        }),
        None => ensure(!page.has_more, || {
            format!("it has more changes after number {since} but sent none")
        }),
    }
}
