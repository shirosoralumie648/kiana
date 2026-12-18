use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use kiana_config::settings::integrations::GitWorktreeSettings;
use kiana_config::trust::manager::ProjectTrustStore;
use kiana_session::integrations::git::{GitError, GitOutput, GitRunner, SystemGitRunner};
use kiana_session::integrations::worktree::{
    CreateWorktreeOptions, ManagedWorktrees, SweepOptions, SweepReason, inherit_project_trust,
};
use kiana_session::subagent::result::{sha256_hex, sha256_json};
use kiana_session::subagent::work::{
    WorkEvidence, WorkRequest, WorkResult, WorkStore, WorkTerminal,
};
use kiana_session::subagent::work_store::{DurableWorkStore, WorkLifecycle, WorkRecord};
use kiana_session::work_ops::{
    AUDIT_SCAN_LIMIT, CheckExitCode, canonical_lexical_json, check_work, export_work_audit,
    list_work_projections, show_work_projection, verify_work_audit_bundle,
    write_audit_bundle_atomic,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

const SESSION: &str = "offline-fixture";

fn request(id: i64, criteria: &[&str]) -> WorkRequest {
    serde_json::from_value(json!({
        "protocol": kiana_session::subagent::work::WORK_PROTOCOL_VERSION,
        "workId": id, "runId": format!("run-{id}"), "profile": "general-purpose",
        "prompt": "Build the sample", "mode": "task", "approval": "headless",
        "recovery": "fail", "acceptancePolicy": "report_only",
        "acceptanceCriteria": criteria, "depth": 1,
    }))
    .unwrap()
}

async fn add_work(
    store: &DurableWorkStore,
    id: i64,
    criteria: &[&str],
    terminal: bool,
    evidence: Vec<WorkEvidence>,
) {
    let request = request(id, criteria);
    store
        .begin(WorkRecord::new(
            request.clone(),
            SESSION,
            None,
            None,
            id as u64,
        ))
        .await
        .unwrap();
    if terminal {
        let mut result = WorkResult::failure(&request, "unused", id as u64, 100);
        result.terminal = WorkTerminal::Success { output: None };
        result.evidence = evidence;
        store.finish(SESSION, &result).await.unwrap();
    }
}

fn receipt() -> WorkEvidence {
    let args = json!({"command": "cargo test"});
    let output = json!({"content": [{"type":"text", "text": "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s"}]});
    WorkEvidence {
        seq: 1,
        tool: "bash".into(),
        tool_call_id: Some("test-bash".into()),
        args_sha256: sha256_json(&args),
        output_sha256: sha256_json(&output),
        arguments: Some(args),
        output: Some(output),
        args_artifact: None,
        output_artifact: None,
        status: "succeeded".into(),
        host_builtin: Some(true),
        signed_receipt: None,
    }
}

fn files(path: &Path) -> Vec<(PathBuf, Vec<u8>, std::time::SystemTime)> {
    let mut result = Vec::new();
    for entry in fs::read_dir(path).unwrap() {
        let path = entry.unwrap().path();
        let metadata = path.metadata().unwrap();
        if metadata.is_dir() {
            result.extend(files(&path));
        } else {
            result.push((
                path.clone(),
                fs::read(path).unwrap(),
                metadata.modified().unwrap(),
            ));
        }
    }
    result.sort_by(|left, right| left.0.cmp(&right.0));
    result
}

#[tokio::test]
async fn projections_and_checks_are_offline_and_read_only() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let ledger = tempfile::tempdir().unwrap();
            let workspace = tempfile::tempdir().unwrap();
            fs::write(workspace.path().join("out.txt"), "done").unwrap();
            let writer = DurableWorkStore::new(ledger.path());
            add_work(&writer, 1, &["file:out.txt"], true, vec![]).await;
            add_work(&writer, 2, &["file:missing"], true, vec![]).await;
            add_work(&writer, 3, &["file:../escape"], true, vec![]).await;
            add_work(
                &writer,
                4,
                &["tests_passed:cargo test"],
                true,
                vec![receipt()],
            )
            .await;
            add_work(&writer, 5, &["tests_passed:cargo test"], true, vec![]).await;
            let mut corrupt = receipt();
            corrupt.output_sha256 = "a".repeat(64);
            add_work(
                &writer,
                6,
                &["tests_passed:cargo test"],
                true,
                vec![corrupt],
            )
            .await;
            add_work(&writer, 7, &["file:out.txt"], false, vec![]).await;
            add_work(&writer, 8, &["file:out.txt"], true, vec![]).await;
            writer
                .set_work_state(
                    SESSION,
                    request(8, &[]).work_id,
                    &[],
                    WorkLifecycle::NeedsManualReconciliation,
                )
                .await
                .unwrap();

            #[cfg(unix)]
            {
                let live = list_work_projections(&writer, SESSION).await.unwrap_err();
                assert!(live.to_string().contains("live process"));
                let outside = tempfile::NamedTempFile::new().unwrap();
                std::os::unix::fs::symlink(outside.path(), workspace.path().join("link")).unwrap();
                add_work(&writer, 9, &["file:link"], true, vec![]).await;
            }
            drop(writer);

            let before = files(ledger.path());
            let store = DurableWorkStore::new(ledger.path());
            let list = json!(list_work_projections(&store, SESSION).await.unwrap());
            assert_eq!(list["schemaVersion"], 1);
            assert_eq!(list["works"][0]["workId"], 1);
            assert_eq!(list["works"][0]["runCount"], 1);
            assert_eq!(list["works"][0]["activeRunId"], Value::Null);
            assert_eq!(list["works"][6]["activeRunId"], "run-7");
            let uid = list["works"][0]["workUid"].as_str().unwrap();
            let shown = json!(show_work_projection(&store, SESSION, uid).await.unwrap());
            assert_eq!(shown["schemaVersion"], 1);
            assert_eq!(shown["workId"], 1);
            assert_eq!(shown["runs"][0]["terminal"], true);
            assert_eq!(shown["acceptance"], json!(["file:out.txt"]));

            for (id, exit, reason) in [
                ("1", CheckExitCode::Verified, None),
                ("2", CheckExitCode::VerificationFailed, Some("file_missing")),
                (
                    "3",
                    CheckExitCode::Unverifiable,
                    Some("path_outside_workdir"),
                ),
                (
                    "4",
                    CheckExitCode::Unverifiable,
                    Some("test_evidence_unverifiable"),
                ),
                (
                    "5",
                    CheckExitCode::Unverifiable,
                    Some("test_evidence_unverifiable"),
                ),
                (
                    "6",
                    CheckExitCode::Unverifiable,
                    Some("test_evidence_unverifiable"),
                ),
                ("7", CheckExitCode::Unverifiable, Some("not_terminal")),
                (
                    "8",
                    CheckExitCode::Unverifiable,
                    Some("needs_manual_reconciliation"),
                ),
                #[cfg(unix)]
                (
                    "9",
                    CheckExitCode::Unverifiable,
                    Some("path_outside_workdir"),
                ),
                ("70", CheckExitCode::NotFound, Some("not_found")),
            ] {
                let report = check_work(&store, SESSION, id, Some(workspace.path())).await;
                assert_eq!(report.exit_code, exit as u8, "{id}: {}", report.to_json());
                if let Some(reason) = reason {
                    assert_eq!(report.failures[0]["code"], reason);
                }
            }
            // 失败的终态 Run 即使目标文件存在也必须返回 VerificationFailed (1)。
            let failed_ledger = tempfile::tempdir().unwrap();
            {
                let failed_writer = DurableWorkStore::new(failed_ledger.path());
                let req = request(10, &["file:out.txt"]);
                failed_writer
                    .begin(WorkRecord::new(req.clone(), SESSION, None, None, 10))
                    .await
                    .unwrap();
                let failed_result = WorkResult::failure(&req, "command failed", 10, 100);
                failed_writer.finish(SESSION, &failed_result).await.unwrap();
            }
            let failed_report = check_work(
                &DurableWorkStore::new(failed_ledger.path()),
                SESSION,
                "10",
                Some(workspace.path()),
            )
            .await;
            assert_eq!(
                failed_report.exit_code,
                CheckExitCode::VerificationFailed as u8
            );
            assert_eq!(failed_report.failures[0]["code"], "run_not_succeeded");
            let report =
                check_work(&store, SESSION, "1", Some(&workspace.path().join("gone"))).await;
            assert_eq!(report.exit_code, CheckExitCode::Unavailable as u8);
            assert!(
                list_work_projections(&store, "missing-session")
                    .await
                    .is_err()
            );
            assert_eq!(before, files(ledger.path()));
        })
        .await;
}

#[tokio::test]
async fn audit_digest_redaction_bounded_scan_and_atomic_write() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let ledger = tempfile::tempdir().unwrap();
            let writer = DurableWorkStore::new(ledger.path());
            let mut evidence = receipt();
            evidence.output = Some(json!({"text":"sk-fake123", "Authorization":"arbitrary-value"}));
            add_work(&writer, 1, &[], true, vec![evidence]).await;
            drop(writer);
            let store = DurableWorkStore::new(ledger.path());
            let directory = tempfile::tempdir().unwrap();
            let transcript = directory.path().join("main.jsonl");
            let approval = json!({
                "type":"custom", "customType":"kiana.approval.request",
                "data": {"workId":1, "approvalId":"one", "tool":"bash",
                    "reason":"Authorization: Bearer arbitrary-value", "prompt":"sk-fake456"},
            });
            let mut contents = kiana_json::js_object::stringify(&approval).into_bytes();
            contents.extend_from_slice(b"\ninvalid-json\n");
            contents.resize(AUDIT_SCAN_LIMIT + 100, b' ');
            fs::write(&transcript, contents).unwrap();

            let first = export_work_audit(&store, SESSION, "1", Some(&transcript))
                .await
                .unwrap();
            let second = export_work_audit(&store, SESSION, "1", Some(&transcript))
                .await
                .unwrap();
            assert_eq!(first, second);
            assert!(verify_work_audit_bundle(&first));
            assert!(!first.to_ascii_lowercase().contains("authorization"));
            assert!(!first.contains("sk-fake"));
            assert!(!first.contains("arbitrary-value"));
            assert_eq!(
                canonical_lexical_json(&json!({"z": [{"2": "二", "10": "十", "a": 1}], "a": true})),
                r#"{"a":true,"z":[{"10":"十","2":"二","a":1}]}"#
            );
            let mut bundle: Value = serde_json::from_str(&first).unwrap();
            assert_eq!(
                bundle["digest"],
                sha256_hex(canonical_lexical_json(&bundle["payload"]).as_bytes())
            );
            assert_eq!(bundle["payload"]["transcript"]["truncated"], true);
            assert_eq!(bundle["payload"]["transcript"]["skippedLines"], 1);
            assert_eq!(
                bundle["payload"]["evidence"]["scannedBytes"],
                AUDIT_SCAN_LIMIT as u64
            );
            assert_eq!(
                bundle["payload"]["evidence"]["excerpts"]
                    .as_array()
                    .unwrap()
                    .len(),
                1
            );
            assert_eq!(bundle["payload"]["approvals"][0]["requestId"], "one");
            bundle["payload"]["work"]["objective"] = json!("changed");
            assert!(!verify_work_audit_bundle(&canonical_lexical_json(&bundle)));

            let small = export_work_audit(&store, SESSION, "1", None).await.unwrap();
            assert!(!small.contains("sk-fake"));
            assert!(!small.to_ascii_lowercase().contains("authorization"));
            let output = directory.path().join("audit.json");
            write_audit_bundle_atomic(&output, &first, false).unwrap();
            assert!(write_audit_bundle_atomic(&output, &small, false).is_err());
            assert_eq!(fs::read_to_string(&output).unwrap(), first);
            write_audit_bundle_atomic(&output, &small, true).unwrap();
            assert_eq!(fs::read_to_string(&output).unwrap(), small);
            #[cfg(unix)]
            {
                use std::os::unix::fs::{PermissionsExt, symlink};
                assert_eq!(
                    output.metadata().unwrap().permissions().mode() & 0o777,
                    0o600
                );
                let link = directory.path().join("link.json");
                symlink(&output, &link).unwrap();
                assert!(write_audit_bundle_atomic(&link, &first, true).is_err());
                assert!(link.is_symlink());
                assert_eq!(fs::read_to_string(&output).unwrap(), small);
            }
        })
        .await;
}

fn git(path: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

struct FailApply<'a>(&'a SystemGitRunner);

#[async_trait::async_trait]
impl GitRunner for FailApply<'_> {
    async fn run(
        &self,
        cwd: &Path,
        args: &[&str],
        max_bytes: usize,
        cancel: &CancellationToken,
    ) -> Result<GitOutput, GitError> {
        if args.first() == Some(&"apply") {
            return Err(std::io::Error::other("Injected patch application failure").into());
        }
        self.0.run(cwd, args, max_bytes, cancel).await
    }
}

#[tokio::test]
async fn worktree_carry_trust_and_sweep() {
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let repo = tempfile::tempdir().unwrap();
            let root = repo.path().canonicalize().unwrap();
            git(&root, &["init", "-q"]);
            fs::write(root.join(".gitignore"), ".kiana/\nignored\n").unwrap();
            fs::write(root.join("tracked"), "base\n").unwrap();
            git(&root, &["add", "--", "tracked", ".gitignore"]);
            git(
                &root,
                &[
                    "-c",
                    "user.email=fixture@example.test",
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "commit.gpgsign=false",
                    "commit",
                    "-qm",
                    "fixture",
                ],
            );
            fs::write(root.join("tracked"), "staged\n").unwrap();
            git(&root, &["add", "--", "tracked"]);
            fs::write(root.join("tracked"), "dirty\n").unwrap();
            fs::create_dir(root.join("notes")).unwrap();
            fs::write(root.join("notes/untracked"), "new\n").unwrap();
            fs::write(root.join("ignored"), "ignored\n").unwrap();

            let runner = SystemGitRunner::default();
            let settings = GitWorktreeSettings::default();
            let cancel = CancellationToken::new();
            let manager = ManagedWorktrees::open(&root, &runner, &settings).unwrap();
            let carry = CreateWorktreeOptions {
                carry_dirty: true,
                retained: false,
            };
            let original = git(&root, &["status", "--porcelain"]);
            let dirty = manager
                .create_with_options(Some("dirty"), 0, carry, &cancel)
                .await
                .unwrap();
            assert_eq!(
                fs::read_to_string(dirty.workspace_root.join("tracked")).unwrap(),
                "dirty\n"
            );
            assert_eq!(
                fs::read_to_string(dirty.workspace_root.join("notes/untracked")).unwrap(),
                "new\n"
            );
            assert!(!dirty.workspace_root.join("ignored").exists());
            assert_eq!(
                git(&dirty.workspace_root, &["show", ":tracked"]),
                "staged\n"
            );
            assert_eq!(git(&root, &["status", "--porcelain"]), original);
            assert!(git(&root, &["stash", "list"]).is_empty());

            let trust_dir = tempfile::tempdir().unwrap();
            let trust = ProjectTrustStore::new(trust_dir.path().to_str().unwrap());
            let child = dirty.workspace_root.to_str().unwrap();
            trust.set(root.to_str().unwrap(), Some(false)).unwrap();
            let untrusted_snapshot = fs::read(trust.trust_path()).unwrap();
            assert!(!inherit_project_trust(&trust, &root, &dirty.workspace_root).unwrap());
            assert_eq!(fs::read(trust.trust_path()).unwrap(), untrusted_snapshot);
            trust.set(root.to_str().unwrap(), Some(true)).unwrap();
            let trusted_snapshot = fs::read(trust.trust_path()).unwrap();
            assert!(inherit_project_trust(&trust, &root, &dirty.workspace_root).unwrap());
            assert_eq!(fs::read(trust.trust_path()).unwrap(), trusted_snapshot);
            assert_eq!(
                trust.get_entry(child).unwrap().unwrap().path,
                root.to_str().unwrap()
            );

            let fail = FailApply(&runner);
            let failing_manager = ManagedWorktrees::open(&root, &fail, &settings).unwrap();
            assert!(
                failing_manager
                    .create_with_options(Some("rollback"), 0, carry, &cancel)
                    .await
                    .is_err()
            );
            assert!(!dirty.workspace_root.with_file_name("rollback").exists());
            assert!(git(&root, &["branch", "--list", "kiana/rollback"]).is_empty());
            assert_eq!(fs::read_to_string(root.join("tracked")).unwrap(), "dirty\n");
            assert_eq!(git(&root, &["status", "--porcelain"]), original);

            let clean = manager
                .create_with_options(
                    Some("clean"),
                    0,
                    CreateWorktreeOptions {
                        carry_dirty: false,
                        retained: false,
                    },
                    &cancel,
                )
                .await
                .unwrap();
            let records = [dirty.record_path(), clean.record_path()];
            for record in records {
                let mut value: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
                value["pid"] = Value::Null;
                fs::write(&record, kiana_json::js_object::stringify(&value)).unwrap();
            }
            let prunable = manager
                .create_with_options(
                    Some("prunable"),
                    0,
                    CreateWorktreeOptions {
                        carry_dirty: false,
                        retained: false,
                    },
                    &cancel,
                )
                .await
                .unwrap();
            let record = prunable.record_path();
            let mut metadata: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
            assert_eq!(
                metadata["processStartToken"],
                json!(prunable.process_start_token)
            );
            metadata["pid"] = Value::Null;
            fs::write(&record, kiana_json::js_object::stringify(&metadata)).unwrap();
            fs::remove_dir_all(&prunable.workspace_root).unwrap();
            let mut sweep = SweepOptions {
                dry_run: true,
                force: false,
                now_ms: 1,
                stale_after_ms: 0,
            };
            let held = kiana_session::integrations::worktree::lease(&clean, false).unwrap();
            let locked = manager
                .sweep_orphan_worktrees(Ok(&[]), sweep, &cancel)
                .await
                .unwrap();
            assert!(locked.kept.iter().any(|entry| {
                entry.path == clean.workspace_root && entry.reason == SweepReason::LiveSession
            }));
            drop(held);
            let plan = manager
                .sweep_orphan_worktrees(Ok(&[]), sweep, &cancel)
                .await
                .unwrap();
            assert_eq!(plan.would_remove[0].path, clean.workspace_root);
            assert_eq!(plan.kept[0].reason, SweepReason::Dirty);
            assert_eq!(plan.would_remove[1].reason, SweepReason::Prunable);
            assert!(prunable.record_path().is_file());
            assert!(clean.workspace_root.exists());
            sweep.dry_run = false;
            let protected = manager
                .sweep_orphan_worktrees(
                    Ok(std::slice::from_ref(&clean.workspace_root)),
                    sweep,
                    &cancel,
                )
                .await
                .unwrap();
            assert_eq!(protected.removed[0].path, prunable.workspace_root);
            assert_eq!(protected.removed[0].reason, SweepReason::Prunable);
            assert!(!prunable.record_path().exists());
            assert_eq!(protected.kept[0].reason, SweepReason::LiveSession);
            let removed = manager
                .sweep_orphan_worktrees(Ok(&[]), sweep, &cancel)
                .await
                .unwrap();
            assert_eq!(removed.removed[0].path, clean.workspace_root);
            assert!(!clean.workspace_root.exists());
            assert!(dirty.workspace_root.exists());
            sweep.force = true;
            let forced = manager
                .sweep_orphan_worktrees(Ok(&[]), sweep, &cancel)
                .await
                .unwrap();
            assert_eq!(forced.removed[0].path, dirty.workspace_root);
            assert!(!dirty.workspace_root.exists());
        })
        .await;
}
