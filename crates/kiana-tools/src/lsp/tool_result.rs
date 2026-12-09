use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use kiana_agent_core::types::AgentToolResult;
use kiana_ai::types::{JsonValue, TextContent, TextKind, UserContentBlock};
use kiana_core::paths::{PathInputOptions, normalize_path};
use kiana_lsp::normalize::{DocumentSymbol, HoverContent, Range};
use kiana_lsp::{LspOperation, LspResponse};
use serde_json::json;

fn uri_path(uri: &str) -> Option<PathBuf> {
    uri.strip_prefix("file://")?;
    let path = PathBuf::from(normalize_path(
        uri,
        &PathInputOptions {
            expand_tilde: false,
            ..Default::default()
        },
    ));
    path.is_absolute().then_some(path)
}

struct GitignoreFilter<'a> {
    root: &'a Path,
    rules: HashMap<PathBuf, Option<Gitignore>>,
}

impl GitignoreFilter<'_> {
    fn visible(&mut self, uri: &str) -> bool {
        let Some(path) = uri_path(uri).filter(|path| path.starts_with(self.root)) else {
            return true;
        };
        let mut children: Vec<_> = path
            .ancestors()
            .take_while(|path| *path != self.root)
            .collect();
        let mut matchers = Vec::new();
        while let Some(child) = children.pop() {
            let Some(parent) = child.parent() else { break };
            matchers.push(parent);
            let is_dir = child != path;
            let ignored = matchers.iter().rev().find_map(|dir| {
                let rules = self.rules.entry(dir.to_path_buf()).or_insert_with(|| {
                    let mut builder = GitignoreBuilder::new(dir);
                    let _ = builder.add(dir.join(".gitignore"));
                    builder.build().ok().filter(|rules| !rules.is_empty())
                });
                let matched = rules.as_ref()?.matched(child, is_dir);
                (!matched.is_none()).then(|| matched.is_ignore())
            });
            if ignored == Some(true) {
                return false;
            }
        }
        true
    }
}

fn filter_document_symbols(symbols: &mut Vec<DocumentSymbol>, filter: &mut GitignoreFilter<'_>) {
    symbols.retain_mut(|symbol| {
        if !filter.visible(&symbol.location.uri) {
            return false;
        }
        filter_document_symbols(&mut symbol.children, filter);
        true
    });
}

pub(super) fn build_result(
    operation: LspOperation,
    file_path: Option<String>,
    root: &Path,
    mut response: LspResponse,
) -> AgentToolResult<JsonValue> {
    let repo_root = root
        .ancestors()
        .find(|path| path.join(".git").exists())
        .unwrap_or(root);
    let mut filter = GitignoreFilter {
        root: repo_root,
        rules: HashMap::new(),
    };
    let lines: Vec<String> = match &mut response {
        LspResponse::Locations(locations) => {
            locations.retain(|item| filter.visible(&item.uri));
            locations
                .iter()
                .map(|item| display_location(root, &item.uri, Some(item.range)))
                .collect()
        }
        LspResponse::Hover(hover) => hover
            .iter()
            .map(|hover| {
                hover
                    .contents
                    .iter()
                    .map(|part| match part {
                        HoverContent::PlainText { value } | HoverContent::Markdown { value } => {
                            value.clone()
                        }
                        HoverContent::Code { language, value } => {
                            format!("```{language}\n{value}\n```")
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n\n")
            })
            .collect(),
        LspResponse::DocumentSymbols(symbols) => {
            filter_document_symbols(symbols, &mut filter);
            symbols
                .iter()
                .map(|item| display_document_symbol(root, item, 0))
                .collect()
        }
        LspResponse::WorkspaceSymbols(symbols) => {
            symbols.retain(|item| filter.visible(&item.location.uri));
            symbols
                .iter()
                .map(|item| {
                    let location = display_location(root, &item.location.uri, item.location.range);
                    format!("{} — {location}", item.name)
                })
                .collect()
        }
        LspResponse::CallHierarchyItems(items) => {
            items.retain(|item| filter.visible(&item.uri));
            items
                .iter()
                .map(|item| display_symbol(root, &item.name, &item.uri, item.selection_range))
                .collect()
        }
        LspResponse::IncomingCalls(calls) => {
            calls.retain(|call| filter.visible(&call.from.uri));
            calls
                .iter()
                .map(|call| {
                    display_symbol(
                        root,
                        &call.from.name,
                        &call.from.uri,
                        call.from.selection_range,
                    )
                })
                .collect()
        }
        LspResponse::OutgoingCalls(calls) => {
            calls.retain(|call| filter.visible(&call.to.uri));
            calls
                .iter()
                .map(|call| {
                    display_symbol(root, &call.to.name, &call.to.uri, call.to.selection_range)
                })
                .collect()
        }
    };
    let result_count = lines.len();
    let mut text = format!(
        "{}: {result_count} result{}",
        operation.method(),
        if result_count == 1 { "" } else { "s" }
    );
    for line in lines {
        text.push('\n');
        text.push_str(&line);
    }
    AgentToolResult {
        content: vec![UserContentBlock::Text(TextContent {
            kind_text: TextKind::Text,
            text,
            text_signature: None,
        })],
        details: kiana_json::normalize_numbers(json!({
            "operation": operation,
            "filePath": file_path,
            "resultCount": result_count,
            "result": response,
        })),
        structured_content: None,
        usage: None,
        is_error: None,
        terminate: None,
    }
}

fn display_document_symbol(root: &Path, item: &DocumentSymbol, depth: usize) -> String {
    let name = display_symbol(root, &item.name, &item.location.uri, item.selection_range);
    let mut text = format!("{}{name}", "  ".repeat(depth));
    for child in &item.children {
        text.push('\n');
        text.push_str(&display_document_symbol(root, child, depth + 1));
    }
    text
}

fn display_symbol(root: &Path, name: &str, uri: &str, range: Range) -> String {
    format!("{name} — {}", display_location(root, uri, Some(range)))
}

fn display_location(root: &Path, uri: &str, range: Option<Range>) -> String {
    let path = uri_path(uri);
    let name = path
        .as_deref()
        .map(|path| path.strip_prefix(root).unwrap_or(path).to_string_lossy());
    let name = name.as_deref().unwrap_or(uri);
    match range {
        Some(range) => format!(
            "{name}:{}:{}",
            u64::from(range.start.line) + 1,
            u64::from(range.start.character) + 1
        ),
        None => name.to_owned(),
    }
}
