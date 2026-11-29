use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use kiana_session_core::work_protocol::{MAX_SAFE_SEQ, SCHEMA_VERSION, TRANSPORT_VERSION};
use serde::Serialize;
use serde_json::{Value, json};

use crate::cli::setup::Output;

const USAGE: &str = "Usage: kiana protocol migrate [--dir <agentDir>] [--dry-run] [--rollback]";
const OLD_DIR: &str = "host-events";
const NEW_DIR: &str = "host-events-v3";
const MARKER: &str = "migration-v3.json";

#[derive(Serialize)]
struct Input {
    path: String,
    sha256: String,
    last_seq: u64,
}

struct Log {
    name: String,
    input: Input,
    events: Vec<Value>,
}

/// 若 `agent_dir/host-events` 存在，则在宿主启动阶段以幂等方式迁移到 v3。
pub fn migrate_if_present(agent_dir: &Path) -> Result<bool, String> {
    if !agent_dir.join(OLD_DIR).is_dir() {
        return Ok(false);
    }
    fs::create_dir_all(agent_dir).map_err(|error| format!("{}: {error}", agent_dir.display()))?;
    let lock_path = agent_dir.join("migration-v3.lock");
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|error| format!("{}: {error}", lock_path.display()))?;
    lock.try_lock()
        .map_err(|error| format!("{}: {error}", lock_path.display()))?;
    let output = Output::capture();
    migrate(agent_dir, false, &output)?;
    Ok(true)
}

pub(crate) fn run(args: &[String], agent_dir: &Path, output: &Output) -> i32 {
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "-h" | "--help"))
    {
        output.write_line_stdout(USAGE);
        return 0;
    }
    let result = (|| {
        let mut args = args.iter().map(String::as_str);
        if args.next() != Some("migrate") {
            return Err(USAGE.to_string());
        }
        let mut dir = None;
        let mut dry_run = false;
        let mut rollback = false;
        while let Some(arg) = args.next() {
            match arg {
                "--dir" if dir.is_none() => {
                    dir = Some(Path::new(
                        args.next()
                            .filter(|path| !path.is_empty() && !path.starts_with("--"))
                            .ok_or("missing value for --dir")?,
                    ));
                }
                "--dry-run" => dry_run = true,
                "--rollback" => rollback = true,
                _ => return Err(format!("unknown protocol argument: {arg}\n{USAGE}")),
            }
        }
        let root = dir.unwrap_or(agent_dir);
        // Keep the lock on the directory's stable lock file across migrate and rollback.
        let _lock = if dry_run || (rollback && !root.exists()) {
            None
        } else {
            fs::create_dir_all(root).map_err(|error| format!("{}: {error}", root.display()))?;
            let path = root.join("migration-v3.lock");
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(&path)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            file.try_lock()
                .map_err(|error| format!("{}: {error}", path.display()))?;
            Some(file)
        };
        if rollback {
            rollback_logs(root, dry_run, output)
        } else {
            migrate(root, dry_run, output)
        }
    })();
    if let Err(error) = result {
        output.write_line_stderr(&format!("Error: {error}"));
        1
    } else {
        0
    }
}

fn read_logs(root: &Path) -> Result<Vec<Log>, String> {
    let dir = root.join(OLD_DIR);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("{}: {error}", dir.display())),
    };
    let mut logs = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| format!("{}: {error}", dir.display()))?;
        let path = entry.path();
        if path
            .extension()
            .is_none_or(|extension| extension != "jsonl")
        {
            continue;
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| format!("invalid log filename: {}", path.display()))?;
        if !entry
            .file_type()
            .map_err(|error| format!("{}: {error}", path.display()))?
            .is_file()
        {
            return Err(format!("expected a regular log file: {}", path.display()));
        }
        let bytes = fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        let content =
            std::str::from_utf8(&bytes).map_err(|error| format!("{}: {error}", path.display()))?;
        let mut last_seq = 0;
        let mut events = Vec::new();
        for (index, line) in content.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let event: Value = serde_json::from_str(line)
                .map_err(|error| format!("{}:{}: {error}", path.display(), index + 1))?;
            last_seq = event["seq"]
                .as_u64()
                .filter(|seq| *seq > last_seq && *seq <= MAX_SAFE_SEQ)
                .ok_or_else(|| {
                    format!("{}:{}: invalid event sequence", path.display(), index + 1)
                })?;
            events.push(event);
        }
        if last_seq + events.len() as u64 > MAX_SAFE_SEQ {
            return Err(format!(
                "{}: migrated event sequence exceeds the protocol limit",
                path.display()
            ));
        }
        logs.push(Log {
            input: Input {
                path: format!("{OLD_DIR}/{name}"),
                sha256: crate::sha256_hex(&bytes),
                last_seq,
            },
            name,
            events,
        });
    }
    logs.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(logs)
}

fn migrate(root: &Path, dry_run: bool, output: &Output) -> Result<(), String> {
    let logs = read_logs(root)?;
    let inputs = serde_json::to_value(logs.iter().map(|log| &log.input).collect::<Vec<_>>())
        .map_err(|error| error.to_string())?;
    let marker = root.join(MARKER);
    let new_dir = root.join(NEW_DIR);
    match fs::read(&marker) {
        Ok(bytes) => {
            let previous: Value = serde_json::from_slice(&bytes)
                .map_err(|error| format!("{}: {error}", marker.display()))?;
            if previous["schema_from"] != 1
                || previous["schema_to"] != SCHEMA_VERSION
                || previous["inputs"] != inputs
            {
                return Err("legacy event logs differ from migration-v3.json; inspect the inputs before retrying".into());
            }
            if !new_dir.is_dir() {
                return Err(format!("{} is missing", new_dir.display()));
            }
            output.write_line_stdout("Protocol event logs are already migrated");
            return Ok(());
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("{}: {error}", marker.display())),
    }
    if new_dir.symlink_metadata().is_ok() {
        return Err(format!(
            "{} already exists without {MARKER}; inspect it or roll back first",
            new_dir.display()
        ));
    }
    for log in &logs {
        if dry_run {
            output.write_line_stdout(&format!(
                "Would migrate {} to {NEW_DIR}/{}",
                log.input.path, log.name
            ));
        }
    }
    if dry_run {
        output.write_line_stdout(&format!("Would write {}", marker.display()));
        return Ok(());
    }
    let staging = root.join(".migration-v3-staging");
    // An interrupted staging run is disposable. Published data always uses NEW_DIR.
    remove_directory(&staging).map_err(|error| format!("{}: {error}", staging.display()))?;
    fs::create_dir(&staging).map_err(|error| format!("{}: {error}", staging.display()))?;
    let result = (|| -> io::Result<()> {
        let staged_logs = staging.join(NEW_DIR);
        fs::create_dir(&staged_logs)?;
        for log in &logs {
            let mut file = fs::File::create(staged_logs.join(&log.name))?;
            for (index, event) in log.events.iter().enumerate() {
                let seq = log.input.last_seq + index as u64 + 1;
                // Preserve old events as timeline history without projecting v1 data into facts.
                let value = json!({
                    "v": TRANSPORT_VERSION, "schema_version": SCHEMA_VERSION, "kind": "event",
                    "type": "legacy.timeline", "work_uid": "", "contract_hash": "",
                    "revision": 0, "owner_epoch": 0, "seq": seq, "watermark": seq,
                    "origin": "srv", "ids": [], "invalidates": [], "evidence_refs": [],
                    "payload": { "incomplete": true, "migrated_from": "v1", "event": event },
                    "trace_id": "",
                });
                writeln!(file, "{}", kiana_json::js_object::stringify(&value))?;
            }
            file.sync_all()?;
        }
        let value = json!({
            "inputs": inputs, "schema_from": 1, "schema_to": SCHEMA_VERSION,
            "migrated_at": kiana_config::logging::timestamp_now(),
            "counts": { "files": logs.len(), "events": logs.iter().map(|log| log.events.len()).sum::<usize>() },
        });
        let mut marker_file = fs::File::create(staging.join(MARKER))?;
        marker_file.write_all(kiana_json::js_object::stringify(&value).as_bytes())?;
        marker_file.sync_all()?;
        drop(marker_file);
        for log in &logs {
            if crate::sha256_hex(&fs::read(root.join(&log.input.path))?) != log.input.sha256 {
                return Err(io::Error::other(format!(
                    "{} changed during migration",
                    log.input.path
                )));
            }
        }
        fs::rename(staged_logs, &new_dir)?;
        if let Err(error) = fs::rename(staging.join(MARKER), &marker) {
            remove_directory(&new_dir)?;
            return Err(error);
        }
        Ok(())
    })();
    let _ = fs::remove_dir_all(&staging);
    result.map_err(|error| format!("{}: {error}", root.display()))?;
    output.write_line_stdout(&format!("Migrated {} event logs", logs.len()));
    Ok(())
}

fn remove_directory(path: &Path) -> io::Result<()> {
    match path.symlink_metadata() {
        Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(path),
        Ok(_) => Err(io::Error::other("expected a directory")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn rollback_logs(root: &Path, dry_run: bool, output: &Output) -> Result<(), String> {
    let dir = root.join(NEW_DIR);
    let marker = root.join(MARKER);
    if dry_run {
        for path in [&dir, &marker] {
            if path.symlink_metadata().is_ok() {
                output.write_line_stdout(&format!("Would remove {}", path.display()));
            }
        }
        if dir.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
            let mut paths: Vec<PathBuf> = fs::read_dir(&dir)
                .and_then(|entries| {
                    entries
                        .map(|entry| entry.map(|entry| entry.path()))
                        .collect()
                })
                .map_err(|error| format!("{}: {error}", dir.display()))?;
            paths.sort();
            for path in paths {
                output.write_line_stdout(&format!("Would remove {}", path.display()));
            }
        }
    } else {
        remove_directory(&dir).map_err(|error| format!("{}: {error}", dir.display()))?;
        if let Err(error) = fs::remove_file(&marker)
            && error.kind() != io::ErrorKind::NotFound
        {
            return Err(format!("{}: {error}", marker.display()));
        }
        output.write_line_stdout("Rolled back protocol event migration");
    }
    Ok(())
}
