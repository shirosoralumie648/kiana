//! Validates IDE LSP handshake, request IDs, result shapes, and workspace URIs.

use std::path::{Path, PathBuf};

use hyper::{Response, StatusCode};
use kiana_core::paths::{PathInputOptions, normalize_path};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::daemon::{ServerBody, control::json_status};

use super::super::{IdeError, Space, paths};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Handshake {
    uri: String,
    language_id: Option<String>,
}

pub(super) fn handshake(
    space: &Space,
    frame: Value,
) -> Result<(String, Option<Value>), BridgeError> {
    if valid_frame(&frame) {
        let uri = frame["params"]["textDocument"]["uri"]
            .as_str()
            .ok_or(BridgeError::INVALID_PARAMS)?;
        resolve_uri(&space.root, uri)?;
        return Ok((uri.into(), Some(frame)));
    }
    let handshake: Handshake =
        serde_json::from_value(frame).map_err(|_| BridgeError::INVALID_PARAMS)?;
    if handshake.language_id.is_some_and(|id| id.trim().is_empty()) {
        return Err(BridgeError::INVALID_PARAMS);
    }
    resolve_uri(&space.root, &handshake.uri)?;
    Ok((handshake.uri, None))
}

pub(super) fn valid_frame(frame: &Value) -> bool {
    frame["jsonrpc"] == "2.0"
        && frame["method"]
            .as_str()
            .is_some_and(|name| !name.is_empty())
        && frame.get("id").is_none_or(valid_id)
        && frame.get("params").is_none_or(Value::is_object)
}

fn valid_id(id: &Value) -> bool {
    id.is_string() || id.is_number() || id.is_null()
}

pub(super) fn response_id(frame: &Value) -> Value {
    frame
        .get("id")
        .filter(|id| valid_id(id))
        .cloned()
        .unwrap_or_default()
}

pub(super) fn resolve_uri(root: &Path, uri: &str) -> Result<PathBuf, BridgeError> {
    if !uri.starts_with("file://") || uri.contains(['\0', '\\', '#', '?', '\n', '\r', '\t']) {
        return Err(BridgeError::OUTSIDE);
    }
    let candidate = PathBuf::from(normalize_path(
        uri,
        &PathInputOptions {
            expand_tilde: false,
            ..Default::default()
        },
    ));
    let relative = candidate
        .strip_prefix(root)
        .map_err(|_| BridgeError::OUTSIDE)?;
    let relative = paths::relative_path(&paths::wire_path(relative)).map_err(BridgeError::path)?;
    if relative.as_os_str().is_empty() {
        return Err(BridgeError::INVALID_PARAMS);
    }
    paths::resolve(root, &relative, true).map_err(BridgeError::path)
}

pub(super) fn validate_result(
    root: &Path,
    method: &str,
    result: &Value,
) -> Result<(), BridgeError> {
    match method {
        "textDocument/rename" => validate_edit(root, result),
        "codeAction/resolve" => result
            .get("edit")
            .map_or(Ok(()), |edit| validate_edit(root, edit)),
        "textDocument/codeAction" => {
            for action in result.as_array().into_iter().flatten() {
                if let Some(edit) = action.get("edit") {
                    validate_edit(root, edit)?;
                }
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

pub(super) fn validate_edit(root: &Path, edit: &Value) -> Result<(), BridgeError> {
    if edit.is_null() {
        return Ok(());
    }
    if !edit.is_object() {
        return Err(BridgeError::INVALID_PARAMS);
    }
    if let Some(changes) = edit.get("changes") {
        for uri in changes
            .as_object()
            .ok_or(BridgeError::INVALID_PARAMS)?
            .keys()
        {
            resolve_uri(root, uri)?;
        }
    }
    if let Some(changes) = edit.get("documentChanges") {
        for change in changes.as_array().ok_or(BridgeError::INVALID_PARAMS)? {
            let uri_fields = [
                change.get("uri"),
                change.get("oldUri"),
                change.get("newUri"),
                change["textDocument"].get("uri"),
            ];
            for uri in uri_fields.into_iter().flatten() {
                resolve_uri(root, uri.as_str().ok_or(BridgeError::INVALID_PARAMS)?)?;
            }
            let has_expected_targets = match change.get("kind") {
                None => uri_fields[3].is_some(),
                Some(kind) if kind == "create" || kind == "delete" => uri_fields[0].is_some(),
                Some(kind) if kind == "rename" => {
                    uri_fields[1].is_some() && uri_fields[2].is_some()
                }
                _ => false,
            };
            if !has_expected_targets {
                return Err(BridgeError::INVALID_PARAMS);
            }
        }
    }
    Ok(())
}

pub(super) fn success(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

#[derive(Clone, Copy, Debug)]
pub(super) struct BridgeError {
    status: StatusCode,
    rpc_code: i32,
    code: &'static str,
    message: &'static str,
}

impl BridgeError {
    pub(super) const PARSE: Self = Self::new(
        StatusCode::BAD_REQUEST,
        -32700,
        "E_INVALID_PARAMS",
        "Invalid JSON",
    );
    pub(super) const INVALID_FRAME: Self = Self::new(
        StatusCode::BAD_REQUEST,
        -32600,
        "E_INVALID_PARAMS",
        "Invalid JSON-RPC request",
    );
    pub(super) const INVALID_PARAMS: Self = Self::new(
        StatusCode::BAD_REQUEST,
        -32602,
        "E_INVALID_PARAMS",
        "Invalid LSP parameters",
    );
    pub(super) const UNSUPPORTED: Self = Self::new(
        StatusCode::NOT_IMPLEMENTED,
        -32601,
        "E_LSP_METHOD_UNSUPPORTED",
        "The session language tool does not expose this method",
    );
    pub(super) const UNAVAILABLE: Self = Self::new(
        StatusCode::SERVICE_UNAVAILABLE,
        -32000,
        "E_LSP_UNAVAILABLE",
        "The session language server is unavailable",
    );
    pub(super) const UNTRUSTED: Self = Self::new(
        StatusCode::FORBIDDEN,
        -32003,
        "E_WORKSPACE_UNTRUSTED",
        "Language servers require a trusted workspace",
    );
    pub(super) const OUTSIDE: Self = Self::new(
        StatusCode::FORBIDDEN,
        -32003,
        "E_PATH_OUTSIDE_WORKSPACE",
        "Path leaves the authorized Space",
    );

    const fn new(
        status: StatusCode,
        rpc_code: i32,
        code: &'static str,
        message: &'static str,
    ) -> Self {
        Self {
            status,
            rpc_code,
            code,
            message,
        }
    }

    fn path(error: IdeError) -> Self {
        if error.status == StatusCode::FORBIDDEN {
            Self::OUTSIDE
        } else {
            Self::INVALID_PARAMS
        }
    }

    pub(super) fn rpc(self, id: Value) -> Value {
        json!({"jsonrpc": "2.0", "id": id, "error": {"code": self.rpc_code,
            "message": self.message, "data": {"code": self.code, "status": self.status.as_u16()}}})
    }

    pub(super) fn http(self, id: Value) -> Response<ServerBody> {
        let mut response = self.rpc(id);
        response["code"] = json!(self.code);
        response["message"] = json!(self.message);
        json_status(self.status, &response)
    }
}

pub(super) fn wire_result(method: &str, mut result: Value) -> Result<Value, BridgeError> {
    match method {
        "textDocument/hover" if !result.is_null() => {
            let contents = result
                .get_mut("contents")
                .ok_or(BridgeError::UNAVAILABLE)?
                .take();
            result["contents"] = Value::Array(
                one_or_many(contents)
                    .into_iter()
                    .map(hover_content)
                    .collect::<Result<_, _>>()?,
            );
        }
        "textDocument/definition"
        | "textDocument/typeDefinition"
        | "textDocument/implementation"
        | "textDocument/references" => {
            result = Value::Array(
                one_or_many(result)
                    .into_iter()
                    .map(location)
                    .collect::<Result<_, _>>()?,
            );
        }
        "textDocument/documentSymbol" => {
            result = Value::Array(
                one_or_many(result)
                    .into_iter()
                    .map(document_symbol)
                    .collect::<Result<_, _>>()?,
            );
        }
        "textDocument/prepareCallHierarchy"
        | "callHierarchy/incomingCalls"
        | "callHierarchy/outgoingCalls" => {
            if result.is_null() {
                result = Value::Array(Vec::new());
            } else if !result.is_array() {
                return Err(BridgeError::UNAVAILABLE);
            }
        }
        _ => {}
    }
    Ok(result)
}

fn one_or_many(value: Value) -> Vec<Value> {
    match value {
        Value::Null => Vec::new(),
        Value::Array(items) => items,
        item => vec![item],
    }
}

fn hover_content(content: Value) -> Result<Value, BridgeError> {
    if content.is_string() {
        return Ok(content);
    }
    let value = content["value"].as_str().ok_or(BridgeError::UNAVAILABLE)?;
    match (content["kind"].as_str(), content["language"].as_str()) {
        (Some("markdown"), _) => Ok(json!(value)),
        (Some("plaintext"), _) => {
            let mut escaped = String::with_capacity(value.len());
            for character in value.chars() {
                if character.is_ascii_punctuation() {
                    escaped.push('\\');
                }
                escaped.push(character);
            }
            Ok(json!(escaped))
        }
        (_, Some(language)) => Ok(json!({"language": language, "value": value})),
        _ => Err(BridgeError::UNAVAILABLE),
    }
}

fn location(mut value: Value) -> Result<Value, BridgeError> {
    if value["uri"].is_string() && value["range"].is_object() {
        return Ok(value);
    }
    let uri = value
        .get_mut("targetUri")
        .ok_or(BridgeError::UNAVAILABLE)?
        .take();
    let range = value
        .get("targetSelectionRange")
        .or_else(|| value.get("targetRange"))
        .ok_or(BridgeError::UNAVAILABLE)?;
    Ok(json!({"uri": uri, "range": range}))
}

fn document_symbol(mut value: Value) -> Result<Value, BridgeError> {
    let fields = value.as_object_mut().ok_or(BridgeError::UNAVAILABLE)?;
    if let Some(location) = fields.remove("location") {
        let range = location.get("range").ok_or(BridgeError::UNAVAILABLE)?;
        fields.insert("range".into(), range.clone());
        fields
            .entry("selectionRange")
            .or_insert_with(|| range.clone());
    }
    fields.remove("containerName");
    if let Some(Value::Array(children)) = fields.get_mut("children") {
        for item in children {
            *item = document_symbol(item.take())?;
        }
    }
    Ok(value)
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::super::super::tests::TempDir;
    use super::*;

    #[test]
    fn rename_checks_edit_targets_and_both_ends_of_resource_renames() {
        let workspace = TempDir::new();
        let external = TempDir::new();
        let inside = format!("file://{}/inside.rs", workspace.path().display());
        let outside_path = external.path().join("outside.rs");
        std::fs::write(&outside_path, "").unwrap();
        let outside = format!("file://{}", outside_path.display());
        std::os::unix::fs::symlink(&outside_path, workspace.path().join("alias.rs")).unwrap();
        let alias = format!("file://{}/alias.rs", workspace.path().display());
        let method = "textDocument/rename";
        let root = workspace.path();
        let allowed = json!({"documentChanges": [{"textDocument": {"uri": inside}, "edits": []}]});
        assert!(validate_result(root, method, &allowed).is_ok());
        for edit in [
            json!({"changes": {(&outside): []}}),
            json!({"documentChanges": [{"textDocument": {"uri": alias}, "edits": []}]}),
            json!({"documentChanges": [{"kind": "rename", "oldUri": inside, "newUri": outside}]}),
            json!({"documentChanges": [{"kind": "rename", "oldUri": outside, "newUri": inside}]}),
        ] {
            let error = validate_result(root, method, &edit).unwrap_err();
            assert_eq!(error.status, StatusCode::FORBIDDEN);
            assert_eq!(error.code, "E_PATH_OUTSIDE_WORKSPACE");
        }
    }

    #[test]
    fn call_hierarchy_wire_results_normalize_null_and_preserve_arrays() {
        for method in [
            "textDocument/prepareCallHierarchy",
            "callHierarchy/incomingCalls",
            "callHierarchy/outgoingCalls",
        ] {
            assert_eq!(wire_result(method, Value::Null).unwrap(), json!([]));
            let payload = json!([{"name": "entry", "data": {"opaque": 7}}]);
            assert_eq!(wire_result(method, payload.clone()).unwrap(), payload);
            assert!(wire_result(method, json!({"not": "an array"})).is_err());
        }
    }
}
