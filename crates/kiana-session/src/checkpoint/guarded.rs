//! Publish a rewind with no-clobber semantics. Validate the displaced inode,
//! not just a pathname that another program can replace between check and write.

use std::io::{self, Read};

mod path;
use path::Entry;

use kiana_core::atomic_file::sync_directory;

use super::*;

pub(crate) const STAGE_PREFIX: &str = ".kiana-rewind-";

/// An outer error means publication failed or the displaced file needs manual
/// recovery. An inner error means publication succeeded but directory sync failed.
#[derive(Debug)]
pub(super) struct Published {
    pub durability: io::Result<()>,
    pub retained: Option<PathBuf>,
}

pub(super) fn publish(
    target: &Path,
    expected: Option<&RestoredFileRevision>,
    output: Option<(&[u8], WritePolicy)>,
    retain_in: Option<&Path>,
    sync_file: impl FnOnce(&fs::File) -> io::Result<()>,
) -> Result<Published, CheckpointError> {
    publish_with_hook(target, expected, output, retain_in, sync_file, || Ok(()))
}

fn publish_with_hook(
    target: &Path,
    expected: Option<&RestoredFileRevision>,
    output: Option<(&[u8], WritePolicy)>,
    retain_in: Option<&Path>,
    sync_file: impl FnOnce(&fs::File) -> io::Result<()>,
    after_displace: impl FnOnce() -> io::Result<()>,
) -> Result<Published, CheckpointError> {
    let parent = target.parent().ok_or_else(|| path_error(target))?;
    let destination = Entry::open(target)?;
    let name = target.file_name().ok_or_else(|| path_error(target))?;
    let stage_root = match retain_in {
        Some(root) if safe_archive_parent(root, parent) => root,
        Some(_) => {
            return Err(CheckpointError::RestoreRace {
                path: target.to_owned(),
                reason: "没有安全的同设备原文件保留目录，工作区保持原状".into(),
            });
        }
        None => parent,
    };
    let (stage, next) = prepare_next(target, stage_root, output, sync_file)?;
    if !matches_revision(&destination, expected)? {
        return Err(changed(target));
    }
    let prepared = Entry::open(&next)?;
    let Some(expected) = expected else {
        if output.is_some() {
            prepared
                .link_to(&destination)
                .map_err(|error| publish_error(target, error))?;
        }
        return Ok(Published {
            durability: sync_directory(parent).and_then(|()| stage.close()),
            retained: None,
        });
    };

    let originals = stage.path().join("original");
    fs::create_dir(&originals)?;
    let original = originals.join(name);
    let displaced = Entry::open(&original)?;
    // Sync the layout in advance so an unexpected stop leaves the original
    // discoverable next to its old parent under original/<filename>.
    sync_directory(stage.path())?;
    sync_directory(stage_root)?;
    if stage_root != parent {
        sync_directory(parent)?;
    }
    destination
        .move_to(&displaced)
        .map_err(|error| publish_error(target, error))?;

    let publication = sync_directory(&originals)
        .and_then(|()| sync_directory(parent))
        .and_then(|()| after_displace())
        .map_err(CheckpointError::Io)
        .and_then(|()| verify_displaced(target, &displaced, Some(expected)))
        .and_then(|()| {
            if output.is_some() {
                prepared
                    .link_to(&destination)
                    .map_err(|error| publish_error(target, error))
            } else {
                // A new file here was published after displacement. Leave it
                // alone and give the user the previous file's recovery path.
                verify_displaced(target, &destination, None)
            }
        });
    if let Err(error) = publication {
        if displaced
            .link_to(&destination)
            .and_then(|()| sync_directory(parent))
            .is_ok()
        {
            return Err(error);
        }
        return Err(keep_original(stage, name, target, error));
    }

    if let Err(error) = sync_directory(parent)
        .map_err(CheckpointError::Io)
        .and_then(|()| verify_displaced(target, &displaced, Some(expected)))
    {
        return Err(keep_original(stage, name, target, error));
    }
    if retain_in.is_some() {
        let kept = stage.keep();
        Ok(Published {
            durability: fs::remove_file(next).and_then(|()| sync_directory(&kept)),
            retained: Some(original),
        })
    } else {
        Ok(Published {
            durability: stage.close(),
            retained: None,
        })
    }
}

fn prepare_next(
    target: &Path,
    stage_root: &Path,
    output: Option<(&[u8], WritePolicy)>,
    sync_file: impl FnOnce(&fs::File) -> io::Result<()>,
) -> Result<(tempfile::TempDir, PathBuf), CheckpointError> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(STAGE_PREFIX);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let stage = builder.tempdir_in(stage_root)?;
    let next = stage.path().join("next");
    if let Some((bytes, mode)) = output {
        write_atomic_with(&next, bytes, mode, sync_file)?;
    } else {
        // The probe also establishes that a failed removal can be restored
        // without overwriting a new file on this filesystem.
        write_atomic_with(
            &next,
            &[],
            WritePolicy::Mode(AtomicWriteMode::Private),
            |file| file.sync_all(),
        )?;
    }
    let probe = stage.path().join("link-probe");
    fs::hard_link(&next, &probe).map_err(|error| CheckpointError::RestoreRace {
        path: target.to_owned(),
        reason: format!("无法在同一文件系统无覆盖发布文件，原路径保持原状（{error}）"),
    })?;
    fs::remove_file(probe)?;
    Ok((stage, next))
}

#[cfg(unix)]
fn safe_archive_parent(candidate: &Path, target_parent: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    if !candidate.canonicalize().is_ok_and(|path| path == candidate) || candidate.to_str().is_none()
    {
        return false;
    }
    let (Ok(state), Ok(target)) = (candidate.metadata(), target_parent.metadata()) else {
        return false;
    };
    // SAFETY: geteuid has no arguments or side effects.
    let uid = unsafe { libc::geteuid() };
    state.dev() == target.dev()
        && state.uid() == uid
        && state.mode() & 0o022 == 0
        && candidate.ancestors().all(|ancestor| {
            ancestor.symlink_metadata().is_ok_and(|metadata| {
                metadata.is_dir()
                    && (metadata.uid() == 0 || metadata.uid() == uid)
                    && (metadata.mode() & 0o022 == 0 || metadata.mode() & 0o1000 != 0)
            })
        })
}

#[cfg(not(unix))]
fn safe_archive_parent(_candidate: &Path, _target_parent: &Path) -> bool {
    // The ordinary guarded restore remains available. This platform has no
    // owner/ACL proof here for retaining a live inode outside the workspace.
    false
}

/// Locate a same-filesystem private recovery destination outside the Git worktree.
pub(in crate::checkpoint) fn archive_parent(
    workdir: &Path,
    state_dir: &Path,
    target: &Path,
) -> Option<PathBuf> {
    let target_parent = target.parent()?;
    let mut outermost = workdir;
    for ancestor in workdir.ancestors() {
        match ancestor.join(".git").symlink_metadata() {
            Ok(_) => outermost = ancestor,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
    }
    if !state_dir.starts_with(outermost) && safe_archive_parent(state_dir, target_parent) {
        return Some(state_dir.to_owned());
    }
    let candidate = outermost.parent()?;
    safe_archive_parent(candidate, target_parent).then(|| candidate.to_owned())
}

fn verify_displaced(
    target: &Path,
    observed: &Entry,
    expected: Option<&RestoredFileRevision>,
) -> Result<(), CheckpointError> {
    if matches_revision(observed, expected)? {
        Ok(())
    } else {
        Err(changed(target))
    }
}

fn matches_revision(
    entry: &Entry,
    expected: Option<&RestoredFileRevision>,
) -> Result<bool, CheckpointError> {
    let file = match entry.read() {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(expected.is_none()),
        Err(error) => return Err(error.into()),
    };
    let Some(expected) = expected else {
        return Ok(false);
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() != expected.size {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if expected
            .mode
            .is_some_and(|mode| metadata.permissions().mode() & 0o7777 != mode)
        {
            return Ok(false);
        }
    }
    let mut bytes = Vec::new();
    file.take(expected.size.saturating_add(1))
        .read_to_end(&mut bytes)?;
    Ok(sha256_hex(&bytes) == expected.sha256)
}

fn path_error(target: &Path) -> CheckpointError {
    CheckpointError::Metadata(format!("unsafe restore path: {}", target.display()))
}

fn changed(path: &Path) -> CheckpointError {
    CheckpointError::RestoreRace {
        path: path.to_owned(),
        reason: "文件在恢复期间被改动".into(),
    }
}

fn publish_error(path: &Path, error: io::Error) -> CheckpointError {
    if matches!(
        error.kind(),
        io::ErrorKind::AlreadyExists | io::ErrorKind::NotFound
    ) {
        changed(path)
    } else {
        error.into()
    }
}

fn keep_original(
    stage: tempfile::TempDir,
    name: &std::ffi::OsStr,
    target: &Path,
    error: CheckpointError,
) -> CheckpointError {
    let recovery = stage.keep().join("original").join(name);
    CheckpointError::RestoreRecovery {
        path: target.into(),
        reason: error.to_string().into_boxed_str(),
        recovery,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_save_in_the_displacement_window_never_gets_overwritten() {
        for output in [
            Some(("restored".as_bytes(), WritePolicy::Exact(0o600))),
            None,
        ] {
            let dir = tempfile::tempdir().unwrap();
            let target = dir.path().join("price.py");
            let body = b"agent bytes";
            fs::write(&target, body).unwrap();
            let expected = RestoredFileRevision {
                sha256: sha256_hex(body),
                size: body.len() as u64,
                mode: None,
            };
            let error = publish_with_hook(
                &target,
                Some(&expected),
                output,
                None,
                |file| file.sync_all(),
                || {
                    assert!(!target.exists());
                    fs::write(&target, "user saved")
                },
            )
            .unwrap_err();
            let CheckpointError::RestoreRecovery { recovery, .. } = error else {
                panic!("expected a retained recovery file: {error}");
            };
            assert_eq!(fs::read_to_string(&target).unwrap(), "user saved");
            assert_eq!(fs::read(recovery).unwrap(), body);
        }
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn rollback_preserves_both_errors_and_non_unicode_recovery_paths() {
        use crate::agent_session::{AgentSessionError, rewind::RewindError};

        #[cfg(unix)]
        let name = {
            use std::os::unix::ffi::OsStrExt;
            std::ffi::OsStr::from_bytes(b"price-\xff")
        };
        #[cfg(windows)]
        let name = {
            use std::os::windows::ffi::OsStringExt;
            std::ffi::OsString::from_wide(&[0xd800])
        };
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(name);
        let stage = tempfile::tempdir_in(dir.path()).unwrap();
        let name = target.file_name().unwrap();
        let retained = stage.path().join("original").join(name);
        let cause = changed(&target);
        let reason_text = cause.to_string();
        let rollback = keep_original(stage, name, &target, cause);
        let CheckpointError::RestoreRecovery {
            path,
            reason,
            recovery,
        } = &rollback
        else {
            panic!("expected retained original: {rollback}");
        };
        assert_eq!(path.as_ref(), target.as_path());
        assert_eq!(reason.as_ref(), reason_text);
        assert_eq!(recovery, &retained);
        let navigation = AgentSessionError::EntryNotFound { id: "turn".into() };
        let expected = format!(
            "Conversation rewind failed: {navigation}; workspace rollback failed: 无法安全恢复 {target:?}：{reason_text}。被移出的文件保存在 {retained:?}"
        );
        assert_eq!(
            RewindError::Rollback {
                navigation,
                rollback
            }
            .to_string(),
            expected
        );
    }

    #[cfg(unix)]
    #[test]
    fn replacing_a_parent_with_a_symlink_cannot_redirect_publication() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("project");
        let moved = dir.path().join("moved-project");
        let outside = dir.path().join("outside");
        fs::create_dir(&parent).unwrap();
        fs::create_dir(&outside).unwrap();
        let target = parent.join("file");
        fs::write(&target, "before").unwrap();
        fs::write(outside.join("file"), "untouched").unwrap();
        let expected = RestoredFileRevision {
            sha256: sha256_hex(b"before"),
            size: 6,
            mode: None,
        };
        let result = publish(
            &target,
            Some(&expected),
            Some((b"after", WritePolicy::Exact(0o600))),
            None,
            |file| {
                file.sync_all()?;
                fs::rename(&parent, &moved)?;
                std::os::unix::fs::symlink(&outside, &parent)
            },
        );
        assert!(result.is_err());
        assert_eq!(fs::read_to_string(moved.join("file")).unwrap(), "before");
        assert_eq!(
            fs::read_to_string(outside.join("file")).unwrap(),
            "untouched"
        );
    }
}
