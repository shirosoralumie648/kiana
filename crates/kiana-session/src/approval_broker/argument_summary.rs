//! Bounded review metadata for durable approval requests.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalArgumentSummary {
    pub size: usize,
    pub kind: ApprovalArgumentKind,
    pub fields: Vec<String>,
    pub field_count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalArgumentKind {
    Null,
    Boolean,
    Number,
    String,
    Array,
    Object,
}

impl ApprovalArgumentSummary {
    pub(super) fn new(args: &Value) -> Self {
        let kind = match args {
            Value::Null => ApprovalArgumentKind::Null,
            Value::Bool(_) => ApprovalArgumentKind::Boolean,
            Value::Number(_) => ApprovalArgumentKind::Number,
            Value::String(_) => ApprovalArgumentKind::String,
            Value::Array(_) => ApprovalArgumentKind::Array,
            Value::Object(_) => ApprovalArgumentKind::Object,
        };
        // Untrusted names and values can contain secrets. Persist recognized field names only.
        let fields = args
            .as_object()
            .into_iter()
            .flat_map(|object| object.keys())
            .filter(|key| {
                matches!(
                    key.as_str(),
                    "command"
                        | "cmd"
                        | "path"
                        | "paths"
                        | "file_path"
                        | "offset"
                        | "limit"
                        | "content"
                        | "patch"
                        | "old_text"
                        | "new_text"
                        | "query"
                )
            })
            .cloned()
            .collect();
        Self {
            size: kiana_json::js_object::stringify(args).len(),
            kind,
            fields,
            field_count: args.as_object().map_or(0, |object| object.len()),
        }
    }
}
