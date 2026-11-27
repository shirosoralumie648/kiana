//! 用真实设置迁移生成备份，覆盖回滚、冲突和 CLI 分发。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kiana_coding_agent::cli::Output;
use kiana_coding_agent::cli::config_cli::{ConfigCommandOutcome, handle_settings_config_command};
use kiana_coding_agent::package_manager_cli::PackageCommandRuntimeOptions;
use kiana_config::settings::audit::hash_bytes;
use kiana_config::settings::layers::ConfigLayerSource;
use kiana_config::settings::versioning::{MigrationFileOutcome, RollbackError, rollback_file};
use kiana_config::settings::{ConfigPaths, SettingsManager, SettingsManagerCreateOptions};
use kiana_json::{parse, stringify};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

const ORIGINAL: &[u8] = b"{\r\n  \"theme\" : \"original\",\r\n  \"unused\" : null\r\n}";
const ORIGINAL_SHA256: &str = "8134fa38f095dd7a10ddb93d8cccfcc9c1ce5840ac82ae8c011ee1fad5bfdb30";
const EDITED: &[u8] = b"{ \"settingsVersion\": 1, \"theme\": \"edited by hand\" }\n";
const EDITED_SHA256: &str = "448b08a1ae7c5a862c2923e9664e1fa769cbcc40bac2329f040bddcbd2f2ded5";

struct Workspace {
    root: tempfile::TempDir,
    cwd: PathBuf,
    agent_dir: PathBuf,
}

impl Workspace {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().canonicalize().unwrap();
        let cwd = base.join("project");
        let agent_dir = base.join("agent");
        fs::create_dir_all(cwd.join(".kiana")).unwrap();
        fs::create_dir(&agent_dir).unwrap();
        Self {
            root,
            cwd,
            agent_dir,
        }
    }

    fn user(&self) -> PathBuf {
        self.agent_dir.join("settings.json")
    }

    fn audit(&self) -> PathBuf {
        self.agent_dir.join("audit/config.jsonl")
    }

    fn migrate(&self, path: &Path, scope: ConfigLayerSource, original: &[u8]) -> PathBuf {
        fs::write(path, original).unwrap();
        let root = self.root.path();
        let paths = ConfigPaths {
            system_dir: root.join("system"),
            managed_settings: root.join("managed.json"),
            enterprise_settings: root.join("enterprise.json"),
            user_settings: self.user(),
        };
        let manager = SettingsManager::create_with_config_paths(
            self.cwd.to_str().unwrap(),
            self.agent_dir.to_str().unwrap(),
            SettingsManagerCreateOptions {
                project_trusted: Some(true),
            },
            &paths,
        );
        let reports = manager.migrate_files(&CancellationToken::new()).unwrap();
        let [report] = reports.as_slice() else {
            panic!("expected one migration, got {reports:?}");
        };
        assert_eq!(report.scope, scope);
        assert_eq!(report.path, path);
        let MigrationFileOutcome::Migrated { backup, .. } = &report.outcome else {
            panic!("expected a migration, got {report:?}");
        };
        assert_eq!(fs::read(backup).unwrap(), original);
        backup.clone()
    }

    fn migrate_user(&self, original: &[u8]) -> PathBuf {
        self.migrate(&self.user(), ConfigLayerSource::User, original)
    }

    fn runtime(&self, output: &Output) -> PackageCommandRuntimeOptions {
        PackageCommandRuntimeOptions {
            cwd: self.cwd.to_str().unwrap().to_owned(),
            agent_dir: self.agent_dir.to_str().unwrap().to_owned(),
            extension_factories: Vec::new(),
            output: output.clone(),
        }
    }

    fn run(&self, args: &[&str], expected_exit: i32) -> (String, String) {
        let output = Output::capture();
        let outcome = handle_settings_config_command(&arguments(args), &self.runtime(&output));
        let stdout = output.captured_stdout();
        let stderr = output.captured_stderr();
        assert_eq!(
            outcome,
            ConfigCommandOutcome::Handled {
                exit_code: expected_exit,
            },
            "{args:?}: stdout={stdout:?}; stderr={stderr:?}"
        );
        (stdout, stderr)
    }

    fn audit_rows(&self) -> Vec<Value> {
        json_lines(&fs::read_to_string(self.audit()).unwrap())
    }

    fn backups(&self, scope: &str) -> Vec<Value> {
        let (stdout, stderr) = self.run(&["config", "backups", "--scope", scope], 0);
        assert!(stderr.is_empty(), "{stderr}");
        json_lines(&stdout)
    }
}

fn arguments(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

fn json_lines(raw: &str) -> Vec<Value> {
    raw.lines()
        .map(|line| {
            let row = parse(line).unwrap();
            assert_eq!(line, stringify(&row));
            row
        })
        .collect()
}

fn set_past_mtime(path: &Path) -> SystemTime {
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000_000))
        .unwrap();
    fs::metadata(path).unwrap().modified().unwrap()
}

#[test]
fn rollback_restores_exact_bytes_and_appends_audit() {
    let workspace = Workspace::new();
    let backup = workspace.migrate_user(ORIGINAL);
    let migrated = workspace.audit_rows().pop().unwrap();
    let original_hash = format!("sha256:{ORIGINAL_SHA256}");
    let migrated_hash = hash_bytes(&fs::read(workspace.user()).unwrap());
    assert!(migrated["ts"].as_str().is_some_and(|ts| !ts.is_empty()));
    assert_eq!(
        migrated,
        json!({
            "version": 1,
            "ts": migrated["ts"],
            "actor": "cli",
            "action": "migrate",
            "scope": "user",
            "file": workspace.user(),
            "key": null,
            "oldHash": original_hash,
            "newHash": migrated_hash,
            "fingerprint": migrated_hash,
            "result": "ok",
            "detail": { "fromVersion": 0, "toVersion": 1, "backup": backup },
        })
    );

    let (stdout, stderr) = workspace.run(&["config", "rollback", "--scope", "user"], 0);
    assert!(stderr.is_empty(), "{stderr}");
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    assert!(
        stdout.contains(backup.file_name().unwrap().to_str().unwrap()),
        "{stdout}"
    );
    assert_eq!(fs::read(workspace.user()).unwrap(), ORIGINAL);

    let audit = workspace.audit_rows();
    assert_eq!(audit.len(), 2);
    assert_eq!(audit[0], migrated);
    let rollback = &audit[1];
    assert!(rollback["ts"].as_str().is_some_and(|ts| !ts.is_empty()));
    assert_eq!(
        rollback,
        &json!({
            "version": 1,
            "ts": rollback["ts"],
            "actor": "cli",
            "action": "migrate",
            "scope": "user",
            "file": workspace.user(),
            "key": null,
            "oldHash": migrated["newHash"],
            "newHash": original_hash,
            "fingerprint": original_hash,
            "result": "ok",
            "detail": {
                "operation": "rollback",
                "fromVersion": 1,
                "toVersion": 0,
                "backup": backup,
                "forced": false,
            },
        })
    );
}

#[test]
fn rollback_rejects_edits_with_both_hashes() {
    let workspace = Workspace::new();
    workspace.migrate_user(ORIGINAL);
    let audit = workspace.audit_rows();
    fs::write(workspace.user(), EDITED).unwrap();

    let (stdout, stderr) = workspace.run(&["config", "rollback", "--scope", "user"], 2);
    let output = format!("{stdout}{stderr}");
    assert!(output.contains("changed since migration"), "{output}");
    let migrated_hash = audit[0]["newHash"]
        .as_str()
        .unwrap()
        .strip_prefix("sha256:")
        .unwrap();
    assert!(
        output.contains(&format!(
            "expected sha256: {migrated_hash}, actual sha256: {EDITED_SHA256}"
        )),
        "{output}"
    );
    assert_eq!(fs::read(workspace.user()).unwrap(), EDITED);
    assert_eq!(workspace.audit_rows(), audit);
    assert_eq!(workspace.backups("user").len(), 1);
}

#[test]
fn rollback_force_restores_and_saves_overwritten_bytes() {
    let workspace = Workspace::new();
    let oldest = workspace.migrate_user(br#"{"theme":"oldest"}"#);
    let older = workspace.migrate_user(br#"{"theme":"older"}"#);
    let selected = workspace.migrate_user(ORIGINAL);
    fs::write(workspace.user(), EDITED).unwrap();

    workspace.run(&["config", "rollback", "--scope", "user", "--force"], 0);
    assert_eq!(fs::read(workspace.user()).unwrap(), ORIGINAL);
    let rows = workspace.backups("user");
    assert_eq!(rows.len(), 3);
    assert!(!oldest.exists());
    assert!(older.is_file());
    assert!(selected.is_file());
    let saved = rows.iter().find(|row| row["version"] == 1).unwrap();
    assert_eq!(saved["sha256"], EDITED_SHA256);
    let saved_path = Path::new(saved["path"].as_str().unwrap());
    assert_eq!(fs::read(saved_path).unwrap(), EDITED);
    let rollback = workspace.audit_rows().pop().unwrap();
    assert_eq!(rollback["action"], "migrate");
    assert_eq!(rollback["detail"]["operation"], "rollback");
    assert_eq!(rollback["detail"]["backup"], json!(selected));
    assert_eq!(rollback["detail"]["forced"], true);
    assert_eq!(rollback["oldHash"], format!("sha256:{EDITED_SHA256}"));
    assert_eq!(rollback["newHash"], format!("sha256:{ORIGINAL_SHA256}"));
}

#[test]
fn rollback_force_appends_audit_after_corrupt_tail() {
    let workspace = Workspace::new();
    let backup = workspace.migrate_user(ORIGINAL);
    fs::write(workspace.user(), EDITED).unwrap();
    let mut before = fs::read(workspace.audit()).unwrap();
    before.extend_from_slice(b"{\"action\":\"interrupted\xff");
    fs::write(workspace.audit(), &before).unwrap();

    workspace.run(&["config", "rollback", "--scope", "user", "--force"], 0);
    assert_eq!(fs::read(workspace.user()).unwrap(), ORIGINAL);
    let audit = fs::read(workspace.audit()).unwrap();
    let appended = audit.strip_prefix(before.as_slice()).unwrap();
    let row = appended.strip_prefix(b"\n").unwrap();
    assert!(row.ends_with(b"\n"));
    let rows = json_lines(std::str::from_utf8(row).unwrap());
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["action"], "migrate");
    assert_eq!(rows[0]["detail"]["operation"], "rollback");
    assert_eq!(rows[0]["detail"]["backup"], json!(backup));
    assert_eq!(rows[0]["detail"]["forced"], true);
}

#[test]
fn rollback_already_cancelled_keeps_settings_backups_and_audit() {
    let workspace = Workspace::new();
    workspace.migrate_user(ORIGINAL);
    let user = workspace.user();
    fs::write(&user, EDITED).unwrap();
    let mtime = set_past_mtime(&user);
    let backups = workspace.backups("user");
    let audit = fs::read(workspace.audit()).unwrap();
    let cancel = CancellationToken::new();
    cancel.cancel();

    assert!(matches!(
        rollback_file(
            &user,
            &workspace.agent_dir,
            ConfigLayerSource::User,
            None,
            true,
            &cancel,
        ),
        Err(RollbackError::Cancelled)
    ));
    assert_eq!(fs::read(&user).unwrap(), EDITED);
    assert_eq!(fs::metadata(&user).unwrap().modified().unwrap(), mtime);
    assert_eq!(workspace.backups("user"), backups);
    assert_eq!(fs::read(workspace.audit()).unwrap(), audit);
}

#[test]
fn rollback_to_zero_selects_latest_matching_backup() {
    let workspace = Workspace::new();
    let older = workspace.migrate_user(br#"{"theme":"older"}"#);
    let latest = workspace.migrate_user(ORIGINAL);
    assert_ne!(older, latest);
    let migrated = fs::read(workspace.user()).unwrap();
    fs::write(workspace.user(), EDITED).unwrap();
    workspace.run(&["config", "rollback", "--scope", "user", "--force"], 0);
    fs::write(workspace.user(), migrated).unwrap();

    let (stdout, _) = workspace.run(&["config", "rollback", "--scope", "user", "--to", "0"], 0);
    assert!(
        stdout.contains(latest.file_name().unwrap().to_str().unwrap()),
        "{stdout}"
    );
    assert_eq!(fs::read(workspace.user()).unwrap(), ORIGINAL);
    assert_eq!(
        workspace.audit_rows().last().unwrap()["detail"]["backup"],
        json!(latest)
    );
}

#[test]
fn rollback_unavailable_version_lists_available_versions() {
    let workspace = Workspace::new();
    workspace.migrate_user(ORIGINAL);
    let current = fs::read(workspace.user()).unwrap();
    let (stdout, stderr) =
        workspace.run(&["config", "rollback", "--scope", "user", "--to", "9"], 3);
    let output = format!("{stdout}{stderr}").to_ascii_lowercase();
    assert!(output.contains("available versions: 0"), "{output}");
    assert_eq!(fs::read(workspace.user()).unwrap(), current);
    assert_eq!(workspace.audit_rows().len(), 1);
}

#[test]
fn rollback_rejects_auth_scope_without_touching_auth_json() {
    let workspace = Workspace::new();
    workspace.migrate_user(ORIGINAL);
    let auth = workspace.agent_dir.join("auth.json");
    let original = br#"{"fixture":{"type":"api_key","key":"fixture-only"}}"#;
    fs::write(&auth, original).unwrap();
    let mtime = set_past_mtime(&auth);

    workspace.run(&["config", "rollback", "--scope", "auth", "--force"], 3);
    workspace.run(&["config", "backups", "--scope", "auth"], 3);
    assert_eq!(fs::metadata(&auth).unwrap().modified().unwrap(), mtime);
    // 字节完全相同即可确认 SHA-256 未变，无需增加测试依赖。
    assert_eq!(fs::read(&auth).unwrap(), original);
    assert_eq!(workspace.audit_rows().len(), 1);
}

#[test]
fn rollback_backups_lists_json_lines_newest_first() {
    let workspace = Workspace::new();
    let older = workspace.migrate_user(br#"{"theme":"older"}"#);
    let newest = workspace.migrate_user(ORIGINAL);
    set_past_mtime(&newest);

    let rows = workspace.backups("user");
    assert_eq!(rows.len(), 2);
    let audit = workspace.audit_rows();
    for (row, (backup, migration)) in rows.iter().zip([(&newest, &audit[1]), (&older, &audit[0])]) {
        let sha256 = migration["oldHash"]
            .as_str()
            .unwrap()
            .strip_prefix("sha256:")
            .unwrap();
        assert_eq!(
            row,
            &json!({
                "version": 0,
                "path": backup,
                "createdAt": migration["ts"],
                "sha256": sha256,
            })
        );
    }
    workspace.run(&["config", "rollback", "--scope", "user"], 0);
    assert_eq!(fs::read(workspace.user()).unwrap(), ORIGINAL);
}

#[test]
fn rollback_requires_matching_migration_audit() {
    let workspace = Workspace::new();
    workspace.migrate_user(ORIGINAL);
    let earlier_audit = fs::read(workspace.audit()).unwrap();
    workspace.migrate_user(ORIGINAL);
    let current = fs::read(workspace.user()).unwrap();
    let audit = workspace.audit_rows();
    let expected_hash = audit[1]["newHash"]
        .as_str()
        .unwrap()
        .strip_prefix("sha256:")
        .unwrap();

    for audit in [Some(earlier_audit), None] {
        match &audit {
            Some(earlier) => fs::write(workspace.audit(), earlier).unwrap(),
            None => fs::remove_file(workspace.audit()).unwrap(),
        }
        let (stdout, stderr) = workspace.run(&["config", "rollback", "--scope", "user"], 2);
        let output = format!("{stdout}{stderr}");
        assert!(output.contains("changed since migration"), "{output}");
        assert!(output.contains(expected_hash), "{output}");
        assert_eq!(fs::read(workspace.user()).unwrap(), current);
        assert_eq!(fs::read(workspace.audit()).ok(), audit);
    }
}

#[test]
fn rollback_lists_and_restores_only_the_requested_scope() {
    let workspace = Workspace::new();
    workspace.migrate_user(br#"{"theme":"user"}"#);
    let local = workspace.cwd.join(".kiana/settings.local.json");
    let backup = workspace.migrate(&local, ConfigLayerSource::Local, ORIGINAL);
    let user = fs::read(workspace.user()).unwrap();

    assert!(workspace.backups("project").is_empty());
    workspace.run(&["config", "rollback", "--scope", "project"], 3);
    let local_backups = workspace.backups("local");
    assert_eq!(local_backups.len(), 1);
    assert_eq!(local_backups[0]["path"], json!(backup));
    workspace.run(&["config", "rollback", "--scope", "local"], 0);
    assert_eq!(fs::read(&local).unwrap(), ORIGINAL);
    assert_eq!(fs::read(workspace.user()).unwrap(), user);
    assert_eq!(workspace.audit_rows().last().unwrap()["scope"], "local");
}

#[test]
fn rollback_help_and_missing_scope_report_usage() {
    let workspace = Workspace::new();
    for subcommand in ["rollback", "backups"] {
        let (stdout, stderr) = workspace.run(&["config", subcommand, "--help"], 0);
        let usage = format!("kiana config {subcommand} --scope");
        assert!(stdout.contains(&usage), "{stdout}");
        assert!(stderr.is_empty(), "{stderr}");
        let (stdout, stderr) = workspace.run(&["config", subcommand], 3);
        assert!(format!("{stdout}{stderr}").contains(&usage));
        workspace.run(&["config", subcommand, "--scope", "other"], 3);
    }
}

#[test]
fn rollback_not_handled_for_plain_config() {
    let workspace = Workspace::new();
    let output = Output::capture();
    let runtime = workspace.runtime(&output);
    for args in [&["config"][..], &["config", "foo"]] {
        assert!(matches!(
            handle_settings_config_command(&arguments(args), &runtime),
            ConfigCommandOutcome::NotHandled
        ));
    }
    assert!(output.captured_stdout().is_empty());
    assert!(output.captured_stderr().is_empty());
}

#[test]
fn rollback_binary_dispatches_before_resource_config() {
    let workspace = Workspace::new();
    let backup = workspace.migrate_user(ORIGINAL);
    let result = Command::new(env!("CARGO_BIN_EXE_kiana"))
        .args(["config", "rollback", "--scope", "user"])
        .current_dir(&workspace.cwd)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", workspace.root.path())
        .env("KIANA_CODING_AGENT_DIR", "../agent")
        .env(
            "KIANA_PACKAGE_DIR",
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/package_root"),
        )
        .env("KIANA_OFFLINE", "1")
        .env("KIANA_SKIP_VERSION_CHECK", "1")
        .env("FORCE_COLOR", "0")
        .env("TERM", "dumb")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert_eq!(result.status.code(), Some(0), "{stderr}");
    assert!(stderr.is_empty(), "{stderr}");
    let stdout = String::from_utf8_lossy(&result.stdout);
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    assert!(
        stdout.contains(backup.file_name().unwrap().to_str().unwrap()),
        "{stdout}"
    );
    assert_eq!(fs::read(workspace.user()).unwrap(), ORIGINAL);
}
