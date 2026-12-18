//! Walk Rust items, imports, nested functions and calls.

use super::*;

pub(super) fn extract_rust(
    node: Node<'_>,
    ctx: &mut ExtractorContext<'_>,
    scope: Option<&str>,
    parent: Option<&SymbolId>,
) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        match child.kind() {
            "use_declaration" => {
                if let Some(arg) = child.child_by_field_name("argument") {
                    let mut paths = Vec::new();
                    collect_rust_use_paths(arg, ctx.source, "", &mut paths);
                    for path in paths {
                        ctx.push_import(path, child);
                    }
                }
            }
            "extern_crate_declaration" => {
                if let Some(name) = child.child_by_field_name("name") {
                    ctx.push_import(ctx.text(name).to_owned(), child);
                }
            }
            "function_item" => {
                let Some(name_node) = child.child_by_field_name("name") else {
                    continue;
                };
                let name = ctx.text(name_node).to_owned();
                let kind = if parent.is_some()
                    && matches!(
                        node.kind(),
                        "declaration_list"
                            if node
                                .parent()
                                .is_some_and(|p| matches!(p.kind(), "impl_item" | "trait_item"))
                    ) {
                    SymbolKind::Method
                } else {
                    SymbolKind::Function
                };
                let id =
                    ctx.push_symbol(name, scope, kind, child, Some(name_node), parent.cloned());
                let caller_line = ctx.node_range(child).start_line;
                if let Some(body) = child.child_by_field_name("body") {
                    collect_rust_calls(body, ctx, &id, kind, caller_line, scope);
                    // Also index nested items inside functions if any.
                    let nested_scope = id.qualified_name.clone();
                    extract_rust_nested_in_body(body, ctx, Some(&nested_scope), Some(&id));
                }
            }
            "trait_item" => {
                if let Some(name_node) = child.child_by_field_name("name") {
                    let name = ctx.text(name_node).to_owned();
                    let id = ctx.push_symbol(
                        name.clone(),
                        scope,
                        SymbolKind::Trait,
                        child,
                        Some(name_node),
                        parent.cloned(),
                    );
                    let child_scope = join_scope(scope, &name);
                    if let Some(body) = child.child_by_field_name("body") {
                        extract_rust(body, ctx, Some(&child_scope), Some(&id));
                    }
                }
            }
            "impl_item" => {
                extract_impl(child, ctx, scope, parent);
            }
            "mod_item" => {
                if let Some(name_node) = child.child_by_field_name("name") {
                    let name = ctx.text(name_node).to_owned();
                    let id = ctx.push_symbol(
                        name.clone(),
                        scope,
                        SymbolKind::Module,
                        child,
                        Some(name_node),
                        parent.cloned(),
                    );
                    if let Some(body) = child.child_by_field_name("body") {
                        let child_scope = join_scope(scope, &name);
                        extract_rust(body, ctx, Some(&child_scope), Some(&id));
                    } else {
                        ctx.push_import(format!("mod::{name}"), child);
                    }
                }
            }
            kind => {
                if let Some(kind) = rust_named_kind(kind)
                    && let Some(name_node) = child.child_by_field_name("name")
                {
                    ctx.push_symbol(
                        ctx.text(name_node).to_owned(),
                        scope,
                        kind,
                        child,
                        Some(name_node),
                        parent.cloned(),
                    );
                }
            }
        }
    }
}

fn extract_rust_nested_in_body(
    node: Node<'_>,
    ctx: &mut ExtractorContext<'_>,
    scope: Option<&str>,
    parent: Option<&SymbolId>,
) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if matches!(
            child.kind(),
            "function_item" | "struct_item" | "enum_item" | "trait_item" | "impl_item" | "mod_item"
        ) {
            extract_rust(node, ctx, scope, parent);
            return;
        }
    }
}

fn collect_rust_use_paths(node: Node<'_>, source: &str, prefix: &str, out: &mut Vec<String>) {
    let text = node.utf8_text(source.as_bytes()).unwrap_or_default().trim();
    match node.kind() {
        "use_as_clause" => {
            if let Some(path) = node.child_by_field_name("path") {
                collect_rust_use_paths(path, source, prefix, out);
            }
        }
        "scoped_use_list" => {
            let next_prefix = match node.child_by_field_name("path") {
                Some(path) => {
                    let part = path
                        .utf8_text(source.as_bytes())
                        .unwrap_or_default()
                        .replace(' ', "");
                    join_rust_path(prefix, &part)
                }
                None => prefix.to_owned(),
            };
            if let Some(list) = node.child_by_field_name("list") {
                collect_rust_use_paths(list, source, &next_prefix, out);
            }
        }
        "use_list" => {
            let mut cursor = node.walk();
            for item in node.named_children(&mut cursor) {
                collect_rust_use_paths(item, source, prefix, out);
            }
        }
        "use_wildcard" => {
            let cleaned = text.replace(' ', "");
            let combined = if cleaned == "*" {
                join_rust_path(prefix, "*")
            } else {
                join_rust_path(prefix, &cleaned)
            };
            if !combined.is_empty() {
                out.push(combined);
            }
        }
        "self" => {
            if !prefix.is_empty() {
                out.push(prefix.to_owned());
            } else {
                out.push("self".to_owned());
            }
        }
        "scoped_identifier" | "identifier" | "crate" | "super" | "metavariable" => {
            let cleaned = text.replace(' ', "");
            let combined = join_rust_path(prefix, &cleaned);
            if !combined.is_empty() {
                out.push(combined);
            }
        }
        _ => {
            let cleaned = text.replace(' ', "");
            let combined = join_rust_path(prefix, &cleaned);
            if !combined.is_empty() {
                out.push(combined);
            }
        }
    }
}

fn join_rust_path(prefix: &str, segment: &str) -> String {
    let segment = segment.trim_start_matches("::");
    if prefix.is_empty() {
        segment.to_owned()
    } else if segment.is_empty() {
        prefix.to_owned()
    } else {
        format!("{prefix}::{segment}")
    }
}

fn clean_rust_type_name(raw: &str) -> String {
    let trimmed = raw.trim();
    let without_generics = trimmed
        .split_once('<')
        .map_or(trimmed, |(base, _)| base)
        .trim();
    without_generics
        .trim_start_matches('&')
        .trim_start_matches("mut ")
        .trim()
        .to_owned()
}

fn collect_rust_calls(
    node: Node<'_>,
    ctx: &mut ExtractorContext<'_>,
    caller_id: &SymbolId,
    caller_kind: SymbolKind,
    caller_line: u32,
    caller_scope: Option<&str>,
) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if matches!(
            child.kind(),
            "function_item" | "impl_item" | "trait_item" | "mod_item"
        ) {
            // Nested item declarations collect their own call edges.
            continue;
        }
        if child.kind() == "call_expression"
            && let Some(func) = child.child_by_field_name("function")
            && let Some(callee) = parse_rust_callee(func, ctx.source)
        {
            ctx.push_call(
                caller_id,
                caller_kind,
                caller_line,
                caller_scope,
                callee,
                child,
            );
        }
        collect_rust_calls(
            child,
            ctx,
            caller_id,
            caller_kind,
            caller_line,
            caller_scope,
        );
    }
}

fn parse_rust_callee(node: Node<'_>, source: &str) -> Option<CalleeRef> {
    match node.kind() {
        "identifier" => {
            let name = node.utf8_text(source.as_bytes()).ok()?.trim().to_owned();
            (!name.is_empty()).then_some(CalleeRef::Bare(name))
        }
        "scoped_identifier" => {
            let path = node
                .utf8_text(source.as_bytes())
                .ok()?
                .replace(char::is_whitespace, "");
            (!path.is_empty()).then_some(CalleeRef::Scoped(path))
        }
        "generic_function" => {
            let inner = node.child_by_field_name("function")?;
            parse_rust_callee(inner, source)
        }
        "field_expression" => {
            let receiver = node
                .child_by_field_name("value")?
                .utf8_text(source.as_bytes())
                .ok()?
                .trim();
            let method = node
                .child_by_field_name("field")?
                .utf8_text(source.as_bytes())
                .ok()?
                .trim()
                .to_owned();
            if method.is_empty() {
                return None;
            }
            if receiver == "self" {
                Some(CalleeRef::SelfMethod(method))
            } else {
                Some(CalleeRef::Member {
                    receiver: receiver.to_owned(),
                    method,
                })
            }
        }
        _ => None,
    }
}

fn rust_named_kind(kind: &str) -> Option<SymbolKind> {
    match kind {
        "function_signature_item" => Some(SymbolKind::Method),
        "struct_item" | "union_item" => Some(SymbolKind::Struct),
        "enum_item" => Some(SymbolKind::Enum),
        "const_item" => Some(SymbolKind::Constant),
        "static_item" => Some(SymbolKind::Static),
        "type_item" => Some(SymbolKind::TypeAlias),
        _ => None,
    }
}

fn extract_impl(
    child: Node<'_>,
    ctx: &mut ExtractorContext<'_>,
    scope: Option<&str>,
    parent: Option<&SymbolId>,
) {
    let type_node = child.child_by_field_name("type");
    let trait_node = child.child_by_field_name("trait");
    let type_text = type_node
        .map(|n| clean_rust_type_name(ctx.text(n)))
        .unwrap_or_else(|| "Anonymous".to_owned());
    let impl_name = match trait_node {
        Some(tr) => format!(
            "impl {} for {}",
            clean_rust_type_name(ctx.text(tr)),
            type_text
        ),
        None => format!("impl {type_text}"),
    };
    let id = ctx.push_symbol(
        impl_name,
        scope,
        SymbolKind::Impl,
        child,
        type_node,
        parent.cloned(),
    );
    let method_scope = join_scope(scope, &type_text);
    if let Some(body) = child.child_by_field_name("body") {
        extract_rust(body, ctx, Some(&method_scope), Some(&id));
    }
}
