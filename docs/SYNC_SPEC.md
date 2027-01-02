<!-- SPDX-License-Identifier: AGPL-3.0-only -->
# YapStack Sync — System Specification (v1, as built)

> **Status:** Descriptive-normative, 2026-09-10; aligned with the code as built for
> merge on 2026-09-29 (§14 rows carry their landing commits, §17 is executed). This
> document specifies the sync system **as it exists on `feat/sync-relay-skeleton`** and is the single in-repo
> reference for what the system does, what it promises the user, and where the
> implementation departs from the earlier design documents. Cryptographic
> constructions remain normative in [`CRYPTO_SPEC.md`](CRYPTO_SPEC.md); this document
> never restates a LOCKED construction, it cites it.
>
> **Why this exists.** The design research was fragmented: the architecture decision
> report (`YAPSTACK_SYNC_ARCHITECTURE.md`, "World B") lives outside the repository and
> is what every `architecture §N` reference in code comments and in CRYPTO_SPEC points
> at; the remediation plan and adversarial review findings were untracked working files;
> three plan documents under `docs/plans/` each describe a slice. §13 folds those into
> one place and §14 records every divergence so the simplification pass that follows can
> cut against a spec instead of against folklore.
>
> **How to read it.** §1–§2 are the product contract. §3–§11 are the system as built,
> one subsystem per section, with file pointers. §12 lists the invariants the tests
> pin. §13 maps the old documents onto this one. §14 is the divergence register.
> §15 records the owner's decision on each edge case (ratified 2026-09-10) and §17 the
> resulting plan — a fixed-scope simplification pass, then the feature slices — with what
> landed and what is still held for a decision.

---

## 1. Product posture and user-facing contract

### 1.1 Posture (unchanged from the decision report)

1. **On-device merge, blind relay, end-to-end encrypted.** Every device runs the
   cr-sqlite CRDT engine and merges locally. The relay stores and fans out opaque
   encrypted changesets and encrypted audio blobs. It never decrypts, never runs the
   CRDT engine, and makes no outbound calls except to the storage and database the
   operator configures.
2. **No server-side content features.** No hosted search, no server AI over content,
   no server-rendered pages.
3. **Self-host is the maximum tier.** No feature gating; entitlements are quantitative
   limits only and resolve to unlimited on self-host.
4. **Password-only auth in v1.** OAuth is deferred because it yields no key material.
5. **Lost password + lost recovery code = unrecoverable data.** No server-side reset.
6. **Errors surface verbatim; nothing auto-routes or falls back.**

### 1.2 What a user can do today

| Capability | Status | Where |
|---|---|---|
| Create an account on a relay (email + password), forced recovery-code capture | Shipped | Setup wizard, `sync_signup` |
| Point the app at a self-hosted relay (typed probe, advisory version gap, "use anyway") | Shipped | Wizard server step, `sync_probe` |
| Sign a second device in with a **proof of possession** of its device key; it waits as **pending** until an existing device approves it | Shipped | Wizard account + approval steps, `sync_login_*`, CRYPTO_SPEC A10 |
| Approve a device by comparing the device fingerprint and the roster **security code** on both screens | Shipped | `DeviceApprovalDialog`, `sync_approve_device` |
| Sign in with the recovery code when the password is lost; a new device admits itself to the roster (no approver needed) | Shipped | `sync_recover`, CRYPTO_SPEC A7 |
| Turn sync on: the live database becomes CRDT-tracked, history is captured, the drain starts | Shipped | Wizard turn-on step, `sync_enable` |
| Steady-state sync of sessions, transcripts, notes, folders, tags, chat, dictation, audio-part rows | Shipped | Drain, §6 |
| Follow a session that is **recording on another device** live (read-only) | Shipped | `NoteDetailView` remote-live branch, §8 |
| Audio backup: new recordings and dictations upload in the background; the existing library backfills | Shipped | Audio lane, §7 |
| Play audio recorded elsewhere: fetch on demand with progress, cancel, disk precheck | Shipped | `audio_prepare_part`, §7.4 |
| See status everywhere: settings status line, sidebar glyph, device list, toasts | Shipped | §10 |
| See and retry **unreadable** (undecryptable) peer changes; retried by themselves when the device gets another key (§6.4) | Shipped | `UnreadableChangesWarning`, `sync_retry_crypto_quarantine` |
| Clear downloaded (fetched) audio | Shipped | `audio_cache_clear` |
| Sign out (keeps the account anchor so re-sign-in is not TOFU); change server (= sign out) | Shipped | `sync_sign_out` |
| Forget an account on this device (the saved salt no longer stops a sign-in; the anchor stays, marked forgotten, for a sign-in to the same tenant or salt) | Shipped, on the "Stopped for your safety" screen, behind "The server was set up again" and an explanation | `sync_forget_account` |
| Turn sync **off** while staying signed in (and back on, resuming in place) | Shipped | `sync_disable`, Sync page "Turn off" |
| Change password (from Account, or offered right after a recovery sign-in) | Shipped | `sync_change_password`, CRYPTO_SPEC §4.3 + A9 |
| Remove another device from the account (it loses relay access; rejoining needs approval) | Shipped | `sync_remove_device`, device Details |
| Replace the recovery code from any approved device | Shipped | `sync_make_recovery_code`, `sync_activate_recovery_code`, CRYPTO_SPEC §16.7 (A14) |
| Rotate the vault key | **Not built**; design ratified 2026-12-28 | CRYPTO_SPEC §16 (A13) |
| Add a device by scanning a code or pasting a one-time link | Shipped (alpha.15), computers only | `PairDevice`, `sync_pairing.rs`, CRYPTO_SPEC §15 (A11) |
| Decline a join request | Shipped (alpha.15) | `DeviceApprovalDialog`, CRYPTO_SPEC §15.10 (A11) |
| Notice on other devices that a device was added | Shipped (alpha.15) | `yapstack-sync-client` `remembered.rs`, CRYPTO_SPEC §15.9 (A11) |
| Sync settings or AI connection keys across devices | **Not built**; not planned (§4.5, §15.H) | — |
| Share a note by private link | **Not built**; tables only | — |
| Bootstrap a large library from a snapshot instead of replaying history | **Not available in the app**; server routes + engine seam exist (§14 D10), design proposed (§15.F) | — |
| Keep syncing from an app build older than the relay's protocol version 2 | **Refused**: the sign-in succeeds but binds no device, the relay refuses to take or send content and the app must be updated (§11, A10) | — |
| Use a hosted relay | **None exists**; default server URL is empty | `DEFAULT_SYNC_SERVER_URL` |

### 1.3 What the relay can and cannot see

Unchanged from README and `self-hosting.md`, restated because the spec must be
self-contained:

- **Never:** note bodies, segments, sessions, folders, chat, dictation text, audio
  bytes, AI prompts, the password, any unwrapped key.
- **Yes:** email, auth verifier (a second hash), KDF salt, wrapped vault keys (inert),
  the signed device roster as an opaque blob plus its integer counter and epoch, device
  labels, platforms and states (pending/active/revoked), which device authored each
  changeset and its per-device sequence number, changeset count/size/timing, audio blob
  hashes and sizes with the part and session ids they belong to, sign-in challenges
  (random nonces bound to an email for five minutes), IP.
- **Can do:** deny service (withhold, delay, delete). Cannot decrypt, forge an
  approval, or alter content without the change failing authentication and landing in
  quarantine.

---

## 2. Build and deployment surface

| Item | Value |
|---|---|
| Desktop cargo feature | `sync` (off by default in a plain `tauri dev`; `pnpm check`'s `--all` does not enable it) |
| Release workflow | `release.yml` builds both platforms with `-f sync`; no tagged release has shipped from this branch yet |
| On-demand test builds | `sync-test-build.yml` |
| Feature-absent behaviour | Every `sync_*` command is unregistered; the frontend detects `Command sync_status not found` by full string equality and shows a "Not in this build" placeholder, no polling |
| Relay deploy | `deploy/docker-compose.yml`: `postgres:16`, `minio`, one-shot `minio-init`, one-shot `migrate` (owner DSN), `server` (serves as non-owner `yapstack_app`) |
| Relay config | `yapstack-relay.toml` rendered by `entrypoint.sh` from `.env`; `[limits]` absent on self-host |
| Client gate | `pnpm check`, `cargo clippy --workspace --all-targets --features yapstack-desktop/sync --tests -- -D warnings`, `cargo test -p yapstack-desktop -p yapstack-schema --features yapstack-desktop/sync` |
| Server live tests | `DATABASE_URL=… cargo test -p yapstack-server -- --ignored` against a real Postgres (MinIO optional) |

---

## 3. Components

```
apps/desktop/src/…              React front end
  lib/sync.ts                     IPC contract + pure display helpers (hand-typed, feature-independent)
  lib/syncDisplay.ts              deriveSyncDisplay — the one status derivation
  components/sync/SyncTab.tsx     Settings → Sync page (§10.1), with SyncStatusCard.tsx and SyncDevices.tsx
  components/sync/SyncSetupWizard.tsx  guided setup (§10.2)
  components/sync/DeviceApprovalDialog.tsx  approver's ceremony
  components/sync/RecoveryCode.tsx  the recovery code's row, notices and replacement dialog
  components/SyncStatusGlyph.tsx  sidebar glyph + app-wide poll + approval toast
  stores/appStore.ts              syncConfig (persisted, no secrets), syncStatus, relayConn, sync://applied refresh
apps/desktop/src-tauri/src/sync.rs   desktop integration: credential store, ceremonies, audio uploads, what the shared cutover and loop need from the app, commands
crates/yapstack-sync-client       shared by the apps: session type and its sealed file, device identity, turning sync on (cutover, recovery, account binding), relay requests, renewing the sign-in, the sync loop, sync status and wake-ups, what a device remembers about each account and its recovery codes, probe, version check, key wrapping, device-list checks
crates/yapstack-sync              engine: library conversion, CRR schema migration, outbox, quarantine, cascade/uniqueness, audio queue + fetch, transport
crates/yapstack-crypto            RustCrypto implementation of CRYPTO_SPEC (+ KATs)
crates/yapstack-common            wire DTOs shared by client and relay (auth.rs, sync.rs)
crates/yapstack-entitlements      Limit types, AllowAll / StoredLimits, admin wire types
crates/yapstack-server            the blind relay (axum + sqlx + Postgres, S3 presigning)
deploy/                           compose stack, Dockerfile, entrypoint, postgres-init
```

The vendored cr-sqlite v0.16.3 is statically linked by `crates/yapstack-sync/build.rs`
and initialised **per connection** (never `sqlite3_auto_extension`), so the app's
ordinary connections are unaffected.

---

## 4. Data model

### 4.1 Synced tables

Exactly these twelve tables are converted to cr-sqlite CRRs at cutover
(`schema::SYNC_TABLES`): `sessions`, `segments`, `notes`, `note_versions`, `folders`,
`session_folders`, `chat_messages`, `dictation_history`, `tags`, `session_tags`,
`session_audio_parts`, `shares`. Every one has a TEXT UUID primary key (two composite
UUID junctions). Everything else (`*_fts*`, embeddings, `pending_audio_deletions`,
`_sqlx_migrations`, `sqlite_sequence`, and every `_yapstack_*` table) is local-only.

These twelve are the first `CUTOVER_SYNC_TABLE_COUNT` entries of `SYNC_TABLES` and are
the only tables at sync capability level 0. A table added later is appended to
`SYNC_TABLES` and, if it needs more than level 1, listed in `GATED_SYNC_TABLES`. Any
other table defaults to `TABLE_READINESS_LEVEL` (1), so a table nobody listed still never
reaches a peer without the table-readiness quarantine (§9.3, ADR 0006 §5.4). No table may
need more than the build's own `SYNC_CAPABILITY_LEVEL`, or every device running it would
block its own floor raise (`schema::no_table_needs_more_than_this_build_reports`).

A table joins with a `CreateSyncTable` migration (§4.3), the `SYNC_TABLES` entry, a
`CASCADE_DELETE` entry if it is a child, and a line here. Features that write it are
gated in the UI on the floor the relay last returned (`syncCapabilityFloorReached`, §6.7);
that gate is UX only, and the push path holds the rows regardless (§9.3).

The CRR rebuild (`schema::derive_rebuild_body`) strips FK constraints, non-PK UNIQUE
indexes and CHECKs, and gives NOT-NULL-no-default columns a synthetic default. Two
app-layer passes reinstate what was stripped after each converged merge:

- `cascade::cascade_gc` — ON DELETE CASCADE / SET NULL, keyed on **proven** parent
  deletes (clock-table sentinel), never on mere absence.
- `uniqueness::enforce_uniqueness` — the three dropped UNIQUEs (`notes.session_id`,
  `tags.name` NOCASE, `session_audio_parts(session_id, part_index)`), resolved to a
  deterministic winner from **proven-merged** columns; losers tombstone through the CRDT.

**The iPhone's library** (`yapstack-mobile-ffi`, feature `sync`). All its writes go
through one `Writer`, which uses cr-sqlite only once the library is synced and takes the
process write turn. Deleting a session deletes its rows in every child table in the same
transaction, so they reach other devices without waiting for `cascade_gc`. A migration
that fails stops the open, as in an unsynced phone library.

### 4.2 Local sync bookkeeping (never synced)

| Table | Holds |
|---|---|
| `_yapstack_sync_meta` | `client_id` (unused in production; the keychain identity wins), `pull_watermark`, `push_watermark`, `client_seq`, `seq_reconciled`, `bound_tenant_id` |
| `_yapstack_sync_prep` | `schema_version` marker that the live DB has been CRR-prepared |
| `_yapstack_outbox` | encrypted, chunked local changesets awaiting ack; an entry is deleted once acked (§6.3) |
| `_yapstack_held_rows` | keys of local rows with a value too big to push (§6.3) |
| `_yapstack_pending_changes` | schema-gap quarantine (decrypted rows for tables that aren't a CRR here yet, or for unknown columns; clock intact) |
| `_yapstack_crypto_quarantine` | undecryptable pulled changesets (ciphertext, durable, retryable), kept once for each `changeset_seq`, author's `(client_id, client_seq)` and sealed bytes: after a restore another change can have the same numbers |
| `_yapstack_relay_checkpoints` | one per hour: a `changeset_seq`, the change found there and its hash, and the local `db_version` through which the relay then held everything (§6.4.1) |
| `_yapstack_unreturned_acks` | this device's acknowledged changes the pull hasn't returned yet |
| `_yapstack_relay_seen` | hashes of the rows the relay delivered during a recovery; empty otherwise |
| `_yapstack_audio_upload_queue` | audio upload state machine per part |

Every one of them is created when the app opens a synced library, before it can save
(`schema::ensure_local_tables`). A save that loads a search table while the table list is
changing fails, so sync never creates them while the app is in use.

### 4.3 Schema evolution on a CRR database

Migrations (`yapstack-schema`) carry a `kind` (ADR 0006 §1). On a CRR database the runner
(`yapstack_schema::run_migrations`) treats them as follows; on a non-CRR database every kind
is applied plainly.

- **`Plain`**: a single `ALTER TABLE <sync_table>` is routed through `crsql_alter`;
  any other statement that names a sync table is refused.
- **`SyncIndex`**: only `CREATE INDEX IF NOT EXISTS … ON <sync_table>(…)`, plus
  `DROP INDEX IF EXISTS <name>` when the same migration re-creates `<name>`; no SQL
  comments. Names are bare `idx_[a-z0-9_]+` identifiers (no quotes, no schema prefix,
  never `__crsql`) and tables bare sync-table names; a DROP target must be absent or a
  declared, non-UNIQUE index on the table its re-create names. Applied plainly (an index touches no rows, columns or clocks, so CRR
  triggers stay current). Every UNIQUE index is refused on every database, even one
  over the PK: the vendored cr-sqlite rejects any UNIQUE index whose origin isn't the
  PRIMARY KEY, and cutover drops UNIQUE indexes, so a fresh DB never holds one.
- **`CreateSyncTable { table }`**: a synced table added after cutover. `table` must be a
  `SYNC_TABLES` entry past the cutover set. The SQL is exactly one
  `CREATE TABLE IF NOT EXISTS <table>(…)` (bare name), then only guarded, non-UNIQUE
  `CREATE INDEX IF NOT EXISTS … ON <table>(…)` statements (the `SyncIndex` index rules).
  Refused on every database before any DDL: SQL comments, a `;` inside quotes (the
  statements are split on `;`), `UNIQUE` anywhere (the rebuild strips it; uniqueness is
  app-layer), and an index name another table already holds (`IF NOT EXISTS` matches on
  the name alone, so the CREATE would be a no-op; this index rule applies to `SyncIndex`
  too). On a CRR database the runner creates the table, converts it with
  `schema::ensure_crr` (the rebuild under BEGIN IMMEDIATE, then `crsql_as_crr`, which
  backfills clocks for rows already there, under its own BEGIN IMMEDIATE, with
  `foreign_keys` put back as it was), then creates the indexes and records the
  migration in one transaction. Recording is last and every step is idempotent, so a
  run cut short anywhere reruns. On a non-CRR database it applies plainly and cutover
  converts the table.
  - **Presence check.** #133's fallback records a failed run when
    `schema_effects_present` finds the migration's table and every index its SQL
    declares by name, and on a CRR database the table is a CRR with current triggers.
  - A run that isn't recorded reports its migration for lane status
    (`syncTableSetupFailures`, §6.7) and the next launch tries again. Peers' rows for the
    table wait in the schema quarantine meanwhile (I-NT1).
  - **Boot heal.** At drain start, before the column heals below and under the write
    turnstile, `schema::ensure_sync_tables_crr` converts any `SYNC_TABLES` table that
    exists but isn't a CRR: a backstop for a run that stopped or failed between CREATE
    and conversion, which the migration's own rerun at launch normally finishes first. A
    build without sync never records a `CreateSyncTable` on a CRR database (its presence
    check can't confirm the CRR triggers), so it can't leave one recorded but unconverted.
    It does nothing on a non-CRR database and, like cutover, stops at the first table
    that fails. Then each reported migration whose presence check now passes leaves the
    report; one whose indexes are still missing stays until a restart reruns it, so the
    notice never clears while setup is unfinished.

- **`SyncTrigger`**: the app's own triggers on sync tables and the local-only tables they
  fill (ADR 0015 §3). Applied plainly: a trigger touches no rows, columns or clocks. On every
  database the runner refuses and rolls back one that wrote a row, and in a sync build one
  that changed a sync table, its indexes or a `__crsql` trigger. A trigger's body writes
  only local tables, so a merged change is indexed here and never published again. The body
  names no sync table either: cutover's DROP and RENAME fail while a trigger refers to one.
  The runner refuses a migration that leaves a trigger whose body names one.

**Indexes survive cutover.** The rebuild (`schema::transform_and_crrify`) captures each
table's declared non-UNIQUE indexes from `sqlite_master` (never `sqlite_autoindex_*`,
never UNIQUE) and replays them after the RENAME, alongside the app triggers. Builds
before this dropped every secondary index at cutover; migration v18 (`SyncIndex`)
re-declares every synced-table secondary index with `IF NOT EXISTS` to restore them on
those databases (I-NT2). `IF NOT EXISTS` matches on the name only, so v18 drops and
re-creates the two indexes whose shape has history (`idx_chat_messages_session`, v7's
two-column shape; `idx_tags_name`, see below). A new index on a synced table is a
`SyncIndex` migration.

The rebuild does not carry a column `COLLATE` over, so after cutover `tags.name`
compares BINARY rather than NOCASE (open follow-up: tag de-duplication by name becomes
case-sensitive). v18 declares `idx_tags_name` as `tags(name COLLATE NOCASE)`, so the
index itself stays NOCASE through cutover and serves `getTagByName`'s explicit
`COLLATE NOCASE` lookup either way.

#### Column additions that must be CRR-tracked

`schema::OUT_OF_BAND_ALTERS` lists every column the front end historically added at
runtime (`segments.speaker_id`, `sessions.recording_device_id`, six `chat_messages`
columns). At cutover and at every drain start they are applied through the
`crsql_alter` dance, and `heal_stale_crr_triggers` repairs tables whose triggers were
left at an old arity by a bare ALTER. The front end's `addColumnIfMissing` refuses to
bare-ALTER a CRR-tracked table and defers to this path.

**Columns with one kind of writer.** `segments.hidden` and `segments.keep_visible` hold the
user's choice and `segments.auto_hidden_by` the app's (ADR 0016), so last-writer-wins never
sets an automatic repair against the user. A peer that lacks the last two quarantines their
changes and shows the line until it updates; its own `hidden = 1` counts everywhere
(`tests/auto_hidden.rs`).

### 4.4 Attribution columns

`sessions.recording_device_id` (synced, nullable) = the recorder's device fingerprint.
It drives the remote-live view (§8) and the ownership-gated boot sweep in `db.rs`.

`dictation_history.recording_device_type` (synced, nullable) = the kind of device that made
the dictation (ADR 0017). It is written once and grants nothing. A peer that
lacks it quarantines its changes and keeps the rows (`tests/recording_device_type.rs`).

### 4.5 Settings

No setting travels over sync. The per-field classification below is the design record
(formerly the compile-checked `SETTINGS_SYNC_POLICY` table, deleted in the
simplification pass because nothing consumed it). If settings sync is ever built, it
starts from this list and secrets are vault-wrapped before any persistence that could
sync.

| Class | Fields |
|---|---|
| device-local, never synced | `selectedMicDeviceId`, `captureSource`, `selectedEngine`, `selectedModelSize`, `selectedParakeetVariant`, `diarizationEnabled`, `sidebarCollapsed`, `theme`, `showRecordingIndicator`, `analyticsEnabled`, `dictationDuckEnabled`, `dictationDuckAmount`, `audioSaveLocation`, `onboarding` |
| synced (plaintext-safe preferences) | `speakerNames`, `language`, `mixConfig`, `bufferMaxSeconds`, `silenceDurationMs`, `maxChunkSeconds`, `promptContextChars`, `promptDecaySilenceSeconds`, `shortcutBindings`, `audioExportFormat`, `mp3Bitrate`, `dictation`, `insights` |
| secret (must be vault-wrapped, never synced raw) | `aiConfig` (connection `apiKey` / `baseUrl`) |

### 4.6 Audio

Audio is not in the changeset stream. Each `session_audio_parts` row (and each
`dictation_history` row, which is its own part) maps to at most one encrypted blob in
object storage, addressed by the **part row UUID**, content-addressed on the ciphertext
SHA-256, and de-duplicated within a tenant with a mapping-count refcount (§7).

---

## 5. Identity, account and device lifecycle

### 5.1 Stores on the device

Three logical entries under keychain service `dev.yapstack.app.sync`:

| Entry | Survives sign-out | Contents |
|---|---|---|
| `identity-v1` | yes | `client_id` (UUIDv4 minted once per install) + Ed25519 signing seed |
| `account-anchor-v1:<sha256(address,email)>` | yes (`sync_forget_account` marks it forgotten; nothing deletes it) | tenant id, epoch, first-seen `salt_enc`, highest verified roster counter, roster fingerprint, the public key that roster was signed with (`list_key`, which stands for the vault key; missing in anchors of alpha.15 and earlier, filled in at start on a signed-in install), that roster's devices and the devices that left a saved roster (fingerprint and name). The address is the relay URL with scheme and host in lower case, the host in ASCII form, no final dot, default port or final slash; the email is in Unicode lower case. Anchors saved by earlier versions under another spelling of the same address or email are found and used, and moved to the current name at sign-out |
| session | no | server URL, email, vault key, epoch, tenant, access + refresh tokens, device fingerprint, `sync_enabled`, roster counter/fingerprint |

**Release builds** seal the session JSON under a random 32-byte wrapping key held in the
keychain (`session-key-v1`) and write the ciphertext to `sync-session.enc` (owner-only
mode on unix), AAD domain `yapstack.session.store.v2` binding the epoch, which is recorded beside the
key. While a session of another epoch is saved, the entry names both epochs
(`next_epoch`), so a stop halfway doesn't sign the device out. This exists
because Windows Credential Manager cannot hold the session blob. **Debug builds** use a
plaintext dev file and make zero keychain calls (macOS re-prompts on every rebuilt
binary). CRYPTO_SPEC §10 describes only the keychain; §14 D15 records this amendment.

An in-process cache fronts the store so the 1–5 s status poll never re-reads the
keychain. Session writes are field-merged under a lock (`update_session`) so a
command that captured the session before a network round-trip cannot clobber a
refresh token the drain rotated meanwhile.

**A failed read is never "signed out" or "no device".** It is an error: nothing is made,
saved, deleted or ended at the relay because of it, and the next call reads again. The person
sees "Couldn't read this device's password storage. Try again." An entry that was read but is
damaged counts as missing, and the next sign-in replaces it. Signing out, and answering No to the
question after pairing, work all the same, but the relay may then not be told.
`sync_paired_question` gives this error too, because a question may be waiting: a screen that
shows one keeps it, and one that opens offers Try again before anything else.

**Nobody is asked over and over.** On a Mac, reading or writing an entry can bring up a system
prompt. Only one at a time may do that, and Deny or Cancel is final: the storage isn't used again
until the person does something in sync, such as Try again, signing in or turning sync off. Until
then the status shows the error above. Which commands count as the person is decided in one place
(`sync_storage_gate.rs`), and a new one does unless it is listed as the app's own. An error that
means no prompt could be shown, and any error on Windows, passes by itself: later reads try again
without a prompt, and the start of sync does so after 5 seconds, then after twice as long each time
up to 10 minutes, unless sync was started or stopped meanwhile. The status poll shows a prompt only
to renew the sign-in. Tokens that couldn't be saved aren't renewed. Sync that can't be saved as off
stays on.

### 5.2 Signup (first device)

`sync_signup(server_url, email, password)`:

1. Fresh 16-byte `salt_enc`; Argon2id stretch; HKDF split → `auth_key`, `master_key`
   (CRYPTO_SPEC §2).
2. Fresh 32-byte vault key; fresh 20-byte recovery code → `recovery_key`,
   `recovery_auth_key` (§6.2).
3. Committing wraps of the vault key under `master_key` and `recovery_key` (§4.2).
4. Load-or-create the device identity; self-sign the epoch-0, counter-0 roster with
   `tenant_id = nil` (§7.5, accepted).
5. `POST /auth/signup` with `auth_key`, `recovery_auth_key`, salt, both wraps, the
   roster envelope (which also carries `label` and `platform` for the device index).
6. Store the session (`sync_enabled = false`) and the account anchor.
7. Return the recovery code **once**; the wizard forces copy, acknowledgement, and
   typed confirmation before it can be dismissed.

### 5.3 Login (additional or returning device)

Two rounds. `sync_login_begin(server_url, email)` fetches `salt_enc`; a known device
(anchor or session baseline present) compares it and reports `saltMismatch`, on which
the wizard **stops** ("Stopped for your safety") and never collects the password. The
same screen is the way past a relay that was set up again from nothing: "The server was
set up again" explains what forgetting means, and "Forget this account on this device"
marks the account's anchors forgotten and starts the sign-in again. A forgotten anchor no
longer stops a sign-in at the salt check, but it keeps its tenant, salt, list and removed
devices. The list a sign-in or recovery returns is compared with a forgotten anchor when it
is an account's first list (it names no tenant), when it is the forgotten tenant's, or, for
a password sign-in, when the salt is the forgotten one (an old list's vault key only unwraps
with the old salt). A recovery code unwraps the vault key without the salt, so there the relay
can choose both. Whatever the path, a list with a device that any anchor for this address and
email saw removed, forgotten or not, gets the restore prompt below and needs its separate
confirmation. That includes a newer list after the device was approved again from another
device: a removed device keeps the vault key until rotation (CRYPTO_SPEC §4.4) and can sign
such a list itself, so the two look the same. The prompt then says the device was removed
earlier and is on the list again, without mentioning a backup. This is what stops a relay that shows the salt screen on purpose and then serves
an old list. A
first-time device accepts the served salt (TOFU, residual §3.3).

`sync_login_finish(password)` derives `auth_key`, sends this device's `client_id`,
Ed25519 public key, label and platform **plus a proof of possession** — the
`login/begin` nonce signed with the device key (CRYPTO_SPEC A10) — receives tokens +
the password wrap + the signed roster, unwraps the vault key, **verifies the roster
signature and the counter against the cached floor**, and stores the session with
`sync_enabled = false`, unless this is a returning approved device with sync on (§5.8).
The relay verifies the proof against the stored key for a known
`client_id`, enrols an unknown device as `pending`, and leaves a known device untouched;
without a valid proof the token binds no device, and every write and content read is refused. The client
fails closed if the relay issues no nonce, refreshes a nonce older than 4 minutes
transparently (re-checking the salt), and retries a 401 once before reporting
"Incorrect password".

### 5.4 Approval ceremony

- While sync is off no drain renews the access token, so the status and the approval check
  do, one renewal at a time. If the relay refuses, the phase is `auth_expired`.
- The waiting device polls status every 3 s and shows its own fingerprint plus
  "Security code XXXX-XXXX-XXXX-XXXX · key vN" (roster fingerprint + epoch, §7.5.4).
- Every other signed-in device sees an "Approve new device" state, a persistent
  toast, and a row with **Review**. The approver's dialog shows the same code
  and requires the checkbox "I compared the codes on both devices and they match."
- `sync_approve_device(fingerprint)`: fetch the authoritative roster (`GET
  /devices/roster`), verify it, hard-fail if the relay's plaintext counter disagrees
  with the signed one, ratchet and persist the floor **before** mutating, discover the
  pending target by fingerprint from `GET /devices` (never as the membership source),
  carry the verified membership forward, hard-fail on any pubkey substitution, sign
  `counter + 1` at the current epoch, `PUT /devices/roster` with `active_devices`;
  retry once on 409.
- **No reply to an upload of the device list** (approving, removing, a recovery sign-in) doesn't
  say whether the relay stored it. No answer within 30 seconds and any 5xx count as no reply,
  because a proxy in front of the relay sends those too. The device reads the
  list again. If it is the one it signed, with the same signature over the same bytes, the
  upload worked. If it is still the list it built on, the same upload is sent once more; the
  relay takes a counter only once. Otherwise another device changed the list, and the command
  fails with the error of the upload.
- The waiting device notices it is listed as approved (`isSelfApproved`) on its next poll
  and advances.

**Declining.** `POST /devices/decline` lets an active
device turn a waiting one down, without a password. The relay sets the row to `revoked` with
`declined_at` and ends its sign-ins. The signed roster doesn't change. A device whose
recovery grant (§5.5) hasn't run out can't be declined (409 `recovering`): whoever has the
code can approve it anyway, and someone at an unlocked device must not be able to keep them
out. A decline takes the roster row lock that an approval takes, so the first to commit
wins and the other gets a 409: `already_approved` for a decline, `device_declined` for an
approval. Each request to join has a `request_id` in `GET /devices`, and a decline names the
one the person saw. A device that asks again gets a new id, so a late decline of its earlier
request is refused with 409 `request_changed`. Signing in again while already waiting is
still the same request. An approval names no request: it admits the same device with the same
key, which is what the person approving chose. The declined device finds `declined: true` next to its `revoked` status in
`GET /devices`, and once its access token has run out, the code `device_declined` in the 401
of `POST /auth/refresh`. Asking again is a new password sign-in: the same row becomes
`pending`. Recovery gets its grant as usual. A trigger clears `declined_at` in any statement
that moves the row out of `revoked`, and a constraint keeps it off every other row.

A second ceremony, which uses a one-time code, is specified in CRYPTO_SPEC §15 (A11). Its relay
routes sit next to these, and this ceremony stays.

### 5.5 Recovery

`sync_recover(server_url, email, code)` fetches a nonce from `login/begin`, sends this
device's identity and proof of possession (A10) with the recovery auth key, receives the recovery wrap, unwraps the vault key and verifies the
served roster. If this device is **not a roster member** it admits itself (CRYPTO_SPEC
A7): the verified membership is carried forward, this device is appended, the counter
advances by exactly one at the same epoch, the roster is re-signed and uploaded. The
relay accepts that single upload from a still-pending caller because the recovery login
stamped a one-shot, 15-minute `recovery_grant_at` on its device row (only on a row of
the same account; it cannot promote a third party); the device is then active, the
security code changes, and any surviving device sees an ordinary counter advance. The
session is stored before the upload, so a 409 (a concurrent approval moved the counter)
leaves the user signed in and pending with an explicit message. A recovering device
that holds an anchor for the account refuses a served roster whose fingerprint differs
from the anchored one at the same counter; a brand-new install is TOFU-grade here
(CRYPTO_SPEC A7 step 3).

**The saved device list only moves forward (CRYPTO_SPEC §7.4).** Every command that reads
or uploads a signed list (sign-in, recovery, approve, remove) compares it with what is saved
in the session and the account's anchors at that moment, under the session lock, and saves
it in the same step. A list older than the saved one, or a different one with the same
counter, is refused with its own message and nothing is saved or uploaded. For a signed-in
device the message adds "If you restored the Relay from a backup, sign in again.", with a
button for it where it shows on the Sync page: signing out would delete the only copy of keys the
Relay may have lost (CRYPTO_SPEC §16). A sign-in refused this way shows the server's devices (`sync_refused_device_list`), marking
those not on the saved list and those this device saw removed, and offers "It was restored.
Use this list" (`sync_accept_device_list`). A list that brings back a removed device needs a
separate confirmation, and so does an account with another vault key than any anchor for
this address and email that isn't forgotten (CRYPTO_SPEC §16.2). For a relay that was really
set up again, that is a recovery sign-in, or a first list. With a password the salt check
above comes first, and after "Forget this account on this device" a later list isn't asked
about. Once the person accepts, the next sign-in takes exactly that list and replaces the
account's anchors (the CRYPTO_SPEC §7.4 exception). Over a sign-in that holds newer keys than the
one of epoch 0, the prompt is only about an older or different list: a key that isn't this
device's and that the relay's earlier keys don't prove, or a list with a removed device, is
refused, and everything stays as it is (CRYPTO_SPEC §16.12, step 6). A list signed with the saved key that
names another epoch is refused, signed in or not, with no way to accept it. The anchor keeps
the saved list's devices and the ones that left it, for this comparison. Anchors of another
tenant at the same address do not count for the list. Their key does until they are
forgotten, and their salt still stops a password sign-in at the salt check, so there a relay
set up again needs "Forget this account on this device" (above). The list must be signed for
the tenant the relay signs the device in to, except the first list of an account (counter 0,
nil tenant), which every saved anchor is compared with. The forgotten password stays in
force until password change ships (§15.C). Against an older relay that does not enrol on
recovery, the client skips the upload and `sync_enable` refuses the unenrolled session with
an explicit message.

### 5.6 Password change

`sync_change_password(current_password?, new_password)` stretches the new password
under the account's **existing** `salt_enc` (CRYPTO_SPEC A9, so every known device's
salt baseline stays valid), re-wraps the vault key under the new master key, and calls
`PUT /auth/password`. If the current password was typed, it first asks
`POST /auth/password/check` for the account's wrap and goes on only if that opens to the key this
device holds (CRYPTO_SPEC §16.6); a relay without that route can't change keys, so there an
account at epoch 0 goes on as before. The relay requires an active device and either the current
`auth_key` or a recovery-code sign-in on that device within the last 15 minutes (a
single-use waiver, consumed atomically), then atomically replaces the verifier (fresh
server salt) and the password wrap **and revokes every other device's refresh
families**, and the calling device's other sign-ins, keeping only the one that made the
change — a device enrolled with the leaked password loses relay access, and every
legitimate device shows "Sign in again" and re-authenticates with the new password (its
vault key and local data are untouched). Nothing changes on the calling device. The
client renews its sign-in first, so a 401 is about the credential, and maps 403 to
"approve this device first". Without a reply it sends the same change once more. After a
401 it sends the change with the new password as the current one: accepted, the first had
been stored and only its reply was lost. All of them carry the same `auth_key` and wrap, so
what is stored fits together in any order, and there are at most three per attempt. An
access token that ran out meanwhile is renewed, and "wrong password" is said only after the
sign-in was renewed once more: one that ended says "Sign in again". The same entries can be
sent again later. If a device signed in with the new password in between, that
signs it out once more. Offered in the wizard
immediately after a recovery sign-in ("Set a new password", skippable) and from the
Account row ("Change password", asks for the current password).

### 5.7 Device removal

`sync_remove_device(fingerprint, password)` (never this device): re-anchor on the
authoritative signed roster, drop the target from the **verified** membership, sign
`counter + 1` at the current epoch, and `PUT /devices/roster` with `active_devices` =
the remaining members, `revoked_devices = [target]`, and the caller's current
`auth_key` (re-authentication — a stolen access token alone cannot evict devices). The
relay marks the row `revoked`, clears any grants on it, and revokes its refresh
families. The relay refuses its writes and its content reads immediately and ends its open
wakeup stream; an audio or snapshot link it was already given works until it expires
(15 min by default). Only an active caller may revoke (never on the recovery re-bootstrap path, never itself, at most
32 per upload, and an id cannot be both revoked and active). A revoked device that signs
in again with the password, or recovers with the code, is re-enrolled **pending with no
recovery grant** and must be approved anew. Removed peers disappear from the device
list; a removed device sees "This device was removed" with Sign out, and `sync_enable` refuses it.

With sync on, a removed device stops asking. The app learns of the removal from
`GET /devices`: each status poll reads it, and so does a drain whose push or pull got a
403. While the latest list says `revoked`, the drain, audio and SSE lanes hold still and
the status reports `removed` with no `lastError`; a 403 without that stays an error and is
retried. Nothing is saved and `sync_enabled` stays as it was, so a wrong list lasts only
until the next one: the held drain asks again every minute, even with no status poll
running. When its sign-in can't be renewed either, the drain ends.

A status poll that meets an access token that has run out renews it and asks again, with sync on
or off, so an ordinary expiry never shows. A refused renewal reports `auth_expired`; a refusal of
the renewed token, or a Relay that doesn't answer, is an error. The poll and the drain hold the
same token when it runs out, so each first tries the saved one, which the other may have renewed,
and renews only if that is refused too. A refused saved token never ends the sign-in by itself.

In the drain, a refused renewed token ends the sign-in only if it was still in date. One that ran
out during a long cycle or a sleep is renewed again. How long it lasts is its `exp` less the `Date`
of the renewal's answer, both by the Relay's clock, and it is counted on a clock that runs on
during sleep and that nobody sets, so a wrong device clock doesn't matter. Without an `exp` or a
`Date` it counts as in date. The third token in a row that runs out before a push or pull got
anywhere with it ends the sign-in too, so a Relay that refuses everything isn't asked for ever.

Once its access token has run out, a removed device can't read the list. The relay then
refuses its renewal with the code `device_removed` in the 401 of `POST /auth/refresh`. It
checks the refresh token's signature first, so only someone holding a refresh token issued to
that device learns it. The app saves that, and also that a held
drain ended because the renewal failed, so after a restart or a long sleep the status still
reports `removed` and not "sign in again". A list that names this device without `revoked`,
or a new sign-in, clears it. Any other refused renewal stays `auth_expired`.

**What removal guarantees, honestly.** It is relay-side eviction of that device's
*tokens*. The removed device keeps what it already synced (retiring its key is vault-key
rotation, CRYPTO_SPEC §4.4, deferred). If whoever holds it knows the **password**, they
can sign in again and ask for approval, but the relay sends them no content until another
device approves it. That is a rule the relay follows, not encryption: the sign-in still
unlocks the vault key, so changing the password (§5.6) stays the advice in the Remove
dialog. A **compromised
relay** can undo removal by flipping the row back (peers do not filter pulled changes by
roster membership). Since A10, a password holder can no longer mint a token for another device's
`client_id` (§15.K).

### 5.8 Tokens

Access JWT 15 min, refresh JWT 30 days, per-device families with rotation and reuse
detection (a spent token presented again revokes the family, serialised with `FOR
UPDATE`), with one exception for a lost reply, below. A refresh also locks the user and
device rows `FOR SHARE` before its token, and is refused for a `revoked` device. A password
change locks the user row and a removal the device row before revoking, so a refresh racing either is refused or has its new token
revoked with the rest. A password sign-in re-reads the verifier under the same user lock
before issuing tokens. The drain refreshes once on a 401 and proactively when `exp` is within 60 s,
persisting the rotated pair **before** using it. A rejected refresh strips the
credentials but keeps the session record, so the UI lands on "Sign in again" rather
than "off". Signing in again as the same account keeps sync on if the device is still in
the signed roster, and the wizard starts the drain before it says sync resumed. The audio
lane never refreshes; it reloads the persisted bearer.

**A lost reply (CRYPTO_SPEC A12).** The relay commits a renewal before the app can
save it, so an app that loses the reply, or sleeps before it arrives, still has the spent
token. Showing it again returns the same two tokens, byte for byte, when all of these hold:

- its successor hasn't been renewed and nothing has been revoked;
- the spent token was not itself handed out by a retry (`refresh_tokens.reissued`).

There is no time limit other than the spent token's own expiry, because a phone or laptop can
sleep for hours at that moment. Every other second use revokes the family. A retry makes no
token row. Asking at the same moment gives both requests the same answer, so there is always
one chain.

The access token is the original one, also when it has run out by then, and never a fresh one.
The app sees that from the token's `exp` and the relay's `Date` header, not its own clock, and
renews once more at once, with the successor. It does so once per attempt, so a wrong clock
can't make it loop.

"Used" means renewed. The access token issued beside the successor doesn't count: the relay
checks its signature and keeps no record of it, and recording it would mean a database write
on ordinary requests.

The second condition makes a shared sign-in show. After a retry two holders may have the same
token, and whoever renews it second ends the sign-in. Without the condition, someone who
always asked between two renewals of the owner would never be noticed.

What this costs:

- A copy of a spent token stays usable while the device is idle, as a copy of the current one
  already is. Before, showing it ended the sign-in. The device's next renewal ends that: from
  then on, showing the copy, or renewing with what it returned, ends the sign-in.
- One use that is never followed by a renewal isn't noticed. It gives that device's access to
  the relay until the access token runs out: 15 minutes from the renewal, plus the 60 seconds
  allowed for clock differences. A change stream (`/sync/stream`) opened with it ends then too.
  An audio or snapshot link issued before then works for its own 15 minutes, as with any access
  token. All content is still encrypted.
- If the copy was of the current token and was renewed first, the device's next renewal is
  answered like a retry, so the sign-in ends one renewal later than before, or not at all if
  the copy is never renewed again.
- Two renewals in a row can't both lose their replies. The retry itself may, any number of
  times, but if the reply to the renewal after it is lost too, the device signs in again.

Apps up to alpha.15 don't renew the second time by themselves. If the original access token
has run out, one that was running takes it for the end of the sign-in and asks the user to
sign in again, as with an older relay. One that was restarted before asking again carries on.
A newer app on an older relay is refused the retry, as before.

### 5.9 Sign-out, change server, forget

- **Turn off sync** (`sync_disable`): stops all lanes off the event loop, clears their
  published state, persists `sync_enabled = false`; the session, tokens, vault key and
  roster are untouched and the database stays CRR-prepared with its watermarks and
  account binding, so turning sync back on resumes in place. The Sync page then shows
  "Sync is off" with "Turn on sync".
- **Sign out**: stops all lanes off the event loop, deletes the session entry, keeps
  the identity and the account anchor, leaves the database CRR-prepared and its
  watermarks in place (bound to the tenant). This is local only: the app doesn't call
  `POST /auth/sign-out` yet, so the relay accepts the device's refresh token until it expires.
- **Change server** is sign-out with a warning.
- **Forget account**: marks the anchors forgotten (§5.3). A later list of another tenant is then trust-on-first-use unless it brings back a removed device; a first list, or one of the same tenant (or salt, with a password), is still compared with the saved list.

---

## 6. Enable and the changeset drain

### 6.1 Enable (`sync_enable`)

1. Refuse if this device is still pending.
2. **Cutover** (`perform_cutover`): idempotent on an already-prepared DB; otherwise
   `VACUUM INTO` a staging copy, `crr_migrate` it, apply out-of-band ALTERs, heal
   triggers, run cascade + uniqueness once, zero the watermarks, catch the copy up with
   the live file (below), checkpoint, then swap files under a durable journal with a
   `.backup` kept. After the swap an oracle across **all** user tables compares row
   counts, and a hash of every row checks that the old file hasn't changed since the
   last catch-up, an edit included; any mismatch rolls back.
   `recover_interrupted_cutover` at boot completes or reverts a crashed swap before the
   database is opened. If a failed swap can't put any file back at the live path, the
   journal is kept and the database stays closed until that recovery runs at the next
   launch. If that restore fails too, the app doesn't open a library at all, since that
   would create an empty one; it keeps the journal and tries again at the launch after.
   A full disk can leave SQLite's own `-journal` of the converted file at the live path.
   A rollback or recovery moves it aside with that file before the original goes back,
   since SQLite would otherwise apply it to the original.
   An earlier backup is moved aside before the swap; if it can't be moved, the cutover
   stops. With the journal written, AI apps' new reads get "updating"; the cutover then
   waits up to 6 seconds for every other connection to the live file to close and keeps
   new ones out until the file is renamed. If one is still open, the cutover stops.

   **Writes during the cutover.** Converting a large library takes minutes, and the app
   keeps saving to the live file meanwhile (a recording's transcript, dictation, notes).
   Every row is hashed from the copy as soon as it's made, before it is converted.
   `catch_up_copy` finds the live rows whose hash differs and carries them into the
   copy, then drops the ones deleted meanwhile, as ordinary SQL, so the copy's triggers
   record them for sync and for search. It runs twice, first while the app keeps
   writing, then holding the process `WriteTurnstile` turn. The turn is held until the
   swap is verified or rolled back, and every writer that can run during a cutover takes
   it before touching the file. A write that arrives in between waits, with no time
   limit, and lands in whichever file is then the library. The wait is about two reads
   of the whole library: half a second for 60,000 segments, 2 to 4 seconds for 1,000
   hours (800,000). On Windows, where a file another program has open can't be renamed,
   each rename also waits up to 5 seconds for it to be let go. Reads go on, except
   during the renames, where `db_select` returns `DB_SWAP_IN_PROGRESS` and the front end
   retries. No other process writes to the file: a second launch hands over to the
   first, the sidecar never opens it, and the reader for AI apps opens it read-only.

   One cutover runs at a time in the process. A second request waits, then finds the
   library already converted.

   A writer takes the turn before the pool lock, as `DbService::execute` does. The
   cutover holds the turn while it waits for the pool, so the other order would
   deadlock.
3. **Account binding** (`reconcile_account_binding`): if `bound_tenant_id` differs
   from the session tenant, zero both watermarks and empty the outbox, then record the
   binding. Runs outside the cutover idempotency gate at enable and at boot.
   On a switch from an account on another relay the whole library goes to the new one: the
   recovery of §6.4.1 runs from the start, which sends rows from any author, and every recording on this
   device is queued again, downloaded ones included. The old account's unreadable changesets
   are dropped; they are still on its relay. A recording that was never downloaded here can't
   be sent: it needs the old account. `sync_account_switch` counts those from this library, and
   the wizard shows the count before Turn on sync.
   Switching between two accounts on one relay isn't possible: a relay enrols an install's
   `client_id` under one account, and refuses the second sign-in (409).
4. Stop any previous drain, spawn the new one, and persist `sync_enabled = true`.
5. Refresh the anchor.

Steps 3 and 4 run under the `SyncRuntime` lock, and only if sync hasn't been stopped and the
account hasn't changed since the request (`start_unless_stopped`). Signing out and turning
sync off take the same lock, stop the lanes, then write the session (`stop_sync`), so they win
over an enable that is still preparing the library.

**The iPhone's conversion** (`LibraryDatabase::convert_for_sync`; nothing calls it yet).
The phone makes and converts the copy with the same code (`yapstack_sync::conversion`),
but swaps the files its own way, since only this app opens them. It compares every
converted row with the row it was copied from, by content: rebuilding a table renumbers
its rows. If anything was saved after the copy was begun, it starts over, and gives up
as "busy" after three tries, so a save never waits for the conversion. It then holds
back writes and reads, closes the library, keeps an untouched copy of it as
`yapstack.db.before-sync`, and renames the converted copy over the live file. That
rename is the only step that changes the live path, so there is no journal: an app
killed at any moment has its old library or the finished one, and the next open removes
a leftover copy (in the folder `yapstack.db.converting`, which the app keeps out of
backups). If the library can't be opened again right after the rename, the conversion
has still finished, and the next read or save opens it. It can be stopped between steps,
and first asks for free space of six times the library: the shorter the items, the more
a library grows, up to 4.2 times with only dictations, and the untouched copy comes on
top. If space runs out all the same, the error says so.

**A phone's library on another phone** (`yapstack_sync::device`). A phone backup brings a
synced library to a new phone with its site id and `client_id`, and two devices writing under
one identity would hide each other's changes. The app therefore keeps an id that never leaves
the phone, and the library remembers the last one it was opened with (`device_id` in
`_yapstack_sync_meta`). Opened with a different id, it gets a new site id and `client_id`
before its first write, its watermarks and outbox start over, and the whole library is offered
to the relay (§6.4.1), which covers what the first phone had not sent. The account binding
stays. The same id, or none because the app couldn't read it, changes nothing; a library with
no id yet takes the first it is given; and a library isn't converted without one. If the app
stops halfway, the next open starts the change again. The iPhone keeps the id in the app's own
Keychain group, for this device only (`PhoneIdentity`). The desktop doesn't use this.

There is no reverse path: once prepared, a database stays CRR-prepared. Turning sync
off (`sync_disable`) stops the lanes and clears `sync_enabled`; it does not touch the
database.

### 6.2 Lanes

`spawn_drain` starts four OS threads sharing one session tuple:

| Lane | Thread | Cadence | Role |
|---|---|---|---|
| Drain | `yapstack-sync-drain` (current-thread tokio) | 5 s floor, plus wakes | push then pull, every cycle, both directions always attempted |
| SSE subscriber | own thread | reconnect backoff 1 s → 30 s | `GET /sync/stream` wakeups; wakes the drain only when the advertised seq exceeds the local pull watermark |
| Write-kick debouncer | own thread | 400 ms trailing | `note_local_write()` after each committed UI write wakes the drain |
| Audio uploader | `yapstack-audio-uploader` | 8 s idle interval | §7.2 |

### 6.3 Push

`enqueue_local` reads `crsql_changes` since the push watermark (own site only), plans
**row-atomic** chunks (5 000 rows or 512 KiB plaintext, never splitting a `(table,
pk)` group), encrypts each chunk with a fresh data key wrapped under the vault key
(CRYPTO_SPEC §4/§5, AAD binds tenant, client, `client_seq`, schema and engine
versions), and stages it in the outbox. A chunk also ends wherever the rows' sync
capability level changes, so each entry carries one level (§9.3). That cut can fall inside
one local transaction, so its level-0 half can ship while its gated half is held.

The changes are read 16 MiB at a time, so the first capture of a large library doesn't hold it
all in memory. A piece can end inside a `db_version`: the watermark passes a version only once
all of it is captured, and a change made between two pieces gets a higher version, so a later
piece returns it. At the end the watermark moves to just below the library's current
`db_version`, past other devices' changes, so a device that only downloads doesn't read its
history again every cycle. The current version itself is read again, because `crsql_commit_alter`
stamps the values it backfills with it.

`push_outbox` ships batches under a 1.5 MB
wire budget; a bigger entry goes alone, up to the 5 MiB the relay accepts. A row with a
value over that is held back whole (`held.rs`): peers keep its last version that fitted,
everything else flows, the Sync page names it, and it goes out once it is small enough or
deleted. An entry over the limit left by an older build is taken out of the outbox and its
row held the same way. `(client_id, client_seq)` is the idempotency key; the relay returns dense
commit-ordered `changeset_seq`s and rejects a reused `client_seq` with **different**
content (counter regression after a restore) with 409, on which the client reseeds its
counter from the relay's per-client tail. After a key change, entries still under an earlier key
are sealed again first (CRYPTO_SPEC §16.9). An acked entry is deleted in the transaction that notes its
place on the relay (`_yapstack_unreturned_acks`), and entries that earlier versions kept are
deleted a few at a time. Nothing needs one after its ack: relay recovery (§6.4.1), a reseed and a
new relay all read the rows from the library and send them under new `client_seq`s, and the
counter is in `_yapstack_sync_meta`. A batch above level 0 goes through the
capability gate first (`push_gated`, §9.3): the raise backoff, then proof the relay
enforces the gate, then the floor. The proof is checked per batch, not per request: a relay
swapped at the same address without the client ever finding it unreachable is not caught
until the next respawn. That residual window is accepted.

A reply is checked before anything is stored from it (`relay_reply`): the acks must be exactly
the changes sent, and a pulled page must run on from the cursor without a gap, end at
`next_seq`, and not be empty while claiming more. Otherwise the batch or page is refused with
`SyncError::BadReply`, shown as the connection problem, and asked for again next cycle.

### 6.4 Pull

`pull_direction` pages `GET /sync/pull` (500 per page), merges **every** changeset,
including its own echoes (idempotent; this is how a restored database re-acquires its
own history), one transaction per changeset with cooperative yields and a real pause
every 32 merges so UI writers can take the lock. A changeset that fails to decrypt or
decode is stored in the crypto quarantine and the watermark **advances past it**
(§11.3 as amended: durable, surfaced, retryable, never wedging). On a device with earlier keys, a
cycle whose keys are others than at the last try goes through that quarantine again before it
pulls, one change at a time and with the same pauses; how far it got survives a restart. A change
that then opens but can't be merged is skipped, rides back as `pull_error`, and is tried alone in
every cycle until it merges. A row goes to the
schema quarantine when its table isn't a CRR locally (absent, or present but not yet
converted), **sentinel rows included**, or when its column is unknown; readiness is
checked once per table per changeset. Any other failure to apply a row still fails the
changeset and rides back as `pull_error`. The watermark is written once per page.

Replay runs at the end of every drain cycle. It walks the stash in arrival (`id`) order,
one row per write transaction, each under the process `WriteTurnstile` taken before
`BEGIN IMMEDIATE`. A row that is still not ready waits; a ready row that fails rolls back
alone, stays stashed and is retried next cycle, and every later stashed row for the same
`(table, pk)` is skipped for that pass, so a column row never lands over a failed delete
sentinel. A merge also stashes an incoming row behind any stashed row for the same
`(table, pk)` that is ready here (failed, or not replayed yet), so an older live row can't
land past a failed delete sentinel and resurrect the row. That barrier is derived from the
stash inside the merge transaction, so it holds across a crash. Each pass persists its counts in `_yapstack_sync_meta`
(`replay_waiting`: rows waiting for an app update; `replay_failed`: failed plus held behind
a failure), read by `quarantine::replay_status`, so they hold across idle cycles and
restarts. A non-zero `replay_failed` turns an otherwise clean cycle's health to `Failing`
(a possible corruption signal); waiting rows don't. Lane status has no field for the
waiting count yet. `crr_migrate`, `cascade_gc` and `enforce_uniqueness` skip a sync table
this device doesn't have, or hasn't converted, yet, and report how many passes they skipped
(ADR 0006 §4).

#### 6.4.1 A relay restored from a backup

A restored relay keeps a prefix of the history and hands out the numbers after it again, so a
cursor says nothing about it once the relay has grown past the old tip. The client detects it
itself (`relay_history.rs`); the relay takes no part.

- **Detection.** With the cursor it stores the **anchor**: the `(client_id, client_seq)` of the
  change it found there and the SHA-256 of its ciphertext (`pull_anchor_hash`). It asks the relay
  for that change again before applying each page, on the first cycle of a connection and after
  the relay was out of reach. Every 5 minutes while idle it compares the tip and the author's
  tail from `GET /sync/completeness` first, and downloads the change only if those don't settle
  it. That compares numbers, not the hash: a device that slept through a restore, with as many new
  changes since as were lost, notices only at the next change, restart or network error. Its own
  acknowledged changes must also be back once the pull has drained.
- **Libraries from an older build** have no anchor, and may have synced across a restore.
  Nothing local can rule that out: the acknowledged numbers in the outbox say nothing about
  changes the device only pulled. So the first sync after the update runs one recovery from the
  start. If the relay lost nothing, nothing is sent.
- **Recovery.** Binary-search the checkpoints for the newest one the relay still has (else the
  start), move the cursor there and pull. Rows that arrive are merged as usual and their hashes
  noted. At the tip, every row changed here since that checkpoint that did not arrive, **from any
  author**, is staged for push; so are rows waiting for an app update. Both are read about 16 MiB at a
  time. Progress is on disk, so a
  cut-short recovery continues. Nothing that the relay still has is sent again, except by two
  devices that recover at the same moment.
- **Staged entries that are dropped unsent.** A reseed (§6.3) drops the unsent entries and reads
  this device's own writes again, which doesn't find another device's rows. If a recovery staged
  any of the dropped entries, the recovery runs again from the start.
- **Why the anchor is exact.** What is sent back always gets a new `client_seq`, so an old
  identity reappears at its old number with different changes before it in two cases only:
  - The sender's library was restored along with the relay, and gives the old numbers to new
    changes. The hash differs.
  - A push whose answer was lost is sent again after the restore, with the same bytes. The relay
    acknowledges it as new at or behind the cursor, which can't happen otherwise, so the device
    drops its anchor and recovers. Two cases stay unnoticed, with no error: that answer is lost
    too, or another device had pulled the push before the restore. That device finds it at its old
    place and misses the change that now comes before it.

  Checkpoints keep the hash too. An anchor saved by a build without hashes is compared by identity
  alone, and gets its hash at that check. A checkpoint without one is not used. The first
  sync after the update saves a new one; a relay restored to before that is pulled from the start.
- **Audio.** Uploaded parts go to `recheck`: a presign for the hash they were uploaded under
  restores the relay's record, and only a blob that neither question (§7.2) finds in storage is
  uploaded again.
- **Limits.** A changeset in the crypto quarantine that the relay lost can't be sent back: this
  device can't read it. A change is gone if no device that pulled it ever syncs again. Devices
  on older builds don't detect a restore. Account and device records restored with the relay
  (a password change, a device added or removed) aren't repaired.

### 6.5 Maintenance

`cascade_gc` and `enforce_uniqueness` run only on a cycle that merged something **and**
completed a clean, fully-drained pull (`maintenance_ready`); a merge on a failed pull
arms a flag consumed by the next clean cycle. Maintenance also waits while any stashed
row fails to replay (a newer value may be stuck behind an older one that landed), and
reruns on an idle cycle once a table it skipped becomes a CRR; a drain starts with one pass
armed, since that schedule is in memory. Rationale: proven ≠ fresh.

### 6.6 Health and progress

Two one-way cells feed `sync_status`:

- `DrainHealth`: `Ok` | `AuthExpired` | `Blocked(msg)` | `Failing(msg)` |
  `Unreachable(msg)`. Transport errors surface only after **2 consecutive** failing
  cycles; a clean cycle clears. Connectivity failures are typed at the transport
  (`SyncError::Network`), never string-matched.
- `DrainProgress`: pending entries/bytes, acked this session, `syncing`,
  `catching_up` + `pull_behind` (from the last-known relay tip, seeded by one
  completeness call at spawn and replaced by the cursor after a clean pull; updated after each page, and when a recovery
  moves the cursor back, §6.4.1), `last_success`, `crypto_quarantined` (durable count).
  Every page that has more after it sets `catching_up`, even when a stale tip makes
  `pull_behind` 0.

After the computer wakes (the drain's idle wait, at most 5 s, lasted over 30 s by the wall
clock) or a pull fails to reach the relay, the tip is unconfirmed: each cycle publishes
`catching_up` before its first page, and `catching_up` stays set until a pull finishes
clean. After a wake the drain asks `/sync/completeness` for a fresh tip once, skipping
cycles that follow a pull that couldn't reach the relay, so an offline device doesn't wait
out the connect timeout twice per cycle. `sync_status` also reports
`catching_up` while the idle wait has overrun that way, covering the seconds before the
first cycle after a wake.

After a cycle that applied peer rows the drain emits `sync://applied`; the store
debounces and refreshes lists and the open session (§8), skipping while a segment or
note edit is in progress and draining the skip afterwards.

### 6.7 Status DTO

`SyncStatusDto` (`lib/sync.ts` `SyncStatus`): `phase` ∈ `disconnected | connecting |
connected | syncing | catching_up | auth_expired | unreachable | error`, server URL,
email, own fingerprint, roster (fingerprint, isSelf, pending, label, platform, lastSeen per
device from `GET /devices`; `lastSeen` is the relay's `capability_seen_at`, refreshed at
most hourly on any pull, refused ones included, so it says "seen" and never "synced"), epoch, roster fingerprint, `syncEnabled`, `lastError`,
push progress (`pendingEntries`, `pendingBytes`, `ackedThisSession`, `lastSuccess`),
`pullBehind`, `cryptoQuarantined`, five audio-lane counters, `removed` (§5.7: this
device was removed from the account by another device), `capabilityNotice`
(`update-required` | `another-device-needs-update` | `waiting-for-devices` with blockers |
`relay-needs-update`, §9.3), `versionAdvisory`, `syncTableSetupFailures` (tables whose
`CreateSyncTable` didn't finish at launch, §4.3; non-empty shows "Part of this device's
sync setup didn't finish") and `relayCapability` (`{ required, requested }` as the relay
last returned them; a drain spawn publishes its workspace's persisted copy in the same
step as its reset, so a respawn shows no gap; `null` while no drain runs, cleared on
sign-out and sync off). `relayCapability` feeds only the UX gate
`syncCapabilityFloorReached(status, configSyncEnabled, level)` in `lib/sync.ts`: true for
level ≤ 0 or a device that isn't syncing (from `status`, or from `syncConfig.syncEnabled`
before the first status, since a device that never turned sync on is never polled);
false for a syncing device until a status arrives; otherwise `required ≥ level` (unknown
counts as 0); it never reads the roster and never authorizes a push. A
feature also stays off while its own table is in `syncTableSetupFailures`. Field-level shapes are in
[`API_REFERENCE.md`](API_REFERENCE.md#sync-yapstack-desktop-yapstack-common).

---

## 7. Audio lane

### 7.1 Blob format and identity

CRYPTO_SPEC §1.5 STREAM envelope; the per-blob data key wrap binds `(tenant_id,
session_id, part_id, epoch)`. Dictation audio uses `part_id = session_id =
dictation_history.id`.

### 7.2 Upload

- Producers: session finalize (`enqueueAudioForSession`, fire-and-forget) and
  dictation save (`enqueueAudioForDictation`) → NORMAL priority; the idempotent
  **backfill walk** at every uploader start → LOW priority, deferred up to 30 s for
  the first drain cycle, stepping over locked parts and re-running next start until a
  pass covers every local part.
- Uploader: one blob at a time, seal to a temp file beside the DB, content-address,
  `POST /audio/presign` (existence-checked; a dead PUT yields a fresh URL, never a
  phantom done), streaming PUT with pinned length, then two questions: a recording is
  `done` only once one of them finds the file. The first is the same presign again, which says
  `already_exists` and reserves nothing for the same hash. If it says no, `GET /audio/part/{id}`
  gives the address where other devices would download the recording, and the app asks the storage
  there for one byte, without the sign-in token. That finds the file if the address names its hash
  and its size is right. No file there is a no, also at the address of an earlier upload, which
  alpha.15 and later give until they see the new one. If the earlier file is there, it can't be told
  whether the new one arrived. The second question is for relays that can't reach their own storage:
  up to alpha.14 the relay looked at `MINIO_PUBLIC_ENDPOINT`, which by default is `localhost`, so
  its own container. States `pending → sealing →
  uploading → done | failed`; in-flight rows re-arm and failed rows retry at start and
  via **Retry** in settings. Deleted parts drop silently.
- **A failure that can pass** puts the recording back to `pending` and pauses the whole lane:
  8 s, doubling up to 5 minutes. It is a connection that is refused, dropped, timed out or
  stalled, a 401 from the relay (only the changeset lane renews the sign-in), 408, 429 and every
  5xx but 507. A 429 `quota_exceeded` is a refusal; any other is a rate limit, and a longer
  `Retry-After` is kept, up to an hour. A success, **Retry**, or a clean sync cycle after a failed
  one starts the pauses over. After 5 in a row, or after the 2 minutes they usually take if a
  server asked for a longer pause, everything waiting is shown as failed while the lane keeps
  trying. Nothing is tried once sync needs a new sign-in. An outage must not turn into
  a list of failures that only the user can clear.
- **Everything else** (a refusal, a full relay, a local file error) fails that recording after one
  try, and the next one goes. So does a redirect from storage: uploads follow none, and only a 2xx
  means that the recording was stored.
- **An upload that the storage doesn't have** is a failure that can pass, and the file is sent again.
  After 5 such uploads in a row the recording is marked failed, whatever its size, and the pauses
  stay long for the next one.
- **An upload that nobody can confirm** (no answer, or the storage refuses) also waits, but it isn't
  sent again, doesn't count as a try and never ends as failed: only the two questions are asked
  again. After **Retry** it is sent once more if they don't find it.
- **After a restart** nothing is kept, so before it encrypts a recording that was sealed before, the
  app asks the second question for the hash in the queue. If the file is there, with the size that
  the recording has when sealed, it is `done`. If not, or if that can't be told, it is sealed and
  sent again, which counts against the quotas as another upload.
- **The sealed file is kept between tries**, in `audio-upload-tmp/`. A second one is kept for a
  recording that went behind the others, so two that keep failing can take turns without being
  sealed again. With more, each is sealed again when its turn comes. Sealing again gives a new
  hash, which the relay counts against the quotas as another upload. With the same
  hash, the presign also shows cheaply that the relay is back, and finds an upload whose answer was
  lost. It is dropped if the recording, its key or the account changed, if less than 256 MiB is
  free, and when the lane stops; a start sweeps what a crash left.
- **One recording can't hold up the rest.** After 5 failures in a row that aren't just an
  unreachable server, it goes behind the others, also behind those saved later.
- **Data used by failures is limited.** A recording that failed 5 times is marked failed once 64 MiB
  were sent for it since its first try or **Retry**. Something cuts off its upload, and sending it
  every 5 minutes would use up a metered connection. Up to 12 MiB, a recording gets more than 5
  tries; a larger one gets 5, because a single drop says little.
- A `recheck` (§6.4.1) follows the same pauses. A refusal stops all of them until the next start or
  **Retry**, and they are shown as failed.
- **Earlier uploads are checked once per device**, because `done` used to need no confirmation. When
  nothing is left to upload, no session is recording or saving, and sync isn't failing, the
  uploader asks about one `done` recording every 2 s, in the order of their ids. The last one asked
  about is in `_yapstack_sync_meta` (`audio_uploads_checked_through`, `all` at the end), so a restart
  goes on from there. They stay `done` meanwhile. The same two questions are
  asked. One that the storage doesn't have goes back to `pending`, but only if one of the 3 latest
  other uploads is there at that moment: a storage that lost everything may be the wrong one, and
  sending the library again would use up the quotas. Without that proof, or after a refusal, the
  check rests until the next confirmed upload or start.
- **Audio that is nowhere is `missing`, not failed.** This needs proof from both sides. On this
  device: the recording's folder is one it records into, can be read and doesn't list the file, and
  there is no downloaded copy (a copy is uploaded instead). An unplugged disk or a folder without
  permission proves nothing, and the recording fails as before. In
  storage: the second question above finds no file, while it finds one of the 3 latest other
  uploads. Here an upload from any time and device counts. A refusal proves nothing either. Only this device's own
  queue is looked at, so a recording that another device still has to upload is never `missing`.
  Settings counts these apart, without **Retry**, and a start doesn't try them. The app looks for
  their files at each start and every 10 minutes, and queues one that is back. A relay restore
  (§6.4.1) asks about them again.
- Replacing a recording: a retry after a restart or a change seals afresh, so it has a new hash
  and nothing announces its PUT. The relay keeps serving the part's existing blob and holds the
  new one as pending (`audio_objects.pending_sha256`). It switches, and releases the old
  blob, when it next looks (a `GET /audio/part/{id}`, another presign, or the GC sweep) and
  finds the new object in storage. If storage can't be asked, nothing changes. A replacement
  that hasn't arrived after 7 days is dropped. A part's first upload is mapped directly.
- Before 0015 a re-upload request released the existing blob at once, so a released blob can
  be a part's only copy. Each GC sweep therefore starts by checking every part that still has
  released blobs: if the one it serves isn't in storage, it goes back to the newest one that
  is. The history is exact: a replacement created its blob row and released the old one in one
  transaction, so `created_at` equals the old one's `released_at`. If storage can't be asked,
  those blobs aren't deleted.
- The relay: within-tenant dedup on ciphertext hash, mapping-count refcount (served and pending references alike, changed under the part's row
  lock), a
  `released_at` stamp when refcount hits 0, and a GC sweep (default every 24 h,
  7-day grace, storage object deleted **before** the row, then
  `tenant_usage.storage_bytes` decremented in the same transaction, floored at 0). Its own
  HEAD and DELETE go to `[storage].endpoint`; client PUT and GET URLs are signed for
  `public_endpoint`. A failed HEAD is "not known", never "absent", where acting on it would
  replace something stored.

### 7.3 Server completeness invariant (owner)

Every device treats audio that exists locally but not on the relay as outstanding
upload debt; the relay should hold the full history. Enforced by finalize-enqueue plus
the backfill walk on every device that ever recorded. No periodic audit yet.

A device only uploads, plays, shows or deletes recordings in folders it records into: the
app's audio folder, or a folder in `audio_save_locations`, which doesn't sync. A recording
must be directly in one, after links and `..` are resolved, and named after its session or
dictation. The check runs when the part is queued and again on the opened file
(`own_audio.rs`). A recording outside those folders is kept, just not uploaded, and the
backfill walk counts it, so the library isn't shown as fully backed up.

### 7.4 Fetch on demand

Resolution order per part: local fetch cache (beside the DB, keyed by part id) → the
synced `file_path` **only** if it resolves into a folder this device records into → fetch.
`audio_prepare_part` is polled by the player: it coalesces onto a single in-flight
download per part, admits at most 2 concurrent downloads (FIFO, session views jump the
queue at HIGH), prechecks disk space (256 MiB headroom), streams to a temp file,
decrypts segment-by-segment verifying identity at unwrap, and promotes to the cache.
A cache hit or a completed fetch registers the fetch-cache directory with the
`audio-stream://` allow-list (`register_trusted_audio_dir`), which is how fetched audio
becomes playable through the same protocol as locally recorded audio.
Terminal states are distinct and honest: `not_on_server` (re-probed every 30 s, the
fetch self-starts when the source device uploads), `missing` (this device's upload queue
says so, §7.2; no fetch and no re-probe), `unreachable`, `auth_expired`
(self-healing via the drain's refresh), `no_space`, `verification_failed` and
`key_missing` (CRYPTO_SPEC §16.3; both sticky until explicit retry), `error`. `audio_release_part` drops a still-queued part on
navigate-away; an in-flight download completes into the cache. The cache is
keep-until-manual-clear (`audio_cache_clear`, skips in-flight parts).

---

## 8. Live sessions across devices

A session row with `status='recording'` and a foreign `recording_device_id` renders as
a **read-only follow-along** ("● Live on <label>") whose transcript, parts and note
fill as changesets merge. Liveness is the heartbeat `max(segments.created_at)`
(fallback `created_at`) with a 3-minute threshold; stale → "Interrupted on <label>",
still read-only. Finalisation authority is owner-only: the recorder's boot sweep
finalises its own crashed rows; a foreign row is never finalised or deleted by another
device. A permanently dead device leaves an interrupted row, reclaimable via the manual
"mark completed" action. The resume race is guarded by the existing `status !==
'completed'` refusal.

---

## 9. Relay server

### 9.1 Endpoints

| Route | Auth | Purpose |
|---|---|---|
| `GET /health`, `GET /version` | none | liveness, build digest |
| `GET /sync/info` | none | `protocol_version`, `min_client_version`, `engine_version`, `sign_out: 1` (this relay has `POST /auth/sign-out`), `decline: 1` (this relay has `POST /devices/decline`), `pairing: 1` (this relay pairs devices: `/pair/*` and `POST /auth/pair/finish`), `recovery_code: 1` (this relay replaces recovery codes: `/auth/recovery-code` and `POST /auth/password/check`), `key_rotation: 1` (this relay changes vault keys: `POST /account/rotate`), optional `billing_url` — the probe sentinel |
| `POST /auth/signup` | none; per-IP 5/min; optional `X-YapStack-Invite` | create user + workspace + first device + roster |
| `POST /auth/login/begin` | none; per-IP 120/min | `salt_enc` or a peppered decoy, plus a single-use 5-minute proof-of-possession nonce (A10) |
| `POST /auth/login/finish` | none; per-IP 10/min | verifier check; device identity honoured only with a valid nonce + device-key proof verified against the stored key (A10); enrol unknown device pending; tokens + wraps + roster |
| `POST /auth/refresh` | refresh JWT | rotation + reuse detection; the same answer again if the reply was lost (§5.8); a declined device gets 401 `device_declined`, a removed one 401 `device_removed` |
| `POST /pair/session` | access JWT of an **active** device whose sign-in (`sid`) hasn't ended; per-(tenant, IP) 120/min | opens the pairing session in `X-YapStack-Pair-Session` (32 hex digits) and its enrolment permission, owned by that sign-in, and ends the device's previous open ones; the user row is locked first, as at sign-in; an id in use, also by this device or by another account, is 409 `already_written`; 429 over the account's or the address's limit, 503 when the relay is full, and then a device's previous session ends too |
| `PUT /pair/message?slot=1…6` | the session id; slots 2, 4 and 5 also the access JWT of the device that opened it; per-IP 60/min, counted only for open sessions | the body is the message, 1 byte to 4 KiB (413); the same bytes again succeed and change nothing, others get 409 `already_written`; 404 for no such session |
| `GET /pair/message?slot=1…6` | the session id; same limit | the message, after up to 25 s; 204 when none came, 404 once the session is over |
| `DELETE /pair/session` | access JWT | ends the caller's own session and its permission while no upload has used it; the same answer for any other id |
| `POST /pair/password` | access JWT and the session id; per-(tenant, network) login limit, 10/min, an IPv6 client counting as its /64 | `{auth_key}` checked against the verifier for the device whose sign-in holds this open permission (else 404); returns `wrapped_vault_key_password`; 403 `wrong_password` for a wrong key, only once the token is valid (else the usual 401) |
| `POST /auth/pair/finish` | none; the per-network login limit of `POST /auth/login/finish` | `{email, session_id, client_id, proof}`: the paired device's one sign-in, within 10 min of its enrolment, with `signin_proof` over the stored handshake hash, verified with the key stored for that device, which must be active; returns tokens bound to it, `tenant_id`, `email`, `salt_enc` and the signed roster; deletes the permission; every refusal is the same 401 |
| `POST /auth/sign-out` | refresh JWT in the body | ends that sign-in and the same device's older ones; the device row and the signed roster stay; always the same 200, also for a token that is unknown, used or expired |
| `PUT /auth/password` | access JWT of an **active** device; per-(tenant, IP) 120/min; current `auth_key` or a recovery sign-in within 15 min | replaces verifier + password wrap, keeps `salt_enc` (A9); ends every sign-in but the caller's (all of the caller's device for a token without `sid`); 401 when the token's sign-in has ended |
| `POST /auth/password/check` | access JWT of an **active** device whose sign-in hasn't ended; the login limit of `POST /pair/password` | `{auth_key}` checked against the verifier; returns `wrapped_vault_key_password`, or 403 `wrong_password` |
| `GET /auth/recovery-code` | same device rule; per-(tenant, IP) 120/min | `{version, wrap_hash, saved, changed_at, changed_by}`: which code counts (`wrap_hash` names it, CRYPTO_SPEC §16.7), when it was made and on which device |
| `PUT /auth/recovery-code` | same device rule and limit, plus the device key's `proof` (CRYPTO_SPEC §16.7) | replaces recovery wrap, salt and verifier together and clears every recovery grant and password waiver; 409 `recovery_code_changed` unless `version` is the next one, 409 `key_epoch_stale` for another epoch; the same request again succeeds and changes nothing |
| `POST /auth/recovery-code/saved` | same device rule and limit as `GET` | `{version}`: the user confirmed having the code; sets `saved` and returns what `GET` does; 409 `recovery_code_changed` for another version |
| `GET /account/keys?after=<epoch>` | same device rule and limit | `{vault_key_epoch, device_list, signature, wrapped_keyring, envelopes}` from one transaction; `envelopes` are the caller's own `{from_epoch, to_epoch, envelope}` above `after`, ascending |
| `POST /account/rotate` | same device rule; the login limit of `POST /pair/password` | changes the vault key (CRYPTO_SPEC §16.6, §9.5 here): 200 `{vault_key_epoch, recovery_version}`; 426 `update_required` if the caller reports less than level 2, 409 `sync_capability_blocked` or `rotation_conflict`, 403 `wrong_password`, 400, 403 for a bad proof. No app calls it yet |
| `POST /auth/recover` | none; per-IP | recovery verifier check, repeated under the user row lock; device identity honoured only with a valid proof (A10); enrols the presented device pending with a one-shot, 15-min `recovery_grant_at` (same-account rows only, else 409; none for a removed device, but one for a declined one); recovery wrap + roster; tokens bound to the device |
| `GET /devices` | access JWT | device index (client_id, pubkey, label, platform, status, added_at, sync_capability, capability_seen_at, declined, request_id) |
| `GET /devices/roster` | access JWT (pending allowed) | stored signed roster + watermarks |
| `PUT /devices/roster` | access JWT with `client_id` whose row is **active** (plus the current `auth_key` when `revoked_devices` is non-empty), or pending with a fresh `recovery_grant_at` (then exactly counter+1, same epoch, names itself, promotes nobody else) | epoch is the stored one (else 409 `key_epoch_stale`), counter strictly increases, 64-byte signature present; promotes `active_devices`; revokes `revoked_devices` (active callers only, never self) and records `removed_at`; consumes the grant. With `paired_device`, `pair_session` (hex), `pair_handshake` and `enrol_proof` (base64), all four or none, it adds a device by pairing: see below. When it makes a phone active: 426 `update_required` if the caller reports less than level 2, 409 `sync_capability_blocked` if another device does, and otherwise the floor rises to 2 |
| `POST /devices/decline` | access JWT of an **active** device; per-(tenant, IP) 120/min | turns a pending device down (§5.4); 409 `already_approved` for an active one, 409 `recovering` while its recovery grant is fresh, 409 `request_changed` when it has asked again since, 404 for anything else that isn't waiting in this account; declining twice succeeds |
| `POST /sync/push` | access JWT of an active device; per-(tenant, IP) 120/min | ≤1000 changes, ≤5 MiB raw; dense commit-ordered seqs from `tenant_seq` under `FOR UPDATE`; idempotent; 409 on content-differing reuse; choke-metered; 409 `sync_capability_floor` when `X-YapStack-Batch-Capability` is above the floor (taken `FOR SHARE` before `tenant_seq`) |
| `GET /sync/pull?since&limit` | access JWT of an active device | dense pages bounded by rows and bytes (always at least one change; `has_more` and `next_seq` follow the page actually sent), never gated by entitlements; records `X-YapStack-Sync-Capability` (absent = 0) on the caller's device row; 426 `update_required` below the floor; every page carries `required_sync_capability` and `requested_sync_capability` |
| `PUT /sync/capability` | access JWT of an active device | raise the floor to `required_sync_capability` under the floor row `FOR UPDATE`: 200 with the levels when every non-revoked device seen in 30 days reports at least that level, else 409 `sync_capability_blocked` listing them (and `requested` rises) |
| `GET /sync/completeness` | access JWT of an active device | `max`, `count`, `contiguous`, per-client tails |
| `GET /sync/stream` | access JWT of an active device | SSE `wakeup` events carrying only the seq; ends when the device is removed, when the client falls so far behind that it may have missed that, or when the access token that opened it is no longer accepted (its `exp` plus 60 s, checked at least every 15 s). A sign-out ends it no sooner, as for every route that takes an access token. The client reconnects with its renewed token, and its poll finds what changed in between |
| `POST /audio/presign?sha256&size&part_id&session_id` | access JWT | dedup + refcount + existence-checked presigned PUT |
| `GET /audio/part/{part_id}` | access JWT of an active device | 302 to a presigned GET; settles a pending replacement first (§7.2) |
| `POST /snapshot/presign`, `GET /snapshot` | access JWT of an active device | snapshot bootstrap seam (no client caller); same capability read gate as pull; presign refuses content (`X-YapStack-Snapshot-Capability`) above the floor |
| `PUT /admin/v1/tenants/{id}/limits`, `GET …/usage` | Ed25519-signed control-plane requests | mounted only when `[limits].admin_public_key` is set |

An access token names its sign-in in `sid`, the refresh family that issued it, so two sign-ins
of one device in the same second still differ. `auth::require_live_sign_in` refuses a token
whose sign-in was signed out, ended by a password change or has expired, and one from an
older relay without `sid`. `POST /pair/session`, the pairing upload, `POST /auth/password/check`,
the three recovery-code routes, `GET /account/keys` and `POST /account/rotate` call it.
`PUT /auth/password` calls it only for a token with `sid`, and lets one without through. Every other route accepts such a token until it expires, as before.

Every device-authored write is gated on the caller's device row: push, audio presign,
snapshot presign, device decline and `PUT /auth/password` through `devices::require_active_caller`
(active only), and `PUT /devices/roster` through its own gate in `put_roster` (active,
or pending with a fresh recovery grant — A7; removal additionally re-authenticates).
Every read of content, or of how much there is, needs an active device too (CRYPTO_SPEC
§7.5 step 3): pull, completeness, the SSE stream, `GET /snapshot` and audio GET answer 403 to a
pending, revoked or device-less sign-in. They check the device row `FOR NO KEY UPDATE` inside
the reading transaction, after the capability floor row, so a removal either waits for a read
already running or is seen by it, and later reads queue behind a waiting removal. (New share
locks would overtake it.) Both snapshot routes check again after storage has answered. `GET /devices` and `GET /devices/roster` stay open to
any sign-in, because a waiting device needs them to see that it was approved. Pull and the
snapshot routes are also gated by sync capability (§9.3); a caller that isn't active gets
the 403 without learning the levels. `read_access_flow.rs` lists every route with its
class, so a new one has to be classified.

**The pairing mailbox (CRYPTO_SPEC §15.8).** It passes six encrypted
messages between two devices that are pairing, in memory only (`mailbox.rs`, `pair.rs`): a
restart ends every session, and the database, backups and log never hold a message. The
session id is in the database only as the key of its enrolment permission, below. A slot is written once. Whoever has the session id, 16 random bytes from the code,
may read every slot and write the new device's (1, 3, 6). The others need the token of the
device that opened the session. An unknown id is answered 404 before anything is counted or
stored. Limits are in §16.

**Adding a paired device (CRYPTO_SPEC §15.8).** `POST /pair/session` writes an enrolment
permission (`pair_permissions`, migration 0018) owned by the opener's sign-in. T's pairing
upload adds N under the user, roster, devices, permission order: the user row is taken
`FOR SHARE` first by every roster upload. The relay parses `device_list` itself, computes
`roster_digest` from those bytes, and requires `counter`, `vault_key_epoch` and
`active_devices` (as a set) to be the list's. The list must name N with the key N gave and
name T. `enrol_proof` is checked with the key stored for T. Pairing is refused together with
a removal, on the recovery path and for T itself (403). N may be new (inserted pending), or
one of the account's devices with the same key (another key: 409 `device_key_mismatch`); a
device of another account is 409 `device_other_account`. N removed at or after the moment the
permission was opened is 409 `pair_device_removed`; a pairing started after a removal may add
it again. The permission must be open, the caller's, owned by the token's sign-in and under 10
minutes old (else 409 `pair_session_ended`), and the sign-in must still be live (401). N is
the only device the upload may make active. The upload then marks the permission enrolled
with N and the handshake hash, for N's one sign-in at `POST /auth/pair/finish`.

A permission ends at its use by the sign-in; when the sign-in that owns it ends while it is
still open (sign-out, a reused refresh token); at a password change or a recovery (every row
of the account); when T or N is removed; and 10 minutes after it opened, or after its
enrolment. Expired rows are deleted whenever a row of the account is made or used, and
every 5 minutes for every account by `yapstack_sweep_pair_permissions()`, a security-definer
function the serving role may call, so none stays more than 15 minutes. Sign-out, reuse
detection and a password change revoke tokens before they delete permissions. Before that,
sign-out takes the user row `FOR SHARE` and the caller's device row; a password change takes
the user row `FOR UPDATE`; a renewal takes both `FOR SHARE`. Renewals
and sign-outs of one sign-in then go one at a time (`auth::lock_sign_in`), because each locks
the token it was shown and may then change the others. The pairing upload takes every device row of its list before
the permission; after that it only reads the caller's token row, without locking it. A paired sign-in holds the permission and then only inserts its new tokens, which waits
for no existing token row. So no two of them wait for each other.

A device being paired may be one whose request was declined (§5.4): the upload makes it wait
again, which clears `declined_at`, before the declined check that refuses an ordinary approval.
A decline takes the roster row first, as an approval does, so a decline and a pairing upload
for the same device are one after the other: a decline that commits first is undone by the
pairing; a pairing that commits first makes the device active, and the decline is 409
`already_approved`, also between the upload and N's sign-in.

Routes that start or end sign-ins lock the rows they need in one order: user, device, refresh
tokens. A renewal and a sign-out take the lock of their sign-in between the device and the
tokens. A password change checks its caller once it has the user row, and keeps that device
row locked, so a removal either waits for the change or is seen by it.

### 9.2 Schema (migrations 0001–0021)

`workspaces`, `users` (verifier, salts, both wraps, recovery verifier, the recovery code's `recovery_version`, `recovery_saved`, `recovery_changed_at` and `recovery_changed_by`, `0020`), `workspace_members`,
`devices` (pubkey, label, platform, `status` pending|active|revoked, one-shot `recovery_grant_at`, single-use `recovered_at`, `declined_at` and `request_id` (§5.4), unused `state`
active|stale|retired, `last_seen` never updated), `device_roster` (opaque list +
signature + counter + epoch, `wrapped_keyring`), `vault_key_envelopes`, `refresh_tokens` (+ `reissued`, §5.8), `tenant_limits`, `tenant_usage`,
`tenant_seq`, `changesets`, `shares` (unused), `login_nonces` (A10, non-RLS), `audio_blobs` (+ `released_at`),
`audio_objects` keyed by part, `snapshots`, `admin_nonces`, `tenant_sync_capability`.

Migrations 0010–0013 are the feature slices' additions, all additive: `0010`
`devices.recovery_grant_at` (A7), `0011` `devices.recovered_at` (A9 waiver), `0012`
widens the `devices.status` CHECK to admit `revoked` (§15.D), `0013` creates
`login_nonces` and revokes every device-bound refresh family minted before A10 (so each
device signs in again with proof). `0010`/`0011` use `ADD COLUMN IF NOT EXISTS`;
re-run safety otherwise comes from sqlx's `_sqlx_migrations` ledger, as for every earlier
migration. The one-shot `migrate` service runs them as the database owner; the
`refresh_tokens` revocation in `0013` is a plain `UPDATE` on a FORCE-RLS table and only
takes effect when that owner bypasses RLS (a superuser or a `BYPASSRLS` role — the
compose default; see the managed-Postgres caveat in `self-hosting.md`). Operator steps
are in [`self-hosting.md`](self-hosting.md#upgrading).

`0014` (ADR 0006 §5) adds `devices.sync_capability` (`int`, default 0) and
`devices.capability_seen_at` (`timestamptz`, NULL until the first pull on this relay), and
creates the RLS'd per-tenant floor row `tenant_sync_capability (workspace_id,
required_sync_capability, requested_sync_capability)`.

`0015` adds the nullable `audio_objects.pending_sha256` and `pending_at` (§7.2) and a partial
index over pending rows.

`0019` adds `refresh_tokens.reissued` (`boolean`, default false), set on a token that a retry
handed out again (§5.8).

`0020` adds the four `recovery_*` columns on `users` (CRYPTO_SPEC §16.7).

`0021` adds the nullable `device_roster.wrapped_keyring` and the RLS'd table
`vault_key_envelopes (workspace_id, to_epoch, client_id, from_epoch, envelope)`, keyed by the
first three (§9.5).

### 9.3 Sync capability gate

ADR 0006 §5 is authoritative. In short: every pull reports the client's capability level
(`X-YapStack-Sync-Capability`; no header = 0). The relay records it on the caller's device
row, throttled: the `UPDATE` writes only when the level changed, the stamp is over an hour
old, or there is no stamp yet. The workspace floor lives in `tenant_sync_capability`,
bootstrapped `INSERT … ON CONFLICT DO NOTHING` like `tenant_seq`. Lock order is always that
row first, then `tenant_seq`:

- pull, `GET /snapshot` and `POST /snapshot/presign` lock it `FOR SHARE`, record the
  header, check the level and read in one transaction. Below the floor they answer 426
  `update_required` ("Update YapStack to keep syncing"), and the stamp still commits;
- push locks it `FOR SHARE` and refuses a batch whose `X-YapStack-Batch-Capability` is
  above the floor the relay holds right then (409 `sync_capability_floor`). A client's
  cached floor never authorizes a push, so a restored relay at floor 0 refuses again;
- `POST /snapshot/presign` also declares the snapshot's content level
  (`X-YapStack-Snapshot-Capability`, absent = 0). Each transaction that records or
  re-points a snapshot row takes the floor row `FOR SHARE` and refuses content above the
  floor (409 `sync_capability_floor`). Readers must be at or above the floor, which only
  rises, so every reader of a recorded snapshot can apply it;
- `PUT /sync/capability` locks it `FOR UPDATE`, then the caller's own device row
  (a caller revoked meanwhile is refused with 403), records the caller's
  header, then re-reads `devices`. Both levels only rise (`GREATEST`). A refused raise records
  `requested`, which every pull returns so a straggler can be nudged.

Level 1 means "has the table-readiness quarantine" (ADR 0006 §4). Level 2 means "can follow a
vault-key change" (CRYPTO_SPEC §16.11); no build reports it yet. The relay itself raises the
floor to 2, with a rotation or when a phone becomes active, and an account that a phone creates
starts there. From a floor of 2 on, password sign-in, recovery and `GET /devices/roster` also
answer 426 to an app that reports less in `X-YapStack-Sync-Capability`, before anything is
changed. A floor of 1 refuses them nothing, because released apps send no level there.

**Client side.** Builds send level 1 (`SYNC_CAPABILITY_LEVEL`) on every pull, snapshot
request and raise. Each outbox entry stores the highest level among its rows
(`_yapstack_outbox.required_sync_capability`, local, added by `ensure_outbox_table`; an
entry from a build that predates the column reads 0; no such build captured a post-cutover
table, so the stored level is used as-is). `schema::table_sync_capability` gives a table's
level: 0 for the twelve cutover tables, the `GATED_SYNC_TABLES` level when listed, and
otherwise `TABLE_READINESS_LEVEL` (1), so an unlisted table is never level 0 (§4.1).
Capture cuts an entry, and the push planner a batch, wherever the level changes, so
batches are single-level and an ungated prefix still ships. `crr_migrate` converts in
`SYNC_TABLES` order and `crsql_as_crr` backfills at the next `db_version`, so after a
cutover (watermarks reset to 0) the level-0 history is captured ahead of any later
table's rows. A gated batch carries `X-YapStack-Batch-Capability`.

Before the first batch above level 0, the drain needs proof that the relay enforces the
gate: a raise that left the floor at or above the asked level, a raise refused naming
blockers, a 409 `sync_capability_floor`, or a 426. A relay that predates the gate ignores
the batch header and would store the batch. The proof is a connection-scoped TEMP marker
(`state::capability_gate_proven`, like `seq_reconciled`), so each drain spawn proves it
again against the relay it talks to now. It is also dropped when a cycle finds the relay
unreachable. Without it the drain asks for the raise first. An accepted
raise that leaves the floor below the asked level proves nothing and counts as a missing
gate. A 404 or 405 on `PUT /sync/capability` means the relay predates the gate
(`SyncError::CapabilityGateMissing`): the push holds in `client_seq` order, lane status
shows "Your sync server needs an update" ("Changes made on this device are waiting until
the sync server is updated. Changes from your other devices still arrive."), and pull
carries on. On 409 `sync_capability_floor` the drain tries the raise and retries once. A
refused raise holds the push in `client_seq` order and lane status names the blocking
devices, offering the roster's Remove; pull carries on.

Both refusals back off (TEMP, per connection, O3 as amended 2026-11-02): 60 s from when
the refusal arrived, doubling per refusal of the same kind and level to 15 min, which
bounds how long an unblocked raise waits. While it waits, the cached refusal is returned
without pushing or asking; it only ever withholds, and a batch below the refused level
isn't held by it. A blocker refusal's backoff ends when a raise succeeds, when a pull
shows the floor at or above the refused level or either relay level changed, when the
device index (`GET /devices`, read for lane status) shows every named device at the level,
revoked or gone, and when this device removes another device. A "no gate" backoff ends
when a cycle finds the relay unreachable (upgrading the relay restarts it) or on a respawn;
otherwise it simply runs out on the same schedule. An SSE wake alone resets nothing. A 426 shows
"Update YapStack to keep syncing". A device below `requested` sees "Another device needs
you to update YapStack". The transport classifies capability 409s by body `code`, so they
never reach the `client_seq`-regression recovery that drops the unacked outbox; only a
409 whose body is the relay's `conflict` code does, and an unreadable or unrecognised 409
stays an error that leaves the outbox intact. Lane status shows a capability refusal once,
in its notice, and still shows the other direction's error.

The client's snapshot publish (`SyncTransport::put_snapshot`) has no caller yet and sends
no content level (0). The seed path that adds a caller must declare the snapshot's content
level and apply the push rule above level 0.

The client persists the last `required`/`requested` levels the relay returned, per
workspace id (`_yapstack_sync_meta` key `relay_capability:<workspace>`; an account switch
starts from nothing). That copy is for UX and the feature gate only (ADR 0006 §5.4,
§5.6): the nudge survives a restart from it, but it never authorizes a push, which the
relay checks against the floor it holds right then.

`min_client_version` is compared by semver precedence (`1.0.0-alpha.11 <
1.0.0-alpha.12 < 1.0.0`). The relay's default is the prerelease floor `1.0.0-alpha.0`,
so alpha builds aren't nagged. The drain refreshes it from `GET /sync/info` on its first
cycle, whenever the relay's reachability flips, and otherwise every 15 minutes, on the
transport's client and without ever waiting on it: the fetch runs on the drain runtime only
while the drain is already awaiting, so a slow relay can't delay a cycle, the first-cycle
latch or the stop check. The last-seen value is persisted per workspace
(`relay_min_client_version:<workspace>`, kept while the relay is unreachable, removed when
the relay stops publishing one) and the advisory shows in lane status (ADR 0006 §5.9).

### 9.3 Isolation

Every tenant table is `ENABLE` + `FORCE ROW LEVEL SECURITY` on a transaction-local
`app.tenant_id` set only from the validated JWT; the predicate fails closed. The relay
serves as the non-owner `yapstack_app` role; migrations run as the owner in a one-shot
container (`YAPSTACK_MIGRATE_ONLY`), which also sets the app role's password.
Pre-tenant login/recover resolve the workspace through the `SECURITY DEFINER`
`yapstack_lookup_login`. A CI test scans every stored byte for a plaintext canary.

### 9.4 Operational knobs

`YAPSTACK_TRUSTED_PROXIES` (XFF honoured only from listed peers, fail-closed),
`YAPSTACK_SIGNUP_INVITE`, `YAPSTACK_GC_*`, `MINIO_PUBLIC_ENDPOINT`, rate limits in
`[ratelimit]`, `[storage]` (absent ⇒ audio and snapshot presign disabled), `[limits]`
(absent ⇒ AllowAll, admin API unmounted). Argon2 verifier hashing runs on the blocking
pool under a semaphore.

### 9.5 Changing the vault key

CRYPTO_SPEC §16 is authoritative; no app does this yet. `POST /account/rotate` (`rotation.rs`)
writes the next epoch's list, both wraps, recovery verifier, keyring and one envelope for each
device in one transaction, or nothing. It locks the user row, the capability floor and the list,
then the device rows. A second rotation, or a list upload for the same counter, therefore waits
and gets a conflict. The relay checks the epoch, the counter, the password, that the devices are
those of the stored list, each with one envelope, and the device's `proof`. It can't check what
is sealed inside.

A rotation ends every sign-in that isn't bound to an approved device, every recovery grant and
password waiver, and every pairing permission. The old recovery code stops working with it.

Push, audio presign and snapshot presign carry the epoch they sealed under
(`X-YapStack-Key-Epoch`, absent = 0), and `PUT /auth/password` has `vault_key_epoch`. Any other
than the stored epoch gets 409 `key_epoch_stale` with `vault_key_epoch`, never `conflict`. Pull
answers with `vault_key_epoch`. Sign-ins and recovery read wrap, list and keyring together under
the user row lock, so an answer never mixes two epochs.

**Following it** (`yapstack-sync-client`, `key_follow.rs`; the sync loop doesn't call it yet).
`follow_key_change` asks `GET /account/keys`, makes every check of CRYPTO_SPEC §16.5 and saves the
new key, the earlier ones and the list's counter in the session in one write. If the session's
account, key, keyring or list moved meanwhile, it starts again. If nothing changed it writes
nothing, unless an older app dropped the keyring. The app reads its saved lists for it, then
compares and saves the new list. An error leaves the session as it was, except that a write that
fails can leave the new key saved; memory then follows the file. A lower epoch is a restored
relay. So is a missing route above epoch 0, if `GET /sync/info` answers without `key_rotation`;
otherwise the device asks again later.

The commands that sign or wrap with the account's key follow a change first: approve, remove and
making a recovery code when another key signed the relay's list, and a password change after
`key_epoch_stale`, which it then sends once more. A recovery code that is on screen when the key
changes can't be wrapped again, so the person makes another.

---

## 10. Front-end surface

### 10.1 Settings → Sync

Signed out, the page asks "Do you already use YapStack on another device?" and each
answer opens the wizard on its path (§10.2). Signed in, sections keep one order in every
state:

1. **Status** (`SyncStatusCard.tsx`): one line for where sync stands, with its reason and
   action. Before sync is on, it reads checking, removed (§5.7, Sign out), sign-in
   expired (phase `auth_expired`), waiting for approval (names the devices that can
   approve), or off. A device list that can't be read changes none of that: it is a
   separate row with its reason and action. While sync is on, the line comes from
   `deriveSyncHealth` (§10.3). Other problems that hold at the same time (an error,
   unreadable changes, capability notices and the version advisory of §9.3, §4.3 setup
   failures) get their own rows in the card. Only a running drain counts unreadable
   changes, so the store keeps the last count while sync is off, until the app restarts.
2. **Devices** (`SyncDevices.tsx`): this one, then requests to join (Review), then the rest
   with system and last seen, and **Details** (code, and Remove, which asks for the
   password and says what removal does not guarantee, §5.7). **Add device** opens a guide
   with this account's address and email. An unapproved or removed device gets no
   Review, Remove or Add. The list stays at its last known contents while the Relay
   can't be read, since a failed fetch returns an empty one.
3. **Recordings on this device**: audio backup and downloaded audio, only when there is any.
4. **Account**: email with Change password, **Recovery code** with Replace (below), Relay host
   with Change (signs out).
5. **This device**: Turn off sync (§5.9) and Sign out.

**Replacing the recovery code** (`RecoveryCode.tsx`, `useRecoveryCode.ts`). The row says whether
the code is from sign-up or when it was replaced. Only an approved device shows it. The dialog
checks the owner as pairing does (`OwnerCheck.tsx`), shows the new code marked "Not active yet",
asks for its last 4 characters from the person's own copy, and only then calls
`sync_activate_recovery_code`. Every outcome says which code to keep:

- Closing before the switch asks first, then calls `sync_cancel_recovery_code`.
- From the moment a switch is sent until a clear answer, the row says to keep the codes and offers
  Try again. After a restart the same code can't be sent again. Once the Relay answers, a notice
  names the code that works. Only a switch that never arrived stays open, and the row offers
  Replace.
- A code whose screen went away before the switch gets a notice that it isn't active, and never a
  Try again: it may not have been saved. The status can't tell it from a sent one while an earlier
  code is unconfirmed, so the page remembers which code it sent.
- An answer that comes after the dialog is gone shows as a notice. Trying again from the row can be
  closed while it runs, because the page says how it ended.
- The notice that a Relay went back waits until no switch is unconfirmed, because the code saved last
  may still work.

The app keeps the record of what was sent (CRYPTO_SPEC §16.7). The page keeps two things in memory,
never the code: that the waiting code was sent from here (with the request under way), and an answer
nobody has seen, because Rust takes a clear answer as told. When the Relay can't answer, the row
shows the status's `problem` and still says what this device knows. The notices of
`sync_recovery_code_status` show under the status card until dismissed. The status is asked for
when the page opens, when a switch settles, when the window gets focus and after the dialog closes.
While the Relay couldn't be reached, it is asked for again each time sync gets through.

Rust's text is shown as it is: it often ends with what to do. `describeSyncError`
(`lib/syncErrors.ts`) replaces only text with a technical shape (Relay status, request,
OS, database, decoding and cryptography errors) and keeps the original behind **Details**. A failed action keeps its dialog open with the
reason; one that succeeds moves focus to the status line. Deep links: `settingsRequest`
`"sync"` (glyph, toast) opens the page and `"sync-setup"` (onboarding) also opens the
wizard.

### 10.2 Setup wizard

`question → server → account → approval → turn-on → done`. The page answers the question
itself, so from there the wizard starts at the server step; from onboarding it asks, or
resumes at turn-on when the Relay has listed this device as approved, else at approval.
"Yes" leads to signing in and "No" to creating an account, and the account step links to
the other for a wrong answer.

The server step probes on blur/paste/Enter, shows the typed failure with "Use this
address anyway", warns without blocking when the address is `http://` on another computer
(sign-in details would cross the network unencrypted), and treats a version gap as advisory. The recovery-code ceremony locks
the dialog until acknowledged. Codes appear in the approval step, the approver's dialog
and a device's Details. The approval step advances only when the Relay lists this device
as approved (`isSelfApproved`). An empty or failed list is never an approval, after signing
in too: the step then says it is checking, and keeps the approvers it last knew. A list that
loaded without this device, or with it removed, offers to sign in again. Signing
in again resumes sync only where it was on.

### 10.3 One status derivation

`deriveSyncHealth({ conn, status, signedIn, syncEnabled })` is how sync is
doing on this device, in precedence order:

`off` → `stopped` (`keyStop`, below) → `unreachable` (probe failure or drain `unreachable`) → `auth-expired` →
`update-needed` (`update-required` notice) → `error` (phase error or any `lastError`) →
`syncing` (a push held by `waiting-for-devices` or `relay-needs-update` reads as
`pending`) → `catching-up` (phase or `pullBehind > 0`) → `backing-up` (recordings
uploading beyond the first-time library backfill, `audioUploadOutstanding -
audioBackfillOutstanding > 0`: "Backing up recordings") → `pending` → `quarantined`
("Synced, N changes unreadable") → `starting` (nothing left to do but no successful cycle
yet) → `caught-up`.

`deriveSyncDisplay` puts `removed` and the approval states first (`off` signed out →
`removed` → `waiting-approval` → `approval-needed` → `off` not enabled) and is what the
sidebar glyph renders; the page uses `deriveSyncHealth` so a request to join doesn't hide a
problem.

The sync icon turns (one turn every 2 s, linear) while sync is sending or receiving:
`syncing`, `catching-up` and `backing-up`; the first-time library backfill shows only in
the Audio backup row. It never turns for a held push, a problem or any idle state, and
Reduce Motion keeps it still; the status text says the same. The drain publishes
`syncing` before each push batch goes up, so a push in flight shows while it runs, not only
once it has landed.

The glyph polls every 5 s (2 s while syncing, catching up or backing up recordings) once the user has ever signed
in or enabled sync, and raises a persistent "A new device is requesting access" toast per
pending peer count change.

**Sync stopped over the account's key.** The status carries `keyStop` (`key_stop.rs`) while this
device can't go on with the account's key. It is kept in memory: a command that follows the key
or a sign-in sets it. It ends when the Relay's answer about the keys passes this device's checks
and the list that came with it is saved, or by signing in or out; a request that merely worked
doesn't end it. The page then says "Sync stopped on this computer" with the reason, also with sync
off. If the sign-in has expired, "Sign in again" is there too:

| `kind` | When | Button |
| --- | --- | --- |
| `notConfirmed` | The key was changed and the change didn't pass this device's checks | Sign in again |
| `relayWentBack` | The Relay serves an earlier key than this device has | Check for updates |
| `removedDeviceBack` | The Relay's list brings back a removed device | Check for updates |
| `otherKey` | A sign-in found a key this device can't place | Check for updates |
| `earlierKeysUnreadable`, `listDoesntFit` | A sign-in could open the key, but not what belongs to it | None: only the Relay's owner can help |

One failed sign-in replaces `notConfirmed` with its own reason; it never replaces `relayWentBack`.
An account whose key was never changed has no `keyStop`. While stopped, the Sign out and Change
Relay dialogs say that keys may be lost, the Audio backup row claims no progress, the password
dialog doesn't suggest signing out, and the notice that the Relay went back to an older recovery
code is hidden, since the code can't be replaced then.

### 10.4 First-run onboarding

An optional step "Use YapStack on more than one device?" hands off to the wizard after
onboarding completes.

---

## 11. Versioning and evolution

- **Additive-only schema changes between releases** (decision report §6.2). A new
  synced column is one `ALTER TABLE` migration in `yapstack-schema`, which `run_migrations` wraps
  through `crsql_alter` on a CRR DB. `OUT_OF_BAND_ALTERS` is only for the columns the front end
  used to add at runtime (§4.3); nothing new goes in it. A new synced
  table is a `CreateSyncTable` migration (§4.3) and ships gated (§4.1, §9.3); it never
  bumps `SYNC_SCHEMA_VERSION`.
- `SYNC_SCHEMA_VERSION` (1) and `CRSQLITE_ENGINE_VERSION` (16003) are bound into every
  changeset AAD; the relay's plaintext copies are untrusted hints. Because the AAD
  binds the **local** versions, any version skew between peers quarantines wholesale
  until the lagging device updates and retries — this is the v1 posture (§14 D9).
- Relay `min_client_version` is advisory ("update this app"). The per-tenant floor is
  the sync capability gate (§9.3, ADR 0006 §5), keyed to the level each device reports,
  not to its version. There is still no device staleness lifecycle (§14 D5).
- Relay `protocol_version` is **2** since A10 (the login challenge). The client checks
  only that the field is present (the not-a-relay sentinel); the version itself is
  informational. Compatibility is enforced by behaviour: a client older than A10 signs in
  without a proof, binds no device and has every write and content read refused (its drain shows the
  verbatim HTTP 403), and a client newer than the relay refuses to sign in when no
  challenge is issued ("update the relay"). The compose stack renders `protocol_version =
  2` into `yapstack-relay.toml`.
- Envelope version byte `0x01`, authenticated as the first AAD field (CRYPTO_SPEC C1).
- Server migrations are additive; the migrate one-shot re-runs on upgrade. The relay and the
  one-shot compare every embedded migration with the ledger by number and checksum: a missing
  one is applied whatever its number (or, for the serving role, refused), a changed one is
  refused, and ones the relay doesn't know are allowed, so an older relay runs on a newer
  database (`migrate_flow.rs`).

---

## 12. Invariants and where they are pinned

| # | Invariant | Test |
|---|---|---|
| I1 | The relay never stores plaintext | `sync_flow::plaintext_sentinel_never_appears_in_stored_server_bytes` |
| I2 | Cross-tenant reads are denied at the API | `sync_flow::cross_tenant_reads_are_denied_at_the_api`, `rls_nonowner_flow::*` |
| I3 | `changeset_seq` is dense, monotonic, commit-ordered, gap-free under concurrency | `sync_flow::push_assigns_dense_seqs_and_is_idempotent`, `concurrent_pushes_are_gap_free_and_monotonic` |
| I4 | Reused `client_seq` with different content is rejected, identical retry deduplicated | `sync_flow::push_rejects_seq_regression_but_allows_identical_retry` |
| I5 | Refresh-token reuse revokes the family, except a retry whose successor wasn't renewed; that returns the same tokens and never starts a second chain, and two holders are noticed at the next renewal (§5.8) | `sync_e2e` `lost-renewal`; `auth_flow::signup_login_refresh_and_reuse_detection`, `a_renewal_whose_reply_was_lost_can_be_asked_for_again`, `a_retry_*`, `two_holders_of_a_sign_in_are_noticed_at_the_next_renewal`, `concurrent_renewals_with_one_token_make_one_chain`; `sign_out_flow::a_lost_renewal_cannot_be_asked_for_again_after_signing_out`; `decline_flow::a_declined_device_loses_its_sign_in_and_is_told_why` |
| I6 | Roster counter strictly increases; concurrent uploads are compare-and-set safe | `auth_flow::roster_counter_anti_rollback_rejects_stale_or_equal`, `concurrent_roster_uploads_are_compare_and_set_safe` |
| I7 | Only an active caller may write the roster; a pending device enrols pending and is promoted by a roster | `auth_flow::pending_caller_put_roster_forbidden_active_accepted`, `unknown_device_enrolls_pending_then_roster_promotes` |
| I8 | Auth throttles cannot be rotated by a spoofed `X-Forwarded-For` | `client_ip_spoof::*` |
| I9 | Audio presign never reports a phantom done; refcount is mapping-count | `sync_flow::audio_presign_d8_refcount_and_dead_put_never_false_done`, `…already_exists_only_when_object_present` |
| I10 | GC deletes the object before the row and only past the grace period | `gc_flow::*` |
| I11 | Every §13 KAT vector reproduces, including the literal recovery split | `yapstack-crypto/tests/kat.rs`, `kat_recovery_regression.rs`, `audio_stream.rs` |
| I12 | Two devices converge through the relay; random programs converge | `runtime::two_devices_converge_through_relay`, `convergence_proptest` |
| I13 | Independent UUID libraries merge as a lossless union; shared ancestry is lossy by design | `merge_semantics::*` |
| I14 | Unknown-column changes quarantine and replay after migration | `remediations::r7_quarantine_replay_across_schema_gap` |
| I-NT1 | A row for a table that isn't a CRR locally never fails a changeset: it waits in the schema quarantine, the watermark advances, and it replays once the table is a CRR; one failing stashed row never blocks the others | `outbox::tests::wedge_regression_new_table_sentinel`, `quarantine::tests::*`, `remediations::absent_tables_are_tolerated_by_migrate_cascade_and_uniqueness` |
| I15 | Dedup and cascade never destroy a partially merged or not-yet-merged row | `data_integrity_prove::*` |
| I16 | A restored DB re-acquires its own history (own echoes merge) | `outbox` restore tests |
| I17 | Stale CRR triggers are detected and healed without touching sync state | `trigger_arity::*` |
| I18 | Audio round-trips byte-equal; wrong identity or truncation fails verification; cache is never written on failure | `audio_queue::*`, `audio_fetch::*` |
| I19 | A pending device cannot enable sync; sign-out keeps the anchor; an account switch resets watermarks and the outbox, and sends the whole library | `sync.rs` unit tests (`reconcile_account_binding_*`, `switching_account_*`), `SyncSetupWizard.test.tsx` |
| I20 | One status derivation with the stated precedence; "Up to date" only when nothing is pending, behind, quarantined, failing or unreachable | `syncDisplay.test.ts`, `SyncStatusGlyph.test.tsx` |
| I21 | Failing drain cycles surface after two in a row and clear on success; a rejected refresh expires the session without a hot loop | `yapstack-sync-client` unit tests (`fail_surface_step`), and its `refresh_status_401_is_terminal_others_transient` |
| I22 | The boot sweep never finalises or deletes a foreign recording | `db.rs` sweep matrix tests, `NoteDetailView.test.tsx` |
| I23 | A device that is pending, revoked or not named by its sign-in cannot write, read content or learn how much there is; a removal ends its open stream, and so does its access token running out (§9.1, CRYPTO_SPEC §7.5 step 3) | `auth_flow::pending_caller_cannot_push_or_presign_active_can`, `read_access_flow.rs`, `stream_flow.rs`, `sync_e2e` `stream-expiry` |
| I24 | A recovery sign-in enrols the device and lets it re-bootstrap the roster exactly once; the grant never lands on another account's device (§15.A) | `auth_flow::recovery_enrols_device_and_lets_it_rebootstrap_roster_once`, `recovery_cannot_arm_a_grant_on_another_accounts_device` |
| I25 | A password change needs an active device plus the current `auth_key` or a fresh recovery waiver, keeps `salt_enc`, and revokes every other device's refresh families (§15.C) | `auth_flow::change_password_requires_reauth_or_fresh_recovery_and_keeps_salt` |
| I26 | Removing a device revokes its access, requires re-authentication, and re-enrols it pending with no grant; the removed device is told so and refuses to enable (§15.D) | `auth_flow::device_removal_revokes_access_and_requires_reapproval`, `device_removal_reauth_and_revoked_row_edges`, `SyncTab.test.tsx` ("a removed device is told so…"), `sync::tests::removed_device`; after its sign-in runs out: `decline_flow::a_declined_device_loses_its_sign_in_and_is_told_why`, `device_list_tests::a_removed_device_says_so_after_a_restart_with_an_expired_sign_in`, `a_renewal_refused_after_removal_while_asleep_says_removed`, `an_ordinary_expiry_still_says_sign_in_again` |
| I27 | A password holder cannot mint a token for another device's identity; a sign-in without a valid proof binds no device and cannot write or read content (§15.K) | `auth_flow::password_holder_cannot_impersonate_another_device`, `yapstack-crypto sign::login_pop_message_field_order_and_domain` |
| I28 | The relay's plaintext roster counter must match the signature-bound one before the client signs anything (§5.4) | `yapstack-sync-client` unit test `relay_plaintext_counter_must_match_the_signed_one` |
| I-NT2 | The full secondary-index set of a freshly migrated non-CRR DB equals the set after cutover plus migrations; a `SyncIndex` migration never stales CRR triggers and refuses every UNIQUE index (§4.3) | `r3_migration::crr_migration_preserves_secondary_indexes`, `db_service` tests `cutover_keeps_the_fresh_index_set`, `v18_restores_the_fresh_index_set_on_a_db_cut_over_without_indexes`, `sync_index_*` |
| I29 | A row of a post-cutover table never reaches a relay whose floor is below its level: an unlisted table is level 1, capture and push never mix levels, nothing above 0 is sent before this connection has proof the relay enforces the gate, and a cached refusal only withholds (§9.3) | `schema::a_table_outside_the_cutover_set_needs_at_least_table_readiness`, `outbox::never_synced_device_holds_rows_of_a_post_cutover_table_until_the_floor_rises`, `an_accepted_raise_that_leaves_the_floor_below_proves_nothing`, `an_unreachable_relay_forgets_the_gate_proof`, `captured_levels_cut_batches_and_the_ungated_prefix_acks`, `a_relay_without_the_capability_gate_never_receives_a_gated_batch`, `the_gate_proof_is_per_connection_so_a_respawn_proves_it_again`, `a_blocked_raise_backs_off_until_the_relay_or_the_roster_changes`, `the_backoff_runs_from_when_the_refusal_arrived`, `a_pull_showing_the_floor_raised_ends_the_backoff`, `a_persisted_floor_never_authorizes_a_gated_push`, `restored_outbox_keeps_entry_levels_and_stays_held`, `restored_relay_below_the_old_floor_refuses_again`, `sync.rs` `account_switch_recaptures_gated_rows_at_their_level_and_starts_the_floor_from_nothing` |
| I30 | A `CreateSyncTable` migration is recorded once it applies, or after a failure once its table and each of its indexes are present (on a CRR DB the table a CRR with current triggers); a run cut short reruns, one that isn't recorded is reported in lane status until that same check passes, the drain heal converts a table a run created but didn't convert, and converting never leaves `foreign_keys` changed (§4.3) | `db_service` tests `create_sync_table_*` (incl. `…refuses_an_index_name_another_table_has`), `a_failed_create_sync_table_*`, `every_create_sync_table_migration_is_crr_compatible`; `schema::ensure_crr_*`, `ensure_sync_tables_crr_*`; `sync.rs` `drain_heal_*`, `drain_connection_prep_converts_unconverted_sync_tables`; `SyncTab.test.tsx` ("a synced table whose setup didn't finish…"). Run in CI by "Rust sync feature (macos-latest)" |
| I31 | A write that reported success while sync was being turned on is in the library afterwards, whether the cutover finished or rolled back; one that arrives during the swap waits and is never refused; a row left behind in the old file, an edit included, rolls the cutover back (§6.1) | `sync.rs` unit tests `a_row_added_while_the_cutover_copies_is_kept`, `an_edit_made_while_the_cutover_copies_is_kept`, `every_kind_of_write_made_while_the_cutover_copies_is_kept`, `a_swap_that_can_neither_finish_nor_go_back_is_recovered_at_the_next_launch`, `the_swap_waits_for_another_program_to_let_go`, `a_backup_that_cannot_be_moved_aside_is_never_replaced`, `a_second_cutover_waits_for_the_first_and_finds_it_done`, `an_edit_undone_while_the_cutover_copies_is_kept`, `writes_made_during_the_swap_wait_and_land_in_the_new_library`, `writes_made_during_a_swap_that_fails_land_in_the_original_library`, `the_cutover_rolls_back_when_the_old_file_changed_after_the_catch_up`; `yapstack-sync-client` unit test `a_restore_that_fails_at_launch_is_tried_again_at_the_next` |
| I32 | A relay restored from a backup loses no change that a syncing device still has, and no device skips a change stored at a reused number (§6.4.1) | `relay_restore::*`, `audio_queue::uploads_are_checked_again_after_a_relay_restore` |
| I34 | Signing out or turning sync off wins over an enable that is still running: no lane starts and the old session isn't written again (§6.1) | `yapstack-sync-client` unit tests `stopping_sync_*`, `turning_sync_on_again_ends_the_old_drain_first` |
| I35 | Only an active device declines, and only a waiting one; decline against approve has one winner and the row agrees with the roster; a declined device loses its sign-ins, is told why, and can ask again or recover, and a late decline doesn't touch the new request; `declined_at` never outlives `revoked` (§5.4) | `decline_flow.rs`, `rls_nonowner_flow::declining_a_device_works_and_isolates_under_app_role` |

---

## 13. Where the earlier documents went

| Document | Status | Absorbed as |
|---|---|---|
| `~/Documents/Plans/YAPSTACK_SYNC_ARCHITECTURE.md` (outside the repo) | superseded for the repo's purposes | §1 posture, §3, §4, §11; every `architecture §N` reference in code and CRYPTO_SPEC maps per the table below |
| `docs/CRYPTO_SPEC.md` | **normative, unchanged** | cited throughout |
| `docs/self-hosting.md`, `deploy/README.md` | current operator docs | §2, §9.4 |
| `docs/plans/SYNC_REMEDIATION.md` | executed; historical | §6, §14 D19 |
| `docs/plans/SYNC_PAGE_REDESIGN.md` | executed, then superseded by the 2026-09-06 wizard decision | §10 |
| `docs/plans/AUDIO_ROUND_TRIP.md` | executed (S1–S3); S4 not built | §7 |
| `docs/plans/LIVE_SESSION_STATE.md` | executed | §8 |
| `SYNC_REVIEW_FINDINGS.md`, `SYNC_REMEDIATION_PLAN.md` (untracked, local) | every CONFIRMED finding has a landed fix commit; the PLAUSIBLE cutover race got only the no-CREATE guard | §14 D19, §15 |
| `docs/goals/sync-backend-v1/` (local board) | closed | owner decisions listed in §14 |
| `docs/plans/ENTITLEMENTS_SEAM.md` (local, not committed) | design source for the limits vocabulary, cited by the entitlements crate, the relay's admin/choke modules and migrations 0001/0002 | `crates/yapstack-entitlements` crate docs, this §9.4 (`[limits]`), §1.1 posture item 3 |

**Other citation vocabularies in code comments:** `T0NN` are goal-board task ids and
`RN` / `Item N` are remediation-round and review-finding numbers from the closed board and
the untracked review files — historical provenance, not documents a reader can open. A
bare `DN` outside this file refers to the decision list of the plan document the comment
sits next to (`LIVE_SESSION_STATE.md` D1–D8, `AUDIO_ROUND_TRIP.md` D6–D10), never to this
file's §14 register.

**`architecture §N` cross-reference** (code comments were re-pointed to these targets in
the merge cleanup; CRYPTO_SPEC keeps the original citations): §4.2/4.3 key scheme → CRYPTO_SPEC §2–§4; §4.4
bootstrap → this §5.3; §4.6 settings → this §4.5; §5 stack → this §3, §9.3; §6
migration → this §11; §6.3 quarantine → this §6.4; §6.4/6.5 floor and lifecycle →
not implemented (§14 D5); §7a/7b protocol → this §6.3–§6.4, §9.1; §8 shares → not
built; §9 audio → this §7 (format per CRYPTO_SPEC §1.5); §10 guardrails → this §9.1,
§9.4; §14 DTO placement → `yapstack-common`; §15 verification → this §12.

---

## 14. Divergence register (documents vs. implementation)

Each row states what a document said, what the code did on 2026-09-10, and the
resolution. Rows are resolved history: **Done (commit)** names the landing commit,
"Spec wins" means the document was wrong and this file is the reference, "Decision"
points to §15. Nothing in this table is still open.

| # | Source says | Code does | Resolution |
|---|---|---|---|
| D1 | The normative architecture is `YAPSTACK_SYNC_ARCHITECTURE.md`, cited as `architecture §N` by CRYPTO_SPEC and ~40 code comments | That file is not in the repository | **Spec wins.** §13 carries the mapping; the file is not to be committed |
| D2 | Decision report §4.2: two Argon2 passes with `salt_auth` and `salt_enc` | One pass + HKDF split (CRYPTO_SPEC §2.3) | CRYPTO_SPEC is authoritative; the report was a draft |
| D3 | Decision report §7a: SSE events carry `(changeset_seq, ciphertext)` | Wakeup events carry the seq only; pull is the truth | Spec wins (the blind hint is the safer design) |
| D4 | Decision report §9: `Content-MD5`, multipart > 100 MB, lazy re-hash, `GET /audio/{session_id}` | STREAM envelope, part-id addressing, pinned-length presigned PUT, AEAD tags as verification, no multipart | CRYPTO_SPEC §1.5 + this §7 are authoritative |
| D5 | Decision report §6.4–6.5: version handshake, per-tenant schema floor, device `active → stale → retired` | Only an advisory `min_client_version`; `devices.state` and `last_seen` are dead columns. The per-tenant floor exists as the sync capability gate (§9.3, migration 0014) | Version handshake and staleness lifecycle not implemented, documented (§11). Additive-only stays the safety lever; the columns stay (**§15.I**) |
| D6 | Decision report §8, CRYPTO_SPEC §8–§9: private-link shares and a JS share-viewer | `shares` table on both sides only; no routes, no UI, no JS stack | Not built; deferred. CRYPTO_SPEC §8/§9/§13.6 stay as the future contract |
| D7 | Decision report §4.6, Phase 3: per-field settings sync, AI keys vault-wrapped | `SETTINGS_SYNC_POLICY`, `projectSyncedSettings`, `stripAiSecrets`, `prepareAiConfigForSync` existed with no caller | **Done (78e0bf3):** `sync-policy.ts`, its test and the AI-wrap helpers deleted; the classification lives in §4.5 |
| D8 | Decision report Phase 3: default server URL is the hosted relay | `DEFAULT_SYNC_SERVER_URL = ""`; the hosted hostname does not resolve | Self-host only until a hosted relay exists (**§15.G**) |
| D9 | Decision report §6.1: a v2 device's unknown column is applied-known / quarantined-rest by v1 | Both true, but because the changeset AAD binds the **sender's** schema/engine version, any bump of `SYNC_SCHEMA_VERSION` quarantines every changeset from the newer device wholesale until the older updates and retries | Documented v1 posture; a version bump is a coordinated update. **§15.J** |
| D10 | `self-hosting.md`, SYNC_REMEDIATION §6b: snapshot seed/join "designed and partially built, not available" | Server `POST /snapshot/presign` + `GET /snapshot`, engine `snapshot.rs`/`reconcile.rs`, transport methods; no Tauri command | **Done (78e0bf3):** `reconcile.rs` and its tests deleted; `resite_as_fresh_peer` moved to `snapshot.rs` (the shared-ancestry test needs it); snapshot seam kept for compaction (§15.F) |
| D11 | CRYPTO_SPEC §7.5 step 3: a pending device "may pull/read" | The client refused `sync_enable` while pending; the relay gated only `PUT /devices/roster` — push, pull and audio were open to a pending token | **Done (78e0bf3, I23):** `devices::require_active_caller` gates push and audio presign (later also snapshot presign and password change); pull and audio GET stay open. `sync_enable` refuses a pending, removed or unlisted device with an honest message |
| D12 | CRYPTO_SPEC §4.3 password change (LOCKED flow) | No endpoint, no command, no UI | **Done (7820584, A9, I25):** `PUT /auth/password`, `sync_change_password`, Account row + post-recovery offer (§5.6) |
| D13 | CRYPTO_SPEC §4.4 vault-key rotation, §6.3 recovery-code revocation | Epoch is always 0; nothing rotates or re-wraps | Replacing the recovery code is done (CRYPTO_SPEC §16.7, A14; §10.1). Rotation (CRYPTO_SPEC §16, A13) was ratified on 2026-12-28. Its shared crypto and the relay's part (§9.5) are built, and no app uses them yet; the anti-rollback plumbing (epoch in AADs, roster, session store; the key check at sign-in, recovery and pairing) is in place |
| D14 | CRYPTO_SPEC §7.5: recovery re-establishes the device | `sync_recover` sent no device identity; the token had no `client_id`; the device was neither enrolled nor able to write the roster | **Done (23202d2, A7, I24):** recovery enrols the device and may re-bootstrap the roster once (§5.5) |
| D15 | CRYPTO_SPEC §10: vault key and device key live in the OS keychain | Identity in the keychain; the session (vault key + tokens) sealed in `sync-session.enc` under a keychain-held wrapping key in release; plaintext dev file in debug | **Done (c86d4eb):** CRYPTO_SPEC §10 amended (A8) to describe the sealed session store; recorded in §5.1 |
| D16 | CRYPTO_SPEC §7.3 roster entries: `client_id, ed25519_pub, label, added_at` | Same; `platform` is device-index metadata, **not** in the signed roster | Accurate; `platform` is advisory like `label` |
| D17 | `self-hosting.md`: "choose self-host, paste your relay URL"; "Settings → Sync → enable" on each device | The wizard has one server-address step (no hosted/self-host choice) and the second device must be approved before it can enable | **Done (c86d4eb):** doc updated |
| D18 | `CHANGELOG.md` Unreleased: sync "not yet included in official release builds" vs README "official releases include sync going forward" and `release.yml -f sync` | The release workflow on this branch builds with sync; no tag has shipped it yet | **Done (c86d4eb):** CHANGELOG wording updated |
| D19 | SYNC_REMEDIATION §3 tree-shake list; SYNC_REVIEW_FINDINGS 21 findings | All listed removals landed (`sync_info` → `sync_probe`, seed/join unregistered, device_list/wrap_secret/repair_oversized/legacy migration gone); all 21 findings have fix commits between `15ed390` and `517c699`; the audio lane's uninterruptible idle sleep remained a deferred nit | Plans marked historical; **Done (78e0bf3):** the audio lane's idle wait is 250 ms slices that re-check stop |
| D20 | SYNC_PAGE_REDESIGN §0.6: "single adaptive page, not a wizard" | Wizard from Settings, ratified 2026-09-06 | Plan marked superseded |
| D21 | AUDIO_ROUND_TRIP D10: blob GC deferred; S4 custom `audio_save_location` feeds the fetch cache | GC implemented (migration 0006, `gc.rs`); the fetch cache lives beside the database regardless of `audio_save_location`; `tenant_usage` was never decremented | GC done; S4 not built; **Done (78e0bf3):** the GC row-delete transaction decrements `tenant_usage.storage_bytes` (floored at 0) |
| D22 | Decision report §10: audit log of RLS denials; §15: nightly completeness check | Neither exists; completeness is read at drain spawn and its tips fold in per cycle; the dense cursor makes client-side gaps impossible | Not built; not needed for correctness. Drop from the contract |
| D23 | `lib/sync.ts` `SyncPhase` included `preparing`; `syncConfig.lastChangesetSeq` was persisted; `billingUrl` was a status field | Rust never emitted `preparing`; `lastChangesetSeq` had no writer; `build_status_dto` always set `billing_url: None` and the probe did not read it | **Done (78e0bf3):** removed (the relay's `GET /sync/info` still echoes an operator-configured `billing_url`; no client reads it) |
| D24 | `SyncError::CryptoSkip` docs: the drain **stops** at an undecryptable changeset | `pull_direction` quarantines and **advances** | **Done (78e0bf3):** removed |
| D25 | Relay compaction design (2026-08-28, local scratchpad) | Not implemented; the owner's relay holds ~12 000 changesets, so a fresh join replays all of them | Design written up as [`plans/RELAY_COMPACTION.md`](plans/RELAY_COMPACTION.md); **awaiting ratification** (§15.F) |
| D26 | ADR 0006 §2: the CRR rebuild keeps a table's secondary indexes | `transform_and_crrify` replayed triggers only, so cutover dropped every secondary index (the owner's synced DB kept just the two `lib/db.ts` re-creates); sessions-by-day and segments-by-session became full scans | **Done (FP2a):** indexes captured and replayed at cutover; migration v18 (`SyncIndex`) restores them on databases already cut over (§4.3, I-NT2) |
| D26 | `docs/ARCHITECTURE.md`, `INDEX.md`, `GLOSSARY.md` | No sync section, no sync entries, no sync terms | **Done (c86d4eb)**; re-aligned with the shipped slices in the merge docs pass |
| D27 | ADR 0006 §5.4: a missing batch header means 0, "which covers older builds"; entries captured by older builds can't hold rows for new tables | A relay that predates the gate ignores the header and stores any batch; capture is unfiltered, so a build that doesn't list a later table stamped its rows 0 | **Done (FP2b-1):** owner rulings O1–O3 (2026-11-02). Unlisted post-cutover tables are level 1; no gated batch is sent before the relay proves it enforces the gate (404/405 on the raise holds the push); refused raises and a missing gate back off (§9.3, I29). Stored entry levels are used as-is: no released build captured a post-cutover table. A release tagged from main between #119 and #134 (FP2b-1) has the gate but not O1: it stamps unlisted post-cutover tables 0, so it must not ship once a post-cutover table exists. Not covered: a downgrade to a build that predates the outbox level column pushes queued entries without the header; no client-side check can reach such a build |
| D28 | ADR 0006 §1: `SyncIndex` statements are `CREATE [UNIQUE] INDEX …` and only "a non-PK `UNIQUE` index on a CRR table is refused"; `CreateSyncTable` is described without a UNIQUE rule | Every UNIQUE index is refused on every DB, PK included (FP2a), and `CreateSyncTable` refuses `UNIQUE` anywhere in its SQL, column and table constraints included | **Done (FP2a, FP2b-2):** owner ruling 2026-11-02, the code wins: the rebuild strips UNIQUE, so a never-synced DB would enforce what a synced one can't (§4.3). The ADR is unchanged (append-only) |
| D29 | ADR 0006 §1: "A failed `CreateSyncTable` is recorded and shown in sync lane status" | A failed run is reported in lane status (`syncTableSetupFailures`) but not recorded in `_sqlx_migrations`, unless what it creates is already present (#133), so the next launch retries it | **Done (FP2b-2):** recording a failed run would stop the retry and hide the failure; the drain heal backstops a table a run created but didn't convert (§4.3, I30) |

---

## 15. Edge cases — owner decisions (ratified 2026-09-10)

Every item below was walked through with the owner on 2026-09-10. The chosen option is
recorded; the rationale from the review is kept so the reasoning survives.

**A. Lost-only-device recovery — DONE (slice 1, CRYPTO_SPEC A7).** A recovery-code
sign-in now enrols the device and lets it admit itself to the roster once, under strict
conditions, via a server-side one-shot `recovery_grant_at`. Independently reviewed
before landing (findings folded in: tenant-scoped grant, 15-min TTL, no third-party
promotion, old-relay handling, anchor fingerprint check). Vault-key rotation on
recovery stays deferred with §4.4 (design: CRYPTO_SPEC §16). See §5.5 and §9.1.

**B. Server-side gating of pending devices — DONE (pass, 78e0bf3; I23).**
The relay rejects `POST /sync/push` and `POST /audio/presign` when the token's
`client_id` row is `pending`; `GET /sync/pull` and `GET /audio/part/{id}` stay open per
§7.5 step 3. The later slices put `POST /snapshot/presign` and `PUT /auth/password`
behind the same gate. A stolen password alone can no longer write to the relay.
*Changed by the owner on 2026-12-13, built:* a device can't download notes until it
is approved. The relay also refuses reads from devices that are not active, which
reverses the part of this decision that leaves pull open (CRYPTO_SPEC §15, PD2). Decided the
same day: a paired computer needs no password of its own when the existing one confirms with
a fingerprint, a face or the account password (PD1), and pairing for computers may ship
before key rotation and a replaceable recovery code, while phones wait for both (PD8).

**C. Password change — DONE (slice 2, CRYPTO_SPEC §4.3 + A9).** `PUT /auth/password`
with the new `auth_key` and password wrap; `salt_enc` retained (A9) so every device's C3
baseline survives; re-authentication with the current key, waived once within 15 minutes
of a recovery sign-in. Offered after recovery and from the Account row.

**D. Device removal — DONE (slice 4).** Approver re-authenticates and re-signs the
roster without the device; the relay marks it revoked, kills its refresh families and
refuses its writes; re-login or recovery re-enrols it pending with no grant. Independent
review folded in: re-auth, no grant for revoked rows, revoked self refused at enable,
snapshot write gated, honest copy about password holders and compromised relays. The
review also surfaced §15.K. See §5.7.

**E. Turning sync off — DONE (slice 3).** `sync_disable` stops the lanes and persists
`sync_enabled = false` while keeping the session; surfaced as "Turn off" on the Sync
page with a confirmation, and the status line offers "Turn on sync" afterwards. "Return to a
plain database" stays deferred.

**F. Relay history compaction — PROPOSED, awaiting the owner's ratification (not
started).** The design with a
recommendation per open question (sweep-first pruning below every active device's
acknowledged pull position, any caught-up device publishes size-triggered snapshots,
journaled bootstrap install that carries local-only tables) is
[`plans/RELAY_COMPACTION.md`](plans/RELAY_COMPACTION.md). It is held for the owner's
go because the bootstrap replaces a device's live database file.

**G. Hosted relay default — DECIDED: unchanged.** Flip `DEFAULT_SYNC_SERVER_URL` and
the wizard copy when a hosted relay launches.

**H. Settings sync — DONE (pass, 78e0bf3): deleted.** `lib/sync-policy.ts`, its test,
`stripAiSecrets` and `prepareAiConfigForSync` are gone. The per-field
classification is preserved as prose in §4.5; if settings sync is ever built it starts
from that list.

**I. Dead relay columns — DECIDED: leave them.** `devices.state`, `devices.last_seen`,
`shares`, `snapshots` stay; additive columns are harmless and a v1 relay with real data
does not earn a destructive migration.

**K. Proof of possession at login — DONE (slice 5b, 16653dd, CRYPTO_SPEC A10; I27).** `login/begin`
issues a single-use nonce; `login/finish` and `recover` carry a device-key signature over
it that the relay verifies against the stored key for a known `client_id`. A password
holder can no longer mint a token for another device's identity. Requests without a
valid proof bind no device and cannot write.

**L. Per-change `client_id` binding on push — OPEN, documented follow-on (surfaced by the
A10 review; not attempted in the merge passes).** The
write gate keys on the token's `client_id`, but each change in a push batch carries its
own `client_id`, which is the idempotency key and the stored author. An active device can
therefore push changes attributed to another in-tenant device and pre-occupy its
`(client_id, client_seq)` pairs (a spurious "counter regression" 409 on that device's
real pushes). Cross-tenant is impossible (RLS). Fix: reject any change whose `client_id`
differs from the caller's. Held for a follow-on because the relay's multi-device push
fixtures (`sync_flow.rs`) push several device streams through one token and need
re-authoring with per-device tokens first.

**J. Schema-version bumps — DECIDED: documented posture, auto-retry built when the
first bump is scheduled.** A `SYNC_SCHEMA_VERSION` bump quarantines updated devices'
changesets on not-yet-updated devices until they update; a once-per-update automatic
crypto-quarantine retry on the first drain after an app update will accompany the first
bump. The AAD binding is not relaxed.

## 16. Constants (single reference)

| Constant | Value | Where |
|---|---|---|
| Drain interval / write-kick debounce | 5 s / 400 ms | `yapstack-sync-client` `wake.rs` |
| SSE reconnect backoff | 1 s → 30 s | `yapstack-sync-client` `wake.rs` |
| Device-list recheck while removed | 60 s | `yapstack-sync-client` `removed.rs` |
| Audio uploader idle interval / backfill stagger | 8 s / 30 s | `sync.rs` |
| Failure surfacing threshold | 2 consecutive cycles | `yapstack-sync-client` `status.rs` |
| Status poll (glyph) / approval poll | 5 s (2 s active) / 3 s | `SyncStatusGlyph.tsx`, `SyncSetupWizard.tsx` |
| Outbox chunk | 5 000 rows or 512 KiB plaintext, row-atomic | `outbox.rs` |
| Changes one capture reads at a time | 16 MiB (no query covers more than about 200 000 rows) | `outbox.rs`, `change.rs` |
| Push wire budget (several entries) / relay max batch | 1.5 MB / 1 000 changes, 5 MiB raw | `outbox.rs`, `yapstack-common` |
| Pull page | 500 (relay default 500, max 2 000), and at most 8 MiB raw unless a single change is larger | `outbox.rs`, `pull.rs`, `yapstack-common` |
| Access / refresh token TTL | 15 min / 30 days | `jwt.rs` |
| Presigned URL TTL | 15 min | `config.rs` |
| GC interval / grace | 24 h / 7 days | `config.rs` |
| Rate limits per minute | push 120 per (tenant, IP); login 10; signup 5; pairing messages 60 per IP | `config.rs` |
| Pairing mailbox | 6 messages of 4 KiB; 5 min, or 1 min after the last message; 1 session per device, 4 per account, 4 per client address (an IPv6 /64 counts as one, and also 8 per /56 and 16 per /48; 16 per IPv4 /24), 4 096 per relay (about 96 MiB when full); 8 waiting reads per session, 25 s each | `mailbox.rs` |
| Enrolment permission | 10 min from opening, and 10 min from its enrolment for N's one sign-in; one open per device | `pair.rs`, migration 0018 |
| Fetch concurrency / disk headroom / on-device re-probe | 2 / 256 MiB / 30 s | `audio.rs`, `lib/sync.ts` |
| Remote-live heartbeat threshold | 3 min | `NoteDetailView.tsx` |
| Argon2id client / server | m=65536 t=3 p=4 / m=19456 t=2 p=1 | CRYPTO_SPEC §12 |

---

## 17. Ratified plan (2026-09-10) — executed

Every item below has landed except the two marked as held. The merge-readiness passes of
2026-09-29 (`refactor(sync): simplify pass before merge`, `chore(sync): cleanup pass
before merge`, `docs(sync): align docs with as-built sync before merge`) cut against
§12/§15 only and built nothing new.

**Simplification pass (client + relay), fixed scope — executed 2026-09-10 (78e0bf3).** Cut
against §12 so no load-bearing test disappeared; the general sweep's findings that were
out of scope are listed in the pass commit message.

| Item | Change |
|---|---|
| D7 | delete `lib/sync-policy.ts` + test, `stripAiSecrets`, `prepareAiConfigForSync` |
| D10 | delete `crates/yapstack-sync/src/reconcile.rs` + `tests/reconcile.rs`; keep the snapshot seam |
| D23 | drop the `preparing` phase from the TS union, `syncConfig.lastChangesetSeq`, and the always-null billing-URL plumbing on the client |
| D24 | drop `SyncError::CryptoSkip` |
| D19 | audio lane idle wait becomes the 250 ms interruptible slice loop |
| D21 | GC row-delete transaction decrements `tenant_usage.storage_bytes` |
| D11 | relay rejects push and audio presign from a pending device (tests extend `auth_flow`) |
| — | general dead-code and duplication removal in `sync.rs`, `outbox.rs`, the server crate, and the sync UI |

**Feature slices after the pass, in order, each its own spec amendment + commit:**

1. Recovery re-bootstrap (§15.A, CRYPTO_SPEC A7) — done 2026-09-10, `23202d2`.
2. Password change (§15.C, CRYPTO_SPEC §4.3 + A9) — done 2026-09-10, `7820584`.
3. Turn off sync (§15.E) — done 2026-09-10, `e8617ae`.
4. Remove a device (§15.D) — done 2026-09-10, `afa3bf7`.
5. Proof of possession at login (§15.K, CRYPTO_SPEC A10) — done 2026-09-16, `16653dd`
   (relay migration 0013, protocol version 2).
6. Relay compaction (§15.F) — design proposed in `plans/RELAY_COMPACTION.md`;
   **held for the owner's ratification**.

**Held as a documented follow-on:** §15.L per-change `client_id` binding on push (needs
the relay's multi-device push fixtures re-authored with per-device tokens first).

**Deferred, documented only:** D5 version floor and device staleness, D9 auto-retry
until the first schema bump, D13 rotation, D6 shares, D8
hosted default.
