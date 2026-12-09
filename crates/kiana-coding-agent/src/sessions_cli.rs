use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use kiana_ai::types::{Message, UserContent, UserContentBlock};
use kiana_config::settings::SettingsManager;
use kiana_json::js_object::{sort_js_keys, stringify};
use kiana_session_core::session_maintenance::{
    MaintenanceError, apply_session_retention_with_cancel, plan_session_retention_with_cancel,
};
use kiana_session_core::session_manager::{
    FileEntry, SessionDoctorReport, SessionEntry, SessionFileDiagnosis, SessionFileHealth,
    SessionManagerError, SessionRepairStrategy, diagnose_session_file,
    get_default_session_dir_path, load_entries_from_file, parse_session_entries,
    repair_session_file,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::cli::setup::Output;

const HELP: &str = "Usage: kiana sessions <command>

  list [--all] [--json]                 List sessions for this project or all projects
  doctor [path | --all]                 Diagnose sessions without writing
  repair [path] [--apply | --dry-run]   Preview or repair session files
  purge [--apply | --dry-run]           Preview or apply configured session retention";

#[derive(Default)]
struct Options<'a> {
    path: Option<&'a str>,
    all: bool,
    json: bool,
    apply: bool,
    dry_run: bool,
}

fn parse<'a>(command: &str, args: &'a [String]) -> Result<Options<'a>, String> {
    let mut options = Options::default();
    for arg in args {
        match arg.as_str() {
            "--all" if matches!(command, "list" | "doctor") => options.all = true,
            "--json" if command == "list" => options.json = true,
            "--apply" if matches!(command, "repair" | "purge") => options.apply = true,
            "--dry-run" if matches!(command, "repair" | "purge") => options.dry_run = true,
            path if matches!(command, "doctor" | "repair")
                && !path.starts_with('-')
                && options.path.is_none() =>
            {
                options.path = Some(path);
            }
            _ => return Err(format!("unexpected argument: {arg}")),
        }
    }
    if options.apply && options.dry_run {
        return Err("--apply conflicts with --dry-run".into());
    }
    if options.all && options.path.is_some() {
        return Err("--all conflicts with a path".into());
    }
    Ok(options)
}

pub(crate) fn run_read_only(args: &[String], cwd: &str, agent_dir: &Path, output: &Output) -> i32 {
    let Some((command, args)) = args.split_first() else {
        return usage_error("a sessions subcommand is required", output);
    };
    if matches!(command.as_str(), "-h" | "--help")
        || args
            .iter()
            .any(|arg| matches!(arg.as_str(), "-h" | "--help"))
    {
        output.write_line_stdout(HELP);
        return 0;
    }
    if !matches!(command.as_str(), "list" | "doctor" | "repair") {
        return usage_error(&format!("unknown sessions command: {command}"), output);
    }
    let mut options = match parse(command, args) {
        Ok(options) => options,
        Err(error) => return usage_error(&error, output),
    };
    let settings = SettingsManager::create_with_policy_and_options(
        cwd,
        &agent_dir.to_string_lossy(),
        kiana_config::settings::load_policy::SettingsLoadPolicy {
            read_only: true,
            ..Default::default()
        },
        Default::default(),
    );
    let default_dir = match crate::app::resolve_session_dir(None, &settings) {
        Some(custom) => {
            options.all = false;
            custom
        }
        None => get_default_session_dir_path(cwd, &agent_dir.to_string_lossy()),
    };
    let paths = match targets(
        &options,
        &agent_dir.join("sessions"),
        Path::new(&default_dir),
    ) {
        Ok(paths) => paths,
        Err(error) => {
            output.write_line_stderr(&format!("Error: {error}"));
            return 1;
        }
    };
    match command.as_str() {
        "list" => {
            list(&paths, options.json, output);
            0
        }
        "doctor" => doctor(&paths, output),
        _ => repair(&paths, options.apply, output),
    }
}

fn usage_error(error: &str, output: &Output) -> i32 {
    output.write_line_stderr(&format!("Error: {error}\n{HELP}"));
    1
}

fn directory_entries(path: &Path) -> Result<Vec<fs::DirEntry>, String> {
    let entries = fs::read_dir(path).and_then(Iterator::collect::<io::Result<Vec<_>>>);
    match entries {
        Ok(entries) => Ok(entries),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

fn targets(options: &Options<'_>, root: &Path, default_dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    if let Some(path) = options.path {
        let path = Path::new(path);
        let metadata =
            fs::metadata(path).map_err(|error| format!("{}: {error}", path.display()))?;
        if metadata.is_file() {
            return Ok(vec![path.to_owned()]);
        }
        if !metadata.is_dir() {
            return Err(format!(
                "{}: expected a session file or directory",
                path.display()
            ));
        }
        collect_files(path, &mut paths)?;
    } else if options.all {
        for entry in directory_entries(root)? {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("--")
                && name.ends_with("--")
                && entry
                    .file_type()
                    .map_err(|error| format!("{}: {error}", entry.path().display()))?
                    .is_dir()
            {
                collect_files(&entry.path(), &mut paths)?;
            }
        }
    } else {
        collect_files(default_dir, &mut paths)?;
    }
    paths.sort();
    Ok(paths)
}

fn collect_files(dir: &Path, paths: &mut Vec<PathBuf>) -> Result<(), String> {
    for entry in directory_entries(dir)? {
        let path = entry.path();
        let kind = entry
            .file_type()
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if path.extension().is_some_and(|ext| ext == "jsonl")
            && (kind.is_file() || kind.is_symlink())
        {
            paths.push(path);
        }
    }
    Ok(())
}

fn health_label(health: &SessionFileHealth) -> &'static str {
    match health {
        SessionFileHealth::Empty => "empty",
        SessionFileHealth::Loadable {
            malformed_lines: 0, ..
        } => "ok",
        SessionFileHealth::Loadable { .. } => "warn",
        SessionFileHealth::InvalidSessionFile { .. } => "fail",
    }
}

fn list(paths: &[PathBuf], json_output: bool, output: &Output) {
    let rows: Vec<_> = paths.iter().map(|path| list_row(path)).collect();
    if json_output {
        output.write_line_stdout(&stringify(&sort_js_keys(&Value::Array(rows))));
    } else if rows.is_empty() {
        output.write_line_stdout("No sessions");
    } else {
        output.write_line_stdout("ID\tTITLE\tUPDATED\tMESSAGES\tBYTES\tHEALTH");
        for row in rows {
            output.write_line_stdout(&format!(
                "{}\t{}\t{}\t{}\t{}\t{}",
                row["id"].as_str().unwrap_or_default().escape_default(),
                row["title"].as_str().unwrap_or_default().escape_default(),
                row["updatedAt"].as_str().unwrap_or("-"),
                row["messages"].as_u64().unwrap_or_default(),
                row["sizeBytes"].as_u64().unwrap_or_default(),
                row["health"].as_str().unwrap_or_default(),
            ));
        }
    }
}

fn diagnose_path(path: &Path) -> Result<SessionFileDiagnosis, SessionManagerError> {
    if !fs::metadata(path)?.is_file() {
        return Err(io::Error::other("expected a regular session file").into());
    }
    diagnose_session_file(&path.to_string_lossy())
}

fn list_row(path: &Path) -> Value {
    let diagnosis = diagnose_path(path);
    let mut health = diagnosis
        .as_ref()
        .map_or("unreadable", |file| health_label(&file.health));
    let mut id = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let mut title = String::new();
    let mut first_message = String::new();
    let mut messages = 0;
    if diagnosis.is_ok_and(|file| file.health.is_loadable()) {
        match load_entries_from_file(&path.to_string_lossy()) {
            Ok(entries) => {
                for entry in entries {
                    match entry {
                        FileEntry::Header(header) => id = header.id,
                        FileEntry::Entry(SessionEntry::SessionInfo(info)) => {
                            title = info.name.unwrap_or_default();
                        }
                        FileEntry::Entry(SessionEntry::Message(entry)) => {
                            messages += 1;
                            if first_message.is_empty()
                                && let kiana_agent_core::AgentMessage::Standard(Message::User(user)) =
                                    entry.message
                            {
                                first_message = match user.content {
                                    UserContent::Text(text) => text,
                                    UserContent::Blocks(blocks) => blocks
                                        .into_iter()
                                        .find_map(|block| match block {
                                            UserContentBlock::Text(text) => Some(text.text),
                                            _ => None,
                                        })
                                        .unwrap_or_default(),
                                };
                            }
                        }
                        _ => {}
                    }
                }
            }
            Err(_) => health = "unreadable",
        }
    }
    let metadata = fs::metadata(path).ok();
    let updated_at = metadata
        .as_ref()
        .and_then(|meta| meta.modified().ok())
        .map(|time| {
            let millis = match time.duration_since(UNIX_EPOCH) {
                Ok(duration) => duration.as_millis() as i64,
                Err(error) => -(error.duration().as_millis() as i64),
            };
            kiana_ai::model_catalog::js_date_to_iso_string(millis)
        });
    let title = if title.trim().is_empty() {
        &first_message
    } else {
        &title
    };
    let title: String = title.trim().chars().take(60).collect();
    json!({
        "id": id,
        "title": title,
        "updatedAt": updated_at,
        "messages": messages,
        "sizeBytes": metadata.map(|meta| meta.len()),
        "health": health,
        "path": path.to_string_lossy(),
    })
}

fn doctor(paths: &[PathBuf], output: &Output) -> i32 {
    let mut report = SessionDoctorReport::default();
    let mut unreadable = 0;
    for path in paths {
        match diagnose_path(path) {
            Ok(file) => {
                let (status, detail) = match health_label(&file.health) {
                    "ok" => ("OK", "loadable"),
                    "warn" => (
                        "WARN",
                        "malformed lines; preview with kiana sessions repair",
                    ),
                    "empty" => ("WARN", "empty; preview with kiana sessions repair"),
                    _ => (
                        "FAIL",
                        "invalid session header; preview with kiana sessions repair",
                    ),
                };
                output.write_line_stdout(&format!("{status} {}: {detail}", file.path));
                report.files.push(file);
            }
            Err(error) => {
                unreadable += 1;
                output.write_line_stdout(&format!("FAIL {}: {error}", path.display()));
            }
        }
    }
    output.write_line_stdout(&format!(
        "{} loadable, {} with malformed lines, {} invalid, {} empty, {unreadable} unreadable",
        report.loadable_count(),
        report.malformed_file_count(),
        report.invalid_count(),
        report.empty_count(),
    ));
    i32::from(unreadable > 0 || report.invalid_count() > 0)
}

fn repair(paths: &[PathBuf], apply: bool, output: &Output) -> i32 {
    let mut failures = 0;
    for path in paths {
        let string_path = path.to_string_lossy();
        let result = diagnose_path(path)
            .map_err(|error| error.to_string())
            .and_then(|diagnosis| {
                if apply {
                    repair_session_file(&string_path)
                        .map(|result| (result.strategy, result.backup_path))
                        .map_err(|error| error.to_string())
                } else {
                    preview(path, diagnosis).map(|strategy| (strategy, None))
                }
            });
        match result {
            Ok((strategy, backup)) => {
                let mode = if apply { "Repair" } else { "Dry run" };
                output.write_line_stdout(&format!("{mode} {}: {strategy:?}", path.display()));
                if let Some(backup) = backup {
                    output.write_line_stdout(&format!("Backup: {backup}"));
                }
            }
            Err(error) => {
                failures += 1;
                output.write_line_stderr(&format!("{}: {error}", path.display()));
            }
        }
    }
    output.write_line_stdout(&format!("{} examined, {failures} failed", paths.len()));
    i32::from(failures > 0)
}

fn preview(path: &Path, diagnosis: SessionFileDiagnosis) -> Result<SessionRepairStrategy, String> {
    use SessionRepairStrategy::*;
    Ok(match diagnosis.health {
        SessionFileHealth::Empty => EmptyFileHeader,
        SessionFileHealth::Loadable {
            malformed_lines: 0, ..
        } => NotNeeded,
        SessionFileHealth::Loadable { .. } => RemovedMalformedLines,
        SessionFileHealth::InvalidSessionFile { .. } => {
            let bytes = fs::read(path).map_err(|error| error.to_string())?;
            let content = String::from_utf8_lossy(&bytes);
            let entries = parse_session_entries(&content);
            if entries
                .iter()
                .any(|entry| matches!(entry, FileEntry::Header(_)))
            {
                TruncatedToHeader
            } else if content.trim().is_empty() {
                EmptyFileHeader
            } else if entries.iter().any(|entry| match entry {
                FileEntry::Entry(entry) => entry.kind() != "session",
                FileEntry::Raw(value) => kiana_json::js_string::is_truthy(Some(value)),
                FileEntry::Header(_) => false,
            }) {
                PrependedHeader
            } else {
                return Err("no recoverable records".into());
            }
        }
    })
}

pub(crate) fn purge(
    args: &[String],
    agent_dir: &Path,
    settings_manager: &SettingsManager,
    output: &Output,
    cancel: &CancellationToken,
) -> i32 {
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "-h" | "--help"))
    {
        output.write_line_stdout(HELP);
        return 0;
    }
    let options = match parse("purge", args) {
        Ok(options) => options,
        Err(error) => return usage_error(&error, output),
    };
    let errors = settings_manager.drain_errors();
    let diagnostics = settings_manager.layer_load_diagnostics();
    if !errors.is_empty() || !diagnostics.is_empty() || settings_manager.resolve_error().is_some() {
        for error in errors {
            output.write_line_stderr(&format!(
                "Invalid {} settings: {}",
                error.scope, error.error
            ));
        }
        for diagnostic in diagnostics {
            output.write_line_stderr(&diagnostic);
        }
        if let Some(error) = settings_manager.resolve_error() {
            output.write_line_stderr(&error.to_string());
        }
        return 1;
    }
    let mut settings = match settings_manager.resolved().value().get("sessionRetention") {
        Some(value) => {
            match kiana_session_core::session_retention::parse_session_retention(value) {
                Ok(settings) => settings,
                Err(error) => {
                    output.write_line_stderr(&format!("Invalid settings: {error}"));
                    return 1;
                }
            }
        }
        None => kiana_session_core::session_retention::SessionRetentionSettings::default(),
    };
    let root = crate::app::all_sessions_root(agent_dir, settings_manager);
    let result = (|| {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        let plan =
            plan_session_retention_with_cancel(&root, &settings, now_ms, &HashSet::new(), || {
                cancel.is_cancelled()
            })?;
        if plan.disabled {
            output.write_line_stdout("Session retention is disabled");
            return Ok(());
        }
        if options.dry_run || (!options.apply && settings.dry_run) {
            for candidate in &plan.candidates {
                output.write_line_stdout(&format!("Would purge {}", candidate.path.display()));
            }
            output.write_line_stdout(&format!("Dry run: {} candidates", plan.candidates.len()));
            return Ok(());
        }
        settings.dry_run = false;
        let pending = RefCell::new(
            plan.candidates
                .iter()
                .map(|candidate| &candidate.path)
                .collect::<Vec<_>>(),
        );
        // The core checks cancellation after preparing the batch and between moves.
        // Delay observation until it has finished checking candidates and acquiring leases.
        let checks = Cell::new(0);
        let progress = || {
            checks.set(checks.get() + 1);
            let mut pending = pending.borrow_mut();
            if checks.get() == plan.candidates.len() + 3 {
                // Before the first move, discard files that disappeared since planning.
                pending.retain(|path| !source_gone(&root.join(path)));
            } else if checks.get() > plan.candidates.len() + 3
                && let Some(index) = pending
                    .iter()
                    .position(|path| source_gone(&root.join(path)))
            {
                // The core moves candidates in order. Earlier paths that remain were skipped.
                let path = pending[index];
                let action = if settings.trash_first {
                    "Moved"
                } else {
                    "Removed"
                };
                output.write_line_stdout(&format!("{action} {}", path.display()));
                pending.drain(..=index);
            }
            cancel.is_cancelled()
        };
        let summary = apply_session_retention_with_cancel(&root, &plan, &settings, progress)?;
        if summary.removed > 0 {
            progress();
        }
        output.write_line_stdout(&format!(
            "{} removed, {} skipped (busy), {} skipped (changed){}",
            summary.removed,
            summary.skipped_busy,
            summary.skipped_changed,
            if summary.cancelled { ", cancelled" } else { "" },
        ));
        Ok(())
    })();
    match result {
        Ok(()) => 0,
        Err(MaintenanceError::Busy(path)) => {
            output.write_line_stdout(&format!("Purge skipped: {} is locked", path.display()));
            0
        }
        Err(error) => {
            output.write_line_stderr(&format!("Error: {error}"));
            1
        }
    }
}

fn source_gone(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
}
