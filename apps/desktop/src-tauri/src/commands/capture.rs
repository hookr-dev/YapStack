use std::path::{Path, PathBuf};
use tauri::Manager;

use super::error::{validate_session_id, CommandError};
use crate::own_audio::{self, Place};
use crate::trusted_audio_dirs;

/// Glob-deletes every `{session_id}.*.wav` / `.mp3` under `audio_dir`. Used
/// for sessions that pre-date the v15 `session_audio_parts` migration (where
/// the FE has no per-part path to delete) and as the fallback path inside
/// `appStore.deleteSessionAudio` when the parts list is empty.
///
/// Authorization: the resolved `audio_dir` must already be in
/// `TrustedAudioDirs` — otherwise the command returns `InvalidInput` and
/// nothing is touched. This stops a malicious caller from passing an
/// arbitrary `audio_save_location` and globbing files outside the
/// audio-store. Per-file `remove_file` errors (other than `NotFound`) are
/// collected and surfaced so failures don't get swallowed.
#[tauri::command]
#[specta::specta]
pub async fn delete_session_wav(
    app_handle: tauri::AppHandle,
    session_id: String,
    audio_save_location: Option<String>,
) -> Result<(), CommandError> {
    validate_session_id(&session_id)?;
    let audio_dir = if let Some(ref custom_dir) = audio_save_location {
        PathBuf::from(custom_dir)
    } else {
        let app_data_dir = app_handle
            .path()
            .app_data_dir()
            .map_err(|e: tauri::Error| CommandError::Internal {
                message: e.to_string(),
            })?;
        app_data_dir.join("audio")
    };

    delete_legacy_recordings(&trusted_audio_dirs(&app_handle), &audio_dir, &session_id)
}

/// The core of [`delete_session_wav`].
fn delete_legacy_recordings(
    dirs: &[PathBuf],
    audio_dir: &Path,
    session_id: &str,
) -> Result<(), CommandError> {
    // Only the app's ids name recordings: a file of the person's own could share a name
    // like `song`.
    if !own_audio::is_id(session_id) {
        return Ok(());
    }
    // A missing audio dir is a no-op — the cleanup target is gone.
    // Important: the trust check looks at the folder itself and fails closed
    // when the dir doesn't exist, so we have to short-circuit *before* the
    // trust check or this idempotent path becomes unreachable. (We also
    // can't fold this into the `read_dir` arm below — that would let a
    // present-but-unauthorized `audio_save_location` slip through if its
    // first read-dir error happened to be NotFound.)
    if !audio_dir.exists() {
        return Ok(());
    }

    if !own_audio::is_own_dir(dirs, audio_dir) {
        return Err(CommandError::InvalidInput {
            message: format!(
                "audio dir {} is not in the trusted set",
                audio_dir.display()
            ),
        });
    }

    // Match both the legacy single-file pattern (`{session_id}.wav` —
    // dictations and pre-parts sessions) and the parts pattern
    // (`{session_id}.{part_index}.wav`/`.mp3`). The dir was just verified to
    // exist + be trusted, so a `read_dir` error here is real (permissions,
    // I/O) and worth surfacing — the previous `Err(_) => return Ok(())`
    // swallowed it.
    let entries = std::fs::read_dir(audio_dir).map_err(|e| CommandError::Internal {
        message: format!("read_dir({}) failed: {e}", audio_dir.display()),
    })?;
    let prefix = format!("{session_id}.");
    let mut failures: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(|s| s.to_string()) else {
            continue;
        };
        if !name.starts_with(&prefix) {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if !(lower.ends_with(".wav") || lower.ends_with(".mp3")) {
            continue;
        }
        let path = entry.path();
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => failures.push(format!("{}: {}", path.display(), e)),
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(CommandError::Internal {
            message: format!(
                "failed to delete {} legacy audio file(s) for session {}: {}",
                failures.len(),
                session_id,
                failures.join("; ")
            ),
        })
    }
}

/// A recording's file and the id of the session or dictation it belongs to.
#[derive(Debug, Clone, serde::Deserialize, specta::Type)]
pub struct RecordingFile {
    pub owner_id: String,
    pub path: String,
}

/// Deletes the listed recordings. Used by `appStore.deleteSession` to clean up
/// a session's parts, which may live in several folders if the user changed
/// `audioSaveLocation` between recording runs.
///
/// Each is deleted only if it's in a folder this device records into and named
/// after its owner.
///
/// A path that leads to no recording here is skipped: the note was recorded
/// elsewhere. Returns the path of every recording that is still here, or may be
/// on a disk that isn't connected, so the caller can say so and keep what it
/// needs to try again.
#[tauri::command]
#[specta::specta]
pub async fn delete_audio_files(
    app_handle: tauri::AppHandle,
    files: Vec<RecordingFile>,
) -> Result<Vec<String>, CommandError> {
    let saved = app_handle
        .try_state::<crate::DbPath>()
        .map(|db| crate::db::saved_audio_locations(db.as_path()))
        .unwrap_or_default();
    let left = delete_recordings(&trusted_audio_dirs(&app_handle), &saved, &files);
    for Left { path, reason } in &left {
        tracing::warn!("recording not deleted: {path}: {reason}");
    }
    Ok(left.into_iter().map(|l| l.path).collect())
}

/// A recording that wasn't deleted.
#[derive(Debug)]
struct Left {
    path: String,
    reason: String,
}

/// `saved` are the folders of `audio_save_locations`. One that can't be reached (an unplugged
/// disk) is reported, so a recording isn't left behind unnoticed; the app's own audio folder
/// isn't, since a device that has never recorded has none yet.
fn delete_recordings(dirs: &[PathBuf], saved: &[PathBuf], files: &[RecordingFile]) -> Vec<Left> {
    let mut left = Vec::new();
    let mut keep = |path: &str, reason: String| {
        left.push(Left {
            path: path.to_owned(),
            reason,
        });
    };
    for RecordingFile { owner_id, path } in files {
        let abs = Path::new(path);
        let Some(dir) = abs.parent() else { continue };
        if !abs.is_absolute() || !own_audio::is_named_after(abs, owner_id) {
            tracing::info!("not deleting {path}: not the recording of {owner_id}");
            continue;
        }
        if !own_audio::is_own_dir(dirs, dir) {
            if saved
                .iter()
                .any(|folder| own_audio::names_folder(folder, dir))
            {
                keep(path, "its folder isn't available".into());
            } else if own_audio::locate(dirs, abs) == Place::Elsewhere {
                keep(path, "this device doesn't record there".into());
            }
            continue;
        }
        match std::fs::remove_file(abs) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => keep(path, e.to_string()),
        }
    }
    left
}

/// Pure core of [`audio_files_exist`]. For each input path returns `true` iff
/// it is an absolute path that resolves inside one of `trusted_dirs` AND the
/// file is present on disk — i.e. exactly the condition under which the
/// `audio-stream` protocol handler would serve it (trusted + present). A
/// `false` therefore means "this file will not play": missing bytes, or a part
/// whose absolute path belongs to a directory this device never wrote to (e.g.
/// a recording whose metadata synced from a peer but whose audio did not).
///
/// Never panics and never short-circuits: one malformed/unreadable path yields
/// `false` for that slot only, and the output length always equals the input
/// length so callers can zip it back onto their parts list.
fn audio_files_exist_in(trusted_dirs: &[PathBuf], paths: &[String]) -> Vec<bool> {
    paths
        .iter()
        .map(|path| {
            matches!(
                own_audio::locate(trusted_dirs, Path::new(path)),
                Place::Own(_)
            )
        })
        .collect()
}

/// Batch existence probe for audio part files. Returns a `Vec<bool>` parallel
/// to `paths`: `true` when the file both lives under a trusted audio directory
/// and is present on disk, `false` otherwise. Infallible — a bad path is
/// reported as `false`, never an error, so one absent file can't blank the
/// whole batch.
///
/// This is how the note view learns that a session's part metadata synced from
/// another device but its audio bytes did not, so it can render an honest
/// "audio is on <other device>" state instead of a play control that silently
/// no-ops. Audio files themselves are NOT synced in this release.
#[tauri::command]
#[specta::specta]
pub async fn audio_files_exist(app_handle: tauri::AppHandle, paths: Vec<String>) -> Vec<bool> {
    audio_files_exist_in(&trusted_audio_dirs(&app_handle), &paths)
}

#[cfg(test)]
mod tests {
    use super::super::audio::CaptureSourceDto;
    use super::{audio_files_exist_in, delete_recordings, RecordingFile};
    use std::path::PathBuf;
    use yapstack_common::types::CaptureSource;

    #[test]
    fn test_capture_source_dto_to_domain_mic_only() {
        let domain: CaptureSource = CaptureSourceDto::MicOnly.into();
        assert!(matches!(domain, CaptureSource::MicOnly));
    }

    #[test]
    fn test_capture_source_dto_to_domain_system_only() {
        let domain: CaptureSource = CaptureSourceDto::SystemOnly.into();
        assert!(matches!(domain, CaptureSource::SystemOnly));
    }

    #[test]
    fn test_capture_source_dto_to_domain_mixed() {
        let domain: CaptureSource = CaptureSourceDto::Mixed.into();
        assert!(matches!(domain, CaptureSource::Mixed));
    }

    #[test]
    fn audio_files_exist_existing_trusted_file_is_true() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.0.wav");
        std::fs::write(&file, b"riff").unwrap();
        let trusted = vec![dir.path().to_path_buf()];
        let out = audio_files_exist_in(&trusted, &[file.to_string_lossy().into_owned()]);
        assert_eq!(out, vec![true]);
    }

    #[test]
    fn audio_files_exist_missing_file_is_false() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("gone.0.wav");
        let trusted = vec![dir.path().to_path_buf()];
        let out = audio_files_exist_in(&trusted, &[missing.to_string_lossy().into_owned()]);
        assert_eq!(out, vec![false]);
    }

    #[test]
    fn audio_files_exist_untrusted_path_is_false() {
        // File exists on disk but lives outside every trusted directory — the
        // peer-recorded-part case: present bytes we must still refuse to serve.
        let trusted_dir = tempfile::tempdir().unwrap();
        let other_dir = tempfile::tempdir().unwrap();
        let outsider = other_dir.path().join("peer.0.wav");
        std::fs::write(&outsider, b"riff").unwrap();
        let trusted = vec![trusted_dir.path().to_path_buf()];
        let out = audio_files_exist_in(&trusted, &[outsider.to_string_lossy().into_owned()]);
        assert_eq!(out, vec![false]);
    }

    #[test]
    fn audio_files_exist_is_batch_and_length_preserving() {
        let dir = tempfile::tempdir().unwrap();
        let present = dir.path().join("a.0.wav");
        std::fs::write(&present, b"riff").unwrap();
        let absent = dir.path().join("b.0.wav");
        let trusted = vec![dir.path().to_path_buf()];
        let out = audio_files_exist_in(
            &trusted,
            &[
                present.to_string_lossy().into_owned(),
                absent.to_string_lossy().into_owned(),
                "relative/not-absolute.wav".to_string(),
            ],
        );
        assert_eq!(out, vec![true, false, false]);
    }

    #[test]
    fn audio_files_exist_empty_trusted_set_is_all_false() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.0.wav");
        std::fs::write(&file, b"riff").unwrap();
        let trusted: Vec<PathBuf> = Vec::new();
        let out = audio_files_exist_in(&trusted, &[file.to_string_lossy().into_owned()]);
        assert_eq!(out, vec![false]);
    }

    #[test]
    fn deleting_a_note_deletes_only_its_own_recordings() {
        let root = tempfile::tempdir().unwrap();
        let (own, elsewhere) = (root.path().join("audio"), root.path().join("elsewhere"));
        std::fs::create_dir(&own).unwrap();
        std::fs::create_dir(&elsewhere).unwrap();
        let dirs = [own.clone()];

        let mine = file(own.join(format!("{SESSION}.0.mp3")));
        assert!(delete_recordings(&dirs, &[], std::slice::from_ref(&mine)).is_empty());
        assert!(!own.join(format!("{SESSION}.0.mp3")).exists());
        assert!(
            delete_recordings(&dirs, &[], &[mine]).is_empty(),
            "already gone"
        );

        let recording = elsewhere.join(format!("{SESSION}.0.wav"));
        let kept = [
            recording.clone(),
            elsewhere.join("notes.txt"),
            own.join("notes.txt"),
            own.join(format!("{OTHER}.0.wav")),
            own.join("../elsewhere/notes.txt"),
        ];
        let files = kept.clone().map(file);
        let failures = delete_recordings(&dirs, &[], &files);
        assert_eq!(failures.len(), 1, "a recording is left: {failures:?}");
        assert_eq!(failures[0].path, recording.to_str().unwrap());
        for path in kept {
            assert!(path.exists(), "{}", path.display());
        }
    }

    const SESSION: &str = "11111111-1111-4111-8111-111111111111";
    const OTHER: &str = "22222222-2222-4222-8222-222222222222";

    fn file(path: PathBuf) -> RecordingFile {
        std::fs::write(&path, b"x").unwrap();
        named(&path)
    }

    fn named(path: &std::path::Path) -> RecordingFile {
        RecordingFile {
            owner_id: SESSION.into(),
            path: path.to_string_lossy().into_owned(),
        }
    }

    #[test]
    fn only_recordings_named_by_an_id_are_deleted_by_name() {
        let root = tempfile::tempdir().unwrap();
        let audio = root.path().canonicalize().unwrap();
        for name in [
            "song.wav",
            "song.0.wav",
            &format!("{SESSION}.wav"),
            &format!("{SESSION}.1.mp3"),
        ] {
            std::fs::write(audio.join(name), b"x").unwrap();
        }
        let dirs = [audio.clone()];
        super::delete_legacy_recordings(&dirs, &audio, "song").unwrap();
        super::delete_legacy_recordings(&dirs, &audio, SESSION).unwrap();
        let mut left: Vec<String> = std::fs::read_dir(&audio)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["song.0.wav", "song.wav"]);
    }

    /// A saved folder on a disk that isn't connected, its recording left behind: say so,
    /// also when the folder was chosen through a link, and so is saved by another name.
    #[cfg(unix)]
    #[test]
    fn a_recording_on_a_disk_that_isnt_connected_is_reported() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().canonicalize().unwrap();
        let disk = base.join("disk");
        std::fs::create_dir(&disk).unwrap();
        let alias = base.join("alias");
        std::os::unix::fs::symlink(&disk, &alias).unwrap();
        let saved = alias.canonicalize().unwrap();
        let recording = file(alias.join(format!("{SESSION}.0.wav")));
        std::fs::rename(&disk, base.join("unplugged")).unwrap();
        let dirs = [base.join("audio"), saved.clone()];
        assert_eq!(delete_recordings(&dirs, &[saved], &[recording]).len(), 1);
        assert!(base
            .join("unplugged")
            .join(format!("{SESSION}.0.wav"))
            .exists());
    }

    /// A computer that has never recorded, whose app folder has the very path another
    /// computer's rows name (the same user name): nothing to delete, and nothing to report.
    #[test]
    fn a_device_that_has_never_recorded_has_nothing_to_report() {
        let root = tempfile::tempdir().unwrap();
        let audio = root.path().canonicalize().unwrap().join("audio");
        let recording = named(&audio.join(format!("{SESSION}.0.wav")));
        assert!(delete_recordings(std::slice::from_ref(&audio), &[], &[recording]).is_empty());
    }
}
