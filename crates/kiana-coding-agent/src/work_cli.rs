//! 持久化工作账本的只读 CLI。

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use kiana_config::settings::load_policy::SettingsLoadPolicy;
use kiana_config::settings::{SettingsManager, SettingsManagerCreateOptions};
use kiana_core::config::get_agent_dir;
use kiana_json::js_object::{stringify, stringify_pretty};
use kiana_session::acceptance::{AcceptanceContext, ExecutionRecord, evaluate_acceptance};
use kiana_session::continuity::ContinuityOptions;
use kiana_session::subagent::result::{ReceiptStatus, sha256_hex};
use kiana_session::subagent::verify::verify_work;
use kiana_session::subagent::work_store::{DurableWorkStore, WorkHeader, WorkLifecycle};
use kiana_session::work_ops::{
    WorkOpsError, canonical_lexical_json, export_work_audit, write_audit_bundle_atomic,
};
use kiana_session_core::session_manager::get_default_session_dir_path;
use kiana_session_core::work_protocol::sanitize::sanitize_display;
use serde_json::{Value, json};

use crate::cli::setup::Output;

const HELP: &str = "Usage: kiana work <command>

  list [--session <path-or-id> | --all] [--state <state>] [--json]
  show <id-or-uid> [--session <path-or-id>] [--json]
  check <id-or-uid> [--session <path-or-id>] [--workdir <path>] [--json | --ci]
  audit <id-or-uid> [--session <path-or-id>] [--stdout | --out <path>] [--force] [--json]";

type CliError = (i32, String);

pub(crate) struct ScratchDirectory(pub PathBuf);

impl ScratchDirectory {
    pub(crate) fn new() -> io::Result<Self> {
        Self::in_directory(&std::env::temp_dir(), "kiana-cli")
    }

    fn in_directory(parent: &Path, prefix: &str) -> io::Result<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        loop {
            let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!("{prefix}-{}-{counter}", std::process::id()));
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
    }
}

impl Drop for ScratchDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
struct Options<'a> {
    command: &'a str,
    id: Option<&'a str>,
    session: Option<&'a str>,
    workdir: Option<&'a str>,
    out: Option<&'a str>,
    state: Option<WorkLifecycle>,
    all: bool,
    json: bool,
    ci: bool,
    stdout: bool,
    force: bool,
}

fn usage(message: impl Into<String>) -> CliError {
    (5, message.into())
}

fn storage(error: impl std::fmt::Display) -> CliError {
    (6, format!("Work ledger unavailable: {error}"))
}

fn parse(args: &[String]) -> Result<Options<'_>, CliError> {
    let (command, args) = args
        .split_first()
        .ok_or_else(|| usage("A work subcommand is required"))?;
    if !matches!(command.as_str(), "list" | "show" | "check" | "audit") {
        return Err(usage(format!("Unknown work subcommand: {command}")));
    }
    let mut options = Options {
        command,
        ..Options::default()
    };
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .filter(|value| !value.is_empty() && !value.starts_with("--"))
                .ok_or_else(|| usage(format!("{arg} requires a value")))
        };
        match arg {
            "--session" => options.session = Some(value()?),
            "--json" => options.json = true,
            "--all" if command == "list" => options.all = true,
            "--state" if command == "list" => {
                options.state = Some(WorkLifecycle::parse(value()?).ok_or_else(|| {
                    usage("Invalid state. Valid states: open, running, awaiting_approval, submitted, accepted, user_accepted_unverified, needs_manual_reconciliation, rejected, closed, archived")
                })?);
            }
            "--ci" if command == "check" => options.ci = true,
            "--workdir" if command == "check" => options.workdir = Some(value()?),
            "--out" if command == "audit" => options.out = Some(value()?),
            "--stdout" if command == "audit" => options.stdout = true,
            "--force" if command == "audit" => options.force = true,
            id if command != "list"
                && !id.is_empty()
                && !id.starts_with('-')
                && options.id.is_none() =>
            {
                options.id = Some(id);
            }
            _ => return Err(usage(format!("Unexpected argument: {arg}"))),
        }
    }
    if command != "list" && options.id.is_none() {
        return Err(usage("A work ID or UID is required"));
    }
    if options.json && options.ci
        || options.all && options.session.is_some()
        || options.stdout && options.out.is_some()
        || options.force && options.out.is_none()
    {
        return Err(usage("Conflicting work options"));
    }
    Ok(options)
}

struct Session {
    id: String,
    transcript: Option<PathBuf>,
}

fn directory_entries(path: &Path) -> io::Result<Vec<fs::DirEntry>> {
    match fs::read_dir(path) {
        Ok(entries) => entries.collect(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

fn open_regular(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::Error::other("Expected a regular file"));
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("Expected a regular file"));
    }
    Ok(file)
}

fn transcript_session(path: &Path) -> io::Result<Session> {
    let mut header = String::new();
    BufReader::new(open_regular(path)?.take(64 * 1024)).read_line(&mut header)?;
    let header: Value = serde_json::from_str(&header)?;
    let id = header["id"]
        .as_str()
        .filter(|id| !id.is_empty() && header["type"] == "session")
        .ok_or_else(|| io::Error::other("Invalid session header"))?;
    Ok(Session {
        id: id.to_owned(),
        transcript: Some(path.to_owned()),
    })
}

fn ledger_name(id: &str) -> String {
    // 与 DurableSessionStore 的稳定目录名保持一致。
    let prefix: String = id
        .chars()
        .take(64)
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let hash = id.bytes().fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    format!("{prefix}-{hash:016x}")
}

fn session_files(path: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in directory_entries(path)? {
        if entry.path().extension().is_some_and(|ext| ext == "jsonl")
            && entry.file_type()?.is_file()
        {
            files.push(entry.path());
        }
    }
    files.sort_by_cached_key(|path| {
        std::cmp::Reverse((
            fs::metadata(path).and_then(|meta| meta.modified()).ok(),
            path.clone(),
        ))
    });
    Ok(files)
}

fn transcripts(
    agent: &Path,
    cwd: &Path,
    global: bool,
    session_dir: Option<&str>,
) -> io::Result<Vec<Session>> {
    let project = PathBuf::from(get_default_session_dir_path(
        &cwd.to_string_lossy(),
        &agent.to_string_lossy(),
    ));
    let custom = std::env::var_os("KIANA_CODING_AGENT_SESSION_DIR")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            session_dir
                .filter(|path| !path.is_empty())
                .map(PathBuf::from)
        });
    let mut files = session_files(custom.as_deref().unwrap_or(&project))?;
    if global && custom.is_none() {
        let mut dirs = directory_entries(&agent.join("sessions"))?;
        dirs.sort_by_key(fs::DirEntry::file_name);
        for entry in dirs {
            let path = entry.path();
            if path != project && entry.file_type()?.is_dir() {
                files.extend(session_files(&path)?);
            }
        }
    }
    Ok(files
        .iter()
        .filter_map(|path| transcript_session(path).ok())
        .collect())
}

fn sessions(
    options: &Options<'_>,
    root: &Path,
    agent: &Path,
    cwd: &Path,
    session_dir: Option<&str>,
) -> Result<Vec<Session>, CliError> {
    if let Some(target) = options.session
        && (target.contains(['/', '\\'])
            || target.ends_with(".jsonl")
            || Path::new(target).is_file())
    {
        let path =
            kiana_core::paths::resolve_path(target, &cwd.to_string_lossy(), &Default::default());
        return transcript_session(Path::new(&path))
            .map(|session| vec![session])
            .map_err(|error| {
                if error.kind() == io::ErrorKind::NotFound {
                    (4, "Session not found; use kiana sessions list".to_owned())
                } else {
                    storage(error)
                }
            });
    }
    let mut found = transcripts(
        agent,
        cwd,
        options.all || options.session.is_some(),
        session_dir,
    )
    .map_err(storage)?;
    if let Some(target) = options.session {
        if let Some(index) = found.iter().position(|s| s.id == target) {
            return Ok(vec![found.swap_remove(index)]);
        }
        if root.join(ledger_name(target)).is_dir() {
            return Ok(vec![Session {
                id: target.to_owned(),
                transcript: None,
            }]);
        }
    }
    if options.all || options.session.is_some() {
        let mut seen: BTreeSet<String> = found.iter().map(|s| s.id.clone()).collect();
        for entry in directory_entries(root).map_err(storage)? {
            if !entry.file_type().map_err(storage)?.is_dir() {
                continue;
            }
            let name = entry.file_name();
            if let Some((id, _)) = name.to_str().and_then(|name| name.rsplit_once('-'))
                && name == ledger_name(id).as_str()
                && seen.insert(id.to_owned())
            {
                found.push(Session {
                    id: id.to_owned(),
                    transcript: None,
                });
            }
        }
    }
    if options.all {
        let unique: BTreeMap<_, _> = found.into_iter().rev().map(|s| (s.id.clone(), s)).collect();
        return Ok(unique.into_values().collect());
    }
    if let Some(target) = options.session {
        let mut matches = found.into_iter().filter(|s| s.id.starts_with(target));
        let first = matches
            .next()
            .ok_or_else(|| (4, "Session not found; use kiana sessions list".to_owned()))?;
        if matches.any(|session| session.id != first.id) {
            return Err(usage("Session ID prefix is ambiguous"));
        }
        return Ok(vec![first]);
    }
    Ok(found.into_iter().take(1).collect())
}

fn lock_ledger(directory: &Path) -> Result<Option<File>, CliError> {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let file = match open_regular(&directory.join("owner.lock")) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(storage(error)),
        };
        loop {
            // SAFETY: file keeps the descriptor open for this nonblocking lock attempt.
            let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) };
            if result == 0 {
                return Ok(Some(file));
            }
            let error = io::Error::last_os_error();
            match error.kind() {
                io::ErrorKind::WouldBlock => {
                    return Err((3, "Session is owned by a live process".to_owned()));
                }
                io::ErrorKind::Interrupted => {}
                _ => return Err(storage(error)),
            }
        }
    }
    #[cfg(not(unix))]
    {
        if directory.join("owner.json").try_exists().map_err(storage)? {
            return Err((3, "Session may be owned by a live process".to_owned()));
        }
        Ok(None)
    }
}

async fn headers(root: &Path, session: &Session) -> Result<Vec<WorkHeader>, CliError> {
    let name = ledger_name(&session.id);
    let source = root.join(&name);
    match fs::symlink_metadata(&source) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Err(storage("Expected a ledger directory")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(storage(error)),
    }
    let lock = lock_ledger(&source)?;
    // 已有读取 API 会打开可写存储并可能恢复日志，只允许它接触私有副本。
    let scratch = ScratchDirectory::new().map_err(storage)?;
    let copy = scratch.0.join(name);
    fs::create_dir(&copy).map_err(storage)?;
    for entry in directory_entries(&source).map_err(storage)? {
        let name = entry.file_name();
        let Some(name_text) = name.to_str() else {
            continue;
        };
        if name_text == "main.jsonl"
            || ((name_text.starts_with("doc-") || name_text.starts_with("task-"))
                && name_text.ends_with(".jsonl"))
        {
            let mut input = open_regular(&entry.path()).map_err(storage)?;
            let mut output = File::create(copy.join(name)).map_err(storage)?;
            io::copy(&mut input, &mut output).map_err(storage)?;
        }
    }
    if lock.is_none() && source.join("owner.lock").try_exists().map_err(storage)? {
        return Err((
            3,
            "Session ownership changed during the read; retry".to_owned(),
        ));
    }
    drop(lock);
    DurableWorkStore::new(&scratch.0)
        .list_work_headers(&session.id)
        .await
        .map_err(storage)
}

fn summary(header: &WorkHeader) -> Value {
    let mut data = json!({
        "workId": header.work_id.0, "workUid": header.work_uid, "state": header.state.as_str(),
        "objective": header.objective, "createdAtMs": header.created_at_ms, "updatedAtMs": header.updated_at_ms,
        "runCount": header.runs.len(), "activeRunId": header.active_run_id,
        "detached": header.detached, "referenceOnly": header.reference_only, "forkedFrom": header.forked_from,
    });
    if let Some(previous) = header.legacy_resumed_from {
        data["legacyResumedFrom"] = json!(previous.0);
    }
    data
}

fn show(header: &WorkHeader) -> Value {
    let mut data = summary(header);
    data["schemaVersion"] = json!(1);
    data["acceptance"] = json!(header.acceptance_criteria);
    let mut runs: Vec<_> = header.runs.values().collect();
    runs.sort_by_key(|run| (run.run_seq, run.created_at_ms, &run.run_id.0));
    data["runs"] = json!(runs.iter().map(|run| {
        let result = run.terminal_result();
        json!({
            "runId": run.run_id.0, "terminal": run.is_terminal(),
            "startedAtMs": result.map_or(run.created_at_ms, |result| result.started_at_ms),
            "finishedAtMs": result.map(|result| result.finished_at_ms),
            "evidenceCount": result.map_or(0, |result| result.evidence.len()),
            "acceptanceStatus": result.and_then(|result| result.acceptance.as_ref()).map(|a| a.report.status.as_str()),
            "result": result.map(|result| json!({
                "status": result.terminal.status(),
                "evidence": result.evidence.iter().map(|item| json!({
                    "seq": item.seq, "tool": item.tool, "sha256": item.output_sha256,
                    "argsSha256": item.args_sha256,
                })).collect::<Vec<_>>(),
            })),
        })
    }).collect::<Vec<_>>());
    data
}

fn normalized_file_criterion(criterion: &str) -> Result<(String, Option<&str>), &'static str> {
    let Some((family, rest)) = criterion.split_once(':') else {
        return Ok((criterion.to_owned(), None));
    };
    let rest = rest.trim();
    let lower = rest.to_ascii_lowercase();
    let (path, normalized) = if family.eq_ignore_ascii_case("file") {
        if let Some(index) = lower.rfind(" csv-columns:") {
            (&rest[..index], criterion.to_owned())
        } else if let Some((path, columns)) = rest.rsplit_once(":col=") {
            let columns: Vec<_> = columns.split(',').map(str::trim).collect();
            (
                path,
                format!("file:{path} csv-columns:{}", stringify(&json!(columns))),
            )
        } else if let Some(suffix) = [" exists", " non-empty", " json-valid"]
            .into_iter()
            .find(|suffix| lower.ends_with(suffix))
        {
            (&rest[..rest.len() - suffix.len()], criterion.to_owned())
        } else if lower.ends_with(".json") {
            (rest, format!("file:{rest} json-valid"))
        } else {
            (rest, format!("file:{rest} exists"))
        }
    } else if family.eq_ignore_ascii_case("file_written") {
        (rest, criterion.to_owned())
    } else {
        return Ok((criterion.to_owned(), None));
    };
    let path = path.trim();
    if path.is_empty()
        || path.contains(['\\', ':'])
        || !Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
    {
        return Err("path_outside_workdir");
    }
    Ok((normalized, Some(path)))
}

fn path_within_workdir(root: &Path, path: &str) -> bool {
    let mut current = root.to_owned();
    for part in Path::new(path).components() {
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.is_symlink() => {
                let Ok(target) = current.canonicalize() else {
                    return false;
                };
                if !target.starts_with(root) {
                    return false;
                }
                current = target;
            }
            // 普通文件的存在性和 I/O 错误由验收检查器判定。
            Ok(_) => {}
            Err(_) => break,
        }
    }
    true
}

fn check(header: &WorkHeader, options: &Options<'_>) -> (Value, i32) {
    let mut leaves = Vec::new();
    let mut failures = Vec::new();
    let mut failed = false;
    let mut unchecked = false;
    let mut verified = false;
    let mut issue = |code, detail: &str| failures.push(json!({"code": code, "detail": detail}));
    let terminal = header
        .tip_run()
        .and_then(|run| run.terminal_result().map(|result| (run, result)));
    let blocked = match header.state {
        WorkLifecycle::AwaitingApproval | WorkLifecycle::NeedsManualReconciliation => {
            Some(header.state.as_str())
        }
        _ if terminal.is_some_and(|(_, result)| result.terminal.status() == "suspended") => {
            Some("blocked")
        }
        _ => None,
    };
    if let Some(reason) = blocked {
        issue(
            reason,
            "Work requires approval, reconciliation, or recovery",
        );
    } else if let Some((run, result)) = terminal {
        let proof = verify_work(result);
        verified = proof.verified;
        if proof.mismatches > 0 {
            issue(
                "evidence_digest_mismatch",
                "Recorded evidence failed signature or digest verification",
            );
            failed = true;
        } else if !proof.verified {
            let (code, detail) = if proof.evidence.is_empty() {
                ("no_evidence", "No recorded evidence")
            } else {
                (
                    "evidence_unverifiable",
                    "Recorded evidence does not include the raw data needed for verification",
                )
            };
            issue(code, detail);
            unchecked = true;
        }
        if result.terminal.status() != "success" {
            issue("run_failed", "The latest run did not succeed");
            failed = true;
        }
        let workdir = options
            .workdir
            .or_else(|| {
                result
                    .isolation
                    .as_ref()
                    .map(|isolation| isolation.path.as_str())
            })
            .or(run.request.workdir.as_deref())
            .and_then(|directory| {
                Path::new(directory)
                    .canonicalize()
                    .ok()
                    .filter(|path| path.is_dir())
            });
        let has_unproven_shell = result.evidence.iter().any(|evidence| {
            kiana_session::acceptance::is_shell_tool(&evidence.tool)
                && evidence.host_builtin != Some(true)
        });
        let executions = if verified {
            result
                .evidence
                .iter()
                .filter_map(|evidence| {
                    // The verification above authenticates signed receipts. Both signed and
                    // legacy shell receipts require host built-in execution provenance.
                    if evidence.host_builtin != Some(true)
                        || !kiana_session::acceptance::is_shell_tool(&evidence.tool)
                    {
                        return None;
                    }
                    let status = serde_json::from_value::<ReceiptStatus>(json!(evidence.status))
                        .unwrap_or(ReceiptStatus::Failed);
                    let output_text = evidence
                        .output
                        .as_ref()
                        .and_then(|output| {
                            output
                                .as_str()
                                .map(str::to_owned)
                                .or_else(|| {
                                    output
                                        .get("text")
                                        .and_then(Value::as_str)
                                        .map(str::to_owned)
                                })
                                .or_else(|| {
                                    Some(
                                        output
                                            .get("content")?
                                            .as_array()?
                                            .iter()
                                            .filter_map(|block| {
                                                block.get("text").and_then(Value::as_str)
                                            })
                                            .collect::<Vec<_>>()
                                            .join("\n"),
                                    )
                                })
                        })
                        .unwrap_or_default();
                    Some(ExecutionRecord::record(
                        &evidence.tool,
                        evidence.arguments.clone()?,
                        output_text,
                        status,
                        evidence.seq,
                    ))
                })
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        for criterion in header
            .acceptance_criteria
            .iter()
            .map(|c| c.trim())
            .filter(|c| !c.is_empty())
        {
            let (status, code, detail) = match normalized_file_criterion(criterion) {
                Err(code) => (
                    "unchecked",
                    code,
                    "Expected a relative path within the workdir".to_owned(),
                ),
                Ok((_, Some(_))) if workdir.is_none() => (
                    "unchecked",
                    "workdir_unknown",
                    "Work directory is unavailable".to_owned(),
                ),
                Ok((_, Some(path)))
                    if workdir
                        .as_ref()
                        .is_some_and(|root| !path_within_workdir(root, path)) =>
                {
                    (
                        "unchecked",
                        "path_outside_workdir",
                        "A symlink in the file path escapes the workdir or cannot be resolved"
                            .to_owned(),
                    )
                }
                Ok((normalized, _)) => {
                    let context =
                        AcceptanceContext::new(workdir.clone().unwrap_or_default(), &executions);
                    let report = evaluate_acceptance(&[normalized], &context);
                    let leaf = &report.leaves[0];
                    if leaf.holds {
                        ("holds", "ok", leaf.detail.clone())
                    } else if leaf.checked {
                        let code = if leaf.detail.starts_with("file does not exist:") {
                            "file_missing"
                        } else {
                            "criterion_failed"
                        };
                        ("failed", code, leaf.detail.clone())
                    } else {
                        let (code, detail) = if leaf.detail.starts_with("path is outside")
                            || leaf.detail.starts_with("refusing to follow symlink")
                        {
                            ("path_outside_workdir", leaf.detail.clone())
                        } else if criterion.starts_with("tests_passed:") && has_unproven_shell {
                            (
                                "criterion_unverifiable",
                                "Recorded shell receipt lacks host built-in execution provenance"
                                    .to_owned(),
                            )
                        } else {
                            ("criterion_unverifiable", leaf.detail.clone())
                        };
                        ("unchecked", code, detail)
                    }
                }
            };
            failed |= status == "failed";
            unchecked |= status == "unchecked";
            if status != "holds" {
                issue(code, &detail);
            }
            leaves.push(
                json!({"criterion": criterion, "status": status, "code": code, "detail": detail}),
            );
        }
        if leaves.is_empty() {
            issue("no_criteria", "No acceptance criteria were recorded");
            unchecked = true;
        }
    } else {
        issue(
            "not_terminal",
            "Work has no terminal result for its latest run",
        );
        unchecked = true;
    }
    let (code, status) = if blocked.is_some() {
        (2, "blocked")
    } else if failed {
        (1, "fail")
    } else if unchecked {
        (2, "unverifiable")
    } else {
        (0, "pass")
    };
    let mut data = summary(header);
    data["schemaVersion"] = json!(1);
    data["ok"] = json!(code == 0);
    data["status"] = json!(status);
    data["exitCode"] = json!(code);
    data["failures"] = json!(failures);
    data["acceptance"] = json!(leaves);
    data["verification"] = json!({"verified": verified});
    (data, code)
}

pub(crate) fn path_label(path: &Path) -> String {
    let base = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("path");
    format!("{base}+{}", sha256_hex(path.as_os_str().as_encoded_bytes()))
}

fn sanitize(value: &mut Value) {
    let secrets: Vec<_> = std::env::vars_os()
        .filter_map(|(key, value)| {
            let key = key.to_string_lossy().to_ascii_uppercase();
            (key.ends_with("_KEY")
                || key.ends_with("_TOKEN")
                || key.ends_with("_PASSWORD")
                || key.ends_with("_SECRET"))
            .then(|| value.into_string().ok())
            .flatten()
        })
        .collect();
    let secrets: Vec<_> = secrets
        .iter()
        .map(String::as_str)
        .filter(|value| value.len() >= 8)
        .collect();
    sanitize_display(value, &secrets);
}

async fn execute(options: &Options<'_>) -> Result<(Value, i32), CliError> {
    let cwd = std::env::current_dir().map_err(|error| (1, error.to_string()))?;
    let agent = get_agent_dir();
    let settings = SettingsManager::create_with_policy_and_options(
        &cwd.to_string_lossy(),
        &agent.to_string_lossy(),
        SettingsLoadPolicy {
            read_only: true,
            ..Default::default()
        },
        SettingsManagerCreateOptions {
            project_trusted: Some(false),
        },
    );
    let config = settings.resolved();
    let configured = config.value().get("continuity");
    let continuity = if configured.is_some() {
        ContinuityOptions::from_settings(configured).filter(|_| {
            std::env::var("KIANA_CONTINUITY_WORK").map_or(true, |value| {
                matches!(
                    value.trim().to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes" | "on"
                )
            })
        })
    } else {
        ContinuityOptions::from_env().or_else(|| {
            let state_dir = std::env::var_os("KIANA_CONTINUITY_DIR")
                .filter(|dir| !dir.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| agent.join("continuity"));
            (std::env::var_os("KIANA_CONTINUITY").is_none()
                && std::env::var_os("KIANA_CONTINUITY_WORK").is_none()
                && (state_dir.join("work").is_dir()
                    || std::env::var_os("KIANA_CONTINUITY_DIR").is_some()))
            .then(|| ContinuityOptions::new(state_dir))
        })
    };
    let root = continuity
        .filter(|options| options.work)
        .ok_or_else(|| storage("Continuity work storage is disabled"))?
        .state_dir
        .join("work");
    let session_dir = settings.get_session_dir();
    let sessions = sessions(options, &root, &agent, &cwd, session_dir.as_deref())?;
    if options.all {
        let mut listed = Vec::new();
        let mut skipped = Vec::new();
        for session in &sessions {
            match headers(&root, session).await {
                Ok(headers) => listed.push(json!({"sessionId": session.id, "works": summaries(headers, options.state)})),
                Err((code, _)) => skipped.push(json!({"sessionId": session.id, "reason": if code == 3 { "live" } else { "corrupt" }})),
            }
        }
        return Ok((
            json!({"schemaVersion": 1, "sessions": listed, "skipped": skipped}),
            0,
        ));
    }
    let Some(session) = sessions.first() else {
        if options.command == "list" {
            return Ok((json!({"schemaVersion": 1, "works": []}), 0));
        }
        return Err((4, "Session not found; use kiana sessions list".to_owned()));
    };
    let headers = headers(&root, session).await?;
    if options.command == "list" {
        return Ok((
            json!({"schemaVersion": 1, "works": summaries(headers, options.state)}),
            0,
        ));
    }
    let id = options.id.unwrap_or_default();
    let header = headers
        .iter()
        .find(|header| header.work_uid == id || id.parse::<i64>() == Ok(header.work_id.0))
        .ok_or_else(|| (4, "Work not found".to_owned()))?;
    match options.command {
        "show" => Ok((show(header), 0)),
        "check" => Ok(check(header, options)),
        "audit" => {
            let store = DurableWorkStore::new(&root);
            let raw = export_work_audit(
                &store,
                &session.id,
                &header.work_uid,
                session.transcript.as_deref(),
            )
            .await
            .map_err(|error| match error {
                WorkOpsError::NotFound(message) => (4, message),
                WorkOpsError::Live => (3, "Session is owned by a live process".to_owned()),
                WorkOpsError::Unavailable(message) => (6, message),
            })?;
            if let Some(path) = options.out {
                let bytes = format!("{raw}\n");
                write_audit_bundle_atomic(Path::new(path), &bytes, options.force).map_err(
                    |error| {
                        let code = match error.kind() {
                            io::ErrorKind::AlreadyExists | io::ErrorKind::InvalidInput => 5,
                            _ => 6,
                        };
                        (code, format!("Could not write audit bundle: {error}"))
                    },
                )?;
            }
            let bundle: Value = serde_json::from_str(&raw).map_err(storage)?;
            Ok((bundle, 0))
        }
        _ => unreachable!(),
    }
}

fn summaries(headers: Vec<WorkHeader>, state: Option<WorkLifecycle>) -> Vec<Value> {
    headers
        .iter()
        .filter(|header| state.is_none_or(|state| header.state == state))
        .map(summary)
        .collect()
}

pub(crate) async fn run(args: &[String], output: &Output) -> i32 {
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "--help" | "-h"))
    {
        output.write_line_stdout(HELP);
        return 0;
    }
    let options = match parse(args) {
        Ok(options) => options,
        Err((code, error)) => {
            output.write_line_stderr(&format!("Error: {error}\n{HELP}"));
            return code;
        }
    };
    match execute(&options).await {
        Ok((mut value, code)) => {
            if options.command != "audit" {
                sanitize(&mut value);
            }
            if options.command == "audit" && (options.json || options.out.is_none()) {
                output.write_line_stdout(&canonical_lexical_json(&value));
            } else if options.json || options.ci {
                output.write_line_stdout(&stringify(&value));
            } else if options.command == "audit" {
                output.write_line_stdout(&format!(
                    "Audit bundle written (SHA-256 {})",
                    value["digest"].as_str().unwrap_or_default()
                ));
            } else if let Some(works) = value["works"].as_array() {
                if works.is_empty() {
                    output.write_line_stdout("No work records.");
                }
                for work in works {
                    let objective: String = work["objective"]
                        .as_str()
                        .unwrap_or_default()
                        .chars()
                        .take(100)
                        .collect();
                    output.write_line_stdout(&format!(
                        "{}  {}  {objective}",
                        work["workId"],
                        work["state"].as_str().unwrap_or_default()
                    ));
                }
            } else if options.command == "show" {
                output.write_line_stdout(&format!(
                    "Work {} ({})",
                    value["workId"],
                    value["state"].as_str().unwrap_or_default()
                ));
                output.write_line_stdout(value["objective"].as_str().unwrap_or_default());
                for run in value["runs"].as_array().into_iter().flatten() {
                    let id = run["runId"].as_str().unwrap_or_default();
                    let status = run["result"]["status"].as_str().unwrap_or("running");
                    output.write_line_stdout(&format!("  Run {id}: {status}"));
                }
            } else if options.command == "check" {
                output.write_line_stdout(&format!(
                    "Work {}: {}",
                    value["workId"],
                    value["status"].as_str().unwrap_or_default()
                ));
                for failure in value["failures"].as_array().into_iter().flatten() {
                    output.write_line_stdout(failure["detail"].as_str().unwrap_or_default());
                }
            } else {
                output.write_line_stdout(&stringify_pretty(&value, 2));
            }
            code
        }
        Err((code, error)) => {
            if options.ci {
                let reason = match code {
                    3 => "busy",
                    4 => "not_found",
                    5 => "invalid_args",
                    6 => "storage_unavailable",
                    _ => "runtime_error",
                };
                let detail = if code == 6 {
                    "Work ledger is corrupt, disabled, or unavailable"
                } else {
                    &error
                };
                let mut report = json!({"schemaVersion": 1, "ok": false, "status": reason, "exitCode": code, "failures": [{"code": reason, "detail": detail}]});
                sanitize(&mut report);
                output.write_line_stdout(&stringify(&report));
            } else {
                output.write_line_stderr(&format!("Error: {error}"));
            }
            code
        }
    }
}
