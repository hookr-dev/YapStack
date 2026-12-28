// SPDX-License-Identifier: AGPL-3.0-only
//! Shared test fixtures: a faithful pre-CRR copy of the real local schema (FKs,
//! non-PK UNIQUEs, NOT-NULL-no-default columns — the exact `is_table_compatible`
//! hazards), a populator, and a deterministic content fingerprint.
#![allow(dead_code)]

use std::path::Path;

use rusqlite::Connection;
use uuid::Uuid;
use yapstack_sync::crypto::ChangesetCipher;
use yapstack_sync::transport::MockRelay;
use yapstack_sync::{outbox, schema, CrsqlDb, CRSQLITE_ENGINE_VERSION, SYNC_SCHEMA_VERSION};

/// Applies the app's own migrations in `versions`. A synced table takes a new column
/// through `crsql_alter`, as the desktop's migration runner does it.
pub fn migrate(conn: &Connection, versions: std::ops::RangeInclusive<i64>) {
    for m in yapstack_schema::migrations() {
        if !versions.contains(&m.version) {
            continue;
        }
        let sql = m.sql.trim().trim_end_matches(';');
        let altered = sql
            .strip_prefix("ALTER TABLE ")
            .and_then(|s| s.split_whitespace().next())
            .filter(|t| schema::is_crr(conn, t).unwrap());
        match altered {
            Some(table) => schema::crsql_alter(conn, table, sql).unwrap(),
            None => conn
                .execute_batch(m.sql)
                .unwrap_or_else(|e| panic!("v{}: {e}", m.version)),
        }
    }
}

pub fn open_library(path: &Path) -> CrsqlDb {
    let db = CrsqlDb::open(path).unwrap();
    yapstack_schema::apply_pragmas(db.conn()).unwrap();
    db
}

pub fn turn_sync_on(conn: &Connection) {
    schema::apply_out_of_band_alters(conn).unwrap();
    schema::crr_migrate(conn).unwrap();
}

/// A synced library as the build with migrations up to `newest` keeps it.
pub fn synced_library(path: &Path, newest: i64) -> CrsqlDb {
    let db = open_library(path);
    migrate(db.conn(), 1..=newest);
    turn_sync_on(db.conn());
    db
}

/// One push and pull of device `id`.
pub async fn sync(conn: &Connection, relay: &MockRelay, id: u128) {
    let cipher = ChangesetCipher::new(
        [7u8; 32],
        1,
        Uuid::nil(),
        SYNC_SCHEMA_VERSION,
        CRSQLITE_ENGINE_VERSION,
    );
    let r = outbox::drain_once(conn, &cipher, relay, Uuid::from_u128(id), 1, 1)
        .await
        .unwrap();
    assert!(r.first_transport_error().is_none(), "{r:?}");
}

/// Create the 12 sync tables in their ORIGINAL (pre-CRR) shape — column order
/// identical to `schema::rebuild_body` but carrying the real constraints the
/// migration must strip. This is what a `.backup` copy of the live DB looks like.
pub fn create_original_schema(conn: &Connection) {
    conn.execute_batch(
        r#"
        CREATE TABLE sessions (
            id TEXT PRIMARY KEY,
            title TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            updated_at TEXT NOT NULL DEFAULT (datetime('now')),
            source TEXT NOT NULL DEFAULT 'Mixed',
            status TEXT NOT NULL DEFAULT 'recording',
            duration_seconds REAL,
            total_segments INTEGER NOT NULL DEFAULT 0,
            folder_id TEXT REFERENCES folders(id) ON DELETE SET NULL,
            is_pinned INTEGER NOT NULL DEFAULT 0,
            pinned_at TEXT,
            session_type TEXT NOT NULL DEFAULT 'transcription',
            wav_file_path TEXT,
            wav_duration_seconds REAL,
            sort_order INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE segments (
            id TEXT PRIMARY KEY,
            session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
            source TEXT NOT NULL,
            text TEXT NOT NULL,
            audio_offset_seconds REAL NOT NULL,
            chunk_duration_seconds REAL NOT NULL,
            confidence REAL NOT NULL DEFAULT 1.0,
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            chunk_index INTEGER NOT NULL DEFAULT 0,
            original_text TEXT,
            edited_at TEXT,
            deleted_at TEXT,
            hidden INTEGER NOT NULL DEFAULT 0,
            speaker_id INTEGER
        );
        CREATE TABLE notes (
            id TEXT PRIMARY KEY,
            session_id TEXT NOT NULL UNIQUE REFERENCES sessions(id) ON DELETE CASCADE,
            content TEXT NOT NULL,
            updated_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE note_versions (
            id TEXT PRIMARY KEY,
            note_id TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
            content TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE folders (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            parent_id TEXT REFERENCES folders(id) ON DELETE SET NULL,
            sort_order INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            updated_at TEXT NOT NULL DEFAULT (datetime('now')),
            icon TEXT,
            color TEXT,
            description TEXT
        );
        CREATE TABLE session_folders (
            session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
            folder_id TEXT NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            PRIMARY KEY (session_id, folder_id)
        );
        CREATE TABLE chat_messages (
            id TEXT PRIMARY KEY,
            context_key TEXT NOT NULL,
            session_id TEXT REFERENCES sessions(id) ON DELETE CASCADE,
            role TEXT NOT NULL,
            content TEXT NOT NULL,
            action TEXT,
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            tool_calls TEXT,
            send_id TEXT,
            sequence INTEGER,
            tool_call_id TEXT,
            observation TEXT,
            status TEXT
        );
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
        CREATE TABLE tags (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL UNIQUE COLLATE NOCASE,
            color TEXT,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE session_tags (
            session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
            tag_id TEXT NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
            source TEXT NOT NULL DEFAULT 'manual',
            confidence REAL,
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            PRIMARY KEY (session_id, tag_id)
        );
        CREATE TABLE session_audio_parts (
            id TEXT PRIMARY KEY,
            session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
            part_index INTEGER NOT NULL,
            file_path TEXT NOT NULL,
            format TEXT NOT NULL CHECK (format IN ('wav','mp3')),
            duration_seconds REAL NOT NULL,
            sample_rate INTEGER NOT NULL,
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            UNIQUE (session_id, part_index)
        );
        CREATE TABLE shares (
            id TEXT PRIMARY KEY,
            folder_id TEXT NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
            shared_with_email TEXT,
            permission TEXT NOT NULL DEFAULT 'viewer',
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            expires_at TEXT
        );
        "#,
    )
    .unwrap();
}

/// Populate the original schema with a few hundred inter-referential rows,
/// exercising nullable FKs, unicode, the CHECK-constrained format column, and the
/// original UNIQUE constraints (one note per session, unique tag names).
pub fn populate(conn: &Connection) {
    conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    conn.execute(
        "INSERT INTO folders(id,name) VALUES ('f1','Work'),('f2','Personal')",
        [],
    )
    .unwrap();
    conn.execute("UPDATE folders SET parent_id='f1' WHERE id='f2'", [])
        .unwrap();
    conn.execute(
        "INSERT INTO tags(id,name) VALUES ('t1','urgent'),('t2','idea'),('t3','café ☕')",
        [],
    )
    .unwrap();
    for s in 0..8 {
        let sid = format!("s{s}");
        conn.execute(
            "INSERT INTO sessions(id,title,folder_id) VALUES (?1,?2,?3)",
            rusqlite::params![
                sid,
                format!("Session {s} — naïve"),
                if s % 2 == 0 { Some("f1") } else { None }
            ],
        )
        .unwrap();
        for g in 0..25 {
            conn.execute(
                "INSERT INTO segments(id,session_id,source,text,audio_offset_seconds,chunk_duration_seconds) \
                 VALUES (?1,?2,'mic',?3,?4,1.0)",
                rusqlite::params![format!("seg-{s}-{g}"), sid, format!("hello {g} 世界"), g as f64],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO notes(id,session_id,content) VALUES (?1,?2,?3)",
            rusqlite::params![format!("n{s}"), sid, format!("note body {s}")],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO note_versions(id,note_id,content) VALUES (?1,?2,'v1')",
            rusqlite::params![format!("nv{s}"), format!("n{s}")],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_audio_parts(id,session_id,part_index,file_path,format,duration_seconds,sample_rate) \
             VALUES (?1,?2,0,?3,'wav',1.0,16000)",
            rusqlite::params![format!("ap{s}"), sid, format!("/audio/{s}.wav")],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_tags(session_id,tag_id) VALUES (?1,'t1')",
            [&sid],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO chat_messages(id,context_key,session_id,role,content) VALUES (?1,?2,?3,'user','hi')",
            rusqlite::params![format!("cm{s}"), format!("ctx{s}"), sid],
        )
        .unwrap();
    }
    conn.execute("INSERT INTO shares(id,folder_id) VALUES ('sh1','f1')", [])
        .unwrap();
    conn.execute(
        "INSERT INTO dictation_history(id,slot_id,slot_name,input_text,output_text,output_action) \
         VALUES ('d1','slot','Slot','in','out','paste')",
        [],
    )
    .unwrap();
}

/// Deterministic (count, FNV-1a hash) fingerprint over ordered rows using `quote()`
/// of every column, so any count/PK/value drift changes the hash.
pub fn fingerprint(conn: &Connection, table: &str) -> (i64, u64) {
    let cols: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT name FROM pragma_table_info(?1) ORDER BY cid")
            .unwrap();
        stmt.query_map([table], |r| r.get::<_, String>(0))
            .unwrap()
            .map(|x| x.unwrap())
            .collect()
    };
    let pk: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT name FROM pragma_table_info(?1) WHERE pk>0 ORDER BY pk")
            .unwrap();
        stmt.query_map([table], |r| r.get::<_, String>(0))
            .unwrap()
            .map(|x| x.unwrap())
            .collect()
    };
    let concat = cols
        .iter()
        .map(|c| format!("quote(\"{c}\")"))
        .collect::<Vec<_>>()
        .join("||char(31)||");
    let order = if pk.is_empty() {
        "1".to_string()
    } else {
        pk.iter()
            .map(|c| format!("\"{c}\""))
            .collect::<Vec<_>>()
            .join(",")
    };
    let sql = format!("SELECT {concat} AS r FROM \"{table}\" ORDER BY {order}");
    let mut stmt = conn.prepare(&sql).unwrap();
    let mut rows = stmt.query([]).unwrap();
    let mut n: i64 = 0;
    let mut h: u64 = 0xcbf29ce484222325;
    while let Some(row) = rows.next().unwrap() {
        let r: String = row.get(0).unwrap();
        for b in r.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        h ^= 0xff;
        h = h.wrapping_mul(0x100000001b3);
        n += 1;
    }
    (n, h)
}

/// Merge locally-authored changes from `from` into `to` via `INSERT INTO
/// crsql_changes` (mirrors the runtime pull path for direct two-DB tests).
pub fn direct_merge(from: &Connection, to: &Connection, since: i64) -> i64 {
    let to_site: Vec<u8> = to
        .query_row("SELECT crsql_site_id()", [], |r| r.get(0))
        .unwrap();
    to.execute_batch("BEGIN;").unwrap();
    let mut ins = to
        .prepare(
            "INSERT INTO crsql_changes \
             (\"table\",pk,cid,val,col_version,db_version,site_id,cl,seq) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        )
        .unwrap();
    let mut sel = from
        .prepare(
            "SELECT \"table\",pk,cid,val,col_version,db_version,site_id,cl,seq \
             FROM crsql_changes WHERE db_version > ?1 AND site_id IS NOT ?2",
        )
        .unwrap();
    let mut rows = sel.query(rusqlite::params![since, to_site]).unwrap();
    let mut n = 0i64;
    while let Some(r) = rows.next().unwrap() {
        ins.execute(rusqlite::params![
            r.get::<_, String>(0).unwrap(),
            r.get::<_, Vec<u8>>(1).unwrap(),
            r.get::<_, String>(2).unwrap(),
            r.get::<_, rusqlite::types::Value>(3).unwrap(),
            r.get::<_, i64>(4).unwrap(),
            r.get::<_, i64>(5).unwrap(),
            r.get::<_, Option<Vec<u8>>>(6).unwrap(),
            r.get::<_, i64>(7).unwrap(),
            r.get::<_, i64>(8).unwrap(),
        ])
        .unwrap();
        n += 1;
    }
    drop(rows);
    drop(sel);
    drop(ins);
    to.execute_batch("COMMIT;").unwrap();
    n
}

/// Every declared secondary index on a synced table, as the desktop migration chain
/// (`apps/desktop/src-tauri/src/db.rs`, through v18) leaves it on a fresh DB. The
/// shape of `idx_chat_messages_session` is v8's (`session_id` alone), not v7's, and
/// `idx_tags_name` carries v18's explicit `COLLATE NOCASE`.
pub const SECONDARY_INDEXES: &str = r#"
    CREATE INDEX idx_segments_session_id ON segments(session_id);
    CREATE INDEX idx_segments_offset ON segments(session_id, audio_offset_seconds);
    CREATE INDEX idx_sessions_created ON sessions(created_at DESC);
    CREATE INDEX idx_folders_parent ON folders(parent_id);
    CREATE INDEX idx_sessions_folder ON sessions(folder_id);
    CREATE INDEX idx_sessions_pinned ON sessions(is_pinned, pinned_at DESC);
    CREATE INDEX idx_note_versions_note ON note_versions(note_id, created_at DESC);
    CREATE INDEX idx_shares_folder ON shares(folder_id);
    CREATE INDEX idx_chat_messages_context ON chat_messages(context_key, created_at ASC);
    CREATE INDEX idx_chat_messages_session ON chat_messages(session_id);
    CREATE INDEX idx_session_folders_folder ON session_folders(folder_id);
    CREATE INDEX idx_session_folders_session ON session_folders(session_id);
    CREATE INDEX idx_dictation_history_created ON dictation_history(created_at DESC);
    CREATE INDEX idx_dictation_history_slot ON dictation_history(slot_id);
    CREATE INDEX idx_tags_name ON tags(name COLLATE NOCASE);
    CREATE INDEX idx_session_tags_tag ON session_tags(tag_id);
    CREATE INDEX idx_session_tags_session ON session_tags(session_id);
    CREATE INDEX idx_chat_messages_send ON chat_messages(context_key, send_id, sequence);
    CREATE INDEX idx_audio_parts_session ON session_audio_parts(session_id, part_index);
"#;

/// The declared (non-automatic) indexes on `tables`, each as
/// `name|table|unique|partial|col:desc:collation,...` over its key columns, sorted by
/// name. Compares index SHAPE, so `CREATE INDEX` vs `CREATE INDEX IF NOT EXISTS`
/// spellings of the same index are equal.
pub fn index_set(conn: &Connection, tables: &[&str]) -> Vec<String> {
    let mut stmt = conn
        .prepare(
            "SELECT m.name, m.tbl_name, il.\"unique\", il.partial, \
                    (SELECT group_concat(x.name || ':' || x.\"desc\" || ':' || x.coll, ',') \
                       FROM (SELECT * FROM pragma_index_xinfo(m.name) WHERE key = 1 ORDER BY seqno) x) \
             FROM sqlite_master m \
             JOIN pragma_index_list(m.tbl_name) il ON il.name = m.name \
             WHERE m.type = 'index' AND m.sql IS NOT NULL \
             ORDER BY m.name",
        )
        .unwrap();
    stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, Option<String>>(4)?.unwrap_or_default(),
        ))
    })
    .unwrap()
    .map(|x| x.unwrap())
    .filter(|(_, t, ..)| tables.contains(&t.as_str()))
    .map(|(n, t, u, p, c)| format!("{n}|{t}|{u}|{p}|{c}"))
    .collect()
}
