use serde_json::{Map, json};

use super::{BoxError, delta};
use crate::storage::document::DocumentAddress;
use crate::storage::memory::Batch;
use crate::storage::{JsonValue, MAX_SAFE_INTEGER};

pub(super) type Position = (i64, i64);

pub(super) struct DocumentRecord {
    pub(super) id: i64,
    pub(super) address: Option<DocumentAddress>,
    pub(super) current_only: bool,
}

pub(super) enum Operation {
    Other(i64),
    TerminalTask(i64),
    TaskSidecar(i64, i64),
    DocumentCreate(DocumentRecord, i64),
    DocumentChange(i64, i64),
    DocumentRetire(i64),
}

pub(super) enum Marker {
    Checkpoint(i64),
    Commit(i64, Vec<Operation>),
}

pub(super) struct SidecarRecord {
    pub(super) position: Position,
    pub(super) id: i64,
    pub(super) document: Option<Content>,
    pub(super) raw: JsonValue,
}

pub(super) enum Content {
    Base(i64, Map<String, JsonValue>),
    Delta(i64, Vec<JsonValue>),
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub(super) struct Corruption(String);

pub(super) fn corruption(message: impl Into<String>) -> BoxError {
    Box::new(Corruption(message.into()))
}

pub(super) fn safe_integer(value: &JsonValue) -> Option<i64> {
    let number = value.as_f64()?;
    (number.fract() == 0.0 && number.abs() <= MAX_SAFE_INTEGER as f64).then_some(number as i64)
}

fn integer_field(value: &JsonValue, field: &str) -> Option<i64> {
    value.get(field).and_then(safe_integer)
}

fn ordinal(value: &JsonValue) -> Option<i64> {
    integer_field(value, "ordinal").filter(|ordinal| *ordinal >= 0)
}

pub(super) fn parse_marker(value: JsonValue, description: &str) -> Result<Marker, BoxError> {
    let invalid = || corruption(format!("Invalid commit marker in {description}"));
    if integer_field(&value, "format") != Some(1) {
        return Err(invalid());
    }
    let seq = integer_field(&value, "seq")
        .filter(|seq| *seq > 0)
        .ok_or_else(invalid)?;
    match value.get("type").and_then(JsonValue::as_str) {
        Some("checkpoint") => Ok(Marker::Checkpoint(seq)),
        Some("commit") => {
            let writes = value["writes"].as_array().ok_or_else(invalid)?;
            let writes = writes
                .iter()
                .map(|write| parse_operation(write, description))
                .collect::<Result<_, _>>()?;
            Ok(Marker::Commit(seq, writes))
        }
        _ => Err(invalid()),
    }
}

fn parse_operation(value: &JsonValue, description: &str) -> Result<Operation, BoxError> {
    let kind = value["type"]
        .as_str()
        .ok_or_else(|| corruption(format!("Invalid write in {description}")))?;
    let invalid = || corruption(format!("Invalid {kind} write in {description}"));
    let id = || integer_field(value, "id").ok_or_else(invalid);
    let ordinal = || ordinal(value).ok_or_else(invalid);
    Ok(match kind {
        "conversation" | "entry" | "submission" => {
            Operation::Other(integer_field(&value["value"], "id").ok_or_else(invalid)?)
        }
        "task" if value["value"]["state"]["status"] == "terminal" => {
            Operation::TerminalTask(integer_field(&value["value"], "id").ok_or_else(invalid)?)
        }
        "task" => return Err(invalid()),
        "task.sidecar" => Operation::TaskSidecar(id()?, ordinal()?),
        "document.create" => {
            Operation::DocumentCreate(parse_document(&value["record"], description)?, ordinal()?)
        }
        "document.change" => Operation::DocumentChange(id()?, ordinal()?),
        "document.retire" => Operation::DocumentRetire(id()?),
        _ => return Err(corruption(format!("Unknown write type in {description}"))),
    })
}

fn parse_document(value: &JsonValue, description: &str) -> Result<DocumentRecord, BoxError> {
    let invalid = || corruption(format!("Invalid document creation in {description}"));
    let scope = &value["scope"];
    let scope = match scope["kind"].as_str() {
        Some("session") => "session",
        Some("conversation") if integer_field(scope, "conversationId").is_some() => "conversation",
        Some("task") if integer_field(scope, "taskId").is_some() => "task",
        _ => return Err(invalid()),
    };
    let kind = value["kind"].as_str().ok_or_else(invalid)?;
    let address = match (scope, value.get("key")) {
        ("session", None) => Some(DocumentAddress {
            kind: kind.to_owned(),
            key: None,
        }),
        ("session", Some(JsonValue::String(key))) => Some(DocumentAddress {
            kind: kind.to_owned(),
            key: Some(key.clone()),
        }),
        _ => None,
    };
    Ok(DocumentRecord {
        id: integer_field(value, "id").ok_or_else(invalid)?,
        address,
        current_only: scope != "conversation" || value["history"] == "latest",
    })
}

pub(super) fn parse_sidecar(
    value: JsonValue,
    description: &str,
) -> Result<SidecarRecord, BoxError> {
    let invalid = || corruption(format!("Invalid sidecar record in {description}"));
    if integer_field(&value, "format") != Some(1) || value["type"] != "record" {
        return Err(invalid());
    }
    let seq = integer_field(&value, "seq")
        .filter(|seq| *seq > 0)
        .ok_or_else(invalid)?;
    let position = (seq, ordinal(&value).ok_or_else(invalid)?);
    let payload = &value["payload"];
    let (id, document) = match payload["type"].as_str() {
        Some("task") => {
            let task = &payload["value"];
            if !task["state"].is_object() || task["state"]["status"] == "terminal" {
                return Err(invalid());
            }
            (integer_field(task, "id").ok_or_else(invalid)?, None)
        }
        Some("document") => (
            integer_field(payload, "id").ok_or_else(invalid)?,
            Some(parse_content(&payload["content"], description)?),
        ),
        _ => {
            return Err(corruption(format!(
                "Unknown sidecar record type in {description}"
            )));
        }
    };
    Ok(SidecarRecord {
        position,
        id,
        document,
        raw: value,
    })
}

fn parse_content(value: &JsonValue, description: &str) -> Result<Content, BoxError> {
    let invalid = || corruption(format!("Invalid document content in {description}"));
    let version = integer_field(value, "version")
        .filter(|version| *version > 0)
        .ok_or_else(invalid)?;
    match value["kind"].as_str() {
        Some("base") => Ok(Content::Base(
            version,
            value["value"].as_object().ok_or_else(invalid)?.clone(),
        )),
        Some("delta") => Ok(Content::Delta(
            version,
            value["ops"].as_array().ok_or_else(invalid)?.clone(),
        )),
        _ => Err(invalid()),
    }
}

pub(super) struct EncodedCommit {
    pub(super) marker: String,
    pub(super) sidecars: Vec<EncodedSidecar>,
}

pub(super) struct EncodedSidecar {
    pub(super) name: String,
    pub(super) line: String,
    pub(super) reclaim: bool,
}

pub(super) fn document_sidecar(id: i64) -> String {
    format!("doc-{id}.jsonl")
}

pub(super) fn task_sidecar(id: i64) -> String {
    format!("task-{id}.jsonl")
}

pub(super) fn sidecar_name(name: &str) -> bool {
    name.strip_suffix(".jsonl")
        .and_then(|stem| {
            stem.strip_prefix("doc-")
                .or_else(|| stem.strip_prefix("task-"))
        })
        .is_some_and(|id| {
            id == "0"
                || (!id.is_empty()
                    && !id.starts_with('0')
                    && id.bytes().all(|ch| ch.is_ascii_digit()))
        })
}

pub(super) fn json_line(value: &JsonValue) -> String {
    let mut text = kiana_json::js_object::stringify(value);
    text.push('\n');
    text
}

pub(super) fn encode(batch: &Batch) -> EncodedCommit {
    let mut writes = Vec::with_capacity(batch.documents.len());
    let mut sidecars = Vec::with_capacity(batch.documents.len());
    for (ordinal, write) in batch.documents.iter().enumerate() {
        let id = write.value.id;
        let version = write.value.version;
        let ops = write
            .previous
            .as_ref()
            .filter(|previous| previous.version == version)
            .and_then(|previous| delta::diff(&previous.value, &write.value.value));
        let reclaim = ops.is_none() && write.previous.is_some();
        let content = match ops {
            Some(ops) => json!({ "version": version, "kind": "delta", "ops": ops }),
            None => json!({ "version": version, "kind": "base", "value": write.value.value }),
        };
        let line = json_line(&json!({
            "format": 1, "type": "record", "seq": batch.seq, "ordinal": ordinal,
            "payload": { "type": "document", "id": id, "content": content },
        }));
        sidecars.push(EncodedSidecar {
            name: document_sidecar(id),
            line,
            reclaim,
        });
        let op = if write.previous.is_some() {
            json!({ "type": "document.change", "id": id, "ordinal": ordinal })
        } else {
            let mut record = Map::new();
            record.insert("id".to_owned(), json!(id));
            record.insert("kind".to_owned(), json!(write.address.kind));
            if let Some(key) = &write.address.key {
                record.insert("key".to_owned(), json!(key));
            }
            record.insert("scope".to_owned(), json!({ "kind": "session" }));
            json!({ "type": "document.create", "record": record, "ordinal": ordinal })
        };
        writes.push(op);
    }
    EncodedCommit {
        marker: json_line(&json!({
            "format": 1, "type": "commit", "seq": batch.seq, "writes": writes,
        })),
        sidecars,
    }
}
