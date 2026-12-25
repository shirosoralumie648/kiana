use crate::ops_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use kiana_session_core::work_protocol::envelope::EventEnvelope;
use ops_support::{Workspace, code, session};
use serde_json::Value;
use sha2::{Digest, Sha256};

const DATE: &str = "2026-01-01T00:00:00.000Z";
const LEGACY: &str = "host-events";
const MIGRATED: &str = "host-events-v3";
const MARKER: &str = "migration-v3.json";
const STAGING: &str = ".migration-v3-staging";

fn sha256(path: &Path) -> String {
    Sha256::digest(fs::read(path).unwrap())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn legacy_log(workspace: &Workspace, name: &str, events: &[u8]) -> PathBuf {
    let dir = workspace.agent.join(LEGACY);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    fs::write(&path, events).unwrap();
    path
}

fn migration(workspace: &Workspace, flags: &[&str]) -> Output {
    let mut args = vec!["protocol", "migrate"];
    args.extend_from_slice(flags);
    workspace.run(&args)
}

fn clean_migration(workspace: &Workspace, flags: &[&str]) -> String {
    let output = migration(workspace, flags);
    code(&output, 0);
    assert!(output.stderr.is_empty());
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn migration_dag_and_rollback_preserve_legacy_sha256() {
    let workspace = Workspace::new();
    let inputs = [
        legacy_log(
            &workspace,
            "alpha.jsonl",
            b"{\"seq\":1,\"type\":\"opened\"}\r\n{\"seq\":7,\"type\":\"updated\"}\r\n",
        ),
        legacy_log(
            &workspace,
            "beta.jsonl",
            b" {\"seq\":19,\"type\":\"closed\"} ",
        ),
    ];
    let hashes = inputs.each_ref().map(|path| sha256(path));
    let marker = workspace.agent.join(MARKER);
    let destination = workspace.agent.join(MIGRATED);

    let dry_run = clean_migration(&workspace, &["--dry-run"]);
    for input in &inputs {
        assert!(dry_run.contains(input.file_name().unwrap().to_str().unwrap()));
    }
    assert!(dry_run.contains("Would write"));
    assert!(!marker.exists());
    assert!(!destination.exists());
    assert!(!workspace.agent.join("migration-v3.lock").exists());
    assert!(!workspace.agent.join(STAGING).exists());
    assert_eq!(inputs.each_ref().map(|path| sha256(path)), hashes);

    assert_eq!(clean_migration(&workspace, &[]), "Migrated 2 event logs\n");
    let record: Value = serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
    assert_eq!(record["schema_from"], 1);
    assert_eq!(record["schema_to"], 3);
    assert_eq!(record["counts"]["files"], 2);
    assert_eq!(record["counts"]["events"], 3);
    for (index, (input, last_seq)) in inputs.iter().zip([7, 19]).enumerate() {
        let name = input.file_name().unwrap().to_str().unwrap();
        assert_eq!(record["inputs"][index]["path"], format!("{LEGACY}/{name}"));
        assert_eq!(record["inputs"][index]["sha256"], hashes[index]);
        assert_eq!(record["inputs"][index]["last_seq"], last_seq);
        let legacy: Vec<Value> = fs::read_to_string(input)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let migrated: Vec<EventEnvelope> = fs::read_to_string(destination.join(name))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(migrated.len(), legacy.len());
        for (offset, (event, original)) in migrated.iter().zip(legacy).enumerate() {
            event.validate().unwrap();
            assert_eq!(event.seq, last_seq + offset as u64 + 1);
            assert_eq!(event.event_type, "legacy.timeline");
            assert_eq!(event.payload["event"], original);
            assert_eq!(event.payload["incomplete"], true);
        }
    }

    let outputs = [
        marker,
        destination.join("alpha.jsonl"),
        destination.join("beta.jsonl"),
    ];
    let published_hashes = outputs.each_ref().map(|path| sha256(path));
    assert!(clean_migration(&workspace, &[]).contains("already migrated"));
    let rollback = clean_migration(&workspace, &["--rollback", "--dry-run"]);
    assert_eq!(rollback.matches("Would remove").count(), 4);
    assert_eq!(
        outputs.each_ref().map(|path| sha256(path)),
        published_hashes
    );
    assert_eq!(inputs.each_ref().map(|path| sha256(path)), hashes);

    assert!(clean_migration(&workspace, &["--rollback"]).contains("Rolled back"));
    assert!(!outputs[0].exists());
    assert!(!destination.exists());
    assert_eq!(inputs.each_ref().map(|path| sha256(path)), hashes);
}

#[test]
fn repair_backup_has_original_sha256_and_session_is_loadable() {
    let workspace = Workspace::new();
    let path = workspace.project_sessions().join("repair.jsonl");
    let valid = session(&path, "repair", DATE, 3);
    let mut original = valid.clone();
    original.extend_from_slice(b"not-json\n{\"incomplete\":");
    fs::write(&path, &original).unwrap();
    let original_hash = sha256(&path);
    let path_arg = path.to_str().unwrap();

    let diagnosis = workspace.run(&["sessions", "doctor", path_arg]);
    code(&diagnosis, 0);
    assert!(
        String::from_utf8(diagnosis.stdout)
            .unwrap()
            .starts_with("WARN ")
    );
    let repair = workspace.run(&["sessions", "repair", "--apply", path_arg]);
    code(&repair, 0);
    let stdout = String::from_utf8(repair.stdout).unwrap();
    assert!(stdout.contains("RemovedMalformedLines"));
    let backup = Path::new(
        stdout
            .lines()
            .find_map(|line| line.strip_prefix("Backup: "))
            .unwrap(),
    );
    assert_eq!(backup.parent(), path.parent());
    assert!(
        backup
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .contains(".bak-")
    );
    assert_eq!(sha256(backup), original_hash);
    assert_eq!(fs::read(backup).unwrap(), original);
    assert_eq!(fs::read(&path).unwrap(), valid);

    let verified = workspace.run(&["sessions", "doctor", path_arg]);
    code(&verified, 0);
    let stdout = String::from_utf8(verified.stdout).unwrap();
    assert!(stdout.starts_with("OK "));
    assert!(
        stdout.contains("1 loadable, 0 with malformed lines, 0 invalid, 0 empty, 0 unreadable")
    );
}

#[test]
fn migration_discards_interrupted_staging() {
    let workspace = Workspace::new();
    let source = legacy_log(&workspace, "session.jsonl", b"{\"seq\":5}\n");
    let source_hash = sha256(&source);
    let staging = workspace.agent.join(STAGING);
    let staged_logs = staging.join(MIGRATED);
    fs::create_dir_all(&staged_logs).unwrap();
    fs::write(staging.join(MARKER), b"{\"interrupted\":").unwrap();
    fs::write(staged_logs.join("session.jsonl"), b"{").unwrap();
    fs::write(staged_logs.join("orphan.jsonl"), b"{").unwrap();

    assert_eq!(clean_migration(&workspace, &[]), "Migrated 1 event logs\n");
    assert!(!staging.exists());
    let published = workspace.agent.join(MIGRATED);
    assert_eq!(fs::read_dir(&published).unwrap().count(), 1);
    let event: EventEnvelope =
        serde_json::from_slice(&fs::read(published.join("session.jsonl")).unwrap()).unwrap();
    event.validate().unwrap();
    assert_eq!(event.seq, 6);
    assert_eq!(event.payload["event"]["seq"], 5);
    assert_eq!(sha256(&source), source_hash);
    assert!(clean_migration(&workspace, &[]).contains("already migrated"));
}

#[test]
fn migration_fails_closed_on_corrupt_and_tampered_inputs() {
    let workspace = Workspace::new();
    let legacy = legacy_log(&workspace, "session.jsonl", b"{\"seq\":5}\n{");
    let marker = workspace.agent.join(MARKER);
    let destination = workspace.agent.join(MIGRATED);
    let corrupt_hash = sha256(&legacy);
    let rejected = migration(&workspace, &[]);
    code(&rejected, 1);
    assert!(
        String::from_utf8(rejected.stderr)
            .unwrap()
            .contains("session.jsonl:2:")
    );
    assert_eq!(sha256(&legacy), corrupt_hash);
    assert!(!destination.exists());
    assert!(!marker.exists());
    assert!(!workspace.agent.join(STAGING).exists());

    fs::write(&legacy, b"{\"seq\":5}\n").unwrap();
    clean_migration(&workspace, &[]);
    let output = destination.join("session.jsonl");
    let original = [sha256(&marker), sha256(&output)];
    fs::write(&legacy, b"{\"seq\":5,\"tampered\":true}\n").unwrap();
    let tampered = sha256(&legacy);

    let retry = migration(&workspace, &[]);
    code(&retry, 1);
    assert!(retry.stdout.is_empty());
    assert!(
        String::from_utf8(retry.stderr)
            .unwrap()
            .contains("differ from migration-v3.json")
    );
    assert_eq!([sha256(&marker), sha256(&output)], original);
    assert_eq!(fs::read_dir(destination).unwrap().count(), 1);
    assert_eq!(sha256(&legacy), tampered);
}

#[cfg(unix)]
#[test]
fn sigkill_during_apply_preserves_every_session_and_releases_maintenance_lock() {
    use std::io::{BufRead, BufReader};
    use std::os::unix::process::ExitStatusExt;
    use std::process::Stdio;
    use std::sync::mpsc;
    use std::time::Duration;

    use filetime::{FileTime, set_file_mtime};
    use kiana_core::file_lock::FileLock;

    let workspace = Workspace::new();
    let root = workspace.agent.join("sessions");
    let group = workspace.project_sessions();
    let maintenance_lock = root.join(".maintenance.lock");
    fs::write(
        workspace.agent.join("settings.json"),
        r#"{"sessionRetention":{"cleanupPeriodDays":1,"trashFirst":true}}"#,
    )
    .unwrap();

    // Leave stdout unread after the first move. The batch exceeds the pipe capacity, so
    // the child cannot finish and release the lock before the test sends SIGKILL.
    let sessions: Vec<_> = (0..768)
        .map(|index| {
            let name = format!("session-{index:04}-{}.jsonl", "x".repeat(150));
            let path = group.join(name);
            session(&path, &format!("s-{index}"), DATE, 3);
            set_file_mtime(&path, FileTime::from_unix_time(1_000, 0)).unwrap();
            let hash = sha256(&path);
            (path, hash)
        })
        .collect();
    let mut child = workspace
        .command()
        .args(["sessions", "purge", "--apply"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let (send, receive) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut line = String::new();
        let _ = send.send(stdout.read_line(&mut line).map(|_| line));
        stdout
    });

    let progress = receive.recv_timeout(Duration::from_secs(10));
    let lock_while_running = FileLock::try_acquire_exclusive(&maintenance_lock);
    let killed = child.kill();
    let status = child.wait().unwrap();
    drop(reader.join().unwrap());
    assert!(progress.unwrap().unwrap().starts_with("Moved "));
    assert!(lock_while_running.unwrap().is_none());
    killed.unwrap();
    assert_eq!(status.signal(), Some(libc::SIGKILL));
    drop(
        FileLock::try_acquire_exclusive(&maintenance_lock)
            .unwrap()
            .expect("released lock"),
    );

    let archived = |path: &Path| {
        fs::read_dir(root.join(".trash"))
            .unwrap()
            .map(|run| run.unwrap().path().join(path.strip_prefix(&root).unwrap()))
            .filter(|candidate| candidate.exists())
            .collect::<Vec<_>>()
    };
    let remaining = sessions.iter().filter(|(path, _)| path.exists()).count();
    assert!(remaining > 0 && remaining < sessions.len());
    for (path, hash) in &sessions {
        let copies = archived(path);
        assert_eq!(copies.len() + usize::from(path.exists()), 1);
        assert_eq!(sha256(copies.first().unwrap_or(path)), *hash);
    }

    let retry = workspace.run(&["sessions", "purge", "--apply"]);
    code(&retry, 0);
    assert!(retry.stderr.is_empty());
    assert!(
        String::from_utf8(retry.stdout)
            .unwrap()
            .contains(&format!("{remaining} removed"))
    );
    for (path, hash) in sessions {
        assert!(!path.exists());
        let copies = archived(&path);
        assert_eq!(copies.len(), 1);
        assert_eq!(sha256(&copies[0]), hash);
    }
}
