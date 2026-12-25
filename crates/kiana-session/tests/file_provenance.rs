//! Integration tests for persistent `FileProvenanceLedger`, Ephemeral zero-disk
//! guarantees, all-tool provenance capture, isolated worktree delta hunk persistence,
//! external editor attribution, and `UnknownConcurrent` honesty invariants.

use std::fs;
use std::path::Path;
use std::process::Command;

use kiana_session::checkpoint::{
    AgentWriteLedger, CheckpointManager, CheckpointOptions, LedgerOptions, MUTATING_TOOL_NAMES,
    is_mutating_tool,
};
use kiana_session::provenance::{
    AttributionSource, BlameStatus, FileChangeKind, FileProvenanceLedger, FileProvenanceRecord,
    KianaBlameQuery, ProvenanceContext, ProvenanceHunk, ProvenanceOptions,
    ProvenanceRelationSource, WorkspaceProvenanceTracker, extract_mutated_paths_from_args,
};
use kiana_session::subagent::isolation::{
    IsolationMode, IsolationOptions, capture_baseline, capture_delta, create_workspace,
};
use kiana_session::subagent::result::sha256_hex;
use serde_json::json;

fn run_git(repo: &Path, args: &[&str]) {
    let null_cfg = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", null_cfg)
        .env("GIT_CONFIG_SYSTEM", null_cfg)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .expect("spawn git");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
}

fn init_git_repo(root: &Path) {
    run_git(root, &["init", "--quiet"]);
    run_git(root, &["config", "user.name", "Kiana Test"]);
    run_git(root, &["config", "user.email", "test@kiana.local"]);
    run_git(root, &["config", "commit.gpgsign", "false"]);
    fs::write(root.join("lib.rs"), "line1\nline2\nline3\nline4\nline5\n").expect("write");
    run_git(root, &["add", "lib.rs"]);
    run_git(root, &["commit", "--quiet", "-m", "initial"]);
}

#[test]
fn file_provenance_ledger_persists_kiana_json_jsonl_and_reloads_across_restart() {
    let temp = tempfile::tempdir().expect("tempdir");
    let workdir = temp.path().join("workspace");
    let state_dir = temp.path().join("state");
    fs::create_dir_all(workdir.join("src")).expect("workspace");
    let file_path = workdir.join("src/engine.rs");
    let v1 = "fn a() {}\nfn b() {}\nfn c() {}\nfn d() {}\nfn e() {}\n";
    let v2 = "fn a() {}\nfn b() {}\nfn c() {}\nfn d() {}\nfn e_updated() {}\n";
    fs::write(&file_path, v2).expect("write");

    let storage_path = FileProvenanceLedger::default_storage_path(&state_dir, &workdir);

    // First process: append records and drop ledger.
    {
        let mut ledger =
            FileProvenanceLedger::open(&workdir, &storage_path, true, ProvenanceOptions::default());
        assert!(ledger.is_persisted());
        let ctx = ProvenanceContext {
            space_id: Some("sp_demo".to_owned()),
            session_id: Some("sess-1".to_owned()),
            work_uid: Some("work-42".to_owned()),
            run_id: Some("sess-1:1".to_owned()),
            agent_id: Some("session:sess-1".to_owned()),
            tool_name: Some("edit".to_owned()),
            tool_call_id: Some("call-edit-1".to_owned()),
            decision_id: Some("dec-9".to_owned()),
            evidence_id: Some("artifact://ev-1".to_owned()),
            ..Default::default()
        };
        let mut rec = FileProvenanceRecord::from_context(
            "src/engine.rs",
            FileChangeKind::Modify,
            AttributionSource::RecordedTool,
            &ctx,
        );
        rec.before_sha256 = Some(sha256_hex(v1.as_bytes()));
        rec.after_sha256 = Some(sha256_hex(v2.as_bytes()));
        rec.hunks = vec![ProvenanceHunk {
            old_start: 5,
            old_lines: 1,
            new_start: 5,
            new_lines: 1,
            summary: Some("updated fn e".to_owned()),
        }];
        rec.reason_summary = Some("rename fn e".to_owned());
        ledger.append(rec).expect("append");
        assert_eq!(ledger.workspace_revision(), 1);
    }

    // Verify JSONL persisted on disk is valid JSON per line, then append a torn crash line.
    let raw = fs::read_to_string(&storage_path).expect("read jsonl");
    let lines: Vec<&str> = raw.lines().collect();
    assert_eq!(lines.len(), 1);
    let parsed: serde_json::Value = serde_json::from_str(lines[0]).expect("valid json line");
    assert_eq!(parsed["path"], "src/engine.rs");
    assert_eq!(parsed["source"], "recorded_tool");
    assert_eq!(parsed["kind"], "modify");
    assert_eq!(parsed["decision_id"], "dec-9");

    // Simulate a torn trailing line from an unclean crash; reload must skip it safely.
    fs::write(&storage_path, format!("{raw}{{\"corrupt\": tru")).expect("append torn line");

    // Second process (simulated restart): reload from disk.
    let reloaded =
        FileProvenanceLedger::open(&workdir, &storage_path, true, ProvenanceOptions::default());
    assert_eq!(reloaded.len(), 1);
    assert_eq!(reloaded.workspace_revision(), 1);

    // Line 5 matches exact host-recorded hunk.
    let blame_line5 =
        reloaded.blame_against_workdir(&KianaBlameQuery::for_lines("src/engine.rs", 5, 5));
    assert_eq!(blame_line5.len(), 1);
    assert_eq!(blame_line5[0].status, BlameStatus::Exact);
    assert_eq!(
        blame_line5[0].relation_source,
        ProvenanceRelationSource::Recorded
    );
    assert!(!blame_line5[0].stale);
    assert_eq!(
        blame_line5[0]
            .record
            .as_ref()
            .and_then(|r| r.agent_id.as_deref()),
        Some("session:sess-1")
    );

    // Line 1 was never touched -> MUST return explicit Unknown, NEVER guessing from line 5.
    let blame_line1 =
        reloaded.blame_against_workdir(&KianaBlameQuery::for_lines("src/engine.rs", 1, 1));
    assert_eq!(blame_line1.len(), 1);
    assert_eq!(blame_line1[0].status, BlameStatus::Unknown);
    assert_eq!(
        blame_line1[0].relation_source,
        ProvenanceRelationSource::Unknown
    );
    assert!(blame_line1[0].record.is_none());

    // Unrecorded disk edit causes blame_against_workdir to flag stale and prepend Unknown.
    fs::write(&file_path, format!("{v2}// unrecorded edit\n")).expect("unrecorded write");
    let diverged =
        reloaded.blame_against_workdir(&KianaBlameQuery::for_lines("src/engine.rs", 5, 5));
    assert_eq!(diverged[0].status, BlameStatus::Unknown);
    assert!(diverged[0].stale);
    assert_eq!(diverged[1].status, BlameStatus::Exact);
    assert!(diverged[1].stale);

    // Bounded retention compacts atomically on max_records overflow.
    let mut bounded = FileProvenanceLedger::open(
        &workdir,
        &storage_path,
        true,
        ProvenanceOptions {
            max_records: 2,
            retention_ms: 0,
            max_file_bytes: 0,
        },
    );
    for idx in 0..4 {
        let rec = FileProvenanceRecord::from_context(
            format!("src/file_{idx}.rs"),
            FileChangeKind::Create,
            AttributionSource::RecordedTool,
            &ProvenanceContext::default(),
        );
        bounded.append(rec).expect("append bounded");
    }
    assert_eq!(bounded.len(), 2);
    let compacted_raw = fs::read_to_string(&storage_path).expect("read compacted");
    assert_eq!(compacted_raw.lines().count(), 2);
}

const EPHEMERAL_CHILD_ENV: &str = "KIANA_TEST_PROVENANCE_EPHEMERAL_CHILD";

#[test]
fn ephemeral_and_in_memory_ledgers_enforce_zero_disk_guarantee() {
    let temp = tempfile::tempdir().expect("tempdir");
    let workdir = temp.path().join("workspace");
    fs::create_dir_all(&workdir).expect("workspace");

    if std::env::var_os(EPHEMERAL_CHILD_ENV).is_some() {
        // Child subprocess running with KIANA_EPHEMERAL=1: even `persisted = true` MUST write zero files.
        let state_dir = temp.path().join("ephemeral-state");
        let storage_path = FileProvenanceLedger::default_storage_path(&state_dir, &workdir);
        let mut ledger =
            FileProvenanceLedger::open(&workdir, &storage_path, true, ProvenanceOptions::default());
        assert!(!ledger.is_persisted());
        ledger
            .append(FileProvenanceRecord::from_context(
                "secret.rs",
                FileChangeKind::Create,
                AttributionSource::RecordedTool,
                &ProvenanceContext::default(),
            ))
            .expect("append in-memory");
        ledger.save_atomic().expect("noop save");
        assert!(
            !storage_path.exists(),
            "ephemeral mode must never write JSONL"
        );
        assert!(
            !state_dir.exists(),
            "ephemeral mode must never create state directories"
        );
        return;
    }

    // 1. Explicit `persisted = false` and `in_memory` create zero files/directories.
    let state_dir = temp.path().join("no-disk-state");
    let storage_path = FileProvenanceLedger::default_storage_path(&state_dir, &workdir);
    let mut ledger =
        FileProvenanceLedger::open(&workdir, &storage_path, false, ProvenanceOptions::default());
    assert!(!ledger.is_persisted());
    assert!(ledger.storage_path().is_none());
    ledger
        .append(FileProvenanceRecord::from_context(
            "notes.md",
            FileChangeKind::Create,
            AttributionSource::RecordedTool,
            &ProvenanceContext::default(),
        ))
        .expect("append");
    ledger.save_atomic().expect("noop save");
    assert!(!state_dir.exists());
    assert!(!storage_path.exists());

    // 2. CheckpointManager::provenance_ledger(..., false) also creates zero files/directories.
    let cp_dir = temp.path().join("cp-state");
    let cp = CheckpointManager::new(&cp_dir, CheckpointOptions::default());
    let mut cp_ledger = cp
        .provenance_ledger(&workdir, false)
        .expect("ephemeral cp provenance");
    assert!(!cp_ledger.is_persisted());
    cp_ledger
        .append(FileProvenanceRecord::from_context(
            "a.rs",
            FileChangeKind::Modify,
            AttributionSource::RecordedTool,
            &ProvenanceContext::default(),
        ))
        .expect("append");
    assert!(!cp_dir.exists());

    // 3. Tracker with `persisted = false` creates zero files/directories even on attach_storage(..., false).
    let tracker = WorkspaceProvenanceTracker::new(
        &workdir,
        &storage_path,
        false,
        ProvenanceOptions::default(),
    );
    tracker.attach_storage(storage_path.clone(), false);
    assert!(!tracker.is_persisted());
    assert!(!state_dir.exists());

    // 4. Child process with KIANA_EPHEMERAL=1 enforces zero-disk even when persisted = true.
    let status = Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            test_name!("ephemeral_and_in_memory_ledgers_enforce_zero_disk_guarantee"),
        ])
        .env(EPHEMERAL_CHILD_ENV, "1")
        .env("KIANA_EPHEMERAL", "1")
        .status()
        .expect("run child test");
    assert!(status.success(), "KIANA_EPHEMERAL child test failed");
}

#[test]
fn mutating_tools_cover_notebook_edit_multi_edit_apply_patch_and_ignore_spoofed_args() {
    // Defect #12 typo fix: both `multi_edit` and `multiedit`, plus `notebook_edit`.
    assert!(MUTATING_TOOL_NAMES.contains(&"multi_edit"));
    assert!(MUTATING_TOOL_NAMES.contains(&"multiedit"));
    assert!(MUTATING_TOOL_NAMES.contains(&"notebook_edit"));
    assert!(is_mutating_tool("multi_edit"));
    assert!(is_mutating_tool("multiedit"));
    assert!(is_mutating_tool("notebook_edit"));
    assert!(is_mutating_tool("apply_patch"));
    assert!(!is_mutating_tool("read"));

    let temp = tempfile::tempdir().expect("tempdir");
    let workdir = temp.path().join("workspace");
    let storage = temp.path().join("prov/file-provenance.jsonl");
    fs::create_dir_all(workdir.join("src")).expect("src");

    // 1. notebook_edit path extraction + provenance capture.
    let nb_path = workdir.join("analysis.ipynb");
    let nb_before = "{\n \"cells\": [{\"id\": \"c1\", \"source\": \"x = 1\"}]\n}\n";
    let nb_after = "{\n \"cells\": [{\"id\": \"c1\", \"source\": \"x = 2\"}]\n}\n";
    fs::write(&nb_path, nb_before).expect("write nb");

    let nb_args = json!({
        "notebook_path": "analysis.ipynb",
        "cell_id": "c1",
        "new_source": "x = 2",
        "edit_mode": "replace",
        // Spoofed identity fields that MUST be ignored!
        "agent_id": "spoofed-root",
        "worker": "MasterPM",
        "decision_id": "forged-decision",
    });
    assert_eq!(
        extract_mutated_paths_from_args("notebook_edit", &nb_args),
        vec!["analysis.ipynb".to_owned()]
    );

    let tracker =
        WorkspaceProvenanceTracker::new(&workdir, &storage, true, ProvenanceOptions::default());
    let host_ctx = ProvenanceContext {
        session_id: Some("sess-real".to_owned()),
        run_id: Some("sess-real:1".to_owned()),
        agent_id: Some("session:sess-real".to_owned()),
        tool_name: Some("notebook_edit".to_owned()),
        tool_call_id: Some("call-nb-1".to_owned()),
        ..Default::default()
    };
    tracker.begin_tool_capture("notebook_edit", "call-nb-1", &nb_args, host_ctx.clone());
    fs::write(&nb_path, nb_after).expect("update nb");
    let nb_records = tracker.finish_tool_capture(
        "notebook_edit",
        "call-nb-1",
        &nb_args,
        &json!({"cell_id": "c1", "cell_index": 0, "edit_mode": "replace"}),
        false,
        host_ctx,
    );
    assert_eq!(nb_records.len(), 1);
    assert_eq!(nb_records[0].path, "analysis.ipynb");
    assert_eq!(nb_records[0].kind, FileChangeKind::Modify);
    assert_eq!(nb_records[0].source, AttributionSource::RecordedTool);
    assert_eq!(nb_records[0].agent_id.as_deref(), Some("session:sess-real"));
    assert!(nb_records[0].decision_id.is_none());
    assert_eq!(
        nb_records[0].before_sha256.as_deref(),
        Some(sha256_hex(nb_before.as_bytes()).as_str())
    );
    assert_eq!(
        nb_records[0].after_sha256.as_deref(),
        Some(sha256_hex(nb_after.as_bytes()).as_str())
    );
    assert!(!nb_records[0].hunks.is_empty());

    // 2. multi_edit capture with unified patch hunks from result details.
    let rs_path = workdir.join("src/lib.rs");
    fs::write(&rs_path, "fn a() {}\nfn b() {}\nfn c() {}\n").expect("write lib.rs");
    let me_args = json!({"path": "src/lib.rs", "edits": []});
    let me_ctx = ProvenanceContext {
        session_id: Some("sess-real".to_owned()),
        agent_id: Some("session:sess-real".to_owned()),
        tool_name: Some("multi_edit".to_owned()),
        tool_call_id: Some("call-me-1".to_owned()),
        ..Default::default()
    };
    tracker.begin_tool_capture("multi_edit", "call-me-1", &me_args, me_ctx.clone());
    fs::write(&rs_path, "fn a() {}\nfn b2() {}\nfn c() {}\n").expect("update lib.rs");
    let me_details = json!({
        "patch": "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -2,1 +2,1 @@\n-fn b() {}\n+fn b2() {}\n"
    });
    let me_records = tracker.finish_tool_capture(
        "multi_edit",
        "call-me-1",
        &me_args,
        &me_details,
        false,
        me_ctx,
    );
    assert_eq!(me_records.len(), 1);
    assert_eq!(me_records[0].hunks.len(), 1);
    assert_eq!(me_records[0].hunks[0].new_start, 2);
    assert_eq!(me_records[0].hunks[0].new_lines, 1);

    // 3. apply_patch capture (Add + Update + Rename + Delete) via AgentWriteLedger + FileProvenanceLedger.
    let patch_text = concat!(
        "*** Begin Patch\n",
        "*** Add File: src/added.rs\n",
        "+pub fn added() {}\n",
        "*** Update File: src/lib.rs\n",
        "@@ -1,1 +1,1 @@\n",
        "-fn a() {}\n",
        "+fn a_renamed() {}\n",
        "*** End Patch\n"
    );
    fs::write(workdir.join("src/added.rs"), "pub fn added() {}\n").expect("write added");
    fs::write(&rs_path, "fn a_renamed() {}\nfn b2() {}\nfn c() {}\n").expect("write lib");

    let mut write_ledger = AgentWriteLedger::new(
        &workdir,
        temp.path().join("agent-write.json"),
        LedgerOptions::default(),
    );
    let mut prov_ledger = FileProvenanceLedger::in_memory(&workdir);
    let patch_ctx = ProvenanceContext {
        session_id: Some("sess-real".to_owned()),
        agent_id: Some("session:sess-real".to_owned()),
        tool_name: Some("apply_patch".to_owned()),
        tool_call_id: Some("call-patch-1".to_owned()),
        ..Default::default()
    };
    let patch_records = write_ledger
        .record_structured_tool_provenance(
            &mut prov_ledger,
            "apply_patch",
            &json!({"patch": patch_text}),
            None,
            &patch_ctx,
            AttributionSource::RecordedTool,
        )
        .expect("record apply_patch");
    assert_eq!(patch_records.len(), 2);
    assert_eq!(patch_records[0].path, "src/added.rs");
    assert_eq!(patch_records[0].kind, FileChangeKind::Create);
    assert_eq!(patch_records[1].path, "src/lib.rs");
    assert_eq!(patch_records[1].kind, FileChangeKind::Modify);
    assert_eq!(patch_records[1].hunks[0].new_start, 1);
    assert!(write_ledger.entry("src/added.rs").is_some());
    assert!(write_ledger.entry("src/lib.rs").is_some());

    // 4. Black-box bash tool records net workspace file deltas.
    let bash_ctx = ProvenanceContext {
        session_id: Some("sess-real".to_owned()),
        agent_id: Some("session:sess-real".to_owned()),
        tool_name: Some("bash".to_owned()),
        tool_call_id: Some("call-bash-1".to_owned()),
        ..Default::default()
    };
    tracker.begin_tool_capture(
        "bash",
        "call-bash-1",
        &json!({"command": "gen"}),
        bash_ctx.clone(),
    );
    fs::write(workdir.join("generated.txt"), "one\ntwo\n").expect("bash write");
    let bash_records = tracker.finish_tool_capture(
        "bash",
        "call-bash-1",
        &json!({"command": "gen"}),
        &json!(null),
        false,
        bash_ctx,
    );
    assert_eq!(bash_records.len(), 1);
    assert_eq!(bash_records[0].path, "generated.txt");
    assert_eq!(bash_records[0].kind, FileChangeKind::Create);
    assert_eq!(bash_records[0].source, AttributionSource::RecordedTool);
    assert_eq!(bash_records[0].hunks[0].new_lines, 2);
}

#[test]
fn isolated_worktree_capture_delta_persists_hunks_and_attribution() {
    let temp = tempfile::tempdir().expect("tempdir");
    let repo = temp.path().join("repo");
    let state_dir = temp.path().join("isolation-state");
    let prov_storage = temp.path().join("provenance/file-provenance.jsonl");
    fs::create_dir_all(&repo).expect("repo");
    init_git_repo(&repo);

    let options = IsolationOptions {
        state_dir: Some(state_dir),
        id: Some("wt-prov-test".to_owned()),
        ..Default::default()
    };
    let workspace =
        create_workspace(IsolationMode::Worktree, &repo, &options).expect("create worktree");
    let baseline = capture_baseline(workspace.repo_root(), &options).expect("capture baseline");

    // Mutate tracked file on line 3 and create a new untracked file inside the worktree.
    fs::write(
        workspace.repo_root().join("lib.rs"),
        "line1\nline2\nline3_from_worktree\nline4\nline5\n",
    )
    .expect("edit tracked");
    fs::write(
        workspace.repo_root().join("added_in_wt.rs"),
        "pub const ADDED: u32 = 1;\n",
    )
    .expect("create untracked");

    let delta = capture_delta(workspace.repo_root(), &baseline, &options).expect("capture delta");
    let file_deltas = delta.extract_file_deltas();
    assert_eq!(file_deltas.len(), 2);

    let modified = file_deltas
        .iter()
        .find(|entry| entry.path == "lib.rs")
        .expect("lib.rs delta");
    assert_eq!(modified.kind, FileChangeKind::Modify);
    assert!(
        modified.hunks.iter().any(|hunk| hunk.overlaps_lines(3, 3)),
        "expected hunk overlapping line 3, got {:?}",
        modified.hunks
    );

    let created = file_deltas
        .iter()
        .find(|entry| entry.path == "added_in_wt.rs")
        .expect("added_in_wt.rs delta");
    assert_eq!(created.kind, FileChangeKind::Create);
    assert_eq!(created.hunks.len(), 1);
    assert_eq!(created.hunks[0].new_start, 1);
    assert_eq!(created.hunks[0].new_lines, 1);

    let context = ProvenanceContext {
        session_id: Some("parent-sess".to_owned()),
        run_id: Some("child-run-1".to_owned()),
        agent_id: Some("subagent:coder:child-1".to_owned()),
        worktree_id: Some(workspace.ownership().id.clone()),
        ..Default::default()
    };
    let persisted = delta
        .persist_provenance(&baseline, &repo, Some(&prov_storage), &context)
        .expect("persist worktree provenance");
    assert_eq!(persisted.len(), 2);
    assert!(
        persisted
            .iter()
            .all(|rec| rec.source == AttributionSource::IsolatedWorktreeDelta)
    );
    assert!(
        persisted
            .iter()
            .all(|rec| rec.worktree_id.as_deref() == Some("wt-prov-test"))
    );

    // Simulate restart by loading a fresh FileProvenanceLedger from disk.
    let reloaded =
        FileProvenanceLedger::open(&repo, &prov_storage, true, ProvenanceOptions::default());
    let blame = reloaded.blame(&KianaBlameQuery::for_lines("lib.rs", 3, 3));
    assert_eq!(blame.len(), 1);
    assert_eq!(blame[0].status, BlameStatus::Exact);
    assert_eq!(
        blame[0].attribution_source,
        Some(AttributionSource::IsolatedWorktreeDelta)
    );
    assert_eq!(
        blame[0]
            .record
            .as_ref()
            .and_then(|r| r.worktree_id.as_deref()),
        Some("wt-prov-test")
    );
    assert_eq!(
        blame[0].record.as_ref().and_then(|r| r.agent_id.as_deref()),
        Some("subagent:coder:child-1")
    );

    workspace.cleanup().expect("cleanup worktree");
}

#[test]
fn external_editor_and_concurrent_shared_workspace_writes_never_guess_attribution() {
    let temp = tempfile::tempdir().expect("tempdir");
    let workdir = temp.path().join("workspace");
    fs::create_dir_all(&workdir).expect("workspace");
    let tracker = WorkspaceProvenanceTracker::new_in_memory(&workdir);

    // 1. External edit while no mutating tool is active -> AttributionSource::ExternalEditor.
    let target = workdir.join("shared.rs");
    fs::write(&target, "pub fn v1() {}\n").expect("external write");
    let ext = tracker
        .record_external_change("shared.rs", Some("sp_local"))
        .expect("external provenance");
    assert_eq!(ext.source, AttributionSource::ExternalEditor);
    assert_eq!(
        ext.relation_source(),
        ProvenanceRelationSource::RuntimeObserved
    );
    assert!(ext.agent_id.is_none());

    // Duplicate watch event with identical disk hash is ignored.
    assert!(
        tracker
            .record_external_change("shared.rs", Some("sp_local"))
            .is_none()
    );

    // 2. Two distinct concurrent mutating actors in a shared workspace -> UnknownConcurrent!
    let ctx_a = ProvenanceContext {
        session_id: Some("sess-shared".to_owned()),
        agent_id: Some("agent:alpha".to_owned()),
        tool_name: Some("bash".to_owned()),
        tool_call_id: Some("call-alpha".to_owned()),
        ..Default::default()
    };
    let ctx_b = ProvenanceContext {
        session_id: Some("sess-shared".to_owned()),
        agent_id: Some("agent:beta".to_owned()),
        tool_name: Some("bash".to_owned()),
        tool_call_id: Some("call-beta".to_owned()),
        ..Default::default()
    };

    tracker.begin_tool_capture(
        "bash",
        "call-alpha",
        &json!({"command": "a"}),
        ctx_a.clone(),
    );
    tracker.begin_tool_capture("bash", "call-beta", &json!({"command": "b"}), ctx_b.clone());
    assert_eq!(tracker.active_distinct_actor_count(), 2);

    // Watcher firing while shared-workspace mutation is active MUST also report UnknownConcurrent.
    fs::write(&target, "pub fn raced_by_two_agents() {}\n").expect("race write");
    let watched_race = tracker
        .record_external_change("shared.rs", Some("sp_local"))
        .expect("watched race");
    assert_eq!(watched_race.source, AttributionSource::UnknownConcurrent);
    assert!(watched_race.agent_id.is_none());

    // Actor B finishes first, then Actor A finishes later — BOTH observed concurrency,
    // so NEITHER may guess an agent identity!
    let b_recs = tracker.finish_tool_capture(
        "bash",
        "call-beta",
        &json!({"command": "b"}),
        &json!(null),
        false,
        ctx_b,
    );
    assert_eq!(b_recs.len(), 1);
    assert_eq!(b_recs[0].source, AttributionSource::UnknownConcurrent);
    assert!(b_recs[0].agent_id.is_none());

    let a_recs = tracker.finish_tool_capture(
        "bash",
        "call-alpha",
        &json!({"command": "a"}),
        &json!(null),
        false,
        ctx_a,
    );
    assert_eq!(a_recs.len(), 1);
    assert_eq!(a_recs[0].source, AttributionSource::UnknownConcurrent);
    assert!(a_recs[0].agent_id.is_none());

    // Blame lookup returns explicit Unknown status with no fabricated agent_id.
    let blame = tracker.blame_against_workdir(&KianaBlameQuery::for_lines("shared.rs", 1, 1));
    assert!(!blame.is_empty());
    assert_eq!(blame[0].status, BlameStatus::Unknown);
    assert_eq!(blame[0].relation_source, ProvenanceRelationSource::Unknown);
    assert!(
        blame[0]
            .record
            .as_ref()
            .is_none_or(|r| r.agent_id.is_none())
    );

    // 3. Direct ledger append enforces the UnknownConcurrent -> agent_id: None invariant too.
    let mut ledger = FileProvenanceLedger::in_memory(&workdir);
    let mut forged = FileProvenanceRecord::from_context(
        "shared.rs",
        FileChangeKind::Modify,
        AttributionSource::UnknownConcurrent,
        &ProvenanceContext {
            agent_id: Some("should-be-stripped".to_owned()),
            ..Default::default()
        },
    );
    forged.agent_id = Some("injected-after-construction".to_owned());
    let stored = ledger.append(forged).expect("append");
    assert!(stored.agent_id.is_none());
}

#[test]
fn torn_tail_does_not_swallow_the_next_write_or_compaction_from_another_handle() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.jsonl");
    fs::write(&path, b"{\"event_id\":").unwrap();
    let open = || FileProvenanceLedger::open(dir.path(), &path, true, ProvenanceOptions::default());
    let mut first = open();
    let mut second = open();
    let record = |name: &str| {
        FileProvenanceRecord::from_context(
            name,
            FileChangeKind::Modify,
            AttributionSource::RecordedTool,
            &ProvenanceContext::default(),
        )
    };
    first.append(record("one")).unwrap();
    assert_eq!(open().len(), 1);
    second.append(record("two")).unwrap();
    first.save_atomic().unwrap();
    second.save_atomic().unwrap();
    assert_eq!(
        open()
            .records()
            .iter()
            .map(|r| r.path.as_str())
            .collect::<Vec<_>>(),
        ["one", "two"]
    );
}

#[test]
fn failed_provenance_write_does_not_claim_durability() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("events")).unwrap();
    let mut ledger = FileProvenanceLedger::open(
        dir.path(),
        dir.path().join("events"),
        true,
        ProvenanceOptions::default(),
    );
    let record = FileProvenanceRecord::from_context(
        "test",
        FileChangeKind::Modify,
        AttributionSource::RecordedTool,
        &ProvenanceContext::default(),
    );
    assert!(ledger.append(record).is_err());
    assert!(ledger.is_empty());
    assert_eq!(ledger.workspace_revision(), 0);
}

#[test]
fn partial_snapshots_do_not_invent_creates_or_deletes() {
    use kiana_session::provenance::WorkspaceFileSnapshot;
    let dir = tempfile::tempdir().unwrap();
    let big = dir.path().join("big");
    let small = dir.path().join("small");
    fs::write(&big, vec![0; 2 * 1024 * 1024 + 1]).unwrap();
    fs::write(&small, b"old").unwrap();
    let partial = WorkspaceFileSnapshot::capture(dir.path());
    assert!(partial.truncated);
    fs::write(&big, b"small now").unwrap();
    fs::write(&small, b"new").unwrap();
    let complete = WorkspaceFileSnapshot::capture(dir.path());
    assert!(!complete.truncated);
    for changes in [
        partial.diff_against(&complete),
        complete.diff_against(&partial),
    ] {
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].path, "small");
        assert_eq!(changes[0].kind, FileChangeKind::Modify);
    }
}

#[test]
fn independent_sinks_share_only_concurrency_and_never_spill_private_records() {
    use kiana_session::provenance::global_tracker;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = root.join("ledger");
    fs::write(root.join("file"), "v1").unwrap();
    let first = global_tracker(root);
    first
        .record_external_change("file", Some("initial-private"))
        .unwrap();
    let observer = global_tracker(root);
    assert!(!first.attach_storage(path.clone(), true));
    assert!(!observer.is_persisted());
    drop(observer);
    assert!(first.attach_storage(path.clone(), true));
    let other = global_tracker(root);
    assert!(!other.is_persisted());
    let _active = first.begin_shared_mutation("first");
    assert_eq!(other.active_shared_mutator_count(), 1);
    other
        .record_external_change("file", Some("other-private"))
        .unwrap();
    first.record_external_change("file", Some("disk")).unwrap();
    let reloaded = FileProvenanceLedger::open(root, path, true, Default::default());
    assert_eq!(reloaded.len(), 1);
    assert_eq!(reloaded.records()[0].space_id.as_deref(), Some("disk"));
    let weak = std::sync::Arc::downgrade(&other);
    drop(other);
    assert!(weak.upgrade().is_none());
}

#[test]
fn duplicate_provider_ids_do_not_steal_another_sessions_capture() {
    let dir = tempfile::tempdir().unwrap();
    let tracker = WorkspaceProvenanceTracker::new_in_memory(dir.path());
    let identity = |id: &str| ProvenanceContext {
        session_id: Some(id.into()),
        agent_id: Some("main".into()),
        ..Default::default()
    };
    let args = json!({"path":"file"});
    for id in ["a", "b"] {
        tracker.begin_tool_capture("write", "same", &args, identity(id));
    }
    assert_eq!(tracker.active_distinct_actor_count(), 2);
    fs::write(dir.path().join("file"), "new").unwrap();
    for id in ["b", "a"] {
        let records =
            tracker.finish_tool_capture("write", "same", &args, &json!(null), false, identity(id));
        assert_eq!(records[0].session_id.as_deref(), Some(id));
        assert_eq!(records[0].source, AttributionSource::UnknownConcurrent);
    }
    assert_eq!(tracker.active_shared_mutator_count(), 0);
}

#[test]
fn file_and_byte_budget_exhaustion_leave_unobserved_paths_unknown() {
    use kiana_session::provenance::WorkspaceFileSnapshot;
    let dir = tempfile::tempdir().unwrap();
    for i in 0..4097 {
        fs::write(dir.path().join(i.to_string()), []).unwrap();
    }
    let files = WorkspaceFileSnapshot::capture(dir.path());
    assert!(files.truncated);
    assert_eq!(files.files.len(), 4096);
    let large = tempfile::tempdir().unwrap();
    for i in 0..17 {
        let file = fs::File::create(large.path().join(format!("big-{i}"))).unwrap();
        file.set_len(2 * 1024 * 1024).unwrap();
    }
    let bytes = WorkspaceFileSnapshot::capture(large.path());
    assert!(bytes.truncated);
    assert_eq!(bytes.files.len(), 16);
    assert!(bytes.diff_against(&files).is_empty());
    assert!(files.diff_against(&bytes).is_empty());
}

#[test]
fn overlapping_writers_compact_without_losing_an_acknowledged_append() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shared.jsonl");
    let open = || FileProvenanceLedger::open(dir.path(), &path, true, Default::default());
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        for id in 0..2 {
            let barrier = &barrier;
            let mut ledger = open();
            scope.spawn(move || {
                barrier.wait();
                for n in 0..8 {
                    let change = FileProvenanceRecord::from_context(
                        format!("writer-{id}-{n}"),
                        FileChangeKind::Create,
                        AttributionSource::RecordedTool,
                        &Default::default(),
                    );
                    ledger.append(change).unwrap();
                    ledger.save_atomic().unwrap();
                }
            });
        }
    });
    let ledger = open();
    assert_eq!(ledger.len(), 16);
    assert_eq!(
        ledger
            .records()
            .iter()
            .map(|r| &r.path)
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        16
    );
}
