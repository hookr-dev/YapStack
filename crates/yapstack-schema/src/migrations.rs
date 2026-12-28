/// A single schema migration. Repo-owned (replaces `tauri_plugin_sql::Migration`
/// after the Option A′ backend swap); applied by the desktop app's runner
/// (`db_service::run_migrations`), which records each one in the plugin's
/// `_sqlx_migrations` bookkeeping ([`crate::SQLX_MIGRATIONS_DDL`]).
/// All migrations are `Up`; `kind` says how the runner may apply them on a CRR DB
/// (ADR 0006 §1).
#[derive(Clone, Copy, Debug)]
pub struct Migration {
    pub version: i64,
    pub description: &'static str,
    pub sql: &'static str,
    pub kind: MigrationKind,
    /// Every schema object this migration creates, or empty: each table with each
    /// of its columns, each index, trigger and virtual table. A test checks the
    /// list equals what the migration really creates. When the migration can't be
    /// applied and all of them are already present by name (on a CRR DB, a synced
    /// table must also be a CRR with current triggers), the runner records it as applied
    /// instead of failing it on every boot. Declare them only for a migration whose
    /// schema can land out of band (a pre-v31 renderer patch, cutover) and whose data
    /// changes that path also makes; an empty list never records a failed migration.
    /// A [`MigrationKind::CreateSyncTable`] leaves it empty: the runner takes its table
    /// and indexes from its SQL.
    pub schema_effects: &'static [SchemaObject],
}

/// A schema object a [`Migration`] creates, probed by name in `sqlite_master` (or
/// `pragma_table_info` for a column) by `db_service::schema_effects_present`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SchemaObject {
    /// An ordinary table. Declare its columns too.
    Table(&'static str),
    /// A column: `(table, column)`.
    Column(&'static str, &'static str),
    Index(&'static str),
    Trigger(&'static str),
    VirtualTable(&'static str),
}

/// How the desktop runner (`db_service::run_migrations`) treats a migration on a cr-sqlite
/// (CRR-prepared) DB. On a non-CRR DB every kind is applied plainly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MigrationKind {
    /// Ordinary SQL. On a CRR DB a single `ALTER TABLE <sync_table>` is routed
    /// through `crsql_alter`; anything else that names a sync table is refused.
    Plain,
    /// Only `CREATE INDEX IF NOT EXISTS … ON <sync_table>(…)` statements, plus
    /// `DROP INDEX IF EXISTS <name>` when the same migration re-creates `<name>`. An
    /// index changes no rows, columns or clocks, so it is applied plainly even on a
    /// CRR sync table and leaves cr-sqlite's triggers alone. Every UNIQUE index is
    /// refused: cr-sqlite rejects any that doesn't come from the PRIMARY KEY, and
    /// uniqueness on a synced table is app-layer.
    SyncIndex,
    /// A synced table added after cutover (ADR 0006 §1): `CREATE TABLE IF NOT EXISTS
    /// <table>(…)` for a `SYNC_TABLES` entry past the cutover set, then only
    /// `CREATE INDEX IF NOT EXISTS … ON <table>(…)` statements. On a CRR DB the runner
    /// creates the table, converts it to a CRR (`schema::ensure_crr`), creates the
    /// indexes and only then records the migration, so a run cut short anywhere reruns
    /// from the top; the drain's boot heal converts a table that was recorded without
    /// being converted. On a non-CRR DB it is applied plainly and cutover converts the
    /// table. UNIQUE is refused anywhere in it: the CRR rebuild strips it, and
    /// uniqueness on a synced table is app-layer. A run that can't finish it shows in
    /// sync lane status. Leave `schema_effects` empty: the table and the indexes it
    /// declares are what decide whether a failed one already landed.
    CreateSyncTable { table: &'static str },
    /// The app's own triggers on synced tables, and the local-only tables they fill (ADR
    /// 0015). A trigger changes no rows, columns or clocks, so it is applied plainly even
    /// on a CRR DB. The runner refuses one that writes a row, changes anything about a
    /// synced table except its triggers, or touches one of cr-sqlite's. A trigger's body
    /// must write only local tables: one that writes a synced table would make every device
    /// publish its own copy of the change.
    SyncTrigger,
}

/// Every migration, in strictly increasing version order.
pub fn migrations() -> Vec<Migration> {
    vec![
        Migration {
            version: 1,
            description: "create sessions and segments tables",
            sql: r#"
            CREATE TABLE sessions (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL DEFAULT '',
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                updated_at TEXT NOT NULL DEFAULT (datetime('now')),
                source TEXT NOT NULL DEFAULT 'Mixed',
                status TEXT NOT NULL DEFAULT 'recording',
                duration_seconds REAL,
                total_segments INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE segments (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                source TEXT NOT NULL,
                text TEXT NOT NULL,
                audio_offset_seconds REAL NOT NULL,
                chunk_duration_seconds REAL NOT NULL,
                confidence REAL NOT NULL DEFAULT 1.0,
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                chunk_index INTEGER NOT NULL DEFAULT 0,
                FOREIGN KEY (session_id) REFERENCES sessions(id) ON DELETE CASCADE
            );

            CREATE INDEX idx_segments_session_id ON segments(session_id);
            CREATE INDEX idx_segments_offset ON segments(session_id, audio_offset_seconds);
            CREATE INDEX idx_sessions_created ON sessions(created_at DESC);
        "#,
            kind: MigrationKind::Plain,
            schema_effects: &[],
        },
        Migration {
            version: 2,
            description: "add folders, pins, and folder_id to sessions",
            sql: r#"
            CREATE TABLE folders (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                parent_id TEXT REFERENCES folders(id) ON DELETE SET NULL,
                sort_order INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                updated_at TEXT NOT NULL DEFAULT (datetime('now'))
            );
            CREATE INDEX idx_folders_parent ON folders(parent_id);

            ALTER TABLE sessions ADD COLUMN folder_id TEXT REFERENCES folders(id) ON DELETE SET NULL;
            ALTER TABLE sessions ADD COLUMN is_pinned INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE sessions ADD COLUMN pinned_at TEXT;
            CREATE INDEX idx_sessions_folder ON sessions(folder_id);
            CREATE INDEX idx_sessions_pinned ON sessions(is_pinned, pinned_at DESC);
        "#,
            kind: MigrationKind::Plain,
            schema_effects: &[],
        },
        Migration {
            version: 3,
            description: "add segment editing columns",
            sql: r#"
            ALTER TABLE segments ADD COLUMN original_text TEXT;
            ALTER TABLE segments ADD COLUMN edited_at TEXT;
            ALTER TABLE segments ADD COLUMN deleted_at TEXT;
            ALTER TABLE segments ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0;
        "#,
            kind: MigrationKind::Plain,
            schema_effects: &[],
        },
        Migration {
            version: 4,
            description: "add notes, note_versions, and session_type",
            sql: r#"
            CREATE TABLE notes (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL UNIQUE,
                content TEXT NOT NULL DEFAULT '',
                updated_at TEXT NOT NULL DEFAULT (datetime('now')),
                FOREIGN KEY (session_id) REFERENCES sessions(id) ON DELETE CASCADE
            );

            CREATE TABLE note_versions (
                id TEXT PRIMARY KEY,
                note_id TEXT NOT NULL,
                content TEXT NOT NULL,
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                FOREIGN KEY (note_id) REFERENCES notes(id) ON DELETE CASCADE
            );
            CREATE INDEX idx_note_versions_note ON note_versions(note_id, created_at DESC);

            ALTER TABLE sessions ADD COLUMN session_type TEXT NOT NULL DEFAULT 'transcription';
        "#,
            kind: MigrationKind::Plain,
            schema_effects: &[],
        },
        Migration {
            version: 5,
            description: "add wav file path and duration to sessions",
            sql: r#"
            ALTER TABLE sessions ADD COLUMN wav_file_path TEXT;
            ALTER TABLE sessions ADD COLUMN wav_duration_seconds REAL;
        "#,
            kind: MigrationKind::Plain,
            schema_effects: &[],
        },
        Migration {
            version: 6,
            description: "add sort_order to sessions and shares table",
            sql: r#"
            ALTER TABLE sessions ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0;

            CREATE TABLE shares (
                id TEXT PRIMARY KEY,
                folder_id TEXT NOT NULL,
                shared_with_email TEXT,
                permission TEXT NOT NULL DEFAULT 'viewer',
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                expires_at TEXT,
                FOREIGN KEY (folder_id) REFERENCES folders(id) ON DELETE CASCADE
            );
            CREATE INDEX idx_shares_folder ON shares(folder_id);
        "#,
            kind: MigrationKind::Plain,
            schema_effects: &[],
        },
        Migration {
            version: 7,
            description: "add chat_messages table for AI chat persistence",
            sql: r#"
            CREATE TABLE chat_messages (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                role TEXT NOT NULL,
                content TEXT NOT NULL,
                action TEXT,
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                FOREIGN KEY (session_id) REFERENCES sessions(id) ON DELETE CASCADE
            );
            CREATE INDEX idx_chat_messages_session ON chat_messages(session_id, created_at ASC);
        "#,
            kind: MigrationKind::Plain,
            schema_effects: &[],
        },
        Migration {
            version: 8,
            description: "add context_key to chat_messages, make session_id nullable",
            sql: r#"
            CREATE TABLE chat_messages_new (
                id TEXT PRIMARY KEY,
                context_key TEXT NOT NULL,
                session_id TEXT,
                role TEXT NOT NULL,
                content TEXT NOT NULL,
                action TEXT,
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                FOREIGN KEY (session_id) REFERENCES sessions(id) ON DELETE CASCADE
            );
            INSERT INTO chat_messages_new (id, context_key, session_id, role, content, action, created_at)
            SELECT id, session_id, session_id, role, content, action, created_at FROM chat_messages;
            DROP TABLE chat_messages;
            ALTER TABLE chat_messages_new RENAME TO chat_messages;
            CREATE INDEX idx_chat_messages_context ON chat_messages(context_key, created_at ASC);
            CREATE INDEX idx_chat_messages_session ON chat_messages(session_id);
        "#,
            kind: MigrationKind::Plain,
            schema_effects: &[],
        },
        Migration {
            version: 9,
            description: "add folder metadata and session_folders junction table",
            sql: r#"
            ALTER TABLE folders ADD COLUMN icon TEXT;
            ALTER TABLE folders ADD COLUMN color TEXT;
            ALTER TABLE folders ADD COLUMN description TEXT;

            CREATE TABLE session_folders (
                session_id TEXT NOT NULL,
                folder_id TEXT NOT NULL,
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                PRIMARY KEY (session_id, folder_id),
                FOREIGN KEY (session_id) REFERENCES sessions(id) ON DELETE CASCADE,
                FOREIGN KEY (folder_id) REFERENCES folders(id) ON DELETE CASCADE
            );
            CREATE INDEX idx_session_folders_folder ON session_folders(folder_id);
            CREATE INDEX idx_session_folders_session ON session_folders(session_id);

            INSERT INTO session_folders (session_id, folder_id)
            SELECT id, folder_id FROM sessions WHERE folder_id IS NOT NULL;
        "#,
            kind: MigrationKind::Plain,
            schema_effects: &[],
        },
        Migration {
            version: 10,
            description: "add dictation_history table",
            sql: r#"
            CREATE TABLE dictation_history (
                id TEXT PRIMARY KEY,
                slot_id TEXT NOT NULL,
                slot_name TEXT NOT NULL,
                input_text TEXT NOT NULL,
                output_text TEXT NOT NULL,
                ai_enabled INTEGER NOT NULL DEFAULT 0,
                ai_prompt TEXT,
                output_action TEXT NOT NULL,
                wav_file_path TEXT,
                wav_duration_seconds REAL,
                session_id TEXT,
                created_at TEXT NOT NULL DEFAULT (datetime('now'))
            );
            CREATE INDEX idx_dictation_history_created ON dictation_history(created_at DESC);
            CREATE INDEX idx_dictation_history_slot ON dictation_history(slot_id);
        "#,
            kind: MigrationKind::Plain,
            schema_effects: &[],
        },
        Migration {
            version: 11,
            description: "add tags and session_tags tables",
            sql: r#"
            CREATE TABLE tags (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL UNIQUE COLLATE NOCASE,
                color TEXT,
                created_at TEXT NOT NULL DEFAULT (datetime('now'))
            );
            CREATE INDEX idx_tags_name ON tags(name);

            CREATE TABLE session_tags (
                session_id TEXT NOT NULL,
                tag_id TEXT NOT NULL,
                source TEXT NOT NULL DEFAULT 'manual',
                confidence REAL,
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                PRIMARY KEY (session_id, tag_id),
                FOREIGN KEY (session_id) REFERENCES sessions(id) ON DELETE CASCADE,
                FOREIGN KEY (tag_id) REFERENCES tags(id) ON DELETE CASCADE
            );
            CREATE INDEX idx_session_tags_tag ON session_tags(tag_id);
            CREATE INDEX idx_session_tags_session ON session_tags(session_id);
        "#,
            kind: MigrationKind::Plain,
            // Dev DBs with misaligned `_sqlx_migrations` history carry these tables
            // while v11 is unrecorded; on a CRR DB the guard refuses v11 outright.
            schema_effects: &[
                SchemaObject::Table("tags"),
                SchemaObject::Column("tags", "id"),
                SchemaObject::Column("tags", "name"),
                SchemaObject::Column("tags", "color"),
                SchemaObject::Column("tags", "created_at"),
                SchemaObject::Index("idx_tags_name"),
                SchemaObject::Table("session_tags"),
                SchemaObject::Column("session_tags", "session_id"),
                SchemaObject::Column("session_tags", "tag_id"),
                SchemaObject::Column("session_tags", "source"),
                SchemaObject::Column("session_tags", "confidence"),
                SchemaObject::Column("session_tags", "created_at"),
                SchemaObject::Index("idx_session_tags_tag"),
                SchemaObject::Index("idx_session_tags_session"),
            ],
        },
        Migration {
            version: 12,
            description: "add FTS5 search tables for segments, notes, sessions, dictation_history",
            sql: r#"
            -- Contentless FTS5 tables that own their searchable text plus the
            -- source-row TEXT primary key as UNINDEXED columns. Search queries
            -- return the PK directly; no rowid mapping needed for our UUID PKs.

            CREATE VIRTUAL TABLE segments_fts USING fts5(
                segment_id UNINDEXED,
                session_id UNINDEXED,
                text,
                tokenize = 'porter unicode61 remove_diacritics 2'
            );

            CREATE VIRTUAL TABLE notes_fts USING fts5(
                note_id UNINDEXED,
                session_id UNINDEXED,
                content,
                tokenize = 'porter unicode61 remove_diacritics 2'
            );

            CREATE VIRTUAL TABLE sessions_fts USING fts5(
                session_id UNINDEXED,
                title,
                tokenize = 'porter unicode61 remove_diacritics 2'
            );

            CREATE VIRTUAL TABLE dictations_fts USING fts5(
                dictation_id UNINDEXED,
                output_text,
                input_text,
                tokenize = 'porter unicode61 remove_diacritics 2'
            );

            -- Backfill from existing rows. segments_fts skips soft-deleted rows.
            INSERT INTO segments_fts (segment_id, session_id, text)
                SELECT id, session_id, text FROM segments WHERE deleted_at IS NULL;

            INSERT INTO notes_fts (note_id, session_id, content)
                SELECT id, session_id, content FROM notes;

            INSERT INTO sessions_fts (session_id, title)
                SELECT id, title FROM sessions;

            INSERT INTO dictations_fts (dictation_id, output_text, input_text)
                SELECT id, output_text, input_text FROM dictation_history;

            -- Triggers: keep FTS in sync with source tables.

            CREATE TRIGGER segments_ai AFTER INSERT ON segments
            WHEN new.deleted_at IS NULL
            BEGIN
                INSERT INTO segments_fts (segment_id, session_id, text)
                    VALUES (new.id, new.session_id, new.text);
            END;

            CREATE TRIGGER segments_ad AFTER DELETE ON segments BEGIN
                DELETE FROM segments_fts WHERE segment_id = old.id;
            END;

            CREATE TRIGGER segments_au AFTER UPDATE ON segments BEGIN
                DELETE FROM segments_fts WHERE segment_id = old.id;
                INSERT INTO segments_fts (segment_id, session_id, text)
                    SELECT new.id, new.session_id, new.text WHERE new.deleted_at IS NULL;
            END;

            CREATE TRIGGER notes_ai AFTER INSERT ON notes BEGIN
                INSERT INTO notes_fts (note_id, session_id, content)
                    VALUES (new.id, new.session_id, new.content);
            END;

            CREATE TRIGGER notes_ad AFTER DELETE ON notes BEGIN
                DELETE FROM notes_fts WHERE note_id = old.id;
            END;

            CREATE TRIGGER notes_au AFTER UPDATE ON notes BEGIN
                DELETE FROM notes_fts WHERE note_id = old.id;
                INSERT INTO notes_fts (note_id, session_id, content)
                    VALUES (new.id, new.session_id, new.content);
            END;

            CREATE TRIGGER sessions_ai AFTER INSERT ON sessions BEGIN
                INSERT INTO sessions_fts (session_id, title)
                    VALUES (new.id, new.title);
            END;

            CREATE TRIGGER sessions_ad AFTER DELETE ON sessions BEGIN
                DELETE FROM sessions_fts WHERE session_id = old.id;
            END;

            CREATE TRIGGER sessions_au AFTER UPDATE OF title ON sessions BEGIN
                DELETE FROM sessions_fts WHERE session_id = old.id;
                INSERT INTO sessions_fts (session_id, title)
                    VALUES (new.id, new.title);
            END;

            CREATE TRIGGER dictations_ai AFTER INSERT ON dictation_history BEGIN
                INSERT INTO dictations_fts (dictation_id, output_text, input_text)
                    VALUES (new.id, new.output_text, new.input_text);
            END;

            CREATE TRIGGER dictations_ad AFTER DELETE ON dictation_history BEGIN
                DELETE FROM dictations_fts WHERE dictation_id = old.id;
            END;

            CREATE TRIGGER dictations_au AFTER UPDATE ON dictation_history BEGIN
                DELETE FROM dictations_fts WHERE dictation_id = old.id;
                INSERT INTO dictations_fts (dictation_id, output_text, input_text)
                    VALUES (new.id, new.output_text, new.input_text);
            END;
        "#,
            kind: MigrationKind::Plain,
            // Before v31 the renderer also created these tables, backfill and
            // triggers on every launch.
            schema_effects: &[
                SchemaObject::VirtualTable("segments_fts"),
                SchemaObject::VirtualTable("notes_fts"),
                SchemaObject::VirtualTable("sessions_fts"),
                SchemaObject::VirtualTable("dictations_fts"),
                SchemaObject::Trigger("segments_ai"),
                SchemaObject::Trigger("segments_ad"),
                SchemaObject::Trigger("segments_au"),
                SchemaObject::Trigger("notes_ai"),
                SchemaObject::Trigger("notes_ad"),
                SchemaObject::Trigger("notes_au"),
                SchemaObject::Trigger("sessions_ai"),
                SchemaObject::Trigger("sessions_ad"),
                SchemaObject::Trigger("sessions_au"),
                SchemaObject::Trigger("dictations_ai"),
                SchemaObject::Trigger("dictations_ad"),
                SchemaObject::Trigger("dictations_au"),
            ],
        },
        Migration {
            version: 13,
            description: "add tool_calls JSON column to chat_messages",
            sql: r#"
            ALTER TABLE chat_messages ADD COLUMN tool_calls TEXT;
        "#,
            kind: MigrationKind::Plain,
            // Before v31 the renderer added the column on every launch; on a CRR
            // DB the boot self-heal (`OUT_OF_BAND_ALTERS`) adds it.
            schema_effects: &[SchemaObject::Column("chat_messages", "tool_calls")],
        },
        Migration {
            version: 14,
            description: "per-LLM-response chat_messages rows for tool replay",
            // New columns:
            //   send_id      groups all rows derived from one user send
            //   sequence     ordering within send_id (0=user, 1+ = subsequent)
            //   tool_call_id required on role='tool', references the parent
            //                assistant row's tool_calls[].id
            //   observation  structured ToolObservation JSON, role='tool' only
            //   status       'done' | 'error', role='tool' only
            //
            // SQLite can't relax the implicit role check in-place, but the
            // CHECK was never declared explicitly — `role` is just TEXT, so
            // 'tool' is already accepted by the column type. No CHECK changes
            // needed.
            //
            // `content` was NOT NULL in the original CREATE TABLE. SQLite
            // can't drop NOT NULL via ALTER, so we keep writes valid by
            // storing an empty string for assistant rows that only emit
            // tool_calls. The TS layer treats `content === ""` as "no prose".
            //
            // Backfill: every existing row is its own send (one-row sends),
            // so set send_id = id, sequence = 0. Pre-v14 tool memory is left
            // dormant in the legacy `tool_calls` JSON column for read-side
            // soft fallback.
            sql: r#"
            ALTER TABLE chat_messages ADD COLUMN send_id TEXT;
            ALTER TABLE chat_messages ADD COLUMN sequence INTEGER;
            ALTER TABLE chat_messages ADD COLUMN tool_call_id TEXT;
            ALTER TABLE chat_messages ADD COLUMN observation TEXT;
            ALTER TABLE chat_messages ADD COLUMN status TEXT;
            UPDATE chat_messages SET send_id = id WHERE send_id IS NULL;
            UPDATE chat_messages SET sequence = 0 WHERE sequence IS NULL;
            CREATE INDEX IF NOT EXISTS idx_chat_messages_send
                ON chat_messages(context_key, send_id, sequence);
        "#,
            kind: MigrationKind::Plain,
            // Before v31 the renderer added the columns, backfill and index on
            // every launch; on a CRR DB the boot self-heal adds the columns.
            schema_effects: &[
                SchemaObject::Column("chat_messages", "send_id"),
                SchemaObject::Column("chat_messages", "sequence"),
                SchemaObject::Column("chat_messages", "tool_call_id"),
                SchemaObject::Column("chat_messages", "observation"),
                SchemaObject::Column("chat_messages", "status"),
                SchemaObject::Index("idx_chat_messages_send"),
            ],
        },
        Migration {
            version: 15,
            description: "session_audio_parts table + backfill from sessions.wav_file_path",
            // Each recording run produces one part. A session's audio is the
            // ordered concatenation of its parts. Resume = append a new part,
            // never mutate prior parts.
            //
            // Backfill: every existing session with a wav_file_path becomes
            // part_index=0 in the new table. Sample rate isn't stored on the
            // legacy row; default to 48000 (only used for diagnostics).
            //
            // We deliberately do NOT drop the legacy `wav_file_path` /
            // `wav_duration_seconds` columns from `sessions` here — combining
            // ALTER TABLE DROP COLUMN with the backfill INSERT in the same
            // tauri-plugin-sql migration transaction has been seen to fail
            // on some SQLite builds, leaving the DB in a dead state. The
            // columns are unused at the TypeScript boundary; they stay
            // dormant until a future cleanup migration drops them.
            //
            // The migration is idempotent so it can re-run cleanly:
            //   - CREATE TABLE IF NOT EXISTS
            //   - INSERT OR IGNORE (the (session_id, part_index) UNIQUE
            //     constraint short-circuits duplicates).
            sql: r#"
            CREATE TABLE IF NOT EXISTS session_audio_parts (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                part_index INTEGER NOT NULL,
                file_path TEXT NOT NULL,
                format TEXT NOT NULL CHECK (format IN ('wav','mp3')),
                duration_seconds REAL NOT NULL,
                sample_rate INTEGER NOT NULL,
                created_at TEXT NOT NULL,
                UNIQUE (session_id, part_index)
            );
            CREATE INDEX IF NOT EXISTS idx_audio_parts_session
                ON session_audio_parts(session_id, part_index);

            INSERT OR IGNORE INTO session_audio_parts (
                id, session_id, part_index, file_path, format,
                duration_seconds, sample_rate, created_at
            )
            SELECT
                lower(hex(randomblob(16))),
                id,
                0,
                wav_file_path,
                CASE WHEN wav_file_path LIKE '%.mp3' THEN 'mp3' ELSE 'wav' END,
                COALESCE(wav_duration_seconds, 0),
                48000,
                COALESCE(updated_at, created_at)
            FROM sessions
            WHERE wav_file_path IS NOT NULL;
        "#,
            kind: MigrationKind::Plain,
            schema_effects: &[],
        },
        Migration {
            version: 16,
            description: "sessions.recording_device_id attribution column (LIVE_SESSION_STATE D2)",
            // The recorder's `device_fingerprint`; NULL = legacy/pre-attribution OR
            // sync-not-configured. ONE `ALTER TABLE sessions …` statement so
            // `db_service::run_migrations` auto-wraps it through `crsql_alter`
            // (crsql_begin_alter/commit_alter, backfilling col_version=1) on a
            // CRR-prepared DB, and applies it plainly on a fresh / no-sync DB. A
            // device that CRRified at the base schema version picks the column up via
            // OUT_OF_BAND_ALTERS (yapstack-sync schema.rs) at cutover / boot self-heal.
            sql: r#"
            ALTER TABLE sessions ADD COLUMN recording_device_id TEXT;
        "#,
            kind: MigrationKind::Plain,
            schema_effects: &[],
        },
        Migration {
            version: 17,
            description: "chat_context_settings table (per-chat-context Profile override)",
            // `profile_id` NULL means "use the live default Chat Assignment"; a
            // non-null row is an explicit per-context override. IF NOT EXISTS because
            // builds before v31 also created the table from the renderer.
            sql: r#"
            CREATE TABLE IF NOT EXISTS chat_context_settings (
                context_key TEXT PRIMARY KEY,
                profile_id  TEXT NULL,
                updated_at  TEXT NOT NULL
            );
        "#,
            kind: MigrationKind::Plain,
            schema_effects: &[],
        },
        Migration {
            version: 18,
            description: "restore synced-table secondary indexes lost at sync cutover",
            // Before ADR 0006 the CRR cutover rebuilt each synced table without its
            // indexes, so a DB that turned sync on kept only the two that db.ts
            // re-creates. This re-declares every secondary index on a synced table
            // exactly as v1–v15 leave it on a fresh DB (`idx_chat_messages_session` in
            // its v8 shape). `IF NOT EXISTS` makes it a no-op on a DB that still has
            // them (every non-synced DB, and any DB cut over after this release).
            // `IF NOT EXISTS` matches on the name only, so the two indexes whose shape
            // has history are dropped and re-created instead:
            //   * `idx_chat_messages_session` was `(session_id, created_at)` in v7;
            //   * `idx_tags_name` gets an explicit `COLLATE NOCASE`. Cutover drops the
            //     column's NOCASE, and `getTagByName` (lib/db.ts) asks `= ? COLLATE
            //     NOCASE`, so only an explicitly NOCASE index serves it on a synced DB.
            //     Cutover replays this SQL verbatim, so the collation survives it.
            // Invariant I-NT2: a fresh non-CRR DB and a cut-over DB end with the
            // same index set. Keep this list in step with any new synced-table index.
            sql: r#"
            CREATE INDEX IF NOT EXISTS idx_segments_session_id ON segments(session_id);
            CREATE INDEX IF NOT EXISTS idx_segments_offset ON segments(session_id, audio_offset_seconds);
            CREATE INDEX IF NOT EXISTS idx_sessions_created ON sessions(created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_folders_parent ON folders(parent_id);
            CREATE INDEX IF NOT EXISTS idx_sessions_folder ON sessions(folder_id);
            CREATE INDEX IF NOT EXISTS idx_sessions_pinned ON sessions(is_pinned, pinned_at DESC);
            CREATE INDEX IF NOT EXISTS idx_note_versions_note ON note_versions(note_id, created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_shares_folder ON shares(folder_id);
            CREATE INDEX IF NOT EXISTS idx_chat_messages_context ON chat_messages(context_key, created_at ASC);
            DROP INDEX IF EXISTS idx_chat_messages_session;
            CREATE INDEX IF NOT EXISTS idx_chat_messages_session ON chat_messages(session_id);
            CREATE INDEX IF NOT EXISTS idx_session_folders_folder ON session_folders(folder_id);
            CREATE INDEX IF NOT EXISTS idx_session_folders_session ON session_folders(session_id);
            CREATE INDEX IF NOT EXISTS idx_dictation_history_created ON dictation_history(created_at DESC);
            CREATE INDEX IF NOT EXISTS idx_dictation_history_slot ON dictation_history(slot_id);
            DROP INDEX IF EXISTS idx_tags_name;
            CREATE INDEX IF NOT EXISTS idx_tags_name ON tags(name COLLATE NOCASE);
            CREATE INDEX IF NOT EXISTS idx_session_tags_tag ON session_tags(tag_id);
            CREATE INDEX IF NOT EXISTS idx_session_tags_session ON session_tags(session_id);
            CREATE INDEX IF NOT EXISTS idx_chat_messages_send ON chat_messages(context_key, send_id, sequence);
            CREATE INDEX IF NOT EXISTS idx_audio_parts_session ON session_audio_parts(session_id, part_index);
        "#,
            kind: MigrationKind::SyncIndex,
            schema_effects: &[],
        },
        // v19–v30 are reserved by the Q4 plan.
        Migration {
            version: 31,
            description: "add segments.speaker_id diarization column",
            // One `ALTER TABLE segments …` so a CRR DB takes it through `crsql_alter`,
            // like v16. Before this the renderer added the column on every launch, and
            // on a CRR DB the sync engine's OUT_OF_BAND_ALTERS did. Most existing DBs
            // therefore have it already: the ALTER fails on the duplicate column and
            // the runner records v31 from `schema_effects`.
            sql: r#"
            ALTER TABLE segments ADD COLUMN speaker_id INTEGER;
        "#,
            kind: MigrationKind::Plain,
            schema_effects: &[SchemaObject::Column("segments", "speaker_id")],
        },
        Migration {
            version: 32,
            description: "add chat_context_settings.model_ref (portable model reference)",
            // ADR 0012: the per-chat override becomes a JSON model reference
            // `{kind,label,model}`; NULL means the chat follows the defaults. The
            // renderer backfills it once from `profile_id` after the settings
            // migration, then nulls `profile_id`. Not a synced table.
            sql: r#"
            ALTER TABLE chat_context_settings ADD COLUMN model_ref TEXT NULL;
        "#,
            kind: MigrationKind::Plain,
            schema_effects: &[],
        },
        Migration {
            version: 33,
            description: "number segments_fts rows by session and index only visible segments",
            // ADR 0015. `segments_fts` rowids become `block * 2^24 + slot`, one block per
            // session (`search_index::BLOCK_SIZE`), so a search can group matches by
            // session from the posting lists alone, and a delete scans one session's rows
            // instead of the whole index. Hidden segments leave the index. Rows from
            // before this stay in block 0, where search checks each against its segment,
            // until `search_index::renumber_step` moves them in the background.
            //
            // The bodies name no table but the local ones: cutover drops and renames the
            // synced tables, which SQLite refuses while a trigger's body refers to one.
            // `INSERT OR IGNORE` is avoided because the outer statement's conflict clause
            // overrides a trigger's.
            sql: r#"
            CREATE TABLE segments_fts_blocks (
                block INTEGER PRIMARY KEY,
                session_id TEXT NOT NULL UNIQUE,
                next_slot INTEGER NOT NULL DEFAULT 0
            );

            DROP TRIGGER IF EXISTS segments_ai;
            DROP TRIGGER IF EXISTS segments_ad;
            DROP TRIGGER IF EXISTS segments_au;

            CREATE TRIGGER segments_ai AFTER INSERT ON segments
            WHEN new.deleted_at IS NULL AND new.hidden = 0
            BEGIN
                INSERT INTO segments_fts_blocks (session_id)
                    SELECT new.session_id WHERE NOT EXISTS
                        (SELECT 1 FROM segments_fts_blocks WHERE session_id = new.session_id);
                INSERT INTO segments_fts (rowid, segment_id, session_id, text)
                    SELECT block * 16777216 + next_slot, new.id, new.session_id, new.text
                    FROM segments_fts_blocks WHERE session_id = new.session_id;
                UPDATE segments_fts_blocks SET next_slot = next_slot + 1
                    WHERE session_id = new.session_id;
            END;

            CREATE TRIGGER segments_ad AFTER DELETE ON segments
            BEGIN
                DELETE FROM segments_fts WHERE rowid < 16777216 AND segment_id = old.id;
                DELETE FROM segments_fts WHERE segment_id = old.id AND rowid BETWEEN
                    (SELECT block * 16777216 FROM segments_fts_blocks WHERE session_id = old.session_id)
                    AND (SELECT block * 16777216 + 16777215 FROM segments_fts_blocks WHERE session_id = old.session_id);
                DELETE FROM segments_fts_blocks WHERE session_id = old.session_id AND NOT EXISTS
                    (SELECT 1 FROM segments_fts WHERE rowid BETWEEN block * 16777216 AND block * 16777216 + 16777215);
            END;

            CREATE TRIGGER segments_au AFTER UPDATE OF session_id, text, deleted_at, hidden ON segments
            WHEN (old.session_id, old.text, old.deleted_at, old.hidden)
                IS NOT (new.session_id, new.text, new.deleted_at, new.hidden)
            BEGIN
                DELETE FROM segments_fts WHERE rowid < 16777216 AND segment_id = old.id;
                DELETE FROM segments_fts WHERE segment_id = old.id AND rowid BETWEEN
                    (SELECT block * 16777216 FROM segments_fts_blocks WHERE session_id = old.session_id)
                    AND (SELECT block * 16777216 + 16777215 FROM segments_fts_blocks WHERE session_id = old.session_id);
                DELETE FROM segments_fts_blocks WHERE session_id = old.session_id AND NOT EXISTS
                    (SELECT 1 FROM segments_fts WHERE rowid BETWEEN block * 16777216 AND block * 16777216 + 16777215);
                INSERT INTO segments_fts_blocks (session_id)
                    SELECT new.session_id WHERE new.deleted_at IS NULL AND new.hidden = 0 AND NOT EXISTS
                        (SELECT 1 FROM segments_fts_blocks WHERE session_id = new.session_id);
                INSERT INTO segments_fts (rowid, segment_id, session_id, text)
                    SELECT block * 16777216 + next_slot, new.id, new.session_id, new.text
                    FROM segments_fts_blocks
                    WHERE session_id = new.session_id AND new.deleted_at IS NULL AND new.hidden = 0;
                UPDATE segments_fts_blocks SET next_slot = next_slot + 1
                    WHERE session_id = new.session_id AND new.deleted_at IS NULL AND new.hidden = 0;
            END;
        "#,
            kind: MigrationKind::SyncTrigger,
            schema_effects: &[],
        },
        Migration {
            version: 34,
            description: "look notes, titles and dictations up by id in search, and reindex only changed text",
            // Sync merges a row one column at a time, and each was a change that took the row
            // out of the index and put it back. Taking it out read the whole index, because
            // FTS5 can't look a row up by an UNINDEXED column. Now only a change to searchable
            // text does it, and an ordinary index on the ids in the `_content` table, where
            // FTS5 keeps the rows, finds the row. SQLite keeps that index itself, so it can't
            // fall out of step, and without it the same SQL is only slower. v33 did the same
            // for `segments_fts` by numbering its rows.
            sql: r#"
            CREATE INDEX notes_fts_by_id ON notes_fts_content(c0);
            CREATE INDEX sessions_fts_by_id ON sessions_fts_content(c0);
            CREATE INDEX dictations_fts_by_id ON dictations_fts_content(c0);

            DROP TRIGGER IF EXISTS notes_ad;
            DROP TRIGGER IF EXISTS notes_au;
            DROP TRIGGER IF EXISTS sessions_ad;
            DROP TRIGGER IF EXISTS sessions_au;
            DROP TRIGGER IF EXISTS dictations_ad;
            DROP TRIGGER IF EXISTS dictations_au;

            CREATE TRIGGER notes_ad AFTER DELETE ON notes BEGIN
                DELETE FROM notes_fts WHERE rowid IN
                    (SELECT id FROM notes_fts_content WHERE c0 = old.id);
            END;

            CREATE TRIGGER notes_au AFTER UPDATE OF session_id, content ON notes
            WHEN (old.session_id, old.content) IS NOT (new.session_id, new.content)
            BEGIN
                DELETE FROM notes_fts WHERE rowid IN
                    (SELECT id FROM notes_fts_content WHERE c0 = old.id);
                INSERT INTO notes_fts (note_id, session_id, content)
                    VALUES (new.id, new.session_id, new.content);
            END;

            CREATE TRIGGER sessions_ad AFTER DELETE ON sessions BEGIN
                DELETE FROM sessions_fts WHERE rowid IN
                    (SELECT id FROM sessions_fts_content WHERE c0 = old.id);
            END;

            CREATE TRIGGER sessions_au AFTER UPDATE OF title ON sessions
            WHEN old.title IS NOT new.title
            BEGIN
                DELETE FROM sessions_fts WHERE rowid IN
                    (SELECT id FROM sessions_fts_content WHERE c0 = old.id);
                INSERT INTO sessions_fts (session_id, title)
                    VALUES (new.id, new.title);
            END;

            CREATE TRIGGER dictations_ad AFTER DELETE ON dictation_history BEGIN
                DELETE FROM dictations_fts WHERE rowid IN
                    (SELECT id FROM dictations_fts_content WHERE c0 = old.id);
            END;

            CREATE TRIGGER dictations_au AFTER UPDATE OF output_text, input_text ON dictation_history
            WHEN (old.output_text, old.input_text) IS NOT (new.output_text, new.input_text)
            BEGIN
                DELETE FROM dictations_fts WHERE rowid IN
                    (SELECT id FROM dictations_fts_content WHERE c0 = old.id);
                INSERT INTO dictations_fts (dictation_id, output_text, input_text)
                    VALUES (new.id, new.output_text, new.input_text);
            END;
        "#,
            kind: MigrationKind::SyncTrigger,
            schema_effects: &[],
        },
        Migration {
            version: 35,
            description: "add segments.auto_hidden_by (why the app hid a line, and in which run)",
            // ADR 0016. `<reason>:<run id>`, NULL when the app hasn't hidden the line.
            // `hidden` stays the user's own. One ALTER per migration, so a CRR DB takes it
            // through `crsql_alter`, like v16.
            sql: r#"
            ALTER TABLE segments ADD COLUMN auto_hidden_by TEXT;
        "#,
            kind: MigrationKind::Plain,
            schema_effects: &[SchemaObject::Column("segments", "auto_hidden_by")],
        },
        Migration {
            version: 36,
            description:
                "add segments.keep_visible (the user showed the line, so the app never hides it)",
            sql: r#"
            ALTER TABLE segments ADD COLUMN keep_visible INTEGER;
        "#,
            kind: MigrationKind::Plain,
            schema_effects: &[SchemaObject::Column("segments", "keep_visible")],
        },
        Migration {
            version: 37,
            description: "leave lines the app hid out of the transcript index",
            // v33's triggers, with "visible" as [`crate::VISIBLE_SEGMENT`] now has it.
            sql: r#"
            DROP TRIGGER IF EXISTS segments_ai;
            DROP TRIGGER IF EXISTS segments_ad;
            DROP TRIGGER IF EXISTS segments_au;

            CREATE TRIGGER segments_ai AFTER INSERT ON segments
            WHEN new.deleted_at IS NULL AND new.hidden = 0 AND (new.auto_hidden_by IS NULL OR new.keep_visible IS 1)
            BEGIN
                INSERT INTO segments_fts_blocks (session_id)
                    SELECT new.session_id WHERE NOT EXISTS
                        (SELECT 1 FROM segments_fts_blocks WHERE session_id = new.session_id);
                INSERT INTO segments_fts (rowid, segment_id, session_id, text)
                    SELECT block * 16777216 + next_slot, new.id, new.session_id, new.text
                    FROM segments_fts_blocks WHERE session_id = new.session_id;
                UPDATE segments_fts_blocks SET next_slot = next_slot + 1
                    WHERE session_id = new.session_id;
            END;

            CREATE TRIGGER segments_ad AFTER DELETE ON segments
            BEGIN
                DELETE FROM segments_fts WHERE rowid < 16777216 AND segment_id = old.id;
                DELETE FROM segments_fts WHERE segment_id = old.id AND rowid BETWEEN
                    (SELECT block * 16777216 FROM segments_fts_blocks WHERE session_id = old.session_id)
                    AND (SELECT block * 16777216 + 16777215 FROM segments_fts_blocks WHERE session_id = old.session_id);
                DELETE FROM segments_fts_blocks WHERE session_id = old.session_id AND NOT EXISTS
                    (SELECT 1 FROM segments_fts WHERE rowid BETWEEN block * 16777216 AND block * 16777216 + 16777215);
            END;

            CREATE TRIGGER segments_au AFTER UPDATE OF session_id, text, deleted_at, hidden, auto_hidden_by, keep_visible ON segments
            WHEN (old.session_id, old.text, old.deleted_at, old.hidden, old.auto_hidden_by, old.keep_visible)
                IS NOT (new.session_id, new.text, new.deleted_at, new.hidden, new.auto_hidden_by, new.keep_visible)
            BEGIN
                DELETE FROM segments_fts WHERE rowid < 16777216 AND segment_id = old.id;
                DELETE FROM segments_fts WHERE segment_id = old.id AND rowid BETWEEN
                    (SELECT block * 16777216 FROM segments_fts_blocks WHERE session_id = old.session_id)
                    AND (SELECT block * 16777216 + 16777215 FROM segments_fts_blocks WHERE session_id = old.session_id);
                DELETE FROM segments_fts_blocks WHERE session_id = old.session_id AND NOT EXISTS
                    (SELECT 1 FROM segments_fts WHERE rowid BETWEEN block * 16777216 AND block * 16777216 + 16777215);
                INSERT INTO segments_fts_blocks (session_id)
                    SELECT new.session_id WHERE new.deleted_at IS NULL AND new.hidden = 0 AND (new.auto_hidden_by IS NULL OR new.keep_visible IS 1) AND NOT EXISTS
                        (SELECT 1 FROM segments_fts_blocks WHERE session_id = new.session_id);
                INSERT INTO segments_fts (rowid, segment_id, session_id, text)
                    SELECT block * 16777216 + next_slot, new.id, new.session_id, new.text
                    FROM segments_fts_blocks
                    WHERE session_id = new.session_id AND new.deleted_at IS NULL AND new.hidden = 0 AND (new.auto_hidden_by IS NULL OR new.keep_visible IS 1);
                UPDATE segments_fts_blocks SET next_slot = next_slot + 1
                    WHERE session_id = new.session_id AND new.deleted_at IS NULL AND new.hidden = 0 AND (new.auto_hidden_by IS NULL OR new.keep_visible IS 1);
            END;
        "#,
            kind: MigrationKind::SyncTrigger,
            schema_effects: &[],
        },
        Migration {
            version: 38,
            description: "add dictation_history.recording_device_type (the kind of device it was made on)",
            // ADR 0017. A [`crate::DeviceType`]; NULL is unknown, as on every row from before.
            // One ALTER per migration, like v35.
            sql: r#"
            ALTER TABLE dictation_history ADD COLUMN recording_device_type TEXT;
        "#,
            kind: MigrationKind::Plain,
            schema_effects: &[SchemaObject::Column(
                "dictation_history",
                "recording_device_type",
            )],
        },
        Migration {
            version: 39,
            description: "add sessions.recording_device_type (the kind of device it was started on)",
            sql: r#"
            ALTER TABLE sessions ADD COLUMN recording_device_type TEXT;
        "#,
            kind: MigrationKind::Plain,
            schema_effects: &[SchemaObject::Column("sessions", "recording_device_type")],
        },
    ]
}
