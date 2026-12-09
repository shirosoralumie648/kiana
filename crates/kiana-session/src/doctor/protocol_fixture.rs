//! Checks the installed protocol manifest and golden fixtures.

use serde_json::Value;
use std::path::Path;

use super::Check;

pub(super) fn probe_work_protocol_fixture() -> Check {
    const NAME: &str = "work_protocol_fixture";
    match validate_work_protocol_fixture() {
        Ok(detail) => Check::ok(NAME, detail),
        Err(detail) => Check::fail(
            NAME,
            detail,
            "verify the installation's protocol/manifest.json and golden fixtures",
        ),
    }
}

fn validate_work_protocol_fixture() -> Result<&'static str, &'static str> {
    use std::collections::BTreeSet;

    use kiana_session_core::work_protocol::{MANIFEST_JSON, commands::WorkCommand, manifest};

    serde_json::from_str::<Value>(MANIFEST_JSON)
        .map_err(|_| "invalid embedded protocol manifest")?;
    let embedded = manifest();
    let partitions = embedded["read_partitions"]
        .as_object()
        .ok_or("missing protocol read partitions")?;
    let mut read_methods = BTreeSet::new();
    for (partition, methods) in partitions {
        for method in methods
            .as_array()
            .ok_or("invalid protocol read partition")?
        {
            let name = method.as_str().ok_or("invalid protocol read method")?;
            let spec = &embedded["methods"][name];
            if !read_methods.insert(name)
                || spec["partition"].as_str() != Some(partition.as_str())
                || spec["access"] != "read"
                || spec["since"] != 3
            {
                return Err("invalid protocol read method registration");
            }
        }
    }
    let commands = embedded["enums"]["WorkCommand"]
        .as_array()
        .ok_or("missing work.command names")?;
    if embedded["schema_version"] != 3
        || embedded["read_partition_count"] != 17
        || embedded["read_method_count"] != 19
        || partitions.len() != 17
        || read_methods.len() != 19
        || commands.len() != 31
        || !commands.iter().map(Value::as_str).eq(WorkCommand::ALL
            .iter()
            .map(|command| Some(command.as_str())))
    {
        return Err("unexpected v3 protocol manifest shape");
    }

    let package = kiana_core::config::get_package_dir().join("protocol");
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol");
    let Some(protocol) = [package, workspace].into_iter().find(|root| root.exists()) else {
        return Ok("embedded v3 manifest validated (golden fixtures are not installed)");
    };
    let installed: Value = serde_json::from_slice(
        &std::fs::read(protocol.join("manifest.json"))
            .map_err(|_| "unreadable protocol manifest")?,
    )
    .map_err(|_| "invalid protocol manifest JSON")?;
    if &installed != embedded {
        return Err("installed protocol manifest differs from the embedded manifest");
    }

    let fixture_dir = protocol.join("fixtures");
    if !fixture_dir.exists() {
        return Ok("v3 manifest validated (golden fixtures are not installed)");
    }
    let replay = embedded["fixtures"]
        .as_object()
        .ok_or("missing replay fixtures in protocol manifest")?;
    for entry in replay.values() {
        for field in ["input", "expected"] {
            let path = entry[field].as_str().ok_or("invalid replay fixture path")?;
            if !protocol.join(path).is_file() {
                return Err("a replay fixture from the protocol manifest is missing");
            }
        }
    }
    for path in [
        "methods/methods.jsonl",
        "methods/events.jsonl",
        "ui-contract/errors.json",
        "ui-contract/recovery.json",
    ] {
        if !fixture_dir.join(path).is_file() {
            return Err("a protocol method, event, or UI fixture is missing");
        }
    }
    validate_fixture_directory(&fixture_dir, &fixture_dir.join("replay/truncated.jsonl"))?;
    Ok("v3 manifest and golden fixture JSON validated")
}

fn validate_fixture_directory(dir: &Path, truncated: &Path) -> Result<(), &'static str> {
    for entry in std::fs::read_dir(dir).map_err(|_| "unreadable protocol fixture directory")? {
        let entry = entry.map_err(|_| "unreadable protocol fixture entry")?;
        let path = entry.path();
        let kind = entry
            .file_type()
            .map_err(|_| "unreadable protocol fixture entry")?;
        if kind.is_dir() {
            validate_fixture_directory(&path, truncated)?;
            continue;
        }
        if !kind.is_file()
            && matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("json" | "jsonl")
            )
        {
            return Err("protocol JSON fixtures must be regular files");
        }
        match path.extension().and_then(|extension| extension.to_str()) {
            Some("json") => {
                let bytes = std::fs::read(&path).map_err(|_| "unreadable protocol JSON fixture")?;
                serde_json::from_slice::<Value>(&bytes)
                    .map_err(|_| "invalid protocol JSON fixture")?;
            }
            Some("jsonl") => {
                let text = std::fs::read_to_string(&path)
                    .map_err(|_| "unreadable protocol JSONL fixture")?;
                let lines = if path == truncated {
                    // This replay case must end with an intentionally incomplete frame.
                    let (complete, tail) =
                        text.rsplit_once('\n').ok_or("missing truncated frame")?;
                    if !serde_json::from_str::<Value>(tail).is_err_and(|error| error.is_eof())
                        || tail.trim().is_empty()
                    {
                        return Err("invalid truncated replay fixture");
                    }
                    complete
                } else {
                    &text
                };
                if lines.trim().is_empty()
                    || lines
                        .lines()
                        .any(|line| serde_json::from_str::<Value>(line).is_err())
                {
                    return Err("invalid protocol JSONL fixture");
                }
            }
            _ => {}
        }
    }
    Ok(())
}
