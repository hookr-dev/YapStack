use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};
use serde::Serialize;

const APP_ID: &str = "dev.yapstack.app";

#[derive(Serialize)]
struct ExportRow<'a> {
    id: &'a str,
    split: &'static str,
    raw: &'a str,
    expected: Option<&'a str>,
}

/// Where the desktop app keeps its database (Tauri's app config dir).
pub fn default_db_path() -> Result<PathBuf, String> {
    let base = if cfg!(target_os = "macos") {
        home()?.join("Library/Application Support")
    } else if cfg!(windows) {
        PathBuf::from(std::env::var_os("APPDATA").ok_or("APPDATA is not set; pass --db")?)
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .map_or_else(|| home().map(|h| h.join(".config")), Ok)?
    };
    Ok(base.join(APP_ID).join("yapstack.db"))
}

/// Outside the repository on purpose: these are the owner's own words.
pub fn default_out_path() -> Result<PathBuf, String> {
    Ok(home()?.join(".yapstack-eval").join("dictations.jsonl"))
}

fn home() -> Result<PathBuf, String> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .ok_or_else(|| "no home directory; pass --db and --out".to_owned())
}

/// Writes every dictation's raw recognizer text to `out`. The database is
/// opened read-only and never written. An existing file is never replaced
/// without `force`, because it may hold labels.
pub fn export(db: &Path, out: &Path, force: bool) -> Result<usize, String> {
    if out.exists() && !force {
        return Err(format!(
            "{} exists and may hold your labels; pass --force to replace it",
            out.display()
        ));
    }
    let conn = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("open {}: {e}", db.display()))?;
    conn.pragma_update(None, "query_only", true)
        .map_err(|e| e.to_string())?;
    let mut statement = conn
        .prepare("SELECT id, input_text FROM dictation_history ORDER BY created_at, id")
        .map_err(|e| e.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;

    if let Some(dir) = out.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    let mut writer =
        BufWriter::new(File::create(out).map_err(|e| format!("create {}: {e}", out.display()))?);
    for (id, raw) in &rows {
        let row = ExportRow {
            id,
            split: split_for(id),
            raw,
            expected: None,
        };
        serde_json::to_writer(&mut writer, &row).map_err(|e| e.to_string())?;
        writer.write_all(b"\n").map_err(|e| e.to_string())?;
    }
    writer.flush().map_err(|e| e.to_string())?;
    Ok(rows.len())
}

/// Half the dictations tune the rules and half report on them. FNV-1a keeps
/// the assignment stable across runs, machines and Rust versions.
fn split_for(id: &str) -> &'static str {
    let hash = id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    if hash % 2 == 0 {
        "dev"
    } else {
        "test"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_raw_text_read_only_and_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("yapstack.db");
        let out = dir.path().join("out").join("dictations.jsonl");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE dictation_history (id TEXT PRIMARY KEY, input_text TEXT NOT NULL,
               output_text TEXT NOT NULL, created_at TEXT NOT NULL);
             INSERT INTO dictation_history VALUES
               ('b', 'uh second', 'second', '2026-01-02'),
               ('a', 'I I first', 'I first', '2026-01-01');",
        )
        .unwrap();
        drop(conn);

        assert_eq!(export(&db, &out, false), Ok(2));
        let lines: Vec<serde_json::Value> = fs::read_to_string(&out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines[0]["id"], "a");
        assert_eq!(lines[0]["raw"], "I I first");
        assert_eq!(lines[0]["expected"], serde_json::Value::Null);
        assert_eq!(lines[1]["raw"], "uh second");
        assert!(lines
            .iter()
            .all(|l| l["split"] == "dev" || l["split"] == "test"));

        assert!(export(&db, &out, false).unwrap_err().contains("--force"));
        assert_eq!(export(&db, &out, true), Ok(2));
    }

    #[test]
    fn split_is_stable_and_roughly_even() {
        assert_eq!(split_for("dictation-1"), split_for("dictation-1"));
        let dev = (0..1000)
            .filter(|i| split_for(&format!("id-{i}")) == "dev")
            .count();
        assert!((400..600).contains(&dev), "{dev} of 1000 in dev");
    }
}
