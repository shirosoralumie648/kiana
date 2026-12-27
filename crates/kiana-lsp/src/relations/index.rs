//! Incremental in-memory workspace symbol and relations index with content-hash invalidation.
//!
//! Operates strictly in memory (zero disk writes) to respect Ephemeral mode and strictly confines
//! filesystem reads to the authorized workspace root.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::ast::{CalleeRef, ExtractedFile, ExtractedImport, RawCallSite, extract_file_detailed};
use super::hunk::{HunkSymbolMapping, LineSpan, map_hunk_with_entry};
use super::lsp_enrich::{LspEnrichmentInput, enrich_with_lsp};
use super::model::{
    AnalysisLevel, FileIndexEntry, FileRevision, FileSymbol, RelationEdge, RelationKind,
    RelationNodeRef, RelationSource, RelationsProjection, normalize_rel_path, sha256_hex,
};

/// Outcome of an incremental index update for a single file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IndexUpdateOutcome {
    /// File was indexed for the first time or re-parsed after content changed.
    Updated,
    /// File content hash / metadata matched the cached entry; parsing was skipped.
    Unchanged,
    /// File was deleted from the index.
    Removed,
}

/// Diagnostic counters proving incremental invalidation behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct IndexStats {
    /// 索引当前对应的 workspace 修订号。
    pub workspace_revision: u64,
    /// 已索引的文件数。
    pub indexed_files: usize,
    /// 索引到的符号总数。
    pub total_symbols: usize,
    /// 实际解析过的次数，用于证明增量缓存生效。
    pub parse_count: u64,
    /// 命中缓存的次数。
    pub cache_hit_count: u64,
}

/// Errors returned when reading workspace files for indexing.
#[derive(Debug, Error)]
pub enum IndexPathError {
    /// 路径越出工作区根目录或碰到受限元数据。
    #[error("path '{path}' leaves workspace root or touches restricted metadata")]
    OutsideWorkspace {
        /// 越出工作区根或碰到受限元数据的路径。
        path: String,
    },
    /// 读取工作区文件时发生 I/O 错误。
    #[error("cannot inspect '{path}': {source}")]
    Io {
        /// 读取失败的路径。
        path: String,
        /// 读取该路径时的 I/O 错误。
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, Clone)]
struct CachedFile {
    extracted: ExtractedFile,
}

/// Incremental, purely in-memory symbol and relation index keyed by workspace-relative path.
#[derive(Debug, Default, Clone)]
pub struct SymbolIndex {
    files: BTreeMap<String, CachedFile>,
    lsp_overlays: BTreeMap<String, LspEnrichmentInput>,
    workspace_revision: u64,
    parse_count: u64,
    cache_hit_count: u64,
}

impl SymbolIndex {
    /// Creates an empty in-memory symbol index.
    pub fn new() -> Self {
        Self::default()
    }

    /// Current monotonic workspace revision counter.
    pub fn workspace_revision(&self) -> u64 {
        self.workspace_revision
    }

    /// Returns diagnostic counters for indexed files, parse count, and cache hits.
    pub fn stats(&self) -> IndexStats {
        let total_symbols = self
            .files
            .values()
            .map(|c| c.extracted.entry.symbols.len())
            .sum();
        IndexStats {
            workspace_revision: self.workspace_revision,
            indexed_files: self.files.len(),
            total_symbols,
            parse_count: self.parse_count,
            cache_hit_count: self.cache_hit_count,
        }
    }

    /// Incrementally indexes or refreshes a file from in-memory UTF-8 content.
    ///
    /// Skips re-parsing whenever the cached entry already has the exact same SHA-256 content hash.
    pub fn upsert_content(
        &mut self,
        rel_path: &str,
        content: &str,
        mtime_ns: Option<u128>,
    ) -> IndexUpdateOutcome {
        let path = normalize_rel_path(rel_path);
        let content_hash = sha256_hex(content.as_bytes());
        if let Some(existing) = self.files.get_mut(&path)
            && existing.extracted.entry.revision.content_sha256 == content_hash
        {
            if mtime_ns.is_some() {
                existing.extracted.entry.revision.mtime_ns = mtime_ns;
            }
            self.cache_hit_count += 1;
            return IndexUpdateOutcome::Unchanged;
        }

        self.workspace_revision += 1;
        self.parse_count += 1;
        let extracted =
            extract_file_detailed(&path, content, mtime_ns, Some(self.workspace_revision));
        self.files.insert(path.clone(), CachedFile { extracted });
        // Content changed, so any prior LSP overlay for this file is invalidated immediately.
        self.lsp_overlays.remove(&path);
        IndexUpdateOutcome::Updated
    }

    /// Incrementally refreshes a workspace file from disk while enforcing strict workspace-root
    /// confinement (rejecting `..`, absolute paths, `.git`, and symlinks leaving `workspace_root`).
    ///
    /// Uses `(mtime_ns, byte_len)` to avoid even reading unchanged files, and falls back to
    /// content-hash comparison if metadata changed without content changing.
    pub fn refresh_file_from_disk(
        &mut self,
        workspace_root: &Path,
        rel_path: &str,
    ) -> Result<IndexUpdateOutcome, IndexPathError> {
        let path = normalize_rel_path(rel_path);
        validate_relative_path(&path)?;

        let canonical_root =
            workspace_root
                .canonicalize()
                .map_err(|source| IndexPathError::Io {
                    path: path.clone(),
                    source,
                })?;
        let candidate = canonical_root.join(&path);

        let metadata = match std::fs::symlink_metadata(&candidate) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return if self.remove_file(&path) {
                    Ok(IndexUpdateOutcome::Removed)
                } else {
                    Ok(IndexUpdateOutcome::Unchanged)
                };
            }
            Err(source) => {
                return Err(IndexPathError::Io { path, source });
            }
        };

        // Ensure canonical target stays strictly inside `workspace_root` (blocks escaping symlinks).
        let canonical_file = match candidate.canonicalize() {
            Ok(resolved) => resolved,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                // Dangling symlink: reject if symlink target escapes or treat as removed if not indexed.
                if metadata.file_type().is_symlink() {
                    return Err(IndexPathError::OutsideWorkspace { path });
                }
                return if self.remove_file(&path) {
                    Ok(IndexUpdateOutcome::Removed)
                } else {
                    Ok(IndexUpdateOutcome::Unchanged)
                };
            }
            Err(source) => return Err(IndexPathError::Io { path, source }),
        };
        if !canonical_file.starts_with(&canonical_root) {
            return Err(IndexPathError::OutsideWorkspace { path });
        }
        if !canonical_file.is_file() {
            return Ok(IndexUpdateOutcome::Unchanged);
        }

        let target_meta =
            std::fs::metadata(&canonical_file).map_err(|source| IndexPathError::Io {
                path: path.clone(),
                source,
            })?;
        let mtime_ns = target_meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos());
        let byte_len = target_meta.len() as usize;

        if let Some(existing) = self.files.get(&path)
            && existing.extracted.entry.revision.byte_len == byte_len
            && mtime_ns.is_some()
            && existing.extracted.entry.revision.mtime_ns == mtime_ns
        {
            self.cache_hit_count += 1;
            return Ok(IndexUpdateOutcome::Unchanged);
        }

        let bytes = std::fs::read(&canonical_file).map_err(|source| IndexPathError::Io {
            path: path.clone(),
            source,
        })?;
        match String::from_utf8(bytes) {
            Ok(content) => Ok(self.upsert_content(&path, &content, mtime_ns)),
            Err(err) => {
                let raw = err.into_bytes();
                let hash = sha256_hex(&raw);
                if let Some(existing) = self.files.get_mut(&path)
                    && existing.extracted.entry.revision.content_sha256 == hash
                {
                    existing.extracted.entry.revision.mtime_ns = mtime_ns;
                    self.cache_hit_count += 1;
                    return Ok(IndexUpdateOutcome::Unchanged);
                }
                self.workspace_revision += 1;
                self.parse_count += 1;
                let revision =
                    FileRevision::from_bytes(&raw, mtime_ns, Some(self.workspace_revision));
                let entry = FileIndexEntry {
                    path: path.clone(),
                    language: "binary".to_owned(),
                    analysis_level: AnalysisLevel::FileLineFallback,
                    revision,
                    symbols: Vec::new(),
                    edges: Vec::new(),
                    line_count: 0,
                    has_parse_errors: false,
                };
                self.files.insert(
                    path.clone(),
                    CachedFile {
                        extracted: ExtractedFile {
                            entry,
                            imports: Vec::new(),
                            unresolved_calls: Vec::new(),
                        },
                    },
                );
                self.lsp_overlays.remove(&path);
                Ok(IndexUpdateOutcome::Updated)
            }
        }
    }

    /// Discard projections and overlays outside the current workspace scan.
    pub fn retain_files(&mut self, keep: impl Fn(&str) -> bool) {
        let previous = self.files.len() + self.lsp_overlays.len();
        self.files.retain(|path, _| keep(path));
        self.lsp_overlays.retain(|path, _| keep(path));
        if previous != self.files.len() + self.lsp_overlays.len() {
            self.workspace_revision += 1;
        }
    }

    /// Removes a deleted file and its symbols/edges/overlays from the index.
    pub fn remove_file(&mut self, rel_path: &str) -> bool {
        let path = normalize_rel_path(rel_path);
        let removed_file = self.files.remove(&path).is_some();
        let removed_overlay = self.lsp_overlays.remove(&path).is_some();
        if removed_file || removed_overlay {
            self.workspace_revision += 1;
            true
        } else {
            false
        }
    }

    /// Handles a file rename cleanly by dropping the old path and indexing the new path.
    pub fn rename_file(
        &mut self,
        old_rel_path: &str,
        new_rel_path: &str,
        content: &str,
        mtime_ns: Option<u128>,
    ) -> IndexUpdateOutcome {
        let old_path = normalize_rel_path(old_rel_path);
        let new_path = normalize_rel_path(new_rel_path);
        if old_path != new_path {
            self.remove_file(&old_path);
        }
        self.upsert_content(&new_path, content, mtime_ns)
    }

    /// Returns the cached [`FileIndexEntry`] for a path, if present.
    pub fn get_file(&self, rel_path: &str) -> Option<&FileIndexEntry> {
        let path = normalize_rel_path(rel_path);
        self.files.get(&path).map(|c| &c.extracted.entry)
    }

    /// Returns all indexed symbols for a given file path.
    pub fn symbols_for_file(&self, rel_path: &str) -> &[FileSymbol] {
        self.get_file(rel_path)
            .map_or(&[], |entry| entry.symbols.as_slice())
    }

    /// Maps a diff hunk onto cached symbols for `rel_path` without re-parsing.
    pub fn map_hunk(&self, rel_path: &str, hunk: LineSpan) -> Option<HunkSymbolMapping> {
        self.get_file(rel_path)
            .map(|entry| map_hunk_with_entry(entry, hunk))
    }

    /// Stores a live LSP enrichment overlay bound to the file's current revision.
    pub fn apply_lsp_enrichment(&mut self, mut input: LspEnrichmentInput) {
        let path = normalize_rel_path(&input.file_path);
        input.file_path = path.clone();
        if input.file_revision.is_none()
            && let Some(file) = self.files.get(&path)
        {
            input.file_revision = Some(file.extracted.entry.revision.clone());
        }
        self.lsp_overlays.insert(path, input);
    }

    /// Builds a deterministic [`RelationsProjection`] across all currently indexed workspace files.
    pub fn projection(&self) -> RelationsProjection {
        let mut projection = RelationsProjection {
            workspace_revision: self.workspace_revision,
            ..Default::default()
        };

        let all_paths: BTreeSet<String> = self.files.keys().cloned().collect();
        let mut resolved_file_imports: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

        for (path, cached) in &self.files {
            let entry = &cached.extracted.entry;
            projection.files.push(entry.summary());
            projection.symbols.extend(entry.symbols.iter().cloned());
            projection.edges.extend(entry.edges.iter().cloned());

            if entry.analysis_level == AnalysisLevel::FileLineFallback {
                projection.degraded = true;
                projection.notes.push(format!(
                    "{}: degraded to file/line fallback (unsupported language '{}')",
                    entry.path, entry.language
                ));
            }
            if entry.has_parse_errors {
                projection.degraded = true;
                projection.notes.push(format!(
                    "{}: partial AST parse (syntax recovery errors present)",
                    entry.path
                ));
            }

            // Resolve explicit relative / crate imports to workspace files when unambiguous.
            for import in &cached.extracted.imports {
                if let Some(target_file) =
                    resolve_import_to_workspace_file(path, import, &all_paths)
                {
                    resolved_file_imports
                        .entry(path.clone())
                        .or_default()
                        .insert(target_file.clone());
                    let file_edge = RelationEdge::new(
                        RelationNodeRef::File { path: path.clone() },
                        RelationNodeRef::File { path: target_file },
                        RelationKind::Imports,
                        RelationSource::StaticAnalysis,
                    )
                    .with_file_revision(entry.revision.clone())
                    .with_range(import.range.clone())
                    .with_note("ast_resolved_workspace_import");
                    projection.edges.push(file_edge);
                }
            }
        }

        // Resolve unambiguous cross-file static calls against explicitly imported workspace files.
        for (path, cached) in &self.files {
            let Some(imported_files) = resolved_file_imports.get(path) else {
                continue;
            };
            for call in &cached.extracted.unresolved_calls {
                if let Some(target_sym) = resolve_cross_file_call(call, imported_files, &self.files)
                {
                    let edge = RelationEdge::new(
                        RelationNodeRef::Symbol {
                            id: call.caller_id.clone(),
                            kind: Some(call.caller_kind),
                            line: Some(call.caller_line),
                        },
                        RelationNodeRef::Symbol {
                            id: target_sym.id.clone(),
                            kind: Some(target_sym.kind),
                            line: Some(target_sym.range.start_line),
                        },
                        RelationKind::Calls,
                        RelationSource::StaticAnalysis,
                    )
                    .with_file_revision(cached.extracted.entry.revision.clone())
                    .with_range(call.range.clone())
                    .with_note("ast_cross_file_imported_call");
                    projection.edges.push(edge);
                }
            }
        }

        // Merge any non-stale LSP overlays.
        for (path, overlay) in &self.lsp_overlays {
            let revision_matches = match (self.files.get(path), &overlay.file_revision) {
                (Some(cached), Some(rev)) => {
                    cached.extracted.entry.revision.content_sha256 == rev.content_sha256
                }
                (Some(_), None) => true,
                (None, _) => false,
            };
            if revision_matches {
                enrich_with_lsp(&mut projection, overlay.clone());
            }
        }

        projection.normalize();
        projection
    }

    /// Builds a single-file [`RelationsProjection`] for `rel_path`.
    pub fn file_projection(&self, rel_path: &str) -> Option<RelationsProjection> {
        let path = normalize_rel_path(rel_path);
        let cached = self.files.get(&path)?;
        let entry = &cached.extracted.entry;
        let mut projection = RelationsProjection {
            workspace_revision: self.workspace_revision,
            files: vec![entry.summary()],
            symbols: entry.symbols.clone(),
            edges: entry.edges.clone(),
            degraded: entry.analysis_level == AnalysisLevel::FileLineFallback
                || entry.has_parse_errors,
            notes: Vec::new(),
        };
        if entry.analysis_level == AnalysisLevel::FileLineFallback {
            projection.notes.push(format!(
                "{}: degraded to file/line fallback (unsupported language '{}')",
                entry.path, entry.language
            ));
        }
        if let Some(overlay) = self.lsp_overlays.get(&path)
            && overlay
                .file_revision
                .as_ref()
                .is_none_or(|rev| rev.content_sha256 == entry.revision.content_sha256)
        {
            enrich_with_lsp(&mut projection, overlay.clone());
        }
        projection.normalize();
        Some(projection)
    }
}

fn validate_relative_path(path: &str) -> Result<(), IndexPathError> {
    if path.is_empty() || path.contains('\0') {
        return Err(IndexPathError::OutsideWorkspace {
            path: path.to_owned(),
        });
    }
    let rel = Path::new(path);
    if rel.is_absolute() {
        return Err(IndexPathError::OutsideWorkspace {
            path: path.to_owned(),
        });
    }
    for component in rel.components() {
        match component {
            Component::Normal(part) if part != ".git" => {}
            _ => {
                return Err(IndexPathError::OutsideWorkspace {
                    path: path.to_owned(),
                });
            }
        }
    }
    Ok(())
}

mod resolution;
use resolution::{resolve_cross_file_call, resolve_import_to_workspace_file};
