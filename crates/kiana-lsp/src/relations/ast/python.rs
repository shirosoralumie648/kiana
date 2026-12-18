//! Collect Python classes, imports, functions and method calls.

use super::*;

pub(super) fn extract_python(
    node: Node<'_>,
    ctx: &mut ExtractorContext<'_>,
    scope: Option<&str>,
    parent: Option<&SymbolId>,
) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        extract_python_node(child, child, ctx, scope, parent);
    }
}

fn extract_python_node(
    outer: Node<'_>,
    child: Node<'_>,
    ctx: &mut ExtractorContext<'_>,
    scope: Option<&str>,
    parent: Option<&SymbolId>,
) {
    match child.kind() {
        "decorated_definition" => {
            if let Some(def) = child.child_by_field_name("definition") {
                extract_python_node(outer, def, ctx, scope, parent);
            }
        }
        "import_statement" => {
            let mut cursor = child.walk();
            for item in child.named_children(&mut cursor) {
                match item.kind() {
                    "dotted_name" => ctx.push_import(ctx.text(item).to_owned(), child),
                    "aliased_import" => {
                        if let Some(name) = item.child_by_field_name("name") {
                            ctx.push_import(ctx.text(name).to_owned(), child);
                        }
                    }
                    _ => {}
                }
            }
        }
        "import_from_statement" => {
            if let Some(module_node) = child.child_by_field_name("module_name") {
                let target = ctx.text(module_node).trim().to_owned();
                if !target.is_empty() {
                    ctx.push_import(target, child);
                }
            }
        }
        "future_import_statement" => {
            ctx.push_import("__future__".to_owned(), child);
        }
        "function_definition" => {
            let Some(name_node) = child.child_by_field_name("name") else {
                return;
            };
            let name = ctx.text(name_node).to_owned();
            let kind = if parent.is_some() {
                SymbolKind::Method
            } else {
                SymbolKind::Function
            };
            let id = ctx.push_symbol(name, scope, kind, outer, Some(name_node), parent.cloned());
            let caller_line = ctx.node_range(outer).start_line;
            if let Some(body) = child.child_by_field_name("body") {
                collect_python_calls(body, ctx, &id, kind, caller_line, scope);
            }
        }
        "class_definition" => {
            let Some(name_node) = child.child_by_field_name("name") else {
                return;
            };
            let name = ctx.text(name_node).to_owned();
            let id = ctx.push_symbol(
                name.clone(),
                scope,
                SymbolKind::Class,
                outer,
                Some(name_node),
                parent.cloned(),
            );
            let child_scope = join_scope(scope, &name);
            if let Some(body) = child.child_by_field_name("body") {
                extract_python(body, ctx, Some(&child_scope), Some(&id));
            }
        }
        "type_alias_statement" => {
            if let Some(name_node) = child.named_child(0) {
                let name = ctx.text(name_node).trim().to_owned();
                if !name.is_empty() {
                    ctx.push_symbol(
                        name,
                        scope,
                        SymbolKind::TypeAlias,
                        outer,
                        Some(name_node),
                        parent.cloned(),
                    );
                }
            }
        }
        "expression_statement" if parent.is_none() => {
            if let Some(assign) = child.named_child(0)
                && assign.kind() == "assignment"
                && let Some(left) = assign.child_by_field_name("left")
                && left.kind() == "identifier"
            {
                let name = ctx.text(left);
                if is_python_constant_name(name) {
                    ctx.push_symbol(
                        name.to_owned(),
                        scope,
                        SymbolKind::Constant,
                        outer,
                        Some(left),
                        None,
                    );
                }
            }
        }
        _ => {}
    }
}

fn is_python_constant_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().any(|ch| ch.is_ascii_uppercase())
        && name
            .chars()
            .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_')
}

fn collect_python_calls(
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
            "function_definition" | "class_definition" | "decorated_definition"
        ) {
            continue;
        }
        if child.kind() == "call"
            && let Some(func) = child.child_by_field_name("function")
            && let Some(callee) = parse_python_callee(func, ctx.source)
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
        collect_python_calls(
            child,
            ctx,
            caller_id,
            caller_kind,
            caller_line,
            caller_scope,
        );
    }
}

fn parse_python_callee(node: Node<'_>, source: &str) -> Option<CalleeRef> {
    match node.kind() {
        "identifier" => {
            let name = node.utf8_text(source.as_bytes()).ok()?.trim().to_owned();
            (!name.is_empty()).then_some(CalleeRef::Bare(name))
        }
        "attribute" => {
            let obj = node
                .child_by_field_name("object")?
                .utf8_text(source.as_bytes())
                .ok()?
                .trim();
            let attr = node
                .child_by_field_name("attribute")?
                .utf8_text(source.as_bytes())
                .ok()?
                .trim()
                .to_owned();
            if attr.is_empty() {
                return None;
            }
            if matches!(obj, "self" | "cls") {
                Some(CalleeRef::SelfMethod(attr))
            } else {
                Some(CalleeRef::Member {
                    receiver: obj.to_owned(),
                    method: attr,
                })
            }
        }
        _ => None,
    }
}
