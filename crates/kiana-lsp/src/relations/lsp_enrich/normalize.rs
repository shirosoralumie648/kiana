//! Convert protocol data into confined workspace symbols and relations.

use super::*;

pub(super) fn server_supports_capability(
    capabilities: &Value,
    key: &str,
    dynamic_registrations: &[Value],
) -> bool {
    let cap = &capabilities[key];
    !(cap.is_null() || cap == false) || !dynamic_registrations.is_empty()
}

pub(super) fn flatten_document_symbol(
    symbol: &DocumentSymbol,
    parent_scope: Option<&str>,
    parent_id: Option<&SymbolId>,
    canonical_root: &Path,
    default_path: &str,
    out: &mut Vec<FlattenedSymbol>,
) {
    let path = uri_to_workspace_rel(&symbol.location.uri, canonical_root)
        .unwrap_or_else(|| default_path.to_owned());
    let effective_scope = parent_scope.or(symbol.container_name.as_deref());
    let qualified_name = match effective_scope {
        Some(scope) if !scope.is_empty() => format!("{scope}::{}", symbol.name),
        _ => symbol.name.clone(),
    };
    let kind = lsp_symbol_kind_to_symbol_kind(symbol.kind);
    let range = lsp_range_to_symbol_range(symbol.location.range);
    let selection_range = lsp_range_to_symbol_range(symbol.selection_range);
    let this_id = SymbolId::new(&path, &qualified_name);

    out.push(FlattenedSymbol {
        path: path.clone(),
        name: symbol.name.clone(),
        qualified_name: qualified_name.clone(),
        kind,
        range,
        selection_range,
        parent: parent_id.cloned(),
        detail: symbol.detail.clone(),
    });

    for child in &symbol.children {
        flatten_document_symbol(
            child,
            Some(&qualified_name),
            Some(&this_id),
            canonical_root,
            &path,
            out,
        );
    }
}

pub(super) fn call_hierarchy_node(
    item: &CallHierarchyItem,
    canonical_root: &Path,
    symbols: &[FileSymbol],
) -> Option<(RelationNodeRef, String)> {
    let rel_path = uri_to_workspace_rel(&item.uri, canonical_root)?;
    let line = item.selection_range.start.line + 1;
    let kind = lsp_symbol_kind_to_symbol_kind(item.kind);

    // Match an already-indexed symbol at the same path/name/line if available so AST and LSP edges deduplicate!
    if let Some(existing) = symbols
        .iter()
        .find(|s| s.id.path == rel_path && s.name == item.name && s.range.contains_line(line))
    {
        return Some((
            RelationNodeRef::Symbol {
                id: existing.id.clone(),
                kind: Some(existing.kind),
                line: Some(existing.range.start_line),
            },
            rel_path,
        ));
    }

    let id = SymbolId::new(&rel_path, &item.name);
    Some((
        RelationNodeRef::Symbol {
            id,
            kind: Some(kind),
            line: Some(line),
        },
        rel_path,
    ))
}

pub(super) fn enclosing_symbol_node(
    symbols: &[FileSymbol],
    path: &str,
    range: &SymbolRange,
) -> Option<RelationNodeRef> {
    let sym = symbols
        .iter()
        .filter(|s| s.id.path == path && s.range.overlaps_lines(range.start_line, range.end_line))
        .min_by_key(|s| (s.range.line_span(), s.range.start_byte))?;
    Some(RelationNodeRef::Symbol {
        id: sym.id.clone(),
        kind: Some(sym.kind),
        line: Some(sym.range.start_line),
    })
}

pub(super) fn uri_to_workspace_rel(uri: &str, canonical_root: &Path) -> Option<String> {
    let parsed = Url::parse(uri).ok()?;
    if parsed.scheme() != "file" {
        return None;
    }
    let raw_path = parsed.to_file_path().ok()?;
    let candidate = raw_path.canonicalize().unwrap_or(raw_path);
    let relative = candidate.strip_prefix(canonical_root).ok()?;
    let rel_str = relative.to_str()?;
    let normalized = normalize_rel_path(rel_str);
    (!normalized.is_empty()).then_some(normalized)
}

pub(super) fn confine_to_workspace(workspace_root: &Path, rel_path: &str) -> Option<PathBuf> {
    let rel = Path::new(rel_path);
    if rel.is_absolute()
        || rel.components().any(|component| {
            matches!(
                component,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            ) || component.as_os_str() == ".git"
        })
    {
        return None;
    }
    let root = workspace_root.canonicalize().ok()?;
    let joined = root.join(rel);
    let canonical = joined.canonicalize().ok()?;
    canonical.starts_with(&root).then_some(canonical)
}

pub(super) fn lsp_range_to_symbol_range(range: Range) -> SymbolRange {
    SymbolRange {
        start_line: range.start.line + 1,
        start_column: range.start.character + 1,
        end_line: range.end.line + 1,
        end_column: range.end.character + 1,
        start_byte: 0,
        end_byte: 0,
    }
}

fn lsp_symbol_kind_to_symbol_kind(kind: u32) -> SymbolKind {
    match kind {
        1 => SymbolKind::File,
        2..=4 => SymbolKind::Module,
        5 => SymbolKind::Class,
        6 | 9 => SymbolKind::Method,
        10 | 22 => SymbolKind::Enum,
        11 => SymbolKind::Interface,
        12 => SymbolKind::Function,
        14 => SymbolKind::Constant,
        23 => SymbolKind::Struct,
        26 => SymbolKind::TypeAlias,
        _ => SymbolKind::Variable,
    }
}
