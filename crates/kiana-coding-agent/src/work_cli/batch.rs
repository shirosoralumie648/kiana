//! Each child opens an ordinary Work session with its own project trust,
//! writer lease and tool policy. Never forward a desk prompt, project output
//! or a model-provided path between sessions. A project may recheck only the
//! directly required source directories selected by the host for this launch.

use super::*;
use kiana_config::atomic_file::{AtomicWriteMode, write_atomic};
use kiana_config::trust::manager::{ProjectTrustStore, has_trust_requiring_project_resources};
use kiana_core::config::{ENV_AGENT_DIR, ENV_SESSION_DIR, offline_override_enabled};
use kiana_session::personal_home::portfolio::{BatchStep, inspect, review_batch};
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

mod browser;
pub(crate) mod card;
pub(crate) use browser::BrowserProjects;
mod locations;
use locations::Locations;

pub(crate) const UPSTREAM_STATUS: i32 = 3;

struct Job<'a> {
    id: &'a str,
    path: PathBuf,
    sources: Vec<PathBuf>,
    step: BatchStep,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Preview,
    Finished,
    Check,
    CheckUpstream,
    Blocked,
}

pub(super) async fn run(args: &[String], policy: SettingsLoadPolicy, output: &Output) -> i32 {
    match execute(args, policy).await {
        Ok((report, code)) => {
            output.write_line_stdout(&report);
            code
        }
        Err(error) => {
            output.write_line_stderr(&format!("Error: {error}"));
            2
        }
    }
}

async fn execute(mut args: &[String], policy: SettingsLoadPolicy) -> Result<(String, i32), String> {
    let mut preview = false;
    let mut json = false;
    let mut sources = Vec::new();
    while let Some((arg, tail)) = args.split_first() {
        match arg.as_str() {
            "--preview" => preview = true,
            "--json" => json = true,
            "--source-dir" => {
                let (directory, rest) = tail
                    .split_first()
                    .filter(|(s, _)| !s.is_empty() && !s.starts_with('-') && sources.len() < 8)
                    .ok_or("Use --source-dir <registered-directory> up to eight times.")?;
                sources.push(directory.to_owned());
                args = rest;
                continue;
            }
            _ => break,
        }
        args = tail;
    }
    if !matches!(args.len(), 2 | 4 | 6 | 8) {
        return Err(
            "Use kiana work run [--preview] [--json] [--source-dir <dir>] <handoff-id> <directory> ... (1–4 jobs)."
                .into(),
        );
    }
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let (agent, custom) = super::portfolio::profile(policy);
    let agent = cwd.join(agent);
    let custom = custom.map(|dir| cwd.join(dir));
    let root = kiana_session::workspace_home::root(&agent, custom.as_deref());
    let requested = args
        .as_chunks::<2>()
        .0
        .iter()
        .map(|[id, dir]| (id.as_str(), Path::new(dir)))
        .collect::<Vec<_>>();
    let steps = review_batch(&root, &requested)?;
    let mut locations = Locations::new(&root, &sources)?;
    for (_, dir) in &requested {
        locations.register(&root, dir, true)?;
    }
    let jobs = requested
        .into_iter()
        .zip(steps)
        .map(|((id, cwd), step)| {
            let path = cwd
                .canonicalize()
                .map_err(|_| "Project directory unavailable.")?;
            let sources = locations.select(&root, &step.source_projects)?;
            Ok(Job {
                id,
                path,
                step,
                sources,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let results = run_reviewed(
        &jobs,
        &agent,
        custom.as_deref(),
        policy.skip_user_project_local,
        preview,
        false,
        &root,
    )
    .await?;
    let snapshot = inspect(&root)?;
    Ok(report(&jobs, results, &snapshot, preview, json))
}

#[allow(clippy::too_many_arguments)]
async fn run_reviewed(
    jobs: &[Job<'_>],
    agent: &Path,
    custom: Option<&Path>,
    no_config: bool,
    preview: bool,
    desk: bool,
    root: &Path,
) -> Result<Vec<Outcome>, String> {
    let mut results = vec![Outcome::Preview; jobs.len()];
    if !preview {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        for wave in 1..=jobs.len() {
            let mut running = Vec::new();
            for (i, job) in jobs
                .iter()
                .enumerate()
                .filter(|(_, job)| job.step.wave == wave)
            {
                if job
                    .step
                    .predecessors
                    .iter()
                    .any(|&prior| results[prior] != Outcome::Finished)
                {
                    results[i] = Outcome::Blocked;
                } else {
                    running.push((i, job));
                }
            }
            // No portfolio lock across a subprocess wait. Each child rechecks
            // binding, acceptance and claim state after acquiring its own lease.
            let futures = running
                .iter()
                .map(|(_, job)| take(job, &exe, agent, custom, no_config, desk, root));
            let outcomes = futures::future::join_all(futures).await;
            for ((i, _), outcome) in running.into_iter().zip(outcomes) {
                results[i] = outcome;
            }
        }
    }
    Ok(results)
}

#[expect(
    clippy::disallowed_methods,
    reason = "批量项目子进程需保留工作目录、环境透传与信号/退出码语义"
)]
pub(crate) fn project_process(
    path: &Path,
    exe: &Path,
    agent: &Path,
    custom: Option<&Path>,
    no_config: bool,
    offline: bool,
) -> tokio::process::Command {
    let mut child = tokio::process::Command::new(exe);
    child
        .current_dir(path)
        .env(ENV_AGENT_DIR, agent)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(dir) = custom {
        child.env(ENV_SESSION_DIR, dir);
    }
    if no_config {
        child.arg("--no-config");
    }
    if offline || offline_override_enabled() {
        child.arg("--offline");
    }
    child
}

/// 每次派活都重新读取项目当前设置里的默认渠道和模型，改了设置不用重启
/// 执行者，下一张单就用新模型。读不到或没设置时不传，交给子进程按原逻辑解析。
fn default_model_args(job: &Job<'_>, agent: &Path, no_config: bool) -> Vec<String> {
    let (Some(cwd), Some(agent)) = (job.path.to_str(), agent.to_str()) else {
        return Vec::new();
    };
    let trusted = !has_trust_requiring_project_resources(cwd)
        || matches!(ProjectTrustStore::new(agent).get(cwd), Ok(Some(true)));
    let settings = SettingsManager::create_with_policy_and_options(
        cwd,
        agent,
        SettingsLoadPolicy {
            read_only: true,
            skip_user_project_local: no_config,
        },
        SettingsManagerCreateOptions {
            project_trusted: Some(trusted),
        },
    );
    let provider = settings.get_default_provider();
    let model = settings.get_default_model();
    match (
        provider.as_deref().map(str::trim).filter(|s| !s.is_empty()),
        model.as_deref().map(str::trim).filter(|s| !s.is_empty()),
    ) {
        (Some(provider), Some(model)) => vec![
            "--provider".to_owned(),
            provider.to_owned(),
            "--model".to_owned(),
            model.to_owned(),
        ],
        _ => Vec::new(),
    }
}

fn take_process(
    job: &Job<'_>,
    exe: &Path,
    agent: &Path,
    custom: Option<&Path>,
    no_config: bool,
    model: Option<&kiana_server::daemon::DispatchModel>,
) -> tokio::process::Command {
    let mut child = project_process(&job.path, exe, agent, custom, no_config, false);
    child.args(["work", "take", job.id, "--pm-expect", &job.step.review_key]);
    let model_args = model.map_or_else(
        || default_model_args(job, agent, no_config),
        |model| {
            vec![
                "--provider".into(),
                model.provider.clone(),
                "--model".into(),
                model.id.clone(),
            ]
        },
    );
    for arg in model_args {
        child.arg(arg);
    }
    for source in &job.sources {
        child.arg("--source-dir").arg(source);
    }
    child
}

/// What a logged child wrote and how it ended. Kept apart from the receipt:
/// process output is diagnostic and never a verdict.
pub(crate) struct RunResult {
    pub(crate) success: bool,
    pub(crate) code: Option<i32>,
    pub(crate) stderr: String,
    pub(crate) timed_out: bool,
    pub(crate) elapsed_ms: u64,
}

async fn pump<R: AsyncRead + Unpin>(
    mut reader: R,
    mut log: tokio::fs::File,
    forward: Option<Output>,
    mut sink: Option<&mut Vec<u8>>,
) -> io::Result<()> {
    let mut chunk = [0u8; 4096];
    loop {
        let read = reader.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        log.write_all(&chunk[..read]).await?;
        log.flush().await?;
        if let Some(sink) = sink.as_mut() {
            sink.extend_from_slice(&chunk[..read]);
        }
        if let Some(output) = &forward {
            output.write_stderr(&String::from_utf8_lossy(&chunk[..read]));
        }
    }
    Ok(())
}

/// Run a project child while capturing both streams into one log file. The
/// caller may forward the output live and bound the run with a timeout.
pub(crate) async fn run_logged(
    mut command: tokio::process::Command,
    log_path: &Path,
    forward: Option<&Output>,
    timeout: Option<Duration>,
    pid_file: Option<&Path>,
) -> io::Result<RunResult> {
    if let Some(parent) = log_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)?;
    let log_err = log.try_clone()?;
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(unix)]
    command.process_group(0);
    let started = Instant::now();
    let mut child = command.spawn()?;
    if let Some(path) = pid_file {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        write_atomic(
            path,
            child.id().unwrap_or_default().to_string().as_bytes(),
            AtomicWriteMode::Private,
        )?;
    }
    let mut err = Vec::new();
    let (stdout_pipe, stderr_pipe) = (child.stdout.take(), child.stderr.take());
    let wait = async {
        match timeout {
            Some(limit) => match tokio::time::timeout(limit, child.wait()).await {
                Ok(status) => Ok::<_, io::Error>((status?, false)),
                Err(_) => {
                    kill_group(&mut child)?;
                    Ok((child.wait().await?, true))
                }
            },
            None => Ok((child.wait().await?, false)),
        }
    };
    let out_log = tokio::fs::File::from_std(log);
    let err_log = tokio::fs::File::from_std(log_err);
    let out_pump = async {
        match stdout_pipe {
            Some(pipe) => pump(pipe, out_log, forward.cloned(), None).await,
            None => Ok(()),
        }
    };
    let err_pump = async {
        match stderr_pipe {
            Some(pipe) => pump(pipe, err_log, forward.cloned(), Some(&mut err)).await,
            None => Ok(()),
        }
    };
    let joined = async move { tokio::join!(out_pump, err_pump, wait) };
    let (_, _, waited) = match timeout {
        Some(limit) => {
            match tokio::time::timeout(limit.saturating_add(Duration::from_secs(2)), joined).await {
                Ok(done) => done,
                Err(_) => {
                    if let Some(path) = pid_file {
                        remove_pid_file(path)?;
                    }
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "child output pipes stayed open after the timeout",
                    ));
                }
            }
        }
        None => joined.await,
    };
    if let Some(path) = pid_file {
        remove_pid_file(path)?;
    }
    let (status, timed_out) = waited?;
    Ok(RunResult {
        success: status.success(),
        code: status.code(),
        stderr: String::from_utf8_lossy(&err).into_owned(),
        timed_out,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

fn remove_pid_file(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn kill_group(child: &mut tokio::process::Child) -> io::Result<()> {
    #[cfg(unix)]
    if let Some(group) = child
        .id()
        .and_then(|id| i32::try_from(id).ok())
        .filter(|id| *id > 1)
    {
        // SAFETY: The unreaped child leads the process group created at spawn.
        unsafe { libc::killpg(group, libc::SIGKILL) };
    }
    child.start_kill()
}

/// Send a detached child's streams to a project-local log. Falls back to
/// discarding output if the log cannot be opened.
pub(crate) fn redirect_log(
    command: &mut tokio::process::Command,
    root: &Path,
    id: &str,
) -> Option<PathBuf> {
    let path = root.join("logs").join(format!("take-{id}.log"));
    let opened = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| {
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
        });
    match opened {
        Ok(file) => match file.try_clone() {
            Ok(copy) => {
                command.stdout(Stdio::from(file)).stderr(Stdio::from(copy));
                Some(path)
            }
            Err(_) => {
                command.stdout(Stdio::null()).stderr(Stdio::null());
                None
            }
        },
        Err(_) => {
            command.stdout(Stdio::null()).stderr(Stdio::null());
            None
        }
    }
}

/// Only an already confirmed desk action may outlive the viewing client.
/// A preview or read still dies with its owner, as does a cancelled CLI run.
fn detach(child: &mut tokio::process::Command) {
    child.kill_on_drop(false);
    #[cfg(unix)]
    child.process_group(0);
}

async fn take(
    job: &Job<'_>,
    exe: &Path,
    agent: &Path,
    custom: Option<&Path>,
    no_config: bool,
    desk: bool,
    root: &Path,
) -> Outcome {
    let mut child = take_process(job, exe, agent, custom, no_config, None);
    if desk {
        detach(&mut child);
    }
    let _ = redirect_log(&mut child, root, job.id);
    match child.status().await {
        Ok(status) if status.success() => Outcome::Finished,
        Ok(status) if status.code() == Some(UPSTREAM_STATUS) => Outcome::CheckUpstream,
        _ => Outcome::Check,
    }
}

fn report(
    jobs: &[Job<'_>],
    results: Vec<Outcome>,
    snapshot: &Value,
    preview: bool,
    json: bool,
) -> (String, i32) {
    let mut ok = true;
    let mut rows = Vec::new();
    let mut lines = Vec::new();
    for (job, outcome) in jobs.iter().zip(results) {
        let row = snapshot["tickets"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|t| t["id"] == job.id);
        let state = row.and_then(|t| t["state"].as_str()).unwrap_or("unknown");
        let outdated = row.is_none_or(|t| t["outdated"] != false);
        let result = match outcome {
            Outcome::Preview => "preview",
            Outcome::Finished if state == "accepted" && !outdated => "verified",
            Outcome::CheckUpstream => {
                ok = false;
                "check_upstream"
            }
            Outcome::Blocked => {
                ok = false;
                "blocked"
            }
            _ => {
                ok = false;
                "check_project"
            }
        };
        let step = &job.step;
        let log = (!preview).then(|| format!("logs/take-{}.log", job.id));
        rows.push(json!({"id":job.id,"project":step.project,"wave":step.wave,"state":state,"result":result,
            "outdated":outdated, "sourceProjects": step.source_projects, "after":row.map(|t| &t["after"]), "receipt":row.map(|t| &t["receipt"]),
            "log":log}));
        lines.push(format!(
            "Wave {} · {} · {} · {state} · {result}",
            step.wave, step.project, job.id
        ));
        if let Some(log) = &log {
            lines.push(format!("  过程日志 · {log}"));
        }
        if !step.source_projects.is_empty() {
            lines.push(format!(
                "  核对直接上游版本 · {}",
                step.source_projects.join("、")
            ));
        }
    }
    if !ok {
        lines.push("Inspect work portfolio and the receiving project's Work. Reconcile interrupted claims before issuing another brief.".into());
    }
    let report = if json {
        let mut value = json!({"preview":preview,"jobs":rows});
        sanitize(&mut value);
        stringify(&value)
    } else {
        lines.join("\n")
    };
    (report, if ok { 0 } else { 1 })
}

#[cfg(test)]
mod dispatch_model_tests {
    use super::*;
    use kiana_server::daemon::DispatchModel;

    #[test]
    fn reviewed_model_is_sent_to_take_even_without_project_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let job = Job {
            id: "ticket-1",
            path: dir.path().to_owned(),
            sources: Vec::new(),
            step: BatchStep {
                review_key: "review-key".into(),
                project: "demo".into(),
                source_projects: Vec::new(),
                wave: 1,
                predecessors: Vec::new(),
            },
        };
        for (provider, id) in [("openai", "gpt-6-luna"), ("example", "other/model")] {
            let model = DispatchModel {
                provider: provider.into(),
                id: id.into(),
            };
            let cmd = take_process(
                &job,
                Path::new("kiana"),
                dir.path(),
                None,
                false,
                Some(&model),
            );
            let args = cmd
                .as_std()
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>();
            assert_eq!(
                args,
                [
                    "work",
                    "take",
                    "ticket-1",
                    "--pm-expect",
                    "review-key",
                    "--provider",
                    provider,
                    "--model",
                    id
                ]
            );
        }
    }
}
