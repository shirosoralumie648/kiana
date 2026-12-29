//! Tree-sitter AST symbol, import, and local static call extractor with file/line fallback.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use tree_sitter::{Language, Node, Parser, Tree};

use super::model::{
    AnalysisLevel, FileIndexEntry, FileRevision, FileSymbol, RelationEdge, RelationKind,
    RelationNodeRef, RelationSource, SymbolId, SymbolKind, SymbolRange, line_byte_spans,
    normalize_rel_path,
};

/// Languages supported by the built-in tree-sitter AST symbol extractor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AstLanguage {
    /// 由 tree-sitter 解析的 Rust 源文件。
    Rust,
    /// 由 tree-sitter 解析的 TypeScript 源文件。
    TypeScript,
    /// 由 tree-sitter 解析的 TSX 源文件。
    Tsx,
    /// 由 tree-sitter 解析的 JavaScript 源文件。
    JavaScript,
    /// 由 tree-sitter 解析的 JSX 源文件。
    Jsx,
    /// 由 tree-sitter 解析的 Python 源文件。
    Python,
}

impl AstLanguage {
    /// Canonical lowercase language identifier.
    pub fn language_id(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::TypeScript => "typescript",
            Self::Tsx => "typescriptreact",
            Self::JavaScript => "javascript",
            Self::Jsx => "javascriptreact",
            Self::Python => "python",
        }
    }

    fn tree_sitter_language(self) -> Language {
        match self {
            Self::Rust => tree_sitter_rust::LANGUAGE.into(),
            Self::TypeScript | Self::JavaScript => {
                tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()
            }
            Self::Tsx | Self::Jsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Self::Python => tree_sitter_python::LANGUAGE.into(),
        }
    }
}

/// Detects whether a file path has AST support and returns its canonical language name.
pub fn detect_language(path: &str) -> (Option<AstLanguage>, String) {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("rs") => (Some(AstLanguage::Rust), "rust".to_owned()),
        Some("ts" | "mts" | "cts") => (Some(AstLanguage::TypeScript), "typescript".to_owned()),
        Some("tsx") => (Some(AstLanguage::Tsx), "typescriptreact".to_owned()),
        Some("js" | "mjs" | "cjs") => (Some(AstLanguage::JavaScript), "javascript".to_owned()),
        Some("jsx") => (Some(AstLanguage::Jsx), "javascriptreact".to_owned()),
        Some("py" | "pyi" | "pyw") => (Some(AstLanguage::Python), "python".to_owned()),
        Some("toml") => (None, "toml".to_owned()),
        Some("json" | "jsonc") => (None, "json".to_owned()),
        Some("yaml" | "yml") => (None, "yaml".to_owned()),
        Some("md" | "markdown") => (None, "markdown".to_owned()),
        Some("txt") => (None, "plaintext".to_owned()),
        Some(other) => (None, other.to_owned()),
        None => (None, "plaintext".to_owned()),
    }
}

/// Internal call site recorded during AST parsing for local or unambiguous cross-file resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawCallSite {
    pub caller_id: SymbolId,
    pub caller_kind: SymbolKind,
    pub caller_line: u32,
    pub caller_scope: Option<String>,
    pub callee: CalleeRef,
    pub range: SymbolRange,
}

/// Extracted syntactic callee form inside a function or method body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CalleeRef {
    /// Bare identifier call such as `helper(...)`.
    Bare(String),
    /// Qualified call such as `Self::helper(...)`, `Engine::run(...)`, or `utils::parse(...)`.
    Scoped(String),
    /// Method call on `self`, `this`, or `cls`.
    SelfMethod(String),
    /// Member call on a named receiver such as `Engine.run(...)` or `mod_alias.foo(...)`.
    Member { receiver: String, method: String },
}

/// Extracted import statement metadata used both for `Imports` edges and workspace resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExtractedImport {
    pub target: String,
    pub range: SymbolRange,
}

/// Full extraction output including auxiliary call/import metadata for workspace indexing.
#[derive(Debug, Clone)]
pub(crate) struct ExtractedFile {
    pub entry: FileIndexEntry,
    pub imports: Vec<ExtractedImport>,
    pub unresolved_calls: Vec<RawCallSite>,
}

/// Extracts symbols, static imports, and local static calls for one file.
///
/// Unsupported languages degrade cleanly to [`AnalysisLevel::FileLineFallback`] with zero
/// fabricated symbols or edges.
pub fn extract_file_index(
    rel_path: &str,
    content: &str,
    mtime_ns: Option<u128>,
    workspace_revision: Option<u64>,
) -> FileIndexEntry {
    extract_file_detailed(rel_path, content, mtime_ns, workspace_revision).entry
}

pub(crate) fn extract_file_detailed(
    rel_path: &str,
    content: &str,
    mtime_ns: Option<u128>,
    workspace_revision: Option<u64>,
) -> ExtractedFile {
    let path = normalize_rel_path(rel_path);
    let revision = FileRevision::from_content(content, mtime_ns, workspace_revision);
    let line_count = line_byte_spans(content).len() as u32;
    let (ast_lang, language) = detect_language(&path);

    let Some(ast_lang) = ast_lang else {
        return ExtractedFile {
            entry: FileIndexEntry {
                path,
                language,
                analysis_level: AnalysisLevel::FileLineFallback,
                revision,
                symbols: Vec::new(),
                edges: Vec::new(),
                line_count,
                has_parse_errors: false,
            },
            imports: Vec::new(),
            unresolved_calls: Vec::new(),
        };
    };

    let Some(tree) = parse_source(ast_lang, content) else {
        return ExtractedFile {
            entry: FileIndexEntry {
                path,
                language,
                analysis_level: AnalysisLevel::FileLineFallback,
                revision,
                symbols: Vec::new(),
                edges: Vec::new(),
                line_count,
                has_parse_errors: true,
            },
            imports: Vec::new(),
            unresolved_calls: Vec::new(),
        };
    };

    let has_parse_errors = tree.root_node().has_error();
    let mut ctx = ExtractorContext::new(path.clone(), content, revision.clone());
    match ast_lang {
        AstLanguage::Rust => extract_rust(tree.root_node(), &mut ctx, None, None),
        AstLanguage::TypeScript | AstLanguage::Tsx | AstLanguage::JavaScript | AstLanguage::Jsx => {
            extract_ts_js(tree.root_node(), &mut ctx, None, None)
        }
        AstLanguage::Python => extract_python(tree.root_node(), &mut ctx, None, None),
    }

    let (edges, unresolved_calls) = ctx.finalize_edges();
    ExtractedFile {
        entry: FileIndexEntry {
            path,
            language,
            analysis_level: AnalysisLevel::Ast,
            revision,
            symbols: ctx.symbols,
            edges,
            line_count,
            has_parse_errors,
        },
        imports: ctx.imports,
        unresolved_calls,
    }
}

fn parse_source(language: AstLanguage, source: &str) -> Option<Tree> {
    let primary = parse_with_language(language.tree_sitter_language(), source)?;
    if language == AstLanguage::JavaScript
        && primary.root_node().has_error()
        && let Some(tsx_tree) =
            parse_with_language(tree_sitter_typescript::LANGUAGE_TSX.into(), source)
        && !tsx_tree.root_node().has_error()
    {
        return Some(tsx_tree);
    }
    Some(primary)
}

fn parse_with_language(language: Language, source: &str) -> Option<Tree> {
    let mut parser = Parser::new();
    parser.set_language(&language).ok()?;
    parser.parse(source, None)
}

struct ExtractorContext<'a> {
    path: String,
    source: &'a str,
    revision: FileRevision,
    symbols: Vec<FileSymbol>,
    overload_counts: HashMap<String, u32>,
    imports: Vec<ExtractedImport>,
    raw_calls: Vec<RawCallSite>,
}

impl<'a> ExtractorContext<'a> {
    fn new(path: String, source: &'a str, revision: FileRevision) -> Self {
        Self {
            path,
            source,
            revision,
            symbols: Vec::new(),
            overload_counts: HashMap::new(),
            imports: Vec::new(),
            raw_calls: Vec::new(),
        }
    }

    fn text(&self, node: Node<'_>) -> &'a str {
        node.utf8_text(self.source.as_bytes()).unwrap_or_default()
    }

    fn node_range(&self, node: Node<'_>) -> SymbolRange {
        let start = node.start_position();
        let end = node.end_position();
        let start_line = start.row as u32 + 1;
        let start_column = start.column as u32 + 1;
        let (end_line, end_column) = if end.column == 0 && end.row > start.row {
            (end.row as u32, 1)
        } else {
            (end.row as u32 + 1, end.column as u32 + 1)
        };
        SymbolRange {
            start_line,
            start_column,
            end_line: end_line.max(start_line),
            end_column,
            start_byte: node.start_byte(),
            end_byte: node.end_byte(),
        }
    }

    fn signature_line(&self, node: Node<'_>) -> Option<String> {
        let raw = self.text(node);
        let first = raw.lines().next()?.trim();
        if first.is_empty() {
            return None;
        }
        let cleaned = first.trim_end_matches('{').trim();
        let truncated = if cleaned.len() > 160 {
            let mut boundary = 160;
            while !cleaned.is_char_boundary(boundary) && boundary > 0 {
                boundary -= 1;
            }
            format!("{}...", &cleaned[..boundary])
        } else {
            cleaned.to_owned()
        };
        (!truncated.is_empty()).then_some(truncated)
    }

    fn push_symbol(
        &mut self,
        name: String,
        scope_prefix: Option<&str>,
        kind: SymbolKind,
        node: Node<'_>,
        selection_node: Option<Node<'_>>,
        parent: Option<SymbolId>,
    ) -> SymbolId {
        let qualified_name = match scope_prefix {
            Some(prefix) if !prefix.is_empty() => format!("{prefix}::{name}"),
            _ => name.clone(),
        };
        let overload_index = {
            let counter = self
                .overload_counts
                .entry(qualified_name.clone())
                .or_insert(0);
            let idx = *counter;
            *counter += 1;
            idx
        };
        let id = SymbolId::with_overload(&self.path, qualified_name.clone(), overload_index);
        let range = self.node_range(node);
        let selection_range = selection_node.map(|n| self.node_range(n));
        let signature = self.signature_line(node);
        self.symbols.push(FileSymbol {
            id: id.clone(),
            name,
            qualified_name,
            kind,
            range,
            selection_range,
            parent,
            signature,
            file_revision: self.revision.clone(),
            source: RelationSource::StaticAnalysis,
            analysis_level: AnalysisLevel::Ast,
        });
        id
    }

    fn push_import(&mut self, target: String, node: Node<'_>) {
        let target = target.trim().to_owned();
        if target.is_empty() {
            return;
        }
        self.imports.push(ExtractedImport {
            target,
            range: self.node_range(node),
        });
    }

    fn push_call(
        &mut self,
        caller_id: &SymbolId,
        caller_kind: SymbolKind,
        caller_line: u32,
        caller_scope: Option<&str>,
        callee: CalleeRef,
        node: Node<'_>,
    ) {
        self.raw_calls.push(RawCallSite {
            caller_id: caller_id.clone(),
            caller_kind,
            caller_line,
            caller_scope: caller_scope.map(ToOwned::to_owned),
            callee,
            range: self.node_range(node),
        });
    }

    fn finalize_edges(&self) -> (Vec<RelationEdge>, Vec<RawCallSite>) {
        let mut edges = Vec::new();
        let file_node = RelationNodeRef::File {
            path: self.path.clone(),
        };

        // 1. ContainsSymbol edges (`File -> Symbol`), strictly `StaticAnalysis`.
        for symbol in &self.symbols {
            let edge = RelationEdge::new(
                file_node.clone(),
                RelationNodeRef::Symbol {
                    id: symbol.id.clone(),
                    kind: Some(symbol.kind),
                    line: Some(symbol.range.start_line),
                },
                RelationKind::ContainsSymbol,
                RelationSource::StaticAnalysis,
            )
            .with_file_revision(self.revision.clone())
            .with_range(symbol.range.clone())
            .with_note("ast_symbol_declaration");
            edges.push(edge);
        }

        // 2. Imports edges (`File -> Module`), strictly `StaticAnalysis`.
        for import in &self.imports {
            let edge = RelationEdge::new(
                file_node.clone(),
                RelationNodeRef::Module {
                    target: import.target.clone(),
                },
                RelationKind::Imports,
                RelationSource::StaticAnalysis,
            )
            .with_file_revision(self.revision.clone())
            .with_range(import.range.clone())
            .with_note("ast_static_import");
            edges.push(edge);
        }

        // 3. Local static call edges (`Symbol -> Symbol`), strictly `StaticAnalysis`.
        // Build lookup indices over callable symbols defined in this file.
        let mut by_qualified: BTreeMap<&str, Vec<&FileSymbol>> = BTreeMap::new();
        let mut top_level_by_name: BTreeMap<&str, Vec<&FileSymbol>> = BTreeMap::new();
        for sym in &self.symbols {
            if !is_callable_target(sym.kind) {
                continue;
            }
            by_qualified
                .entry(sym.qualified_name.as_str())
                .or_default()
                .push(sym);
            if sym.parent.is_none() || sym.kind == SymbolKind::Function {
                top_level_by_name
                    .entry(sym.name.as_str())
                    .or_default()
                    .push(sym);
            }
        }

        let mut unresolved = Vec::new();
        for call in &self.raw_calls {
            if let Some(target) = resolve_local_call(call, &by_qualified, &top_level_by_name) {
                let edge = RelationEdge::new(
                    RelationNodeRef::Symbol {
                        id: call.caller_id.clone(),
                        kind: Some(call.caller_kind),
                        line: Some(call.caller_line),
                    },
                    RelationNodeRef::Symbol {
                        id: target.id.clone(),
                        kind: Some(target.kind),
                        line: Some(target.range.start_line),
                    },
                    RelationKind::Calls,
                    RelationSource::StaticAnalysis,
                )
                .with_file_revision(self.revision.clone())
                .with_range(call.range.clone())
                .with_note("ast_static_call");
                edges.push(edge);
            } else {
                unresolved.push(call.clone());
            }
        }

        (edges, unresolved)
    }
}

fn is_callable_target(kind: SymbolKind) -> bool {
    matches!(
        kind,
        SymbolKind::Function | SymbolKind::Method | SymbolKind::Class | SymbolKind::Struct
    )
}

fn resolve_local_call<'a>(
    call: &RawCallSite,
    by_qualified: &BTreeMap<&'a str, Vec<&'a FileSymbol>>,
    top_level_by_name: &BTreeMap<&'a str, Vec<&'a FileSymbol>>,
) -> Option<&'a FileSymbol> {
    match &call.callee {
        CalleeRef::SelfMethod(method) => {
            let scope = call.caller_scope.as_deref()?;
            let qualified = format!("{scope}::{method}");
            unique_symbol(by_qualified.get(qualified.as_str()))
        }
        CalleeRef::Bare(name) => {
            if let Some(scope) = call.caller_scope.as_deref() {
                let scoped = format!("{scope}::{name}");
                if let Some(sym) = unique_symbol(by_qualified.get(scoped.as_str())) {
                    return Some(sym);
                }
            }
            unique_symbol(top_level_by_name.get(name.as_str()))
        }
        CalleeRef::Scoped(path) => {
            let normalized = path.replace(' ', "");
            if let Some(rest) = normalized.strip_prefix("Self::") {
                let scope = call.caller_scope.as_deref()?;
                let qualified = format!("{scope}::{rest}");
                return unique_symbol(by_qualified.get(qualified.as_str()));
            }
            if let Some(sym) = unique_symbol(by_qualified.get(normalized.as_str())) {
                return Some(sym);
            }
            if let Some(scope) = call.caller_scope.as_deref() {
                let scoped = format!("{scope}::{normalized}");
                if let Some(sym) = unique_symbol(by_qualified.get(scoped.as_str())) {
                    return Some(sym);
                }
            }
            let suffix = format!("::{normalized}");
            let matches: Vec<&FileSymbol> = by_qualified
                .iter()
                .filter(|(qname, _)| qname.ends_with(&suffix))
                .flat_map(|(_, syms)| syms.iter().copied())
                .collect();
            (matches.len() == 1).then(|| matches[0])
        }
        CalleeRef::Member { receiver, method } => {
            let qualified = format!("{receiver}::{method}");
            if let Some(sym) = unique_symbol(by_qualified.get(qualified.as_str())) {
                return Some(sym);
            }
            if let Some(scope) = call.caller_scope.as_deref() {
                let scoped = format!("{scope}::{receiver}::{method}");
                if let Some(sym) = unique_symbol(by_qualified.get(scoped.as_str())) {
                    return Some(sym);
                }
            }
            // Do NOT guess arbitrary receiver variables like `vec.push()` against unrelated methods!
            None
        }
    }
}

fn unique_symbol<'a>(candidates: Option<&Vec<&'a FileSymbol>>) -> Option<&'a FileSymbol> {
    let list = candidates?;
    (list.len() == 1).then(|| list[0])
}
mod rust;
use rust::extract_rust;
mod typescript;
use typescript::extract_ts_js;
mod python;
use python::extract_python;

fn join_scope(parent: Option<&str>, name: &str) -> String {
    match parent {
        Some(prefix) if !prefix.is_empty() => format!("{prefix}::{name}"),
        _ => name.to_owned(),
    }
}

fn unquote_string(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\''))
            || (trimmed.starts_with('`') && trimmed.ends_with('`')))
    {
        trimmed[1..trimmed.len() - 1].to_owned()
    } else {
        trimmed.to_owned()
    }
}
