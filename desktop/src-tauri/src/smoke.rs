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
    commands::{CommandName, WORK_COMMANDS},
    security::{TAURI_CONFIG, WindowRole, validate_csp},
};

const OPERATION_MAP: &str = include_str!("../../../protocol/fixtures/operation_map.json");
const SCHEMA: &str = include_str!("../../../crates/kiana-host/tests/snapshots/print_schema.json");
const MAIN_CAPABILITY: &str = include_str!("../capabilities/main.json");
const MINI_CAPABILITY: &str = include_str!("../capabilities/mini.json");
const PERMISSIONS_TOML: &str = include_str!("../permissions/commands.toml");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Capability {
    identifier: String,
    windows: Vec<String>,
    local: bool,
    permissions: Vec<String>,
}

pub fn validate_capabilities() -> Result<(), &'static str> {
    let config: Value = serde_json::from_str(TAURI_CONFIG).map_err(|_| "invalid Tauri config")?;
    if config.pointer("/app/security/capabilities") != Some(&json!(["main", "mini"])) {
        return Err("Tauri config must select the main and mini capabilities");
    }
    if config.pointer("/bundle/externalBin") != Some(&json!(["binaries/kiana-host"])) {
        return Err("Tauri config must bundle binaries/kiana-host as externalBin");
    }
    for (label, role, source) in [
        ("main", WindowRole::Main, MAIN_CAPABILITY),
        ("mini", WindowRole::Mini, MINI_CAPABILITY),
    ] {
        let cap: Capability =
            serde_json::from_str(source).map_err(|_| "invalid capability JSON")?;
        let mut expected: Vec<_> = CommandName::ALL
            .iter()
            .filter(|&&command| role.allows(command))
            .map(|command| format!("allow-{}", command.invoke().replace('_', "-")))
            .collect();
        expected.push("core:event:allow-listen".into());
        expected.push("core:event:allow-unlisten".into());
        let actual: BTreeSet<_> = cap.permissions.iter().collect();
        if cap.identifier != label
            || cap.windows != [label]
            || !cap.local
            || cap.permissions.len() != actual.len()
            || actual != expected.iter().collect()
        {
            return Err("window capability differs from Rust command policy");
        }
    }
    for command in CommandName::ALL {
        let perm = format!(
            "identifier = \"allow-{}\"",
            command.invoke().replace('_', "-")
        );
        let allow = format!("commands.allow = [\"{}\"]", command.invoke());
        if !PERMISSIONS_TOML.contains(&perm) || !PERMISSIONS_TOML.contains(&allow) {
            return Err("permissions/commands.toml missing command declaration");
        }
    }
    Ok(())
}

#[derive(Deserialize)]
struct Operation {
    tauri_invoke: Option<String>,
    wire_command: String,
    v1_status: String,
    command: Option<String>,
}

const PLAN_EXTENSIONS: [CommandName; 8] = [
    CommandName::SettingsDescribe,
    CommandName::SettingsApply,
    CommandName::EvidenceOpen,
    CommandName::ApprovalDecideBatch,
    CommandName::HostStatus,
    CommandName::HostRestart,
    CommandName::LogsTail,
    CommandName::SchemaGet,
];

fn invoke_map(operations: &[Operation]) -> BTreeSet<(&str, &str)> {
    operations
        .iter()
        .filter(|row| row.v1_status == "in")
        .filter_map(|row| Some((row.tauri_invoke.as_deref()?, row.wire_command.as_str())))
        .collect()
}

pub fn validate_operation_map() -> Result<(), &'static str> {
    let operations: Vec<Operation> =
        serde_json::from_str(OPERATION_MAP).map_err(|_| "invalid operation map")?;
    let expected = invoke_map(&operations);
    let declared = CommandName::ALL
        .iter()
        .filter(|command| !PLAN_EXTENSIONS.contains(command))
        .map(|command| command.wire().map(|wire| (command.invoke(), wire)))
        .collect::<Option<BTreeSet<_>>>()
        .ok_or("fixture-backed command lacks a wire method")?;
    if declared != expected {
        return Err("IPC registry differs from fixture");
    }
    validate_schema(&schema_snapshot()?, &expected)
}

pub fn schema_snapshot() -> Result<Value, &'static str> {
    serde_json::from_str(SCHEMA).map_err(|_| "invalid bundled host schema")
}

fn validate_schema(schema: &Value, expected: &BTreeSet<(&str, &str)>) -> Result<(), &'static str> {
    let operations: Vec<Operation> = serde_json::from_value(schema["operations"].clone())
        .map_err(|_| "invalid host schema operations")?;
    if schema["schema_version"] != SCHEMA_VERSION || &invoke_map(&operations) != expected {
        return Err("host schema version or IPC mappings differ");
    }
    let work_commands: BTreeSet<_> = operations
        .iter()
        .filter(|row| row.v1_status == "in" && row.wire_command == "work.command")
        .map(|row| {
            row.command
                .as_deref()
                .ok_or("host operation lacks work command")
        })
        .collect::<Result<_, _>>()?;
    if work_commands
        != WORK_COMMANDS
            .iter()
            .map(|command| command.as_str())
            .collect()
    {
        return Err("work command allowlist differs from host schema");
    }
    let methods = schema["methods"]
        .as_array()
        .ok_or("invalid host schema methods")?;
    if CommandName::ALL
        .iter()
        .filter_map(|command| command.wire())
        .any(|wire| {
            !methods
                .iter()
                .any(|method| method["name"] == wire && method["schema"]["kind"] == "method")
        })
    {
        return Err("IPC registry targets an unregistered host method");
    }
    Ok(())
}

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
        let operations: Vec<Operation> =
            serde_json::from_str(OPERATION_MAP).map_err(|_| "invalid operation map")?;
        validate_schema(&live, &invoke_map(&operations))?;
    }
    Ok(json!({
        "ok": true,
        "schema_version": SCHEMA_VERSION,
        "host_schema_checked": host_bin.is_some(),
    }))
}
