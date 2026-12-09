//! Publishes the host's versioned protocol schemas on request.

use std::io::{self, Write};

use kiana_json::js_object::stringify_pretty;
use kiana_session_core::work_protocol::{
    SCHEMA_VERSION, commands::WorkCommand, errors::ErrorCode, manifest,
};
use serde_json::{Value, json};

fn named(section: &Value) -> impl Iterator<Item = Value> + '_ {
    section
        .as_object()
        .expect("named manifest section")
        .iter()
        .map(|(name, schema)| json!({"name": name, "schema": schema}))
}

pub(crate) fn print() -> io::Result<()> {
    let manifest = manifest();
    let schema = json!({
        "schema_version": SCHEMA_VERSION,
        "protocol_manifest_version": manifest["schema_version"],
        "types": named(&manifest["types"]).collect::<Vec<_>>(),
        "methods": named(&manifest["methods"]).collect::<Vec<_>>(),
        "events": named(&manifest["events"]).collect::<Vec<_>>(),
        "foreground_events": named(&manifest["foreground_events"]).collect::<Vec<_>>(),
        "error_codes": ErrorCode::ALL,
        "work_commands": WorkCommand::ALL,
        "operations": manifest["operations"],
    });
    writeln!(io::stdout().lock(), "{}", stringify_pretty(&schema, 2))
}
