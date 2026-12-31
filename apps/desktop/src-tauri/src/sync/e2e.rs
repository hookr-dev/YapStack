// SPDX-License-Identifier: AGPL-3.0-only
//! One headless device for the end-to-end sync test (`tests/sync_e2e`, docs/DEVELOPMENT.md).
//!
//! The sync module keeps its session, caches and lane status in process-wide statics, so every
//! device is its own process. This one opens a library the way `run` does, then reads one JSON
//! request per line on stdin, calls the real Tauri command functions and writes one JSON reply
//! per line on stdout. It has no window and never runs the event loop.
//!
//! It refuses to start unless it is confined: see [`require_confined`].

#[cfg(not(debug_assertions))]
compile_error!("sync-e2e needs a debug build: a release build keeps its keys in the OS keychain");

use std::io::BufRead as _;

use serde_json::{json, Value};
use tauri::AppHandle;

use super::*;
use crate::db_service::{self, DbService, DbServiceState};

/// The name this device goes by, instead of this computer's: the name of its folder.
pub(super) static DEVICE_NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Run one device whose every file lives under `root`, until stdin closes.
pub fn run_device(root: &Path) -> Result<(), String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    require_confined(&root)?;
    if let Some(name) = root.file_name() {
        DEVICE_NAME.get_or_init(|| name.to_string_lossy().into_owned());
    }
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .with_env_filter("info")
        .init();

    let app = tauri::Builder::default()
        .manage(
            Arc::new(Mutex::new(std::collections::HashSet::<PathBuf>::new()))
                as crate::TrustedAudioDirs,
        )
        .build(crate::app_context())
        .map_err(|e| e.to_string())?;
    let handle = app.handle().clone();
    let audio_dir = open_library(&handle, &root)?;

    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    reply(
        &mut stdout,
        &json!({ "ok": { "ready": true, "audioDir": audio_dir } }),
    )?;
    for line in stdin.lock().lines() {
        let request: Value =
            serde_json::from_str(&line.map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        let answer = match tauri::async_runtime::block_on(call(&handle, &request)) {
            Ok(value) => json!({ "ok": value }),
            Err(e) => json!({ "err": e }),
        };
        reply(&mut stdout, &answer)?;
    }
    Ok(())
}

fn reply(out: &mut impl std::io::Write, answer: &Value) -> Result<(), String> {
    writeln!(out, "{answer}")
        .and_then(|()| out.flush())
        .map_err(|e| e.to_string())
}

/// The credential store must be the plain file this build keeps beside the library, and every
/// folder the app picks for itself must be inside `root`.
fn require_confined(root: &Path) -> Result<(), String> {
    if cred_store_backend() != "dev-file" {
        return Err("this build would use the OS keychain".to_string());
    }
    for var in ["HOME", "TMPDIR"] {
        let dir = std::env::var(var).map_err(|_| format!("{var} is not set"))?;
        require_inside(root, Path::new(&dir))?;
    }
    Ok(())
}

fn require_inside(root: &Path, path: &Path) -> Result<(), String> {
    let real = path
        .canonicalize()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if real.starts_with(root) {
        Ok(())
    } else {
        Err(format!(
            "{} is outside the device's folder {}",
            real.display(),
            root.display()
        ))
    }
}

/// The library and sync half of `run`'s setup hook, in the same order: folders, credential
/// store, cutover recovery, database, drain, boot sweeps. Returns the app's audio folder.
fn open_library(app: &AppHandle, root: &Path) -> Result<PathBuf, String> {
    let config_dir = app.path().app_config_dir().map_err(|e| e.to_string())?;
    let audio_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("audio");
    for dir in [&config_dir, &audio_dir] {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        require_inside(root, dir)?;
    }
    let db_path = config_dir.join("yapstack.db");
    app.manage(Arc::new(db_path.clone()) as crate::DbPath);

    init_credential_store(&config_dir);
    recover_interrupted_cutover(&db_path)?;
    let db_service: DbServiceState =
        Arc::new(DbService::open(&db_path).map_err(|e| e.to_string())?);
    app.manage(db_service.clone());
    app.manage(cred_cache_handle());
    let runtime = SyncRuntimeState::default();
    app.manage(runtime.clone());
    start_drain_if_enabled(app, &db_path, &runtime, &db_service);

    crate::db::ensure_runtime_schema(
        &db_path,
        &audio_dir,
        current_device_fingerprint().as_deref(),
    );
    for dir in crate::db::list_audio_part_directories(&db_path, &audio_dir) {
        crate::register_trusted_audio_dir(app, &dir);
    }
    Ok(audio_dir)
}

async fn call(app: &AppHandle, request: &Value) -> Result<Value, String> {
    let text = |key: &str| {
        request[key]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| format!("{}: {key} is missing", request["call"]))
    };
    let values = || request["values"].as_array().cloned().unwrap_or_default();
    let runtime = || app.state::<SyncRuntimeState>();
    let db = || app.state::<DbServiceState>();
    // As in the app, where every command comes through `noting_the_person`.
    storage_gate::before_command(&text("call")?);
    match text("call")?.as_str() {
        "db_execute" => to_json(db_service::db_execute(db(), text("query")?, values()).await?),
        "db_select" => to_json(db_service::db_select(db(), text("query")?, values()).await?),
        "sync_status" => to_json(sync_status().await?),
        "sync_signup" => {
            let args = serde_json::from_value(request.clone()).map_err(|e| e.to_string())?;
            to_json(sync_signup(args).await?)
        }
        "sync_login_begin" => to_json(sync_login_begin(text("serverUrl")?, text("email")?).await?),
        "sync_login_finish" => to_json(sync_login_finish(text("password")?).await?),
        "sync_recover" => {
            to_json(sync_recover(text("serverUrl")?, text("email")?, text("recoveryCode")?).await?)
        }
        "sync_change_password" => {
            to_json(sync_change_password(text("currentPassword").ok(), text("newPassword")?).await?)
        }
        "sync_approve_device" => to_json(sync_approve_device(text("fingerprint")?).await?),
        "sync_remove_device" => {
            to_json(sync_remove_device(text("fingerprint")?, text("password")?).await?)
        }
        // Without the check by fingerprint or face, which would ask the person at this computer.
        "sync_pair_start" => to_json(sync_pair_start().await?),
        "sync_pair_status" => to_json(sync_pair_status().await),
        "sync_pair_compare" => to_json(sync_pair_compare(text("number")?).await?),
        "sync_pair_add_with_password" => {
            to_json(sync_pair_add_with_password(text("password")?).await?)
        }
        "sync_pair_cancel" => {
            sync_pair_cancel().await;
            Ok(Value::Null)
        }
        "sync_pair_read_code" => to_json(sync_pair_read_code(text("text")?).await?),
        "sync_pair_accept" => to_json(sync_pair_accept().await?),
        "sync_pair_new_status" => to_json(sync_pair_new_status().await),
        "sync_paired_question" => to_json(sync_paired_question()?),
        "sync_paired_yes" => to_json(sync_paired_yes().await.map_err(|no| no.reason)?),
        "sync_paired_no" => {
            sync_paired_no().await;
            Ok(Value::Null)
        }
        "sync_enable" => to_json(sync_enable(app.clone(), runtime()).await?),
        "sync_disable" => to_json(sync_disable(runtime()).await?),
        "sync_sign_out" => to_json(sync_sign_out(runtime()).await?),
        "sync_forget_account" => to_json(sync_forget_account(text("serverUrl")?, text("email")?)?),
        "sync_retry_crypto_quarantine" => to_json(sync_retry_crypto_quarantine(app.clone())?),
        "audio_enqueue_session" => to_json(audio_enqueue_session(app.clone(), text("sessionId")?)?),
        "audio_retry_failed_uploads" => to_json(audio_retry_failed_uploads(app.clone())?),
        "audio_prepare_part" => to_json(audio_prepare_part(
            app.clone(),
            text("partId")?,
            Some(true),
        )?),
        "audio_cancel_part" => to_json(audio_cancel_part(text("partId")?)?),
        "audio_cache_clear" => to_json(audio_cache_clear(app.clone())?),
        "finish_recording" => finish_recording(app, text("sessionId")?, text("path")?),
        "play" => play(app, Path::new(&text("path")?)),
        "read_file" => {
            let bytes = std::fs::read(text("path")?).map_err(|e| e.to_string())?;
            to_json(bytes.len())
        }
        "write_file" => {
            let written = std::fs::write(text("path")?, b"x").map_err(|e| e.to_string());
            to_json(written.is_ok())
        }
        other => Err(format!("unknown call: {other}")),
    }
}

fn to_json(value: impl Serialize) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|e| e.to_string())
}

/// What the recorder does once a part's file is complete: insert the row and trust the folder.
fn finish_recording(app: &AppHandle, session_id: String, path: String) -> Result<Value, String> {
    let reader = hound::WavReader::open(&path).map_err(|e| e.to_string())?;
    let sample_rate = reader.spec().sample_rate;
    let row = crate::db::AudioPartRow {
        session_id,
        part_index: 0,
        duration_seconds: reader.duration() as f32 / sample_rate as f32,
        file_path: path.clone(),
        format: "wav",
        sample_rate,
    };
    crate::db::insert_audio_part_row(&live_db_path(app)?, &row).map_err(|e| e.to_string())?;
    if let Some(dir) = Path::new(&path).parent() {
        crate::register_trusted_audio_dir(app, dir);
    }
    Ok(Value::Null)
}

/// The bytes the player would get for `path`, under the `audio-stream://` handler's own check.
fn play(app: &AppHandle, path: &Path) -> Result<Value, String> {
    let audio = app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .join("audio");
    let path = &crate::playable(
        &crate::trusted_audio_dirs(app),
        &audio,
        &path.to_string_lossy(),
    )
    .map_err(|status| format!("{} is not playable here ({status})", path.display()))?;
    let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    let bytes = crate::read_file_range(path, 0, len - 1).map_err(|e| e.to_string())?;
    Ok(Value::String(B64.encode(bytes)))
}
