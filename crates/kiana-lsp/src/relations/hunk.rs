//! Maps diff hunks and edited line spans to enclosing AST symbols or honest file/line fallbacks.

use serde::{Deserialize, Serialize};

use super::ast::extract_file_index;
use super::model::{
    AnalysisLevel, FileIndexEntry, FileRevision, FileSymbol, RelationNodeRef, RelationSource,
};

/// A 1-based inclusive line span representing a diff hunk or edited block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct LineSpan {
    /// 1-based inclusive start line.
    pub start_line: u32,
    /// 1-based inclusive end line.
    pub end_line: u32,
}

impl LineSpan {
    /// Constructs a normalized 1-based inclusive line span.
    pub fn new(start_line: u32, end_line: u32) -> Self {
        let start = start_line.max(1);
        let end = end_line.max(start);
        Self {
            start_line: start,
            end_line: end,
        }
    }

    /// Constructs a single-line span.
    pub fn single(line: u32) -> Self {
        Self::new(line, line)
    }
}

/// Result of mapping a diff hunk to enclosing symbols or a file/line fallback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct HunkSymbolMapping {
    /// 被映射文件的工作区相对路径。
    pub path: String,
    /// 这次改动对应的行区间（1 起算，含端点）。
    pub hunk: LineSpan,
    /// 映射时该文件的内容修订。
    pub file_revision: FileRevision,
    /// 这次映射可用的分析深度。
    pub analysis_level: AnalysisLevel,
    /// 这条映射结果的来源分类。
    pub source: RelationSource,
    /// Overlapping symbols ordered with innermost/most-specific symbols first, then outer containers.
    pub symbols: Vec<FileSymbol>,
    /// True when no AST symbol covers the hunk (unsupported language or top-level edit).
    pub fallback_to_file_line: bool,
    /// File+line fallback node populated whenever `fallback_to_file_line` is true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_node: Option<RelationNodeRef>,
    /// 可选的补充说明；没有时为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Maps a diff hunk (`path`, 1-based inclusive `hunk`, and UTF-8 `content`) to its enclosing symbols.
///
/// For unsupported languages or top-level edits outside any symbol declaration, degrades honestly
/// to a file+line fallback without fabricating synthetic symbols.
pub fn map_hunk_to_symbols(path: &str, hunk: LineSpan, content: &str) -> HunkSymbolMapping {
    let entry = extract_file_index(path, content, None, None);
    map_hunk_with_entry(&entry, hunk)
}

/// Maps a diff hunk against an already-indexed [`FileIndexEntry`] without re-parsing.
pub fn map_hunk_with_entry(entry: &FileIndexEntry, hunk: LineSpan) -> HunkSymbolMapping {
    let hunk = LineSpan::new(hunk.start_line, hunk.end_line);
    if entry.analysis_level == AnalysisLevel::FileLineFallback {
        return HunkSymbolMapping {
            path: entry.path.clone(),
            hunk,
            file_revision: entry.revision.clone(),
            analysis_level: AnalysisLevel::FileLineFallback,
            source: RelationSource::StaticAnalysis,
            symbols: Vec::new(),
            fallback_to_file_line: true,
            fallback_node: Some(RelationNodeRef::FileLineRange {
                path: entry.path.clone(),
                start_line: hunk.start_line,
                end_line: hunk.end_line,
            }),
            note: Some(format!(
                "file/line fallback: language '{}' has no AST symbol parser",
                entry.language
            )),
        };
    }

    let overlapping: Vec<FileSymbol> = entry
        .symbols
        .iter()
        .filter(|sym| sym.range.overlaps_lines(hunk.start_line, hunk.end_line))
        .cloned()
        .collect();

    if overlapping.is_empty() {
        return HunkSymbolMapping {
            path: entry.path.clone(),
            hunk,
            file_revision: entry.revision.clone(),
            analysis_level: entry.analysis_level,
            source: RelationSource::StaticAnalysis,
            symbols: Vec::new(),
            fallback_to_file_line: true,
            fallback_node: Some(RelationNodeRef::FileLineRange {
                path: entry.path.clone(),
                start_line: hunk.start_line,
                end_line: hunk.end_line,
            }),
            note: Some(
                "file/line fallback: edit falls outside symbol declarations (top-level code)"
                    .to_owned(),
            ),
        };
    }

    // Partition overlapping symbols into leaf (most-specific) symbols and strictly enclosing containers.
    let mut leaves = Vec::new();
    let mut containers = Vec::new();
    for (idx, candidate) in overlapping.iter().enumerate() {
        let strictly_encloses_another = overlapping.iter().enumerate().any(|(other_idx, other)| {
            idx != other_idx
                && candidate.range.start_byte <= other.range.start_byte
                && candidate.range.end_byte >= other.range.end_byte
                && (candidate.range.start_byte < other.range.start_byte
                    || candidate.range.end_byte > other.range.end_byte)
        });
        if strictly_encloses_another {
            containers.push(candidate.clone());
        } else {
            leaves.push(candidate.clone());
        }
    }

    // Order leaves by line position (then narrower span), followed by containers innermost-to-outermost.
    leaves.sort_by(|a, b| {
        a.range
            .start_line
            .cmp(&b.range.start_line)
            .then_with(|| a.range.line_span().cmp(&b.range.line_span()))
            .then_with(|| a.id.canonical_key().cmp(&b.id.canonical_key()))
    });
    containers.sort_by(|a, b| {
        a.range
            .line_span()
            .cmp(&b.range.line_span())
            .then_with(|| a.range.start_line.cmp(&b.range.start_line))
            .then_with(|| a.id.canonical_key().cmp(&b.id.canonical_key()))
    });

    leaves.extend(containers);

    HunkSymbolMapping {
        path: entry.path.clone(),
        hunk,
        file_revision: entry.revision.clone(),
        analysis_level: entry.analysis_level,
        source: RelationSource::StaticAnalysis,
        symbols: leaves,
        fallback_to_file_line: false,
        fallback_node: None,
        note: None,
    }
}
