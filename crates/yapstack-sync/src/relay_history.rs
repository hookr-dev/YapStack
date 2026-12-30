// SPDX-License-Identifier: AGPL-3.0-only
//! Notices a relay that was restored from a backup, and puts back what it lost.
//!
//! A restored relay keeps a prefix of the history this device has pulled and hands out the
//! numbers after it again. The cursor alone can't show that: once the relay grows past it,
//! the tip looks normal. So this device remembers which change it found at its cursor (the
//! ANCHOR) and checks that it is still there before it applies anything after it. A lost
//! change is re-sent under a NEW `client_seq`, never its old one, so an old identity can't
//! turn up at its old place in a different history. It also remembers its own acknowledged
//! changes until the pull returns them, which catches a loss past the cursor.
//!
//! Recovery goes back to the newest CHECKPOINT the relay still has, pulls from there noting
//! every row it delivers, then re-sends the rows changed here since that checkpoint which it
//! didn't deliver, whoever wrote them: the device that did may be gone. Progress is on disk,
//! so an interrupted recovery carries on.

use rusqlite::{Connection, Transaction, TransactionBehavior};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::change::{ChangeRow, Changeset, LocalChanges};
use crate::state;
use crate::transport::SyncTransport;
use crate::SyncError;
use yapstack_common::sync::PulledChange;
use yapstack_common::write_turnstile::WriteTurnstile;

const K_ANCHOR: &str = "pull_anchor";
/// Present while a recovery is under way: rows with a higher local `db_version` may be
/// missing on the relay.
const K_RECOVERY_FLOOR: &str = "relay_recovery_floor";
/// The highest `client_seq` a recovery staged. Those entries can hold other devices' rows, which
/// only a recovery reads.
const K_RESENT_THROUGH: &str = "relay_resent_through";

/// How long an idle connection trusts its last check.
const CHECK_INTERVAL_MS: i64 = 5 * 60_000;

/// The sender's identity for one change: `(client_id, client_seq)`.
type Identity = (Uuid, i64);

pub(crate) fn ensure_tables(conn: &Connection) -> Result<(), SyncError> {
    // One checkpoint per hour, the hour's latest.
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS _yapstack_relay_checkpoints (\
            hour INTEGER PRIMARY KEY, changeset_seq INTEGER NOT NULL, \
            client_id TEXT NOT NULL, client_seq INTEGER NOT NULL, \
            db_version INTEGER NOT NULL);\
         CREATE TABLE IF NOT EXISTS _yapstack_unreturned_acks (\
            client_seq INTEGER PRIMARY KEY, changeset_seq INTEGER NOT NULL);\
         CREATE TABLE IF NOT EXISTS _yapstack_relay_seen (\
            row_hash BLOB PRIMARY KEY) WITHOUT ROWID;\
         CREATE TEMP TABLE IF NOT EXISTS _yapstack_relay_checked (at_ms INTEGER NOT NULL);",
    )?;
    Ok(())
}

fn immediate(conn: &Connection) -> Result<Transaction<'_>, SyncError> {
    Ok(Transaction::new_unchecked(
        conn,
        TransactionBehavior::Immediate,
    )?)
}

fn anchor(conn: &Connection) -> Result<Option<Identity>, SyncError> {
    Ok(state::get_meta(conn, K_ANCHOR)?.and_then(|v| {
        let (id, seq) = v.split_once(',')?;
        Some((id.parse().ok()?, seq.parse().ok()?))
    }))
}

/// Move the pull cursor to `seq` and remember the change found there.
fn set_cursor(conn: &Connection, seq: i64, at: Option<Identity>) -> Result<(), SyncError> {
    state::set_pull_watermark(conn, seq)?;
    match at {
        Some((id, client_seq)) => state::set_meta(conn, K_ANCHOR, &format!("{id},{client_seq}")),
        None => state::delete_meta(conn, K_ANCHOR),
    }
}

/// Finish a pulled page: the cursor, its anchor, and this device's own changes it returned.
pub(crate) fn page_consumed(
    conn: &Connection,
    me: Uuid,
    changes: &[PulledChange],
) -> Result<(), SyncError> {
    let Some(last) = changes.last() else {
        return Ok(());
    };
    ensure_tables(conn)?;
    let _turn = WriteTurnstile::process().acquire();
    let tx = immediate(conn)?;
    for c in changes.iter().filter(|c| c.client_id == me) {
        tx.execute(
            "DELETE FROM _yapstack_unreturned_acks WHERE client_seq=?1 AND changeset_seq=?2",
            [c.client_seq, c.changeset_seq],
        )?;
    }
    let at = (last.client_id, last.client_seq);
    set_cursor(&tx, last.changeset_seq, Some(at))?;
    tx.commit()?;
    Ok(())
}

/// Remember that the relay stored one of our changes at `changeset_seq`, until a pull returns
/// it from there. At or behind the cursor there is nothing to wait for; a NEW change stored
/// there means the numbers were handed out twice, so the history is checked again.
pub(crate) fn note_ack(
    conn: &Connection,
    client_seq: i64,
    changeset_seq: i64,
    deduplicated: bool,
) -> Result<(), SyncError> {
    ensure_tables(conn)?;
    if changeset_seq > state::pull_watermark(conn)? {
        conn.execute(
            "INSERT OR REPLACE INTO _yapstack_unreturned_acks (client_seq, changeset_seq) \
             VALUES (?1, ?2)",
            [client_seq, changeset_seq],
        )?;
    } else if !deduplicated {
        forget_check(conn)?;
    }
    Ok(())
}

/// True when the relay acknowledged a change of ours that the pull didn't return. Ask only once
/// the pull has drained to the tip: a push comes before it, so by then each must be back.
pub(crate) fn own_change_missing(conn: &Connection) -> Result<bool, SyncError> {
    ensure_tables(conn)?;
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM _yapstack_unreturned_acks)",
        [],
        |r| r.get(0),
    )?)
}

/// Check the history again before the next pull: the relay was out of reach, which is what a
/// restore looks like from here.
pub(crate) fn forget_check(conn: &Connection) -> Result<(), SyncError> {
    ensure_tables(conn)?;
    conn.execute("DELETE FROM temp._yapstack_relay_checked", [])?;
    Ok(())
}

#[derive(Debug, PartialEq)]
pub(crate) enum Check {
    /// Never checked on this connection, or the relay was out of reach since.
    Full,
    /// Checked a while ago.
    Idle,
    NotDue,
}

pub(crate) fn check_due(conn: &Connection, now_ms: i64) -> Result<Check, SyncError> {
    ensure_tables(conn)?;
    let at: Option<i64> = conn.query_row(
        "SELECT max(at_ms) FROM temp._yapstack_relay_checked",
        [],
        |r| r.get(0),
    )?;
    Ok(match at {
        None => Check::Full,
        Some(at) if now_ms.abs_diff(at) >= CHECK_INTERVAL_MS as u64 => Check::Idle,
        Some(_) => Check::NotDue,
    })
}

/// The change the relay holds at `seq`, if any.
async fn change_at<T: SyncTransport + ?Sized>(
    transport: &T,
    seq: i64,
) -> Result<Option<Identity>, SyncError> {
    let page = transport.pull(seq - 1, 1).await?;
    crate::relay_reply::check_page(seq - 1, &page)?;
    Ok(page
        .changes
        .first()
        .filter(|c| c.changeset_seq == seq)
        .map(|c| (c.client_id, c.client_seq)))
}

/// Whether the relay still holds the history this device has pulled. Without an anchor there
/// is no telling: a build that kept none may have synced across a restore, and its own
/// acknowledged changes say nothing about the ones it only pulled.
pub(crate) async fn relay_matches<T: SyncTransport + ?Sized>(
    conn: &Connection,
    transport: &T,
    now_ms: i64,
) -> Result<bool, SyncError> {
    ensure_tables(conn)?;
    let cursor = state::pull_watermark(conn)?;
    if cursor > 0 {
        let Some(expected) = anchor(conn)? else {
            return Ok(false);
        };
        if change_at(transport, cursor).await? != Some(expected) {
            return Ok(false);
        }
    }
    note_checked(conn, now_ms)?;
    Ok(true)
}

/// The check for a connection with nothing new to pull. The relay's newest change is the one
/// at the cursor, and it can be big; its identity shows in the per-device totals, so it is
/// downloaded only if those don't settle it.
pub(crate) async fn idle_relay_matches<T: SyncTransport + ?Sized>(
    conn: &Connection,
    transport: &T,
    now_ms: i64,
) -> Result<bool, SyncError> {
    if let Some((client_id, client_seq)) = anchor(conn)? {
        let relay = transport.completeness().await?;
        let newest_is_ours = relay.max_changeset_seq == state::pull_watermark(conn)?
            && relay
                .per_client
                .iter()
                .any(|t| t.client_id == client_id && t.max_client_seq == client_seq);
        if newest_is_ours {
            note_checked(conn, now_ms)?;
            return Ok(true);
        }
    }
    relay_matches(conn, transport, now_ms).await
}

fn note_checked(conn: &Connection, now_ms: i64) -> Result<(), SyncError> {
    forget_check(conn)?;
    conn.execute(
        "INSERT INTO temp._yapstack_relay_checked (at_ms) VALUES (?1)",
        [now_ms],
    )?;
    Ok(())
}

/// Record that the relay holds everything in this library as of the cursor. Call only after a
/// clean cycle; does nothing unless every change of ours has been sent and has come back.
pub(crate) fn save_checkpoint(conn: &Connection, now_ms: i64) -> Result<(), SyncError> {
    ensure_tables(conn)?;
    crate::held::ensure_table(conn)?;
    let cursor = state::pull_watermark(conn)?;
    let Some((client_id, client_seq)) = anchor(conn)? else {
        return Ok(());
    };
    let unsettled: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM _yapstack_relay_checkpoints WHERE changeset_seq >= ?1) \
             OR EXISTS(SELECT 1 FROM _yapstack_unreturned_acks) \
             OR EXISTS(SELECT 1 FROM _yapstack_held_rows) \
             OR EXISTS(SELECT 1 FROM _yapstack_outbox WHERE acked=0)",
        [cursor],
        |r| r.get(0),
    )?;
    if unsettled || recovering(conn)? {
        return Ok(());
    }
    let _turn = WriteTurnstile::process().acquire();
    let tx = immediate(conn)?;
    // A write the app made since the capture isn't on the relay yet.
    let db_version: i64 = tx.query_row(
        "SELECT coalesce(\
            (SELECT min(db_version) - 1 FROM crsql_changes \
              WHERE site_id = crsql_site_id() AND db_version > ?1), \
            crsql_db_version())",
        [state::push_watermark(&tx)?],
        |r| r.get(0),
    )?;
    tx.execute(
        "INSERT OR REPLACE INTO _yapstack_relay_checkpoints \
         (hour, changeset_seq, client_id, client_seq, db_version) VALUES (?1,?2,?3,?4,?5)",
        rusqlite::params![
            now_ms / 3_600_000,
            cursor,
            client_id.to_string(),
            client_seq,
            db_version
        ],
    )?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn recovering(conn: &Connection) -> Result<bool, SyncError> {
    Ok(state::get_meta(conn, K_RECOVERY_FLOOR)?.is_some())
}

/// Go back to the newest checkpoint the relay still has, or to the start when there is none.
/// The pull then runs from there with [`note_delivered`] on, and [`MissingRows`] finishes.
pub(crate) async fn begin_recovery<T: SyncTransport + ?Sized>(
    conn: &Connection,
    transport: &T,
) -> Result<(), SyncError> {
    ensure_tables(conn)?;
    let checkpoints: Vec<(i64, String, i64, i64)> = conn
        .prepare(
            "SELECT changeset_seq, client_id, client_seq, db_version \
             FROM _yapstack_relay_checkpoints ORDER BY changeset_seq",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<Result<_, _>>()?;
    // The relay keeps a prefix, so the checkpoints it still has come first.
    let (mut kept, mut lost) = (0, checkpoints.len());
    while kept < lost {
        let mid = (kept + lost) / 2;
        let (seq, id, client_seq, _) = &checkpoints[mid];
        let held = change_at(transport, *seq).await?;
        if held.is_some_and(|(h, s)| h.to_string() == *id && s == *client_seq) {
            kept = mid + 1;
        } else {
            lost = mid;
        }
    }
    let (from, at, floor) = match kept.checked_sub(1).map(|i| &checkpoints[i]) {
        Some((seq, id, client_seq, db_version)) => (
            *seq,
            id.parse().ok().map(|id| (id, *client_seq)),
            *db_version,
        ),
        None => (0, None, 0),
    };
    if anchor(conn)?.is_some() {
        tracing::warn!(
            target: "yapstack::sync",
            pulled_through = state::pull_watermark(conn)?,
            resuming_from = from,
            "the relay no longer has changes this device already synced (restored from a backup?): \
             pulling again from the last point they share, then sending back what it is missing"
        );
    } else {
        tracing::info!(
            target: "yapstack::sync",
            pulled_through = state::pull_watermark(conn)?,
            "an earlier version kept no record of the relay's history: pulling it all once, \
             then sending back anything the relay is missing"
        );
    }
    let _turn = WriteTurnstile::process().acquire();
    let tx = immediate(conn)?;
    tx.execute(
        "DELETE FROM _yapstack_relay_checkpoints WHERE changeset_seq > ?1",
        [from],
    )?;
    tx.execute("DELETE FROM _yapstack_unreturned_acks", [])?;
    tx.execute("DELETE FROM _yapstack_relay_seen", [])?;
    set_cursor(&tx, from, at)?;
    // The relay can be restored again before a recovery finishes.
    let floor = state::get_meta(&tx, K_RECOVERY_FLOOR)?
        .and_then(|v| v.parse::<i64>().ok())
        .map_or(floor, |earlier| earlier.min(floor));
    state::set_meta(&tx, K_RECOVERY_FLOOR, &floor.to_string())?;
    crate::audio::recheck_uploaded(&tx)?;
    tx.commit()?;
    forget_check(conn)
}

/// A row's identity on the relay: everything but its place in the sender's own log.
fn row_hash(r: &ChangeRow) -> Vec<u8> {
    let row = ChangeRow {
        db_version: 0,
        seq: 0,
        ..r.clone()
    };
    Sha256::digest(Changeset { rows: vec![row] }.encode()).to_vec()
}

/// Remember the rows the relay delivered during a recovery.
pub(crate) fn note_delivered(conn: &Connection, cs: &Changeset) -> Result<(), SyncError> {
    let _turn = WriteTurnstile::process().acquire();
    let tx = immediate(conn)?;
    for r in &cs.rows {
        tx.execute(
            "INSERT OR IGNORE INTO _yapstack_relay_seen (row_hash) VALUES (?1)",
            [row_hash(r)],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// Reads the rows this library has that the relay didn't deliver, from any author, in pieces.
/// Local writes not captured yet are left to the ordinary capture.
pub(crate) struct MissingRows {
    changes: LocalChanges,
    /// The last row read of those waiting for an app update, which aren't in the tables yet.
    stashed: Option<i64>,
}

impl MissingRows {
    pub(crate) fn new(conn: &Connection) -> Result<Self, SyncError> {
        let floor = state::get_meta(conn, K_RECOVERY_FLOOR)?
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(0);
        Ok(Self {
            changes: LocalChanges::settled(conn, floor, state::push_watermark(conn)?)?,
            stashed: Some(0),
        })
    }

    /// Whether every piece from the tables was read.
    pub(crate) fn finished(&self) -> bool {
        self.changes.finished()
    }

    /// The next piece, read from about `max_bytes` of changes. It can be empty; `None` is the end.
    pub(crate) fn next(
        &mut self,
        conn: &Connection,
        max_bytes: usize,
    ) -> Result<Option<Vec<ChangeRow>>, SyncError> {
        let rows = if !self.changes.finished() {
            self.changes.next(conn, max_bytes)?
        } else if let Some(after) = self.stashed {
            let (rows, last) = crate::quarantine::stashed_rows(conn, after, max_bytes)?;
            self.stashed = last;
            rows
        } else {
            return Ok(None);
        };
        let mut delivered = conn.prepare("SELECT 1 FROM _yapstack_relay_seen WHERE row_hash=?1")?;
        let mut missing = Vec::new();
        for r in rows {
            if !delivered.exists([row_hash(&r)])? {
                missing.push(r);
            }
        }
        Ok(Some(missing))
    }
}

/// Remember that a recovery staged the entry `client_seq`.
pub(crate) fn note_resent(conn: &Connection, client_seq: i64) -> Result<(), SyncError> {
    state::set_meta(conn, K_RESENT_THROUGH, &client_seq.to_string())
}

/// Call before unsent entries are dropped for the capture to read again. If a recovery staged
/// any of them, the capture won't find all their rows, so the recovery starts over.
pub(crate) fn before_dropping_unsent(conn: &Connection) -> Result<(), SyncError> {
    let through = state::get_meta(conn, K_RESENT_THROUGH)?.and_then(|v| v.parse::<i64>().ok());
    let staged: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM _yapstack_outbox WHERE acked=0 AND client_seq <= ?1)",
        [through],
        |r| r.get(0),
    )?;
    if staged {
        send_whole_library(conn)?;
    }
    Ok(())
}

/// Keep track of a staged entry that got another number.
pub(crate) fn note_renumbered(conn: &Connection, from: i64, to: i64) -> Result<(), SyncError> {
    let through = state::get_meta(conn, K_RESENT_THROUGH)?.and_then(|v| v.parse::<i64>().ok());
    if through.is_some_and(|through| from <= through) {
        note_resent(conn, to)?;
    }
    Ok(())
}

pub(crate) fn finish_recovery(conn: &Connection) -> Result<(), SyncError> {
    let _turn = WriteTurnstile::process().acquire();
    let tx = immediate(conn)?;
    tx.execute("DELETE FROM _yapstack_relay_seen", [])?;
    state::delete_meta(&tx, K_RECOVERY_FLOOR)?;
    tx.commit()?;
    Ok(())
}

/// Forget everything known about a relay's history, for a library that starts over with one.
pub fn reset(conn: &Connection) -> Result<(), SyncError> {
    state::ensure_meta_table(conn)?;
    ensure_tables(conn)?;
    for table in [
        "_yapstack_relay_checkpoints",
        "_yapstack_unreturned_acks",
        "_yapstack_relay_seen",
    ] {
        conn.execute(&format!("DELETE FROM {table}"), [])?;
    }
    state::delete_meta(conn, K_ANCHOR)?;
    state::delete_meta(conn, K_RECOVERY_FLOOR)?;
    state::delete_meta(conn, K_RESENT_THROUGH)?;
    forget_check(conn)
}

/// Start over with a relay that has none of this library: everything in it is sent, whoever
/// wrote it. This is a recovery from the start, so what the relay does have isn't sent.
pub fn send_whole_library(conn: &Connection) -> Result<(), SyncError> {
    reset(conn)?;
    state::set_meta(conn, K_RECOVERY_FLOOR, "0")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::MockRelay;
    use crate::CrsqlDb;

    #[tokio::test]
    async fn an_idle_connection_checks_again_after_a_while() {
        let db = CrsqlDb::open_in_memory().unwrap();
        let conn = db.conn();
        crate::outbox::ensure_outbox_table(conn).unwrap();
        assert_eq!(check_due(conn, 0).unwrap(), Check::Full);
        assert!(relay_matches(conn, &MockRelay::new(), 1_000).await.unwrap());
        let due_after = |ms| check_due(conn, 1_000 + ms).unwrap();
        assert_eq!(due_after(CHECK_INTERVAL_MS - 1), Check::NotDue);
        assert_eq!(due_after(CHECK_INTERVAL_MS), Check::Idle);
        // The clock was set back.
        assert_eq!(due_after(-CHECK_INTERVAL_MS), Check::Idle);
    }
}
