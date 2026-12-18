//! Regression tests for relations api.

use kiana_session::provenance::{MutationDetails, ProvenanceContext, global_tracker};
use kiana_session::subagent::result::sha256_hex;

use crate::event_feed::EventChannel;

use super::super::tests::TempDir;
use super::*;

#[test]
fn oversize_and_unavailable_files_lose_stale_symbols_in_both_views() {
    let dir = TempDir::new();
    let agent_dir = TempDir::new();
    let path = dir.path().join("sample.rs");
    let ide = Ide::with_agent_dir(dir.path(), agent_dir.path()).unwrap();
    let id = ide.default_space_id();
    ide.space(id).unwrap().set_trusted(true).unwrap();
    let snapshot = |query| relations_snapshot(&ide, id, query).unwrap();
    let single = Some("path=sample.rs");
    fs::write(&path, "fn first() {}").unwrap();
    assert!(!snapshot(single)["symbols"].as_array().unwrap().is_empty());
    fs::write(&path, vec![b' '; MAX_FILE_INSPECT_BYTES as usize + 1]).unwrap();
    for query in [None, single] {
        let view = snapshot(query);
        assert_eq!(view["degraded"], true);
        assert!(view["symbols"].as_array().unwrap().is_empty());
    }
    fs::write(&path, "fn recovered() {}").unwrap();
    assert!(
        snapshot(single)["symbols"]
            .to_string()
            .contains("recovered")
    );
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert!(snapshot(single)["symbols"].as_array().unwrap().is_empty());
    assert!(snapshot(None)["symbols"].as_array().unwrap().is_empty());
}

#[test]
fn provenance_and_relations_enforce_workspace_trust_and_path_confinement() {
    let dir = TempDir::new();
    let agent_dir = TempDir::new();
    fs::write(dir.path().join("lib.rs"), "pub fn run() {}\n").unwrap();
    let ide = Ide::with_agent_dir(dir.path(), agent_dir.path()).unwrap();
    let space_id = ide.default_space_id();

    // Untrusted workspace must be rejected on /provenance and /relations.
    let err = provenance_snapshot(&ide, space_id, Some("path=lib.rs")).unwrap_err();
    assert_eq!(err.status(), StatusCode::FORBIDDEN);
    let err = relations_snapshot(&ide, space_id, Some("path=lib.rs")).unwrap_err();
    assert_eq!(err.status(), StatusCode::FORBIDDEN);

    // Trust the space and verify path traversal / .git escapes are rejected.
    ide.space(space_id).unwrap().set_trusted(true).unwrap();
    for bad in ["path=../secret.rs", "path=.git/config", "path=/etc/passwd"] {
        assert_eq!(
            provenance_snapshot(&ide, space_id, Some(bad))
                .unwrap_err()
                .status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            relations_snapshot(&ide, space_id, Some(bad))
                .unwrap_err()
                .status(),
            StatusCode::FORBIDDEN
        );
    }
}

#[test]
fn relations_and_provenance_serve_live_ledger_and_six_source_tags() {
    let dir = TempDir::new();
    let agent_dir = TempDir::new();
    let file = dir.path().join("src").join("engine.rs");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "fn one() {}\nfn two() {}\n").unwrap();

    let ide = Ide::with_agent_dir(dir.path(), agent_dir.path()).unwrap();
    let space_id = ide.default_space_id();
    let space = ide.space(space_id).unwrap();
    space.set_trusted(true).unwrap();
    space.context.set_pin("src/engine.rs".into(), true).unwrap();

    let tracker = global_tracker(dir.path());
    let guard = tracker.begin_shared_mutation("session:host");
    let after_sha = sha256_hex(b"fn one() {}\nfn two() {}\n");
    let ctx = ProvenanceContext {
        space_id: Some(space_id.to_owned()),
        session_id: Some("sess-1".to_owned()),
        agent_id: Some("session:host".to_owned()),
        tool_name: Some("edit".to_owned()),
        tool_call_id: Some("call-1".to_owned()),
        ..Default::default()
    };
    tracker
        .record_guarded_mutation(
            &guard,
            "src/engine.rs",
            FileChangeKind::Modify,
            &ctx,
            MutationDetails {
                before_sha256: None,
                after_sha256: Some(after_sha),
                hunks: vec![ProvenanceHunk {
                    old_start: 2,
                    old_lines: 1,
                    new_start: 2,
                    new_lines: 1,
                    summary: Some("updated fn two".to_owned()),
                }],
                reason_summary: Some("edited line 2".to_owned()),
            },
        )
        .unwrap();
    guard.finish();

    // Exact line blame on line 2 returns Exact + Recorded.
    let blame = provenance_snapshot(
        &ide,
        space_id,
        Some("path=src/engine.rs&line_start=2&line_end=2"),
    )
    .unwrap();
    assert_eq!(blame["entries"][0]["status"], "exact");
    assert_eq!(blame["entries"][0]["relation_source"], "recorded");
    assert_eq!(
        blame["entries"][0]["record"]["agent_id"],
        json!("session:host")
    );

    // Unmodified line 1 returns explicit Unknown (never guessing from line 2).
    let blame_line1 = provenance_snapshot(
        &ide,
        space_id,
        Some("path=src/engine.rs&line_start=1&line_end=1"),
    )
    .unwrap();
    assert_eq!(blame_line1["entries"][0]["status"], "unknown");
    assert_eq!(blame_line1["entries"][0]["relation_source"], "unknown");

    // Relations endpoint exposes all 6 canonical RelationSource tags + AST StaticAnalysis + Recorded + UserDeclared.
    let relations = relations_snapshot(&ide, space_id, Some("path=src/engine.rs")).unwrap();
    assert_eq!(
        relations["supported_sources"],
        json!([
            "recorded",
            "static_analysis",
            "runtime_observed",
            "inferred",
            "user_declared",
            "unknown"
        ])
    );
    assert_eq!(relations["degraded"], false);
    assert_eq!(relations["analysis_level"], "ast");
    assert!(
        relations["source_counts"]["static_analysis"]
            .as_u64()
            .unwrap()
            >= 2
    );
    assert!(relations["source_counts"]["recorded"].as_u64().unwrap() >= 1);
    assert_eq!(relations["source_counts"]["user_declared"], 1);
}

#[test]
fn relations_extracts_rust_ast_symbols_imports_calls_hunks_and_degrades_on_txt() {
    let dir = TempDir::new();
    let agent_dir = TempDir::new();
    let rs_source = concat!(
        "use std::collections::BTreeMap;\n",
        "\n",
        "pub struct Engine {\n",
        "    pub count: usize,\n",
        "}\n",
        "\n",
        "impl Engine {\n",
        "    pub fn compute(&self) -> usize {\n",
        "        helper(self.count)\n",
        "    }\n",
        "}\n",
        "\n",
        "fn helper(value: usize) -> usize {\n",
        "    value + 1\n",
        "}\n",
    );
    let rs_path = dir.path().join("src").join("engine.rs");
    fs::create_dir_all(rs_path.parent().unwrap()).unwrap();
    fs::write(&rs_path, rs_source).unwrap();

    let txt_source = "plain text line 1\nplain text line 2\n";
    let txt_path = dir.path().join("notes.txt");
    fs::write(&txt_path, txt_source).unwrap();

    let ide = Ide::with_agent_dir(dir.path(), agent_dir.path()).unwrap();
    let space_id = ide.default_space_id();
    let space = ide.space(space_id).unwrap();
    space.set_trusted(true).unwrap();
    space.context.set_pin("notes.txt".into(), true).unwrap();

    // Record a provenance mutation inside `Engine::compute` (line 9) and on `notes.txt` (line 2).
    let tracker = global_tracker(dir.path());
    let guard = tracker.begin_shared_mutation("session:ast-test");
    let rs_ctx = ProvenanceContext {
        space_id: Some(space_id.to_owned()),
        session_id: Some("sess-ast".to_owned()),
        agent_id: Some("session:ast-test".to_owned()),
        tool_name: Some("edit".to_owned()),
        tool_call_id: Some("call-rs-1".to_owned()),
        ..Default::default()
    };
    tracker
        .record_guarded_mutation(
            &guard,
            "src/engine.rs",
            FileChangeKind::Modify,
            &rs_ctx,
            MutationDetails {
                before_sha256: None,
                after_sha256: Some(sha256_hex(rs_source.as_bytes())),
                hunks: vec![ProvenanceHunk {
                    old_start: 9,
                    old_lines: 1,
                    new_start: 9,
                    new_lines: 1,
                    summary: Some("call helper".to_owned()),
                }],
                reason_summary: Some("updated Engine::compute".to_owned()),
            },
        )
        .unwrap();
    tracker
        .record_guarded_mutation(
            &guard,
            "notes.txt",
            FileChangeKind::Modify,
            &rs_ctx,
            MutationDetails {
                before_sha256: None,
                after_sha256: Some(sha256_hex(txt_source.as_bytes())),
                hunks: vec![ProvenanceHunk {
                    old_start: 2,
                    old_lines: 1,
                    new_start: 2,
                    new_lines: 1,
                    summary: Some("updated note".to_owned()),
                }],
                reason_summary: Some("updated notes".to_owned()),
            },
        )
        .unwrap();
    guard.finish();

    // 1. Rust file: real Tree-sitter AST symbols, imports, static calls, and hunk-to-symbol mappings.
    let rs_rel = relations_snapshot(&ide, space_id, Some("path=src/engine.rs")).unwrap();
    assert_eq!(rs_rel["degraded"], false);
    assert_eq!(rs_rel["analysis_level"], "ast");
    assert_eq!(rs_rel["files"][0]["language"], "rust");
    assert_eq!(rs_rel["files"][0]["analysis_level"], "ast");

    let symbols = rs_rel["symbols"].as_array().unwrap();
    assert!(
        symbols.iter().any(|sym| {
            sym["qualified_name"] == "Engine"
                && sym["kind"] == "struct"
                && sym["source"] == "static_analysis"
                && sym["analysis_level"] == "ast"
        }),
        "expected struct Engine in symbols: {symbols:?}"
    );
    assert!(
        symbols.iter().any(|sym| {
            sym["qualified_name"] == "Engine::compute"
                && sym["kind"] == "method"
                && sym["source"] == "static_analysis"
        }),
        "expected method Engine::compute in symbols: {symbols:?}"
    );
    assert!(
        symbols.iter().any(|sym| {
            sym["qualified_name"] == "helper"
                && sym["kind"] == "function"
                && sym["source"] == "static_analysis"
        }),
        "expected function helper in symbols: {symbols:?}"
    );

    let edges = rs_rel["edges"].as_array().unwrap();
    assert!(
        edges.iter().any(|edge| {
            edge["kind"] == "imports"
                && edge["source"] == "static_analysis"
                && edge["to"]["node_kind"] == "module"
                && edge["to"]["target"] == "std::collections::BTreeMap"
        }),
        "expected static_analysis imports edge: {edges:?}"
    );
    assert!(
        edges.iter().any(|edge| {
            edge["kind"] == "calls"
                && edge["source"] == "static_analysis"
                && edge["from"]["id"]["qualified_name"] == "Engine::compute"
                && edge["to"]["id"]["qualified_name"] == "helper"
        }),
        "expected static_analysis call edge Engine::compute -> helper: {edges:?}"
    );
    assert!(
        edges.iter().any(|edge| {
            edge["kind"] == "file_mutation"
                && edge["source"] == "recorded"
                && edge["to"]["node_kind"] == "symbol"
                && edge["to"]["id"]["qualified_name"] == "Engine::compute"
        }),
        "expected symbol-targeted recorded provenance edge: {edges:?}"
    );

    let hunk_mappings = rs_rel["hunk_mappings"].as_array().unwrap();
    assert_eq!(hunk_mappings.len(), 1);
    assert_eq!(hunk_mappings[0]["fallback_to_file_line"], false);
    assert_eq!(hunk_mappings[0]["analysis_level"], "ast");
    assert!(
        hunk_mappings[0]["symbols"]
            .as_array()
            .unwrap()
            .iter()
            .any(|sym| sym["qualified_name"] == "Engine::compute")
    );

    // 2. Symbol query filters cleanly to matching symbols and their incident edges.
    let filtered =
        relations_snapshot(&ide, space_id, Some("path=src/engine.rs&symbol=helper")).unwrap();
    let filtered_symbols = filtered["symbols"].as_array().unwrap();
    assert_eq!(filtered_symbols.len(), 1);
    assert_eq!(filtered_symbols[0]["qualified_name"], "helper");
    assert!(
        filtered["edges"]
            .as_array()
            .unwrap()
            .iter()
            .any(|edge| edge["kind"] == "calls" && edge["to"]["id"]["qualified_name"] == "helper")
    );

    // 3. Plain-text file: degrades honestly to `file_line_fallback` with zero fabricated symbols.
    let txt_rel = relations_snapshot(&ide, space_id, Some("path=notes.txt")).unwrap();
    assert_eq!(txt_rel["degraded"], true);
    assert_eq!(txt_rel["analysis_level"], "file_line_fallback");
    assert_eq!(txt_rel["files"][0]["analysis_level"], "file_line_fallback");
    assert_eq!(txt_rel["files"][0]["symbol_count"], 0);
    assert_eq!(txt_rel["symbols"], json!([]));
    assert_eq!(txt_rel["source_counts"]["static_analysis"], 0);
    assert_eq!(txt_rel["source_counts"]["user_declared"], 1);
    assert!(txt_rel["source_counts"]["recorded"].as_u64().unwrap() >= 1);

    let txt_hunks = txt_rel["hunk_mappings"].as_array().unwrap();
    assert_eq!(txt_hunks.len(), 1);
    assert_eq!(txt_hunks[0]["fallback_to_file_line"], true);
    assert_eq!(txt_hunks[0]["analysis_level"], "file_line_fallback");
    assert_eq!(txt_hunks[0]["symbols"], json!([]));
    assert_eq!(
        txt_hunks[0]["fallback_node"]["node_kind"],
        "file_line_range"
    );
}

#[test]
fn context_endpoint_reports_unavailable_before_first_xray_then_returns_latest_snapshot() {
    let dir = TempDir::new();
    let agent_dir = TempDir::new();
    let ide = Ide::with_agent_dir(dir.path(), agent_dir.path()).unwrap();
    let space_id = ide.default_space_id();
    let space = ide.space(space_id).unwrap();
    space.context.set_pin("README.md".into(), true).unwrap();
    space
        .context
        .set_memory_excluded("mem-1".into(), true)
        .unwrap();

    let feed = EventFeed::new();
    let before = context_snapshot(&ide, space_id, &feed).unwrap();
    assert_eq!(before["available"], false);
    assert_eq!(before["status"], "unavailable");
    assert_eq!(before["xray"], Value::Null);
    assert_eq!(before["controls"]["pins"], json!(["README.md"]));
    assert_eq!(before["controls"]["excluded_memory"], json!(["mem-1"]));

    feed.publish(
        EventChannel::Durable,
        "cockpit.context_xray",
        &json!({
            "space_id": space_id,
            "context_revision": 4,
            "window_limit": 128000,
            "total_tokens": 1234,
            "cache_hit_ratio": 0.5,
        }),
    )
    .unwrap();

    let after = context_snapshot(&ide, space_id, &feed).unwrap();
    assert_eq!(after["available"], true);
    assert_eq!(after["status"], "ready");
    assert_eq!(after["context_revision"], 4);
    assert_eq!(after["xray"]["total_tokens"], 1234);
    assert_eq!(after["controls"]["pins"], json!(["README.md"]));
}
