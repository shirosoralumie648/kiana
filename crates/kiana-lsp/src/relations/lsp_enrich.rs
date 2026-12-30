//! LSP enrichment hook merging live `documentSymbol`, `references`, and `callHierarchy`
//! results into [`RelationsProjection`] with deduplication and graceful degradation.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::normalize::{
    CallHierarchyItem, DocumentSymbol, IncomingCall, Location, OutgoingCall, Range,
};
use crate::{LspError, LspOperation, LspResponse, LspServerManager};

use super::model::{
    AnalysisLevel, FileRevision, FileSymbol, RelationEdge, RelationKind, RelationNodeRef,
    RelationSource, RelationsProjection, SymbolId, SymbolKind, SymbolRange, normalize_rel_path,
};

const MAX_CALL_HIERARCHY_SYMBOLS_PER_FILE: usize = 32;

/// Normalized LSP payloads supplied to [`enrich_with_lsp`].
#[derive(Debug, Clone, Default)]
pub struct LspEnrichmentInput {
    /// Workspace root used to convert `file://` URIs into workspace-relative paths.
    pub workspace_root: PathBuf,
    /// Workspace-relative path of the enriched file.
    pub file_path: String,
    /// Optional content revision active when these LSP results were captured.
    pub file_revision: Option<FileRevision>,
    /// Results from `textDocument/documentSymbol`.
    pub document_symbols: Vec<DocumentSymbol>,
    /// Results from `textDocument/references`, paired with their target [`SymbolId`].
    pub references: Vec<(SymbolId, Vec<Location>)>,
    /// Results from `callHierarchy/incomingCalls`, paired with the prepared item.
    pub incoming_calls: Vec<(CallHierarchyItem, Vec<IncomingCall>)>,
    /// Results from `callHierarchy/outgoingCalls`, paired with the prepared item.
    pub outgoing_calls: Vec<(CallHierarchyItem, Vec<OutgoingCall>)>,
}

/// Summary of applying an LSP enrichment pass to a [`RelationsProjection`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum LspEnrichmentOutcome {
    /// LSP 数据成功合入投影。
    Enriched {
        /// 这次补进投影的新符号数。
        symbols_added: usize,
        /// 被 LSP 数据更新过的已有符号数。
        symbols_updated: usize,
        /// 新增的符号关系边数。
        edges_added: usize,
    },
    /// LSP 数据没能合入，退回只用静态分析。
    Degraded {
        /// 降级为静态分析的原因说明。
        reason: String,
    },
}

/// Merges normalized LSP `documentSymbol`, `references`, and `callHierarchy` data into
/// `projection`, tagging every symbol and edge strictly as [`RelationSource::StaticAnalysis`]
/// and deduplicating overlapping AST/LSP entries.
pub fn enrich_with_lsp(
    projection: &mut RelationsProjection,
    input: LspEnrichmentInput,
) -> LspEnrichmentOutcome {
    let canonical_root = input
        .workspace_root
        .canonicalize()
        .unwrap_or_else(|_| input.workspace_root.clone());
    let default_path = normalize_rel_path(&input.file_path);
    let default_rev = input.file_revision.clone().or_else(|| {
        projection
            .files
            .iter()
            .find(|f| f.path == default_path)
            .map(|f| f.revision.clone())
    });
    let before_edges = projection.edges.len();
    let merge = Merge {
        input: &input,
        canonical_root,
        default_path: &default_path,
        default_rev,
    };
    let (symbols_added, symbols_updated) = merge.symbols(projection);
    merge.references(projection);
    merge.incoming(projection);
    merge.outgoing(projection);
    // Upgrade file summary analysis level when LSP added/updated symbols for `default_path`.
    if (symbols_added > 0 || symbols_updated > 0)
        && let Some(file) = projection.files.iter_mut().find(|f| f.path == default_path)
    {
        file.analysis_level = AnalysisLevel::Lsp;
        file.symbol_count = projection
            .symbols
            .iter()
            .filter(|s| s.id.path == default_path)
            .count();
    }

    projection.normalize();
    let edges_added = projection.edges.len().saturating_sub(before_edges);

    LspEnrichmentOutcome::Enriched {
        symbols_added,
        symbols_updated,
        edges_added,
    }
}

struct Merge<'a> {
    input: &'a LspEnrichmentInput,
    canonical_root: PathBuf,
    default_path: &'a str,
    default_rev: Option<FileRevision>,
}

impl Merge<'_> {
    fn revision_for_path(&self, projection: &RelationsProjection, path: &str) -> FileRevision {
        projection
            .files
            .iter()
            .find(|f| f.path == path)
            .map(|f| f.revision.clone())
            .or_else(|| self.default_rev.clone())
            .unwrap_or_else(|| FileRevision {
                content_sha256: String::new(),
                byte_len: 0,
                mtime_ns: None,
                workspace_revision: Some(projection.workspace_revision),
            })
    }
    fn symbols(&self, projection: &mut RelationsProjection) -> (usize, usize) {
        let mut symbols_added = 0usize;
        let mut symbols_updated = 0usize;

        // Index existing symbols by (path, qualified_name, overload_index) and (path, name, start_line)
        // so LSP documentSymbols enrich AST entries in-place instead of duplicating them.
        let mut symbol_index: BTreeMap<String, usize> = projection
            .symbols
            .iter()
            .enumerate()
            .map(|(i, s)| (s.id.canonical_key(), i))
            .collect();
        let mut by_path_name_line: HashMap<(String, String, u32), usize> = projection
            .symbols
            .iter()
            .enumerate()
            .map(|(i, s)| ((s.id.path.clone(), s.name.clone(), s.range.start_line), i))
            .collect();

        // 1. Merge `textDocument/documentSymbol` hierarchy.
        let mut flattened = Vec::new();
        for doc_sym in &self.input.document_symbols {
            flatten_document_symbol(
                doc_sym,
                None,
                None,
                &self.canonical_root,
                self.default_path,
                &mut flattened,
            );
        }
        let mut overload_tracker: HashMap<(String, String), u32> = HashMap::new();
        for flat in flattened {
            let rev = self.revision_for_path(projection, &flat.path);
            let match_idx = by_path_name_line
                .get(&(flat.path.clone(), flat.name.clone(), flat.range.start_line))
                .copied()
                .or_else(|| {
                    let key = SymbolId::new(&flat.path, &flat.qualified_name).canonical_key();
                    symbol_index.get(&key).copied()
                });

            let sym_id = if let Some(idx) = match_idx {
                let existing = &mut projection.symbols[idx];
                existing.analysis_level = AnalysisLevel::Lsp;
                if existing.selection_range.is_none() {
                    existing.selection_range = Some(flat.selection_range.clone());
                }
                if existing.signature.is_none() {
                    existing.signature = flat.detail.clone();
                }
                symbols_updated += 1;
                existing.id.clone()
            } else {
                let counter = overload_tracker
                    .entry((flat.path.clone(), flat.qualified_name.clone()))
                    .or_insert(0);
                let mut overload = *counter;
                let mut candidate =
                    SymbolId::with_overload(&flat.path, &flat.qualified_name, overload);
                while symbol_index.contains_key(&candidate.canonical_key()) {
                    overload += 1;
                    candidate = SymbolId::with_overload(&flat.path, &flat.qualified_name, overload);
                }
                *counter = overload + 1;

                let idx = projection.symbols.len();
                symbol_index.insert(candidate.canonical_key(), idx);
                by_path_name_line.insert(
                    (flat.path.clone(), flat.name.clone(), flat.range.start_line),
                    idx,
                );
                projection.symbols.push(FileSymbol {
                    id: candidate.clone(),
                    name: flat.name,
                    qualified_name: flat.qualified_name,
                    kind: flat.kind,
                    range: flat.range.clone(),
                    selection_range: Some(flat.selection_range),
                    parent: flat.parent,
                    signature: flat.detail,
                    file_revision: rev.clone(),
                    source: RelationSource::StaticAnalysis,
                    analysis_level: AnalysisLevel::Lsp,
                });
                symbols_added += 1;
                candidate
            };
            add_contains_edge(projection, &flat.path, flat.kind, flat.range, sym_id, rev);
        }
        (symbols_added, symbols_updated)
    }
    fn references(&self, projection: &mut RelationsProjection) {
        // 2. Merge `textDocument/references`.
        for (target_id, locations) in &self.input.references {
            let target_node = RelationNodeRef::Symbol {
                id: target_id.clone(),
                kind: projection
                    .symbols
                    .iter()
                    .find(|s| &s.id == target_id)
                    .map(|s| s.kind),
                line: projection
                    .symbols
                    .iter()
                    .find(|s| &s.id == target_id)
                    .map(|s| s.range.start_line),
            };
            for location in locations {
                let Some(ref_path) = uri_to_workspace_rel(&location.uri, &self.canonical_root)
                else {
                    continue;
                };
                let ref_range = lsp_range_to_symbol_range(location.range);
                let from_node = enclosing_symbol_node(&projection.symbols, &ref_path, &ref_range)
                    .unwrap_or(RelationNodeRef::FileLineRange {
                        path: ref_path.clone(),
                        start_line: ref_range.start_line,
                        end_line: ref_range.end_line,
                    });
                let rev = self.revision_for_path(projection, &ref_path);
                let mut edge = RelationEdge::new(
                    from_node,
                    target_node.clone(),
                    RelationKind::References,
                    RelationSource::StaticAnalysis,
                )
                .with_range(ref_range)
                .with_workspace_revision(projection.workspace_revision)
                .with_note("lsp textDocument/references");
                if !rev.content_sha256.is_empty() {
                    edge = edge.with_file_revision(rev);
                }
                projection.edges.push(edge);
            }
        }
    }
    fn incoming(&self, projection: &mut RelationsProjection) {
        // 3. Merge `callHierarchy/incomingCalls`.
        for (target_item, calls) in &self.input.incoming_calls {
            let Some((target_node, _)) =
                call_hierarchy_node(target_item, &self.canonical_root, &projection.symbols)
            else {
                continue;
            };
            for call in calls {
                let Some((caller_node, caller_path)) =
                    call_hierarchy_node(&call.from, &self.canonical_root, &projection.symbols)
                else {
                    continue;
                };
                let call_site = call
                    .from_ranges
                    .first()
                    .copied()
                    .map(lsp_range_to_symbol_range)
                    .unwrap_or_else(|| lsp_range_to_symbol_range(call.from.selection_range));
                let caller_rev = self.revision_for_path(projection, &caller_path);

                let mut calls_edge = RelationEdge::new(
                    caller_node.clone(),
                    target_node.clone(),
                    RelationKind::Calls,
                    RelationSource::StaticAnalysis,
                )
                .with_range(call_site.clone())
                .with_workspace_revision(projection.workspace_revision)
                .with_note("lsp callHierarchy/incomingCalls");
                let mut called_by_edge = RelationEdge::new(
                    target_node.clone(),
                    caller_node,
                    RelationKind::CalledBy,
                    RelationSource::StaticAnalysis,
                )
                .with_range(call_site)
                .with_workspace_revision(projection.workspace_revision)
                .with_note("lsp callHierarchy/incomingCalls");
                if !caller_rev.content_sha256.is_empty() {
                    calls_edge = calls_edge.with_file_revision(caller_rev.clone());
                    called_by_edge = called_by_edge.with_file_revision(caller_rev);
                }
                projection.edges.push(calls_edge);
                projection.edges.push(called_by_edge);
            }
        }
    }
    fn outgoing(&self, projection: &mut RelationsProjection) {
        // 4. Merge `callHierarchy/outgoingCalls`.
        for (source_item, calls) in &self.input.outgoing_calls {
            let Some((source_node, source_path)) =
                call_hierarchy_node(source_item, &self.canonical_root, &projection.symbols)
            else {
                continue;
            };
            let source_rev = self.revision_for_path(projection, &source_path);
            for call in calls {
                let Some((callee_node, _)) =
                    call_hierarchy_node(&call.to, &self.canonical_root, &projection.symbols)
                else {
                    continue;
                };
                let call_site = call
                    .from_ranges
                    .first()
                    .copied()
                    .map(lsp_range_to_symbol_range)
                    .unwrap_or_else(|| lsp_range_to_symbol_range(source_item.selection_range));

                let mut calls_edge = RelationEdge::new(
                    source_node.clone(),
                    callee_node.clone(),
                    RelationKind::Calls,
                    RelationSource::StaticAnalysis,
                )
                .with_range(call_site.clone())
                .with_workspace_revision(projection.workspace_revision)
                .with_note("lsp callHierarchy/outgoingCalls");
                let mut called_by_edge = RelationEdge::new(
                    callee_node,
                    source_node.clone(),
                    RelationKind::CalledBy,
                    RelationSource::StaticAnalysis,
                )
                .with_range(call_site)
                .with_workspace_revision(projection.workspace_revision)
                .with_note("lsp callHierarchy/outgoingCalls");
                if !source_rev.content_sha256.is_empty() {
                    calls_edge = calls_edge.with_file_revision(source_rev.clone());
                    called_by_edge = called_by_edge.with_file_revision(source_rev.clone());
                }
                projection.edges.push(calls_edge);
                projection.edges.push(called_by_edge);
            }
        }
    }
}

fn add_contains_edge(
    projection: &mut RelationsProjection,
    path: &str,
    kind: SymbolKind,
    range: SymbolRange,
    sym_id: SymbolId,
    rev: FileRevision,
) {
    let mut contains_edge = RelationEdge::new(
        RelationNodeRef::File {
            path: path.to_owned(),
        },
        RelationNodeRef::Symbol {
            id: sym_id,
            kind: Some(kind),
            line: Some(range.start_line),
        },
        RelationKind::ContainsSymbol,
        RelationSource::StaticAnalysis,
    )
    .with_range(range)
    .with_workspace_revision(projection.workspace_revision)
    .with_note("lsp textDocument/documentSymbol");
    if !rev.content_sha256.is_empty() {
        contains_edge = contains_edge.with_file_revision(rev);
    }
    projection.edges.push(contains_edge);
}
/// Queries a live [`LspServerManager`] for `documentSymbol` and `callHierarchy` on `rel_path`
/// and merges the results into `projection`.
///
/// Respects Workspace Trust (never spawns or queries servers when `trusted == false`) and
/// degrades cleanly whenever no LSP server is configured, running, or capable.
pub async fn enrich_file_with_live_lsp(
    projection: &mut RelationsProjection,
    manager: Option<&LspServerManager>,
    workspace_root: &Path,
    rel_path: &str,
    trusted: bool,
    cancellation: &CancellationToken,
) -> LspEnrichmentOutcome {
    if !trusted {
        let reason = "LSP enrichment skipped: workspace is untrusted".to_owned();
        projection.degraded = true;
        projection.notes.push(reason.clone());
        projection.normalize();
        return LspEnrichmentOutcome::Degraded { reason };
    }
    let Some(manager) = manager else {
        let reason = "LSP enrichment unavailable: no language-server manager attached".to_owned();
        projection.degraded = true;
        projection.notes.push(reason.clone());
        projection.normalize();
        return LspEnrichmentOutcome::Degraded { reason };
    };

    let rel_path = normalize_rel_path(rel_path);
    let Some(abs_path) = confine_to_workspace(workspace_root, &rel_path) else {
        let reason = format!("LSP enrichment skipped: path '{rel_path}' leaves workspace root");
        projection.degraded = true;
        projection.notes.push(reason.clone());
        projection.normalize();
        return LspEnrichmentOutcome::Degraded { reason };
    };

    let client = match manager
        .client_for_file_shared(&abs_path, cancellation)
        .await
    {
        Ok(client) => client,
        Err(error) => {
            let reason = format!("LSP enrichment unavailable for '{rel_path}': {error}");
            projection.degraded = true;
            projection.notes.push(reason.clone());
            projection.normalize();
            return LspEnrichmentOutcome::Degraded { reason };
        }
    };

    let uri = match client.open_document(&abs_path, cancellation).await {
        Ok(uri) => uri,
        Err(error) => {
            let reason = format!("LSP document sync failed for '{rel_path}': {error}");
            projection.degraded = true;
            projection.notes.push(reason.clone());
            projection.normalize();
            return LspEnrichmentOutcome::Degraded { reason };
        }
    };

    let mut input = LspEnrichmentInput {
        workspace_root: workspace_root.to_owned(),
        file_path: rel_path.clone(),
        file_revision: projection
            .files
            .iter()
            .find(|f| f.path == rel_path)
            .map(|f| f.revision.clone()),
        ..Default::default()
    };

    // 1. `textDocument/documentSymbol`
    if let Ok(LspResponse::DocumentSymbols(symbols)) = client
        .request_operation(
            &abs_path,
            LspOperation::DocumentSymbol,
            json!({ "textDocument": { "uri": uri.as_str() } }),
            cancellation,
        )
        .await
    {
        input.document_symbols = symbols;
    }

    query_hierarchy(
        projection,
        &client,
        &abs_path,
        uri.as_str(),
        &mut input,
        cancellation,
    )
    .await;
    enrich_with_lsp(projection, input)
}

async fn query_hierarchy(
    projection: &RelationsProjection,
    client: &crate::LspClient,
    abs_path: &Path,
    uri: &str,
    input: &mut LspEnrichmentInput,
    cancellation: &CancellationToken,
) {
    // 2. `textDocument/prepareCallHierarchy` + `incomingCalls` / `outgoingCalls`
    let supports_call_hierarchy = server_supports_capability(
        client.server_capabilities(),
        "callHierarchyProvider",
        &client.dynamic_registrations(LspOperation::PrepareCallHierarchy.method()),
    );
    if supports_call_hierarchy {
        let callable_positions: Vec<(u32, u32)> = projection
            .symbols
            .iter()
            .filter(|s| {
                s.id.path == input.file_path
                    && matches!(s.kind, SymbolKind::Function | SymbolKind::Method)
            })
            .take(MAX_CALL_HIERARCHY_SYMBOLS_PER_FILE)
            .map(|s| {
                let r = s.selection_range.as_ref().unwrap_or(&s.range);
                (
                    r.start_line.saturating_sub(1),
                    r.start_column.saturating_sub(1),
                )
            })
            .collect();

        for (line, character) in callable_positions {
            if cancellation.is_cancelled() {
                break;
            }
            let prepared = client
                .request_operation(
                    abs_path,
                    LspOperation::PrepareCallHierarchy,
                    json!({
                        "textDocument": { "uri": uri },
                        "position": { "line": line, "character": character }
                    }),
                    cancellation,
                )
                .await;
            let Ok(LspResponse::CallHierarchyItems(items)) = prepared else {
                if matches!(prepared, Err(LspError::Rpc { code: -32601, .. })) {
                    break;
                }
                continue;
            };
            for item in items {
                if let Ok(LspResponse::IncomingCalls(incoming)) = client
                    .request_operation(
                        abs_path,
                        LspOperation::IncomingCalls,
                        json!({ "item": item }),
                        cancellation,
                    )
                    .await
                    && !incoming.is_empty()
                {
                    input.incoming_calls.push((item.clone(), incoming));
                }
                if let Ok(LspResponse::OutgoingCalls(outgoing)) = client
                    .request_operation(
                        abs_path,
                        LspOperation::OutgoingCalls,
                        json!({ "item": item }),
                        cancellation,
                    )
                    .await
                    && !outgoing.is_empty()
                {
                    input.outgoing_calls.push((item, outgoing));
                }
            }
        }
    }
}

mod normalize;
use normalize::*;

struct FlattenedSymbol {
    path: String,
    name: String,
    qualified_name: String,
    kind: SymbolKind,
    range: SymbolRange,
    selection_range: SymbolRange,
    parent: Option<SymbolId>,
    detail: Option<String>,
}
