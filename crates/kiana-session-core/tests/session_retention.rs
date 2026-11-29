use std::collections::HashSet;
use std::fs::{self, File, FileTimes};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use kiana_core::file_lock::FileLock;
use kiana_session_core::session_maintenance::{
    MaintenanceError, RetentionPlan, apply_session_retention, apply_session_retention_with_cancel,
    plan_session_retention, plan_session_retention_with_cancel, restore_session_retention,
};
use kiana_session_core::session_retention::{SessionRetentionSettings, parse_session_retention};
use kiana_session_core::session_writer_lease::SessionWriterLease;
use serde_json::json;
use tokio_util::sync::CancellationToken;

const DAY_MS: i64 = 86_400_000;
const NOW: i64 = 50 * DAY_MS;

fn session(
    root: &Path,
    relative: &str,
    id: &str,
    day: u64,
    extra: &[serde_json::Value],
) -> PathBuf {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut lines = vec![json!({"type": "session", "id": id})];
    lines.extend_from_slice(extra);
    let mut content = lines
        .iter()
        .map(kiana_json::js_object::stringify)
        .collect::<Vec<_>>()
        .join("\n");
    content.push('\n');
    fs::write(&path, content).unwrap();
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(day * 86_400)))
        .unwrap();
    path
}

fn plan(root: &Path, settings: &SessionRetentionSettings) -> RetentionPlan {
    plan_session_retention(root, settings, NOW, &HashSet::new()).unwrap()
}

fn apply_settings() -> SessionRetentionSettings {
    SessionRetentionSettings {
        dry_run: false,
        ..Default::default()
    }
}

#[test]
fn settings_defaults_partial_and_disabled() {
    assert_eq!(
        parse_session_retention(&json!({})).unwrap(),
        SessionRetentionSettings {
            cleanup_period_days: 30,
            max_sessions_per_project: 500,
            dry_run: true,
            trash_first: true,
            keep_named: vec![],
        }
    );
    let settings =
        parse_session_retention(&json!({"cleanupPeriodDays": 0, "keepNamed": ["keep"]})).unwrap();
    assert_eq!(settings.cleanup_period_days, 0);
    assert_eq!(settings.max_sessions_per_project, 500);
    assert_eq!(settings.keep_named, ["keep"]);
    let temp = tempfile::tempdir().unwrap();
    session(temp.path(), "old.jsonl", "old", 0, &[]);
    let plan = plan(temp.path(), &settings);
    assert!(plan.disabled);
    assert!(plan.candidates.is_empty());
}

#[test]
fn settings_reject_invalid_fields() {
    for value in [json!(null), json!([]), json!(""), json!(true), json!(1)] {
        assert!(
            parse_session_retention(&value)
                .unwrap_err()
                .to_string()
                .contains("sessionRetention")
        );
    }
    for (field, value) in [
        ("unexpected", json!(1)),
        ("cleanupPeriodDays", json!(-1)),
        ("cleanupPeriodDays", json!(30.0)),
        ("cleanupPeriodDays", json!("30")),
        ("cleanupPeriodDays", json!(4_294_967_296_u64)),
        ("maxSessionsPerProject", json!(true)),
        ("maxSessionsPerProject", json!(0)),
        ("maxSessionsPerProject", json!(4_294_967_296_u64)),
        ("keepNamed", json!("keep")),
        ("keepNamed", json!(["keep", 1])),
        ("dryRun", json!(0)),
        ("trashFirst", json!("false")),
    ] {
        let error = parse_session_retention(&json!({(field): value})).unwrap_err();
        assert!(error.to_string().contains(field), "{error}");
    }
    assert!(parse_session_retention(&json!({"maxSessionsPerProject": u32::MAX})).is_ok());
}

#[test]
fn retention_plans_by_age_and_project_cap_and_protects_names() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    session(root, "p/active.jsonl", "active", 0, &[]);
    session(root, "p/id.jsonl", "exact", 0, &[]);
    session(
        root,
        "p/title.jsonl",
        "title",
        0,
        &[json!({"type": "session_info", "name": "Keep this"})],
    );
    session(
        root,
        "p/label.jsonl",
        "label",
        0,
        &[json!({"type": "label", "targetId": "message", "label": "Keep label"})],
    );
    session(
        root,
        "p/renamed.jsonl",
        "renamed",
        2,
        &[
            json!({"type": "session_info", "name": "Keep old title"}),
            json!({"type": "session_info", "name": ""}),
        ],
    );
    session(root, "p/overflow.jsonl", "overflow", 40, &[]);
    session(root, "p/new.jsonl", "new", 41, &[]);
    session(root, "q/sole.jsonl", "sole", 41, &[]);
    session(root, "expired.jsonl", "expired", 1, &[]);
    session(root, ".trash/interrupted/ignored.jsonl", "ignored", 0, &[]);
    fs::create_dir(root.join("fake.jsonl")).unwrap();
    let settings = SessionRetentionSettings {
        max_sessions_per_project: 1,
        keep_named: vec!["Keep".into(), "exact".into()],
        ..Default::default()
    };
    let active = HashSet::from([String::from("active")]);
    let plan = plan_session_retention(root, &settings, NOW, &active).unwrap();
    let ids: Vec<_> = plan
        .candidates
        .iter()
        .map(|candidate| candidate.session_id.as_str())
        .collect();
    assert_eq!(ids, ["expired", "renamed", "overflow"]);
    assert!(!root.join(".maintenance.lock").exists());
    assert!(
        plan_session_retention(root.join("missing"), &settings, NOW, &active)
            .unwrap()
            .candidates
            .is_empty()
    );
}

#[test]
fn dry_run_does_not_create_locks_or_change_mtimes() {
    let temp = tempfile::tempdir().unwrap();
    let path = session(temp.path(), "old.jsonl", "old", 0, &[]);
    let before = fs::metadata(&path).unwrap().modified().unwrap();
    let settings = SessionRetentionSettings::default();
    let result =
        apply_session_retention(temp.path(), &plan(temp.path(), &settings), &settings).unwrap();
    assert_eq!((result.planned, result.removed), (1, 0));
    assert_eq!(fs::metadata(path).unwrap().modified().unwrap(), before);
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
}

#[test]
fn maintenance_and_writer_locks_are_non_blocking() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let path = session(root, "old.jsonl", "old", 0, &[]);
    let settings = apply_settings();
    let plan = plan(root, &settings);
    let maintenance = FileLock::try_acquire_exclusive(root.join(".maintenance.lock"))
        .unwrap()
        .unwrap();
    assert!(matches!(
        apply_session_retention(root, &plan, &settings),
        Err(MaintenanceError::Busy(_))
    ));
    assert_eq!(fs::read_dir(root).unwrap().count(), 2);
    drop(maintenance);
    let writer = SessionWriterLease::acquire(&path).unwrap();
    let result = apply_session_retention(root, &plan, &settings).unwrap();
    assert_eq!((result.skipped_busy, result.removed), (1, 0));
    assert!(path.exists());
    assert!(!root.join(".trash").exists());
    drop(writer);
    assert_eq!(
        apply_session_retention(root, &plan, &settings)
            .unwrap()
            .removed,
        1
    );
}

#[test]
fn trash_manifest_restore_and_repeat_apply() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let source = session(root, "p/old.jsonl", "old", 0, &[]);
    let bytes = fs::read(&source).unwrap();
    let settings = apply_settings();
    let original_plan = plan(root, &settings);
    let result = apply_session_retention(root, &original_plan, &settings).unwrap();
    let run = result.trash_run_dir.unwrap();
    let run_id = run.file_name().unwrap().to_str().unwrap();
    assert_eq!(result.removed, 1);
    assert!(!source.exists());
    assert_eq!(fs::read(run.join("p/old.jsonl")).unwrap(), bytes);
    let manifest = run.join("manifest.json");
    let json = fs::read_to_string(&manifest).unwrap();
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(value["files"][0]["path"], "p/old.jsonl");
    assert_eq!(json, kiana_json::js_object::stringify(&value));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(manifest).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert!(plan(root, &settings).candidates.is_empty());
    assert_eq!(
        apply_session_retention(root, &original_plan, &settings)
            .unwrap()
            .removed,
        0
    );
    assert_eq!(restore_session_retention(root, run_id).unwrap(), 1);
    assert_eq!(restore_session_retention(root, run_id).unwrap(), 0);
    assert_eq!(fs::read(source).unwrap(), bytes);
}

#[test]
fn retention_apply_rolls_back_on_trash_collision() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let older = session(root, "older.jsonl", "older", 0, &[]);
    let newer = session(root, "newer.jsonl", "newer", 1, &[]);
    let bytes = fs::read(&older).unwrap();
    let settings = apply_settings();
    let result =
        apply_session_retention_with_cancel(root, &plan(root, &settings), &settings, || {
            if !older.exists() {
                let run = fs::read_dir(root.join(".trash"))
                    .unwrap()
                    .next()
                    .unwrap()
                    .unwrap()
                    .path();
                fs::write(run.join("newer.jsonl"), "conflicting destination").unwrap();
            }
            false
        });
    assert!(
        matches!(result, Err(MaintenanceError::Io { source, .. }) if source.kind() == io::ErrorKind::AlreadyExists)
    );
    assert_eq!(fs::read(older).unwrap(), bytes);
    assert!(newer.exists());
}

#[test]
fn cancellation_retains_completed_move() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let older = session(root, "older.jsonl", "older", 0, &[]);
    let newer = session(root, "newer.jsonl", "newer", 1, &[]);
    let settings = apply_settings();
    let token = CancellationToken::new();
    let result =
        apply_session_retention_with_cancel(root, &plan(root, &settings), &settings, || {
            if !older.exists() {
                token.cancel();
            }
            token.is_cancelled()
        })
        .unwrap();
    assert!(result.cancelled);
    assert_eq!(result.removed, 1);
    assert!(result.trash_run_dir.unwrap().join("older.jsonl").is_file());
    assert!(newer.exists());
    assert!(matches!(
        plan_session_retention_with_cancel(root, &settings, NOW, &HashSet::new(), || token
            .is_cancelled()),
        Err(MaintenanceError::Cancelled)
    ));
}

#[test]
fn changed_file_is_skipped_and_direct_mode_unlinks() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let stale = session(root, "stale.jsonl", "stale", 0, &[]);
    let direct = session(root, "direct.jsonl", "direct", 0, &[]);
    let settings = SessionRetentionSettings {
        trash_first: false,
        ..apply_settings()
    };
    let plan = plan(root, &settings);
    fs::write(&stale, "updated").unwrap();
    let result = apply_session_retention(root, &plan, &settings).unwrap();
    assert_eq!((result.skipped_changed, result.removed), (1, 1));
    assert_eq!(fs::read_to_string(stale).unwrap(), "updated");
    assert!(!direct.exists());
    assert!(!root.join(".trash").exists());
}

#[cfg(unix)]
#[test]
fn retention_rejects_symlinks_in_sources_locks_and_trash() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let root = temp.path();
    let source = session(root, "p/old.jsonl", "old", 0, &[]);
    let target = session(outside.path(), "target.jsonl", "target", 0, &[]);
    symlink(&target, root.join("link.jsonl")).unwrap();
    symlink(outside.path(), root.join("linked-project")).unwrap();
    let settings = apply_settings();
    let plan = plan(root, &settings);
    assert_eq!(plan.candidates.len(), 1);
    for inside in [
        root.join(".maintenance.lock"),
        root.join("p/.old.jsonl.lock"),
        root.join(".trash"),
    ] {
        symlink(&target, &inside).unwrap();
        assert!(matches!(
            apply_session_retention(root, &plan, &settings),
            Err(MaintenanceError::UnsafePath(_))
        ));
        assert!(source.is_file());
        fs::remove_file(inside).unwrap();
    }
    fs::rename(root.join("p"), root.join("original")).unwrap();
    symlink(outside.path(), root.join("p")).unwrap();
    assert!(matches!(
        apply_session_retention(root, &plan, &settings),
        Err(MaintenanceError::UnsafePath(_))
    ));
    assert!(!outside.path().join(".old.jsonl.lock").exists());
    assert!(target.is_file());
}
