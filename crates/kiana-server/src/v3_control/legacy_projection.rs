//! Compatibility policy at the boundary of the existing legacy dispatcher.

use kiana_session_core::work_protocol::{
    errors::{ErrorCode, ProtocolError},
    manifest,
};
use serde_json::{Value, json};

/// Returns the protocol error for a legacy method with a documented replacement.
pub fn deprecated_method(method: &str) -> Option<ProtocolError> {
    let spec = &manifest()["methods"][method];
    let replaced_by = if method.starts_with("work.graph.") {
        "sub_pm.tree"
    } else if spec["disabled"] == true {
        spec["replaced_by"].as_str()?
    } else {
        return None;
    };
    Some(ProtocolError::with_data(
        ErrorCode::DeprecatedMethod,
        json!({"replaced_by": replaced_by}),
    ))
}

/// Identifies control methods accepted by the legacy compatibility layer.
pub fn is_legacy_method(method: &str) -> bool {
    manifest()["methods"][method]["legacy"] == true
}

/// The pending UI request still owns validation of the resolved response.
pub fn extension_ui_reply(value: &Value) -> Option<(&str, &Value)> {
    if value["type"] != "extension_ui_response" {
        return None;
    }
    Some((value.get("id")?.as_str()?, value))
}
