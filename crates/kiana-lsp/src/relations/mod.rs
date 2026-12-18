//! Symbol-level engineering index, 6-state provenance relations engine, hunk-to-symbol
//! mapping, line-drift re-anchoring, and live LSP enrichment.
//!
//! All extracted AST/LSP symbols and edges carry explicit [`RelationSource::StaticAnalysis`]
//! provenance (never claiming runtime execution). Unsupported languages degrade honestly to
//! [`AnalysisLevel::FileLineFallback`] with zero fabricated symbols.

pub mod ast;
pub mod hunk;
pub mod index;
pub mod lsp_enrich;
pub mod model;
pub mod reanchor;

pub use ast::{AstLanguage, detect_language, extract_file_index};
pub use hunk::{HunkSymbolMapping, LineSpan, map_hunk_to_symbols, map_hunk_with_entry};
pub use index::{IndexPathError, IndexStats, IndexUpdateOutcome, SymbolIndex};
pub use lsp_enrich::{
    LspEnrichmentInput, LspEnrichmentOutcome, enrich_file_with_live_lsp, enrich_with_lsp,
};
pub use model::{
    AnalysisLevel, FileIndexEntry, FileRelationsSummary, FileRevision, FileSymbol, RelationEdge,
    RelationKind, RelationNodeRef, RelationSource, RelationsProjection, SymbolId, SymbolKind,
    SymbolRange,
};
pub use reanchor::{AnchorRequest, ReanchorResult, ReanchorStatus, reanchor_range};
