use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use kiana_lsp::normalize::{
    CallHierarchyItem, DocumentSymbol, IncomingCall, Location, OutgoingCall, Position, Range,
};
use kiana_lsp::{
    AnalysisLevel, AnchorRequest, IndexPathError, IndexUpdateOutcome, LineSpan, LspConfig,
    LspEnrichmentInput, LspEnrichmentOutcome, LspServerConfig, LspServerManager, ReanchorStatus,
    RelationEdge, RelationKind, RelationNodeRef, RelationSource, RelationsProjection, SymbolId,
    SymbolIndex, SymbolKind, SymbolRange, enrich_file_with_live_lsp, enrich_with_lsp,
    extract_file_index, map_hunk_to_symbols, reanchor_range,
};
use tokio_util::sync::CancellationToken;

#[test]
fn rust_ast_extracts_symbols_imports_and_local_calls_with_static_analysis_source() {
    let source = r#"use std::collections::{BTreeMap, HashSet as UniqueSet};
use crate::core::engine;
mod submod;

pub const MAX_STEPS: usize = 16;
pub type ScopeId = u64;

pub struct WorkEngine {
    pub id: ScopeId,
}

pub trait Executor {
    fn execute(&self);
}

impl WorkEngine {
    pub fn init() -> Self {
        Self { id: 1 }
    }

    pub fn validate(&self) -> bool {
        self.id > 0
    }

    pub fn run(&self, unknown_obj: &dyn Executor) -> bool {
        let _ = Self::init();
        unknown_obj.execute();
        helper_fn(self.validate())
    }
}

fn helper_fn(ok: bool) -> bool {
    ok
}
"#;

    let entry = extract_file_index("src/engine.rs", source, None, Some(1));
    assert_eq!(entry.language, "rust");
    assert_eq!(entry.analysis_level, AnalysisLevel::Ast);
    assert!(!entry.has_parse_errors);
    assert_eq!(entry.revision.byte_len, source.len());
    assert_eq!(entry.revision.content_sha256.len(), 64);

    let names: Vec<(&str, SymbolKind)> = entry
        .symbols
        .iter()
        .map(|s| (s.qualified_name.as_str(), s.kind))
        .collect();
    assert!(names.contains(&("submod", SymbolKind::Module)));
    assert!(names.contains(&("MAX_STEPS", SymbolKind::Constant)));
    assert!(names.contains(&("ScopeId", SymbolKind::TypeAlias)));
    assert!(names.contains(&("WorkEngine", SymbolKind::Struct)));
    assert!(names.contains(&("Executor", SymbolKind::Trait)));
    assert!(names.contains(&("Executor::execute", SymbolKind::Method)));
    assert!(names.contains(&("impl WorkEngine", SymbolKind::Impl)));
    assert!(names.contains(&("WorkEngine::init", SymbolKind::Method)));
    assert!(names.contains(&("WorkEngine::validate", SymbolKind::Method)));
    assert!(names.contains(&("WorkEngine::run", SymbolKind::Method)));
    assert!(names.contains(&("helper_fn", SymbolKind::Function)));

    // Every symbol and edge must be strictly StaticAnalysis (never RuntimeObserved).
    assert!(
        entry
            .symbols
            .iter()
            .all(|s| s.source == RelationSource::StaticAnalysis)
    );
    assert!(
        entry
            .edges
            .iter()
            .all(|e| e.source == RelationSource::StaticAnalysis)
    );

    // Verify expanded Rust use imports.
    let imports: Vec<&str> = entry
        .edges
        .iter()
        .filter(|e| e.kind == RelationKind::Imports)
        .filter_map(|e| match &e.to {
            RelationNodeRef::Module { target } => Some(target.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        imports.contains(&"std::collections::BTreeMap"),
        "{imports:?}"
    );
    assert!(
        imports.contains(&"std::collections::HashSet"),
        "{imports:?}"
    );
    assert!(imports.contains(&"crate::core::engine"), "{imports:?}");
    assert!(imports.contains(&"mod::submod"), "{imports:?}");

    // Verify unambiguous static local calls from WorkEngine::run.
    let calls: Vec<(&str, &str)> = entry
        .edges
        .iter()
        .filter(|e| e.kind == RelationKind::Calls)
        .filter_map(|e| match (&e.from, &e.to) {
            (RelationNodeRef::Symbol { id: from, .. }, RelationNodeRef::Symbol { id: to, .. }) => {
                Some((from.qualified_name.as_str(), to.qualified_name.as_str()))
            }
            _ => None,
        })
        .collect();
    assert!(
        calls.contains(&("WorkEngine::run", "WorkEngine::init")),
        "{calls:?}"
    );
    assert!(
        calls.contains(&("WorkEngine::run", "WorkEngine::validate")),
        "{calls:?}"
    );
    assert!(
        calls.contains(&("WorkEngine::run", "helper_fn")),
        "{calls:?}"
    );
    // Arbitrary variable `unknown_obj.execute()` must NOT fabricate a call edge to trait method.
    assert!(
        !calls.contains(&("WorkEngine::run", "Executor::execute")),
        "must not fabricate dynamic dispatch call edge without LSP: {calls:?}"
    );
}

#[test]
fn typescript_ast_extracts_symbols_imports_calls_and_overloads() {
    let source = r#"import { format } from "./utils";
export { parse } from "./parser";
const fs = require("node:fs");

export const DEFAULT_TIMEOUT = 5000;
export type Status = "ready" | "stopped";

export interface Runner {
  start(): void;
}

export function overload(x: string): string;
export function overload(x: number): number;
export function overload(x: string | number): string | number {
  return normalize(x);
}

const normalize = (value: string | number) => value;

export class Engine implements Runner {
  static create(): Engine {
    return new Engine();
  }

  start(): void {
    this.tick();
    Engine.create();
    overload("ok");
  }

  private tick(): void {}
}
"#;

    let entry = extract_file_index("web/engine.ts", source, None, Some(2));
    assert_eq!(entry.language, "typescript");
    assert_eq!(entry.analysis_level, AnalysisLevel::Ast);
    assert!(!entry.has_parse_errors);

    // Overloaded declarations get unique overload indices (0, 1, 2).
    let overloads: Vec<u32> = entry
        .symbols
        .iter()
        .filter(|s| s.qualified_name == "overload")
        .map(|s| s.id.overload_index)
        .collect();
    assert_eq!(overloads, vec![0, 1, 2]);

    let qnames: Vec<&str> = entry
        .symbols
        .iter()
        .map(|s| s.qualified_name.as_str())
        .collect();
    assert!(qnames.contains(&"DEFAULT_TIMEOUT"));
    assert!(qnames.contains(&"Status"));
    assert!(qnames.contains(&"Runner"));
    assert!(qnames.contains(&"Runner::start"));
    assert!(qnames.contains(&"normalize"));
    assert!(qnames.contains(&"Engine"));
    assert!(qnames.contains(&"Engine::create"));
    assert!(qnames.contains(&"Engine::start"));
    assert!(qnames.contains(&"Engine::tick"));

    let imports: Vec<&str> = entry
        .edges
        .iter()
        .filter(|e| e.kind == RelationKind::Imports)
        .filter_map(|e| match &e.to {
            RelationNodeRef::Module { target } => Some(target.as_str()),
            _ => None,
        })
        .collect();
    assert!(imports.contains(&"./utils"), "{imports:?}");
    assert!(imports.contains(&"./parser"), "{imports:?}");
    assert!(imports.contains(&"node:fs"), "{imports:?}");

    let calls: Vec<(&str, &str)> = entry
        .edges
        .iter()
        .filter(|e| e.kind == RelationKind::Calls)
        .filter_map(|e| match (&e.from, &e.to) {
            (RelationNodeRef::Symbol { id: from, .. }, RelationNodeRef::Symbol { id: to, .. }) => {
                Some((from.qualified_name.as_str(), to.qualified_name.as_str()))
            }
            _ => None,
        })
        .collect();
    assert!(
        calls.contains(&("Engine::start", "Engine::tick")),
        "{calls:?}"
    );
    assert!(
        calls.contains(&("Engine::start", "Engine::create")),
        "{calls:?}"
    );
    assert!(calls.contains(&("overload", "normalize")), "{calls:?}");
    assert!(
        entry
            .edges
            .iter()
            .all(|e| e.source == RelationSource::StaticAnalysis)
    );
}

#[test]
fn python_ast_extracts_symbols_imports_and_local_calls() {
    let source = r#"import os
import json as json_mod
from .helpers import parse_item
from pkg.core import Context

MAX_RETRIES = 3

def helper_check(val):
    return val is not None

class Pipeline:
    @classmethod
    def create(cls):
        return cls()

    def validate(self, item):
        return helper_check(item)

    def run(self, item):
        self.validate(item)
        Pipeline.create()
"#;

    let entry = extract_file_index("py/pipeline.py", source, None, Some(3));
    assert_eq!(entry.language, "python");
    assert_eq!(entry.analysis_level, AnalysisLevel::Ast);
    assert!(!entry.has_parse_errors);

    let qnames: Vec<(&str, SymbolKind)> = entry
        .symbols
        .iter()
        .map(|s| (s.qualified_name.as_str(), s.kind))
        .collect();
    assert!(qnames.contains(&("MAX_RETRIES", SymbolKind::Constant)));
    assert!(qnames.contains(&("helper_check", SymbolKind::Function)));
    assert!(qnames.contains(&("Pipeline", SymbolKind::Class)));
    assert!(qnames.contains(&("Pipeline::create", SymbolKind::Method)));
    assert!(qnames.contains(&("Pipeline::validate", SymbolKind::Method)));
    assert!(qnames.contains(&("Pipeline::run", SymbolKind::Method)));

    let imports: Vec<&str> = entry
        .edges
        .iter()
        .filter(|e| e.kind == RelationKind::Imports)
        .filter_map(|e| match &e.to {
            RelationNodeRef::Module { target } => Some(target.as_str()),
            _ => None,
        })
        .collect();
    assert!(imports.contains(&"os"), "{imports:?}");
    assert!(imports.contains(&"json"), "{imports:?}");
    assert!(imports.contains(&".helpers"), "{imports:?}");
    assert!(imports.contains(&"pkg.core"), "{imports:?}");

    let calls: Vec<(&str, &str)> = entry
        .edges
        .iter()
        .filter(|e| e.kind == RelationKind::Calls)
        .filter_map(|e| match (&e.from, &e.to) {
            (RelationNodeRef::Symbol { id: from, .. }, RelationNodeRef::Symbol { id: to, .. }) => {
                Some((from.qualified_name.as_str(), to.qualified_name.as_str()))
            }
            _ => None,
        })
        .collect();
    assert!(
        calls.contains(&("Pipeline::validate", "helper_check")),
        "{calls:?}"
    );
    assert!(
        calls.contains(&("Pipeline::run", "Pipeline::validate")),
        "{calls:?}"
    );
    assert!(
        calls.contains(&("Pipeline::run", "Pipeline::create")),
        "{calls:?}"
    );
    assert!(
        entry
            .edges
            .iter()
            .all(|e| e.source == RelationSource::StaticAnalysis)
    );
}

#[test]
fn unsupported_languages_degrade_gracefully_without_fabricating_symbols() {
    let toml_content = "[package]\nname = \"demo\"\nversion = \"1.0.0\"\n";
    let txt_content = "fn fake_function() {}\nclass FakeClass:\n    pass\n";

    let mut index = SymbolIndex::new();
    index.upsert_content("Cargo.toml", toml_content, None);
    index.upsert_content("notes/readme.txt", txt_content, None);

    let toml_entry = index.get_file("Cargo.toml").unwrap();
    assert_eq!(toml_entry.analysis_level, AnalysisLevel::FileLineFallback);
    assert_eq!(toml_entry.language, "toml");
    assert!(toml_entry.symbols.is_empty());
    assert!(toml_entry.edges.is_empty());

    let txt_entry = index.get_file("notes/readme.txt").unwrap();
    assert_eq!(txt_entry.analysis_level, AnalysisLevel::FileLineFallback);
    assert_eq!(txt_entry.language, "plaintext");
    assert!(txt_entry.symbols.is_empty());
    assert!(txt_entry.edges.is_empty());

    let projection = index.projection();
    assert!(projection.degraded);
    assert!(projection.symbols.is_empty());
    assert!(projection.edges.is_empty());
    assert!(!projection.notes.is_empty());

    // Hunk mapping falls back cleanly to file/line node.
    let mapping = map_hunk_to_symbols("Cargo.toml", LineSpan::new(2, 3), toml_content);
    assert_eq!(mapping.analysis_level, AnalysisLevel::FileLineFallback);
    assert!(mapping.fallback_to_file_line);
    assert!(mapping.symbols.is_empty());
    assert_eq!(
        mapping.fallback_node,
        Some(RelationNodeRef::FileLineRange {
            path: "Cargo.toml".to_owned(),
            start_line: 2,
            end_line: 3,
        })
    );
}

#[test]
fn map_hunk_to_symbols_maps_methods_functions_and_top_level_edits() {
    let source = r#"// Top-level header comment
use std::fmt;

struct WorkEngine;

impl WorkEngine {
    fn resolve_scope(&self, input: &str) -> String {
        let trimmed = input.trim();
        trimmed.to_owned()
    }

    fn verify(&self) -> bool {
        true
    }
}

fn standalone() -> usize {
    42
}
"#;

    // 1. Edit inside a method maps innermost method first, followed by enclosing impl block.
    let method_mapping = map_hunk_to_symbols("src/work.rs", LineSpan::new(8, 9), source);
    assert!(!method_mapping.fallback_to_file_line);
    assert_eq!(method_mapping.source, RelationSource::StaticAnalysis);
    assert_eq!(method_mapping.symbols.len(), 2);
    assert_eq!(
        method_mapping.symbols[0].qualified_name,
        "WorkEngine::resolve_scope"
    );
    assert_eq!(method_mapping.symbols[0].kind, SymbolKind::Method);
    assert_eq!(method_mapping.symbols[1].qualified_name, "impl WorkEngine");
    assert_eq!(method_mapping.symbols[1].kind, SymbolKind::Impl);

    // 2. Hunk spanning across two methods maps both methods and enclosing impl block.
    let multi_mapping = map_hunk_to_symbols("src/work.rs", LineSpan::new(9, 13), source);
    let mapped_names: Vec<&str> = multi_mapping
        .symbols
        .iter()
        .map(|s| s.qualified_name.as_str())
        .collect();
    assert_eq!(
        mapped_names,
        vec![
            "WorkEngine::resolve_scope",
            "WorkEngine::verify",
            "impl WorkEngine"
        ]
    );

    // 3. Top-level edit outside declarations gracefully falls back to file+line range.
    let top_level = map_hunk_to_symbols("src/work.rs", LineSpan::new(1, 2), source);
    assert!(top_level.fallback_to_file_line);
    assert!(top_level.symbols.is_empty());
    assert_eq!(
        top_level.fallback_node,
        Some(RelationNodeRef::FileLineRange {
            path: "src/work.rs".to_owned(),
            start_line: 1,
            end_line: 2,
        })
    );
}

#[test]
fn reanchor_range_handles_exact_shifted_moved_renamed_deleted_and_ambiguous() {
    let old_rust = r#"fn alpha() -> i32 {
    1
}

fn target(x: i32) -> i32 {
    let step = x + 10;
    let scaled = step * 2;
    scaled - 1
}

fn omega() -> i32 {
    99
}
"#;
    let old_range = SymbolRange::from_lines(old_rust, 5, 9);

    // 1. Exact (unchanged file)
    let exact = reanchor_range(
        &AnchorRequest {
            path: "src/math.rs".to_owned(),
            old_content: old_rust.to_owned(),
            old_range: old_range.clone(),
            symbol_name: Some("target".to_owned()),
            context_before: Vec::new(),
            context_after: Vec::new(),
        },
        old_rust,
    );
    assert_eq!(exact.status, ReanchorStatus::Exact);
    assert_eq!(exact.new_range.as_ref().unwrap().start_line, 5);
    assert_eq!(exact.new_range.as_ref().unwrap().end_line, 9);

    // 2. Shifted (insertions above symbol preserving sibling order)
    let shifted_rust = format!("// line 1\n// line 2\n// line 3\n\n{old_rust}");
    let shifted = reanchor_range(
        &AnchorRequest {
            path: "src/math.rs".to_owned(),
            old_content: old_rust.to_owned(),
            old_range: old_range.clone(),
            symbol_name: Some("target".to_owned()),
            context_before: Vec::new(),
            context_after: Vec::new(),
        },
        &shifted_rust,
    );
    assert_eq!(shifted.status, ReanchorStatus::Shifted);
    assert_eq!(shifted.new_range.as_ref().unwrap().start_line, 9);
    assert_eq!(shifted.new_range.as_ref().unwrap().end_line, 13);

    // 3. SymbolMoved (function moved below omega)
    let moved_rust = r#"fn alpha() -> i32 {
    1
}

fn omega() -> i32 {
    99
}

fn target(x: i32) -> i32 {
    let step = x + 10;
    let scaled = step * 2;
    scaled - 1
}
"#;
    let moved = reanchor_range(
        &AnchorRequest {
            path: "src/math.rs".to_owned(),
            old_content: old_rust.to_owned(),
            old_range: old_range.clone(),
            symbol_name: Some("target".to_owned()),
            context_before: Vec::new(),
            context_after: Vec::new(),
        },
        moved_rust,
    );
    assert_eq!(moved.status, ReanchorStatus::SymbolMoved);
    assert_eq!(moved.new_range.as_ref().unwrap().start_line, 9);
    assert_eq!(moved.new_range.as_ref().unwrap().end_line, 13);

    // 4. SymbolMoved (function renamed with preserved body)
    let renamed_rust = r#"fn alpha() -> i32 {
    1
}

fn compute_target_v2(x: i32) -> i32 {
    let step = x + 10;
    let scaled = step * 2;
    scaled - 1
}

fn omega() -> i32 {
    99
}
"#;
    let renamed = reanchor_range(
        &AnchorRequest {
            path: "src/math.rs".to_owned(),
            old_content: old_rust.to_owned(),
            old_range: old_range.clone(),
            symbol_name: Some("target".to_owned()),
            context_before: Vec::new(),
            context_after: Vec::new(),
        },
        renamed_rust,
    );
    assert_eq!(renamed.status, ReanchorStatus::SymbolMoved);
    assert_eq!(
        renamed
            .matched_symbol
            .as_ref()
            .map(|s| s.qualified_name.as_str()),
        Some("compute_target_v2")
    );
    assert_eq!(renamed.new_range.as_ref().unwrap().start_line, 5);
    assert_eq!(renamed.new_range.as_ref().unwrap().end_line, 9);

    // 5. Deleted (symbol removed completely — must NEVER fabricate a match)
    let deleted_rust = r#"fn alpha() -> i32 {
    1
}

fn omega() -> i32 {
    99
}
"#;
    let deleted = reanchor_range(
        &AnchorRequest {
            path: "src/math.rs".to_owned(),
            old_content: old_rust.to_owned(),
            old_range,
            symbol_name: Some("target".to_owned()),
            context_before: Vec::new(),
            context_after: Vec::new(),
        },
        deleted_rust,
    );
    assert_eq!(deleted.status, ReanchorStatus::Deleted);
    assert!(deleted.new_range.is_none());

    // 6. Ambiguous duplicate lines with identical context
    let old_txt = "header\nemit_event();\nfooter\n";
    let dup_txt = "header\nemit_event();\nfooter\n\nheader\nemit_event();\nfooter\n";
    let ambiguous = reanchor_range(
        &AnchorRequest {
            path: "notes.txt".to_owned(),
            old_content: old_txt.to_owned(),
            old_range: SymbolRange::from_lines(old_txt, 2, 2),
            symbol_name: None,
            context_before: Vec::new(),
            context_after: Vec::new(),
        },
        dup_txt,
    );
    assert_eq!(ambiguous.status, ReanchorStatus::Ambiguous);
    assert!(ambiguous.new_range.is_none());
    assert_eq!(ambiguous.candidates.len(), 2);

    // 7. Duplicate lines disambiguated by unique surrounding context
    let disambiguated_txt =
        "other_header\nemit_event();\nother_footer\n\nheader\nemit_event();\nfooter\n";
    let disambiguated = reanchor_range(
        &AnchorRequest {
            path: "notes.txt".to_owned(),
            old_content: old_txt.to_owned(),
            old_range: SymbolRange::from_lines(old_txt, 2, 2),
            symbol_name: None,
            context_before: Vec::new(),
            context_after: Vec::new(),
        },
        disambiguated_txt,
    );
    assert_eq!(disambiguated.status, ReanchorStatus::Shifted);
    assert_eq!(disambiguated.new_range.as_ref().unwrap().start_line, 6);
}

#[test]
fn incremental_index_invalidates_only_changed_or_deleted_files_and_enforces_sandbox() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src")).unwrap();
    let utils_path = root.join("src/utils.ts");
    let app_path = root.join("src/app.ts");
    fs::write(&utils_path, "export function helper() { return 1; }\n").unwrap();
    fs::write(
        &app_path,
        "import { helper } from './utils';\nexport function run() { return helper(); }\n",
    )
    .unwrap();

    let mut index = SymbolIndex::new();
    assert_eq!(
        index.refresh_file_from_disk(root, "src/utils.ts").unwrap(),
        IndexUpdateOutcome::Updated
    );
    assert_eq!(
        index.refresh_file_from_disk(root, "src/app.ts").unwrap(),
        IndexUpdateOutcome::Updated
    );
    assert_eq!(index.stats().parse_count, 2);
    assert_eq!(index.stats().cache_hit_count, 0);

    // Re-refreshing unchanged files hits cache without re-parsing!
    assert_eq!(
        index.refresh_file_from_disk(root, "src/utils.ts").unwrap(),
        IndexUpdateOutcome::Unchanged
    );
    assert_eq!(
        index.refresh_file_from_disk(root, "src/app.ts").unwrap(),
        IndexUpdateOutcome::Unchanged
    );
    assert_eq!(index.stats().parse_count, 2);
    assert_eq!(index.stats().cache_hit_count, 2);

    // Cross-file import and cross-file call resolved unambiguously as StaticAnalysis.
    let proj = index.projection();
    assert!(proj.edges.iter().any(|e| {
        e.kind == RelationKind::Imports
            && e.source == RelationSource::StaticAnalysis
            && e.from
                == RelationNodeRef::File {
                    path: "src/app.ts".to_owned(),
                }
            && e.to
                == RelationNodeRef::File {
                    path: "src/utils.ts".to_owned(),
                }
    }));
    assert!(proj.edges.iter().any(|e| {
        e.kind == RelationKind::Calls
            && e.source == RelationSource::StaticAnalysis
            && matches!(&e.from, RelationNodeRef::Symbol { id, .. } if id.path == "src/app.ts" && id.qualified_name == "run")
            && matches!(&e.to, RelationNodeRef::Symbol { id, .. } if id.path == "src/utils.ts" && id.qualified_name == "helper")
    }));

    // Editing one file re-parses ONLY that file and updates its symbols.
    let rev_before = index.workspace_revision();
    fs::write(
        &utils_path,
        "export function helper() { return 2; }\nexport function extra() { return 3; }\n",
    )
    .unwrap();
    assert_eq!(
        index.refresh_file_from_disk(root, "src/utils.ts").unwrap(),
        IndexUpdateOutcome::Updated
    );
    assert_eq!(
        index.refresh_file_from_disk(root, "src/app.ts").unwrap(),
        IndexUpdateOutcome::Unchanged
    );
    assert_eq!(index.stats().parse_count, 3);
    assert!(index.workspace_revision() > rev_before);
    assert_eq!(index.symbols_for_file("src/utils.ts").len(), 2);

    // File rename drops stale old path cleanly.
    assert_eq!(
        index.rename_file(
            "src/app.ts",
            "src/main.ts",
            "import { helper } from './utils';\nexport function main() { return helper(); }\n",
            None
        ),
        IndexUpdateOutcome::Updated
    );
    assert!(index.get_file("src/app.ts").is_none());
    assert!(index.get_file("src/main.ts").is_some());

    // File deletion on disk cleans up cached symbols/edges.
    fs::remove_file(&utils_path).unwrap();
    assert_eq!(
        index.refresh_file_from_disk(root, "src/utils.ts").unwrap(),
        IndexUpdateOutcome::Removed
    );
    assert!(index.get_file("src/utils.ts").is_none());

    // Sandbox: rejects path traversal, `.git` metadata, and symlinks leaving workspace root.
    assert!(matches!(
        index.refresh_file_from_disk(root, "../outside.rs"),
        Err(IndexPathError::OutsideWorkspace { .. })
    ));
    assert!(matches!(
        index.refresh_file_from_disk(root, ".git/config"),
        Err(IndexPathError::OutsideWorkspace { .. })
    ));
    #[cfg(unix)]
    {
        let external = tempfile::tempdir().unwrap();
        let secret = external.path().join("secret.rs");
        fs::write(&secret, "fn secret() {}\n").unwrap();
        std::os::unix::fs::symlink(&secret, root.join("src/escape.rs")).unwrap();
        assert!(matches!(
            index.refresh_file_from_disk(root, "src/escape.rs"),
            Err(IndexPathError::OutsideWorkspace { .. })
        ));
    }

    // Ephemeral zero-disk guarantee: SymbolIndex creates zero files inside workspace root.
    let entries: Vec<String> = fs::read_dir(root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec!["src".to_owned()]);
}

#[tokio::test]
async fn enrich_with_lsp_merges_deduplicates_and_degrades_gracefully() {
    let dir = tempfile::Builder::new()
        .prefix("kiana 关系 ")
        .tempdir()
        .unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    let lib_file = root.join("src/lib.rs");
    let lib_src = "pub fn entry() {\n    helper();\n}\n\npub fn helper() {}\n";
    fs::write(&lib_file, lib_src).unwrap();

    let mut index = SymbolIndex::new();
    index.refresh_file_from_disk(&root, "src/lib.rs").unwrap();
    let mut projection = index.projection();

    let lib_uri = url::Url::from_file_path(&lib_file).unwrap().to_string();
    let outside_uri = "file:///etc/passwd".to_owned();

    let entry_item = CallHierarchyItem {
        name: "entry".to_owned(),
        kind: 12,
        tags: Vec::new(),
        detail: None,
        uri: lib_uri.clone(),
        range: Range {
            start: Position {
                line: 0,
                character: 0,
            },
            end: Position {
                line: 2,
                character: 1,
            },
        },
        selection_range: Range {
            start: Position {
                line: 0,
                character: 7,
            },
            end: Position {
                line: 0,
                character: 12,
            },
        },
        data: None,
    };
    let helper_item = CallHierarchyItem {
        name: "helper".to_owned(),
        kind: 12,
        tags: Vec::new(),
        detail: None,
        uri: lib_uri.clone(),
        range: Range {
            start: Position {
                line: 4,
                character: 0,
            },
            end: Position {
                line: 4,
                character: 18,
            },
        },
        selection_range: Range {
            start: Position {
                line: 4,
                character: 7,
            },
            end: Position {
                line: 4,
                character: 13,
            },
        },
        data: None,
    };

    let outcome = enrich_with_lsp(
        &mut projection,
        LspEnrichmentInput {
            workspace_root: root.clone(),
            file_path: "src/lib.rs".to_owned(),
            file_revision: index.get_file("src/lib.rs").map(|f| f.revision.clone()),
            document_symbols: vec![DocumentSymbol {
                name: "entry".to_owned(),
                kind: 12,
                detail: Some("pub fn entry()".to_owned()),
                container_name: None,
                tags: Vec::new(),
                deprecated: false,
                location: Location {
                    uri: lib_uri.clone(),
                    range: entry_item.range,
                },
                selection_range: entry_item.selection_range,
                children: Vec::new(),
            }],
            references: vec![(
                SymbolId::new("src/lib.rs", "helper"),
                vec![
                    Location {
                        uri: lib_uri.clone(),
                        range: Range {
                            start: Position {
                                line: 1,
                                character: 4,
                            },
                            end: Position {
                                line: 1,
                                character: 10,
                            },
                        },
                    },
                    // Out-of-workspace URI must be filtered out safely.
                    Location {
                        uri: outside_uri,
                        range: Range {
                            start: Position {
                                line: 0,
                                character: 0,
                            },
                            end: Position {
                                line: 0,
                                character: 4,
                            },
                        },
                    },
                ],
            )],
            incoming_calls: vec![(
                helper_item.clone(),
                vec![IncomingCall {
                    from: entry_item.clone(),
                    from_ranges: vec![Range {
                        start: Position {
                            line: 1,
                            character: 4,
                        },
                        end: Position {
                            line: 1,
                            character: 10,
                        },
                    }],
                }],
            )],
            outgoing_calls: vec![(
                entry_item,
                vec![OutgoingCall {
                    to: helper_item,
                    from_ranges: vec![Range {
                        start: Position {
                            line: 1,
                            character: 4,
                        },
                        end: Position {
                            line: 1,
                            character: 10,
                        },
                    }],
                }],
            )],
        },
    );

    assert!(matches!(
        outcome,
        LspEnrichmentOutcome::Enriched {
            symbols_updated: 1,
            ..
        }
    ));
    // AST symbol was upgraded in place (no duplicate `entry` symbol created).
    assert_eq!(
        projection
            .symbols
            .iter()
            .filter(|s| s.name == "entry")
            .count(),
        1
    );
    assert_eq!(
        projection
            .symbols
            .iter()
            .find(|s| s.name == "entry")
            .unwrap()
            .analysis_level,
        AnalysisLevel::Lsp
    );
    // AST + LSP duplicate `entry -> helper` Calls edge deduplicated to 1 edge!
    let calls_edges: Vec<&RelationEdge> = projection
        .edges
        .iter()
        .filter(|e| e.kind == RelationKind::Calls)
        .collect();
    assert_eq!(calls_edges.len(), 1);
    assert_eq!(calls_edges[0].source, RelationSource::StaticAnalysis);

    // Incoming call also populated CalledBy edge (`helper --CalledBy--> entry`).
    assert!(projection.edges.iter().any(|e| {
        e.kind == RelationKind::CalledBy && e.source == RelationSource::StaticAnalysis
    }));
    // References edge populated and external URI ignored.
    let ref_edges: Vec<&RelationEdge> = projection
        .edges
        .iter()
        .filter(|e| e.kind == RelationKind::References)
        .collect();
    assert_eq!(ref_edges.len(), 1);
    assert_eq!(ref_edges[0].source, RelationSource::StaticAnalysis);

    // Graceful degradation when untrusted or no LSP manager running.
    let cancel = CancellationToken::new();
    let untrusted_outcome =
        enrich_file_with_live_lsp(&mut projection, None, &root, "src/lib.rs", false, &cancel).await;
    assert!(matches!(
        untrusted_outcome,
        LspEnrichmentOutcome::Degraded { .. }
    ));
    let no_mgr_outcome =
        enrich_file_with_live_lsp(&mut projection, None, &root, "src/lib.rs", true, &cancel).await;
    assert!(matches!(
        no_mgr_outcome,
        LspEnrichmentOutcome::Degraded { .. }
    ));
}

#[test]
fn provenance_six_states_staleness_and_canonical_kiana_json() {
    let all_sources = [
        RelationSource::Recorded,
        RelationSource::StaticAnalysis,
        RelationSource::RuntimeObserved,
        RelationSource::Inferred,
        RelationSource::UserDeclared,
        RelationSource::Unknown,
    ];
    let all_kinds = [
        RelationKind::ContainsSymbol,
        RelationKind::Imports,
        RelationKind::Calls,
        RelationKind::CalledBy,
        RelationKind::References,
        RelationKind::TypeReference,
        RelationKind::TaskDependency,
        RelationKind::AgentDelegation,
        RelationKind::ToolCall,
        RelationKind::FileMutation,
        RelationKind::Decision,
        RelationKind::TestLink,
        RelationKind::AcceptanceEvidence,
    ];

    let mut projection = RelationsProjection {
        workspace_revision: 1,
        ..Default::default()
    };
    for (idx, kind) in all_kinds.iter().enumerate() {
        let source = all_sources[idx % all_sources.len()];
        let edge = RelationEdge::new(
            RelationNodeRef::Entity {
                entity_type: "work".to_owned(),
                id: format!("w-{idx}"),
            },
            RelationNodeRef::File {
                path: "src/lib.rs".to_owned(),
            },
            *kind,
            source,
        )
        .with_workspace_revision(1)
        .with_confidence(100);
        projection.edges.push(edge);
    }

    // Ambiguous concurrent write MUST carry RelationSource::Unknown.
    let ambiguous_write = RelationEdge::ambiguous_file_mutation(
        RelationNodeRef::Entity {
            entity_type: "agent".to_owned(),
            id: "worker-a".to_owned(),
        },
        "src/shared.rs",
        "concurrent shared-workspace write detected",
    );
    assert_eq!(ambiguous_write.source, RelationSource::Unknown);
    assert_eq!(ambiguous_write.kind, RelationKind::FileMutation);
    projection.edges.push(ambiguous_write);

    projection.normalize();
    let json_a = projection.to_canonical_json().unwrap();
    let json_b = projection.to_canonical_json().unwrap();
    assert_eq!(json_a, json_b);
    assert!(json_a.contains("\"static_analysis\""));
    assert!(json_a.contains("\"runtime_observed\""));
    assert!(json_a.contains("\"unknown\""));

    // Staleness recomputation flags edges whose observed revision is behind current workspace revision.
    let hashes = BTreeMap::from([("src/lib.rs".to_owned(), "new-sha".to_owned())]);
    projection.recompute_staleness(&hashes, 2);
    assert!(
        projection
            .edges
            .iter()
            .filter(|e| e.observed_workspace_revision == Some(1))
            .all(|e| e.stale)
    );
}

#[test]
fn manager_status_labels_snapshot_reports_stopped_and_unavailable_without_spawning() {
    let mut rust_cfg = LspServerConfig::new("nonexistent-rust-analyzer");
    rust_cfg.file_extensions = vec![".rs".to_owned()];

    let mut ts_cfg = LspServerConfig::new("typescript-language-server");
    ts_cfg.file_extensions = vec![".ts".to_owned()];

    let mut py_cfg = LspServerConfig::new("pyright-langserver");
    py_cfg.file_extensions = vec![".py".to_owned()];
    py_cfg.disabled = true;

    let mut config = LspConfig::default();
    // Simulate LspToolOptions numeric server key -> derives `"rust"` language label.
    config.servers.insert("0".to_owned(), rust_cfg);
    config
        .servers
        .insert("typescript-language-server".to_owned(), ts_cfg);
    config.servers.insert("pyright".to_owned(), py_cfg);

    let manager = LspServerManager::new(config, Path::new("/tmp"));
    let labels = manager.status_labels_snapshot();
    assert_eq!(labels.get("rust").copied(), Some("stopped"));
    assert_eq!(
        labels.get("typescript-language-server").copied(),
        Some("stopped")
    );
    assert_eq!(labels.get("pyright").copied(), Some("unavailable"));
    // No servers were eagerly spawned!
    assert!(manager.all_statuses_snapshot().is_empty());
}
