//! Desktop shell smoke checks for capabilities, content security policy, and the host schema.

use std::{
    collections::BTreeSet,
    io::Read,
    path::Path,
    process::{Command, Stdio},
};

use kiana_session_core::work_protocol::{SCHEMA_VERSION, framing::MAX_LINE_BYTES};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    commands::CommandName,
    security::{TAURI_CONFIG, validate_csp},
};

const OPERATION_MAP: &str = include_str!("../../../protocol/fixtures/operation_map.json");
const SCHEMA: &str = include_str!("../../../crates/kiana-host/tests/snapshots/print_schema.json");
const MAIN_CAPABILITY: &str = include_str!("../capabilities/main.json");
const PERMISSIONS_TOML: &str = include_str!("../permissions/commands.toml");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Capability {
    identifier: String,
    windows: Vec<String>,
    local: bool,
    permissions: Vec<String>,
}

/// Checks that the desktop command registry matches the allowed window capabilities.
pub fn validate_capabilities() -> Result<(), &'static str> {
    let config: Value = serde_json::from_str(TAURI_CONFIG).map_err(|_| "invalid Tauri config")?;
    if config.pointer("/app/security/capabilities") != Some(&json!(["main"])) {
        return Err("Tauri config must select the main capability");
    }
    if config.pointer("/bundle/externalBin") != Some(&json!(["binaries/kiana-host"])) {
        return Err("Tauri config must bundle binaries/kiana-host as externalBin");
    }
    let capability: Capability =
        serde_json::from_str(MAIN_CAPABILITY).map_err(|_| "invalid capability JSON")?;
    let expected: BTreeSet<_> = CommandName::ALL
        .iter()
        .map(|command| format!("allow-{}", command.invoke().replace('_', "-")))
        .collect();
    if capability.identifier != "main"
        || capability.windows != ["main"]
        || !capability.local
        || capability.permissions.len() != expected.len()
        || capability.permissions.into_iter().collect::<BTreeSet<_>>() != expected
    {
        return Err("window capability differs from Rust command policy");
    }
    let declared: BTreeSet<_> = PERMISSIONS_TOML
        .lines()
        .filter_map(|line| {
            line.strip_prefix("commands.allow = [\"")
                .and_then(|line| line.strip_suffix("\"]"))
        })
        .collect();
    if declared
        != CommandName::ALL
            .iter()
            .map(|command| command.invoke())
            .collect()
    {
        return Err("permissions/commands.toml differs from Rust command policy");
    }
    Ok(())
}

#[derive(Deserialize, Ord, PartialOrd, Eq, PartialEq)]
struct Operation {
    operation_id: String,
    wire_command: String,
    v1_status: String,
}

/// Checks the bundled host schema against the expected operation map.
pub fn validate_operation_map() -> Result<(), &'static str> {
    let schema = serde_json::from_str(SCHEMA).map_err(|_| "invalid bundled host schema")?;
    validate_schema(&schema)
}

fn validate_schema(schema: &Value) -> Result<(), &'static str> {
    let expected: BTreeSet<Operation> =
        serde_json::from_str(OPERATION_MAP).map_err(|_| "invalid operation map")?;
    let operations: BTreeSet<Operation> = serde_json::from_value(schema["operations"].clone())
        .map_err(|_| "invalid host schema operations")?;
    if schema["schema_version"] != SCHEMA_VERSION || operations != expected {
        return Err("host schema version or Work protocol operation map differs");
    }
    let methods = schema["methods"]
        .as_array()
        .ok_or("invalid host schema methods")?;
    if operations
        .iter()
        .filter(|row| row.v1_status == "in")
        .any(|row| {
            !methods.iter().any(|method| {
                method["name"] == row.wire_command && method["schema"]["kind"] == "method"
            })
        })
    {
        return Err("operation targets an unregistered host method");
    }
    Ok(())
}

/// Checks the bundled desktop configuration and probes a host binary when supplied.
pub fn run(host_bin: Option<&Path>) -> Result<Value, &'static str> {
    validate_csp(TAURI_CONFIG)?;
    validate_capabilities()?;
    validate_operation_map()?;
    if let Some(bin) = host_bin {
        let mut child = Command::new(bin)
            .arg("--print-schema")
            .env_remove("KIANA_HOST_TOKEN")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "failed to run host schema command")?;
        let mut stdout = Vec::new();
        if let Some(pipe) = child.stdout.take() {
            pipe.take((MAX_LINE_BYTES as u64).saturating_add(1))
                .read_to_end(&mut stdout)
                .map_err(|_| "failed to read host schema output")?;
        }
        let status = child
            .wait()
            .map_err(|_| "failed to wait for host schema command")?;
        if !status.success() {
            return Err("host schema command failed");
        }
        if stdout.len() > MAX_LINE_BYTES {
            return Err("host schema output exceeded 8 MiB cap");
        }
        let live: Value =
            serde_json::from_slice(&stdout).map_err(|_| "invalid live host schema")?;
        validate_schema(&live)?;
    }
    Ok(json!({
        "ok": true,
        "schema_version": SCHEMA_VERSION,
        "host_schema_checked": host_bin.is_some(),
    }))
}
