//! Index JavaScript, JSX and TypeScript declarations and their calls.

use super::*;

pub(super) fn extract_ts_js(
    node: Node<'_>,
    ctx: &mut ExtractorContext<'_>,
    scope: Option<&str>,
    parent: Option<&SymbolId>,
) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        extract_ts_js_node(child, ctx, scope, parent);
    }
}

fn extract_ts_js_node(
    child: Node<'_>,
    ctx: &mut ExtractorContext<'_>,
    scope: Option<&str>,
    parent: Option<&SymbolId>,
) {
    match child.kind() {
        "import_statement" => {
            if let Some(source_node) = child.child_by_field_name("source") {
                let target = unquote_string(ctx.text(source_node));
                ctx.push_import(target, child);
            }
        }
        "export_statement" => {
            if let Some(source_node) = child.child_by_field_name("source") {
                let target = unquote_string(ctx.text(source_node));
                ctx.push_import(target, child);
            }
            if let Some(decl) = child.child_by_field_name("declaration") {
                extract_ts_js_node(decl, ctx, scope, parent);
            }
        }
        "ambient_declaration" => {
            extract_ts_js(child, ctx, scope, parent);
        }
        "function_declaration" | "generator_function_declaration" | "function_signature" => {
            if let Some(name_node) = child.child_by_field_name("name") {
                let name = ctx.text(name_node).to_owned();
                let id = ctx.push_symbol(
                    name,
                    scope,
                    SymbolKind::Function,
                    child,
                    Some(name_node),
                    parent.cloned(),
                );
                let caller_line = ctx.node_range(child).start_line;
                if let Some(body) = child.child_by_field_name("body") {
                    collect_ts_js_calls(body, ctx, &id, SymbolKind::Function, caller_line, scope);
                }
            }
        }
        "class_declaration" | "abstract_class_declaration" => {
            if let Some(name_node) = child.child_by_field_name("name") {
                let name = ctx.text(name_node).to_owned();
                let id = ctx.push_symbol(
                    name.clone(),
                    scope,
                    SymbolKind::Class,
                    child,
                    Some(name_node),
                    parent.cloned(),
                );
                let child_scope = join_scope(scope, &name);
                if let Some(body) = child.child_by_field_name("body") {
                    extract_ts_js_class_members(body, ctx, &child_scope, &id);
                }
            }
        }
        "interface_declaration" => {
            if let Some(name_node) = child.child_by_field_name("name") {
                let name = ctx.text(name_node).to_owned();
                let id = ctx.push_symbol(
                    name.clone(),
                    scope,
                    SymbolKind::Interface,
                    child,
                    Some(name_node),
                    parent.cloned(),
                );
                let child_scope = join_scope(scope, &name);
                if let Some(body) = child.child_by_field_name("body") {
                    extract_ts_js_interface_members(body, ctx, &child_scope, &id);
                }
            }
        }
        "type_alias_declaration" => {
            if let Some(name_node) = child.child_by_field_name("name") {
                let name = ctx.text(name_node).to_owned();
                ctx.push_symbol(
                    name,
                    scope,
                    SymbolKind::TypeAlias,
                    child,
                    Some(name_node),
                    parent.cloned(),
                );
            }
        }
        "enum_declaration" => {
            if let Some(name_node) = child.child_by_field_name("name") {
                let name = ctx.text(name_node).to_owned();
                ctx.push_symbol(
                    name,
                    scope,
                    SymbolKind::Enum,
                    child,
                    Some(name_node),
                    parent.cloned(),
                );
            }
        }
        "internal_module" | "module" => {
            extract_namespace(child, ctx, scope, parent);
        }
        "lexical_declaration" | "variable_declaration" => {
            extract_variables(child, ctx, scope, parent);
        }
        "expression_statement" => {
            if let Some(expr) = child.named_child(0)
                && let Some(req_target) = extract_js_require(expr, ctx.source)
            {
                ctx.push_import(req_target, expr);
            }
        }
        _ => {}
    }
}

fn extract_ts_js_class_members(
    body: Node<'_>,
    ctx: &mut ExtractorContext<'_>,
    class_scope: &str,
    class_id: &SymbolId,
) {
    let mut cursor = body.walk();
    for member in body.named_children(&mut cursor) {
        match member.kind() {
            "method_definition" | "abstract_method_signature" | "method_signature" => {
                if let Some(name_node) = member.child_by_field_name("name") {
                    let name = ctx.text(name_node).to_owned();
                    let id = ctx.push_symbol(
                        name,
                        Some(class_scope),
                        SymbolKind::Method,
                        member,
                        Some(name_node),
                        Some(class_id.clone()),
                    );
                    let caller_line = ctx.node_range(member).start_line;
                    if let Some(fn_body) = member.child_by_field_name("body") {
                        collect_ts_js_calls(
                            fn_body,
                            ctx,
                            &id,
                            SymbolKind::Method,
                            caller_line,
                            Some(class_scope),
                        );
                    }
                }
            }
            "public_field_definition" => {
                if let Some(name_node) = member.child_by_field_name("name")
                    && let Some(val) = member.child_by_field_name("value")
                    && matches!(val.kind(), "arrow_function" | "function_expression")
                {
                    let name = ctx.text(name_node).to_owned();
                    let id = ctx.push_symbol(
                        name,
                        Some(class_scope),
                        SymbolKind::Method,
                        member,
                        Some(name_node),
                        Some(class_id.clone()),
                    );
                    let caller_line = ctx.node_range(member).start_line;
                    if let Some(fn_body) = val.child_by_field_name("body") {
                        collect_ts_js_calls(
                            fn_body,
                            ctx,
                            &id,
                            SymbolKind::Method,
                            caller_line,
                            Some(class_scope),
                        );
                    }
                }
            }
            _ => {}
        }
    }
}

fn extract_ts_js_interface_members(
    body: Node<'_>,
    ctx: &mut ExtractorContext<'_>,
    iface_scope: &str,
    iface_id: &SymbolId,
) {
    let mut cursor = body.walk();
    for member in body.named_children(&mut cursor) {
        if member.kind() == "method_signature"
            && let Some(name_node) = member.child_by_field_name("name")
        {
            let name = ctx.text(name_node).to_owned();
            ctx.push_symbol(
                name,
                Some(iface_scope),
                SymbolKind::Method,
                member,
                Some(name_node),
                Some(iface_id.clone()),
            );
        }
    }
}

fn extract_js_require(node: Node<'_>, source: &str) -> Option<String> {
    if node.kind() != "call_expression" {
        return None;
    }
    let func = node.child_by_field_name("function")?;
    if func.utf8_text(source.as_bytes()).ok()?.trim() != "require" {
        return None;
    }
    let args = node.child_by_field_name("arguments")?;
    let first = args.named_child(0)?;
    if matches!(first.kind(), "string" | "template_string") {
        let target = unquote_string(first.utf8_text(source.as_bytes()).ok()?);
        return (!target.is_empty()).then_some(target);
    }
    None
}

fn collect_ts_js_calls(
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
            "function_declaration"
                | "generator_function_declaration"
                | "class_declaration"
                | "abstract_class_declaration"
                | "method_definition"
        ) {
            continue;
        }
        if child.kind() == "call_expression"
            && let Some(func) = child.child_by_field_name("function")
            && let Some(callee) = parse_ts_js_callee(func, ctx.source)
            && !matches!(&callee, CalleeRef::Bare(name) if name == "require")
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
        collect_ts_js_calls(
            child,
            ctx,
            caller_id,
            caller_kind,
            caller_line,
            caller_scope,
        );
    }
}

fn parse_ts_js_callee(node: Node<'_>, source: &str) -> Option<CalleeRef> {
    match node.kind() {
        "identifier" => {
            let name = node.utf8_text(source.as_bytes()).ok()?.trim().to_owned();
            (!name.is_empty()).then_some(CalleeRef::Bare(name))
        }
        "member_expression" => {
            let obj = node
                .child_by_field_name("object")?
                .utf8_text(source.as_bytes())
                .ok()?
                .trim();
            let prop = node
                .child_by_field_name("property")?
                .utf8_text(source.as_bytes())
                .ok()?
                .trim()
                .to_owned();
            if prop.is_empty() {
                return None;
            }
            if obj == "this" {
                Some(CalleeRef::SelfMethod(prop))
            } else {
                Some(CalleeRef::Member {
                    receiver: obj.to_owned(),
                    method: prop,
                })
            }
        }
        _ => None,
    }
}

fn extract_variables(
    child: Node<'_>,
    ctx: &mut ExtractorContext<'_>,
    scope: Option<&str>,
    parent: Option<&SymbolId>,
) {
    let is_const = ctx.text(child).trim_start().starts_with("const");
    let mut cursor = child.walk();
    for declarator in child.named_children(&mut cursor) {
        if declarator.kind() != "variable_declarator" {
            continue;
        }
        let Some(name_node) = declarator.child_by_field_name("name") else {
            continue;
        };
        let value = declarator.child_by_field_name("value");
        // Detect CommonJS `const x = require("...")`.
        if let Some(val) = value
            && let Some(req_target) = extract_js_require(val, ctx.source)
        {
            ctx.push_import(req_target, val);
        }
        if name_node.kind() != "identifier" {
            continue;
        }
        let name = ctx.text(name_node).to_owned();
        match value.map(|v| v.kind()) {
            Some("arrow_function" | "function_expression" | "generator_function") => {
                let id = ctx.push_symbol(
                    name,
                    scope,
                    SymbolKind::Function,
                    child,
                    Some(name_node),
                    parent.cloned(),
                );
                let caller_line = ctx.node_range(child).start_line;
                if let Some(val) = value
                    && let Some(body) = val.child_by_field_name("body")
                {
                    collect_ts_js_calls(body, ctx, &id, SymbolKind::Function, caller_line, scope);
                }
            }
            Some("class") => {
                let id = ctx.push_symbol(
                    name.clone(),
                    scope,
                    SymbolKind::Class,
                    child,
                    Some(name_node),
                    parent.cloned(),
                );
                let child_scope = join_scope(scope, &name);
                if let Some(val) = value
                    && let Some(body) = val.child_by_field_name("body")
                {
                    extract_ts_js_class_members(body, ctx, &child_scope, &id);
                }
            }
            _ if is_const => {
                ctx.push_symbol(
                    name,
                    scope,
                    SymbolKind::Constant,
                    child,
                    Some(name_node),
                    parent.cloned(),
                );
            }
            _ => {}
        }
    }
}

fn extract_namespace(
    child: Node<'_>,
    ctx: &mut ExtractorContext<'_>,
    scope: Option<&str>,
    parent: Option<&SymbolId>,
) {
    if let Some(name_node) = child.child_by_field_name("name") {
        let name = unquote_string(ctx.text(name_node));
        let id = ctx.push_symbol(
            name.clone(),
            scope,
            SymbolKind::Module,
            child,
            Some(name_node),
            parent.cloned(),
        );
        let child_scope = join_scope(scope, &name);
        if let Some(body) = child.child_by_field_name("body") {
            extract_ts_js(body, ctx, Some(&child_scope), Some(&id));
        }
    }
}
