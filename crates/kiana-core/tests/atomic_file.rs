#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::io;
use std::path::Path;

use kiana_core::atomic_file::{
    AtomicWriteMode, WritePhase, WritePolicy, replace_atomic, replace_atomic_with, write_atomic,
    write_atomic_with,
};
use tempfile::tempdir;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

#[cfg(unix)]
fn mode_of(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

fn temp_entries(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".tmp."))
        .collect()
}

#[test]
fn write_atomic_replaces_content_and_leaves_no_temp_files() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("state.json");
    fs::write(&path, b"old").unwrap();

    write_atomic(&path, b"new", AtomicWriteMode::ProjectShared).unwrap();

    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert!(temp_entries(dir.path()).is_empty());
}

#[cfg(unix)]
#[test]
fn write_atomic_creates_new_files_with_mode_policy() {
    let dir = tempdir().unwrap();

    let private = dir.path().join("private");
    write_atomic(&private, b"a", AtomicWriteMode::Private).unwrap();
    assert_eq!(mode_of(&private), 0o600);

    let shared = dir.path().join("shared");
    write_atomic(&shared, b"a", AtomicWriteMode::ProjectShared).unwrap();
    assert_eq!(mode_of(&shared), 0o644);

    let preserve_private = dir.path().join("preserve-private");
    write_atomic(&preserve_private, b"a", AtomicWriteMode::PreserveOrPrivate).unwrap();
    assert_eq!(mode_of(&preserve_private), 0o600);

    let script = dir.path().join("script.sh");
    write_atomic_with(
        &script,
        b"#!/bin/sh\n",
        WritePolicy::PreserveOr(0o755),
        |file| file.sync_all(),
    )
    .unwrap();
    assert_eq!(mode_of(&script), 0o755);

    let exact = dir.path().join("exact");
    write_atomic_with(&exact, b"a", WritePolicy::Exact(0o640), |file| {
        file.sync_all()
    })
    .unwrap();
    assert_eq!(mode_of(&exact), 0o640);
    assert!(temp_entries(dir.path()).is_empty());
}

#[cfg(unix)]
#[test]
fn write_atomic_applies_existing_target_permissions_by_policy() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("run.sh");

    let seed = |mode: u32| {
        fs::write(&path, b"old").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    };

    for mode in [
        AtomicWriteMode::ProjectShared,
        AtomicWriteMode::PreserveOrPrivate,
    ] {
        seed(0o755);
        write_atomic(&path, b"new", mode).unwrap();
        assert_eq!(mode_of(&path), 0o755);
    }

    seed(0o700);
    write_atomic_with(&path, b"new", WritePolicy::PreserveOr(0o600), |file| {
        file.sync_all()
    })
    .unwrap();
    assert_eq!(mode_of(&path), 0o700);

    seed(0o755);
    write_atomic(&path, b"new", AtomicWriteMode::Private).unwrap();
    assert_eq!(mode_of(&path), 0o600);

    seed(0o755);
    write_atomic_with(&path, b"new", WritePolicy::Exact(0o640), |file| {
        file.sync_all()
    })
    .unwrap();
    assert_eq!(mode_of(&path), 0o640);
    assert!(temp_entries(dir.path()).is_empty());
}

#[cfg(unix)]
#[test]
fn write_atomic_rejects_symlink_targets_and_symlink_parents() {
    use std::os::unix::fs::symlink;

    let dir = tempdir().unwrap();
    let outside = dir.path().join("outside.txt");
    fs::write(&outside, b"outside").unwrap();
    let link = dir.path().join("link.txt");
    symlink(&outside, &link).unwrap();

    let error = write_atomic(&link, b"new", AtomicWriteMode::ProjectShared).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(fs::read(&outside).unwrap(), b"outside");
    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    assert!(temp_entries(dir.path()).is_empty());

    let outside_dir = dir.path().join("outside-dir");
    fs::create_dir(&outside_dir).unwrap();
    let link_dir = dir.path().join("link-dir");
    symlink(&outside_dir, &link_dir).unwrap();
    let target = link_dir.join("file.txt");

    assert!(write_atomic(&target, b"new", AtomicWriteMode::ProjectShared).is_err());
    assert!(!outside_dir.join("file.txt").exists());
    assert!(temp_entries(&outside_dir).is_empty());
    assert!(temp_entries(dir.path()).is_empty());
}

#[test]
fn write_atomic_rejects_non_regular_target() {
    let dir = tempdir().unwrap();
    let target = dir.path().join("directory");
    fs::create_dir(&target).unwrap();

    let error = write_atomic(&target, b"new", AtomicWriteMode::ProjectShared).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert!(target.is_dir());
    assert!(temp_entries(dir.path()).is_empty());
}

#[test]
fn write_atomic_keeps_existing_file_when_sync_fails() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("state.json");
    fs::write(&path, b"old").unwrap();

    let error = write_atomic_with(
        &path,
        b"new",
        WritePolicy::Mode(AtomicWriteMode::ProjectShared),
        |_| Err(io::Error::other("injected fsync failure")),
    )
    .unwrap_err();

    assert!(error.to_string().contains("injected fsync failure"));
    assert_eq!(fs::read(&path).unwrap(), b"old");
    assert!(temp_entries(dir.path()).is_empty());
}

#[test]
fn write_atomic_leaves_no_file_or_temp_when_sync_fails_for_new_target() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("new.json");

    let error = write_atomic_with(
        &path,
        b"new",
        WritePolicy::Mode(AtomicWriteMode::ProjectShared),
        |_| Err(io::Error::other("injected fsync failure")),
    )
    .unwrap_err();

    assert!(error.to_string().contains("injected fsync failure"));
    assert!(!path.exists());
    assert!(temp_entries(dir.path()).is_empty());
}

#[test]
fn write_atomic_with_hands_written_file_to_sync_callback() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("state.json");

    let length = std::cell::Cell::new(None);
    write_atomic_with(
        &path,
        b"payload",
        WritePolicy::Mode(AtomicWriteMode::Private),
        |file| {
            length.set(Some(file.metadata()?.len()));
            Ok(())
        },
    )
    .unwrap();

    assert_eq!(length.get(), Some(7));
    assert_eq!(fs::read(&path).unwrap(), b"payload");
}

#[test]
fn write_atomic_does_not_touch_other_temp_files() {
    let dir = tempdir().unwrap();
    let foreign = dir.path().join(".tmp.foreign");
    fs::write(&foreign, b"other process").unwrap();
    let path = dir.path().join("state.json");

    write_atomic(&path, b"new", AtomicWriteMode::ProjectShared).unwrap();

    assert_eq!(fs::read(&foreign).unwrap(), b"other process");
    assert_eq!(temp_entries(dir.path()), vec![".tmp.foreign".to_string()]);
}

#[derive(Debug, PartialEq)]
enum StepError {
    Open,
    Write,
    Before,
}

#[test]
fn replace_atomic_maps_open_and_write_phases() {
    let dir = tempdir().unwrap();
    let missing_parent = dir.path().join("missing").join("state.json");
    let error = replace_atomic(
        &missing_parent,
        b"new",
        AtomicWriteMode::ProjectShared,
        || Ok(()),
        |phase, _error| match phase {
            WritePhase::Open => StepError::Open,
            WritePhase::Write => StepError::Write,
        },
    )
    .unwrap_err();
    assert_eq!(error, StepError::Open);

    let path = dir.path().join("state.json");
    fs::write(&path, b"old").unwrap();
    let error = replace_atomic(
        &path,
        b"new",
        AtomicWriteMode::ProjectShared,
        || {
            fs::remove_file(&path).unwrap();
            fs::create_dir(&path).unwrap();
            Ok(())
        },
        |phase, _error| match phase {
            WritePhase::Open => StepError::Open,
            WritePhase::Write => StepError::Write,
        },
    )
    .unwrap_err();
    assert_eq!(error, StepError::Write);
    assert!(path.is_dir());
    assert!(temp_entries(dir.path()).is_empty());
}

#[test]
fn replace_atomic_runs_before_rename_after_writing_temp_file() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("state.json");
    fs::write(&path, b"old").unwrap();

    let saw_old_target = std::cell::Cell::new(false);
    let result = replace_atomic(
        &path,
        b"new",
        AtomicWriteMode::ProjectShared,
        || {
            saw_old_target.set(fs::read(&path).unwrap() == b"old");
            Ok(())
        },
        |phase, _error| match phase {
            WritePhase::Open => StepError::Open,
            WritePhase::Write => StepError::Write,
        },
    );
    assert!(saw_old_target.get());
    assert_eq!(fs::read(&path).unwrap(), b"new");
    result.unwrap().unwrap();
    assert!(temp_entries(dir.path()).is_empty());

    let error = replace_atomic(
        &path,
        b"newer",
        AtomicWriteMode::ProjectShared,
        || Err(StepError::Before),
        |phase, _error| match phase {
            WritePhase::Open => StepError::Open,
            WritePhase::Write => StepError::Write,
        },
    )
    .unwrap_err();
    assert_eq!(error, StepError::Before);
    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert!(temp_entries(dir.path()).is_empty());
}

#[test]
fn replace_atomic_with_maps_sync_failure_to_write_phase() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("state.json");
    fs::write(&path, b"old").unwrap();

    let error = replace_atomic_with(
        &path,
        b"new",
        WritePolicy::Mode(AtomicWriteMode::ProjectShared),
        || Ok::<(), StepError>(()),
        |phase, _error| match phase {
            WritePhase::Open => StepError::Open,
            WritePhase::Write => StepError::Write,
        },
        |_| Err(io::Error::other("injected fsync failure")),
    )
    .unwrap_err();

    assert_eq!(error, StepError::Write);
    assert_eq!(fs::read(&path).unwrap(), b"old");
    assert!(temp_entries(dir.path()).is_empty());
}
