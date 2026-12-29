//! 本机项目登记和派工。账本查询、检查与审计继续使用只读路径。

pub(crate) mod auto;
pub(crate) mod batch;
mod current;
pub(crate) mod portfolio;
mod schedule_history;

use crate::sessions_cli::headers::{belongs_to, open_regular, read_header};
use crate::sessions_cli::legacy_work::{self, LEGACY_CONFLICT};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use kiana_config::settings::load_policy::SettingsLoadPolicy;
use kiana_config::settings::{SettingsManager, SettingsManagerCreateOptions};
use kiana_core::config::get_agent_dir;
use kiana_json::js_object::{stringify, stringify_pretty};
use kiana_session::continuity::ContinuityOptions;
use kiana_session::subagent::result::sha256_hex;
use kiana_session::subagent::work_store::{DurableWorkStore, WorkHeader, WorkLifecycle};
use kiana_session::work_engine::WorkEngineRecord;
use kiana_session::work_ops::{
    WorkOpsError, canonical_lexical_json, export_work_audit, verify_work_record,
    write_audit_bundle_atomic,
};
use kiana_session_core::session_manager::get_default_session_dir_path;
use kiana_session_core::work_protocol::sanitize::sanitize_display;
use serde_json::{Value, json};

use crate::cli::setup::Output;
const HELP: &str = "Usage: kiana work [command]

  work (without a command)        Open the independent Personal PM desk
  --classic                       Open the Personal PM in the Kiana conversation view
  pm --help                       Account PM messages, device selection and approvals
  --web                           Open the same local desk in a browser
  desk [--web] [options]         Open your Personal PM in a terminal or local browser
  --web --personal-settings       Manage personal facts, agenda and preferences
  --web --device-handoffs         Allow reviewed offers via the configured account channel
  --project-dir <dir>            Review F6 handoffs, questions and replies in 1–4 registered directories
  --web --project-dir <dir>       Allow the browser to review handoffs in those directories
  --source-dir <dir>             Verify an upstream checkout only (desk, take, run or decision reply)
  home [--json]
  team [list | --json | show <run>]        View your teams, active tasks and artifacts
  team skills [name] | brief [team | run [step]]  Read PM skills or current owners and blockers
  team flat <name> <goal> --member <owner> <output> <check> [--member ...] [--lead <owner>]
  team flat --stdin                        Save a reviewed, piped team proposal without running it
  team templates | new <product|editorial|personal> [name]
  team delivery <alias> <goal> --accept <criterion> [--name <name>] [--write] [--bash]
  team export <team> | import '<template JSON>' [name]  Reuse roles and document flows
  team run <team> <flow> [goal] | apply '<JSON>'    Queue for your Work desk
  link <alias> | unlink <alias>  Register or remove this project
  charter <alias> [--json]       Inspect the project's ongoing goal and boundaries
  charter <alias> --revision <n> --goal <goal> [--constraint <rule>] [--must-not <rule>] [--protect <path>]
  charter <alias> --revision <n> --clear
  schedule-history <root> <job-id> <start> <end>  Compare a past UTC interval (ISO 8601)
  schedule-policy <root> <job-id> [version skip|once [reason]]  Review or set grid recovery
  portfolio [<alias-or-handoff>] [--json]  Review local handoffs and receipts
  report <alias> [--json]        Compare this checkout with prior accepted versions
  dispatch <alias> <objective> --accept <criterion> [--accept ...] [--after <handoff-id> ...]
  cancel <handoff-id>            Cancel a queued handoff
  reconcile <handoff-id>         Refresh the receipt without running the task
  result <handoff-id>            Read the accepted worker's local reply as JSON
  decision <handoff-id>          Show a project-local planning question as JSON
  decision <handoff-id> --reply-stdin <key>   Resume planning with a one-line answer
  take <handoff-id>              Run a reviewed brief in this project
  auto --goal <goal> --project <dir> --max-cost <usd> --max-time <duration> --unattended  Plan, dispatch, review and report a whole batch unattended
  run [--preview] [--json] [--source-dir <dir>] <handoff-id> <directory> [<handoff-id> <directory> ...]
                                 Run 1–4 reviewed handoffs in dependency order
  list [--session <path-or-id> | --all] [--state <state>] [--json]
  show <id-or-uid> [--session <path-or-id>] [--json]
  check <id-or-uid> [--session <path-or-id>] [--workdir <path>] [--json | --ci]
  audit <id-or-uid> [--session <path-or-id>] [--stdout | --out <path>] [--force] [--json]
  export <runId> [--out <path>]  Export a redacted canonical work run receipt
  export --verify <path>         Verify a work run receipt's digest, structure and totals";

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
    if !matches!(
        command.as_str(),
        "home" | "list" | "show" | "check" | "audit"
    ) {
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
            "--session" if command != "home" => options.session = Some(value()?),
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
            id if matches!(command.as_str(), "show" | "check" | "audit")
                && !id.is_empty()
                && !id.starts_with('-')
                && options.id.is_none() =>
            {
                options.id = Some(id);
            }
            _ => return Err(usage(format!("Unexpected argument: {arg}"))),
        }
    }
    if !matches!(command.as_str(), "list" | "home") && options.id.is_none() {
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
    header: Value,
}

impl Session {
    fn belongs_to(&self, cwd: &Path) -> bool {
        belongs_to(&self.header, cwd)
    }

    fn work_root(&self, root: &Path) -> PathBuf {
        kiana_session::continuity::work_root_for_header(root, &self.header)
    }
}

fn directory_entries(path: &Path) -> io::Result<Vec<fs::DirEntry>> {
    match fs::read_dir(path) {
        Ok(entries) => entries.collect(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

fn transcript_session(path: &Path) -> io::Result<Session> {
    let header = read_header(path)?;
    let id = header["id"]
        .as_str()
        .filter(|id| !id.is_empty() && header["type"] == "session")
        .ok_or_else(|| io::Error::other("Invalid session header"))?;
    Ok(Session {
        id: id.to_owned(),
        transcript: Some(path.to_owned()),
        header,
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
    let custom = session_dir.filter(|s| !s.is_empty()).map(PathBuf::from);
    let mut files = session_files(custom.as_deref().unwrap_or(&project))?;
    // The PM transcript lives beside the Host event journal, which is never
    // a session. Include only the workspace's single regular transcript.
    let homes = kiana_session::workspace_home::root(agent, custom.as_deref());
    let home = kiana_session::workspace_home::directory(&homes, cwd)?;
    let path = home.join("session.jsonl");
    if path.symlink_metadata().is_ok_and(|entry| entry.is_file()) {
        files.push(path);
        files.sort_by_cached_key(|path| {
            std::cmp::Reverse(fs::metadata(path).and_then(|m| m.modified()).ok())
        });
    }
    if global {
        for entry in directory_entries(&homes)? {
            if entry.path() != home && entry.file_type()?.is_dir() {
                let path = entry.path().join("session.jsonl");
                if path.symlink_metadata().is_ok_and(|entry| entry.is_file()) {
                    files.push(path);
                }
            }
        }
    }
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
        .filter(|session| global || session.belongs_to(cwd))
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
        let local = found
            .iter()
            .position(|s| s.id == target && s.belongs_to(cwd));
        if let Some(index) = local {
            return Ok(vec![found.swap_remove(index)]);
        }
        let mut exact = found.iter().enumerate().filter(|(_, s)| s.id == target);
        if let Some((index, _)) = exact.next() {
            if exact.next().is_some() {
                return Err(usage(
                    "Session ID is ambiguous across projects. Specify a transcript path.",
                ));
            }
            return Ok(vec![found.swap_remove(index)]);
        }
        if root.join(ledger_name(target)).is_dir() {
            return Ok(vec![Session {
                id: target.to_owned(),
                transcript: None,
                header: Value::Null,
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
                    header: Value::Null,
                });
            }
        }
    }
    if options.all {
        let unique: BTreeMap<_, _> = found
            .into_iter()
            .rev()
            .map(|s| ((s.id.clone(), s.work_root(root)), s))
            .collect();
        return Ok(unique.into_values().collect());
    }
    if let Some(target) = options.session {
        let mut matches = found.into_iter().filter(|s| s.id.starts_with(target));
        let first = matches
            .next()
            .ok_or_else(|| (4, "Session not found; use kiana sessions list".to_owned()))?;
        if matches.any(|session| {
            session.id != first.id || session.work_root(root) != first.work_root(root)
        }) {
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

async fn records(root: &Path, session: &Session) -> Result<Vec<WorkEngineRecord>, CliError> {
    let name = ledger_name(&session.id);
    let source = session.work_root(root).join(&name);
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
    WorkEngineRecord::read_all(&DurableWorkStore::new(&scratch.0), &session.id)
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

fn check(
    record: &WorkEngineRecord,
    options: &Options<'_>,
    cwd: &Path,
    agent_dir: &Path,
) -> (Value, i32) {
    let report = verify_work_record(record, options.workdir.map(Path::new), Some(cwd), agent_dir);
    let mut data = current::summarize(record);
    data["schemaVersion"] = json!(report.schema_version);
    data["ok"] = json!(report.ok);
    data["status"] = json!(report.status);
    data["exitCode"] = json!(report.exit_code);
    data["failures"] = json!(report.failures);
    data["acceptance"] = json!(report.criteria);
    data["verification"] = json!({
        "verified": report.evidence.is_some_and(|proof| proof.verified)
    });
    (data, i32::from(report.exit_code))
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

async fn execute(
    options: &Options<'_>,
    settings_policy: SettingsLoadPolicy,
) -> Result<(Value, i32), CliError> {
    let cwd = std::env::current_dir().map_err(|error| (1, error.to_string()))?;
    let agent = get_agent_dir();
    let settings = SettingsManager::create_with_policy_and_options(
        &cwd.to_string_lossy(),
        &agent.to_string_lossy(),
        SettingsLoadPolicy {
            read_only: true,
            ..settings_policy
        },
        SettingsManagerCreateOptions {
            project_trusted: Some(false),
        },
    );
    let config = settings.resolved();
    if options.command == "home" {
        let session_dir = crate::app::resolve_session_dir(None, &settings);
        let root =
            kiana_session::workspace_home::root(&agent, session_dir.as_deref().map(Path::new));
        let identity = kiana_session::personal_home::load(&root).map_err(storage)?;
        return Ok((
            json!({
                "schemaVersion": 1,
                "ready": identity.is_some(),
                "profileId": identity.as_ref().map(|profile| &profile.profile_id),
                "createdAtMs": identity.as_ref().map(|profile| profile.created_at_ms),
                "preferences": identity.as_ref().map(|profile| &profile.preferences),
                "scope": "local_profile",
                "projectTranscripts": "excluded",
            }),
            0,
        ));
    }
    let configured = config.value().get("continuity");
    let continuity = if configured.is_some() {
        ContinuityOptions::from_settings(configured).map(ContinuityOptions::with_env_overrides)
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
    let session_dir = crate::app::resolve_session_dir(None, &settings);
    let sessions = sessions(options, &root, &agent, &cwd, session_dir.as_deref())?;
    let ambiguous = legacy_work::ambiguous_owners(
        &agent,
        session_dir.as_deref().map(Path::new),
        sessions
            .iter()
            .map(|s| (s.id.as_str(), &s.header, s.transcript.as_deref())),
    )
    .map_err(storage)?;
    let conflict =
        |s: &Session| s.header.get("workStorageId").is_none() && ambiguous.contains(&s.id);
    if options.all {
        let mut listed = Vec::new();
        let mut skipped = Vec::new();
        for session in &sessions {
            if conflict(session) {
                skipped.push(json!({"sessionId": session.id, "reason": "ambiguous_legacy_owner"}));
                continue;
            }
            match records(&root, session).await {
                Ok(records) => listed.push(json!({"sessionId": session.id, "works": summaries(&records, options.state)})),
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
    if conflict(session) {
        return Err(storage(LEGACY_CONFLICT));
    }
    let records = records(&root, session).await?;
    if options.command == "list" {
        return Ok((
            json!({"schemaVersion": 1, "works": summaries(&records, options.state)}),
            0,
        ));
    }
    let id = options.id.unwrap_or_default();
    let record = records
        .iter()
        .find(|record| record.uid.0 == id)
        .or_else(|| {
            let numeric = id.parse::<i64>().ok()?;
            records.iter().find(|record| {
                record
                    .legacy
                    .as_ref()
                    .is_some_and(|work| work.work_id.0 == numeric)
            })
        })
        .ok_or_else(|| (4, "Work not found".to_owned()))?;
    match options.command {
        "show" => Ok((current::show_record(record), 0)),
        "check" => Ok(check(record, options, &cwd, &agent)),
        "audit" => {
            let store = DurableWorkStore::new(session.work_root(&root));
            let raw = export_work_audit(
                &store,
                &session.id,
                &record.uid.0,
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

fn summaries(records: &[WorkEngineRecord], state: Option<WorkLifecycle>) -> Vec<Value> {
    records
        .iter()
        .filter(|record| state.is_none_or(|state| current::state(record) == state.as_str()))
        .map(current::summarize)
        .collect()
}

fn display_id(value: &Value) -> String {
    value["workId"].as_i64().map_or_else(
        || value["workUid"].as_str().unwrap_or_default().to_owned(),
        |id| id.to_string(),
    )
}

pub(crate) async fn run(args: &[String], policy: SettingsLoadPolicy, output: &Output) -> i32 {
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "--help" | "-h"))
    {
        output.write_line_stdout(HELP);
        return 0;
    }
    if args.first().is_some_and(|command| command == "run") {
        return batch::run(&args[1..], policy, output).await;
    }
    if let Some(code) = portfolio::dispatch(args, policy, output).await {
        return code;
    }
    let options = match parse(args) {
        Ok(options) => options,
        Err((code, error)) => {
            output.write_line_stderr(&format!("Error: {error}\n{HELP}"));
            return code;
        }
    };
    match execute(&options, policy).await {
        Ok((mut value, code)) => {
            if options.command != "audit" {
                sanitize(&mut value);
            }
            if options.command == "audit" && (options.json || options.out.is_none()) {
                output.write_line_stdout(&canonical_lexical_json(&value));
            } else if options.json || options.ci {
                output.write_line_stdout(&stringify(&value));
            } else if options.command == "home" {
                output.write_line_stdout(&match value["profileId"].as_str() {
                    Some(id) => format!("Personal PM · 本机档案 {id} · 各项目独立保存会话"),
                    None => {
                        "本机尚未建立 Personal PM 档案。通过 kiana work 打开个人工作台。".to_owned()
                    }
                });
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
                        display_id(work),
                        work["state"].as_str().unwrap_or_default()
                    ));
                }
            } else if options.command == "show" {
                output.write_line_stdout(&format!(
                    "Work {} ({})",
                    display_id(&value),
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
                    display_id(&value),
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
                let detail = if code == 6 && !error.ends_with(LEGACY_CONFLICT) {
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
