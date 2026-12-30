// SPDX-License-Identifier: AGPL-3.0-only
//! Unsent entries after a key change (CRYPTO_SPEC §16.9). Entries are sealed when they are
//! captured, so after a change some can still be under an earlier key. They are sealed again
//! before anything is captured or pushed.
//!
//! Each step is one transaction, and the entries themselves say what is left to do, so a stop
//! anywhere is finished by the next cycle.

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};
use uuid::Uuid;
use yapstack_common::write_turnstile::WriteTurnstile;

use crate::crypto::{ChangesetCipher, WRAPPED_KEY_LEN};
use crate::{relay_history, state, SyncError};

/// Seal every unsent entry that isn't under the current key again. Call only once the
/// `client_seq` counter was compared with the relay's: a resealed entry takes a new number,
/// because its first push may have arrived with the answer lost.
///
/// # Errors
/// [`SyncError::UnsentUnreadable`] if no key opens an entry and the keys may be incomplete.
pub(crate) fn reseal_unsent(
    conn: &Connection,
    cipher: &ChangesetCipher,
    client_id: Uuid,
) -> Result<(), SyncError> {
    // Resealed entries come after this one.
    let last: Option<i64> = conn.query_row(
        "SELECT max(client_seq) FROM _yapstack_outbox WHERE acked=0",
        [],
        |r| r.get(0),
    )?;
    let Some(last) = last else {
        return Ok(());
    };
    let mut next = conn.prepare(
        "SELECT client_seq, substr(ciphertext, 1, ?3) FROM _yapstack_outbox \
         WHERE acked=0 AND client_seq > ?1 AND client_seq <= ?2 ORDER BY client_seq LIMIT 1",
    )?;
    let mut unreadable = Vec::new();
    let (mut at, mut resealed) = (i64::MIN, 0u64);
    while let Some((seq, wrapped)) = next
        .query_row(rusqlite::params![at, last, WRAPPED_KEY_LEN as i64], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
        })
        .optional()?
    {
        at = seq;
        if cipher.is_under_current_key(&wrapped) {
            continue;
        }
        if reseal_entry(conn, cipher, client_id, seq)? {
            resealed += 1;
        } else {
            unreadable.push(seq);
        }
    }
    if resealed > 0 {
        tracing::info!(
            target: "yapstack::sync",
            entries = resealed,
            "sealed unsent changes again under the account's new key"
        );
    }
    if unreadable.is_empty() {
        return Ok(());
    }
    if !cipher.has_every_key() {
        return Err(SyncError::UnsentUnreadable);
    }
    replace_with_library(conn, &unreadable)
}

/// Returns false if no key opens the entry.
fn reseal_entry(
    conn: &Connection,
    cipher: &ChangesetCipher,
    client_id: Uuid,
    seq: i64,
) -> Result<bool, SyncError> {
    let blob: Vec<u8> = conn.query_row(
        "SELECT ciphertext FROM _yapstack_outbox WHERE client_seq=?1",
        [seq],
        |r| r.get(0),
    )?;
    let rows = match cipher.decrypt(client_id, seq, &blob) {
        Ok(rows) => rows,
        Err(SyncError::Crypto(_)) => return Ok(false),
        Err(e) => return Err(e),
    };
    let _turn = WriteTurnstile::process().acquire();
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    let new_seq = state::next_client_seq(&tx)?;
    tx.execute(
        "INSERT INTO _yapstack_outbox \
         (client_seq, ciphertext, schema_version, engine_version, acked, required_sync_capability) \
         SELECT ?2, ?3, schema_version, engine_version, 0, required_sync_capability \
         FROM _yapstack_outbox WHERE client_seq=?1",
        rusqlite::params![seq, new_seq, cipher.encrypt(client_id, new_seq, &rows)?],
    )?;
    tx.execute("DELETE FROM _yapstack_outbox WHERE client_seq=?1", [seq])?;
    relay_history::note_renumbered(&tx, seq, new_seq)?;
    tx.commit()?;
    Ok(true)
}

/// Drop entries that no key opens. Their rows are still in the library, some of them maybe
/// another device's, so the whole library is compared with the relay.
fn replace_with_library(conn: &Connection, unreadable: &[i64]) -> Result<(), SyncError> {
    let _turn = WriteTurnstile::process().acquire();
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    for seq in unreadable {
        tx.execute("DELETE FROM _yapstack_outbox WHERE client_seq=?1", [seq])?;
    }
    relay_history::send_whole_library(&tx)?;
    tx.commit()?;
    tracing::warn!(
        target: "yapstack::sync",
        entries = unreadable.len(),
        "no key of this account opens some unsent changes: comparing the whole library with \
         the relay and sending what it is missing"
    );
    Ok(())
}
