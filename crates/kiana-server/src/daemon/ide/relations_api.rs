//! Serves space-scoped engineering relations, file provenance blame, and context snapshots.
//!
//! Endpoints routed here from `local_http.rs`:
//! - `GET /api/v1/spaces/:id/relations?path=...&symbol=...`
//! - `GET /api/v1/spaces/:id/provenance?path=...&line_start=...&line_end=...`
//! - `GET /api/v1/spaces/:id/context`

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hyper::{Response, StatusCode};
use kiana_session::cockpit_projection::Touch;
use kiana_session::provenance::{
    AttributionSource, BlameStatus, FileChangeKind, FileProvenanceRecord, KianaBlameEntry,
    KianaBlameQuery, ProvenanceHunk, ProvenanceRelationSource, query_workspace_blame,
    read_workspace_provenance,
};
use kiana_tools::lsp::relations::{
    AnalysisLevel, FileIndexEntry, FileRelationsSummary, FileRevision, FileSymbol,
    HunkSymbolMapping, IndexPathError, LineSpan, RelationEdge, RelationKind, RelationNodeRef,
    RelationSource, RelationsProjection, SymbolIndex, SymbolRange, map_hunk_with_entry,
};
use serde::Serialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::daemon::{ServerBody, json_response, query_param};
use crate::event_feed::EventFeed;

use super::{Ide, IdeError, Space, paths};

const MAX_CONTEXT_SCAN_EVENTS: usize = 4096;
const MAX_PROVENANCE_LIST_LIMIT: usize = 1000;
const DEFAULT_PROVENANCE_LIST_LIMIT: usize = 200;
const MAX_FILE_INSPECT_BYTES: u64 = 1024 * 1024;
const MAX_DISCOVERY_FILES: usize = 64;
const MAX_DISCOVERY_DEPTH: usize = 6;

const SKIP_DISCOVERY_DIRS: &[&str] = &[
    ".git",
    ".kiana",
    "target",
    "targets",
    "node_modules",
    "dist",
    "build",
    ".venv",
    "__pycache__",
];

/// Routes `GET /api/v1/spaces/:id/{relations,provenance,context}` requests.
pub(in crate::daemon) async fn route(
    ide: &Arc<Ide>,
    space_id: &str,
    endpoint: &str,
    query: Option<&str>,
    feed: &EventFeed,
    cancel: &CancellationToken,
) -> Response<ServerBody> {
    let ide = Arc::clone(ide);
    let space_id = space_id.to_owned();
    let endpoint = endpoint.to_owned();
    let query = query.map(str::to_owned);
    let feed = feed.clone();
    let cancel = cancel.clone();

    let result = tokio::task::spawn_blocking(move || {
        if cancel.is_cancelled() {
            return Err(IdeError::invalid("Request cancelled"));
        }
        match endpoint.as_str() {
            "relations" => relations_snapshot(&ide, &space_id, query.as_deref()),
            "provenance" => provenance_snapshot(&ide, &space_id, query.as_deref()),
            "context" => context_snapshot(&ide, &space_id, &feed),
            _ => Err(IdeError::not_found("Unknown IDE endpoint")),
        }
    })
    .await;

    match result {
        Ok(Ok(value)) => json_response(&value),
        Ok(Err(error)) => error.into_response(),
        Err(_) => IdeError::internal().into_response(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
struct SourceCounts {
    recorded: usize,
    static_analysis: usize,
    runtime_observed: usize,
    inferred: usize,
    user_declared: usize,
    unknown: usize,
}

impl SourceCounts {
    fn from_edges(edges: &[RelationEdge]) -> Self {
        let mut counts = Self {
            recorded: 0,
            static_analysis: 0,
            runtime_observed: 0,
            inferred: 0,
            user_declared: 0,
            unknown: 0,
        };
        for edge in edges {
            match edge.source {
                RelationSource::Recorded => counts.recorded += 1,
                RelationSource::StaticAnalysis => counts.static_analysis += 1,
                RelationSource::RuntimeObserved => counts.runtime_observed += 1,
                RelationSource::Inferred => counts.inferred += 1,
                RelationSource::UserDeclared => counts.user_declared += 1,
                RelationSource::Unknown => counts.unknown += 1,
            }
        }
        counts
    }
}

enum RefreshStatus {
    Indexed,
    TooLarge,
    Unavailable,
}

mod edges;
mod projection;
use edges::{edges_from_provenance_record, line_symbol_range};
use projection::relations_snapshot;

fn provenance_snapshot(ide: &Ide, space_id: &str, query: Option<&str>) -> Result<Value, IdeError> {
    let space = trusted_space(ide, space_id, "Provenance queries require a trusted Space")?;
    let path_filter = parse_optional_confined_path(&space, query)?;
    let line_start = parse_optional_line(query, "line_start")?;
    let line_end = parse_optional_line(query, "line_end")?;
    if let (Some(start), Some(end)) = (line_start, line_end)
        && end < start
    {
        return Err(IdeError::invalid(
            "line_end must be greater than or equal to line_start",
        ));
    }
    let include_reads = query_param(query, "include_reads").is_some_and(|value| {
        let trimmed = value.trim();
        trimmed == "1" || trimmed.eq_ignore_ascii_case("true")
    });
    let limit = match query_param(query, "limit") {
        Some(raw) if !raw.is_empty() => raw
            .parse::<usize>()
            .map_err(|_| IdeError::invalid("limit must be a positive integer"))?
            .clamp(1, MAX_PROVENANCE_LIST_LIMIT),
        _ => DEFAULT_PROVENANCE_LIST_LIMIT,
    };

    if let Some(path) = path_filter {
        let blame_query = KianaBlameQuery {
            path: path.clone(),
            line_start,
            line_end,
            include_reads,
            limit: Some(limit),
        };
        let (workspace_revision, entries) = query_workspace_blame(&space.root, &blame_query, true);
        return Ok(json!({
            "space_id": space.id,
            "path": path,
            "line_start": line_start,
            "line_end": line_end,
            "workspace_revision": workspace_revision,
            "entries": entries,
        }));
    }

    if line_start.is_some() || line_end.is_some() {
        return Err(IdeError::invalid(
            "line_start and line_end require a path parameter",
        ));
    }

    let (workspace_revision, records) = read_workspace_provenance(&space.root, true);
    let entries: Vec<KianaBlameEntry> = records
        .into_iter()
        .rev()
        .filter(|record| include_reads || record.kind.is_mutation())
        .take(limit)
        .map(|record| {
            let status = if record.source == AttributionSource::UnknownConcurrent {
                BlameStatus::Unknown
            } else if !record.hunks.is_empty()
                || matches!(
                    record.kind,
                    FileChangeKind::Create | FileChangeKind::Delete | FileChangeKind::Rename
                )
            {
                BlameStatus::Exact
            } else {
                BlameStatus::FileLevelOnly
            };
            let relation_source = record.relation_source();
            let attribution_source = Some(record.source);
            let matched_hunks = record.hunks.clone();
            let reason = record.reason_summary.clone();
            let path = record.path.clone();
            KianaBlameEntry {
                path,
                line_start: None,
                line_end: None,
                status,
                relation_source,
                attribution_source,
                record: Some(record),
                matched_hunks,
                stale: false,
                reason,
            }
        })
        .collect();

    Ok(json!({
        "space_id": space.id,
        "path": Value::Null,
        "line_start": Value::Null,
        "line_end": Value::Null,
        "workspace_revision": workspace_revision,
        "entries": entries,
    }))
}

fn context_snapshot(ide: &Ide, space_id: &str, feed: &EventFeed) -> Result<Value, IdeError> {
    let space = ide.space(space_id)?;
    let selection = space.context.selection();
    let pins: Vec<String> = selection.pins.into_iter().collect();
    let excluded_memory: Vec<String> = selection.excluded_memory.into_iter().collect();

    let page = feed.latest_page(MAX_CONTEXT_SCAN_EVENTS);
    let latest_xray = page.events.iter().rev().find_map(|event| {
        if event.event_type() != "cockpit.context_xray" {
            return None;
        }
        let payload = event.payload().ok()?;
        let data = payload.get("data")?;
        if data.get("space_id").and_then(Value::as_str) != Some(space.id.as_str()) {
            return None;
        }
        Some((event.seq(), data.clone()))
    });

    match latest_xray {
        Some((seq, xray)) => {
            let context_revision = xray
                .get("context_revision")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            Ok(json!({
                "space_id": space.id,
                "available": true,
                "status": "ready",
                "seq": seq,
                "context_revision": context_revision,
                "xray": xray,
                "controls": {
                    "pins": pins,
                    "excluded_memory": excluded_memory,
                },
            }))
        }
        None => Ok(json!({
            "space_id": space.id,
            "available": false,
            "status": "unavailable",
            "seq": Value::Null,
            "context_revision": 0,
            "xray": Value::Null,
            "controls": {
                "pins": pins,
                "excluded_memory": excluded_memory,
            },
        })),
    }
}

fn current_projection(
    space: &Space,
    path_filter: Option<&str>,
    referenced_paths: &BTreeSet<String>,
) -> Result<(RelationsProjection, BTreeMap<String, FileIndexEntry>), IdeError> {
    let mut index = crate::lock_unpoisoned(&space.symbols);
    if let Some(target_path) = path_filter {
        let status = refresh_confined_file(&mut index, &space.root, target_path)?;
        let mut entries: BTreeMap<String, FileIndexEntry> = BTreeMap::new();
        let proj = match index.file_projection(target_path) {
            Some(proj) => {
                if let Some(entry) = index.get_file(target_path) {
                    entries.insert(target_path.to_owned(), entry.clone());
                }
                proj
            }
            None => {
                let note = match status {
                    RefreshStatus::TooLarge => format!(
                        "{target_path}: skipped AST indexing (exceeds {} byte limit)",
                        MAX_FILE_INSPECT_BYTES
                    ),
                    RefreshStatus::Indexed | RefreshStatus::Unavailable => format!(
                        "{target_path}: file not present on disk for AST indexing; serving recorded relations only"
                    ),
                };
                RelationsProjection {
                    workspace_revision: index.workspace_revision(),
                    degraded: true,
                    notes: vec![note],
                    ..Default::default()
                }
            }
        };
        Ok((proj, entries))
    } else {
        let mut skipped_notes = Vec::new();
        // The workspace response may only include files observed in this scan.
        index.retain_files(|path| referenced_paths.contains(path));
        for rel in referenced_paths {
            match refresh_confined_file(&mut index, &space.root, rel) {
                Ok(RefreshStatus::Indexed) => {}
                Ok(RefreshStatus::TooLarge) => skipped_notes.push(format!(
                    "{rel}: skipped AST indexing (exceeds {MAX_FILE_INSPECT_BYTES} byte limit)"
                )),
                _ => skipped_notes.push(format!("{rel}: current contents unavailable")),
            }
        }
        let mut proj = index.projection();
        if !skipped_notes.is_empty() {
            proj.degraded = true;
            proj.notes.extend(skipped_notes);
        }
        let mut entries = BTreeMap::new();
        for summary in &proj.files {
            if let Some(entry) = index.get_file(&summary.path) {
                entries.insert(summary.path.clone(), entry.clone());
            }
        }
        Ok((proj, entries))
    }
}

fn refresh_confined_file(
    index: &mut SymbolIndex,
    root: &Path,
    relative: &str,
) -> Result<RefreshStatus, IdeError> {
    let result = refresh_current(index, root, relative);
    if !matches!(&result, Ok(RefreshStatus::Indexed)) {
        index.remove_file(relative);
    }
    result
}

fn refresh_current(
    index: &mut SymbolIndex,
    root: &Path,
    relative: &str,
) -> Result<RefreshStatus, IdeError> {
    let rel_path = paths::relative_path(relative)?;
    if rel_path.as_os_str().is_empty() {
        return Err(IdeError::invalid(
            "A workspace-relative file path is required",
        ));
    }
    let resolved = paths::resolve(root, &rel_path, true)?;
    let Ok(meta) = fs::metadata(&resolved) else {
        return Ok(RefreshStatus::Unavailable);
    };
    if !meta.is_file() {
        return Ok(RefreshStatus::Unavailable);
    }
    if meta.len() > MAX_FILE_INSPECT_BYTES {
        return Ok(RefreshStatus::TooLarge);
    }
    match index.refresh_file_from_disk(root, relative) {
        Ok(_) if index.get_file(relative).is_some() => Ok(RefreshStatus::Indexed),
        Ok(_) => Ok(RefreshStatus::Unavailable),
        Err(IndexPathError::OutsideWorkspace { .. }) => Err(IdeError::outside()),
        Err(IndexPathError::Io { .. }) => Ok(RefreshStatus::Unavailable),
    }
}

fn discover_workspace_files(root: &Path, out: &mut BTreeSet<String>) {
    discover_workspace_dir(root, root, 0, out);
}

fn discover_workspace_dir(root: &Path, current: &Path, depth: usize, out: &mut BTreeSet<String>) {
    if depth > MAX_DISCOVERY_DEPTH || out.len() >= MAX_DISCOVERY_FILES {
        return;
    }
    let Ok(read_dir) = fs::read_dir(current) else {
        return;
    };
    let mut entries: Vec<PathBuf> = read_dir
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .collect();
    entries.sort();
    for path in entries {
        if out.len() >= MAX_DISCOVERY_FILES {
            break;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if meta.is_dir() {
            if SKIP_DISCOVERY_DIRS.contains(&name) {
                continue;
            }
            discover_workspace_dir(root, &path, depth + 1, out);
        } else if meta.is_file()
            && let Ok(rel) = path.strip_prefix(root)
        {
            // Include oversized candidates so refresh can explain the missing
            // symbols to both workspace and per-file callers without reading them.
            let wire = paths::wire_path(rel);
            if !wire.is_empty() {
                out.insert(wire);
            }
        }
    }
}

fn overall_analysis_level(files: &[FileRelationsSummary]) -> AnalysisLevel {
    if files.is_empty() {
        return AnalysisLevel::FileLineFallback;
    }
    if files
        .iter()
        .any(|file| file.analysis_level == AnalysisLevel::FileLineFallback)
    {
        return AnalysisLevel::FileLineFallback;
    }
    if files
        .iter()
        .all(|file| file.analysis_level == AnalysisLevel::Lsp)
    {
        return AnalysisLevel::Lsp;
    }
    AnalysisLevel::Ast
}

fn edge_matches_symbol(edge: &RelationEdge, symbol: &str, matched_keys: &BTreeSet<String>) -> bool {
    node_matches_symbol(&edge.from, symbol, matched_keys)
        || node_matches_symbol(&edge.to, symbol, matched_keys)
}

fn node_matches_symbol(
    node: &RelationNodeRef,
    symbol: &str,
    matched_keys: &BTreeSet<String>,
) -> bool {
    match node {
        RelationNodeRef::Symbol { id, .. } => {
            matched_keys.contains(&id.canonical_key())
                || id.qualified_name.contains(symbol)
                || id.canonical_key().contains(symbol)
        }
        _ => node.identity_key().contains(symbol),
    }
}

fn map_provenance_source(source: ProvenanceRelationSource) -> RelationSource {
    match source {
        ProvenanceRelationSource::Recorded => RelationSource::Recorded,
        ProvenanceRelationSource::StaticAnalysis => RelationSource::StaticAnalysis,
        ProvenanceRelationSource::RuntimeObserved => RelationSource::RuntimeObserved,
        ProvenanceRelationSource::Inferred => RelationSource::Inferred,
        ProvenanceRelationSource::UserDeclared => RelationSource::UserDeclared,
        ProvenanceRelationSource::Unknown => RelationSource::Unknown,
    }
}

fn trusted_space(ide: &Ide, space_id: &str, message: &'static str) -> Result<Arc<Space>, IdeError> {
    let space = ide.space(space_id)?;
    if !space.trusted() {
        return Err(IdeError::new(
            StatusCode::FORBIDDEN,
            "E_WORKSPACE_UNTRUSTED",
            message,
        ));
    }
    Ok(space)
}

fn parse_optional_confined_path(
    space: &Space,
    query: Option<&str>,
) -> Result<Option<String>, IdeError> {
    let Some(raw) = query_param(query, "path").filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let relative = paths::relative_path(&raw)?;
    if relative.as_os_str().is_empty() {
        return Err(IdeError::invalid(
            "A workspace-relative file path is required",
        ));
    }
    paths::resolve(&space.root, &relative, true)?;
    Ok(Some(paths::wire_path(&relative)))
}

fn parse_optional_line(query: Option<&str>, name: &str) -> Result<Option<u32>, IdeError> {
    let Some(raw) = query_param(query, name).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let line = raw
        .parse::<u32>()
        .map_err(|_| IdeError::invalid("Line numbers must be positive 1-based integers"))?;
    if line == 0 {
        return Err(IdeError::invalid(
            "Line numbers must be positive 1-based integers",
        ));
    }
    Ok(Some(line))
}

#[cfg(test)]
mod tests;
