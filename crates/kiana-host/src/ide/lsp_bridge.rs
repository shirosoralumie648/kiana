//! Translates IDE requests to managed language-server calls and projects their responses.

use std::path::PathBuf;

use kiana_session::agent_session::AgentSession;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

/// Uses the session's registered tool so editor calls share its existing language server.
pub(crate) async fn execute(
    session: AgentSession,
    method: String,
    params: Value,
    document: PathBuf,
    cancel: CancellationToken,
) -> Result<Value, &'static str> {
    let arguments = tool_arguments(&method, &params, document)?;
    if !session.get_all_tools().iter().any(|tool| {
        tool.name == "lsp"
            && tool.source_info.source == "builtin"
            && tool.source_info.path == "builtin:lsp"
    }) {
        return Err("E_LSP_UNAVAILABLE");
    }
    let result = session
        .execute_tool_for_host("lsp", arguments, Some(cancel))
        .await
        .map_err(|_| "E_LSP_UNAVAILABLE")?;
    let result = result
        .details
        .get("result")
        .and_then(|result| result.get("value"))
        .cloned()
        .ok_or("E_LSP_UNAVAILABLE")?;
    wire_result(&method, result)
}

fn tool_arguments(method: &str, params: &Value, document: PathBuf) -> Result<Value, &'static str> {
    let operation = match method {
        "textDocument/definition" => "goToDefinition",
        "textDocument/references" => "findReferences",
        "textDocument/hover" => "hover",
        "textDocument/implementation" => "goToImplementation",
        "textDocument/documentSymbol" => "documentSymbol",
        "workspace/symbol" => "workspaceSymbol",
        _ => return Err("E_LSP_METHOD_UNSUPPORTED"),
    };
    let path = document.to_str().ok_or("E_INVALID_PARAMS")?;
    let mut arguments = json!({"operation": operation, "filePath": path});
    match method {
        "workspace/symbol" => {
            arguments["query"] = json!(params["query"].as_str().ok_or("E_INVALID_PARAMS")?);
        }
        "textDocument/documentSymbol" => {}
        _ => {
            let position = &params["position"];
            arguments["line"] = json!(one_based(&position["line"])?);
            arguments["character"] = json!(one_based(&position["character"])?);
        }
    }
    if method == "textDocument/references" {
        arguments["includeDeclaration"] = json!(
            params["context"]["includeDeclaration"]
                .as_bool()
                .ok_or("E_INVALID_PARAMS")?
        );
    }
    Ok(arguments)
}

fn one_based(coordinate: &Value) -> Result<u32, &'static str> {
    coordinate
        .as_u64()
        .and_then(|value| u32::try_from(value).ok())
        .and_then(|value| value.checked_add(1))
        .ok_or("E_INVALID_PARAMS")
}

fn wire_result(method: &str, mut result: Value) -> Result<Value, &'static str> {
    match method {
        "textDocument/hover" if !result.is_null() => {
            let parts = result["contents"].as_array().ok_or("E_LSP_UNAVAILABLE")?;
            let mut contents = Vec::with_capacity(parts.len());
            for part in parts {
                let value = part["value"].as_str().ok_or("E_LSP_UNAVAILABLE")?;
                contents.push(match part["kind"].as_str() {
                    Some("code") => json!({"language": part["language"], "value": value}),
                    Some("plainText") => json!(escape_markdown(value)),
                    Some("markdown") => json!(value),
                    _ => return Err("E_LSP_UNAVAILABLE"),
                });
            }
            result["contents"] = json!(contents);
        }
        "textDocument/documentSymbol" => {
            let symbols = result.as_array_mut().ok_or("E_LSP_UNAVAILABLE")?;
            for symbol in symbols {
                document_symbol(symbol)?;
            }
        }
        _ => {}
    }
    Ok(result)
}

fn document_symbol(symbol: &mut Value) -> Result<(), &'static str> {
    let fields = symbol.as_object_mut().ok_or("E_LSP_UNAVAILABLE")?;
    let location = fields.remove("location").ok_or("E_LSP_UNAVAILABLE")?;
    let range = location.get("range").ok_or("E_LSP_UNAVAILABLE")?;
    fields.insert("range".into(), range.clone());
    fields.remove("containerName");
    if let Some(children) = fields.get_mut("children").and_then(Value::as_array_mut) {
        for child in children {
            document_symbol(child)?;
        }
    }
    Ok(())
}

fn escape_markdown(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        if character.is_ascii_punctuation() {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}
