// SPDX-License-Identifier: AGPL-3.0-only
//! Which recordings on this computer are YapStack's own.
//!
//! A device only uploads, plays, shows or deletes recordings in folders it records into: the
//! app's audio folder, or a folder in `audio_save_locations`, a table that stays on this
//! device. The file must also be named after its session or dictation, as the recorder names
//! every file.

use std::fs::File;
use std::io;
use std::path::{Component, Path, PathBuf, Prefix};

/// Where a recording's path leads on this computer, links and `..` resolved.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Place {
    /// An audio file directly in one of the folders this device records into.
    Own(PathBuf),
    /// An audio file in some other folder.
    Elsewhere,
    Missing,
}

pub(crate) fn locate(dirs: &[PathBuf], path: &Path) -> Place {
    if !path.is_absolute() || !is_audio(path) || !may_touch(dirs, path) {
        return Place::Missing;
    }
    match path.canonicalize() {
        Ok(real) if real.is_file() => match real.parent() {
            Some(dir) if is_own_dir(dirs, dir) => Place::Own(real),
            _ => Place::Elsewhere,
        },
        _ => Place::Missing,
    }
}

/// Compares the folders themselves, not their spelling: case, drive letters, network paths and
/// links can all name one folder in several ways.
pub(crate) fn is_own_dir(dirs: &[PathBuf], dir: &Path) -> bool {
    may_touch(dirs, dir)
        && dirs
            .iter()
            .any(|own| is_same_dir(own, dir).unwrap_or(false))
}

/// Opens neither, because `b` can be any path at all.
#[cfg(unix)]
fn is_same_dir(a: &Path, b: &Path) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt as _;
    let (a, b) = (a.metadata()?, b.metadata()?);
    Ok(b.is_dir() && (a.dev(), a.ino()) == (b.dev(), b.ino()))
}

#[cfg(not(unix))]
fn is_same_dir(a: &Path, b: &Path) -> io::Result<bool> {
    Ok(b.is_dir() && same_file::is_same_file(a, b)?)
}

/// Whether `path` is named as the recorder names the recording of `owner_id`: the id of its
/// session or dictation, a dot, then perhaps a part number, and the format.
pub(crate) fn is_named_after(path: &Path, owner_id: &str) -> bool {
    is_id(owner_id)
        && is_audio(path)
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix(owner_id))
            .is_some_and(|rest| rest.starts_with('.'))
}

/// An id the app makes: a UUID, with or without hyphens. Only those name recordings, so a
/// file of the person's own named like `song.wav` is never taken for one.
pub(crate) fn is_id(id: &str) -> bool {
    id.bytes().all(|b| b == b'-' || b.is_ascii_hexdigit())
        && id.bytes().filter(u8::is_ascii_hexdigit).count() == 32
}

/// Whether nothing is at `path` for sure: its folder is one this device records into, can be
/// read, and doesn't list it. An unplugged disk or a folder without permission proves nothing.
fn is_gone(dirs: &[PathBuf], path: &Path) -> bool {
    path.parent().is_some_and(|dir| {
        is_own_dir(dirs, dir) && !is_left_by_a_disk(dir) && std::fs::read_dir(dir).is_ok()
    }) && matches!(path.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound)
}

/// Whether `dir` is in a folder that a disk was attached to and that stayed without it.
#[cfg(target_os = "macos")]
fn is_left_by_a_disk(dir: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    let volumes = Path::new("/Volumes");
    let Ok(Some(Component::Normal(disk))) = dir
        .strip_prefix(volumes)
        .map(|rest| rest.components().next())
    else {
        return false;
    };
    match (volumes.metadata(), volumes.join(disk).metadata()) {
        (Ok(volumes), Ok(disk)) => volumes.dev() == disk.dev(),
        _ => true,
    }
}

#[cfg(not(target_os = "macos"))]
fn is_left_by_a_disk(_dir: &Path) -> bool {
    false
}

/// Open the recording of `owner_id` at `path` for uploading. The error is `NotFound` only if it
/// is gone for sure.
#[cfg_attr(not(feature = "sync"), allow(dead_code))]
pub(crate) fn open(dirs: &[PathBuf], path: &Path, owner_id: &str) -> io::Result<File> {
    open_checked(dirs, path, owner_id, || {})
}

/// [`open`], running `before_open` between the check and the open.
fn open_checked(
    dirs: &[PathBuf],
    path: &Path,
    owner_id: &str,
    before_open: impl FnOnce(),
) -> io::Result<File> {
    let refused = |why: &str| io::Error::new(io::ErrorKind::PermissionDenied, why);
    if !is_named_after(path, owner_id) {
        return Err(refused("not a recording made by YapStack"));
    }
    match locate(dirs, path) {
        Place::Own(real) => {
            before_open();
            let file = File::open(&real)?;
            // The path can lead elsewhere by now, so check the file that was opened.
            let opened = same_file::Handle::from_file(file.try_clone()?)?;
            match locate(dirs, &real) {
                Place::Own(now) if same_file::Handle::from_path(&now)? == opened => Ok(file),
                _ => Err(refused(
                    "the recording was replaced while it was being opened",
                )),
            }
        }
        Place::Elsewhere => Err(refused("in a folder this device hasn't recorded into")),
        Place::Missing => Err(io::Error::new(
            if is_gone(dirs, path) {
                io::ErrorKind::NotFound
            } else {
                io::ErrorKind::Other
            },
            "the recording isn't on this device",
        )),
    }
}

/// Whether `dir` is the folder `saved` names, also when it can't be reached now (an
/// unplugged disk), whatever the spelling: `\\?\E:\yap` and `E:\yap`, or a link to it.
pub(crate) fn names_folder(saved: &Path, dir: &Path) -> bool {
    let spelled = |path: &Path| {
        let path = resolved(path, 8);
        let text = path.to_string_lossy();
        let text = match text.strip_prefix(r"\\?\UNC\") {
            Some(share) => format!(r"\\{share}"),
            None => text.strip_prefix(r"\\?\").unwrap_or(&text).to_string(),
        };
        let text = text.trim_end_matches(['/', '\\']).to_string();
        if cfg!(any(windows, target_os = "macos")) {
            text.to_lowercase()
        } else {
            text
        }
    };
    may_touch(&[saved.to_path_buf()], dir) && spelled(saved) == spelled(dir)
}

/// `path` with links followed as far as they lead, also through parts that are missing.
fn resolved(path: &Path, links_left: u8) -> PathBuf {
    if let Ok(real) = path.canonicalize() {
        return real;
    }
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
    match (std::fs::read_link(path), parent) {
        (Ok(target), _) if links_left > 0 => {
            let target = match parent {
                Some(parent) if target.is_relative() => parent.join(target),
                _ => target,
            };
            resolved(&target, links_left - 1)
        }
        (_, Some(parent)) => {
            let parent = resolved(parent, links_left);
            match path.components().next_back() {
                Some(Component::Normal(name)) => parent.join(name),
                Some(Component::ParentDir) => {
                    parent.parent().map_or(parent.clone(), Path::to_path_buf)
                }
                _ => parent,
            }
        }
        _ => path.to_path_buf(),
    }
}

fn is_audio(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("wav") || ext.eq_ignore_ascii_case("mp3"))
}

/// On Windows, only looking at `\\server\share` signs in to that server with the user's
/// account, so a server this device doesn't record to is never contacted.
fn may_touch(dirs: &[PathBuf], path: &Path) -> bool {
    match path.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(_) | Prefix::VerbatimDisk(_) => true,
            kind => share(kind).is_some_and(|wanted| {
                dirs.iter().any(|own| match own.components().next() {
                    Some(Component::Prefix(own)) => share(own.kind()).as_ref() == Some(&wanted),
                    _ => false,
                })
            }),
        },
        _ => true,
    }
}

fn share(prefix: Prefix<'_>) -> Option<(String, String)> {
    match prefix {
        Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => Some((
            server.to_string_lossy().to_lowercase(),
            share.to_string_lossy().to_lowercase(),
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION: &str = "11111111-1111-4111-8111-111111111111";
    const OTHER: &str = "22222222-2222-4222-8222-222222222222";

    /// A folder this device records into, and one it doesn't, each with a recording of
    /// `SESSION`.
    struct Disk {
        _root: tempfile::TempDir,
        own: PathBuf,
        other: PathBuf,
    }

    fn disk() -> Disk {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().canonicalize().unwrap();
        let (own, other) = (base.join("Recordings"), base.join("other"));
        for dir in [&own, &other] {
            std::fs::create_dir(dir).unwrap();
            std::fs::write(dir.join(format!("{SESSION}.0.wav")), b"audio").unwrap();
        }
        Disk {
            _root: root,
            own,
            other,
        }
    }

    /// Only a readable folder that doesn't list the file shows that it's gone.
    #[test]
    fn a_recording_is_gone_only_if_its_folder_says_so() {
        let d = disk();
        let dirs = [d.own.clone()];
        let kind = |path: PathBuf| open(&dirs, &path, SESSION).unwrap_err().kind();
        let gone = io::ErrorKind::NotFound;
        assert_eq!(kind(d.own.join(format!("{SESSION}.1.wav"))), gone);
        assert_ne!(kind(d.other.join(format!("{SESSION}.1.wav"))), gone);
        let unplugged = d.own.with_file_name("unplugged");
        assert_ne!(kind(unplugged.join(format!("{SESSION}.0.wav"))), gone);
        let saved = [unplugged.clone()];
        let path = unplugged.join(format!("{SESSION}.0.wav"));
        assert_ne!(open(&saved, &path, SESSION).unwrap_err().kind(), gone);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let allow = |mode| {
                let mode = std::fs::Permissions::from_mode(mode);
                std::fs::set_permissions(&d.own, mode).unwrap();
            };
            for mode in [0o000, 0o300] {
                allow(mode);
                let refused = kind(d.own.join(format!("{SESSION}.1.wav")));
                allow(0o700);
                assert_ne!(refused, gone, "{mode:o}");
            }
        }
        #[cfg(target_os = "macos")]
        {
            assert!(is_left_by_a_disk(Path::new("/Volumes/No such disk/yap")));
            assert!(!is_left_by_a_disk(&d.own));
        }
    }

    #[test]
    fn only_files_in_the_folders_recorded_into_are_own() {
        let d = disk();
        let dirs = [d.own.clone()];
        let name = format!("{SESSION}.0.wav");
        let own = d.own.join(&name);
        assert_eq!(locate(&dirs, &own), Place::Own(own.clone()));
        assert_eq!(locate(&dirs, &d.other.join(&name)), Place::Elsewhere);
        assert_eq!(locate(&[], &own), Place::Elsewhere);
        // Out of the folder again by `..`, and back in.
        assert_eq!(
            locate(&dirs, &d.own.join("../other").join(&name)),
            Place::Elsewhere
        );
        assert_eq!(
            locate(&dirs, &d.other.join("../Recordings").join(&name)),
            Place::Own(own)
        );
        // A folder inside isn't one the recorder wrote to.
        std::fs::create_dir(d.own.join("inner")).unwrap();
        std::fs::copy(d.own.join(&name), d.own.join("inner").join(&name)).unwrap();
        assert_eq!(
            locate(&dirs, &d.own.join("inner").join(&name)),
            Place::Elsewhere
        );
        for missing in ["gone.wav", "notes.txt", "inner"] {
            std::fs::write(d.own.join("notes.txt"), b"x").unwrap();
            assert_eq!(locate(&dirs, &d.own.join(missing)), Place::Missing);
        }
        assert_eq!(locate(&dirs, Path::new(&name)), Place::Missing);
    }

    /// A drive that comes back, and a folder whose rows spell it differently.
    #[test]
    fn the_folder_counts_and_not_its_spelling() {
        let d = disk();
        let name = format!("{SESSION}.0.wav");
        let dirs = [d.own.clone()];
        let away = d.own.with_file_name("unplugged");
        std::fs::rename(&d.own, &away).unwrap();
        assert_eq!(locate(&dirs, &d.own.join(&name)), Place::Missing);
        std::fs::rename(&away, &d.own).unwrap();
        assert!(matches!(locate(&dirs, &d.own.join(&name)), Place::Own(_)));

        let shouted = d.own.with_file_name("RECORDINGS");
        if shouted.exists() {
            // The disk ignores case.
            assert!(matches!(locate(&dirs, &shouted.join(&name)), Place::Own(_)));
            assert!(matches!(
                locate(&[shouted], &d.own.join(&name)),
                Place::Own(_)
            ));
        }
    }

    #[test]
    fn a_name_belongs_to_one_session_or_dictation() {
        let dir = Path::new("/audio");
        for name in [".0.wav", ".12.mp3", ".wav", ".0.WAV"] {
            let path = dir.join(format!("{SESSION}{name}"));
            assert!(is_named_after(&path, SESSION), "{name}");
            assert!(!is_named_after(&path, OTHER), "{name}");
        }
        assert!(!is_named_after(
            &dir.join(format!("{SESSION}.txt")),
            SESSION
        ));
        assert!(!is_named_after(
            &dir.join(format!("{SESSION}0.wav")),
            SESSION
        ));
        // Only the app's ids name recordings.
        for id in ["song", "", "."] {
            assert!(!is_named_after(&dir.join(format!("{id}.wav")), id), "{id}");
        }
    }

    #[test]
    fn only_the_owners_own_recording_opens() {
        use std::io::Read as _;
        let d = disk();
        let dirs = [d.own.clone()];
        let path = d.own.join(format!("{SESSION}.0.wav"));
        let mut bytes = Vec::new();
        open(&dirs, &path, SESSION)
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(bytes, b"audio");

        let refused = |path: &Path, owner| open(&dirs, path, owner).unwrap_err().kind();
        use io::ErrorKind::{NotFound, PermissionDenied};
        assert_eq!(refused(&path, OTHER), PermissionDenied);
        assert_eq!(
            refused(&d.other.join(format!("{SESSION}.0.wav")), SESSION),
            PermissionDenied
        );
        assert_eq!(
            refused(&d.own.join(format!("{SESSION}.1.wav")), SESSION),
            NotFound
        );
    }

    /// The file is checked again once it's open, since the path can lead elsewhere by then.
    #[cfg(unix)]
    #[test]
    fn the_opened_file_is_checked() {
        let d = disk();
        let dirs = [d.own.clone()];
        let path = d.own.join(format!("{SESSION}.0.wav"));
        let elsewhere = d.other.join(format!("{SESSION}.0.wav"));
        let swap = || {
            std::fs::remove_file(&path).unwrap();
            std::os::unix::fs::symlink(&elsewhere, &path).unwrap();
        };
        assert!(open_checked(&dirs, &path, SESSION, swap).is_err());
    }

    #[test]
    fn a_saved_folder_is_known_however_it_is_spelled() {
        let d = disk();
        assert!(names_folder(&d.own, &d.own));
        assert!(!names_folder(&d.own, &d.other));
        let away = d.own.with_file_name("unplugged");
        std::fs::rename(&d.own, &away).unwrap();
        assert!(names_folder(&d.own, &d.own), "a disk that isn't connected");
        assert!(names_folder(&d.own, &d.own.join("..").join("Recordings")));
        #[cfg(unix)]
        {
            let alias = d.other.join("alias");
            std::os::unix::fs::symlink(&d.own, &alias).unwrap();
            assert!(names_folder(&d.own, &alias), "chosen through a link");
        }
        #[cfg(windows)]
        {
            assert!(names_folder(
                Path::new(r"\\?\Q:\yap"),
                Path::new(r"q:\yap\")
            ));
            assert!(names_folder(
                Path::new(r"\\?\UNC\nas\share\yap"),
                Path::new(r"\\NAS\share\yap")
            ));
            assert!(!names_folder(
                Path::new(r"\\?\Q:\yap"),
                Path::new(r"Q:\other")
            ));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_folder_is_not_own() {
        let d = disk();
        let dirs = [d.own.clone()];
        let outside = d.other.join("notes.wav");
        std::fs::write(&outside, b"notes").unwrap();
        let link = d.own.join(format!("{SESSION}.1.wav"));
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert_eq!(locate(&dirs, &link), Place::Elsewhere);
        assert!(open(&dirs, &link, SESSION).is_err());

        // A recording folder reached by a link is still that folder.
        let alias = d.other.join("alias");
        std::os::unix::fs::symlink(&d.own, &alias).unwrap();
        let name = format!("{SESSION}.0.wav");
        assert!(matches!(locate(&dirs, &alias.join(&name)), Place::Own(_)));
        assert!(matches!(
            locate(&[alias], &d.own.join(&name)),
            Place::Own(_)
        ));
    }

    #[cfg(windows)]
    #[test]
    fn only_servers_recorded_to_are_contacted() {
        let dirs = [
            PathBuf::from(r"\\?\UNC\nas\Recordings\yap"),
            PathBuf::from(r"C:\audio"),
        ];
        for path in [
            r"\\NAS\recordings\yap\a.wav",
            r"//nas/recordings/a.wav",
            r"D:\a.wav",
            r"\\?\D:\a.wav",
        ] {
            assert!(may_touch(&dirs, Path::new(path)), "{path}");
        }
        for path in [
            r"\\evil\recordings\a.wav",
            r"//evil/recordings/a.wav",
            r"\\?\UNC\evil\recordings\a.wav",
            r"\\?\GLOBALROOT\Device\Mup\evil\recordings\a.wav",
            r"\\.\pipe\a.wav",
        ] {
            assert!(!may_touch(&dirs, Path::new(path)), "{path}");
            assert_eq!(locate(&dirs, Path::new(path)), Place::Missing);
        }
    }
}
