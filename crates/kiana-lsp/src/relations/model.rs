//! Canonical data types for symbol indexing, relation graphs, and 6-state provenance.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Canonical 6-state provenance classification matching SPEC §5.3 & `TUI_RUNTIME_CONTRACT.md`.
///
/// Every edge in [`RelationsProjection`] MUST carry an explicit `RelationSource`.
/// Ambiguous concurrent shared-workspace writes or legacy unverified links MUST use
/// [`RelationSource::Unknown`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelationSource {
    /// Recorded authoritatively by host runtime, Work ledger, or signed receipt.
    Recorded,
    /// Extracted deterministically by `kiana-lsp` or the tree-sitter AST/symbol index.
    StaticAnalysis,
    /// Observed directly during live tool execution, file touch, or test run.
    RuntimeObserved,
    /// Heuristic or LLM-inferred link; clients MUST surface an explicit `Inferred` badge.
    Inferred,
    /// Explicitly pinned, annotated, or declared by the user.
    UserDeclared,
    /// Ambiguous concurrent write or legacy/unverified record lacking provenance metadata.
    Unknown,
}

/// Depth of analysis available for an indexed file or symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnalysisLevel {
    /// Extracted deterministically via tree-sitter AST for a supported language.
    Ast,
    /// Enriched via a live language server (`documentSymbol`, `references`, `callHierarchy`).
    Lsp,
    /// Language has no AST/LSP parser; degraded honestly to file/line-level relations.
    FileLineFallback,
}

/// Structural classification of an indexed code symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SymbolKind {
    /// 模块或命名空间：Rust `mod`、TS/JS `namespace`，以及 LSP kind 2..=4。
    Module,
    /// 独立函数：Rust 顶层或函数体内嵌套的 `fn`、Python `def`、TS 函数声明（不在类型或 trait 里）；LSP kind 12。
    Function,
    /// 类型或 trait 里的方法：Rust impl/trait 内的 `fn`（含 `function_signature_item`）、Python/TS 类方法；LSP kind 6 或 9。
    Method,
    /// 结构体：Rust `struct`/`union`（LSP kind 23）。
    Struct,
    /// 类：Python `class`、TS/JS `class`（LSP kind 5）。
    Class,
    /// 枚举：Rust `enum`、TS/JS `enum`（LSP kind 10 或 22）。
    Enum,
    /// Rust 的 `trait` 声明（只由 AST 提取，没有对应的 LSP kind）。
    Trait,
    /// 接口：TS/JS `interface`（LSP kind 11）。
    Interface,
    /// Rust 的 `impl` 块（以目标类型名生成符号，只由 AST 提取）。
    Impl,
    /// 常量：Rust `const`、Python/TS 的常量声明（LSP kind 14）。
    Constant,
    /// Rust 的 `static` 静态变量（只由 AST 提取）。
    Static,
    /// 类型别名：Rust/TS 的 `type`、Python 类型别名（LSP kind 26）。
    TypeAlias,
    /// LSP 返回的 kind 没有专门映射时的兜底种类（例如 LSP kind 13 变量）；AST 提取器不会产生该种类（Python/TS 普通变量声明不建符号，常量声明为 `Constant`）。
    Variable,
    /// 整个文件（LSP kind 1）。
    File,
}

/// Stable symbol identifier within a workspace, distinguishing overloads explicitly.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SymbolId {
    /// Workspace-relative POSIX path (forward slashes, no leading `./`).
    pub path: String,
    /// Qualified symbol name within the file (for example, `WorkEngine::resolve_scope`).
    pub qualified_name: String,
    /// Zero-based disambiguator when multiple declarations share a qualified name in one file.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub overload_index: u32,
}

impl SymbolId {
    /// Creates a symbol identifier with overload index `0`.
    pub fn new(path: impl Into<String>, qualified_name: impl Into<String>) -> Self {
        Self {
            path: normalize_rel_path(&path.into()),
            qualified_name: qualified_name.into(),
            overload_index: 0,
        }
    }

    /// Creates a symbol identifier with an explicit overload disambiguator.
    pub fn with_overload(
        path: impl Into<String>,
        qualified_name: impl Into<String>,
        overload_index: u32,
    ) -> Self {
        Self {
            path: normalize_rel_path(&path.into()),
            qualified_name: qualified_name.into(),
            overload_index,
        }
    }

    /// Creates a file-scoped synthetic identifier (used only when representing file nodes).
    pub fn file(path: impl Into<String>) -> Self {
        Self::new(path, "<file>")
    }

    /// Returns a deterministic canonical string representation suitable for edge IDs.
    pub fn canonical_key(&self) -> String {
        if self.overload_index == 0 {
            format!("{}::{}", self.path, self.qualified_name)
        } else {
            format!(
                "{}::{}#{}",
                self.path, self.qualified_name, self.overload_index
            )
        }
    }
}

/// Exact 1-based line/column span and 0-based byte range within a specific file revision.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct SymbolRange {
    /// 1-based inclusive start line.
    pub start_line: u32,
    /// 1-based inclusive start column within `start_line`.
    pub start_column: u32,
    /// 1-based inclusive end line.
    pub end_line: u32,
    /// 1-based inclusive end column within `end_line`.
    pub end_column: u32,
    /// 0-based inclusive start byte offset in UTF-8 source text.
    pub start_byte: usize,
    /// 0-based exclusive end byte offset in UTF-8 source text.
    pub end_byte: usize,
}

impl SymbolRange {
    /// Constructs a `SymbolRange` from 1-based inclusive line numbers and source text.
    pub fn from_lines(source: &str, start_line: u32, end_line: u32) -> Self {
        let lines = line_byte_spans(source);
        if lines.is_empty() {
            return Self {
                start_line: 1,
                start_column: 1,
                end_line: 1,
                end_column: 1,
                start_byte: 0,
                end_byte: 0,
            };
        }
        let max_line = lines.len() as u32;
        let clamped_start = start_line.clamp(1, max_line);
        let clamped_end = end_line.clamp(clamped_start, max_line);
        let (start_byte, _) = lines[(clamped_start - 1) as usize];
        let (end_line_start, end_byte) = lines[(clamped_end - 1) as usize];
        let end_column = (end_byte.saturating_sub(end_line_start) as u32).saturating_add(1);
        Self {
            start_line: clamped_start,
            start_column: 1,
            end_line: clamped_end,
            end_column,
            start_byte,
            end_byte,
        }
    }

    /// Returns true if this symbol range overlaps the inclusive 1-based `[start_line, end_line]`.
    pub fn overlaps_lines(&self, start_line: u32, end_line: u32) -> bool {
        let lo = start_line.min(end_line);
        let hi = start_line.max(end_line);
        self.start_line <= hi && self.end_line >= lo
    }

    /// Returns true if this symbol range encloses the given 1-based line.
    pub fn contains_line(&self, line: u32) -> bool {
        self.start_line <= line && line <= self.end_line
    }

    /// Returns the number of 1-based lines covered by this range.
    pub fn line_span(&self) -> u32 {
        self.end_line.saturating_sub(self.start_line) + 1
    }
}

/// Content-bound file version metadata so stale `(path, line)` pairs are never trusted blindly.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct FileRevision {
    /// Hex-encoded SHA-256 digest of the indexed file bytes.
    pub content_sha256: String,
    /// Byte length of the indexed file content.
    pub byte_len: usize,
    /// Optional filesystem mtime in Unix nanoseconds for fast incremental checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtime_ns: Option<u128>,
    /// Optional workspace revision counter active when this file was indexed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_revision: Option<u64>,
}

impl FileRevision {
    /// Computes a content-bound `FileRevision` from raw bytes.
    pub fn from_bytes(
        bytes: &[u8],
        mtime_ns: Option<u128>,
        workspace_revision: Option<u64>,
    ) -> Self {
        Self {
            content_sha256: sha256_hex(bytes),
            byte_len: bytes.len(),
            mtime_ns,
            workspace_revision,
        }
    }

    /// Computes a content-bound `FileRevision` from UTF-8 source text.
    pub fn from_content(
        content: &str,
        mtime_ns: Option<u128>,
        workspace_revision: Option<u64>,
    ) -> Self {
        Self::from_bytes(content.as_bytes(), mtime_ns, workspace_revision)
    }
}

/// An indexed declaration inside a workspace file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct FileSymbol {
    /// 这个符号的稳定标识。
    pub id: SymbolId,
    /// 符号的短名。
    pub name: String,
    /// 带容器前缀的限定名。
    pub qualified_name: String,
    /// 符号的结构种类。
    pub kind: SymbolKind,
    /// 符号覆盖的完整范围。
    pub range: SymbolRange,
    /// 符号名的精确范围；没有时为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_range: Option<SymbolRange>,
    /// 父符号的标识；顶层符号为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<SymbolId>,
    /// 符号签名文本；没有时为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    /// 该符号所在文件的内容修订。
    pub file_revision: FileRevision,
    /// 该符号的来源分类。
    pub source: RelationSource,
    /// 该符号的分析深度。
    pub analysis_level: AnalysisLevel,
}

/// Typed relation edge kinds spanning code structure, execution, governance, and verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelationKind {
    /// 包含关系：父符号包含子符号。
    ContainsSymbol,
    /// 导入关系：文件引用另一个模块。
    Imports,
    /// 调用关系：调用方指向被调用的符号。
    Calls,
    /// 被调用关系：被调用方指向调用方。
    CalledBy,
    /// 引用关系：某个符号被别处引用。
    References,
    /// 类型引用关系。
    TypeReference,
    /// 任务依赖关系。
    TaskDependency,
    /// Agent 委派关系。
    AgentDelegation,
    /// 工具调用关系。
    ToolCall,
    /// 文件变更关系。
    FileMutation,
    /// 决策记录关联。
    Decision,
    /// 测试与实现的关联。
    TestLink,
    /// 验收证据关联。
    AcceptanceEvidence,
}

/// Typed endpoint of a [`RelationEdge`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "node_kind", rename_all = "snake_case")]
pub enum RelationNodeRef {
    /// 文件节点，只有工作区相对路径。
    File {
        /// 工作区相对路径。
        path: String,
    },
    /// 文件加行区间的节点。
    FileLineRange {
        /// 工作区相对路径。
        path: String,
        /// 起始行号（0 起算）。
        start_line: u32,
        /// 结束行号（不含）。
        end_line: u32,
    },
    /// 符号节点。
    Symbol {
        /// 符号的稳定标识。
        id: SymbolId,
        /// 符号种类；来源没给时为 `None`。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<SymbolKind>,
        /// 符号所在行号；来源没给时为 `None`。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line: Option<u32>,
    },
    /// 模块节点。
    Module {
        /// 模块目标的名称或路径。
        target: String,
    },
    /// 业务实体节点。
    Entity {
        /// 实体种类，如 `decision` 或 `test_link`。
        entity_type: String,
        /// 实体在该种类下的标识。
        id: String,
    },
}

impl RelationNodeRef {
    /// Returns the workspace-relative path referenced by this node, if any.
    pub fn file_path(&self) -> Option<&str> {
        match self {
            Self::File { path } | Self::FileLineRange { path, .. } => Some(path.as_str()),
            Self::Symbol { id, .. } => Some(id.path.as_str()),
            Self::Module { .. } | Self::Entity { .. } => None,
        }
    }

    /// Returns a stable key representing this node independent of cosmetic metadata.
    pub fn identity_key(&self) -> String {
        match self {
            Self::File { path } => format!("file:{path}"),
            Self::FileLineRange {
                path,
                start_line,
                end_line,
            } => format!("file_range:{path}:{start_line}-{end_line}"),
            Self::Symbol { id, .. } => format!("symbol:{}", id.canonical_key()),
            Self::Module { target } => format!("module:{target}"),
            Self::Entity { entity_type, id } => format!("entity:{entity_type}:{id}"),
        }
    }
}

/// Directed edge in the engineering relations graph with mandatory provenance tagging.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RelationEdge {
    /// Deterministic edge identifier derived from endpoints, kind, and provenance source.
    pub id: String,
    /// 边的起点。
    pub from: RelationNodeRef,
    /// 边的终点。
    pub to: RelationNodeRef,
    /// 这条边的种类。
    pub kind: RelationKind,
    /// Mandatory provenance tag; unattributed edges are forbidden.
    pub source: RelationSource,
    /// Content-hash revision of the source file when this edge was extracted/observed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_revision: Option<FileRevision>,
    /// Workspace revision when this edge was observed/verified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_workspace_revision: Option<u64>,
    /// True whenever the referenced file hash or workspace revision advanced past capture.
    pub stale: bool,
    /// Optional confidence score in `0..=100` (exact integer for deterministic JSON).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<u8>,
    /// Optional factual provenance note (for example, `ast_static_call`, `lsp_call_hierarchy`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// Optional artifact reference URI (for example, `artifact://<id>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_ref: Option<String>,
    /// Optional exact source location where this relation originates (call/import/reference site).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<SymbolRange>,
}

/// Summary metadata for a single file included in [`RelationsProjection`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct FileRelationsSummary {
    /// 文件的工作区相对路径。
    pub path: String,
    /// 文件的语言标识。
    pub language: String,
    /// 该文件的分析深度。
    pub analysis_level: AnalysisLevel,
    /// 该文件的内容修订。
    pub revision: FileRevision,
    /// 文件的总行数。
    pub line_count: u32,
    /// 文件内的符号数。
    pub symbol_count: usize,
    /// 解析时是否出现过错误。
    pub has_parse_errors: bool,
}

/// Full indexed record for one workspace file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct FileIndexEntry {
    /// 文件的工作区相对路径。
    pub path: String,
    /// 文件的语言标识。
    pub language: String,
    /// 该文件的分析深度。
    pub analysis_level: AnalysisLevel,
    /// 该文件的内容修订。
    pub revision: FileRevision,
    /// 该文件里索引到的符号。
    pub symbols: Vec<FileSymbol>,
    /// 该文件相关的边。
    pub edges: Vec<RelationEdge>,
    /// 文件的总行数。
    pub line_count: u32,
    /// 解析时是否出现过错误。
    pub has_parse_errors: bool,
}

impl FileIndexEntry {
    /// Produces a compact [`FileRelationsSummary`] for projection envelopes.
    pub fn summary(&self) -> FileRelationsSummary {
        FileRelationsSummary {
            path: self.path.clone(),
            language: self.language.clone(),
            analysis_level: self.analysis_level,
            revision: self.revision.clone(),
            line_count: self.line_count,
            symbol_count: self.symbols.len(),
            has_parse_errors: self.has_parse_errors,
        }
    }
}

/// Shared projection of indexed files, symbols, and provenance-tagged relation edges.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RelationsProjection {
    /// 整个投影对应的 workspace 修订号。
    pub workspace_revision: u64,
    /// 参与投影的文件摘要。
    pub files: Vec<FileRelationsSummary>,
    /// 投影里所有文件符号。
    pub symbols: Vec<FileSymbol>,
    /// 投影里所有关系边。
    pub edges: Vec<RelationEdge>,
    /// True if any file degraded to `FileLineFallback`, had parse errors, or lacked LSP enrichment.
    pub degraded: bool,
    /// 投影过程中记录的可选提示。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl RelationsProjection {
    /// Recomputes `stale` flags on all edges against current content hashes and workspace revision.
    pub fn recompute_staleness(
        &mut self,
        current_file_hashes: &BTreeMap<String, String>,
        current_workspace_revision: u64,
    ) {
        self.workspace_revision = current_workspace_revision;
        for edge in &mut self.edges {
            let mut stale = false;
            if let Some(observed_rev) = edge.observed_workspace_revision
                && current_workspace_revision > observed_rev
                && let Some(path) = edge.from.file_path().or_else(|| edge.to.file_path())
                && let Some(edge_rev) = &edge.file_revision
                && current_file_hashes.get(path) != Some(&edge_rev.content_sha256)
            {
                stale = true;
            }
            if let Some(edge_rev) = &edge.file_revision
                && let Some(path) = edge.from.file_path()
            {
                match current_file_hashes.get(path) {
                    Some(current_hash) if current_hash != &edge_rev.content_sha256 => {
                        stale = true;
                    }
                    None => {
                        stale = true;
                    }
                    _ => {}
                }
            }
            if let Some(observed_rev) = edge.observed_workspace_revision
                && edge.file_revision.is_none()
                && current_workspace_revision > observed_rev
            {
                stale = true;
            }
            edge.stale = stale;
        }
    }

    /// Deduplicates edges deterministically by `(from, to, kind, source)`, preferring richer metadata.
    pub fn dedup_edges(&mut self) {
        let mut by_key: BTreeMap<(String, String, RelationKind, RelationSource), RelationEdge> =
            BTreeMap::new();
        for edge in self.edges.drain(..) {
            let key = edge.dedup_key();
            match by_key.get_mut(&key) {
                Some(existing) => merge_edge(existing, edge),
                None => {
                    by_key.insert(key, edge);
                }
            }
        }
        self.edges = by_key.into_values().collect();
    }

    /// Sorts files, symbols, notes, and edges into a deterministic canonical order.
    pub fn normalize(&mut self) {
        self.files.sort_by(|a, b| a.path.cmp(&b.path));
        self.symbols.sort_by(|a, b| {
            a.id.path
                .cmp(&b.id.path)
                .then_with(|| a.range.start_line.cmp(&b.range.start_line))
                .then_with(|| a.range.start_byte.cmp(&b.range.start_byte))
                .then_with(|| a.id.canonical_key().cmp(&b.id.canonical_key()))
        });
        self.dedup_edges();
        let unique_notes: BTreeSet<String> = self.notes.drain(..).collect();
        self.notes = unique_notes.into_iter().collect();
    }

    /// Returns all edges matching a specific provenance source.
    pub fn edges_by_source(&self, source: RelationSource) -> Vec<&RelationEdge> {
        self.edges
            .iter()
            .filter(|edge| edge.source == source)
            .collect()
    }

    /// Serializes this projection via `kiana-json` deterministic JSON formatting.
    pub fn to_canonical_json(&self) -> Result<String, serde_json::Error> {
        let value = serde_json::to_value(self)?;
        Ok(kiana_json::js_object::stringify(&value))
    }
}

mod identity;
mod impls;
use identity::{compute_edge_id, merge_edge};
pub(crate) use identity::{line_byte_spans, normalize_rel_path, sha256_hex};

fn is_zero(value: &u32) -> bool {
    *value == 0
}
