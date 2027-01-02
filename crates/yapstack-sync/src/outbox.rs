// SPDX-License-Identifier: AGPL-3.0-only
//! The encrypted outbox and the push/pull drain.
//!
//! Local writes are captured as `crsql_changes` batches, encrypted under a
//! vault-derived data key (CRYPTO_SPEC §4/§5, see `crypto`), and staged in the
//! non-synced `_yapstack_outbox` before upload. The drain pushes unacked entries via
//! `/sync/push` (idempotent on `(client_id, client_seq)`), then pulls new changesets
//! via `/sync/pull`, decrypts, and feeds them through `crsql_changes` (merge), with
//! unknown-column changes quarantined (R7). The runtime NEVER sends plaintext.

use base64::Engine;
use rusqlite::{Connection, OptionalExtension};

use crate::change::{ChangeRow, Changeset, LocalChanges};
use crate::crypto::ChangesetCipher;
use crate::held;
use crate::quarantine::{merge_changeset, replay_pending};
use crate::relay_history;
use crate::relay_reply;
use crate::state;
use crate::transport::SyncTransport;
use crate::SyncError;
use yapstack_common::sync::{
    PushAck, PushChange, PushRequest, SyncCapabilityLevels, MAX_PUSH_BYTES, MAX_PUSH_CHANGES,
};
use yapstack_common::write_turnstile::WriteTurnstile;

const PULL_LIMIT: i64 = 500;
const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// Catch-up pacing: merged changesets between two [`PULL_PACE_SLEEP`] pauses.
///
/// SQLite has no write-lock FAIRNESS. Back-to-back `BEGIN IMMEDIATE` merges let the drain
/// re-take the file lock ahead of an app connection that is already parked in its busy
/// handler, so during a multi-page catch-up the UI's writer can lose every retry and stall
/// for its whole `busy_timeout` budget. `yield_now` does NOT fix this: it only reschedules
/// this task on the drain's own runtime and never leaves the lock free in wall-clock time.
/// A real sleep does. ~20 ms per 32 changesets is well under 5% added latency on a backlog
/// whose per-changeset merge is itself milliseconds.
const PULL_PACE_EVERY: usize = 32;
const PULL_PACE_SLEEP: std::time::Duration = std::time::Duration::from_millis(20);

/// Max rows captured into a single outbox entry (chunk) before flushing, independent of
/// byte size. Bounds the worst-case entry count and keeps each entry cheap to decrypt.
const CHUNK_ROWS: usize = 5_000;

/// Soft byte budget (pre-encryption plaintext) for one captured chunk. A chunk flushes
/// when EITHER `CHUNK_ROWS` rows OR this many serialized bytes accumulate, so a handful
/// of large blob/text values can't inflate one entry past the push limits. ~0.5 MiB
/// plaintext → ~0.5 MiB ciphertext → ~0.68 MiB base64, comfortably below the per-request
/// budget, so several entries still fit in one `POST /sync/push`.
const CHUNK_PLAINTEXT_BUDGET: usize = 512 * 1024;

/// How many bytes of changes one capture reads into memory at a time (encoded; as rows they
/// take two to three times that). A library's first capture is hundreds of MiB. Small in unit
/// tests, so that they cross it.
const CAPTURE_READ_BYTES: usize = if cfg!(test) { 1 << 20 } else { 16 << 20 };

/// How much base64 ciphertext one push batches together. Only an entry sent on its own may be
/// bigger, up to the relay's cap ([`MAX_PUSH_BYTES`] raw; [`crate::held`] keeps back what
/// exceeds it).
const PUSH_WIRE_BUDGET: usize = 1_500_000;

/// Generous per-drain-cycle cap on entries uploaded, so an enormous initial sync still
/// eventually yields the connection to pulls instead of monopolizing the cycle. Pushes
/// keep looping across cycles until the outbox is drained.
const PUSH_MAX_ENTRIES_PER_CYCLE: usize = 100_000;

/// Serialized size one row contributes to a [`Changeset::encode`] payload. Mirrors the
/// `change.rs` codec exactly so the capture byte budget is measured, not guessed.
pub(crate) fn row_encoded_size(r: &ChangeRow) -> usize {
    use rusqlite::types::Value;
    let val = match &r.val {
        Value::Null => 1,
        Value::Integer(_) | Value::Real(_) => 1 + 8,
        Value::Text(s) => 1 + 4 + s.len(),
        Value::Blob(b) => 1 + 4 + b.len(),
    };
    let site = 1 + r.site_id.as_ref().map_or(0, |s| 4 + s.len());
    (4 + r.table.len()) + (4 + r.pk.len()) + (4 + r.cid.len()) + val + 8 + 8 + site + 8 + 8
}

/// Length of the STANDARD (padded) base64 encoding of `raw` bytes — what the relay
/// receives on the wire and what axum's body limit measures.
fn b64_len(raw: usize) -> usize {
    raw.div_ceil(3) * 4
}

/// One drain cycle's outcome (diagnostics / tests).
///
/// A cycle attempts BOTH directions independently (F1): a push failure never prevents the
/// pull, and a pull failure never masks the push's progress. Each direction's error rides
/// on `push_error` / `pull_error` rather than aborting the cycle, so the caller can surface
/// each failure yet still credit whatever the other direction accomplished. `drain_once`
/// returns `Err` ONLY for a cycle-fatal LOCAL condition (a replay/DB error) — a transport
/// error on either direction is non-fatal and reported here instead.
///
/// Not `Clone`/`Copy`: `SyncError` is not `Clone`, and a report is consumed by-value in the
/// single drain loop that produces it.
#[derive(Debug, Default)]
pub struct DrainReport {
    /// Entries the relay took this cycle. Counted per batch, so also when a later one failed.
    pub pushed: usize,
    pub applied: usize,
    pub quarantined: usize,
    pub replayed: usize,
    /// Stashed rows still waiting, after this cycle's replay, for an app update that adds
    /// their table or column (ADR 0006 §4). Not an error: the pull has moved past them.
    pub replay_waiting: usize,
    /// Stashed rows whose table and column exist but which failed to apply this cycle, plus
    /// the later rows for the same `(table, pk)` held behind them. Kept and retried.
    pub replay_failed: usize,
    /// Changesets this cycle that failed to decrypt/decode and were durably QUARANTINED
    /// (§11.3 crypto-quarantine). Item 1: quarantine-and-advance — an undecryptable
    /// changeset is stored in `_yapstack_crypto_quarantine` (never dropped), the pull
    /// ADVANCES past it (it counts as PROCESSED for the watermark, R12), and this count
    /// surfaces a persistent, non-dismissable warning. The authoritative panel figure is
    /// the DURABLE total ([`crypto_quarantine_pending`]), not this per-cycle delta.
    pub crypto_quarantined: usize,
    /// The push direction's non-fatal error this cycle (a transport 401 / oversized-guard /
    /// network error, or a local capture/outbox error), if any. `None` on a clean push.
    pub push_error: Option<SyncError>,
    /// The pull direction's non-fatal error this cycle, if any. `None` on a clean pull.
    pub pull_error: Option<SyncError>,
    /// This device's pull watermark (highest fully-merged commit-ordered `changeset_seq`) as
    /// of the END of this cycle. Compared against [`Self::server_max`] to decide the honest
    /// "up to date" vs. "catching up" state (R12) — an empty outbox alone is NOT up to date.
    pub pull_watermark: i64,
    /// The last-known tenant tip (`max_changeset_seq`) THIS cycle disclosed: from a push
    /// response's `max_changeset_seq`, and — after a clean full pull — the tip we drained to
    /// (which equals the final `pull_watermark`). `None` when no server response this cycle
    /// revealed it (nothing to push AND the pull failed), so the caller keeps its previous
    /// last-known tip rather than regressing it. `changeset_seq` is dense/monotonic, so this
    /// is folded as a running max and never rewinds.
    pub server_max: Option<i64>,
    /// The workspace's sync capability levels as of the last pull page this cycle (ADR 0006
    /// §5.7). `None` when no pull page came back. UX only: it never authorizes a push.
    pub relay_capability: Option<SyncCapabilityLevels>,
}

impl DrainReport {
    /// True when EITHER direction failed with a 401. The desktop drain refreshes the access
    /// token once and retries the WHOLE cycle (both directions) on this (T023, now covering
    /// pull as well as push).
    pub fn has_unauthorized(&self) -> bool {
        matches!(self.push_error, Some(SyncError::Unauthorized))
            || matches!(self.pull_error, Some(SyncError::Unauthorized))
    }

    /// True when the relay refused either direction (403): this device was removed, or
    /// something else is wrong.
    #[must_use]
    pub fn is_forbidden(&self) -> bool {
        [&self.push_error, &self.pull_error]
            .into_iter()
            .flatten()
            .any(SyncError::is_forbidden)
    }

    /// The number the relay gave for the account's key, if it isn't the one of this cycle's key.
    #[must_use]
    pub fn met_another_key(&self) -> Option<u32> {
        [&self.pull_error, &self.push_error]
            .into_iter()
            .flatten()
            .find_map(|e| match e {
                SyncError::OtherKey { relay } => Some(*relay),
                _ => None,
            })
    }

    /// Whether a relay recovery waits for the key to be compared.
    #[must_use]
    pub fn recovery_waits_for_key(&self) -> bool {
        matches!(self.pull_error, Some(SyncError::KeyNotCompared))
    }

    /// The first non-fatal transport error observed this cycle (push preferred over pull),
    /// for the caller to surface. `None` when both directions were clean.
    pub fn first_transport_error(&self) -> Option<&SyncError> {
        self.push_error.as_ref().or(self.pull_error.as_ref())
    }
}

/// Fold a freshly-observed tenant tip into a report's running `server_max` max. A `None`
/// observation leaves the field untouched; `changeset_seq` is dense/monotonic so this only
/// ever advances (never rewinds a previously-known-higher tip).
fn fold_server_max(report: &mut DrainReport, observed: Option<i64>) {
    if let Some(v) = observed {
        report.server_max = Some(report.server_max.map_or(v, |m| m.max(v)));
    }
}

/// A cheap point-in-time view of the outbox backlog, read straight from
/// `_yapstack_outbox` with a single `COUNT(*)` + `SUM(length(ciphertext))` over the
/// UNACKED rows. At this scale (a full initial sync is ~hundreds of in-budget entries)
/// this is a trivial scan, so it is cheap enough to call every drain cycle — no separate
/// stateful counter to keep in step with the table. Drives the desktop's push-progress
/// indicator (unacked count + unacked bytes).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct OutboxPending {
    /// Number of unacked (captured-but-not-yet-acked) entries still to push.
    pub entries: u64,
    /// Total ciphertext bytes across those unacked entries. The base64 upload is
    /// ~4/3 of this; it is the honest on-device backlog size for a progress read.
    pub bytes: u64,
}

/// Read the current unacked backlog — count of entries AND total ciphertext bytes —
/// directly from the outbox. Returns zeroes when there is nothing pending. Ensures the
/// table exists first so a call before the first capture is a clean `{0,0}` rather than
/// an error.
pub fn pending(conn: &Connection) -> Result<OutboxPending, SyncError> {
    ensure_outbox_table(conn)?;
    let (entries, bytes): (i64, i64) = conn.query_row(
        "SELECT count(*), coalesce(sum(length(ciphertext)), 0) \
         FROM _yapstack_outbox WHERE acked=0",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(OutboxPending {
        entries: entries.max(0) as u64,
        bytes: bytes.max(0) as u64,
    })
}

pub fn ensure_outbox_table(conn: &Connection) -> Result<(), SyncError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS _yapstack_outbox (\
            client_seq INTEGER PRIMARY KEY, \
            ciphertext BLOB NOT NULL, \
            schema_version INTEGER NOT NULL, \
            engine_version INTEGER NOT NULL, \
            acked INTEGER NOT NULL DEFAULT 0, \
            changeset_seq INTEGER, \
            created_at TEXT NOT NULL DEFAULT (datetime('now')));",
    )?;
    // ADR 0006 §5.4: the highest sync capability level among the entry's rows, added
    // idempotently. An entry from a build that predates the column reads 0.
    let has_level: bool = conn.query_row(
        "SELECT count(*) > 0 FROM pragma_table_info('_yapstack_outbox') \
         WHERE name = 'required_sync_capability'",
        [],
        |r| r.get(0),
    )?;
    if !has_level {
        conn.execute_batch(
            "ALTER TABLE _yapstack_outbox \
             ADD COLUMN required_sync_capability INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    Ok(())
}

/// Create the durable crypto-quarantine table (Item 1). A pulled changeset this device
/// CANNOT decrypt or decode (corruption, tampering, or — the recoverable case — a key-epoch
/// mismatch where the right key has not yet arrived) is stashed here VERBATIM, keyed by its
/// place on the relay and its author's own number, so the pull can ADVANCE past it instead of wedging the
/// whole backlog behind one unreadable changeset. Prefixed `_yapstack_` and never CRRified,
/// so it never syncs. Rows are NEVER dropped automatically — only a successful
/// [`retry_crypto_quarantine`] (the key became right) removes one; a genuinely
/// corrupt/tampered changeset stays here as a permanent, visible tamper/corruption signal.
///
/// The stored `ciphertext` is the base64 envelope EXACTLY as received (it may itself be
/// un-decodable), plus the wire row's `author_client_id`/`client_seq` and the SERVER-SUPPLIED
/// `schema_version`/`engine_version` hints, kept as forensic capture. Those two version
/// columns are explicitly NOT the AAD inputs: the changeset AAD's schema/engine versions come
/// from the local [`ChangesetCipher`]'s own fields, never from the server's plaintext metadata
/// (CRYPTO_SPEC §5.4 — decrypt first; the version that authenticated is the truth). Also stores
/// the short non-sensitive `detail` naming the stage that failed. No key, nonce, or plaintext
/// material is stored.
pub(crate) fn ensure_crypto_quarantine_table(conn: &Connection) -> Result<(), SyncError> {
    create_crypto_quarantine_table(conn)?;
    // Older builds allowed one row for each number, or for each number and author's place. A relay
    // and a device restored from backups can fill both again with another change.
    let one_for_each: bool = conn.query_row(
        "SELECT count(*) > 0 FROM pragma_index_list('_yapstack_crypto_quarantine') \
         WHERE origin = 'u'",
        [],
        |r| r.get(0),
    )?;
    let has_id: bool = conn.query_row(
        "SELECT count(*) > 0 FROM pragma_table_info('_yapstack_crypto_quarantine') \
         WHERE name = 'id'",
        [],
        |r| r.get(0),
    )?;
    if one_for_each || !has_id {
        let id = if has_id { "id" } else { "NULL" };
        let tx =
            rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
        tx.execute_batch(
            "ALTER TABLE _yapstack_crypto_quarantine RENAME TO _yapstack_crypto_quarantine_old;",
        )?;
        create_crypto_quarantine_table(&tx)?;
        tx.execute_batch(&format!(
            "INSERT INTO _yapstack_crypto_quarantine \
                 (id, changeset_seq, author_client_id, client_seq, ciphertext, schema_version, \
                  engine_version, detail, created_at) \
             SELECT {id}, changeset_seq, author_client_id, client_seq, ciphertext, \
                  schema_version, engine_version, detail, created_at \
             FROM _yapstack_crypto_quarantine_old; \
             DROP TABLE _yapstack_crypto_quarantine_old;"
        ))?;
        tx.commit()?;
    }
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS _yapstack_crypto_quarantine_place \
         ON _yapstack_crypto_quarantine (changeset_seq, author_client_id, client_seq);",
    )?;
    Ok(())
}

fn create_crypto_quarantine_table(conn: &Connection) -> Result<(), SyncError> {
    // §5.4 C4: `schema_version`/`engine_version` are the server's plaintext hints, retained for
    // the not-yet-implemented hint-vs-AAD mismatch check — never read as AAD inputs.
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS _yapstack_crypto_quarantine (\
            id INTEGER PRIMARY KEY, \
            changeset_seq INTEGER NOT NULL, \
            author_client_id TEXT NOT NULL, \
            client_seq INTEGER NOT NULL, \
            ciphertext TEXT NOT NULL, \
            schema_version INTEGER NOT NULL, \
            engine_version INTEGER NOT NULL, \
            detail TEXT NOT NULL, \
            created_at TEXT NOT NULL DEFAULT (datetime('now')));",
    )?;
    Ok(())
}

/// Number of changesets currently held in the durable crypto-quarantine — the authoritative
/// figure for the persistent "N unreadable changesets" warning the sync panel shows. Cheap
/// `COUNT(*)`; ensures the table first so a call before any quarantine is a clean `0`.
pub fn crypto_quarantine_pending(conn: &Connection) -> Result<u64, SyncError> {
    ensure_crypto_quarantine_table(conn)?;
    let n: i64 = conn.query_row(
        "SELECT count(*) FROM _yapstack_crypto_quarantine",
        [],
        |r| r.get(0),
    )?;
    Ok(n.max(0) as u64)
}

/// Forget the unreadable changesets of a workspace this library no longer syncs with. No key
/// for the new one opens them, and they are still on their own relay.
pub fn clear_crypto_quarantine(conn: &Connection) -> Result<(), SyncError> {
    ensure_crypto_quarantine_table(conn)?;
    conn.execute("DELETE FROM _yapstack_crypto_quarantine", [])?;
    Ok(())
}

/// Durably stash one undecryptable pulled changeset (Item 1). Pulling the same
/// changeset again adds nothing. Other bytes in the same place are kept beside the first: after a
/// restore they can be another change. Stores ONLY the
/// verbatim envelope + AAD inputs + a non-sensitive stage label (see
/// [`ensure_crypto_quarantine_table`]).
fn quarantine_undecryptable(
    conn: &Connection,
    pc: &yapstack_common::sync::PulledChange,
    detail: &str,
) -> Result<(), SyncError> {
    ensure_crypto_quarantine_table(conn)?;
    conn.execute(
        "INSERT INTO _yapstack_crypto_quarantine \
         (changeset_seq, author_client_id, client_seq, ciphertext, schema_version, engine_version, detail) \
         SELECT ?1,?2,?3,?4,?5,?6,?7 WHERE NOT EXISTS (\
             SELECT 1 FROM _yapstack_crypto_quarantine WHERE changeset_seq=?1 \
             AND author_client_id=?2 AND client_seq=?3 AND ciphertext=?4)",
        rusqlite::params![
            pc.changeset_seq,
            pc.client_id.to_string(),
            pc.client_seq,
            pc.ciphertext,
            pc.schema_version,
            pc.engine_version,
            detail,
        ],
    )?;
    Ok(())
}

/// Outcome of one [`retry_crypto_quarantine`] pass (Item 1 manual retry seam).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct QuarantineRetryReport {
    /// Changesets that decrypted this pass, were merged, and had their quarantine row removed.
    pub recovered: usize,
    /// Rows that STILL could not be decrypted/decoded — kept in the quarantine, untouched.
    pub still_failing: usize,
}

/// Manually re-attempt decryption of every crypto-quarantined changeset (Item 1). Each row is
/// re-decoded under the CURRENT `cipher`; on success the changeset is merged (its ORIGINAL clock
/// is intact, so cr-sqlite LWW converges exactly as if it had merged in commit order — the same
/// late-apply principle as R7 replay) and its row removed; on continued failure the row is kept
/// as a durable tamper/corruption signal. Never advances or rewinds the watermark — it already
/// moved past these seqs at quarantine time. Paced like a pull, so not for the main thread.
///
/// # Errors
/// The first change that opened and couldn't be merged, once the others were tried, or a locked
/// database.
pub fn retry_crypto_quarantine(
    conn: &Connection,
    cipher: &ChangesetCipher,
) -> Result<QuarantineRetryReport, SyncError> {
    ensure_crypto_quarantine_table(conn)?;
    let mut report = QuarantineRetryReport::default();
    let (mut after, mut refused) = (0, None);
    while let Some((id, tried)) = try_next_unreadable(conn, cipher, after)? {
        after = id;
        match tried {
            Tried::Merged => {
                report.recovered += 1;
                if report.recovered.is_multiple_of(PULL_PACE_EVERY) {
                    std::thread::sleep(PULL_PACE_SLEEP);
                }
            }
            Tried::Unreadable => report.still_failing += 1,
            Tried::Refused(e) => refused = refused.or(Some(e)),
        }
    }
    refused.map_or(Ok(report), Err)
}

/// What came of trying one quarantined changeset again. All but `Merged` stay set aside.
enum Tried {
    Merged,
    Unreadable,
    /// It opened, and the library didn't take it.
    Refused(SyncError),
}

/// Try the first quarantined changeset after row `after`. Rows are read one at a time, because
/// there can be a whole library of them.
fn try_next_unreadable(
    conn: &Connection,
    cipher: &ChangesetCipher,
    after: i64,
) -> Result<Option<(i64, Tried)>, SyncError> {
    let next = conn
        .prepare_cached(
            "SELECT id, changeset_seq, author_client_id, client_seq, ciphertext, schema_version, \
             engine_version FROM _yapstack_crypto_quarantine WHERE id > ?1 ORDER BY id LIMIT 1",
        )?
        .query_row([after], |r| {
            let author: String = r.get(2)?;
            let change = uuid::Uuid::parse_str(&author).ok().map(|client_id| {
                Ok::<_, rusqlite::Error>(yapstack_common::sync::PulledChange {
                    changeset_seq: r.get(1)?,
                    client_id,
                    client_seq: r.get(3)?,
                    ciphertext: r.get(4)?,
                    schema_version: r.get(5)?,
                    engine_version: r.get(6)?,
                })
            });
            Ok((r.get::<_, i64>(0)?, change.transpose()?))
        })
        .optional()?;
    let Some((id, change)) = next else {
        return Ok(None);
    };
    // A malformed stored author UUID is itself a permanent decode failure.
    let Some(Ok(changes)) = change.map(|c| decode_pulled_changeset(cipher, &c)) else {
        return Ok(Some((id, Tried::Unreadable)));
    };
    match merge_changeset(conn, &changes) {
        Ok(_) => {
            conn.execute("DELETE FROM _yapstack_crypto_quarantine WHERE id=?1", [id])?;
            Ok(Some((id, Tried::Merged)))
        }
        // The next one would wait just as long.
        Err(e) if crate::audio::is_busy_error(&e) => Err(e),
        Err(e) => Ok(Some((id, Tried::Refused(e)))),
    }
}

/// How far [`retry_quarantine_with_new_keys`] got, kept across restarts.
const K_QUARANTINE_TRIED: &str = "crypto_quarantine_tried";

struct TriedSoFar {
    /// Every row up to this one was tried.
    through: i64,
    /// The first of them that opened and couldn't be merged, or 0.
    refused: i64,
    /// With these keys ([`ChangesetCipher::key_names`]).
    keys: String,
}

impl TriedSoFar {
    /// Starts over if the keys are others, or if rows were taken out since: a new row can then
    /// have a number that was tried.
    fn load(conn: &Connection, keys: String, newest: i64) -> Result<Self, SyncError> {
        let saved = state::get_meta(conn, K_QUARANTINE_TRIED)?;
        let same = saved.as_deref().and_then(|s| {
            let mut parts = s.splitn(3, ' ');
            let (through, refused) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
            (parts.next()? == keys && through <= newest).then_some((through, refused))
        });
        let (through, refused) = same.unwrap_or_default();
        Ok(Self {
            through,
            refused,
            keys,
        })
    }

    fn save(&self, conn: &Connection) -> Result<(), SyncError> {
        let Self {
            through,
            refused,
            keys,
        } = self;
        let now = format!("{through} {refused} {keys}");
        if state::get_meta(conn, K_QUARANTINE_TRIED)?.as_ref() == Some(&now) {
            return Ok(());
        }
        state::set_meta(conn, K_QUARANTINE_TRIED, &now)
    }
}

fn newest_unreadable(conn: &Connection) -> Result<i64, SyncError> {
    let sql = "SELECT coalesce(max(id), 0) FROM _yapstack_crypto_quarantine";
    Ok(conn.query_row(sql, [], |r| r.get(0))?)
}

/// Try the unreadable changes again if the keys are others than at the last try (CRYPTO_SPEC
/// §16.9): a change can arrive before the device follows the key change it was sealed after.
/// Every cycle does this, because where a key is added no library is open.
///
/// Returns the first change that opened and couldn't be merged. It alone is tried in every
/// cycle; once it merges, those after it are tried again too.
async fn retry_quarantine_with_new_keys(
    conn: &Connection,
    cipher: &ChangesetCipher,
    report: &mut DrainReport,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<Option<SyncError>, SyncError> {
    let Some(keys) = cipher.key_names() else {
        return Ok(None);
    };
    ensure_crypto_quarantine_table(conn)?;
    let newest = newest_unreadable(conn)?;
    if newest == 0 {
        if state::get_meta(conn, K_QUARANTINE_TRIED)?.is_some() {
            state::delete_meta(conn, K_QUARANTINE_TRIED)?;
        }
        return Ok(None);
    }
    let mut so_far = TriedSoFar::load(conn, keys, newest)?;
    let mut error = None;
    if so_far.refused > 0 {
        match try_next_unreadable(conn, cipher, so_far.refused - 1)? {
            Some((id, Tried::Refused(e))) if id == so_far.refused => error = Some(e),
            tried => {
                report.applied += usize::from(matches!(tried, Some((_, Tried::Merged))));
                so_far.through = so_far.refused;
                so_far.refused = 0;
            }
        }
    }
    let mut merged_since_pause = 0;
    while let Some((id, tried)) = try_next_unreadable(conn, cipher, so_far.through)? {
        so_far.through = id;
        match tried {
            Tried::Merged => {
                report.applied += 1;
                on_progress(Progress::Applied(report.applied as u64));
                merged_since_pause += 1;
            }
            Tried::Unreadable => {}
            Tried::Refused(e) => {
                tracing::warn!(
                    target: "yapstack::sync",
                    error = %e,
                    "an unreadable change opens with the new keys, but couldn't be merged"
                );
                if so_far.refused == 0 {
                    so_far.refused = id;
                }
                error = error.or(Some(e));
            }
        }
        tokio::task::yield_now().await;
        // As in `pull_direction`.
        if merged_since_pause >= PULL_PACE_EVERY {
            merged_since_pause = 0;
            so_far.save(conn)?;
            tokio::time::sleep(PULL_PACE_SLEEP).await;
        }
    }
    // The next one set aside gets the number after the newest that is left.
    so_far.through = newest_unreadable(conn)?;
    so_far.save(conn)?;
    Ok(error)
}

/// Split `rows` into bounded chunks (each ≤ [`CHUNK_ROWS`] rows AND ≤
/// [`CHUNK_PLAINTEXT_BUDGET`] serialized bytes), preserving `crsql_changes` order. This is
/// the ONE capture-time chunking policy used by [`enqueue_local`] (fresh local writes);
/// each chunk becomes its own outbox entry AND its own write transaction (see
/// [`enqueue_local`]), so this returns the plan rather than inserting inline.
///
/// A chunk also ends wherever the rows' sync capability level changes (ADR 0006 §5.4), so an
/// entry carries one level and the level-0 rows ahead of a gated table's rows ship while the
/// gated ones are held.
///
/// A chunk boundary may fall INSIDE one `db_version` group (a single local transaction can
/// author more rows than one chunk holds), which is why the watermark a chunk may commit is
/// computed separately by [`chunk_commit_watermark`] — never assumed to be the chunk's max
/// `db_version`.
fn plan_capture_chunks(rows: Vec<ChangeRow>) -> Vec<Vec<ChangeRow>> {
    let mut chunks: Vec<Vec<ChangeRow>> = Vec::new();
    let mut buf: Vec<ChangeRow> = Vec::new();
    let mut acc = 4usize; // Changeset::encode row-count header
    let mut buf_level = 0;
    for row in rows {
        let sz = row_encoded_size(&row);
        let level = crate::schema::table_sync_capability(&row.table);
        if !buf.is_empty()
            && (level != buf_level || buf.len() >= CHUNK_ROWS || acc + sz > CHUNK_PLAINTEXT_BUDGET)
        {
            chunks.push(std::mem::take(&mut buf));
            acc = 4;
        }
        acc += sz;
        buf_level = level;
        buf.push(row);
    }
    if !buf.is_empty() {
        chunks.push(buf);
    }
    chunks
}

/// The highest `db_version` this chunk may durably commit as the push watermark, or `None`
/// when it may commit none.
///
/// The watermark means "every local row at or below this `db_version` is captured"
/// ([`read_local_changes_since`] selects `db_version > watermark`), so it may only advance
/// past a `db_version` group that is ENTIRELY inside the chunks committed so far. Rows
/// arrive ordered by `(db_version, seq)`, so:
///
/// * if the NEXT chunk starts a strictly higher `db_version` (or there is no next chunk),
///   this chunk closes its last group → its max `db_version` is safe;
/// * if the next chunk continues THIS chunk's last `db_version` group, that group is still
///   open → the safe watermark is the highest `db_version` below it, and `None` when the
///   whole chunk is one open group (a single huge local transaction — e.g. the cutover
///   backfill, where every row can share one `db_version`).
///
/// Returning `None` (rather than the chunk's max) is what makes a mid-capture crash lossless:
/// the straddled group is re-read in full on the next run instead of being half-skipped.
fn chunk_commit_watermark(
    chunk: &[ChangeRow],
    next_chunk_first_db_version: Option<i64>,
) -> Option<i64> {
    let chunk_max = chunk.last()?.db_version;
    match next_chunk_first_db_version {
        // The next chunk continues this chunk's final group: only the groups BELOW it closed.
        Some(next) if next <= chunk_max => {
            chunk.iter().rev().map(|r| r.db_version).find(|v| *v < next)
        }
        _ => Some(chunk_max),
    }
}

/// Encrypt one chunk of rows into a fresh outbox entry under the next `client_seq`.
fn insert_chunk(
    tx: &Connection,
    cipher: &ChangesetCipher,
    client_id: uuid::Uuid,
    schema_version: i32,
    engine_version: i32,
    rows: Vec<ChangeRow>,
) -> Result<i64, SyncError> {
    let seq = state::next_client_seq(tx)?;
    let level = rows
        .iter()
        .map(|r| crate::schema::table_sync_capability(&r.table))
        .max()
        .unwrap_or(0);
    let blob = cipher.encrypt(client_id, seq, &Changeset { rows }.encode())?;
    tx.execute(
        "INSERT INTO _yapstack_outbox \
         (client_seq, ciphertext, schema_version, engine_version, acked, required_sync_capability) \
         VALUES (?1,?2,?3,?4,0,?5)",
        rusqlite::params![seq, blob, schema_version, engine_version, level],
    )?;
    Ok(seq)
}

/// Capture this device's local writes since the push watermark into one or MORE
/// encrypted outbox entries, returning the assigned `client_seq`s (empty when there are
/// no new local changes).
///
/// On the FIRST sync of a real library the changes-since-watermark span hundreds of
/// thousands of `crsql_changes` rows (tens of MiB) — far past a single push. So the rows
/// are split into bounded chunks (each ≤ `CHUNK_ROWS` rows AND ≤ `CHUNK_PLAINTEXT_BUDGET`
/// serialized bytes), and every chunk becomes its own outbox row with its own monotonic
/// `client_seq`, in `crsql_changes` order.
///
/// ## One transaction PER CHUNK (lock-contention fix)
/// Each chunk is captured in its OWN `BEGIN IMMEDIATE` … `COMMIT`, and the push watermark
/// advances INSIDE that same transaction to the highest `db_version` the chunk fully closed
/// ([`chunk_commit_watermark`]). The write lock is therefore held for ONE bounded chunk
/// (≤ [`CHUNK_ROWS`] rows / ≤ [`CHUNK_PLAINTEXT_BUDGET`] plaintext) and RELEASED at every
/// commit — exactly the per-changeset pattern `pull_direction` already uses on the merge
/// side. Before this, the first sync of a real library (hundreds of thousands of rows) held
/// ONE write transaction across the entire encode+encrypt+insert backlog and starved every
/// other writer on the file (the app's `db_service` writer and the audio backfill walk both
/// timed out at 10s on the owner's boot log).
///
/// ## Crash/failure semantics (deliberate change from all-or-nothing)
/// A failure or crash mid-capture now leaves the EARLIER chunks committed and their
/// watermark advanced, instead of rolling the whole capture back. That is correct and
/// lossless:
///
/// * **No loss** — the watermark only ever advances past `db_version` groups that are
///   ENTIRELY captured, so the next run re-reads every row after it. A group straddling a
///   chunk boundary keeps the watermark BELOW itself ([`chunk_commit_watermark`] returns the
///   last closed group, possibly `None`), so the straddled rows are re-read in full.
/// * **No corruption from re-capture** — the re-read rows are re-encrypted under FRESH
///   `client_seq`s and pushed again. cr-sqlite changes carry their own clock, so applying the
///   same rows twice is idempotent (LWW converges to the identical state); the relay stores
///   them as distinct changesets and peers re-merge them as no-ops. The only cost is the
///   bandwidth of at most one straddled group plus one chunk — the same argument that makes
///   the pull side's per-changeset watermark advance safe.
/// * **Ordering** — chunks are still inserted in `crsql_changes` order under monotonically
///   increasing `client_seq`s, so the push order is unchanged.
///
/// Encryption stays INSIDE each chunk's transaction (it is now bounded to one ≤512 KiB
/// chunk) because the ciphertext is bound to the `client_seq` as AAD, and that seq is
/// allocated by the same read-then-write counter step the `BEGIN IMMEDIATE` exists to
/// serialize (T023 Judge). Encrypting outside would mean minting the seq before taking the
/// write lock — reintroducing exactly the counter race the immediate transaction closes.
pub fn enqueue_local(
    conn: &Connection,
    cipher: &ChangesetCipher,
    client_id: uuid::Uuid,
    schema_version: i32,
    engine_version: i32,
) -> Result<Vec<i64>, SyncError> {
    enqueue_local_with(
        conn,
        cipher,
        client_id,
        schema_version,
        engine_version,
        WriteTurnstile::process(),
        || {},
    )
}

/// [`enqueue_local`] on an explicit turnstile, with a hook that runs after each chunk's
/// transaction commits and its turn is released — i.e. at exactly the points where the write
/// lock is free and another writer can take it.
pub(crate) fn enqueue_local_with(
    conn: &Connection,
    cipher: &ChangesetCipher,
    client_id: uuid::Uuid,
    schema_version: i32,
    engine_version: i32,
    turnstile: &WriteTurnstile,
    mut after_chunk_commit: impl FnMut(),
) -> Result<Vec<i64>, SyncError> {
    state::ensure_meta_table(conn)?;
    ensure_outbox_table(conn)?;
    let wm = state::push_watermark(conn)?;
    hold_oversized_entries(conn, cipher, client_id, turnstile)?;
    let mut assigned = Vec::new();
    let mut committed_wm = wm;
    let mut read_through = wm;
    let mut changes = LocalChanges::after(conn, wm)?;
    // The last chunk of a piece waits for the next piece, which may continue its `db_version`.
    let mut carried: Vec<ChangeRow> = Vec::new();
    while !changes.finished() {
        // Read before the rows, so every local write below it is among them. The version itself
        // stays unread: `crsql_commit_alter` stamps the values it backfills with the current one.
        let version: i64 = conn.query_row("SELECT crsql_db_version()", [], |r| r.get(0))?;
        let first = read_through == wm;
        let rows = changes.next(conn, CAPTURE_READ_BYTES)?;
        read_through = rows.last().map_or(read_through, |r| r.db_version);
        if changes.finished() {
            read_through = read_through.max(version - 1);
        }
        if first && !changes.finished() {
            held::hold_ahead(conn, turnstile)?;
        }
        {
            let _turn = turnstile.acquire();
            carried.extend(held::hold_back(conn, rows)?);
        }
        let mut chunks = plan_capture_chunks(std::mem::take(&mut carried));
        if !changes.finished() {
            carried = chunks.pop().unwrap_or_default();
        }
        let mut pending = chunks.into_iter().peekable();
        while let Some(chunk) = pending.next() {
            let next_first = pending
                .peek()
                .unwrap_or(&carried)
                .first()
                .map(|r| r.db_version);
            // Monotonic by construction (rows are ordered and every db_version here is > wm),
            // but clamp anyway so the watermark can never rewind on a surprising input.
            let next_wm = chunk_commit_watermark(&chunk, next_first).filter(|v| *v > committed_wm);

            // BEGIN IMMEDIATE: grab the write lock up front. This capture path READS then WRITES the
            // `client_seq` counter (state::next_client_seq) AND the outbox, all in one transaction. A
            // DEFERRED transaction takes the write lock only at the first write, so a second connection
            // (drain vs. capture) that read the same counter could force a read-then-write upgrade into
            // `SQLITE_BUSY` or a primary-key conflict on `client_seq`. IMMEDIATE + the connection's
            // `busy_timeout` (crsqlite::apply_sync_pragmas) makes the two writers serialize cleanly
            // (T023 Judge). `new_unchecked` because we hold only a `&Connection` here, not `&mut`.
            //
            // The write turn is taken BEFORE `BEGIN` and released after `COMMIT`: SQLite's busy
            // handler lets this loop re-take the lock microseconds after each commit, ahead of a
            // writer that is already waiting, so without the turnstile that writer can wait out its
            // whole busy_timeout across a long backlog. Each chunk draws a fresh ticket, behind
            // every writer already queued.
            let turn = turnstile.acquire();
            let tx = rusqlite::Transaction::new_unchecked(
                conn,
                rusqlite::TransactionBehavior::Immediate,
            )?;
            assigned.push(insert_chunk(
                &tx,
                cipher,
                client_id,
                schema_version,
                engine_version,
                chunk,
            )?);
            if let Some(v) = next_wm {
                state::set_push_watermark(&tx, v)?;
            }
            tx.commit()?;
            drop(turn);
            if let Some(v) = next_wm {
                committed_wm = v;
            }
            after_chunk_commit();
        }
    }
    // Changes held back, and those of other devices, leave no chunk to carry the watermark
    // past them. Without this a device that only downloads reads its whole history each cycle.
    if read_through > committed_wm {
        let _turn = turnstile.acquire();
        state::set_push_watermark(conn, read_through)?;
    }

    let (version, to_check) = held::rows_to_check(conn)?;
    for row in &to_check {
        let _turn = turnstile.acquire();
        let tx =
            rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
        for chunk in plan_capture_chunks(held::release(&tx, row)?.unwrap_or_default()) {
            assigned.push(insert_chunk(
                &tx,
                cipher,
                client_id,
                schema_version,
                engine_version,
                chunk,
            )?);
        }
        tx.commit()?;
    }
    if !to_check.is_empty() {
        let _turn = turnstile.acquire();
        held::mark_checked(conn, version)?;
    }
    Ok(assigned)
}

/// Take entries no relay accepts out of the outbox, left there by builds that queued a value
/// of any size, and hold their rows instead.
fn hold_oversized_entries(
    conn: &Connection,
    cipher: &ChangesetCipher,
    client_id: uuid::Uuid,
    turnstile: &WriteTurnstile,
) -> Result<(), SyncError> {
    held::ensure_table(conn)?;
    let entries: Vec<(i64, Vec<u8>)> = conn
        .prepare(
            "SELECT client_seq, ciphertext FROM _yapstack_outbox \
             WHERE acked=0 AND length(ciphertext) > ?1",
        )?
        .query_map([MAX_PUSH_BYTES as i64], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (seq, blob) in entries {
        let cs = Changeset::decode(&cipher.decrypt(client_id, seq, &blob)?)?;
        let _turn = turnstile.acquire();
        let tx =
            rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
        for r in &cs.rows {
            held::hold(&tx, &r.table, &r.pk)?;
        }
        tx.execute("DELETE FROM _yapstack_outbox WHERE client_seq=?1", [seq])?;
        tx.commit()?;
    }
    Ok(())
}

/// [`push_outbox_reporting`] on the real clock, reporting nothing. Tests only.
#[cfg(test)]
async fn push_outbox<T: SyncTransport + ?Sized>(
    conn: &Connection,
    client_id: uuid::Uuid,
    transport: &T,
) -> Result<(usize, Option<i64>), SyncError> {
    push_outbox_with_clock(conn, client_id, transport, &unix_now_ms).await
}

/// Milliseconds since the Unix epoch, the clock the raise backoff runs on.
fn unix_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// [`push_outbox_reporting`] reporting nothing, on an injected clock, so the raise backoff is
/// testable without waiting. Tests only.
#[cfg(test)]
async fn push_outbox_with_clock<T: SyncTransport + ?Sized>(
    conn: &Connection,
    client_id: uuid::Uuid,
    transport: &T,
    now_ms: &dyn Fn() -> i64,
) -> Result<(usize, Option<i64>), SyncError> {
    let mut report = DrainReport::default();
    push_outbox_reporting(conn, client_id, transport, now_ms, &mut report, &mut |_| {}).await?;
    Ok((report.pushed, report.server_max))
}

/// Remove the entries the relay stored and remember where, until a pull returns them
/// ([`relay_history::note_ack`]), in one transaction. Nothing reads an entry after its ack: a
/// relay that lost it, or a new relay, is sent the rows again from the library itself, under a
/// new `client_seq`.
fn settle_acks<'a>(
    conn: &Connection,
    acks: impl Iterator<Item = &'a PushAck>,
) -> Result<usize, SyncError> {
    let _turn = WriteTurnstile::process().acquire();
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    let mut settled = 0;
    for ack in acks {
        tx.execute(
            "DELETE FROM _yapstack_outbox WHERE client_seq=?1",
            [ack.client_seq],
        )?;
        relay_history::note_ack(&tx, ack.client_seq, ack.changeset_seq, ack.deduplicated)?;
        settled += 1;
    }
    tx.commit()?;
    Ok(settled)
}

/// Remove the acked entries earlier versions kept, a few at a time so the app's own writes get
/// their turn. SQLite reuses the space.
fn delete_acked_entries(conn: &Connection) -> Result<(), SyncError> {
    // Looked for first: most cycles have none, and a delete takes the write lock regardless.
    while conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM _yapstack_outbox WHERE acked=1)",
        [],
        |r| r.get(0),
    )? {
        let _turn = WriteTurnstile::process().acquire();
        conn.execute(
            "DELETE FROM _yapstack_outbox WHERE client_seq IN \
             (SELECT client_seq FROM _yapstack_outbox WHERE acked=1 LIMIT 16)",
            [],
        )?;
    }
    Ok(())
}

/// Push unacked outbox entries in as many back-to-back batches as it takes to drain them
/// (up to `PUSH_MAX_ENTRIES_PER_CYCLE`), removing each once it is acked. Idempotent: a
/// re-push of `(client_id, client_seq)` returns the ORIGINAL seq and never double-inserts.
///
/// Every request respects BOTH server limits: at most [`MAX_PUSH_CHANGES`] entries AND at
/// most [`MAX_PUSH_BYTES`] raw; several entries together stay under [`PUSH_WIRE_BUDGET`].
/// Batches are planned from cheap `(seq, length)` metadata so we never hold more blob bytes
/// in memory than a single request carries. A mid-loop failure simply leaves the remaining
/// entries un-acked for the next cycle — no loss, no double-count (the watermark advanced at
/// capture time, and idempotency covers re-push).
///
/// Each batch the relay took is counted in `report` at once, so a later failure doesn't hide it.
///
/// Reports [`Progress::Pushing`] before each batch goes up, so a push in flight can be shown
/// while it runs. `now_ms` (milliseconds) is read at the moment each raise-backoff decision
/// is made.
async fn push_outbox_reporting<T: SyncTransport + ?Sized>(
    conn: &Connection,
    client_id: uuid::Uuid,
    transport: &T,
    now_ms: &dyn Fn() -> i64,
    report: &mut DrainReport,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<(), SyncError> {
    ensure_outbox_table(conn)?;
    delete_acked_entries(conn)?;

    loop {
        // Phase 1 — plan the next batch from cheap (seq, ciphertext length) metadata.
        let metas: Vec<(i64, i64, i32)> = {
            let mut stmt = conn.prepare(
                "SELECT client_seq, length(ciphertext), required_sync_capability \
                 FROM _yapstack_outbox \
                 WHERE acked=0 ORDER BY client_seq LIMIT ?1",
            )?;
            let v = stmt
                .query_map([MAX_PUSH_CHANGES as i64], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            v
        };
        if metas.is_empty() {
            break;
        }
        let backlog = pending(conn)?;
        on_progress(Progress::Pushing {
            entries: backlog.entries,
            bytes: backlog.bytes,
        });

        let batch_level = metas[0].2;
        let mut batch_seqs: Vec<i64> = Vec::new();
        let mut wire = 0usize;
        let mut raw = 0usize;
        for (seq, len, level) in &metas {
            let raw_len = (*len).max(0) as usize;
            let b64 = b64_len(raw_len);
            // The first entry always goes; subsequent entries
            // are added only while the batch stays under BOTH the wire budget and the raw
            // byte cap, AND at the first entry's capability level (ADR 0006 §5.4). Batches
            // never mix levels, so an ungated prefix ships even when the gated entry behind
            // it is held.
            if !batch_seqs.is_empty()
                && (*level != batch_level
                    || batch_seqs.len() >= MAX_PUSH_CHANGES
                    || wire + b64 > PUSH_WIRE_BUDGET
                    || raw + raw_len > MAX_PUSH_BYTES)
            {
                break;
            }
            batch_seqs.push(*seq);
            wire += b64;
            raw += raw_len;
        }

        // Phase 2 — fetch just the planned entries' ciphertext and upload them.
        let mut changes = Vec::with_capacity(batch_seqs.len());
        {
            let mut stmt = conn.prepare(
                "SELECT ciphertext, schema_version, engine_version \
                 FROM _yapstack_outbox WHERE client_seq=?1",
            )?;
            for seq in &batch_seqs {
                let (blob, sv, ev): (Vec<u8>, i32, i32) =
                    stmt.query_row([seq], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
                changes.push(PushChange {
                    client_id,
                    client_seq: *seq,
                    ciphertext: B64.encode(&blob),
                    schema_version: sv,
                    engine_version: ev,
                });
            }
        }

        let resp = match push_gated(
            conn,
            transport,
            PushRequest { changes },
            batch_level,
            now_ms,
        )
        .await
        {
            Ok(r) => r,
            // G3 — the relay returned 409 Conflict: our counter regressed and re-minted a seq
            // the relay already holds under DIFFERENT ciphertext. Recover in-band (reseed past
            // the tail, reset the watermark, drop the colliding entries) and return NON-FATALLY
            // so the next cycle re-walks and re-pushes under fresh seqs — instead of collapsing
            // into a permanent Failing loop (the wedge this closes). If completeness is ALSO
            // unreachable, `recover_from_conflict` propagates that error as push_error.
            Err(e) if crate::transport::is_conflict(&e) => {
                recover_from_conflict(conn, client_id, transport).await?;
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        relay_reply::check_acks(client_id, &batch_seqs, &resp)?;
        // R12: the tenant's tip AFTER this push, so a fresh last-known tip for the honest
        // up-to-date/catching-up decision. An empty outbox pushes nothing, and the caller
        // learns the tip from the pull instead.
        fold_server_max(report, Some(resp.max_changeset_seq));

        // Apply the genuinely-new acks (deduplicated=false) unconditionally: these entries
        // were freshly stored under their pushed seq.
        report.pushed += settle_acks(conn, resp.acks.iter().filter(|a| !a.deduplicated))?;

        // G2 — deduplicated-ack backstop (for a relay that does NOT implement G3). A
        // `deduplicated=true` ack means the relay already holds this `(client_id, client_seq)`.
        // Against a G3 relay a real regression surfaces as a 409 (different ciphertext under the
        // reused pair, handled above), so here a dedup is normally the benign retry-after-lost-
        // ack (we pushed this exact entry before, its ack was lost, the relay holds OUR
        // ciphertext). Against a NO-G3 relay a dedup is AMBIGUOUS — it could instead be a counter
        // REGRESSION (a DB restore reused the seq over DIFFERENT content, the silent-loss bug the
        // old code hid by acking unconditionally). We disambiguate best-effort by asking the
        // relay for our tail (G1 reconcile): a regressed local counter is behind the relay tail.
        // This is heuristic, not exact — a regressed re-mint landing EXACTLY at the tail reads as
        // "no regression" and is acked, but that false-negative is benign (the relay's stored
        // copy of that pair is the same-or-newer converged data). Only a detected regression
        // reseeds. G1's per-spawn reconcile-before-push is the primary guard; this only catches
        // a residual regression that slipped a stale completeness view.
        let dedup_count = resp.acks.iter().filter(|a| a.deduplicated).count();
        if dedup_count > 0 {
            if reconcile_seq_counter(conn, client_id, transport).await? {
                // Regression confirmed: reconcile advanced the counter, reset the push
                // watermark, and DROPPED these unacked colliding entries — they re-mint under
                // fresh, non-colliding seqs on the next cycle's full re-walk. We do NOT ack
                // them (acking was the bug). Stop this drain's push here.
                tracing::error!(
                    target: "yapstack::sync",
                    deduplicated_entries = dedup_count,
                    "relay deduplicated a first-time push under a regressed client_seq counter; \
                     entries left UNACKED and re-queued for re-mint (silent data loss averted)"
                );
                break;
            }
            // No regression: a benign retry — the relay already holds OUR ciphertext under this
            // seq. Ack these entries as the idempotency contract intends.
            report.pushed += settle_acks(conn, resp.acks.iter().filter(|a| a.deduplicated))?;
        }

        // Yield to pulls on a truly enormous initial sync rather than starving them.
        if report.pushed >= PUSH_MAX_ENTRIES_PER_CYCLE {
            break;
        }
    }

    Ok(())
}

/// Push one single-level batch. The relay holds the only floor that authorizes it (a
/// client's cached copy never does: a restored relay can sit below it). On a
/// [`SyncError::CapabilityFloor`] refusal, ask the relay to raise the floor and retry ONCE.
/// A refused raise surfaces as [`SyncError::CapabilityBlocked`], which stops the push in
/// `client_seq` order (nothing is skipped or reordered) while the pull carries on.
///
/// Two guards come first (O2, O3). Until this connection has seen the relay enforce the gate
/// ([`state::capability_gate_proven`]) the raise is asked first, so a relay that predates the
/// gate (and would store the batch whatever level it declares) answers
/// [`SyncError::CapabilityGateMissing`] before any gated batch is sent. And while a refused
/// raise is backing off ([`state::raise_backoff`]) the cached refusal is returned without
/// pushing or asking; a cached refusal only ever withholds, it never authorizes.
async fn push_gated<T: SyncTransport + ?Sized>(
    conn: &Connection,
    transport: &T,
    req: PushRequest,
    level: i32,
    now_ms: &dyn Fn() -> i64,
) -> Result<yapstack_common::sync::PushResponse, SyncError> {
    if level == 0 {
        return transport.push(req).await;
    }
    require_capability_gate(conn, transport, level, now_ms).await?;
    match transport.push_batch(req.clone(), level).await {
        Err(SyncError::CapabilityFloor { .. }) => {
            state::mark_capability_gate_proven(conn)?;
            raise_floor(conn, transport, level, now_ms).await?;
            transport.push_batch(req, level).await
        }
        other => other,
    }
}

/// The checks before pushing a batch that needs capability `level` > 0: no cached refusal at or below `level` is still backing off, and this
/// connection has proof the relay enforces the gate, asking for the raise to get it.
async fn require_capability_gate<T: SyncTransport + ?Sized>(
    conn: &Connection,
    transport: &T,
    level: i32,
    now_ms: &dyn Fn() -> i64,
) -> Result<(), SyncError> {
    if let Some(refused) = state::raise_backoff(conn, now_ms())? {
        if level >= refused.level {
            return Err(refused.into_error());
        }
    }
    if !state::capability_gate_proven(conn)? {
        raise_floor(conn, transport, level, now_ms).await?;
    }
    Ok(())
}

/// Ask the relay to raise the floor to `level`, recording what its answer proves. Only a
/// floor at or above `level`, or a refusal naming blockers, shows it enforces the gate. A
/// refusal (blockers, or no raise route) starts or lengthens the raise backoff, timed from
/// when it arrived. An accepted raise that leaves the floor below `level` proves nothing and
/// is treated like a missing gate.
async fn raise_floor<T: SyncTransport + ?Sized>(
    conn: &Connection,
    transport: &T,
    level: i32,
    now_ms: &dyn Fn() -> i64,
) -> Result<(), SyncError> {
    let refusal = match transport.raise_sync_capability(level).await {
        Ok(levels) if levels.required_sync_capability >= level => {
            state::mark_capability_gate_proven(conn)?;
            state::clear_raise_backoff(conn)?;
            return Ok(());
        }
        Ok(_) | Err(SyncError::CapabilityGateMissing { .. }) => state::RefusedRaise {
            level,
            refusal: state::RaiseRefusal::GateMissing,
        },
        Err(SyncError::CapabilityBlocked { level, blockers }) => {
            state::mark_capability_gate_proven(conn)?;
            state::RefusedRaise {
                level,
                refusal: state::RaiseRefusal::Blocked(blockers),
            }
        }
        Err(e) => return Err(e),
    };
    state::record_refused_raise(conn, &refusal, now_ms())?;
    Err(refusal.into_error())
}

/// One full drain cycle: enqueue local writes, push, pull+decrypt+merge, replay.
///
/// F1 — the two directions are DECOUPLED. Push (capture + upload) and pull (download +
/// merge) are each attempted every cycle: a push failure never aborts the pull, and a pull
/// failure never masks the push's progress. Each direction's error is preserved on the
/// returned [`DrainReport`] (`push_error` / `pull_error`) instead of short-circuiting the
/// cycle. Only a cycle-fatal LOCAL condition (a replay/DB error) returns `Err`.
///
/// Runs on a single-threaded runtime (it holds `&Connection` across awaits, so the
/// future is intentionally `!Send` — the desktop runs this on a dedicated thread).
pub async fn drain_once<T: SyncTransport + ?Sized>(
    conn: &Connection,
    cipher: &ChangesetCipher,
    transport: &T,
    client_id: uuid::Uuid,
    schema_version: i32,
    engine_version: i32,
) -> Result<DrainReport, SyncError> {
    drain_once_with_progress(
        conn,
        cipher,
        transport,
        client_id,
        schema_version,
        engine_version,
        &mut |_| {},
    )
    .await
}

/// What [`drain_once_with_progress`] reports while a cycle runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    /// After each merged changeset: the RUNNING count of rows applied this cycle.
    Applied(u64),
    /// More to pull: the cursor, when a recovery moves it back and after each page. `tip` is
    /// the relay's newest change as seen when a recovery began this cycle.
    Pulling { cursor: i64, tip: Option<i64> },
    /// A push batch is about to go up: the unacked backlog it starts from, batch included.
    /// Reported before every batch, so a push in flight can be shown while it runs.
    Pushing { entries: u64, bytes: u64 },
}

/// [`drain_once`] with a mid-cycle progress reporter.
///
/// A catch-up drains the whole relay backlog inside ONE cycle, so a caller that only observes
/// the returned [`DrainReport`] cannot show progress until the entire backlog has landed
/// (minutes). `on_progress` lets it report progressively; it is invoked on the drain's own
/// thread between merge transactions, so it must be cheap.
// One extra parameter beyond `drain_once`'s already-long session tuple; a struct would not aid
// clarity here.
#[allow(clippy::too_many_arguments)]
pub async fn drain_once_with_progress<T: SyncTransport + ?Sized>(
    conn: &Connection,
    cipher: &ChangesetCipher,
    transport: &T,
    client_id: uuid::Uuid,
    schema_version: i32,
    engine_version: i32,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<DrainReport, SyncError> {
    let mut report = DrainReport::default();
    transport.set_key_epoch(cipher.epoch());

    // PUSH direction: capture fresh local writes, then upload the outbox. A failure in EITHER
    // step rides on `push_error` and MUST NOT prevent the pull below (F1).
    if let Err(e) = push_direction(
        conn,
        cipher,
        transport,
        (client_id, schema_version, engine_version),
        &mut report,
        on_progress,
    )
    .await
    {
        report.push_error = Some(e);
    }

    // PULL direction: always attempted, even when push failed. A transport/pull error rides
    // on `pull_error`; whatever it managed to apply before failing is retained (F1).
    match pull_direction(
        conn,
        cipher,
        transport,
        (client_id, schema_version, engine_version),
        &mut report,
        on_progress,
    )
    .await
    {
        Err(e) => report.pull_error = Some(e),
        Ok(()) if report.push_error.is_none() => {
            relay_history::save_checkpoint(conn, unix_now_ms())?;
        }
        Ok(()) => {}
    }
    // O2/O3: a 426 proves the relay enforces the capability gate; an unreachable relay may
    // come back as a different one at the same address, so the proof is dropped; and the
    // relay's levels can end a raise backoff.
    if matches!(report.pull_error, Some(SyncError::UpdateRequired { .. })) {
        state::mark_capability_gate_proven(conn)?;
    }
    if [&report.push_error, &report.pull_error]
        .into_iter()
        .flatten()
        .any(SyncError::is_network)
    {
        state::forget_capability_gate(conn)?;
        relay_history::forget_check(conn)?;
    }
    if let Some(levels) = report.relay_capability {
        state::note_relay_capability(conn, levels)?;
    }

    // R12: record the pull watermark reached this cycle so the caller can decide the honest
    // up-to-date vs. catching-up state. A CLEAN pull (no `pull_error`) drains to the relay
    // tip, so the watermark it reached IS a fresh last-known tip (folded as a running max);
    // a FAILED pull leaves the tip to whatever push disclosed (so the shortfall shows as a
    // real "behind" count rather than being masked).
    report.pull_watermark = state::pull_watermark(conn).unwrap_or(report.pull_watermark);
    if report.pull_error.is_none() {
        let wm = report.pull_watermark;
        fold_server_max(&mut report, Some(wm));
    }

    // Replay quarantined rows now this cycle's merges have landed. A failure here is a LOCAL
    // (DB-level) fault, hence cycle-fatal — surfaced as `Err`, not a per-direction error.
    let replay = replay_pending(conn)?;
    report.replayed = replay.replayed;
    report.replay_waiting = replay.waiting;
    report.replay_failed = replay.failed + replay.blocked;
    Ok(report)
}

/// G1 — reconcile this device's `client_seq` counter against the relay's record of our OWN
/// tail, repairing a counter REGRESSION (a DB restore that reset the counter to a value the
/// relay has already moved past — the confirmed silent-loss bug).
///
/// Fetches `GET /sync/completeness`, finds our `client_id`'s `max_client_seq`, and compares
/// it to the local last-assigned counter. If the relay holds a HIGHER seq, the counter
/// regressed and we:
/// - advance the counter to the server max, so the next mint is `server_max + 1` — past
///   every pair the relay already holds, so we stop re-minting the colliding pairs the relay
///   silently dedups;
/// - reset the push watermark to 0 so the next capture RE-WALKS the full change stream,
///   recovering edits whose watermark advanced but whose pushes were swallowed (this makes a
///   regressed device re-push its full history ONCE — idempotent: cr-sqlite merge converges,
///   and the re-encrypted entries carry NEW seqs so they are genuinely-new pairs, not dedups);
/// - DROP the unacked outbox entries, which carry the regressed colliding seqs; the re-walk
///   re-mints them under fresh seqs.
///
/// Logs a WARN naming the old counter and the server max (never key/token/ciphertext). Returns
/// `true` when a regression was repaired, `false` when the counter was already consistent. On
/// either success it records the per-spawn reconciled marker so steady-state drains this spawn
/// skip the round-trip (the marker is connection-scoped, so the next spawn reconciles again).
async fn reconcile_seq_counter<T: SyncTransport + ?Sized>(
    conn: &Connection,
    client_id: uuid::Uuid,
    transport: &T,
) -> Result<bool, SyncError> {
    state::ensure_meta_table(conn)?;
    ensure_outbox_table(conn)?;
    let server_max = relay_tail(transport, client_id).await?;
    let local = state::client_seq(conn)?;
    if server_max <= local {
        // The counter is at or ahead of the relay tail — no regression. Record that we have
        // reconciled this spawn so future drains skip the completeness round-trip.
        state::mark_seq_reconciled(conn)?;
        return Ok(false);
    }

    tracing::warn!(
        target: "yapstack::sync",
        old_client_seq = local,
        server_max_client_seq = server_max,
        "client_seq counter regressed below the relay tail (DB restore?): advancing counter to \
         the server tail, resetting the push watermark to re-walk the full change stream, and \
         dropping unacked outbox entries for re-mint under fresh seqs"
    );
    reseed_counter_to_tail(conn, server_max)?;
    state::mark_seq_reconciled(conn)?;
    Ok(true)
}

/// Ask the relay for THIS device's tail `client_seq` — the highest `(client_id, client_seq)`
/// it holds for us — via one `completeness` round-trip. `0` when the relay reports no tail for
/// this client. Shared by the G1 regression check and the G3 conflict recovery; the error is
/// propagated so an unreachable relay defers rather than reads as a tail of 0.
async fn relay_tail<T: SyncTransport + ?Sized>(
    transport: &T,
    client_id: uuid::Uuid,
) -> Result<i64, SyncError> {
    let resp = transport.completeness().await?;
    Ok(resp
        .per_client
        .iter()
        .find(|t| t.client_id == client_id)
        .map(|t| t.max_client_seq)
        .unwrap_or(0))
}

/// Reseed the local `client_seq` counter to `target` (the relay tail), reset the push
/// watermark so the next capture RE-WALKS the full change stream, and DROP the unacked outbox
/// entries whose seqs may collide (starting the recovery over if it staged any of them, see
/// [`relay_history::before_dropping_unsent`]) — all in ONE IMMEDIATE transaction so the reseed, watermark
/// reset, and purge are atomic with respect to a concurrent capture writer (same discipline as
/// `enqueue_local`). Shared by the G1 regression repair and the G3 conflict recovery. Never
/// rewinds: callers only ever pass a `target >= local`.
fn reseed_counter_to_tail(conn: &Connection, target: i64) -> Result<(), SyncError> {
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    state::set_client_seq(&tx, target)?;
    state::set_push_watermark(&tx, 0)?;
    relay_history::before_dropping_unsent(&tx)?;
    tx.execute("DELETE FROM _yapstack_outbox WHERE acked=0", [])?;
    tx.commit()?;
    Ok(())
}

/// G3 — recover from a relay `409 Conflict`. The relay rejected a push whose
/// `(client_id, client_seq)` it already holds under DIFFERENT ciphertext: this device's
/// counter regressed (a DB restore) and re-minted a seq the relay already passed. Clear the
/// per-spawn reconciled marker, fetch the relay tail, then reseed the counter to at least that
/// tail — the 409 is proof of a collision AT the current seq, so we must mint strictly PAST it
/// (hence `server_max.max(local)`, never a rewind), reset the watermark, and drop the unacked
/// colliding entries. The next cycle re-walks and re-pushes under fresh, non-colliding seqs;
/// because the reseed advances past the tail, the same conflict CANNOT recur (no hot loop). If
/// completeness is unreachable, the error propagates as `push_error` (surfaced, never silent).
async fn recover_from_conflict<T: SyncTransport + ?Sized>(
    conn: &Connection,
    client_id: uuid::Uuid,
    transport: &T,
) -> Result<(), SyncError> {
    state::ensure_meta_table(conn)?;
    ensure_outbox_table(conn)?;
    state::clear_seq_reconciled(conn)?;
    let server_max = relay_tail(transport, client_id).await?;
    let local = state::client_seq(conn)?;
    let target = server_max.max(local);
    tracing::warn!(
        target: "yapstack::sync",
        old_client_seq = local,
        server_max_client_seq = server_max,
        "relay rejected a colliding push (409 conflict): reseeding the counter past the relay \
         tail, resetting the push watermark to re-walk, and dropping unacked entries for re-mint \
         under fresh seqs (silent data loss averted)"
    );
    reseed_counter_to_tail(conn, target)?;
    // We have now reconciled this spawn against the relay tail.
    state::mark_seq_reconciled(conn)?;
    Ok(())
}

/// Capture this device's local writes, then push the outbox. The push half of one
/// [`drain_once`] cycle; its error is captured into `DrainReport::push_error` so it cannot
/// abort the pull. Preserves the capture-before-push ordering.
async fn push_direction<T: SyncTransport + ?Sized>(
    conn: &Connection,
    cipher: &ChangesetCipher,
    transport: &T,
    (client_id, schema_version, engine_version): (uuid::Uuid, i32, i32),
    report: &mut DrainReport,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<(), SyncError> {
    // G1 — before minting or pushing anything, reconcile the counter against the relay tail so
    // a regressed counter (DB restore) never emits colliding pairs. Runs exactly ONCE PER DRAIN
    // SPAWN: the reconciled marker is connection-scoped (a TEMP marker, see
    // `state::seq_reconciled`), so a fresh spawn (app launch / enable / re-login) re-checks and
    // every file-level restore self-heals — while steady-state cycles this spawn skip the
    // completeness round-trip. Pushes are GATED until one successful reconcile: if completeness
    // is unreachable we do NOT capture-or-push new entries under a possibly-regressed counter
    // (that is the collision window), we leave the marker unset, and we surface the error as
    // push_error so the drain retries reconcile next cycle. The pull half still runs (F1), so
    // the drain never wedges. A 401 propagates so the drain's token-refresh path still fires.
    if !state::seq_reconciled(conn)? {
        reconcile_seq_counter(conn, client_id, transport).await?;
    }
    ensure_outbox_table(conn)?;
    crate::reseal::reseal_unsent(conn, cipher, client_id)?;
    enqueue_local(conn, cipher, client_id, schema_version, engine_version)?;
    push_outbox_reporting(
        conn,
        client_id,
        transport,
        &unix_now_ms,
        report,
        on_progress,
    )
    .await
}

/// Pull new changesets, decrypt, and merge them IN COMMIT ORDER, advancing the pull
/// watermark once per fully-consumed page. The pull half of one
/// [`drain_once`] cycle; its error is captured into `DrainReport::pull_error` so a download
/// failure cannot mask push progress. Own-authored changesets are merged like any other
/// (cr-sqlite merge is idempotent → a no-op when the row is already local, and a genuine
/// re-acquire when a restore rolled the local DB back past an own post-backup edit).
///
/// Honest crypto accounting (R5 → Item 1: quarantine-and-advance). A changeset we cannot
/// decrypt/decode is NEVER silently skipped-and-forgotten (the "up to date" lie), but it also
/// must not WEDGE the whole pull behind it forever — one corrupt/tampered/key-epoch-mismatched
/// changeset would otherwise halt every later peer write indefinitely. Instead it is stored
/// DURABLY in `_yapstack_crypto_quarantine` (verbatim, never dropped — see
/// [`quarantine_undecryptable`]) and the pull ADVANCES past it: the watermark moves forward
/// (the quarantined seq counts as PROCESSED, R12) and later changesets merge in order. The
/// count of quarantined changesets surfaces as a PERSISTENT, non-dismissable warning
/// ([`crypto_quarantine_pending`], per-cycle delta on `DrainReport::crypto_quarantined`) — a
/// potential tamper/corruption signal that must stay visible. They are tried again when the
/// device gets another key ([`retry_quarantine_with_new_keys`]), or by hand
/// ([`retry_crypto_quarantine`]). Only the short non-sensitive stage `detail` is retained — never key or plaintext
/// material.
async fn pull_direction<T: SyncTransport + ?Sized>(
    conn: &Connection,
    cipher: &ChangesetCipher,
    transport: &T,
    (client_id, schema_version, engine_version): (uuid::Uuid, i32, i32),
    report: &mut DrainReport,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<(), SyncError> {
    // Before a recovery can finish: it sends back what is in the library by then.
    let refused = retry_quarantine_with_new_keys(conn, cipher, report, on_progress).await?;
    let mut merged_since_pause = 0usize;
    let mut recovery_tip = None;
    loop {
        let since = state::pull_watermark(conn)?;
        let resp = transport.pull(since, PULL_LIMIT).await?;
        relay_reply::check_page(since, &resp)?;
        // The device follows the change first (CRYPTO_SPEC §16.9): it may be unable to open this
        // page, and a recovery would send the library under the old key.
        if resp.vault_key_epoch != cipher.epoch() {
            return Err(SyncError::OtherKey {
                relay: resp.vault_key_epoch,
            });
        }
        report.relay_capability = Some(SyncCapabilityLevels {
            required_sync_capability: resp.required_sync_capability,
            requested_sync_capability: resp.requested_sync_capability,
        });
        // Checked AFTER fetching the page, so a relay restored in between can't slip a page of
        // its new history past the check.
        let now = unix_now_ms();
        let matches = match relay_history::check_due(conn, now)? {
            relay_history::Check::NotDue if resp.changes.is_empty() => true,
            relay_history::Check::Idle if resp.changes.is_empty() => {
                relay_history::idle_relay_matches(conn, transport, now).await?
            }
            _ => relay_history::relay_matches(conn, transport, now).await?,
        };
        if !matches {
            recovery_tip = Some(start_recovery(conn, cipher, transport, on_progress).await?);
            continue;
        }
        let recovering = relay_history::recovering(conn)?;
        for pc in &resp.changes {
            // Own-authored changesets are merged like any other. cr-sqlite merge is
            // idempotent, so re-applying a change already present locally is a no-op (no
            // dup/tombstone artifact), while a change the relay holds but the local DB has
            // LOST — e.g. after a file restore that rolled the DB-side watermarks back past
            // an own post-backup edit — is correctly re-acquired. Skipping own echoes would
            // assert the false invariant "own authorship implies local presence" and would
            // silently drop such rows forever. Crypto/quarantine handling below is identical
            // to peer changesets.
            let cs = match decode_pulled_changeset(cipher, pc) {
                Ok(cs) => cs,
                Err(detail) => {
                    // Item 1 — quarantine-and-advance. Stash the undecryptable changeset
                    // DURABLY (never dropped) and move PAST it: it counts as processed for the
                    // watermark (R12) so it can never wedge the backlog behind one unreadable
                    // changeset. The persistent quarantine count is surfaced as a warning; a
                    // manual retry recovers it if the key later becomes right. Note the
                    // deliberate change from the old R5 halt: silently dropping would be the
                    // "up to date" lie, but halting forever is its own denial-of-service — the
                    // durable quarantine keeps BOTH the honesty and the liveness.
                    quarantine_undecryptable(conn, pc, &detail)?;
                    report.crypto_quarantined += 1;
                    tracing::warn!(
                        target: "yapstack::sync",
                        changeset_seq = pc.changeset_seq,
                        author_client_id = %pc.client_id,
                        stage = %detail,
                        "pulled changeset could not be decrypted/decoded; quarantined and \
                         advanced past it (durable, surfaced as a warning, retryable)"
                    );
                    // PROCESSED — the page-end watermark write below advances PAST this
                    // quarantined seq (R12) exactly as a per-changeset write did: `next_seq`
                    // is never behind the last seq in the page, so a quarantined changeset
                    // still counts as consumed and can never wedge the backlog.
                    tokio::task::yield_now().await;
                    continue;
                }
            };
            // Merge THIS changeset in its own transaction (merge_changeset BEGIN..COMMIT), then
            // yield BEFORE touching the next one. Item 1(a): each changeset is a bounded merge
            // transaction whose write lock is RELEASED at its COMMIT — so a concurrent
            // db_service writer (the frontend) can win the lock between changesets instead of
            // being starved for the whole page. Item 1: an undecryptable changeset above no
            // longer halts here — it is quarantined and advanced past — so this merge path only
            // ever sees changesets it CAN apply.
            let (a, q) = merge_changeset(conn, &cs)?;
            if recovering {
                relay_history::note_delivered(conn, &cs)?;
            }
            report.applied += a;
            report.quarantined += q;
            on_progress(Progress::Applied(report.applied as u64));
            // Cooperative yield point between batches. On the drain's single-thread runtime
            // this hands the executor a scheduling point between write transactions rather
            // than monopolising it across a long backlog page.
            tokio::task::yield_now().await;
            // ...but a yield never leaves the SQLite write lock free in WALL-CLOCK time, and
            // SQLite grants the lock to whoever asks first, not to whoever waited longest.
            // Pause for real every PULL_PACE_EVERY merges so a parked app writer gets an
            // uncontended window instead of losing every busy-handler retry for the whole
            // catch-up.
            merged_since_pause += 1;
            if merged_since_pause >= PULL_PACE_EVERY {
                merged_since_pause = 0;
                tokio::time::sleep(PULL_PACE_SLEEP).await;
            }
        }
        // Whole page consumed — advance the DURABLE watermark ONCE, to the page's last
        // seq (which also covers a trailing run with no merge to move it, e.g. quarantined seqs). Batching this per PAGE rather than per CHANGESET
        // halves the write-lock acquisitions of a catch-up (the watermark write is its own
        // autocommit transaction). Safe because a crash mid-page only costs a RE-PULL of that
        // page: cr-sqlite merges are idempotent (re-applying a landed change is a no-op) and
        // re-quarantining is `INSERT OR IGNORE`, so replaying a partial page converges to the
        // same state.
        if !resp.changes.is_empty() {
            relay_history::page_consumed(conn, client_id, &resp.changes)?;
            if resp.has_more {
                on_progress(Progress::Pulling {
                    cursor: state::pull_watermark(conn)?,
                    tip: recovery_tip,
                });
                continue;
            }
        }
        // Drained to the relay's tip.
        if recovering {
            resend_missing(conn, cipher, client_id, schema_version, engine_version)?;
        } else if relay_history::own_change_missing(conn)? {
            recovery_tip = Some(start_recovery(conn, cipher, transport, on_progress).await?);
            continue;
        }
        // Reported only now: the pull went on, but isn't complete without that change.
        return refused.map_or(Ok(()), Err);
    }
}

/// Begin a recovery ([`relay_history`]) and report how far back it goes. Returns the relay's
/// newest change, which can be older than the last one this device saw.
async fn start_recovery<T: SyncTransport + ?Sized>(
    conn: &Connection,
    cipher: &ChangesetCipher,
    transport: &T,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<i64, SyncError> {
    cipher.may_recover()?;
    let tip = transport.completeness().await?.max_changeset_seq;
    relay_history::begin_recovery(conn, transport).await?;
    on_progress(Progress::Pulling {
        cursor: state::pull_watermark(conn)?,
        tip: Some(tip),
    });
    Ok(tip)
}

/// Finish a recovery ([`relay_history`]): stage what the pull from the checkpoint didn't
/// deliver. One transaction per chunk, like [`enqueue_local`]; cut short, the next cycle
/// finishes it, and by then the staged chunks count as delivered or go out twice, harmlessly.
fn resend_missing(
    conn: &Connection,
    cipher: &ChangesetCipher,
    client_id: uuid::Uuid,
    schema_version: i32,
    engine_version: i32,
) -> Result<(), SyncError> {
    cipher.may_recover()?;
    ensure_outbox_table(conn)?;
    let mut missing = relay_history::MissingRows::new(conn)?;
    let (mut total, mut first) = (0, true);
    while let Some(rows) = missing.next(conn, CAPTURE_READ_BYTES)? {
        if std::mem::take(&mut first) && !missing.finished() {
            held::hold_ahead(conn, WriteTurnstile::process())?;
        }
        let rows = {
            let _turn = WriteTurnstile::process().acquire();
            held::hold_back(conn, rows)?
        };
        total += rows.len();
        stage_missing(
            conn,
            cipher,
            client_id,
            schema_version,
            engine_version,
            rows,
        )?;
    }
    tracing::info!(
        target: "yapstack::sync",
        rows = total,
        "relay recovery: sending back the changes the relay was missing"
    );
    relay_history::finish_recovery(conn)
}

fn stage_missing(
    conn: &Connection,
    cipher: &ChangesetCipher,
    client_id: uuid::Uuid,
    schema_version: i32,
    engine_version: i32,
    rows: Vec<ChangeRow>,
) -> Result<(), SyncError> {
    for chunk in plan_capture_chunks(rows) {
        let _turn = WriteTurnstile::process().acquire();
        let tx =
            rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
        let seq = insert_chunk(
            &tx,
            cipher,
            client_id,
            schema_version,
            engine_version,
            chunk,
        )?;
        relay_history::note_resent(&tx, seq)?;
        tx.commit()?;
    }
    Ok(())
}

/// Base64-decode, decrypt, and decode one pulled changeset. On failure returns a SHORT,
/// non-sensitive label naming the stage that failed — deliberately NO ciphertext, plaintext,
/// key, nonce, or error detail that could leak key/plaintext material — so the caller can log
/// and surface it safely (R5).
fn decode_pulled_changeset(
    cipher: &ChangesetCipher,
    pc: &yapstack_common::sync::PulledChange,
) -> Result<Changeset, String> {
    let blob = B64
        .decode(pc.ciphertext.as_bytes())
        .map_err(|_| "ciphertext base64".to_string())?;
    let pt = cipher
        .decrypt(pc.client_id, pc.client_seq, &blob)
        .map_err(|_| "decrypt/authenticate".to_string())?;
    Changeset::decode(&pt).map_err(|_| "changeset decode".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::change::read_local_changes_since;
    use async_trait::async_trait;
    use rusqlite::types::Value;
    use std::sync::Mutex;
    use uuid::Uuid;

    /// Two connections to the SAME on-disk sync DB, each running `BEGIN IMMEDIATE` write
    /// transactions that allocate `client_seq` (the exact read-then-write the capture path
    /// performs), must BOTH complete without `SQLITE_BUSY`: the `busy_timeout` pragma makes the
    /// second writer WAIT for the first to commit instead of erroring, and IMMEDIATE takes the
    /// write lock up front so there is no read-then-write upgrade race (T023 Judge). The final
    /// counter equals the total allocations — no lost or duplicated seq.
    #[test]
    fn concurrent_immediate_writers_serialize_without_busy() {
        use rusqlite::{Transaction, TransactionBehavior};
        let dir = std::env::temp_dir().join(format!("yapstack-busy-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("contend.db");
        {
            let c = Connection::open(&path).unwrap();
            state::ensure_meta_table(&c).unwrap();
        }

        const PER_THREAD: i64 = 50;
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let p = path.clone();
                std::thread::spawn(move || {
                    let conn = Connection::open(&p).unwrap();
                    crate::crsqlite::apply_sync_pragmas(&conn).unwrap();
                    for _ in 0..PER_THREAD {
                        let tx = Transaction::new_unchecked(&conn, TransactionBehavior::Immediate)
                            .expect("BEGIN IMMEDIATE must wait for the lock, not fail busy");
                        // Read-then-write the shared counter, exactly like next_client_seq.
                        state::next_client_seq(&tx).unwrap();
                        tx.commit().unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }

        let conn = Connection::open(&path).unwrap();
        assert_eq!(
            state::client_seq(&conn).unwrap(),
            PER_THREAD * 2,
            "every allocation must commit exactly once (no busy error, no lost seq)"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
    use yapstack_common::sync::{CompletenessResponse, PullResponse, PushAck, PushResponse};

    // ----- ADR 0006 §5.4: the publication gate -----

    /// Records every push batch's `(client_seqs, level)` and forwards to a [`MockRelay`].
    struct RecordingRelay {
        inner: MockRelay,
        batches: Mutex<Vec<(Vec<i64>, i32)>>,
    }

    #[async_trait]
    impl SyncTransport for RecordingRelay {
        async fn push(&self, req: PushRequest) -> Result<PushResponse, SyncError> {
            self.push_batch(req, 0).await
        }
        async fn push_batch(
            &self,
            req: PushRequest,
            level: i32,
        ) -> Result<PushResponse, SyncError> {
            let seqs = req.changes.iter().map(|c| c.client_seq).collect();
            self.batches.lock().unwrap().push((seqs, level));
            self.inner.push_batch(req, level).await
        }
        async fn pull(&self, since: i64, limit: i64) -> Result<PullResponse, SyncError> {
            self.inner.pull(since, limit).await
        }
        async fn completeness(&self) -> Result<CompletenessResponse, SyncError> {
            self.inner.completeness().await
        }
        async fn raise_sync_capability(
            &self,
            level: i32,
        ) -> Result<SyncCapabilityLevels, SyncError> {
            self.inner.raise_sync_capability(level).await
        }
    }

    fn recording_relay() -> RecordingRelay {
        RecordingRelay {
            inner: MockRelay::new(),
            batches: Mutex::new(Vec::new()),
        }
    }

    fn outbox_with_levels(levels: &[(i64, i32)]) -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        ensure_outbox_table(&conn).unwrap();
        for (seq, level) in levels {
            conn.execute(
                "INSERT INTO _yapstack_outbox \
                 (client_seq, ciphertext, schema_version, engine_version, acked, \
                  required_sync_capability) VALUES (?1, ?2, 1, 16003, 0, ?3)",
                rusqlite::params![seq, vec![*seq as u8; 8], level],
            )
            .unwrap();
        }
        conn
    }

    fn unacked(conn: &Connection) -> Vec<i64> {
        let mut stmt = conn
            .prepare("SELECT client_seq FROM _yapstack_outbox WHERE acked=0 ORDER BY client_seq")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn blocker(label: &str) -> yapstack_common::sync::CapabilityBlocker {
        yapstack_common::sync::CapabilityBlocker {
            client_id: Uuid::from_u128(7),
            label: label.into(),
            platform: "windows".into(),
            sync_capability: 0,
            capability_seen_at: "2026-10-30T00:00:00+00:00".into(),
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn gated_entry_holds_in_order_and_the_ungated_prefix_still_ships() {
        // Level-0 entries ahead of a gated one, the raise refused: the prefix is acked,
        // the gated entry and everything after it stay queued in client_seq order, and the
        // push error names the blocking device.
        let conn = outbox_with_levels(&[(1, 0), (2, 0), (3, 1), (4, 0)]);
        let relay = recording_relay();
        relay
            .inner
            .set_capability_blockers(vec![blocker("old laptop")]);
        let me = Uuid::from_u128(1);

        let err = push_outbox(&conn, me, &relay).await.unwrap_err();
        assert!(
            matches!(&err, SyncError::CapabilityBlocked { level: 1, blockers } if blockers[0].label == "old laptop"),
            "got {err:?}"
        );
        assert_eq!(relay.inner.stored_pairs(), vec![(me, 1), (me, 2)]);
        assert_eq!(unacked(&conn), vec![3, 4], "nothing skipped or reordered");
        let (floor, requested, raises) = relay.inner.capability_state();
        assert_eq!(
            (floor, requested, raises),
            (0, 1, 1),
            "one raise; requested recorded"
        );
        // Batches never mix levels: the level-0 prefix went alone. The gated entry was never
        // sent: this connection had no proof the relay enforces the gate, so it asked for the
        // raise first (O2), and the refusal held it.
        let batches = relay.batches.lock().unwrap().clone();
        assert_eq!(batches, vec![(vec![1, 2], 0)]);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn floor_refusal_raises_and_retries_once_then_publishes_in_order() {
        let conn = outbox_with_levels(&[(1, 0), (2, 1), (3, 1), (4, 0)]);
        // A connection that already saw the relay enforce the gate offers the batch first.
        state::mark_capability_gate_proven(&conn).unwrap();
        let relay = recording_relay();
        let me = Uuid::from_u128(1);

        let (acked, _) = push_outbox(&conn, me, &relay).await.unwrap();
        assert_eq!(acked, 4);
        assert_eq!(
            relay.inner.stored_pairs(),
            vec![(me, 1), (me, 2), (me, 3), (me, 4)]
        );
        assert_eq!(relay.inner.capability_state(), (1, 0, 1));
        let batches = relay.batches.lock().unwrap().clone();
        assert_eq!(
            batches,
            vec![(vec![1], 0), (vec![2, 3], 1), (vec![2, 3], 1), (vec![4], 0)],
            "single-level batches; the refused gated batch is retried exactly once"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn restored_relay_below_the_old_floor_refuses_again() {
        // The client never trusts a floor it saw earlier: a relay restored to floor 0 refuses
        // the next gated batch, and the client tries the raise again.
        let conn = outbox_with_levels(&[(1, 1)]);
        let relay = recording_relay();
        let me = Uuid::from_u128(1);
        push_outbox(&conn, me, &relay).await.unwrap();
        assert_eq!(relay.inner.capability_state().0, 1);

        relay.inner.set_capability_floor(0);
        relay.inner.set_capability_blockers(vec![blocker("tablet")]);
        conn.execute(
            "INSERT INTO _yapstack_outbox \
             (client_seq, ciphertext, schema_version, engine_version, acked, \
              required_sync_capability) VALUES (2, x'02', 1, 16003, 0, 1)",
            [],
        )
        .unwrap();
        let err = push_outbox(&conn, me, &relay).await.unwrap_err();
        assert!(
            matches!(err, SyncError::CapabilityBlocked { .. }),
            "got {err:?}"
        );
        assert_eq!(relay.inner.capability_state().2, 2, "the raise was retried");
        assert_eq!(unacked(&conn), vec![2]);
        assert_eq!(relay.inner.stored_pairs(), vec![(me, 1)]);
    }

    /// Every table with a row in a changeset `relay` holds, decrypted.
    async fn relay_tables(relay: &MockRelay, cipher: &ChangesetCipher) -> Vec<String> {
        let pull = relay.pull(0, 100_000).await.unwrap();
        let mut tables = Vec::new();
        for pc in &pull.changes {
            for r in decode_pulled_changeset(cipher, pc).unwrap().rows {
                if !tables.contains(&r.table) {
                    tables.push(r.table);
                }
            }
        }
        tables
    }

    fn outbox_levels(conn: &Connection) -> Vec<i32> {
        let mut stmt = conn
            .prepare("SELECT required_sync_capability FROM _yapstack_outbox ORDER BY client_seq")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// A device that has never synced: `tags` (a cutover table) holds a row, and `t_new` (a
    /// table added after cutover that nobody listed in `GATED_SYNC_TABLES`) had a row before
    /// it was converted, so `crsql_as_crr` backfills it.
    fn post_cutover_db() -> CrsqlDb {
        let db = CrsqlDb::open_in_memory().unwrap();
        db.conn()
            .execute_batch(
                "CREATE TABLE tags(id TEXT NOT NULL PRIMARY KEY, name TEXT NOT NULL DEFAULT ''); \
                 CREATE TABLE t_new(id TEXT NOT NULL PRIMARY KEY, v TEXT NOT NULL DEFAULT ''); \
                 INSERT INTO t_new(id, v) VALUES ('n1', 'before conversion');",
            )
            .unwrap();
        db.conn()
            .query_row("SELECT crsql_as_crr('tags')", [], |_| Ok(()))
            .unwrap();
        db.conn()
            .execute("INSERT INTO tags(id, name) VALUES ('g1', 'work')", [])
            .unwrap();
        db.conn()
            .query_row("SELECT crsql_as_crr('t_new')", [], |_| Ok(()))
            .unwrap();
        db
    }

    /// The desktop's drain loop runs `drain_once` until a stop flag is set, and stopping joins
    /// it. Against a relay that accepts and never answers, each cycle must give up, so the
    /// loop sees the flag and stopping returns.
    #[test]
    fn a_drain_loop_against_a_silent_relay_stops_when_asked() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let quick = crate::transport::Timeouts {
            connect: std::time::Duration::from_millis(500),
            read: std::time::Duration::from_millis(400),
            upload_idle: std::time::Duration::from_millis(400),
        };
        let url = format!("http://{}", crate::transport::timeout_tests::silent_relay());
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let (done, finished) = std::sync::mpsc::channel();
        let (begin, begun) = std::sync::mpsc::channel();
        let flag = std::sync::Arc::clone(&stop);
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let db = post_cutover_db();
            let cipher = f1_cipher();
            let relay = crate::transport::HttpTransport::with_timeouts(url, "t", quick);
            let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);
            let mut cycles = 0;
            while !flag.load(Ordering::SeqCst) {
                let _ = begin.send(());
                let report = runtime
                    .block_on(drain_once(
                        db.conn(),
                        &cipher,
                        &relay,
                        Uuid::from_u128(1),
                        sv,
                        ev,
                    ))
                    .unwrap();
                assert!(
                    matches!(report.push_error, Some(SyncError::Network(_)))
                        || matches!(report.pull_error, Some(SyncError::Network(_))),
                    "{report:?}"
                );
                cycles += 1;
            }
            let _ = done.send(cycles);
        });
        // Asked during the first cycle, however slowly this machine gets there.
        begun
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("the loop never began a cycle");
        stop.store(true, Ordering::SeqCst);
        let cycles = finished
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("the loop never got back to its stop flag");
        assert!(cycles >= 1);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn never_synced_device_holds_rows_of_a_post_cutover_table_until_the_floor_rises() {
        let db = post_cutover_db();
        let me = Uuid::from_u128(1);
        let relay = MockRelay::new();
        relay.set_capability_blockers(vec![blocker("old laptop")]);
        let cipher = f1_cipher();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);

        let report = drain_once(db.conn(), &cipher, &relay, me, sv, ev)
            .await
            .unwrap();

        assert_eq!(
            relay_tables(&relay, &cipher).await,
            vec!["tags".to_string()],
            "no t_new row reaches a relay whose floor is below its level"
        );
        assert_eq!(unacked(db.conn()), vec![2], "the level-0 prefix is acked");
        assert!(
            matches!(&report.push_error, Some(SyncError::CapabilityBlocked { blockers, .. }) if blockers[0].label == "old laptop"),
            "got {:?}",
            report.push_error
        );
        assert!(report.pull_error.is_none(), "the pull still ran");
        assert!(report.relay_capability.is_some());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn captured_levels_cut_batches_and_the_ungated_prefix_acks() {
        let db = post_cutover_db();
        db.conn()
            .execute("INSERT INTO tags(id, name) VALUES ('g2', 'home')", [])
            .unwrap();
        let me = Uuid::from_u128(1);
        let relay = recording_relay();
        let cipher = f1_cipher();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);

        enqueue_local(db.conn(), &cipher, me, sv, ev).unwrap();
        assert_eq!(
            outbox_levels(db.conn()),
            vec![0, 1, 0],
            "capture cuts an entry wherever the level changes, keeping change order"
        );

        push_outbox(db.conn(), me, &relay).await.unwrap();
        assert!(unacked(db.conn()).is_empty());
        assert_eq!(relay.inner.stored_pairs(), vec![(me, 1), (me, 2), (me, 3)]);
        // Exact, so a duplicate gated send would show: the raise comes first (O2), and the
        // gated batch goes once.
        let batches = relay.batches.lock().unwrap().clone();
        assert_eq!(batches, vec![(vec![1], 0), (vec![2], 1), (vec![3], 0)]);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_persisted_floor_never_authorizes_a_gated_push() {
        let conn = outbox_with_levels(&[(1, 1)]);
        let workspace = Uuid::from_u128(9);
        let persisted = SyncCapabilityLevels {
            required_sync_capability: 5,
            requested_sync_capability: 5,
        };
        state::record_relay_capability(&conn, workspace, persisted).unwrap();
        let relay = recording_relay();
        relay.inner.set_capability_blockers(vec![blocker("tablet")]);
        let me = Uuid::from_u128(1);

        let err = push_outbox(&conn, me, &relay).await.unwrap_err();
        assert!(
            matches!(err, SyncError::CapabilityBlocked { .. }),
            "got {err:?}"
        );
        assert!(relay.inner.stored_pairs().is_empty());
        assert_eq!(relay.inner.capability_state().2, 1, "the raise was tried");
        assert_eq!(
            state::relay_capability(&conn, workspace).unwrap(),
            Some(persisted),
            "a refused raise leaves the persisted copy alone"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn restored_outbox_keeps_entry_levels_and_stays_held() {
        let dir = std::env::temp_dir().join(format!("yapstack-restore-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let (live, backup) = (dir.join("live.db"), dir.join("backup.db"));
        {
            let conn = Connection::open(&live).unwrap();
            ensure_outbox_table(&conn).unwrap();
            conn.execute_batch(
                "INSERT INTO _yapstack_outbox (client_seq, ciphertext, schema_version, \
                 engine_version, acked, required_sync_capability) VALUES \
                 (1, x'01', 1, 16003, 0, 0), (2, x'02', 1, 16003, 0, 1);",
            )
            .unwrap();
        }
        std::fs::copy(&live, &backup).unwrap();

        // The restored file opens on a fresh connection: no per-spawn state carries over, and
        // the entry keeps the level it was captured at.
        let conn = Connection::open(&backup).unwrap();
        assert_eq!(outbox_levels(&conn), vec![0, 1]);
        let relay = recording_relay();
        relay
            .inner
            .set_capability_blockers(vec![blocker("old laptop")]);
        let me = Uuid::from_u128(1);
        let err = push_outbox(&conn, me, &relay).await.unwrap_err();
        assert!(
            matches!(err, SyncError::CapabilityBlocked { .. }),
            "got {err:?}"
        );
        assert_eq!(relay.inner.stored_pairs(), vec![(me, 1)]);
        assert_eq!(unacked(&conn), vec![2]);
        // An outbox restored from a build that predates the level column gets DEFAULT 0
        // (`outbox_level_column_is_added_to_an_older_table`). That is sound: such a build
        // only ever converted the cutover tables, so its entries can't hold a gated row.
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_relay_without_the_capability_gate_never_receives_a_gated_batch() {
        // O2: a relay that predates the gate ignores the batch header, so the client must see
        // proof the gate is enforced before it sends anything above level 0.
        let conn = outbox_with_levels(&[(1, 0), (2, 1), (3, 0)]);
        let relay = RecordingRelay {
            inner: MockRelay::new().without_capability_gate(),
            batches: Mutex::new(Vec::new()),
        };
        let me = Uuid::from_u128(1);

        // The "no gate" answer backs off like a refusal, so the notice stays put; forgetting
        // the gate (the relay was unreachable, e.g. restarting for an upgrade) asks again.
        for (cycle, forget_first, asked) in [(1, false, 1), (2, false, 1), (3, true, 2)] {
            if forget_first {
                state::forget_capability_gate(&conn).unwrap();
            }
            let err = push_outbox_with_clock(&conn, me, &relay, &|| 1_000_000 + cycle)
                .await
                .unwrap_err();
            assert!(
                matches!(err, SyncError::CapabilityGateMissing { level: 1 }),
                "got {err:?}"
            );
            assert_eq!(relay.inner.stored_pairs(), vec![(me, 1)]);
            assert_eq!(unacked(&conn), vec![2, 3], "held in client_seq order");
            assert_eq!(relay.inner.capability_state().2, asked, "cycle {cycle}");
        }
        let batches = relay.batches.lock().unwrap().clone();
        assert_eq!(batches, vec![(vec![1], 0)], "no gated batch was ever sent");
        assert!(!state::capability_gate_proven(&conn).unwrap());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn the_gate_proof_is_per_connection_so_a_respawn_proves_it_again() {
        // The proof lives with the drain's connection, like `seq_reconciled`: a respawn (app
        // launch, re-login, account switch, a relay swapped for an older one) starts unproven.
        let dir = std::env::temp_dir().join(format!("yapstack-proof-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sync.db");
        let me = Uuid::from_u128(1);
        let insert = |conn: &Connection, seq: i64| {
            conn.execute(
                "INSERT INTO _yapstack_outbox (client_seq, ciphertext, schema_version, \
                 engine_version, acked, required_sync_capability) VALUES (?1, x'01', 1, 16003, 0, 1)",
                [seq],
            )
            .unwrap();
        };
        {
            let conn = Connection::open(&path).unwrap();
            ensure_outbox_table(&conn).unwrap();
            insert(&conn, 1);
            let gated = recording_relay();
            push_outbox(&conn, me, &gated).await.unwrap();
            assert_eq!(gated.inner.stored_pairs(), vec![(me, 1)]);
            assert!(state::capability_gate_proven(&conn).unwrap());
        }
        let conn = Connection::open(&path).unwrap();
        assert!(!state::capability_gate_proven(&conn).unwrap());
        insert(&conn, 2);
        let older = MockRelay::new().without_capability_gate();
        let err = push_outbox(&conn, me, &older).await.unwrap_err();
        assert!(
            matches!(err, SyncError::CapabilityGateMissing { .. }),
            "got {err:?}"
        );
        assert!(older.stored_pairs().is_empty());
        assert_eq!(unacked(&conn), vec![2]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_refused_pull_proves_the_gate() {
        let db = CrsqlDb::open_in_memory().unwrap();
        make_kv(&db);
        let refusing = Faulty {
            pull_err: Some(Box::new(|| SyncError::UpdateRequired {
                level: 1,
                required: 2,
                requested: 2,
            })),
            ..Faulty::new(Arc::new(MockRelay::new()))
        };
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);
        let report = drain_once(
            db.conn(),
            &f1_cipher(),
            &refusing,
            Uuid::from_u128(1),
            sv,
            ev,
        )
        .await
        .unwrap();
        assert!(matches!(
            report.pull_error,
            Some(SyncError::UpdateRequired { .. })
        ));
        assert!(state::capability_gate_proven(db.conn()).unwrap());
    }

    /// Push with the clock stopped at `t`.
    async fn push_at<T: SyncTransport + ?Sized>(
        conn: &Connection,
        me: Uuid,
        relay: &T,
        t: i64,
    ) -> Result<(usize, Option<i64>), SyncError> {
        push_outbox_with_clock(conn, me, relay, &move || t).await
    }

    fn levels(required: i32, requested: i32) -> SyncCapabilityLevels {
        SyncCapabilityLevels {
            required_sync_capability: required,
            requested_sync_capability: requested,
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_blocked_raise_backs_off_until_the_relay_or_the_roster_changes() {
        // O3 (amended): after a refused raise the client asks again after 60 s, doubling to
        // 15 min, and pushes nothing meanwhile. A reset (every blocker gone from the roster, a
        // device removed here) or a change in the relay's levels starts over.
        const S: i64 = 1_000;
        let conn = outbox_with_levels(&[(1, 1)]);
        let relay = recording_relay();
        relay
            .inner
            .set_capability_blockers(vec![blocker("old laptop")]);
        let me = Uuid::from_u128(1);
        let raises = || relay.inner.capability_state().2;
        let sent = || relay.batches.lock().unwrap().len();
        let held = |r: Result<(usize, Option<i64>), SyncError>| match r {
            Err(SyncError::CapabilityBlocked { level: 1, blockers }) => {
                assert_eq!(blockers[0].label, "old laptop");
            }
            other => panic!("expected a held push, got {other:?}"),
        };

        let mut t = 1_000_000 * S;
        held(push_at(&conn, me, &relay, t).await);
        assert_eq!(raises(), 1);
        held(push_at(&conn, me, &relay, t + 59 * S).await);
        assert_eq!(
            (raises(), sent()),
            (1, 0),
            "the cached refusal holds without asking"
        );

        // Each refusal doubles the wait: 60 s, 120, 240, 480, then 900 s (15 min) for good.
        for (wait, expected_raises) in [(60, 2), (120, 3), (240, 4), (480, 5), (900, 6), (900, 7)] {
            held(push_at(&conn, me, &relay, t + (wait - 1) * S).await);
            assert_eq!(
                raises(),
                expected_raises - 1,
                "still backing off before {wait} s"
            );
            t += wait * S;
            let before = sent();
            held(push_at(&conn, me, &relay, t).await);
            assert_eq!(raises(), expected_raises, "asks again after {wait} s");
            assert_eq!(sent(), before + 1, "the retry re-offers the batch first");
        }

        state::clear_raise_backoff(&conn).unwrap();
        held(push_at(&conn, me, &relay, t + S).await);
        assert_eq!(raises(), 8, "a reset starts over");

        state::note_relay_capability(&conn, levels(0, 1)).unwrap();
        held(push_at(&conn, me, &relay, t + 2 * S).await);
        assert_eq!(raises(), 8, "unchanged relay levels keep the backoff");
        state::note_relay_capability(&conn, levels(0, 2)).unwrap();
        held(push_at(&conn, me, &relay, t + 3 * S).await);
        assert_eq!(raises(), 9, "a changed requested level starts over");
        state::note_relay_capability(&conn, levels(0, 2)).unwrap();
        state::note_relay_capability(&conn, levels(2, 2)).unwrap();
        held(push_at(&conn, me, &relay, t + 4 * S).await);
        assert_eq!(
            raises(),
            10,
            "the floor reaching the refused level starts over (the relay still decides)"
        );

        relay.inner.set_capability_blockers(Vec::new());
        state::clear_raise_backoff(&conn).unwrap();
        push_at(&conn, me, &relay, t + 5 * S).await.unwrap();
        assert_eq!(relay.inner.stored_pairs(), vec![(me, 1)]);
        assert_eq!(relay.inner.capability_state().0, 1);

        // Refused at level 2: the floor moving 0 → 1 stays below the refused level, yet a
        // changed `required` still starts over.
        let conn = outbox_with_levels(&[(1, 2)]);
        let relay = recording_relay();
        relay
            .inner
            .set_capability_blockers(vec![blocker("old laptop")]);
        let raises = || relay.inner.capability_state().2;
        assert!(push_at(&conn, me, &relay, t).await.is_err());
        state::note_relay_capability(&conn, levels(0, 2)).unwrap();
        assert!(push_at(&conn, me, &relay, t + S).await.is_err());
        assert_eq!(raises(), 1, "unchanged levels keep the backoff");
        state::note_relay_capability(&conn, levels(1, 2)).unwrap();
        assert!(push_at(&conn, me, &relay, t + 2 * S).await.is_err());
        assert_eq!(raises(), 2, "a changed required level starts over");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_cycle_that_pulls_peer_changes_keeps_the_backoff() {
        // O3 as amended: activity on the relay (what an SSE wake signals) resets nothing. A
        // cycle that merges a peer's changes, with the relay's levels unchanged, still holds.
        let a = CrsqlDb::open_in_memory().unwrap();
        let b = post_cutover_db();
        a.conn()
            .execute_batch(
                "CREATE TABLE tags(id TEXT NOT NULL PRIMARY KEY, name TEXT NOT NULL DEFAULT ''); \
                 SELECT crsql_as_crr('tags');",
            )
            .unwrap();
        let relay = MockRelay::new();
        relay.set_capability_blockers(vec![blocker("old laptop")]);
        let cipher = f1_cipher();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);
        let me = Uuid::from_u128(1);

        let first = drain_once(b.conn(), &cipher, &relay, me, sv, ev)
            .await
            .unwrap();
        assert!(matches!(
            first.push_error,
            Some(SyncError::CapabilityBlocked { .. })
        ));
        a.conn()
            .execute("INSERT INTO tags(id, name) VALUES ('g9', 'peer')", [])
            .unwrap();
        let ca = state::client_id(a.conn()).unwrap();
        drain_once(a.conn(), &cipher, &relay, ca, sv, ev)
            .await
            .unwrap();
        let raised = relay.capability_state().2;

        let woken = drain_once(b.conn(), &cipher, &relay, me, sv, ev)
            .await
            .unwrap();
        assert!(woken.applied > 0, "the cycle merged the peer's change");
        assert!(matches!(
            woken.push_error,
            Some(SyncError::CapabilityBlocked { .. })
        ));
        assert_eq!(relay.capability_state().2, raised, "no new raise");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn the_backoff_runs_from_when_the_refusal_arrived() {
        // A slow raise: the clock reads t0 when the push starts and t0 + 30 s once the refusal
        // is back. The wait counts from the refusal, so it still holds at t0 + 70 s.
        const S: i64 = 1_000;
        let t0 = 1_000_000 * S;
        let conn = outbox_with_levels(&[(1, 1)]);
        let relay = recording_relay();
        relay
            .inner
            .set_capability_blockers(vec![blocker("old laptop")]);
        let reads = std::cell::Cell::new(0);
        let clock = || {
            reads.set(reads.get() + 1);
            if reads.get() == 1 {
                t0
            } else {
                t0 + 30 * S
            }
        };
        let err = push_outbox_with_clock(&conn, Uuid::from_u128(1), &relay, &clock)
            .await
            .unwrap_err();
        assert!(matches!(err, SyncError::CapabilityBlocked { .. }));
        assert!(state::raise_backoff(&conn, t0 + 70 * S).unwrap().is_some());
        assert!(state::raise_backoff(&conn, t0 + 90 * S).unwrap().is_none());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_batch_below_the_refused_level_is_not_held_by_the_cached_refusal() {
        let conn = outbox_with_levels(&[(1, 1)]);
        let refused = state::RefusedRaise {
            level: 2,
            refusal: state::RaiseRefusal::Blocked(vec![blocker("old laptop")]),
        };
        state::record_refused_raise(&conn, &refused, 1_000).unwrap();
        let relay = recording_relay();
        let me = Uuid::from_u128(1);
        push_at(&conn, me, &relay, 2_000).await.unwrap();
        assert_eq!(relay.inner.stored_pairs(), vec![(me, 1)]);
    }

    /// A relay that accepts a raise yet reports a floor below it.
    struct LowRaise(MockRelay);

    #[async_trait]
    impl SyncTransport for LowRaise {
        async fn push(&self, req: PushRequest) -> Result<PushResponse, SyncError> {
            self.0.push(req).await
        }
        async fn push_batch(&self, r: PushRequest, level: i32) -> Result<PushResponse, SyncError> {
            self.0.push_batch(r, level).await
        }
        async fn pull(&self, since: i64, limit: i64) -> Result<PullResponse, SyncError> {
            self.0.pull(since, limit).await
        }
        async fn completeness(&self) -> Result<CompletenessResponse, SyncError> {
            self.0.completeness().await
        }
        async fn raise_sync_capability(
            &self,
            _level: i32,
        ) -> Result<SyncCapabilityLevels, SyncError> {
            Ok(SyncCapabilityLevels::default())
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn an_accepted_raise_that_leaves_the_floor_below_proves_nothing() {
        let conn = outbox_with_levels(&[(1, 1)]);
        let relay = LowRaise(MockRelay::new().without_capability_gate());
        let err = push_at(&conn, Uuid::from_u128(1), &relay, 1_000)
            .await
            .unwrap_err();
        assert!(
            matches!(err, SyncError::CapabilityGateMissing { level: 1 }),
            "got {err:?}"
        );
        assert!(relay.0.stored_pairs().is_empty());
        assert!(!state::capability_gate_proven(&conn).unwrap());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn an_unreachable_relay_forgets_the_gate_proof() {
        let db = CrsqlDb::open_in_memory().unwrap();
        make_kv(&db);
        state::mark_capability_gate_proven(db.conn()).unwrap();
        let unreachable = Faulty {
            pull_err: Some(Box::new(|| SyncError::Network("down (test)".into()))),
            ..Faulty::new(Arc::new(MockRelay::new()))
        };
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);
        drain_once(
            db.conn(),
            &f1_cipher(),
            &unreachable,
            Uuid::from_u128(1),
            sv,
            ev,
        )
        .await
        .unwrap();
        assert!(!state::capability_gate_proven(db.conn()).unwrap());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_pull_showing_the_floor_raised_ends_the_backoff() {
        // A peer's raise moves only `required`: the next pull ends this device's backoff.
        let db = CrsqlDb::open_in_memory().unwrap();
        make_kv(&db);
        let refused = state::RefusedRaise {
            level: 1,
            refusal: state::RaiseRefusal::Blocked(vec![blocker("old laptop")]),
        };
        state::record_refused_raise(db.conn(), &refused, unix_now_ms()).unwrap();
        let relay = MockRelay::new();
        relay.set_capability_floor(1);
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);
        drain_once(db.conn(), &f1_cipher(), &relay, Uuid::from_u128(1), sv, ev)
            .await
            .unwrap();
        assert!(state::raise_backoff(db.conn(), unix_now_ms())
            .unwrap()
            .is_none());
    }

    #[test]
    fn cutover_order_puts_post_cutover_tables_last_so_the_level0_history_ships() {
        // `crr_migrate` converts in `SYNC_TABLES` order and `crsql_as_crr` backfills a table's
        // existing rows at the next db_version, so a post-cutover table (appended to
        // `SYNC_TABLES`) is captured after every cutover table, even when its rows were written
        // first. The level-0 history then forms its own leading entries that ship while the
        // gated tail is held.
        let db = CrsqlDb::open_in_memory().unwrap();
        db.conn()
            .execute_batch(
                "CREATE TABLE t_new(id TEXT NOT NULL PRIMARY KEY, v TEXT); \
                 INSERT INTO t_new VALUES ('n1', 'written first'); \
                 CREATE TABLE tags(id TEXT PRIMARY KEY, name TEXT); \
                 INSERT INTO tags VALUES ('g1', 'work');",
            )
            .unwrap();
        crate::schema::crr_migrate(db.conn()).unwrap();
        db.conn()
            .query_row("SELECT crsql_as_crr('t_new')", [], |_| Ok(()))
            .unwrap();
        let me = Uuid::from_u128(1);
        let cipher = f1_cipher();
        enqueue_local(
            db.conn(),
            &cipher,
            me,
            SYNC_SCHEMA_VERSION as i32,
            CRSQLITE_ENGINE_VERSION as i32,
        )
        .unwrap();
        assert_eq!(outbox_levels(db.conn()), vec![0, 1]);
        let tables: Vec<String> = captured_rows(db.conn(), &cipher, me)
            .into_iter()
            .map(|r| r.table)
            .collect();
        let first_t_new = tables.iter().position(|t| t == "t_new").unwrap();
        assert!(tables[..first_t_new].iter().all(|t| t == "tags"));
        assert!(tables[first_t_new..].iter().all(|t| t == "t_new"));
    }

    #[test]
    fn outbox_level_column_is_added_to_an_older_table() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE _yapstack_outbox (client_seq INTEGER PRIMARY KEY, \
             ciphertext BLOB NOT NULL, schema_version INTEGER NOT NULL, \
             engine_version INTEGER NOT NULL, acked INTEGER NOT NULL DEFAULT 0, \
             changeset_seq INTEGER, created_at TEXT NOT NULL DEFAULT (datetime('now'))); \
             INSERT INTO _yapstack_outbox (client_seq, ciphertext, schema_version, \
             engine_version) VALUES (1, x'00', 1, 16003);",
        )
        .unwrap();
        ensure_outbox_table(&conn).unwrap();
        ensure_outbox_table(&conn).unwrap();
        let level: i32 = conn
            .query_row(
                "SELECT required_sync_capability FROM _yapstack_outbox WHERE client_seq = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(level, 0, "entries captured by older builds are level 0");
    }

    /// A transport that ASSERTS every push obeys the wire limits and records each
    /// request's `(entries, raw_bytes, base64_bytes)` so tests can prove batching.
    #[derive(Default)]
    struct LimitAssertingTransport {
        requests: Mutex<Vec<(usize, usize, usize)>>,
        next_seq: Mutex<i64>,
    }

    #[async_trait]
    impl SyncTransport for LimitAssertingTransport {
        async fn push(&self, req: PushRequest) -> Result<PushResponse, SyncError> {
            let n = req.changes.len();
            assert!(n >= 1, "no empty requests");
            assert!(
                n <= MAX_PUSH_CHANGES,
                "entry count {n} exceeds MAX_PUSH_CHANGES"
            );
            let mut raw = 0usize;
            let mut b64 = 0usize;
            let mut acks = Vec::with_capacity(n);
            let mut seq = self.next_seq.lock().unwrap();
            for c in &req.changes {
                raw += B64.decode(c.ciphertext.as_bytes()).unwrap().len();
                b64 += c.ciphertext.len();
                *seq += 1;
                acks.push(PushAck {
                    client_id: c.client_id,
                    client_seq: c.client_seq,
                    changeset_seq: *seq,
                    deduplicated: false,
                });
            }
            assert!(
                raw <= MAX_PUSH_BYTES,
                "raw bytes {raw} exceeds MAX_PUSH_BYTES"
            );
            assert!(
                b64 <= PUSH_WIRE_BUDGET,
                "base64 body {b64} exceeds PUSH_WIRE_BUDGET"
            );
            self.requests.lock().unwrap().push((n, raw, b64));
            Ok(PushResponse {
                acks,
                max_changeset_seq: *seq,
            })
        }
        async fn pull(&self, _since: i64, _limit: i64) -> Result<PullResponse, SyncError> {
            Ok(PullResponse::default())
        }
        async fn completeness(&self) -> Result<CompletenessResponse, SyncError> {
            Ok(CompletenessResponse::default())
        }
    }

    /// A plain (no-CRR) in-memory DB with an `_yapstack_outbox` pre-seeded with the given
    /// opaque blobs. `push_outbox` touches only that table + the transport.
    fn seed_outbox(blobs: &[Vec<u8>]) -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        ensure_outbox_table(&conn).unwrap();
        for (i, blob) in blobs.iter().enumerate() {
            conn.execute(
                "INSERT INTO _yapstack_outbox \
                 (client_seq, ciphertext, schema_version, engine_version, acked) \
                 VALUES (?1,?2,1,16003,0)",
                rusqlite::params![(i as i64) + 1, blob],
            )
            .unwrap();
        }
        conn
    }

    #[tokio::test(flavor = "current_thread")]
    async fn push_splits_by_byte_budget_never_exceeding_limits() {
        // Six ~700 KiB entries: base64 ~933 KiB each, so only ONE fits per request.
        let blobs: Vec<Vec<u8>> = (0..6).map(|i| vec![i as u8; 700 * 1024]).collect();
        let conn = seed_outbox(&blobs);
        let t = LimitAssertingTransport::default();
        let (acked, server_max) = push_outbox(&conn, Uuid::from_u128(1), &t).await.unwrap();
        assert_eq!(acked, 6, "all entries acked in one drain");
        assert_eq!(
            server_max,
            Some(6),
            "push discloses the tenant tip after the batch"
        );
        let reqs = t.requests.lock().unwrap();
        assert_eq!(reqs.len(), 6, "one large entry per request");
        assert!(reqs.iter().all(|(n, _, _)| *n == 1));
        let unacked: i64 = conn
            .query_row(
                "SELECT count(*) FROM _yapstack_outbox WHERE acked=0",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(unacked, 0, "outbox fully drained");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn push_caps_entry_count_at_max_push_changes() {
        // 2500 tiny entries → 1000 + 1000 + 500 across three requests.
        let blobs: Vec<Vec<u8>> = (0..2500).map(|_| vec![0u8; 8]).collect();
        let conn = seed_outbox(&blobs);
        let t = LimitAssertingTransport::default();
        let (acked, _) = push_outbox(&conn, Uuid::from_u128(2), &t).await.unwrap();
        assert_eq!(acked, 2500);
        let reqs = t.requests.lock().unwrap();
        assert_eq!(reqs.len(), 3);
        assert_eq!((reqs[0].0, reqs[1].0, reqs[2].0), (1000, 1000, 500));
    }

    /// Takes `left` more pushes, then answers as for an access token that ran out.
    struct RunsOutAfter {
        relay: LimitAssertingTransport,
        left: std::sync::atomic::AtomicUsize,
    }

    #[async_trait]
    impl SyncTransport for RunsOutAfter {
        async fn push(&self, req: PushRequest) -> Result<PushResponse, SyncError> {
            use std::sync::atomic::Ordering::SeqCst;
            if self.left.load(SeqCst) == 0 {
                return Err(SyncError::Unauthorized);
            }
            self.left.fetch_sub(1, SeqCst);
            self.relay.push(req).await
        }
        async fn pull(&self, _since: i64, _limit: i64) -> Result<PullResponse, SyncError> {
            Err(SyncError::Unauthorized)
        }
        async fn completeness(&self) -> Result<CompletenessResponse, SyncError> {
            Ok(CompletenessResponse::default())
        }
    }

    /// The batches the relay took count although a later one failed, whatever the app writes
    /// meanwhile; and with none taken nothing counts.
    #[tokio::test(flavor = "current_thread")]
    async fn a_push_that_fails_part_way_reports_what_went_up() {
        for (batches, pushed, tip) in [(2, 2, Some(2)), (0, 0, None)] {
            let conn = seed_outbox(&vec![vec![1u8; 700 * 1024]; 5]);
            let t = RunsOutAfter {
                relay: LimitAssertingTransport::default(),
                left: batches.into(),
            };
            let mut report = DrainReport::default();
            let mut added = 100;
            let result = push_outbox_reporting(
                &conn,
                Uuid::from_u128(1),
                &t,
                &unix_now_ms,
                &mut report,
                &mut |_| {
                    for _ in 0..3 {
                        added += 1;
                        conn.execute(
                            "INSERT INTO _yapstack_outbox \
                             (client_seq, ciphertext, schema_version, engine_version, acked) \
                             VALUES (?1,zeroblob(716800),1,16003,0)",
                            [added],
                        )
                        .unwrap();
                    }
                },
            )
            .await;
            assert!(matches!(result, Err(SyncError::Unauthorized)));
            assert_eq!((report.pushed, report.server_max), (pushed, tip));
            assert!(
                pending(&conn).unwrap().entries > 5,
                "more waits than before"
            );
        }
    }

    /// A multi-batch push reports the backlog before each batch goes up, so the caller can
    /// show it as in flight while it runs; an empty outbox reports nothing.
    #[tokio::test(flavor = "current_thread")]
    async fn push_reports_the_backlog_before_each_batch() {
        let blobs: Vec<Vec<u8>> = (0..2500).map(|_| vec![0u8; 8]).collect();
        let conn = seed_outbox(&blobs);
        let t = LimitAssertingTransport::default();
        let mut seen = Vec::new();
        push_outbox_reporting(
            &conn,
            Uuid::from_u128(2),
            &t,
            &unix_now_ms,
            &mut DrainReport::default(),
            &mut |p| seen.push(p),
        )
        .await
        .unwrap();
        let entries: Vec<u64> = seen
            .iter()
            .map(|p| match p {
                Progress::Pushing { entries, bytes } => {
                    assert_eq!(*bytes, entries * 8);
                    *entries
                }
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(entries, [2500, 1500, 500]);

        seen.clear();
        push_outbox_reporting(
            &conn,
            Uuid::from_u128(2),
            &t,
            &unix_now_ms,
            &mut DrainReport::default(),
            &mut |p| seen.push(p),
        )
        .await
        .unwrap();
        assert!(seen.is_empty(), "nothing to push, nothing reported");
    }

    #[test]
    fn pending_counts_and_sums_only_unacked_entries() {
        // Insert five entries of known ciphertext lengths, ack two, and assert the
        // pending() view reports exactly the unacked count AND the unacked byte sum
        // (acked entries excluded from both). This is the progress read the desktop
        // surfaces as "N items / X MiB remaining".
        let lens = [10usize, 20, 30, 40, 50];
        let blobs: Vec<Vec<u8>> = lens.iter().map(|&n| vec![0u8; n]).collect();
        let conn = seed_outbox(&blobs);

        // Fresh outbox: everything is unacked.
        let all = pending(&conn).unwrap();
        assert_eq!(all.entries, 5);
        assert_eq!(all.bytes, lens.iter().sum::<usize>() as u64); // 150

        // Ack the first two (client_seq 1 and 2, lengths 10 + 20).
        conn.execute(
            "UPDATE _yapstack_outbox SET acked=1 WHERE client_seq IN (1, 2)",
            [],
        )
        .unwrap();
        let after = pending(&conn).unwrap();
        assert_eq!(after.entries, 3, "only the three unacked entries remain");
        assert_eq!(
            after.bytes,
            (30 + 40 + 50) as u64,
            "sum excludes acked bytes"
        );

        // Ack the rest → fully drained reads as zero.
        conn.execute("UPDATE _yapstack_outbox SET acked=1", [])
            .unwrap();
        let drained = pending(&conn).unwrap();
        assert_eq!(drained, OutboxPending::default());
    }

    #[test]
    fn pending_on_empty_outbox_is_zero() {
        // A call before any capture must ensure the table and return {0,0}, never error.
        let conn = Connection::open_in_memory().unwrap();
        assert_eq!(pending(&conn).unwrap(), OutboxPending::default());
    }

    #[test]
    fn row_encoded_size_mirrors_the_codec_exactly() {
        // The capture byte budget is only safe if per-row size matches the real codec.
        let rows = vec![
            ChangeRow {
                table: "kv".into(),
                pk: vec![1, 2, 3],
                cid: "v".into(),
                val: Value::Text("héllo 世界".into()),
                col_version: 4,
                db_version: 9,
                site_id: Some(vec![9u8; 16]),
                cl: 1,
                seq: 0,
            },
            ChangeRow {
                table: "notes".into(),
                pk: vec![4, 5],
                cid: "-1".into(),
                val: Value::Blob(vec![7u8; 100]),
                col_version: 1,
                db_version: 9,
                site_id: None,
                cl: 1,
                seq: 1,
            },
        ];
        let est: usize = 4 + rows.iter().map(row_encoded_size).sum::<usize>();
        let actual = Changeset { rows }.encode().len();
        assert_eq!(
            est, actual,
            "row_encoded_size must mirror the codec exactly"
        );
    }

    // ----- F1: push and pull are decoupled within one drain cycle -----

    use crate::transport::MockRelay;
    use crate::{CrsqlDb, CRSQLITE_ENGINE_VERSION, SYNC_SCHEMA_VERSION};
    use std::sync::Arc;

    const F1_TENANT: Uuid = Uuid::from_u128(0x2222_3333_4444_5555_6666_7777_8888_9999);
    const F1_VAULT: [u8; 32] = [11u8; 32];

    fn f1_cipher() -> ChangesetCipher {
        ChangesetCipher::new(
            F1_VAULT,
            0,
            F1_TENANT,
            SYNC_SCHEMA_VERSION,
            CRSQLITE_ENGINE_VERSION,
        )
    }

    fn make_kv(db: &CrsqlDb) {
        db.conn()
            .execute_batch(
                "CREATE TABLE kv(id TEXT NOT NULL PRIMARY KEY, v TEXT NOT NULL DEFAULT '');",
            )
            .unwrap();
        db.conn()
            .query_row("SELECT crsql_as_crr('kv')", [], |_| Ok(()))
            .unwrap();
    }

    /// Wraps a real [`MockRelay`] and injects ONE declared fault; every other call delegates.
    /// Implements only the three required methods, so the snapshot and audio seams keep the
    /// trait's unsupported defaults rather than reaching the inner relay — no outbox test may
    /// silently start exercising a path it does not name.
    struct Faulty {
        inner: Arc<MockRelay>,
        push_err: Option<FaultFn>,
        pull_err: Option<FaultFn>,
        pull_mutate: Option<PullMutateFn>,
        completeness_fail_remaining: std::sync::atomic::AtomicUsize,
    }
    type FaultFn = Box<dyn Fn() -> SyncError + Send + Sync>;
    type PullMutateFn = Box<dyn Fn(&mut PullResponse) + Send + Sync>;

    impl Faulty {
        fn new(inner: Arc<MockRelay>) -> Self {
            Self {
                inner,
                push_err: None,
                pull_err: None,
                pull_mutate: None,
                completeness_fail_remaining: std::sync::atomic::AtomicUsize::new(0),
            }
        }

        /// ALWAYS fail push — proves F1's "a push failure never prevents the pull".
        fn failing_push(mut self) -> Self {
            self.push_err = Some(Box::new(|| SyncError::Transport("push boom (test)".into())));
            self
        }

        /// ALWAYS fail pull — proves F1's "a pull failure never masks push success".
        fn failing_pull(mut self) -> Self {
            self.pull_err = Some(Box::new(|| SyncError::Transport("pull boom (test)".into())));
            self
        }

        /// On pull, replace the ciphertext of the changeset at `seq` with a value that cannot
        /// be base64-decoded — modelling a peer write this device cannot decrypt/decode. Every
        /// genuine changeset passes through untouched.
        fn corrupt_seq(mut self, seq: i64) -> Self {
            self.pull_mutate = Some(Box::new(move |resp: &mut PullResponse| {
                for c in &mut resp.changes {
                    if c.changeset_seq == seq {
                        c.ciphertext = "!!! not base64 !!!".to_string();
                    }
                }
            }));
            self
        }

        /// Fail `completeness` the next `n` times (then delegate), so a test can drive G1 to
        /// DEFER (completeness unreachable at drain start) yet let G2's later reconcile
        /// succeed. Typed [`SyncError::Network`] — the unreachable-relay classification lane
        /// the desktop keys `DrainHealth::Unreachable` off, distinct from `Transport`.
        fn completeness_down(mut self, n: usize) -> Self {
            self.completeness_fail_remaining = std::sync::atomic::AtomicUsize::new(n);
            self
        }
    }

    #[async_trait]
    impl SyncTransport for Faulty {
        async fn push(&self, r: PushRequest) -> Result<PushResponse, SyncError> {
            self.push_batch(r, 0).await
        }
        async fn push_batch(&self, r: PushRequest, level: i32) -> Result<PushResponse, SyncError> {
            match &self.push_err {
                Some(err) => Err(err()),
                None => self.inner.push_batch(r, level).await,
            }
        }
        async fn raise_sync_capability(
            &self,
            level: i32,
        ) -> Result<SyncCapabilityLevels, SyncError> {
            self.inner.raise_sync_capability(level).await
        }
        async fn pull(&self, since: i64, limit: i64) -> Result<PullResponse, SyncError> {
            if let Some(err) = &self.pull_err {
                return Err(err());
            }
            let mut resp = self.inner.pull(since, limit).await?;
            if let Some(mutate) = &self.pull_mutate {
                mutate(&mut resp);
            }
            Ok(resp)
        }
        async fn completeness(&self) -> Result<CompletenessResponse, SyncError> {
            use std::sync::atomic::Ordering;
            if self
                .completeness_fail_remaining
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                    if n > 0 {
                        Some(n - 1)
                    } else {
                        None
                    }
                })
                .is_ok()
            {
                return Err(SyncError::Network("completeness down (test)".into()));
            }
            self.inner.completeness().await
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn push_fails_pull_proceeds() {
        // F1: with a transport whose push always errors but whose pull returns changesets,
        // one cycle STILL applies the pulled changes and advances the watermark — and the
        // push error is preserved on the report rather than aborting the cycle.
        let a = CrsqlDb::open_in_memory().unwrap();
        let b = CrsqlDb::open_in_memory().unwrap();
        make_kv(&a);
        make_kv(&b);
        let ca = state::client_id(a.conn()).unwrap();
        let cb = state::client_id(b.conn()).unwrap();
        let relay = Arc::new(MockRelay::new());
        let cipher = f1_cipher();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);

        // A publishes k1 to the relay through a healthy drain.
        a.conn()
            .execute("INSERT INTO kv(id,v) VALUES('k1','A-val')", [])
            .unwrap();
        drain_once(a.conn(), &cipher, relay.as_ref(), ca, sv, ev)
            .await
            .unwrap();

        // B has a local write (so the push half has real work to fail on), then drains
        // through the push-failing transport.
        b.conn()
            .execute("INSERT INTO kv(id,v) VALUES('k2','B-val')", [])
            .unwrap();
        let failing = Faulty::new(relay.clone()).failing_push();
        let report = drain_once(b.conn(), &cipher, &failing, cb, sv, ev)
            .await
            .unwrap();

        // Push failed and is reported; pull was clean and made progress.
        assert!(
            report.push_error.is_some(),
            "push error preserved on the report"
        );
        assert!(report.pull_error.is_none(), "pull was clean");
        assert_eq!(report.pushed, 0, "nothing acked (push errored)");
        assert!(
            report.applied > 0,
            "A's change applied despite the push failure"
        );
        let bk1: String = b
            .conn()
            .query_row("SELECT v FROM kv WHERE id='k1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(bk1, "A-val", "the pulled change merged");
        assert!(
            state::pull_watermark(b.conn()).unwrap() > 0,
            "watermark advanced after the successful merge"
        );
        // B's local k2 never reached the relay (push failed): it still holds only A's entry.
        assert_eq!(relay.completeness().await.unwrap().count, 1);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn pull_fails_push_proceeds() {
        // F1 (inverse): with a transport whose pull always errors, the push half STILL
        // uploads local writes — the pull error is preserved rather than masking the push.
        let b = CrsqlDb::open_in_memory().unwrap();
        make_kv(&b);
        let cb = state::client_id(b.conn()).unwrap();
        let relay = Arc::new(MockRelay::new());
        let cipher = f1_cipher();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);

        b.conn()
            .execute("INSERT INTO kv(id,v) VALUES('k9','B-only')", [])
            .unwrap();
        let failing = Faulty::new(relay.clone()).failing_pull();
        let report = drain_once(b.conn(), &cipher, &failing, cb, sv, ev)
            .await
            .unwrap();

        // Push succeeded and is credited; pull failed and is reported.
        assert!(
            report.pull_error.is_some(),
            "pull error preserved on the report"
        );
        assert!(report.push_error.is_none(), "push was clean");
        assert_eq!(
            report.pushed, 1,
            "the local write was pushed despite the pull failure"
        );
        // B's change is durably on the relay.
        assert_eq!(relay.completeness().await.unwrap().count, 1);
    }

    // ----- R12: a fully-acked outbox is NOT "up to date" while the pull is behind -----

    #[tokio::test(flavor = "current_thread")]
    async fn full_outbox_ack_is_not_up_to_date_while_pull_behind() {
        // The R12 bug: "up to date" was declared whenever the OUTBOX drained, ignoring the
        // PULL backlog. The report exposes `server_max` (the tip this cycle disclosed) and
        // `pull_watermark` so the caller can gate honestly: a cycle that fully acks the outbox
        // while the pull has NOT reached the relay tip is behind by a POSITIVE shortfall (NOT
        // up to date); only once the watermark reaches the tip does it read caught up (0).
        let a = CrsqlDb::open_in_memory().unwrap();
        let b = CrsqlDb::open_in_memory().unwrap();
        make_kv(&a);
        make_kv(&b);
        let ca = state::client_id(a.conn()).unwrap();
        let cb = state::client_id(b.conn()).unwrap();
        let relay = Arc::new(MockRelay::new());
        let cipher = f1_cipher();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);

        // A publishes three keys → the relay tip advances to 3.
        for i in 0..3 {
            a.conn()
                .execute(&format!("INSERT INTO kv(id,v) VALUES('a{i}','v{i}')"), [])
                .unwrap();
            drain_once(a.conn(), &cipher, relay.as_ref(), ca, sv, ev)
                .await
                .unwrap();
        }
        assert_eq!(relay.completeness().await.unwrap().max_changeset_seq, 3);

        // B pushes ONE local write (fully acked) but its PULL fails this cycle: the outbox
        // empties, yet B is still behind A's changesets. The push disclosed the tenant tip,
        // so the shortfall is POSITIVE and honest — never "up to date".
        b.conn()
            .execute("INSERT INTO kv(id,v) VALUES('b0','x')", [])
            .unwrap();
        let failing = Faulty::new(relay.clone()).failing_pull();
        let behind_report = drain_once(b.conn(), &cipher, &failing, cb, sv, ev)
            .await
            .unwrap();
        assert_eq!(behind_report.pushed, 1, "B's local write was fully acked");
        assert!(
            behind_report.pull_error.is_some(),
            "the pull failed this cycle"
        );
        assert_eq!(
            behind_report.server_max,
            Some(4),
            "the push disclosed the tenant tip (A's 3 + B's own entry)"
        );
        let behind = behind_report
            .server_max
            .map(|m| (m - behind_report.pull_watermark).max(0))
            .expect("push disclosed the tenant tip");
        assert!(
            behind > 0,
            "an empty outbox with an un-caught-up pull is NOT up to date (behind={behind})"
        );

        // A clean drain: B pulls A's changesets and reaches the relay tip → caught up.
        let caught_up = drain_once(b.conn(), &cipher, relay.as_ref(), cb, sv, ev)
            .await
            .unwrap();
        assert!(
            caught_up.first_transport_error().is_none(),
            "the catch-up cycle was clean"
        );
        assert_eq!(
            caught_up.pull_watermark, 4,
            "the catch-up cycle drained to the relay tip"
        );
        assert_eq!(
            caught_up
                .server_max
                .map(|m| (m - caught_up.pull_watermark).max(0)),
            Some(0),
            "up to date ONLY once the watermark reached the relay tip"
        );
        // Sanity: B actually merged A's rows.
        let av: String = b
            .conn()
            .query_row("SELECT v FROM kv WHERE id='a2'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(av, "v2");
    }

    // ----- R5: honest crypto accounting — a crypto skip stops the pull, never lies -----

    /// Publish three distinct changesets from `a` through a healthy `relay` → dense seq 1,2,3.
    async fn publish_three(a: &CrsqlDb, relay: &MockRelay, cipher: &ChangesetCipher, ca: Uuid) {
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);
        for (k, v) in [("k1", "v1"), ("k2", "v2"), ("k3", "v3")] {
            a.conn()
                .execute(
                    "INSERT INTO kv(id,v) VALUES(?1,?2)",
                    rusqlite::params![k, v],
                )
                .unwrap();
            drain_once(a.conn(), cipher, relay, ca, sv, ev)
                .await
                .unwrap();
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn pull_quarantines_and_advances_past_crypto_failure() {
        // Item 1: three changesets where changeset #2 cannot be decoded. The pull must merge #1,
        // QUARANTINE #2 durably, ADVANCE past it, and STILL merge the later #3 — the watermark
        // reaches the relay tip (3) so the device is honestly caught up, WITH one unreadable
        // changeset surfaced as a persistent warning (crypto_quarantine_pending == 1). No
        // pull_error rides back (advance, not halt), and a genuinely-corrupt (garbage-base64)
        // changeset stays quarantined across a retry — the durable tamper/corruption signal.
        let a = CrsqlDb::open_in_memory().unwrap();
        let b = CrsqlDb::open_in_memory().unwrap();
        make_kv(&a);
        make_kv(&b);
        let ca = state::client_id(a.conn()).unwrap();
        let cb = state::client_id(b.conn()).unwrap();
        let relay = Arc::new(MockRelay::new());
        let cipher = f1_cipher();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);

        publish_three(&a, relay.as_ref(), &cipher, ca).await;
        assert_eq!(relay.completeness().await.unwrap().count, 3);

        let has = |k: &str| -> bool {
            let n: i64 = b
                .conn()
                .query_row("SELECT count(*) FROM kv WHERE id=?1", [k], |r| r.get(0))
                .unwrap();
            n > 0
        };

        // Pull through a transport that corrupts changeset seq=2 into un-decodable base64.
        let corrupt = Faulty::new(relay.clone()).corrupt_seq(2);
        let report = drain_once(b.conn(), &cipher, &corrupt, cb, sv, ev)
            .await
            .unwrap();

        // Advance-not-halt: the pull did NOT error, exactly one changeset was quarantined this
        // cycle, and BOTH #1 (before) and #3 (after the failure) merged.
        assert!(
            report.pull_error.is_none(),
            "quarantine-and-advance never rides a pull_error: {:?}",
            report.pull_error
        );
        assert_eq!(
            report.crypto_quarantined, 1,
            "exactly one quarantine this cycle"
        );
        assert!(has("k1"), "#1 (before the failure) applied");
        assert!(
            !has("k2"),
            "#2 (the failure) NOT applied — it is quarantined"
        );
        assert!(
            has("k3"),
            "#3 (AFTER the failure) still merged — the pull advanced past #2"
        );

        // The watermark reached the relay tip: #2 counts as PROCESSED (R12), so the device is
        // caught up WITH a standing warning rather than wedged behind the unreadable changeset.
        assert_eq!(
            state::pull_watermark(b.conn()).unwrap(),
            3,
            "watermark advanced to the tip; the quarantined seq counts as processed"
        );
        assert_eq!(
            crypto_quarantine_pending(b.conn()).unwrap(),
            1,
            "the durable quarantine holds the one unreadable changeset (the persistent warning)"
        );

        // A retry on a genuinely-corrupt (garbage-base64) changeset cannot recover it — it stays
        // quarantined as a permanent tamper/corruption signal, never silently dropped.
        let retry = retry_crypto_quarantine(b.conn(), &cipher).unwrap();
        assert_eq!(retry.recovered, 0, "garbage ciphertext cannot be recovered");
        assert_eq!(retry.still_failing, 1, "and is kept, not dropped");
        assert_eq!(
            crypto_quarantine_pending(b.conn()).unwrap(),
            1,
            "still surfaced after a failed retry"
        );

        // A subsequent clean drain re-pulls the (uncorrupted) tip but makes no NEW quarantine and
        // no NEW merge — everything mergeable already merged; the corrupt #2 remains flagged.
        let report2 = drain_once(b.conn(), &cipher, relay.as_ref(), cb, sv, ev)
            .await
            .unwrap();
        assert!(report2.pull_error.is_none());
        assert_eq!(
            report2.crypto_quarantined, 0,
            "no new quarantine on a clean re-pull"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn retry_crypto_quarantine_recovers_after_key_becomes_right() {
        // Item 1 key-epoch recovery: B pulls three changesets under the WRONG vault key, so ALL
        // three fail to decrypt (valid base64, real ciphertext — but the auth tag mismatches the
        // wrong key). They are quarantined VERBATIM and the pull advances to the tip. Once the
        // RIGHT key arrives, `retry_crypto_quarantine` re-attempts every stored changeset and
        // recovers them — merging with their original clocks so cr-sqlite LWW converges. This is
        // the seam that heals a device that synced before its key epoch was reconciled.
        let a = CrsqlDb::open_in_memory().unwrap();
        let b = CrsqlDb::open_in_memory().unwrap();
        make_kv(&a);
        make_kv(&b);
        let ca = state::client_id(a.conn()).unwrap();
        let cb = state::client_id(b.conn()).unwrap();
        let relay = Arc::new(MockRelay::new());
        let right_cipher = f1_cipher();
        // A cipher under a DIFFERENT vault key — decrypt of A's changesets fails the auth tag.
        let wrong_cipher = ChangesetCipher::new(
            [0x5Au8; 32],
            0,
            F1_TENANT,
            SYNC_SCHEMA_VERSION,
            CRSQLITE_ENGINE_VERSION,
        );
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);

        publish_three(&a, relay.as_ref(), &right_cipher, ca).await;

        // B drains with the WRONG key: all three quarantine, nothing merges, watermark advances.
        let report = drain_once(b.conn(), &wrong_cipher, relay.as_ref(), cb, sv, ev)
            .await
            .unwrap();
        assert!(
            report.pull_error.is_none(),
            "advance-not-halt under a bad key"
        );
        assert_eq!(
            report.crypto_quarantined, 3,
            "all three changesets quarantined"
        );
        assert_eq!(report.applied, 0, "none merged under the wrong key");
        assert_eq!(
            state::pull_watermark(b.conn()).unwrap(),
            3,
            "advanced to the tip"
        );
        assert_eq!(crypto_quarantine_pending(b.conn()).unwrap(), 3);
        for k in ["k1", "k2", "k3"] {
            let n: i64 = b
                .conn()
                .query_row("SELECT count(*) FROM kv WHERE id=?1", [k], |r| r.get(0))
                .unwrap();
            assert_eq!(
                n, 0,
                "{k} not visible while quarantined under the wrong key"
            );
        }

        // The right key arrives: retry recovers ALL of them and empties the quarantine.
        let retry = retry_crypto_quarantine(b.conn(), &right_cipher).unwrap();
        assert_eq!(
            retry.recovered, 3,
            "every changeset recovered once the key is right"
        );
        assert_eq!(retry.still_failing, 0);
        assert_eq!(
            crypto_quarantine_pending(b.conn()).unwrap(),
            0,
            "the warning clears once every changeset is recovered"
        );
        for (k, v) in [("k1", "v1"), ("k2", "v2"), ("k3", "v3")] {
            let got: String = b
                .conn()
                .query_row("SELECT v FROM kv WHERE id=?1", [k], |r| r.get(0))
                .unwrap();
            assert_eq!(got, v, "{k} merged with its original value after recovery");
        }

        // Idempotent: a second retry on the now-empty quarantine is a clean no-op.
        let again = retry_crypto_quarantine(b.conn(), &right_cipher).unwrap();
        assert_eq!(again, QuarantineRetryReport::default());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn re_pull_of_same_quarantined_seq_never_duplicates_or_clobbers() {
        // Pin (Item 2): serving the SAME quarantined changeset_seq again — a re-pull, or a relay
        // that re-serves other bytes for that seq — must NEVER overwrite the ORIGINAL captured
        // envelope. The same bytes add no second row; other bytes are kept beside the first.
        let a = CrsqlDb::open_in_memory().unwrap();
        let b = CrsqlDb::open_in_memory().unwrap();
        make_kv(&a);
        make_kv(&b);
        let ca = state::client_id(a.conn()).unwrap();
        let cb = state::client_id(b.conn()).unwrap();
        let relay = Arc::new(MockRelay::new());
        let cipher = f1_cipher();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);

        publish_three(&a, relay.as_ref(), &cipher, ca).await;

        // First pull corrupts seq=2 into un-decodable base64 → quarantined verbatim, pull advances.
        let corrupt = Faulty::new(relay.clone()).corrupt_seq(2);
        let r1 = drain_once(b.conn(), &cipher, &corrupt, cb, sv, ev)
            .await
            .unwrap();
        assert_eq!(r1.crypto_quarantined, 1);
        assert_eq!(crypto_quarantine_pending(b.conn()).unwrap(), 1);

        // Snapshot the exact stored row: count + the ORIGINAL captured ciphertext for seq=2.
        let read_seq2 = || -> (i64, String) {
            b.conn()
                .query_row(
                    "SELECT count(*), coalesce(max(ciphertext), '') \
                     FROM _yapstack_crypto_quarantine WHERE changeset_seq=2",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap()
        };
        let (count1, original_ct) = read_seq2();
        assert_eq!(count1, 1);
        assert!(!original_ct.is_empty());

        // (a) REALISTIC RE-PULL of the same seq: rewind the pull watermark so the next drain
        // re-pulls seq 1..3 through the same corrupting transport (seq=2 corrupt again). Idempotent:
        // still exactly one quarantine row, the mergeable neighbors stay merged, no data loss.
        state::set_pull_watermark(b.conn(), 1).unwrap();
        let r2 = drain_once(b.conn(), &cipher, &corrupt, cb, sv, ev)
            .await
            .unwrap();
        assert!(r2.pull_error.is_none());
        assert_eq!(
            crypto_quarantine_pending(b.conn()).unwrap(),
            1,
            "no duplicate quarantine row on a re-pull of the same seq"
        );
        let has = |k: &str| -> bool {
            let n: i64 = b
                .conn()
                .query_row("SELECT count(*) FROM kv WHERE id=?1", [k], |r| r.get(0))
                .unwrap();
            n > 0
        };
        assert!(
            has("k1") && has("k3"),
            "mergeable neighbors stay applied across the re-pull"
        );
        assert!(!has("k2"), "the quarantined seq is still not applied");

        // (b) NO-CLOBBER pin: DIFFERENT bytes in the same place are kept beside the ORIGINAL.
        let mut mutated = yapstack_common::sync::PulledChange {
            changeset_seq: 2,
            client_id: ca,
            client_seq: 2,
            ciphertext: "DIFFERENT-BYTES-FOR-SAME-SEQ".to_string(),
            schema_version: sv,
            engine_version: ev,
        };
        quarantine_undecryptable(b.conn(), &mutated, "test re-stash").unwrap();
        quarantine_undecryptable(b.conn(), &mutated, "test re-stash").unwrap();
        assert_eq!(read_seq2().0, 2);
        let kept: bool = b
            .conn()
            .query_row(
                "SELECT count(*) = 1 FROM _yapstack_crypto_quarantine WHERE ciphertext=?1",
                [original_ct],
                |r| r.get(0),
            )
            .unwrap();
        assert!(kept, "the original is untouched");

        // (c) A DIFFERENT change at the same number (a relay restored from a backup reuses
        // them) is kept beside it.
        mutated.client_seq = 999;
        quarantine_undecryptable(b.conn(), &mutated, "test re-stash").unwrap();
        assert_eq!(read_seq2().0, 3);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn retry_crypto_quarantine_is_idempotent_across_a_crash_between_merge_and_delete() {
        // Pin (Item 3): a crash AFTER a quarantined changeset's merge lands but BEFORE its
        // quarantine row is deleted. On restart, retry_crypto_quarantine re-attempts the
        // already-merged row: it re-merges (cr-sqlite LWW with the ORIGINAL clock = a no-op),
        // deletes the stale row, and converges — no duplicate application, values unchanged,
        // the warning cleared. Idempotent recovery.
        let a = CrsqlDb::open_in_memory().unwrap();
        let b = CrsqlDb::open_in_memory().unwrap();
        make_kv(&a);
        make_kv(&b);
        let ca = state::client_id(a.conn()).unwrap();
        let cb = state::client_id(b.conn()).unwrap();
        let relay = Arc::new(MockRelay::new());
        let right_cipher = f1_cipher();
        // A cipher under a DIFFERENT vault key — decrypt of A's changesets fails the auth tag.
        let wrong_cipher = ChangesetCipher::new(
            [0x5Au8; 32],
            0,
            F1_TENANT,
            SYNC_SCHEMA_VERSION,
            CRSQLITE_ENGINE_VERSION,
        );
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);

        publish_three(&a, relay.as_ref(), &right_cipher, ca).await;

        // B drains under the WRONG key: all three quarantine verbatim, nothing merges, watermark tips.
        let report = drain_once(b.conn(), &wrong_cipher, relay.as_ref(), cb, sv, ev)
            .await
            .unwrap();
        assert_eq!(report.crypto_quarantined, 3);
        assert_eq!(report.applied, 0);
        assert_eq!(crypto_quarantine_pending(b.conn()).unwrap(), 3);

        let count_k = |k: &str| -> i64 {
            b.conn()
                .query_row("SELECT count(*) FROM kv WHERE id=?1", [k], |r| r.get(0))
                .unwrap()
        };
        let val_k = |k: &str| -> String {
            b.conn()
                .query_row("SELECT v FROM kv WHERE id=?1", [k], |r| r.get(0))
                .unwrap()
        };

        // Simulate the CRASH WINDOW for seq=1: the merge landed but the DELETE never ran. We
        // decode that one stored row under the RIGHT key and merge it MANUALLY, deliberately
        // leaving its quarantine row in place (the crash-before-delete state).
        let (author, client_seq, ciphertext): (String, i64, String) = b
            .conn()
            .query_row(
                "SELECT author_client_id, client_seq, ciphertext \
                 FROM _yapstack_crypto_quarantine WHERE changeset_seq=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        let pc = yapstack_common::sync::PulledChange {
            changeset_seq: 1,
            client_id: uuid::Uuid::parse_str(&author).unwrap(),
            client_seq,
            ciphertext,
            schema_version: sv,
            engine_version: ev,
        };
        let cs = decode_pulled_changeset(&right_cipher, &pc).unwrap();
        merge_changeset(b.conn(), &cs).unwrap();

        // Crash-window state: k1 is already merged, yet its quarantine row is STILL present.
        assert_eq!(val_k("k1"), "v1", "the pre-crash merge landed");
        assert_eq!(count_k("k2"), 0);
        assert_eq!(count_k("k3"), 0);
        assert_eq!(
            crypto_quarantine_pending(b.conn()).unwrap(),
            3,
            "the delete never ran (the crash window)"
        );

        // Recover with the RIGHT key. seq=1 re-merges idempotently (no duplicate effect, value
        // stays v1) and its stale row is finally deleted; seq 2,3 recover normally. Convergence.
        let retry = retry_crypto_quarantine(b.conn(), &right_cipher).unwrap();
        assert_eq!(
            retry.recovered, 3,
            "all three recover, including the crash-window row"
        );
        assert_eq!(retry.still_failing, 0);
        assert_eq!(
            crypto_quarantine_pending(b.conn()).unwrap(),
            0,
            "the stale crash-window row is now deleted"
        );
        for (k, v) in [("k1", "v1"), ("k2", "v2"), ("k3", "v3")] {
            assert_eq!(val_k(k), v, "{k} converged to its single, correct value");
        }
        // No duplicate application: exactly one row per key despite seq=1 merging twice.
        let kv_rows: i64 = b
            .conn()
            .query_row("SELECT count(*) FROM kv", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            kv_rows, 3,
            "no duplicate rows from the double merge of seq=1"
        );

        // Idempotent tail: a further retry on the now-empty quarantine is a clean no-op.
        let again = retry_crypto_quarantine(b.conn(), &right_cipher).unwrap();
        assert_eq!(again, QuarantineRetryReport::default());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn all_clean_pull_advances_fully() {
        // The happy path is unchanged: no crypto failures → watermark advances to the last seq,
        // every changeset merges, and the report is clean (no false crypto_quarantined).
        let a = CrsqlDb::open_in_memory().unwrap();
        let b = CrsqlDb::open_in_memory().unwrap();
        make_kv(&a);
        make_kv(&b);
        let ca = state::client_id(a.conn()).unwrap();
        let cb = state::client_id(b.conn()).unwrap();
        let relay = Arc::new(MockRelay::new());
        let cipher = f1_cipher();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);

        publish_three(&a, relay.as_ref(), &cipher, ca).await;

        let report = drain_once(b.conn(), &cipher, relay.as_ref(), cb, sv, ev)
            .await
            .unwrap();
        assert!(report.pull_error.is_none());
        assert_eq!(
            report.crypto_quarantined, 0,
            "no crypto quarantines on the clean path"
        );
        assert_eq!(
            state::pull_watermark(b.conn()).unwrap(),
            3,
            "advanced fully"
        );
        for k in ["k1", "k2", "k3"] {
            let n: i64 = b
                .conn()
                .query_row("SELECT count(*) FROM kv WHERE id=?1", [k], |r| r.get(0))
                .unwrap();
            assert_eq!(n, 1, "changeset {k} merged");
        }
    }

    /// FP1 (ADR 0006 §4, SYNC_SPEC §12 I-NT1): a peer on a newer build writes rows for a synced
    /// table this device doesn't have yet. Its changesets carry delete/create sentinels for that
    /// table, which cr-sqlite rejects outright for an unknown table. Before the fix the whole
    /// changeset failed, the page watermark never advanced, and every later change from every
    /// peer stalled behind it. Now the rows wait in the quarantine, the pull reaches the relay
    /// tip, and once this device gains the table (an app update), the replay lands them.
    /// The FP1 scenario up to the pull: peer A writes rows (and a delete sentinel) for a table
    /// B lacks, then an ordinary write. Asserts B's pull reaches the tip without wedging and
    /// returns what the rest of the scenario needs.
    async fn pull_past_unknown_table_sentinel() -> (
        CrsqlDb,
        Arc<MockRelay>,
        ChangesetCipher,
        Uuid,
        i32,
        i32,
        &'static str,
    ) {
        let a = CrsqlDb::open_in_memory().unwrap();
        let b = CrsqlDb::open_in_memory().unwrap();
        make_kv(&a);
        make_kv(&b);
        let create_t_new =
            "CREATE TABLE t_new(id TEXT NOT NULL PRIMARY KEY, v TEXT NOT NULL DEFAULT '');";
        a.conn().execute_batch(create_t_new).unwrap();
        a.conn()
            .query_row("SELECT crsql_as_crr('t_new')", [], |_| Ok(()))
            .unwrap();
        let ca = state::client_id(a.conn()).unwrap();
        let cb = state::client_id(b.conn()).unwrap();
        let relay = Arc::new(MockRelay::new());
        let cipher = f1_cipher();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);

        // seq 1: a row in the new table plus a delete (a delete always ships a sentinel row);
        // seq 2: an ordinary kv write that must not stall behind it.
        a.conn()
            .execute_batch(
                "INSERT INTO t_new(id,v) VALUES('n1','kept'); \
                 INSERT INTO t_new(id,v) VALUES('n2','gone'); DELETE FROM t_new WHERE id='n2';",
            )
            .unwrap();
        drain_once(a.conn(), &cipher, relay.as_ref(), ca, sv, ev)
            .await
            .unwrap();
        a.conn()
            .execute("INSERT INTO kv(id,v) VALUES('k1','v1')", [])
            .unwrap();
        drain_once(a.conn(), &cipher, relay.as_ref(), ca, sv, ev)
            .await
            .unwrap();

        let report = drain_once(b.conn(), &cipher, relay.as_ref(), cb, sv, ev)
            .await
            .unwrap();
        assert!(
            report.pull_error.is_none(),
            "a row for a table this device lacks must not fail the pull: {:?}",
            report.pull_error
        );
        assert_eq!(
            state::pull_watermark(b.conn()).unwrap(),
            2,
            "the watermark reaches the relay tip"
        );
        let k1: i64 = b
            .conn()
            .query_row("SELECT count(*) FROM kv WHERE id='k1'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(k1, 1, "the later changeset merged");
        assert!(
            report.quarantined > 0,
            "the t_new rows wait in the quarantine"
        );
        assert!(crate::quarantine::pending_count(b.conn()).unwrap() > 0);

        (b, relay, cipher, cb, sv, ev, create_t_new)
    }

    /// ADR 0006 §5.1: level 1 means "has the table-readiness quarantine". Whenever this build
    /// advertises it, an unknown-table sentinel changeset must not wedge its pull.
    #[tokio::test(flavor = "current_thread")]
    async fn advertised_capability_level_holds_for_unknown_table_sentinels() {
        if crate::SYNC_CAPABILITY_LEVEL >= 1 {
            pull_past_unknown_table_sentinel().await;
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn wedge_regression_new_table_sentinel() {
        let (b, relay, cipher, cb, sv, ev, create_t_new) = pull_past_unknown_table_sentinel().await;
        // The app update gives B the table; the next cycle's replay lands the waiting rows.
        b.conn().execute_batch(create_t_new).unwrap();
        b.conn()
            .query_row("SELECT crsql_as_crr('t_new')", [], |_| Ok(()))
            .unwrap();
        let report = drain_once(b.conn(), &cipher, relay.as_ref(), cb, sv, ev)
            .await
            .unwrap();
        assert!(report.replayed > 0);
        assert_eq!(crate::quarantine::pending_count(b.conn()).unwrap(), 0);
        let rows: Vec<(String, String)> = {
            let mut st = b
                .conn()
                .prepare("SELECT id, v FROM t_new ORDER BY id")
                .unwrap();
            let v = st
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            v
        };
        assert_eq!(
            rows,
            vec![("n1".to_string(), "kept".to_string())],
            "n1 converged and the deleted n2 stayed deleted"
        );
    }

    /// FP1: only a table or column that isn't there yet is deferred. A known CRR table whose
    /// row is rejected for a real reason (here a CHECK constraint) still fails the pull with
    /// `pull_error`, leaves the watermark where it was and stashes nothing, so it can never
    /// sit in the quarantine looking like "waiting for an app update".
    #[tokio::test(flavor = "current_thread")]
    async fn ready_row_constraint_error_still_fails_the_pull() {
        let a = CrsqlDb::open_in_memory().unwrap();
        let b = CrsqlDb::open_in_memory().unwrap();
        let mk = |db: &CrsqlDb, check: &str| {
            db.conn()
                .execute_batch(&format!(
                    "CREATE TABLE t_chk(id TEXT NOT NULL PRIMARY KEY, v TEXT NOT NULL DEFAULT ''{check});"
                ))
                .unwrap();
            db.conn()
                .query_row("SELECT crsql_as_crr('t_chk')", [], |_| Ok(()))
                .unwrap();
        };
        mk(&a, "");
        mk(&b, " CHECK (v <> 'bad')");
        let ca = state::client_id(a.conn()).unwrap();
        let cb = state::client_id(b.conn()).unwrap();
        let relay = Arc::new(MockRelay::new());
        let cipher = f1_cipher();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);
        a.conn()
            .execute("INSERT INTO t_chk(id,v) VALUES('c1','bad')", [])
            .unwrap();
        drain_once(a.conn(), &cipher, relay.as_ref(), ca, sv, ev)
            .await
            .unwrap();

        let report = drain_once(b.conn(), &cipher, relay.as_ref(), cb, sv, ev)
            .await
            .unwrap();
        assert!(
            report.pull_error.is_some(),
            "a real apply error is not deferred"
        );
        assert_eq!(state::pull_watermark(b.conn()).unwrap(), 0);
        assert_eq!(report.quarantined, 0);
        assert_eq!(crate::quarantine::pending_count(b.conn()).unwrap(), 0);
    }

    /// [`MockRelay`] with a forced page size, so a small backlog spans several pull pages.
    struct Paged {
        inner: Arc<MockRelay>,
        page: i64,
    }

    #[async_trait]
    impl SyncTransport for Paged {
        async fn push(&self, r: PushRequest) -> Result<PushResponse, SyncError> {
            self.inner.push(r).await
        }
        async fn push_batch(&self, r: PushRequest, level: i32) -> Result<PushResponse, SyncError> {
            self.inner.push_batch(r, level).await
        }
        async fn raise_sync_capability(
            &self,
            level: i32,
        ) -> Result<SyncCapabilityLevels, SyncError> {
            self.inner.raise_sync_capability(level).await
        }
        async fn pull(&self, since: i64, limit: i64) -> Result<PullResponse, SyncError> {
            self.inner.pull(since, limit.min(self.page)).await
        }
        async fn completeness(&self) -> Result<CompletenessResponse, SyncError> {
            self.inner.completeness().await
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn pull_batches_the_watermark_per_page_and_reports_progress() {
        // The DURABLE watermark advances once per fully-consumed PAGE, not once per changeset
        // (halving a catch-up's write-lock acquisitions), and the progress callback fires per
        // merged changeset so a caller can render a long catch-up progressively instead of
        // waiting for the whole backlog. Observed from an INDEPENDENT connection, so the
        // watermark we assert on is exactly what a concurrent reader sees.
        let a = CrsqlDb::open_in_memory().unwrap();
        make_kv(&a);
        let ca = state::client_id(a.conn()).unwrap();
        let relay = Arc::new(MockRelay::new());
        let cipher = f1_cipher();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);
        publish_three(&a, relay.as_ref(), &cipher, ca).await;

        let dir = std::env::temp_dir().join(format!("yapstack-pull-page-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("b.db");
        let b = CrsqlDb::open(&path).unwrap();
        b.conn().execute_batch("PRAGMA journal_mode=WAL;").unwrap();
        make_kv(&b);
        let cb = state::client_id(b.conn()).unwrap();
        let probe = Connection::open(&path).unwrap();

        // (rows applied so far, watermark VISIBLE to the probe at that moment).
        let mut seen: Vec<(u64, i64)> = Vec::new();
        let paged = Paged {
            inner: relay.clone(),
            page: 2,
        };
        let report = drain_once_with_progress(b.conn(), &cipher, &paged, cb, sv, ev, &mut |p| {
            if let Progress::Applied(n) = p {
                seen.push((n, state::pull_watermark(&probe).unwrap()))
            }
        })
        .await
        .unwrap();

        assert_eq!(seen.len(), 3, "one progress report per merged changeset");
        assert!(
            seen.windows(2).all(|w| w[0].0 < w[1].0),
            "the reported applied count is a RUNNING total: {seen:?}"
        );
        assert_eq!(
            seen.last().unwrap().0 as usize,
            report.applied,
            "the final progress report matches the cycle total"
        );
        assert_eq!(
            seen.iter().map(|(_, w)| *w).collect::<Vec<_>>(),
            vec![0, 0, 2],
            "the durable watermark moves only at each PAGE end (page 1 = seqs 1-2, page 2 = 3)"
        );
        assert_eq!(
            state::pull_watermark(b.conn()).unwrap(),
            3,
            "still caught up to the relay tip"
        );
        drop(probe);
        drop(b);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn merge_releases_write_lock_between_batches() {
        // Item 1(a): a pulled backlog is merged one changeset per BEGIN..COMMIT batch, and the
        // write lock MUST be released at each COMMIT so a concurrent writer (the frontend's
        // db_service connection) can win the lock BETWEEN batches instead of being starved
        // across the whole page. Modelled with a second, independent connection that writes
        // between two `merge_changeset` calls; a SHORT busy_timeout makes it fail fast if the
        // merge left a transaction open.
        use crate::quarantine::merge_changeset;

        // A source device authors TWO separate changesets (two db_versions).
        let src = CrsqlDb::open_in_memory().unwrap();
        make_kv(&src);
        src.conn()
            .execute("INSERT INTO kv(id,v) VALUES('k1','v1')", [])
            .unwrap();
        let cs1 = crate::change::read_local_changes_since(src.conn(), 0).unwrap();
        let v1 = crate::change::max_local_db_version(src.conn()).unwrap();
        src.conn()
            .execute("INSERT INTO kv(id,v) VALUES('k2','v2')", [])
            .unwrap();
        let cs2 = crate::change::read_local_changes_since(src.conn(), v1).unwrap();
        assert!(!cs1.rows.is_empty() && !cs2.rows.is_empty());

        // Target on-disk DB so a SECOND connection can contend for the file's write lock.
        let dir = std::env::temp_dir().join(format!("yapstack-merge-lock-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("dst.db");
        let dst = CrsqlDb::open(&path).unwrap();
        dst.conn()
            .execute_batch("PRAGMA journal_mode=WAL;")
            .unwrap();
        make_kv(&dst);

        // The stand-in for db_service: an independent writer with SHORT patience.
        let probe = Connection::open(&path).unwrap();
        probe
            .busy_timeout(std::time::Duration::from_millis(200))
            .unwrap();
        probe
            .execute_batch("CREATE TABLE probe_t(id INTEGER PRIMARY KEY, n INTEGER);")
            .unwrap();

        // Batch 1 → lock released at COMMIT → the probe can write BETWEEN batches.
        merge_changeset(dst.conn(), &cs1).unwrap();
        assert!(
            dst.conn().is_autocommit(),
            "write lock released after batch 1 (connection back in autocommit)"
        );
        probe
            .execute("INSERT INTO probe_t(n) VALUES(1)", [])
            .expect("probe must win the write lock between batches");

        // Batch 2 → lock released again.
        merge_changeset(dst.conn(), &cs2).unwrap();
        assert!(
            dst.conn().is_autocommit(),
            "write lock released after batch 2"
        );
        probe
            .execute("INSERT INTO probe_t(n) VALUES(2)", [])
            .expect("probe must win the write lock after the final batch");

        let n: i64 = probe
            .query_row("SELECT count(*) FROM probe_t", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 2, "both interleaved probe writes committed");
        drop(probe);
        drop(dst);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ----- G1/G2: client_seq counter-regression recovery (silent-loss bug) -----

    /// Decrypt every changeset the `relay` holds for `client_id` and report whether any of
    /// them carries a `kv` row whose text value equals `needle` — i.e. proof the content
    /// actually reached the relay (not a silent loss).
    async fn relay_holds_kv_value(
        relay: &MockRelay,
        cipher: &ChangesetCipher,
        client_id: Uuid,
        needle: &str,
    ) -> bool {
        let pull = relay.pull(0, 100_000).await.unwrap();
        for pc in &pull.changes {
            if pc.client_id != client_id {
                continue;
            }
            let Ok(blob) = B64.decode(pc.ciphertext.as_bytes()) else {
                continue;
            };
            let Ok(pt) = cipher.decrypt(pc.client_id, pc.client_seq, &blob) else {
                continue;
            };
            let Ok(cs) = Changeset::decode(&pt) else {
                continue;
            };
            if cs
                .rows
                .iter()
                .any(|r| matches!(&r.val, Value::Text(s) if s == needle))
            {
                return true;
            }
        }
        false
    }

    /// Model a DB restore to a pre-sync backup for the IN-MEMORY tests: everything the local DB
    /// held rolls back — the `client_seq` counter, the watermarks, AND the outbox (all mutually
    /// consistent with each other in the backup) — while `client_id` PERSISTS (it comes from the
    /// credential store, not the DB, and survives the restore). Crucially there is NO persisted
    /// reconciled flag to restore any more (that was the bug): the marker is connection-scoped,
    /// so a real restore-then-launch opens a FRESH connection with no marker. These in-memory
    /// tests reuse one connection, so we drop the temp marker here to faithfully model that
    /// fresh-connection spawn. The relay is untouched, so it still holds the old
    /// `(client_id, client_seq)` pairs the restarted counter will collide with — the confirmed
    /// silent-loss setup. (The on-disk `restore_carrying_stale_counter_still_reaches_relay`
    /// proves the same via an actual connection reopen with meta left intact.)
    fn simulate_db_restore(conn: &Connection) {
        conn.execute(
            "DELETE FROM _yapstack_sync_meta WHERE key <> 'client_id'",
            [],
        )
        .unwrap();
        conn.execute("DELETE FROM _yapstack_outbox", []).unwrap();
        // Model the fresh drain connection a real restore-then-launch opens: the connection-
        // scoped reconciled marker is absent, so G1 reconcile re-runs this spawn.
        conn.execute("DROP TABLE IF EXISTS _yapstack_sync_session", [])
            .unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn counter_regression_reseeds_and_recovers_without_silent_loss() {
        // The two-device silent-loss bug, reproduced end to end and fixed by G1. A device
        // pushes edits to the relay, then its DB is restored to a pre-CRR backup: the
        // client_seq counter restarts while the relay still holds the old pairs. A fresh edit
        // made AFTER the restore must still reach the relay — the bug swallowed it. G1 detects
        // the regression from the relay tail, reseeds the counter past it, and re-walks the
        // full change stream so the edit lands under a fresh, non-colliding seq.
        let dev = CrsqlDb::open_in_memory().unwrap();
        make_kv(&dev);
        let cid = state::client_id(dev.conn()).unwrap();
        let relay = Arc::new(MockRelay::new());
        let cipher = f1_cipher();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);

        // Original run: three edits pushed to the relay under this device's seqs 1..3.
        for (k, v) in [("k1", "v1"), ("k2", "v2"), ("k3", "v3")] {
            dev.conn()
                .execute(
                    "INSERT INTO kv(id,v) VALUES(?1,?2)",
                    rusqlite::params![k, v],
                )
                .unwrap();
            drain_once(dev.conn(), &cipher, relay.as_ref(), cid, sv, ev)
                .await
                .unwrap();
        }
        let comp = relay.completeness().await.unwrap();
        let tail = comp
            .per_client
            .iter()
            .find(|t| t.client_id == cid)
            .map(|t| t.max_client_seq)
            .unwrap_or(0);
        assert_eq!(tail, 3, "relay holds our seqs 1..3");
        let rows_before = comp.count;

        // Restore wipes the counter + reconciled flag; the relay is untouched.
        simulate_db_restore(dev.conn());
        assert_eq!(
            state::client_seq(dev.conn()).unwrap(),
            0,
            "counter restarted"
        );
        assert!(
            !state::seq_reconciled(dev.conn()).unwrap(),
            "reconciled flag lost with the DB restore"
        );

        // A new edit made AFTER the restore — the write the bug silently dropped.
        dev.conn()
            .execute("INSERT INTO kv(id,v) VALUES('k4','post-restore')", [])
            .unwrap();

        let report = drain_once(dev.conn(), &cipher, relay.as_ref(), cid, sv, ev)
            .await
            .unwrap();
        assert!(
            report.push_error.is_none(),
            "push is clean after the reseed: {:?}",
            report.push_error
        );

        // The counter was reseeded past the relay tail, and the reconciled flag is set so
        // steady-state drains skip the completeness round-trip.
        assert!(
            state::client_seq(dev.conn()).unwrap() >= 3,
            "counter advanced to at least the server tail"
        );
        assert!(state::seq_reconciled(dev.conn()).unwrap());

        // No silent loss: the relay grew (the full re-walk landed under NEW pairs) and the
        // post-restore edit is decryptable on the relay under one of our fresh seqs.
        assert!(
            relay.completeness().await.unwrap().count > rows_before,
            "the re-walk pushed fresh changesets under new seqs"
        );
        assert!(
            relay_holds_kv_value(relay.as_ref(), &cipher, cid, "post-restore").await,
            "the post-restore edit reached the relay (no silent loss)"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn deferred_reconcile_gates_push_no_silent_loss() {
        // F1 gating: when G1 cannot reconcile at drain start (completeness unreachable), the
        // push is GATED — we do NOT capture-or-push new entries under a possibly-regressed
        // counter (the collision window). The failure rides on push_error (surfaced), nothing
        // is pushed, and the post-restore edit stays queued locally. The NEXT cycle (relay
        // healthy) reconciles, reseeds, re-walks, and the edit lands — no silent loss.
        let dev = CrsqlDb::open_in_memory().unwrap();
        make_kv(&dev);
        let cid = state::client_id(dev.conn()).unwrap();
        let relay = Arc::new(MockRelay::new());
        let cipher = f1_cipher();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);

        // Original run establishes relay seqs 1..2 for this device.
        for (k, v) in [("k1", "v1"), ("k2", "v2")] {
            dev.conn()
                .execute(
                    "INSERT INTO kv(id,v) VALUES(?1,?2)",
                    rusqlite::params![k, v],
                )
                .unwrap();
            drain_once(dev.conn(), &cipher, relay.as_ref(), cid, sv, ev)
                .await
                .unwrap();
        }
        simulate_db_restore(dev.conn());
        dev.conn()
            .execute("INSERT INTO kv(id,v) VALUES('k3','post-restore-gate')", [])
            .unwrap();

        // Cycle 1: completeness is down, so reconcile fails and the push is gated.
        let flaky = Faulty::new(relay.clone()).completeness_down(1);
        let report = drain_once(dev.conn(), &cipher, &flaky, cid, sv, ev)
            .await
            .unwrap();
        assert!(
            report.push_error.is_some(),
            "reconcile failure surfaces as push_error (never silent)"
        );
        assert_eq!(
            report.pushed, 0,
            "nothing pushed while reconcile is deferred"
        );
        // The counter was NOT reseeded (reconcile never succeeded) and the edit stayed local.
        assert!(
            !relay_holds_kv_value(relay.as_ref(), &cipher, cid, "post-restore-gate").await,
            "the gated push did not land — it is queued locally, not lost"
        );

        // Cycle 2: relay healthy → reconcile reseeds past the tail, re-walk re-mints, edit lands.
        let report2 = drain_once(dev.conn(), &cipher, relay.as_ref(), cid, sv, ev)
            .await
            .unwrap();
        assert!(report2.push_error.is_none());
        assert!(
            state::client_seq(dev.conn()).unwrap() >= 2,
            "counter reseeded to at least the relay tail once reconcile succeeded"
        );
        assert!(
            relay_holds_kv_value(relay.as_ref(), &cipher, cid, "post-restore-gate").await,
            "after reseed + re-mint the post-restore edit reaches the relay (no silent loss)"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn dedup_regression_backstop_reseeds_via_push_outbox() {
        // The no-G3-relay backstop inside push_outbox, exercised DIRECTLY (push_direction's G1
        // gate normally prevents an unreconciled push, so we call push_outbox on a deliberately
        // regressed counter to pin the backstop). MockRelay dedups silently (models a relay
        // WITHOUT G3): a regressed counter that re-mints a seq the relay already holds under
        // different content gets a `deduplicated=true` ack. The backstop asks the relay for our
        // tail, sees the local counter is BEHIND it, and reseeds instead of silently acking the
        // lost edit.
        let dev = CrsqlDb::open_in_memory().unwrap();
        make_kv(&dev);
        let cid = state::client_id(dev.conn()).unwrap();
        let relay = Arc::new(MockRelay::new());
        let cipher = f1_cipher();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);

        // Establish relay seqs 1..3 for this device, then clear the (acked) outbox.
        for (k, v) in [("k1", "v1"), ("k2", "v2"), ("k3", "v3")] {
            dev.conn()
                .execute(
                    "INSERT INTO kv(id,v) VALUES(?1,?2)",
                    rusqlite::params![k, v],
                )
                .unwrap();
            drain_once(dev.conn(), &cipher, relay.as_ref(), cid, sv, ev)
                .await
                .unwrap();
        }
        dev.conn()
            .execute("DELETE FROM _yapstack_outbox", [])
            .unwrap();

        // Regress the counter to 0 while leaving the push watermark past k1..k3, so the next
        // capture mints seq 1 for ONLY the new edit — colliding with the relay's seq 1 under
        // different content. local (=1) is strictly behind the relay tail (=3): a real
        // regression the backstop must detect.
        state::set_client_seq(dev.conn(), 0).unwrap();
        dev.conn()
            .execute("INSERT INTO kv(id,v) VALUES('k4','post-restore-dedup')", [])
            .unwrap();
        let assigned = enqueue_local(dev.conn(), &cipher, cid, sv, ev).unwrap();
        assert_eq!(assigned, vec![1], "the new edit minted the colliding seq 1");

        // Push directly: the relay dedups seq 1; the backstop reconciles, detects the
        // regression (server_max 3 > local 1), reseeds past the tail, and drops the entry.
        let (acked, _) = push_outbox(dev.conn(), cid, relay.as_ref()).await.unwrap();
        assert_eq!(acked, 0, "the suspect dedup was NOT acked");
        assert!(
            state::client_seq(dev.conn()).unwrap() >= 3,
            "counter reseeded to at least the relay tail"
        );
        let unacked: i64 = dev
            .conn()
            .query_row(
                "SELECT count(*) FROM _yapstack_outbox WHERE acked=0",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(unacked, 0, "the colliding entry was dropped for re-mint");
        assert!(
            !relay_holds_kv_value(relay.as_ref(), &cipher, cid, "post-restore-dedup").await,
            "the refused push did not silently land"
        );

        // Recovery: re-walk (watermark was reset to 0) re-mints under fresh seqs; the edit lands.
        enqueue_local(dev.conn(), &cipher, cid, sv, ev).unwrap();
        push_outbox(dev.conn(), cid, relay.as_ref()).await.unwrap();
        assert!(
            relay_holds_kv_value(relay.as_ref(), &cipher, cid, "post-restore-dedup").await,
            "after reseed + re-mint the edit reaches the relay (no silent loss)"
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn restore_carrying_stale_counter_still_reaches_relay() {
        // F4(a) — the real file-restore model the persisted-flag design failed. A restore
        // rewrites the DB FILE from a backup that carries a STALE (lower) client_seq counter
        // with EVERYTHING ELSE INTACT — no meta deletion, no manual flag clearing — while the
        // relay tail is ahead. The old design persisted a "reconciled" flag IN the DB, so the
        // backup restored flag=1 alongside the stale counter and the drain SKIPPED reconcile
        // exactly when it was needed → the post-restore edit was silently lost. With the
        // connection-scoped marker, reopening the connection after the restore (a fresh spawn)
        // starts with the marker absent, so reconcile runs, reseeds past the tail, and the edit
        // lands. This test proves it via an ACTUAL file copy + connection reopen.
        let dir = std::env::temp_dir().join(format!("yapstack-restore-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let live = dir.join("live.db");
        let backup = dir.join("backup.db");

        let relay = Arc::new(MockRelay::new());
        let cipher = f1_cipher();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);

        // A device with two synced edits; capture a BACKUP at this point (counter=2, relay 1..2,
        // meta + outbox all mutually consistent with the backup).
        let cid;
        {
            let dev = CrsqlDb::open(&live).unwrap();
            dev.conn()
                .execute_batch("PRAGMA journal_mode=WAL;")
                .unwrap();
            make_kv(&dev);
            cid = state::client_id(dev.conn()).unwrap();
            for (k, v) in [("k1", "v1"), ("k2", "v2")] {
                dev.conn()
                    .execute(
                        "INSERT INTO kv(id,v) VALUES(?1,?2)",
                        rusqlite::params![k, v],
                    )
                    .unwrap();
                drain_once(dev.conn(), &cipher, relay.as_ref(), cid, sv, ev)
                    .await
                    .unwrap();
            }
            assert_eq!(state::client_seq(dev.conn()).unwrap(), 2);
            assert!(state::seq_reconciled(dev.conn()).unwrap());
            // Checkpoint WAL into the main file so a plain file copy is a faithful backup.
            dev.conn()
                .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
                .unwrap();
            std::fs::copy(&live, &backup).unwrap();

            // Move the relay tail ahead of the backup: a third edit synced AFTER the backup.
            dev.conn()
                .execute("INSERT INTO kv(id,v) VALUES('k3','v3')", [])
                .unwrap();
            drain_once(dev.conn(), &cipher, relay.as_ref(), cid, sv, ev)
                .await
                .unwrap();
            assert_eq!(state::client_seq(dev.conn()).unwrap(), 3);
        }
        let tail_before = relay.completeness().await.unwrap().count;
        assert_eq!(tail_before, 3, "relay holds our seqs 1..3");

        // RESTORE: overwrite the live DB with the backup file (counter=2, meta intact, NO flag
        // wiped) and REOPEN — the fresh connection a real restore-then-launch opens.
        std::fs::copy(&backup, &live).unwrap();
        let dev = CrsqlDb::open(&live).unwrap();
        dev.conn()
            .execute_batch("PRAGMA journal_mode=WAL;")
            .unwrap();
        assert_eq!(
            state::client_seq(dev.conn()).unwrap(),
            2,
            "restored DB carries the STALE counter"
        );
        assert!(
            !state::seq_reconciled(dev.conn()).unwrap(),
            "the connection-scoped marker cannot be restored from a file — fresh spawn re-checks"
        );

        // A post-restore edit — the write the persisted-flag design swallowed.
        dev.conn()
            .execute("INSERT INTO kv(id,v) VALUES('k4','post-restore')", [])
            .unwrap();
        let report = drain_once(dev.conn(), &cipher, relay.as_ref(), cid, sv, ev)
            .await
            .unwrap();
        assert!(
            report.push_error.is_none(),
            "push clean after the per-spawn reseed: {:?}",
            report.push_error
        );
        assert!(
            state::client_seq(dev.conn()).unwrap() >= 3,
            "reconcile reseeded the counter past the relay tail"
        );
        assert!(
            relay.completeness().await.unwrap().count > tail_before,
            "the re-walk pushed fresh changesets under new seqs"
        );
        assert!(
            relay_holds_kv_value(relay.as_ref(), &cipher, cid, "post-restore").await,
            "the post-restore edit reached the relay (no silent loss)"
        );

        drop(dev);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn restore_re_fetches_own_post_backup_changes_from_relay() {
        // OWN-ECHO SKIP (red test). A device authors k3 and pushes it to the relay AFTER a
        // backup, then the DB file is restored to the older backup (which does NOT contain k3).
        // On restore the DB-side watermarks roll back with the file, so the relay re-serves k3
        // on the next drain — but `pull_direction` skips every changeset whose author is this
        // device (`if pc.client_id == client_id { continue; }`) as "our own echo, already
        // local". After the restore that assumption is false: k3 lives ONLY on the relay, and
        // the re-walk (reseed_counter_to_tail) only re-pushes rows STILL in the local DB — k3
        // is gone from the local DB, so it is never re-emitted either. The device therefore
        // permanently loses its own post-backup edit with no error. This test asserts the
        // CORRECT behaviour (k3 comes back after a full drain); it FAILS on the current tree.
        let dir = std::env::temp_dir().join(format!("yapstack-ownecho-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let live = dir.join("live.db");
        let backup = dir.join("backup.db");

        let relay = Arc::new(MockRelay::new());
        let cipher = f1_cipher();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);

        // A device with two synced edits; capture a BACKUP at this point. The backup does NOT
        // contain k3 (authored below, after the copy).
        let cid;
        {
            let dev = CrsqlDb::open(&live).unwrap();
            dev.conn()
                .execute_batch("PRAGMA journal_mode=WAL;")
                .unwrap();
            make_kv(&dev);
            cid = state::client_id(dev.conn()).unwrap();
            for (k, v) in [("k1", "v1"), ("k2", "v2")] {
                dev.conn()
                    .execute(
                        "INSERT INTO kv(id,v) VALUES(?1,?2)",
                        rusqlite::params![k, v],
                    )
                    .unwrap();
                drain_once(dev.conn(), &cipher, relay.as_ref(), cid, sv, ev)
                    .await
                    .unwrap();
            }
            // Faithful file backup: checkpoint the WAL into the main file, then copy.
            dev.conn()
                .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
                .unwrap();
            std::fs::copy(&live, &backup).unwrap();

            // The post-backup edit that exists ONLY on the relay after the restore.
            dev.conn()
                .execute("INSERT INTO kv(id,v) VALUES('k3','v3')", [])
                .unwrap();
            drain_once(dev.conn(), &cipher, relay.as_ref(), cid, sv, ev)
                .await
                .unwrap();
            // Sanity: the relay holds our k3 (own-authored) at this point.
            assert!(
                relay_holds_kv_value(relay.as_ref(), &cipher, cid, "v3").await,
                "precondition: the relay received our post-backup k3"
            );
        }

        // RESTORE: overwrite the live DB with the pre-k3 backup and REOPEN (a fresh drain
        // connection, exactly as a restore-then-launch opens). The watermarks roll back with
        // the file; k3 is NOT present locally.
        std::fs::copy(&backup, &live).unwrap();
        let dev = CrsqlDb::open(&live).unwrap();
        dev.conn()
            .execute_batch("PRAGMA journal_mode=WAL;")
            .unwrap();
        assert_eq!(
            kv_get(dev.conn(), "k3"),
            None,
            "precondition: the restored (pre-backup) DB does not contain k3"
        );

        // Drain to convergence. The relay still holds k3 and re-serves it (rolled-back
        // watermark), so an honest device MUST re-acquire its own post-backup row.
        for _ in 0..5 {
            drain_once(dev.conn(), &cipher, relay.as_ref(), cid, sv, ev)
                .await
                .unwrap();
        }

        assert_eq!(
            kv_get(dev.conn(), "k3").as_deref(),
            Some("v3"),
            "the device must re-fetch its own post-backup change (k3) from the relay after a \
             restore; the own-echo skip drops it permanently"
        );

        drop(dev);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Read a single `kv` value by id, or `None` if absent — a tiny local test helper.
    fn kv_get(conn: &Connection, id: &str) -> Option<String> {
        use rusqlite::OptionalExtension;
        conn.query_row(
            "SELECT v FROM kv WHERE id = ?1",
            rusqlite::params![id],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .unwrap()
    }

    /// Count rows in `kv` — a tiny local test helper for the idempotency assertion.
    fn kv_count(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM kv", [], |r| r.get::<_, i64>(0))
            .unwrap()
    }

    #[tokio::test(flavor = "current_thread")]
    async fn re_merging_own_already_local_changesets_is_idempotent_noop() {
        // Companion to the restore test above: dropping the own-echo skip means a device now
        // re-merges its OWN changesets whenever the relay re-serves them. When the rows are
        // STILL local (the steady state) that re-merge MUST be a pure no-op — cr-sqlite merge
        // is idempotent — so it introduces no duplicate rows, no tombstones, and no value
        // changes. We force the re-serve by rolling the pull watermark back to 0 while the
        // rows remain present, exactly the merge path a restore/backlog would exercise.
        let dir = std::env::temp_dir().join(format!("yapstack-ownecho-idem-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let live = dir.join("live.db");

        let relay = Arc::new(MockRelay::new());
        let cipher = f1_cipher();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);

        let dev = CrsqlDb::open(&live).unwrap();
        dev.conn()
            .execute_batch("PRAGMA journal_mode=WAL;")
            .unwrap();
        make_kv(&dev);
        let cid = state::client_id(dev.conn()).unwrap();
        for (k, v) in [("k1", "v1"), ("k2", "v2")] {
            dev.conn()
                .execute(
                    "INSERT INTO kv(id,v) VALUES(?1,?2)",
                    rusqlite::params![k, v],
                )
                .unwrap();
            drain_once(dev.conn(), &cipher, relay.as_ref(), cid, sv, ev)
                .await
                .unwrap();
        }
        assert_eq!(
            kv_count(dev.conn()),
            2,
            "precondition: two own rows are local"
        );

        // Force the relay to re-serve our OWN changesets on the next pull by rewinding the
        // pull watermark; the rows are still local so the re-merge must be a no-op.
        state::set_pull_watermark(dev.conn(), 0).unwrap();
        let report = drain_once(dev.conn(), &cipher, relay.as_ref(), cid, sv, ev)
            .await
            .unwrap();

        assert_eq!(kv_get(dev.conn(), "k1").as_deref(), Some("v1"));
        assert_eq!(kv_get(dev.conn(), "k2").as_deref(), Some("v2"));
        assert_eq!(
            kv_count(dev.conn()),
            2,
            "re-merging own already-local changesets must not add or remove rows (idempotent)"
        );
        assert_eq!(
            report.quarantined, 0,
            "an own already-local changeset must merge cleanly, never quarantine"
        );

        drop(dev);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn push_outbox_recovers_from_relay_409_conflict() {
        // F4(c) — the client-side G3 recovery, always-on (no live Postgres). A raw HTTP server
        // returns 409 Conflict for the push (the relay rejecting a colliding pair carrying
        // different content) and then serves a completeness JSON naming our tail. push_outbox
        // must classify the 409 as a conflict, reseed past the tail, drop the colliding entry,
        // and return NON-FATALLY (Ok) — never wedge in a permanent Failing loop.
        use crate::transport::HttpTransport;
        use std::io::{Read, Write};

        let cid = Uuid::from_u128(0xC0FFEE);
        // Seed a single unacked outbox entry (opaque bytes) whose client_seq (1) the relay will
        // report as already held at the tail — the collision.
        let conn = seed_outbox(&[vec![7u8; 32]]);

        let completeness_json = format!(
            "{{\"max_changeset_seq\":1,\"count\":1,\"contiguous\":true,\
             \"per_client\":[{{\"client_id\":\"{cid}\",\"max_client_seq\":1}}]}}"
        );
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            // Response 1: POST /sync/push → 409. Response 2: GET /sync/completeness → JSON.
            let bodies = [
                (
                    "409 Conflict".to_string(),
                    r#"{"code":"conflict","message":"client_seq regression: (client_id, client_seq) already stored with different content"}"#.to_string(),
                ),
                ("200 OK".to_string(), completeness_json),
            ];
            for (status_line, body) in bodies {
                let (mut sock, _) = listener.accept().unwrap();
                let mut buf = Vec::new();
                let mut chunk = [0u8; 1024];
                loop {
                    let n = sock.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let resp = format!(
                    "HTTP/1.1 {status_line}\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes());
                let _ = sock.flush();
            }
        });

        let transport = HttpTransport::new(format!("http://{addr}"), "access-token");
        // The local counter starts at 0 (seed_outbox does not set it), so the reseed target is
        // the relay tail (1). The call must NOT error (non-fatal recovery).
        let (acked, _) = push_outbox(&conn, cid, &transport).await.unwrap();
        assert_eq!(acked, 0, "the colliding batch was not acked");
        assert!(
            state::client_seq(&conn).unwrap() >= 1,
            "counter reseeded to at least the relay tail"
        );
        let unacked: i64 = conn
            .query_row(
                "SELECT count(*) FROM _yapstack_outbox WHERE acked=0",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(unacked, 0, "the colliding entry was dropped for re-mint");
        assert!(
            state::seq_reconciled(&conn).unwrap(),
            "the conflict recovery marks the counter reconciled this spawn"
        );
        server.join().unwrap();
    }

    /// Serve each raw HTTP response, verbatim, to one connection in turn.
    fn raw_server(responses: Vec<String>) -> (std::net::SocketAddr, std::thread::JoinHandle<()>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            for resp in responses {
                let Ok((mut sock, _)) = listener.accept() else {
                    return;
                };
                let mut buf = Vec::new();
                let mut chunk = [0u8; 1024];
                loop {
                    let n = sock.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let _ = sock.write_all(resp.as_bytes());
                let _ = sock.flush();
            }
        });
        (addr, handle)
    }

    #[tokio::test(flavor = "current_thread")]
    async fn an_ambiguous_409_never_drops_the_unacked_outbox() {
        // Only a positively identified `conflict` body may run the reseed that deletes the
        // unacked entries. A truncated body, a malformed capability body, an unknown code or
        // no body at all must surface as an error and leave the outbox intact, even when the
        // relay would answer the completeness call the reseed makes.
        use crate::transport::HttpTransport;
        let cid = Uuid::from_u128(0xC0FFEE);
        let completeness = format!(
            "{{\"max_changeset_seq\":1,\"count\":1,\"contiguous\":true,\
             \"per_client\":[{{\"client_id\":\"{cid}\",\"max_client_seq\":1}}]}}"
        );
        let full = |status: &str, body: &str| {
            format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\n\
                 content-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            )
        };
        let truncated = "HTTP/1.1 409 Conflict\r\ncontent-type: application/json\r\n\
             content-length: 200\r\nconnection: close\r\n\r\n{\"code\":\"confl"
            .to_string();
        let cases = [
            ("truncated body", truncated),
            (
                "malformed capability body",
                full("409 Conflict", r#"{"code":"sync_capability_floor"}"#),
            ),
            (
                "unknown code",
                full("409 Conflict", r#"{"code":"something_else"}"#),
            ),
            ("not json", full("409 Conflict", "<html>conflict</html>")),
            ("empty body", full("409 Conflict", "")),
        ];
        for (name, response) in cases {
            let conn = seed_outbox(&[vec![7u8; 32]]);
            let (addr, server) = raw_server(vec![response, full("200 OK", &completeness)]);
            let transport = HttpTransport::new(format!("http://{addr}"), "access-token");
            let res = push_outbox(&conn, cid, &transport).await;
            assert!(
                res.is_err(),
                "{name}: must surface as an error, got {res:?}"
            );
            let unacked: i64 = conn
                .query_row(
                    "SELECT count(*) FROM _yapstack_outbox WHERE acked=0",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(unacked, 1, "{name}: the unacked entry must survive");
            assert_eq!(state::client_seq(&conn).unwrap(), 0, "{name}: no reseed");
            drop(transport);
            // Unblock the server if the client never made the second call.
            let _ = std::net::TcpStream::connect(addr);
            server.join().unwrap();
        }
    }

    // ----- Chunked capture (lock-contention hardening) -----------------------------------
    //
    // The capture path used to wrap the ENTIRE backlog (read → encode → encrypt → insert for
    // every row since the watermark) in ONE `BEGIN IMMEDIATE`. On a first sync that is
    // hundreds of thousands of rows holding the file's only write lock, which starved both
    // the app's own writer and the audio backfill walk (both timed out at 10s on the owner's
    // boot log). Capture now commits ONE CHUNK PER TRANSACTION and advances the push
    // watermark inside that same transaction — the push-side mirror of `pull_direction`'s
    // per-changeset commit. These tests pin the two properties that makes correct: the
    // watermark never advances past a `db_version` group that is only partly captured, and an
    // interrupted capture resumes without losing a row.

    /// A value big enough that a couple of rows fill one `CHUNK_PLAINTEXT_BUDGET` chunk, so a
    /// handful of statements produces a MULTI-chunk backlog without inserting 15k rows.
    fn big_value(tag: char) -> String {
        std::iter::repeat_n(tag, 200_000).collect()
    }

    /// Every row currently staged in the outbox, decrypted back to plaintext change rows in
    /// `client_seq` order — the "what did capture actually stage" oracle.
    fn captured_rows(
        conn: &Connection,
        cipher: &ChangesetCipher,
        client_id: Uuid,
    ) -> Vec<ChangeRow> {
        let entries: Vec<(i64, Vec<u8>)> = {
            let mut stmt = conn
                .prepare("SELECT client_seq, ciphertext FROM _yapstack_outbox ORDER BY client_seq")
                .unwrap();
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        };
        let mut rows = Vec::new();
        for (seq, blob) in entries {
            let pt = cipher.decrypt(client_id, seq, &blob).unwrap();
            rows.extend(Changeset::decode(&pt).unwrap().rows);
        }
        rows
    }

    /// Identity of a change row for set/multiset comparisons (the payload is bound to it).
    fn row_key(r: &ChangeRow) -> (String, Vec<u8>, String, i64, i64) {
        (
            r.table.clone(),
            r.pk.clone(),
            r.cid.clone(),
            r.db_version,
            r.seq,
        )
    }

    /// Make the NEXT outbox insert past `after` entries fail, simulating a crash/failure in
    /// the middle of a multi-chunk capture. Pure SQL so no test-only hook exists in the
    /// production path.
    fn poison_outbox_after(conn: &Connection, after: i64) {
        conn.execute_batch(&format!(
            "CREATE TRIGGER outbox_boom BEFORE INSERT ON _yapstack_outbox \
             WHEN (SELECT count(*) FROM _yapstack_outbox) >= {after} \
             BEGIN SELECT RAISE(ABORT, 'simulated capture interruption'); END;"
        ))
        .unwrap();
    }

    fn unpoison_outbox(conn: &Connection) {
        conn.execute_batch("DROP TRIGGER outbox_boom;").unwrap();
    }

    #[test]
    fn chunk_watermark_stops_at_the_last_closed_db_version_group() {
        // The watermark means "every local row at or below this db_version is captured", so a
        // chunk may only commit a version whose ENTIRE group it holds. Rows arrive ordered by
        // (db_version, seq).
        let row = |db_version: i64, seq: i64| ChangeRow {
            table: "kv".into(),
            pk: vec![seq as u8],
            cid: "v".into(),
            val: Value::Text("x".into()),
            col_version: 1,
            db_version,
            site_id: None,
            cl: 1,
            seq,
        };

        // No next chunk → the chunk closes its last group.
        let chunk = vec![row(4, 0), row(7, 0)];
        assert_eq!(chunk_commit_watermark(&chunk, None), Some(7));
        // Next chunk starts a HIGHER version → the last group closed here too.
        assert_eq!(chunk_commit_watermark(&chunk, Some(9)), Some(7));
        // Next chunk CONTINUES version 7 → only version 4 is fully captured.
        assert_eq!(chunk_commit_watermark(&chunk, Some(7)), Some(4));
        // The whole chunk is one still-open group → nothing may be committed.
        let one_group = vec![row(7, 0), row(7, 1)];
        assert_eq!(chunk_commit_watermark(&one_group, Some(7)), None);
        // Empty chunk (never planned, but the helper must stay total).
        assert_eq!(chunk_commit_watermark(&[], Some(1)), None);
    }

    #[test]
    fn capture_resumes_after_an_interrupted_chunk_without_loss() {
        // A failure part-way through a multi-chunk capture now leaves the EARLIER chunks
        // committed (that is the whole point — the lock is released at every chunk). The
        // invariant that replaces all-or-nothing: the next run re-reads from the last
        // committed chunk's watermark and stages every remaining row. Nothing is lost, and any
        // re-capture is bounded to the interrupted chunk / straddled group.
        let dev = CrsqlDb::open_in_memory().unwrap();
        make_kv(&dev);
        let conn = dev.conn();
        let cid = state::client_id(conn).unwrap();
        let cipher = f1_cipher();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);

        // 9 separate statements → 9 distinct db_versions, each ~200 KiB → several chunks.
        for (i, tag) in "abcdefghi".chars().enumerate() {
            conn.execute(
                "INSERT INTO kv(id,v) VALUES(?1,?2)",
                rusqlite::params![format!("k{i}"), big_value(tag)],
            )
            .unwrap();
        }
        let source: Vec<ChangeRow> = read_local_changes_since(conn, 0).unwrap().rows;
        assert!(
            plan_capture_chunks(source.clone()).len() >= 3,
            "fixture must span several chunks"
        );

        // Interrupt after two chunks are safely committed.
        ensure_outbox_table(conn).unwrap();
        poison_outbox_after(conn, 2);
        let err = enqueue_local(conn, &cipher, cid, sv, ev);
        assert!(err.is_err(), "the interrupted capture reports its failure");
        assert_eq!(
            conn.query_row("SELECT count(*) FROM _yapstack_outbox", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            2,
            "the chunks that committed BEFORE the failure survive it (per-chunk commit)"
        );
        let partial_wm = state::push_watermark(conn).unwrap();
        assert!(
            partial_wm > 0 && partial_wm < source.last().unwrap().db_version,
            "the watermark advanced with the committed chunks but not past them"
        );
        // Resume: a fresh run picks up exactly where the committed watermark left off.
        unpoison_outbox(conn);
        enqueue_local(conn, &cipher, cid, sv, ev).unwrap();
        let staged = captured_rows(conn, &cipher, cid);

        let want: std::collections::HashSet<_> = source.iter().map(row_key).collect();
        let got: std::collections::HashSet<_> = staged.iter().map(row_key).collect();
        assert_eq!(
            got, want,
            "no local row is lost or invented across the resume"
        );
        // Re-capture is allowed (cr-sqlite rows carry their own clock, so a re-applied row is
        // a no-op) but must stay BOUNDED — never a re-walk of the whole backlog.
        let duplicates = staged.len() - got.len();
        assert!(
            duplicates <= CHUNK_ROWS,
            "resume re-captured {duplicates} rows — must be bounded by one chunk"
        );

        // And a third run has nothing left to do: the watermark reached the tip.
        assert!(enqueue_local(conn, &cipher, cid, sv, ev)
            .unwrap()
            .is_empty());
        assert_eq!(
            state::push_watermark(conn).unwrap(),
            source.last().unwrap().db_version
        );
    }

    #[test]
    fn capture_watermark_never_splits_one_db_version_group() {
        // The dangerous case for a per-chunk watermark: ONE local transaction (one db_version)
        // authoring more rows than a chunk holds — exactly what the cutover backfill produces.
        // `read_local_changes_since` selects `db_version > watermark`, so committing a chunk's
        // max version while the group continues would silently DROP the group's tail. The
        // watermark therefore stays BELOW an open group, and the whole group is re-read.
        let dev = CrsqlDb::open_in_memory().unwrap();
        make_kv(&dev);
        let conn = dev.conn();
        let cid = state::client_id(conn).unwrap();
        let cipher = f1_cipher();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);

        // ONE transaction → ONE db_version carrying every row.
        conn.execute_batch("BEGIN;").unwrap();
        for (i, tag) in "abcdef".chars().enumerate() {
            conn.execute(
                "INSERT INTO kv(id,v) VALUES(?1,?2)",
                rusqlite::params![format!("k{i}"), big_value(tag)],
            )
            .unwrap();
        }
        conn.execute_batch("COMMIT;").unwrap();

        let source: Vec<ChangeRow> = read_local_changes_since(conn, 0).unwrap().rows;
        let versions: std::collections::HashSet<i64> =
            source.iter().map(|r| r.db_version).collect();
        assert_eq!(versions.len(), 1, "fixture is one db_version group");
        let chunks = plan_capture_chunks(source.clone());
        assert!(chunks.len() >= 2, "fixture must straddle a chunk boundary");

        // Interrupt mid-group: entries are staged, but the watermark must NOT move — the group
        // is still open, so the next run must re-read all of it.
        ensure_outbox_table(conn).unwrap();
        poison_outbox_after(conn, 2);
        assert!(enqueue_local(conn, &cipher, cid, sv, ev).is_err());
        assert_eq!(
            state::push_watermark(conn).unwrap(),
            0,
            "the watermark never advances into a partly-captured db_version group"
        );

        // Resume re-reads the WHOLE group; nothing is missing.
        unpoison_outbox(conn);
        enqueue_local(conn, &cipher, cid, sv, ev).unwrap();
        let staged = captured_rows(conn, &cipher, cid);
        let want: std::collections::HashSet<_> = source.iter().map(row_key).collect();
        let got: std::collections::HashSet<_> = staged.iter().map(row_key).collect();
        assert_eq!(got, want, "every row of the straddling group is captured");
        assert_eq!(
            state::push_watermark(conn).unwrap(),
            source[0].db_version,
            "the group's version is committed only once the group is fully captured"
        );
    }

    #[test]
    fn capture_reads_the_backlog_in_pieces_and_misses_no_write_made_in_between() {
        // One transaction, so one db_version spans every piece.
        let (dir, dev) = capture_backlog_fixture("capture-pieces", 24, 200_000, 24);
        let conn = dev.conn();
        let cid = state::client_id(conn).unwrap();
        let cipher = f1_cipher();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);
        let app = CrsqlDb::open(dir.join("cap.db")).unwrap();
        let mut written = false;
        enqueue_local_with(conn, &cipher, cid, sv, ev, &WriteTurnstile::new(), || {
            if !std::mem::replace(&mut written, true) {
                // A row already captured, one still to come, and a new one.
                app.conn()
                    .execute_batch(
                        "UPDATE kv SET v = 'edited' WHERE id IN ('k0', 'k23'); \
                         INSERT INTO kv(id, v) VALUES ('new', 'new');",
                    )
                    .unwrap();
            }
        })
        .unwrap();

        let staged = captured_rows(conn, &cipher, cid);
        let mut last = std::collections::BTreeMap::new();
        for r in &staged {
            last.insert(r.pk.clone(), r.val.clone());
        }
        let now: std::collections::BTreeMap<_, _> = read_local_changes_since(conn, 0)
            .unwrap()
            .rows
            .into_iter()
            .map(|r| (r.pk, r.val))
            .collect();
        assert_eq!(now.len(), 25);
        assert!(
            last == now,
            "the capture ends with every row's current value"
        );
        assert_eq!(staged.len(), 26, "only k0 is sent twice");
        assert!(enqueue_local(conn, &cipher, cid, sv, ev)
            .unwrap()
            .is_empty());
        drop((app, dev));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn writes_made_just_after_the_last_read_wait_for_the_next_capture() {
        let (dir, dev) = capture_backlog_fixture("capture-tail", 1, 10, 1);
        let conn = dev.conn();
        let cid = state::client_id(conn).unwrap();
        let cipher = f1_cipher();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);
        // Two versions: the capture never passes the newest, so one alone can't be skipped.
        let app = CrsqlDb::open(dir.join("cap.db")).unwrap();
        crate::change::AFTER_LAST_READ.set(Some(Box::new(move || {
            for id in ["late", "later"] {
                app.conn()
                    .execute("INSERT INTO kv(id, v) VALUES (?1, 'x')", [id])
                    .unwrap();
            }
        })));

        enqueue_local(conn, &cipher, cid, sv, ev).unwrap();
        assert_eq!(captured_rows(conn, &cipher, cid).len(), 1);
        enqueue_local(conn, &cipher, cid, sv, ev).unwrap();
        assert_eq!(captured_rows(conn, &cipher, cid).len(), 3);
        drop(dev);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_capture_cut_short_after_any_chunk_of_any_piece_loses_nothing() {
        let cipher = f1_cipher();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);
        for committed in 1.. {
            // One transaction, so no chunk but the last closes its db_version.
            let (dir, dev) = capture_backlog_fixture("capture-cut", 12, 200_000, 12);
            let conn = dev.conn();
            let cid = state::client_id(conn).unwrap();
            ensure_outbox_table(conn).unwrap();
            poison_outbox_after(conn, committed);
            let cut_short = enqueue_local(conn, &cipher, cid, sv, ev).is_err();
            unpoison_outbox(conn);
            enqueue_local(conn, &cipher, cid, sv, ev).unwrap();
            let sent: std::collections::HashSet<_> = captured_rows(conn, &cipher, cid)
                .into_iter()
                .map(|r| r.pk)
                .collect();
            assert_eq!(sent.len(), 12, "cut short after {committed} chunks");
            drop(dev);
            let _ = std::fs::remove_dir_all(&dir);
            if !cut_short {
                assert!(committed > 4, "the fixture must span several pieces");
                break;
            }
        }
    }

    #[test]
    fn a_row_too_big_to_push_is_held_whole_when_its_columns_are_in_different_pieces() {
        let dev = CrsqlDb::open_in_memory().unwrap();
        let conn = dev.conn();
        conn.execute_batch(
            "CREATE TABLE kv(id TEXT PRIMARY KEY NOT NULL, first TEXT, second TEXT); \
             SELECT crsql_as_crr('kv');",
        )
        .unwrap();
        let insert = "INSERT INTO kv(id, first, second) VALUES (?1, ?2, ?3)";
        conn.execute(insert, ["fits", "a", "b"]).unwrap();
        let piece = "x".repeat(CAPTURE_READ_BYTES);
        let too_big = "x".repeat(held::MAX_ROW_BYTES);
        conn.execute(insert, ["big", &piece, &too_big]).unwrap();
        let cid = state::client_id(conn).unwrap();
        let cipher = f1_cipher();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);
        enqueue_local(conn, &cipher, cid, sv, ev).unwrap();

        let fits = conn
            .query_row("SELECT crsql_pack_columns('fits')", [], |r| {
                r.get::<_, Vec<u8>>(0)
            })
            .unwrap();
        let staged = captured_rows(conn, &cipher, cid);
        assert_eq!(staged.len(), 2);
        assert!(staged.iter().all(|r| r.pk == fits));
        assert_eq!(held::held_rows(conn).unwrap().len(), 1);
    }

    /// An unsent entry with such a row that no key opens is dropped before anyone can see what is
    /// in it, so the recovery that follows is the first to find the row.
    #[test]
    fn a_recovery_holds_a_row_too_big_to_push_whole_too() {
        let dev = CrsqlDb::open_in_memory().unwrap();
        let conn = dev.conn();
        conn.execute_batch(
            "CREATE TABLE kv(id TEXT PRIMARY KEY NOT NULL, first TEXT, second TEXT); \
             SELECT crsql_as_crr('kv');",
        )
        .unwrap();
        let insert = "INSERT INTO kv(id, first, second) VALUES (?1, ?2, ?3)";
        conn.execute(insert, ["fits", "a", "b"]).unwrap();
        // Read in different pieces.
        let piece = "x".repeat(CAPTURE_READ_BYTES);
        let too_big = "x".repeat(held::MAX_ROW_BYTES);
        conn.execute(insert, ["big", &piece, &too_big]).unwrap();
        let captured = crate::change::max_local_db_version(conn).unwrap();
        state::ensure_meta_table(conn).unwrap();
        state::set_push_watermark(conn, captured).unwrap();
        relay_history::send_whole_library(conn).unwrap();

        let cid = state::client_id(conn).unwrap();
        let cipher = f1_cipher();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);
        resend_missing(conn, &cipher, cid, sv, ev).unwrap();
        let fits: Vec<u8> = conn
            .query_row("SELECT crsql_pack_columns('fits')", [], |r| r.get(0))
            .unwrap();
        let staged = captured_rows(conn, &cipher, cid);
        assert_eq!(staged.len(), 2);
        assert!(staged.iter().all(|r| r.pk == fits));
        assert_eq!(held::held_rows(conn).unwrap().len(), 1);
    }

    #[test]
    fn a_recovery_leaves_a_write_since_the_capture_to_the_next_capture() {
        let dev = CrsqlDb::open_in_memory().unwrap();
        make_kv(&dev);
        let conn = dev.conn();
        let cid = state::client_id(conn).unwrap();
        let cipher = f1_cipher();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);
        let insert = "INSERT INTO kv(id, v) VALUES (?1, 'v')";
        conn.execute(insert, ["captured"]).unwrap();
        enqueue_local(conn, &cipher, cid, sv, ev).unwrap();
        let before = captured_rows(conn, &cipher, cid).len();
        conn.execute(insert, ["since"]).unwrap();
        relay_history::send_whole_library(conn).unwrap();
        resend_missing(conn, &cipher, cid, sv, ev).unwrap();
        // The captured note again, and no more.
        assert_eq!(captured_rows(conn, &cipher, cid).len(), 2 * before);
        enqueue_local(conn, &cipher, cid, sv, ev).unwrap();
        // The new one, once.
        assert_eq!(captured_rows(conn, &cipher, cid).len(), 3 * before);
    }

    #[test]
    fn capture_releases_the_write_lock_between_chunks() {
        // The owner-visible bug: while capture held ONE transaction across the whole backlog,
        // every other writer on the file (the app's db_service writer, the audio backfill
        // walk) sat on its busy_timeout and eventually failed with "database is locked".
        //
        // Deterministic model: after EVERY chunk commit, an independent connection with NO
        // busy wait must be able to take the write lock and commit, and must see the outbox
        // and push watermark advance chunk by chunk. Under the old single-transaction capture
        // the first such write fails immediately with SQLITE_BUSY. (An earlier version raced a
        // probe thread against the capture; SQLite's busy handler is not fair, so that version
        // was timing-dependent and flaked on CI runners.)
        let dir = std::env::temp_dir().join(format!("yapstack-capture-lock-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cap.db");
        let dev = CrsqlDb::open(&path).unwrap();
        dev.conn()
            .execute_batch("PRAGMA journal_mode=WAL;")
            .unwrap();
        make_kv(&dev);
        let conn = dev.conn();
        let cid = state::client_id(conn).unwrap();
        let cipher = f1_cipher();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);
        conn.execute_batch("CREATE TABLE probe_t(id INTEGER PRIMARY KEY, n INTEGER);")
            .unwrap();
        state::ensure_meta_table(conn).unwrap();
        ensure_outbox_table(conn).unwrap();

        // ~24 chunks of backlog.
        for i in 0..48 {
            conn.execute(
                "INSERT INTO kv(id,v) VALUES(?1,?2)",
                rusqlite::params![format!("k{i}"), big_value('x')],
            )
            .unwrap();
        }
        let total_chunks =
            plan_capture_chunks(read_local_changes_since(conn, 0).unwrap().rows).len();
        assert!(total_chunks >= 8, "fixture must be a MULTI-chunk backlog");

        // The stand-in for db_service's writer: zero patience, so it only succeeds if the
        // capture has genuinely released the write lock.
        let other = Connection::open(&path).unwrap();
        other.busy_timeout(std::time::Duration::ZERO).unwrap();
        let mut seen: Vec<(i64, i64)> = Vec::new();
        enqueue_local_with(conn, &cipher, cid, sv, ev, &WriteTurnstile::new(), || {
            let n = seen.len() as i64;
            other
                .execute_batch(&format!(
                    "BEGIN IMMEDIATE; INSERT INTO probe_t(n) VALUES({n}); COMMIT;"
                ))
                .expect("another writer must win the write lock between capture chunks");
            let staged: i64 = other
                .query_row("SELECT count(*) FROM _yapstack_outbox", [], |r| r.get(0))
                .unwrap();
            let wm = state::push_watermark(&other).unwrap();
            seen.push((staged, wm));
        })
        .unwrap();

        assert_eq!(
            seen.len(),
            total_chunks,
            "the hook runs once per committed chunk"
        );
        let staged: Vec<i64> = seen.iter().map(|o| o.0).collect();
        assert!(
            staged.windows(2).all(|w| w[1] > w[0]),
            "another connection must see the outbox fill up CHUNK BY CHUNK (saw {staged:?})"
        );
        let watermarks: std::collections::BTreeSet<i64> = seen.iter().map(|o| o.1).collect();
        assert!(
            watermarks.len() >= 2,
            "the push watermark must advance WITH the committed chunks, visibly to another \
             connection (saw {watermarks:?})"
        );
        let wins: i64 = other
            .query_row("SELECT count(*) FROM probe_t", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            wins as usize, total_chunks,
            "every interleaved write committed"
        );
        drop(other);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A WAL sync DB holding an uncaptured backlog of `rows` kv rows of `value_len` bytes,
    /// written `rows_per_tx` per transaction (one `db_version` each).
    fn capture_backlog_fixture(
        tag: &str,
        rows: usize,
        value_len: usize,
        rows_per_tx: usize,
    ) -> (std::path::PathBuf, CrsqlDb) {
        let dir = std::env::temp_dir().join(format!("yapstack-{tag}-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let dev = CrsqlDb::open(dir.join("cap.db")).unwrap();
        dev.conn()
            .execute_batch("PRAGMA journal_mode=WAL;")
            .unwrap();
        make_kv(&dev);
        let conn = dev.conn();
        conn.execute_batch("CREATE TABLE probe_t(id INTEGER PRIMARY KEY, n INTEGER);")
            .unwrap();
        state::ensure_meta_table(conn).unwrap();
        ensure_outbox_table(conn).unwrap();
        let value: String = std::iter::repeat_n('x', value_len).collect();
        let mut insert = conn.prepare("INSERT INTO kv(id,v) VALUES(?1,?2)").unwrap();
        for batch in (0..rows).collect::<Vec<_>>().chunks(rows_per_tx) {
            conn.execute_batch("BEGIN").unwrap();
            for i in batch {
                insert
                    .execute(rusqlite::params![format!("k{i}"), value])
                    .unwrap();
            }
            conn.execute_batch("COMMIT").unwrap();
        }
        drop(insert);
        (dir, dev)
    }

    #[test]
    fn a_writer_waiting_mid_backlog_gets_the_next_turn_before_the_next_chunk() {
        // SQLite's busy handler is not fair: capture re-takes the write lock microseconds
        // after each commit, while a waiting writer only re-polls every few to ~100 ms, so
        // across a long backlog that writer can time out. With the write turnstile, a writer
        // that starts waiting while the turn is held mid-backlog must be served before
        // capture's NEXT chunk, and must then find the SQLite lock free (zero busy wait).
        //
        // Deterministic: the writer is known to be queued (`waiting() == 1`) before the turn
        // it waits behind is released, and capture draws its next ticket only after that.
        let (dir, dev) = capture_backlog_fixture("capture-fair", 48, 200_000, 1);
        let path = dir.join("cap.db");
        let conn = dev.conn();
        let cid = state::client_id(conn).unwrap();
        let cipher = f1_cipher();
        let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);
        let total_chunks =
            plan_capture_chunks(read_local_changes_since(conn, 0).unwrap().rows).len();
        assert!(total_chunks >= 8, "fixture must be a MULTI-chunk backlog");
        let cut_in_after = total_chunks / 2;

        let turnstile = WriteTurnstile::new();
        let mut committed = 0usize;
        let staged_when_served = std::thread::scope(|s| {
            let mut competitor = None;
            enqueue_local_with(conn, &cipher, cid, sv, ev, &turnstile, || {
                committed += 1;
                if committed != cut_in_after {
                    return;
                }
                // Stand-in for "a writer holds the turn mid-backlog": the competitor arrives
                // while the turn is taken and has to queue for it.
                let held = turnstile.acquire();
                let (turnstile, path) = (&turnstile, &path);
                competitor = Some(s.spawn(move || {
                    let other = Connection::open(path).unwrap();
                    other.busy_timeout(std::time::Duration::ZERO).unwrap();
                    let _turn = turnstile.acquire();
                    other
                        .execute_batch("BEGIN IMMEDIATE; INSERT INTO probe_t(n) VALUES(1); COMMIT;")
                        .expect("the served writer must find the write lock free");
                    other
                        .query_row("SELECT count(*) FROM _yapstack_outbox", [], |r| {
                            r.get::<_, i64>(0)
                        })
                        .unwrap()
                }));
                while turnstile.waiting() < 1 {
                    std::thread::yield_now();
                }
                drop(held);
            })
            .unwrap();
            competitor.expect("competitor spawned").join().unwrap()
        });

        assert_eq!(
            staged_when_served as usize, cut_in_after,
            "the waiting writer must run after chunk {cut_in_after} commits and BEFORE capture \
             takes the lock for the next chunk"
        );
        assert_eq!(
            pending(conn).unwrap().entries as usize,
            total_chunks,
            "capture still stages every chunk after yielding its turn"
        );
        drop(dev);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Release-build measurement, not a gate: the longest a competing in-process writer
    /// (db_service's role: one autocommit write at a time, 10 s busy_timeout) waits while a
    /// large first-sync capture runs, with and without taking the write turnstile. Run with
    /// `cargo test --release -p yapstack-sync --lib -- --ignored --nocapture
    /// capture_competing_writer_wait` (`YAPSTACK_BENCH_ROWS` sizes the backlog).
    #[test]
    #[ignore = "benchmark; run in a release build"]
    fn capture_competing_writer_wait() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::{Duration, Instant};
        // Shaped like a real library's first sync: many small rows, ~5000-row chunks.
        let rows: usize = std::env::var("YAPSTACK_BENCH_ROWS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(300_000);
        for gated in [false, true] {
            let (dir, dev) = capture_backlog_fixture("capture-bench", rows, 64, 100);
            let path = dir.join("cap.db");
            let conn = dev.conn();
            let cid = state::client_id(conn).unwrap();
            let cipher = f1_cipher();
            let (sv, ev) = (SYNC_SCHEMA_VERSION as i32, CRSQLITE_ENGINE_VERSION as i32);
            let turnstile = WriteTurnstile::new();
            let done = AtomicBool::new(false);
            let (capture_time, chunks, waits, failures) = std::thread::scope(|s| {
                let writer = s.spawn(|| {
                    let other = Connection::open(&path).unwrap();
                    other.busy_timeout(Duration::from_secs(10)).unwrap();
                    let mut waits = Vec::new();
                    let mut failures = 0usize;
                    while !done.load(Ordering::Acquire) {
                        let t = Instant::now();
                        let turn = gated.then(|| turnstile.acquire());
                        let r = other.execute("INSERT INTO probe_t(n) VALUES(1)", []);
                        drop(turn);
                        waits.push(t.elapsed());
                        if r.is_err() {
                            failures += 1;
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    (waits, failures)
                });
                let t = Instant::now();
                let n = enqueue_local_with(conn, &cipher, cid, sv, ev, &turnstile, || {})
                    .unwrap()
                    .len();
                let capture_time = t.elapsed();
                done.store(true, Ordering::Release);
                let (waits, failures) = writer.join().unwrap();
                (capture_time, n, waits, failures)
            });
            let mut sorted = waits;
            sorted.sort();
            let pct = |p: f64| sorted[((sorted.len() - 1) as f64 * p) as usize];
            println!(
                "turnstile={gated}: capture {chunks} chunks in {capture_time:?}; competing \
                 writes={} failures={failures} p50={:?} p99={:?} max={:?}",
                sorted.len(),
                pct(0.5),
                pct(0.99),
                sorted.last().unwrap(),
            );
            drop(dev);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
