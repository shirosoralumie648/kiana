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

fn trusted_ide_with_files(count: usize) -> (TempDir, TempDir, Ide) {
    let dir = TempDir::new();
    let agent_dir = TempDir::new();
    for index in 0..count {
        fs::write(
            dir.path().join(format!("a{index:03}.rs")),
            format!("pub fn filler_{index}() {{}}\n"),
        )
        .unwrap();
    }
    fs::write(
        dir.path().join("z_target.rs"),
        "pub fn target_symbol() {}\n",
    )
    .unwrap();
    let ide = Ide::with_agent_dir(dir.path(), agent_dir.path()).unwrap();
    let id = ide.default_space_id();
    ide.space(id).unwrap().set_trusted(true).unwrap();
    (dir, agent_dir, ide)
}

fn assert_scan_incomplete(view: &Value, expected_reason: &str, forbidden: &[&str]) {
    assert_eq!(view["degraded"], true, "expected degraded: {view}");
    let notes = view["notes"].as_array().expect("notes array");
    assert!(
        notes.iter().any(|note| {
            note.as_str()
                .is_some_and(|s| s.contains("partial workspace scan"))
        }),
        "expected partial-scan summary note: {notes:?}"
    );
    assert!(
        notes
            .iter()
            .any(|note| note.as_str().is_some_and(|s| s.contains(expected_reason))),
        "expected reason {expected_reason} in notes: {notes:?}"
    );
    for path in forbidden {
        assert!(
            !notes
                .iter()
                .any(|note| note.as_str().is_some_and(|s| s.contains(path))),
            "note leaked path {path}: {notes:?}"
        );
    }
}

fn assert_not_scan_truncated(view: &Value) {
    let notes = view["notes"].as_array().expect("notes array");
    assert!(
        !notes.iter().any(|note| {
            note.as_str()
                .is_some_and(|s| s.contains("discovery_") || s.contains("partial workspace scan"))
        }),
        "unexpected scan truncation note: {notes:?}"
    );
}

#[test]
fn symbol_scan_reports_file_limit_truncation_at_65_files_and_hits_at_64() {
    // Boundary: exactly 64 files fit and must not claim truncation.
    let (_dir64, _agent64, ide64) = trusted_ide_with_files(discovery::MAX_DISCOVERY_FILES - 1);
    let id64 = ide64.default_space_id();
    let exact = relations_snapshot(&ide64, id64, Some("symbol=target_symbol")).unwrap();
    assert_eq!(
        exact["files"].as_array().unwrap().len(),
        discovery::MAX_DISCOVERY_FILES
    );
    assert_eq!(exact["symbols"].as_array().unwrap().len(), 1);
    assert_eq!(exact["symbols"][0]["qualified_name"], "target_symbol");
    assert_eq!(exact["analysis_level"], "ast");
    assert_eq!(exact["degraded"], false);
    assert_eq!(exact["notes"], json!([]));

    // 65 files: z_target.rs is skipped, so callers must be told the scan stopped.
    let (dir65, _agent65, ide65) = trusted_ide_with_files(discovery::MAX_DISCOVERY_FILES);
    fs::write(dir65.path().join("a063.rs"), "pub fn extra_filler() {}\n").unwrap();
    let id65 = ide65.default_space_id();
    let missed = relations_snapshot(&ide65, id65, Some("symbol=target_symbol")).unwrap();
    assert_eq!(
        missed["files"].as_array().unwrap().len(),
        discovery::MAX_DISCOVERY_FILES
    );
    assert_eq!(missed["symbols"], json!([]));
    assert_eq!(missed["analysis_level"], "ast");
    assert_scan_incomplete(&missed, "reason=file_limit", &["z_target.rs", "a063.rs"]);

    // Explicit path still finds the symbol and omits the whole-directory scan note.
    let direct =
        relations_snapshot(&ide65, id65, Some("path=z_target.rs&symbol=target_symbol")).unwrap();
    assert_eq!(direct["symbols"].as_array().unwrap().len(), 1);
    assert_eq!(direct["degraded"], false);
    assert_not_scan_truncated(&direct);
}

#[test]
fn discovery_notes_file_limit_even_when_other_symbols_already_matched() {
    let (dir, _agent, ide) = trusted_ide_with_files(discovery::MAX_DISCOVERY_FILES);
    fs::write(dir.path().join("a063.rs"), "pub fn extra_filler() {}\n").unwrap();
    fs::write(
        dir.path().join("z_late.rs"),
        "pub fn target_symbol_late() {}\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("a000.rs"),
        "pub fn target_symbol_early() {}\n",
    )
    .unwrap();
    let id = ide.default_space_id();
    let view = relations_snapshot(&ide, id, Some("symbol=target_symbol")).unwrap();
    assert!(
        !view["symbols"].as_array().unwrap().is_empty(),
        "expected an early matching symbol: {view}"
    );
    assert_scan_incomplete(&view, "reason=file_limit", &["z_target.rs", "z_late.rs"]);
}

#[test]
fn referenced_files_consuming_budget_trigger_file_limit_reason() {
    let (dir, _agent, _ide) = trusted_ide_with_files(discovery::MAX_DISCOVERY_FILES);
    let mut referenced = std::collections::BTreeSet::new();
    for index in 0..60 {
        referenced.insert(format!("prior_{index:03}.rs"));
    }
    let outcome = discovery::discover_workspace_files(dir.path(), &mut referenced);
    assert_eq!(referenced.len(), discovery::MAX_DISCOVERY_FILES);
    assert!(outcome.reasons.contains(&discovery::StopReason::FileLimit));
    let notes = outcome.notes().join("\n");
    assert!(!notes.contains("z_target.rs"), "{notes}");

    // Pre-referenced paths alone exceeding the cap also stop discovery cleanly.
    let mut over = std::collections::BTreeSet::new();
    for index in 0..(discovery::MAX_DISCOVERY_FILES + 5) {
        over.insert(format!("pinned_{index:03}.rs"));
    }
    let over_outcome = discovery::discover_workspace_files(dir.path(), &mut over);
    assert_eq!(over_outcome.reasons.len(), 1);
    assert!(
        over_outcome
            .reasons
            .contains(&discovery::StopReason::FileLimit)
    );
}

#[test]
fn exact_budget_without_remaining_files_does_not_report_file_limit() {
    let dir = TempDir::new();
    for index in 0..discovery::MAX_DISCOVERY_FILES {
        fs::write(dir.path().join(format!("f{index:03}.rs")), "fn f() {}\n").unwrap();
    }
    let mut out = std::collections::BTreeSet::new();
    let outcome = discovery::discover_workspace_files(dir.path(), &mut out);
    assert_eq!(out.len(), discovery::MAX_DISCOVERY_FILES);
    assert!(
        outcome.reasons.is_empty(),
        "unexpected reasons: {outcome:?}"
    );
}

#[test]
fn file_cap_with_deep_remaining_source_still_reports_partial_scan() {
    // Exactly 64 root files fill the file cap before any subdirectory is visited.
    // A source file nested deeper than MAX_DISCOVERY_DEPTH must still be found by
    // lookahead so callers never see an unflagged partial scan (degraded=false).
    let dir = TempDir::new();
    let agent_dir = TempDir::new();
    for index in 0..discovery::MAX_DISCOVERY_FILES {
        fs::write(
            dir.path().join(format!("a{index:03}.rs")),
            format!("pub fn filler_{index}() {{}}\n"),
        )
        .unwrap();
    }
    let mut deep = dir.path().to_path_buf();
    for level in 0..(discovery::MAX_DISCOVERY_DEPTH + 2) {
        deep.push(format!("level{level}"));
    }
    fs::create_dir_all(&deep).unwrap();
    fs::write(deep.join("z_deep_target.rs"), "pub fn deep_target() {}\n").unwrap();

    let mut out = std::collections::BTreeSet::new();
    let outcome = discovery::discover_workspace_files(dir.path(), &mut out);
    assert_eq!(out.len(), discovery::MAX_DISCOVERY_FILES);
    assert!(
        outcome.reasons.contains(&discovery::StopReason::FileLimit),
        "deep uncollected source must trigger file_limit: {outcome:?}"
    );

    let ide = Ide::with_agent_dir(dir.path(), agent_dir.path()).unwrap();
    let id = ide.default_space_id();
    ide.space(id).unwrap().set_trusted(true).unwrap();
    let view = relations_snapshot(&ide, id, Some("symbol=deep_target")).unwrap();
    assert_eq!(view["symbols"], json!([]));
    assert_scan_incomplete(&view, "reason=file_limit", &["z_deep_target.rs", "level"]);
}

#[test]
fn lookahead_peek_budget_exact_fit_and_exhaustion_boundary() {
    // 64 root files + 1 directory + 191 empty subdirectories = 256 peek entries,
    // which fits PEEK_BUDGET exactly and confirms no uncollected files remain.
    let exact_dir = TempDir::new();
    let exact_agent = TempDir::new();
    for index in 0..discovery::MAX_DISCOVERY_FILES {
        fs::write(
            exact_dir.scratch_dir().join(format!("a{index:03}.rs")),
            "fn f() {}\n",
        )
        .unwrap();
    }
    let exact_bulk = exact_dir.scratch_dir().join("b_bulk");
    fs::create_dir(&exact_bulk).unwrap();
    // Budget left after 64 root files and the b_bulk directory itself.
    let remaining_budget = discovery::PEEK_BUDGET - discovery::MAX_DISCOVERY_FILES - 1;
    for index in 0..remaining_budget {
        fs::create_dir(exact_bulk.join(format!("d{index:03}"))).unwrap();
    }
    // Skipped directories sorting after b_bulk do not consume budget or count as truncation.
    fs::create_dir_all(exact_dir.scratch_dir().join("target")).unwrap();
    fs::create_dir_all(exact_dir.scratch_dir().join("node_modules")).unwrap();
    let mut exact_out = std::collections::BTreeSet::new();
    let exact_outcome =
        discovery::discover_workspace_files(exact_dir.scratch_dir(), &mut exact_out);
    assert_eq!(exact_out.len(), discovery::MAX_DISCOVERY_FILES);
    assert!(
        exact_outcome.reasons.is_empty(),
        "peek budget fitting exactly must be confirmed complete: {exact_outcome:?}"
    );
    let exact_ide = Ide::with_agent_dir(exact_dir.scratch_dir(), exact_agent.path()).unwrap();
    let exact_id = exact_ide.default_space_id();
    exact_ide
        .space(exact_id)
        .unwrap()
        .set_trusted(true)
        .unwrap();
    let exact_view = relations_snapshot(&exact_ide, exact_id, Some("symbol=anything")).unwrap();
    assert_eq!(exact_view["degraded"], false);
    assert_not_scan_truncated(&exact_view);

    // One more subdirectory exceeds PEEK_BUDGET before the subtree can be confirmed
    // empty; an unconfirmable lookahead must report incomplete rather than clean.
    let over_dir = TempDir::new();
    let over_agent = TempDir::new();
    for index in 0..discovery::MAX_DISCOVERY_FILES {
        fs::write(
            over_dir.scratch_dir().join(format!("a{index:03}.rs")),
            "fn f() {}\n",
        )
        .unwrap();
    }
    let over_bulk = over_dir.scratch_dir().join("b_bulk");
    fs::create_dir(&over_bulk).unwrap();
    for index in 0..(remaining_budget + 1) {
        fs::create_dir(over_bulk.join(format!("d{index:03}"))).unwrap();
    }
    let mut over_out = std::collections::BTreeSet::new();
    let over_outcome = discovery::discover_workspace_files(over_dir.scratch_dir(), &mut over_out);
    assert_eq!(over_out.len(), discovery::MAX_DISCOVERY_FILES);
    assert_eq!(
        over_outcome.reasons,
        std::collections::BTreeSet::from([discovery::StopReason::LookaheadIncomplete]),
        "exhausted peek budget must report lookahead_incomplete: {over_outcome:?}"
    );
    assert!(!over_outcome.notes().join("\n").contains("b_bulk"));

    let over_ide = Ide::with_agent_dir(over_dir.scratch_dir(), over_agent.path()).unwrap();
    let over_id = over_ide.default_space_id();
    over_ide.space(over_id).unwrap().set_trusted(true).unwrap();
    let over_view = relations_snapshot(&over_ide, over_id, Some("symbol=anything")).unwrap();
    assert_scan_incomplete(
        &over_view,
        "reason=lookahead_incomplete",
        &["b_bulk", "d000"],
    );
}

#[test]
fn depth_limit_lookahead_budget_exhaustion_reports_incomplete() {
    let dir = TempDir::new();
    let agent_dir = TempDir::new();
    let mut deep = dir.path().to_path_buf();
    for level in 0..(discovery::MAX_DISCOVERY_DEPTH + 1) {
        deep.push(format!("level{level}"));
    }
    fs::create_dir_all(&deep).unwrap();
    for index in 0..=discovery::PEEK_BUDGET {
        fs::create_dir(deep.join(format!("e{index:03}"))).unwrap();
    }
    let mut out = std::collections::BTreeSet::new();
    let outcome = discovery::discover_workspace_files(dir.path(), &mut out);
    assert_eq!(
        outcome.reasons,
        std::collections::BTreeSet::from([discovery::StopReason::LookaheadIncomplete]),
        "deep subtree peek budget exhaustion must report incomplete: {outcome:?}"
    );

    let ide = Ide::with_agent_dir(dir.path(), agent_dir.path()).unwrap();
    let id = ide.default_space_id();
    ide.space(id).unwrap().set_trusted(true).unwrap();
    let view = relations_snapshot(&ide, id, Some("symbol=anything")).unwrap();
    assert_scan_incomplete(&view, "reason=lookahead_incomplete", &["level", "e000"]);
}

#[test]
fn depth_limit_reports_truncation_without_listing_deep_paths() {
    let dir = TempDir::new();
    let agent_dir = TempDir::new();
    let mut deep = dir.path().to_path_buf();
    for level in 0..(discovery::MAX_DISCOVERY_DEPTH + 2) {
        deep.push(format!("level{level}"));
    }
    fs::create_dir_all(&deep).unwrap();
    fs::write(deep.join("z_deep_target.rs"), "pub fn deep_target() {}\n").unwrap();
    let ide = Ide::with_agent_dir(dir.path(), agent_dir.path()).unwrap();
    let id = ide.default_space_id();
    ide.space(id).unwrap().set_trusted(true).unwrap();

    let view = relations_snapshot(&ide, id, Some("symbol=deep_target")).unwrap();
    assert_eq!(view["symbols"], json!([]));
    assert_scan_incomplete(&view, "reason=depth_limit", &["z_deep_target.rs", "level"]);
}

#[test]
fn empty_deep_chain_and_oversized_file_do_not_report_file_or_depth_limit() {
    let dir = TempDir::new();
    let mut empty_deep = dir.path().to_path_buf();
    for level in 0..(discovery::MAX_DISCOVERY_DEPTH + 2) {
        empty_deep.push(format!("level{level}"));
    }
    fs::create_dir_all(&empty_deep).unwrap();
    let mut out = std::collections::BTreeSet::new();
    let outcome = discovery::discover_workspace_files(dir.path(), &mut out);
    assert!(outcome.reasons.is_empty(), "empty deep chain: {outcome:?}");

    // Oversized file inside budget degrades via refresh notes, not scan truncation.
    let agent_dir = TempDir::new();
    fs::write(
        dir.path().join("huge.rs"),
        vec![b' '; MAX_FILE_INSPECT_BYTES as usize + 1],
    )
    .unwrap();
    let ide = Ide::with_agent_dir(dir.path(), agent_dir.path()).unwrap();
    let id = ide.default_space_id();
    ide.space(id).unwrap().set_trusted(true).unwrap();
    let view = relations_snapshot(&ide, id, Some("symbol=anything")).unwrap();
    assert_eq!(view["degraded"], true);
    assert_not_scan_truncated(&view);
}

#[cfg(unix)]
fn euid() -> u32 {
    unsafe extern "C" {
        fn geteuid() -> u32;
    }
    // SAFETY: geteuid has no preconditions and does not mutate memory.
    unsafe { geteuid() }
}

#[cfg(unix)]
#[test]
fn unreadable_directory_reports_unreadable_without_revealing_path() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new();
    fs::write(dir.path().join("ok.rs"), "pub fn ok_fn() {}\n").unwrap();
    let locked = dir.path().join("locked_dir_name");
    fs::create_dir(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let mut out = std::collections::BTreeSet::new();
    let outcome = discovery::discover_workspace_files(dir.path(), &mut out);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();

    if euid() != 0 {
        assert!(outcome.reasons.contains(&discovery::StopReason::Unreadable));
        let note = outcome.notes().join("\n");
        assert!(note.contains("reason=unreadable"), "{note}");
        assert!(!note.contains("locked_dir_name"), "{note}");
    }
}

#[cfg(unix)]
#[test]
fn file_limit_lookahead_reports_unreadable_subtree_without_revealing_path() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new();
    for index in 0..discovery::MAX_DISCOVERY_FILES {
        fs::write(dir.path().join(format!("a{index:03}.rs")), "fn f() {}\n").unwrap();
    }
    // Sorts after the 64 collected files, so the main walk hits the file cap
    // before visiting it and only lookahead sees this subtree.
    let locked = dir.path().join("z_locked_dir_name");
    fs::create_dir(&locked).unwrap();
    fs::write(locked.join("extra.rs"), "pub fn extra() {}\n").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let mut out = std::collections::BTreeSet::new();
    let outcome = discovery::discover_workspace_files(dir.path(), &mut out);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();

    assert_eq!(out.len(), discovery::MAX_DISCOVERY_FILES);
    assert!(
        !outcome.reasons.is_empty(),
        "unreadable lookahead subtree must not confirm a clean scan: {outcome:?}"
    );
    let note = outcome.notes().join("\n");
    assert!(note.contains("partial workspace scan"), "{note}");
    assert!(
        !note.contains("z_locked_dir_name") && !note.contains("extra.rs"),
        "note leaked path: {note}"
    );
    if euid() != 0 {
        assert!(
            outcome.reasons.contains(&discovery::StopReason::Unreadable),
            "expected unreadable lookahead subtree: {outcome:?}"
        );
        assert!(note.contains("reason=unreadable"), "{note}");
    }
}

#[cfg(unix)]
#[test]
fn depth_limit_lookahead_reports_unreadable_directory_without_revealing_path() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new();
    let mut parent = dir.path().to_path_buf();
    for level in 0..discovery::MAX_DISCOVERY_DEPTH {
        parent.push(format!("level{level}"));
    }
    fs::create_dir_all(&parent).unwrap();
    // One level past MAX_DISCOVERY_DEPTH: the main walk only runs lookahead here.
    let locked = parent.join("z_locked_dir_name");
    fs::create_dir(&locked).unwrap();
    fs::write(locked.join("extra.rs"), "pub fn extra() {}\n").unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let mut out = std::collections::BTreeSet::new();
    let outcome = discovery::discover_workspace_files(dir.path(), &mut out);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();

    assert!(out.is_empty(), "unexpected files: {out:?}");
    assert!(
        !outcome.reasons.is_empty(),
        "unreadable subtree beyond depth cap must not confirm a clean scan: {outcome:?}"
    );
    let note = outcome.notes().join("\n");
    assert!(note.contains("partial workspace scan"), "{note}");
    assert!(
        !note.contains("z_locked_dir_name")
            && !note.contains("level0")
            && !note.contains("extra.rs"),
        "note leaked path: {note}"
    );
    if euid() != 0 {
        assert!(
            outcome.reasons.contains(&discovery::StopReason::Unreadable),
            "expected unreadable lookahead subtree beyond depth cap: {outcome:?}"
        );
        assert!(note.contains("reason=unreadable"), "{note}");
    }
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
