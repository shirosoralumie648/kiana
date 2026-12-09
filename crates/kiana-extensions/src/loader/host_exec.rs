use std::cell::RefCell;
use std::collections::HashMap;
use std::future::pending;
use std::io;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use kiana_core::child_process::{SpawnOptions, StdioMode, spawn_process};
use kiana_ext_api::ExtensionCapability;
use kiana_ext_api::tool_result::ExecResult;
use rquickjs::{Ctx, Exception, Function, Object, Value};
use serde_json::json;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Child;
use tokio_util::sync::CancellationToken;

use crate::engine::{EngineResult, HostCall};

use super::api_capabilities::{ApiCapabilityPolicy, require_for_entry};
use super::api_entry::ApiEntry;
use super::host_object::throw_message;
use super::js_host::JsHostConfig;
use super::project_trust::call_kiana_promise;
use super::user_bash::cancellation_token_from_js;

const MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;

struct ExecRequest {
    owner: usize,
    program: String,
    args: Vec<String>,
    cwd: PathBuf,
    explicit_cwd: bool,
    timeout: Option<Duration>,
    abort: Option<CancellationToken>,
    policy: Option<ApiCapabilityPolicy>,
}

thread_local! {
    static REQUESTS: RefCell<HashMap<u64, ExecRequest>> = RefCell::default();
}

pub(super) fn install_exec<'js>(
    ctx: &Ctx<'js>,
    host: &Object<'js>,
    entry: &Rc<ApiEntry>,
) -> EngineResult<()> {
    let entry = Rc::clone(entry);
    host.set(
        "exec",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, program: String, args: Value<'js>, options: Value<'js>| {
                require_for_entry(&ctx, &entry, ExtensionCapability::ShellExec)?;
                let args = match args.as_array() {
                    Some(args) => args.iter::<String>().collect::<EngineResult<Vec<_>>>()?,
                    None => Vec::new(),
                };
                let options = options.as_object();
                let cwd = options
                    .map(|options| options.get::<_, Option<String>>("cwd"))
                    .transpose()?
                    .flatten();
                let explicit_cwd = cwd.is_some();
                let cwd = cwd.map_or_else(|| PathBuf::from(&entry.cwd), PathBuf::from);
                let timeout = options
                    .map(|options| options.get::<_, Option<f64>>("timeout"))
                    .transpose()?
                    .flatten();
                let policy = entry.js_capabilities().cloned();
                let timeout = match policy.as_ref() {
                    Some(policy) => {
                        let budget = policy.config().capabilities.timeout_ms;
                        let timeout_ms = timeout.map_or(budget, |ms| {
                            if ms.is_finite() && ms > 0.0 {
                                ms.ceil() as u64
                            } else {
                                0
                            }
                        });
                        require_for_entry(
                            &ctx,
                            &entry,
                            ExtensionCapability::TimeoutMs(timeout_ms),
                        )?;
                        Some(Duration::from_millis(timeout_ms))
                    }
                    None => timeout
                        .filter(|ms| ms.is_finite() && *ms > 0.0)
                        .map(|ms| Duration::from_millis(ms.ceil() as u64)),
                };
                let abort = options
                    .map(|options| options.get::<_, Option<Value<'js>>>("signal"))
                    .transpose()?
                    .flatten();
                let abort = cancellation_token_from_js(&ctx, abort.as_ref())?;
                let request = ExecRequest {
                    owner: ctx.as_raw().as_ptr() as usize,
                    program,
                    args,
                    cwd,
                    explicit_cwd,
                    timeout,
                    abort,
                    policy,
                };
                request_exec(&ctx, request)
            },
        )?,
    )
}

fn request_exec<'js>(ctx: &Ctx<'js>, request: ExecRequest) -> EngineResult<Value<'js>> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let ticket = NEXT.fetch_add(1, Ordering::Relaxed);
    REQUESTS.with(|requests| requests.borrow_mut().insert(ticket, request));
    let result = call_kiana_promise(ctx, "loader.exec", json!(ticket));
    REQUESTS.with(|requests| requests.borrow_mut().remove(&ticket));
    result
}

pub(super) fn handle_exec(call: HostCall<'_>) -> EngineResult<()> {
    let Some(ticket) = call
        .payload()
        .as_number()
        .and_then(|number| (number > 0.0 && number.fract() == 0.0).then_some(number as u64))
    else {
        return throw_message(call.ctx(), "extension exec requires host authorization");
    };
    let owner = call.ctx().as_raw().as_ptr() as usize;
    let request = REQUESTS.with(|requests| {
        let mut requests = requests.borrow_mut();
        if requests
            .get(&ticket)
            .is_some_and(|request| request.owner == owner)
        {
            requests.remove(&ticket)
        } else {
            None
        }
    });
    let Some(request) = request else {
        return Err(Exception::throw_message(
            call.ctx(),
            "extension exec authorization is missing",
        ));
    };
    let id = call.id();
    let sender = call.completion_sender();
    let shutdown = call.shutdown_token();
    tokio::task::spawn_local(async move {
        match execute(request, shutdown).await {
            Ok(result) => sender.resolve(id, json!(result)),
            Err(error) => sender.reject_message(id, error.to_string()),
        };
    });
    Ok(())
}

async fn execute(request: ExecRequest, shutdown: CancellationToken) -> io::Result<ExecResult> {
    let cwd = if request.cwd.is_absolute() || request.cwd.as_os_str().is_empty() {
        request.cwd
    } else {
        std::env::current_dir()?.join(request.cwd)
    };
    let cwd = if let Some(policy) = request.policy.as_ref().filter(|_| request.explicit_cwd) {
        let canonical = tokio::fs::canonicalize(cwd).await?;
        policy
            .check(ExtensionCapability::FsRead(&canonical))
            .map_err(io::Error::other)?;
        canonical
    } else {
        cwd
    };
    if shutdown.is_cancelled()
        || request
            .abort
            .as_ref()
            .is_some_and(CancellationToken::is_cancelled)
    {
        return Ok(ExecResult {
            killed: true,
            ..ExecResult::default()
        });
    }

    let deadline = match request.timeout {
        Some(timeout) => Some(
            tokio::time::Instant::now()
                .checked_add(timeout)
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "extension exec timeout is too large",
                    )
                })?,
        ),
        None => None,
    };
    let compatibility = JsHostConfig::trusted_compatibility();
    let config = request
        .policy
        .as_ref()
        .map_or(&compatibility, ApiCapabilityPolicy::config);
    let env = std::env::vars_os()
        .filter(|(key, _)| key.to_str().is_some_and(|key| config.allows_env_key(key)))
        .collect();
    let options = SpawnOptions {
        cwd: Some(cwd),
        stdin: StdioMode::Ignore,
        detached: cfg!(unix),
        env: Some(env),
        ..SpawnOptions::default()
    };
    let mut child = match spawn_process(&request.program, &request.args, &options) {
        Ok(child) => ManagedExec::new(child),
        Err(error) => {
            return Ok(ExecResult {
                stderr: error.to_string(),
                code: 1,
                ..ExecResult::default()
            });
        }
    };
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let code = tokio::select! {
        status = collect_child(&mut child.child, &mut stdout, &mut stderr) => {
            let code = status?.code().unwrap_or_default();
            child.group_pid = None;
            Some(code)
        }
        _ = wait_for_cancel(shutdown, request.abort, deadline) => {
            child.terminate();
            let _ = child.child.wait().await;
            None
        }
    };
    Ok(ExecResult {
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
        code: code.unwrap_or_default(),
        killed: code.is_none(),
    })
}

async fn wait_for_cancel(
    shutdown: CancellationToken,
    abort: Option<CancellationToken>,
    deadline: Option<tokio::time::Instant>,
) {
    tokio::select! {
        _ = shutdown.cancelled() => {}
        _ = async {
            match abort {
                Some(signal) => signal.cancelled().await,
                None => pending().await,
            }
        } => {}
        _ = async {
            match deadline {
                Some(deadline) => tokio::time::sleep_until(deadline).await,
                None => pending().await,
            }
        } => {}
    }
}

async fn collect_child(
    child: &mut Child,
    stdout: &mut Vec<u8>,
    stderr: &mut Vec<u8>,
) -> io::Result<std::process::ExitStatus> {
    let out = child.stdout.take().expect("stdout was piped");
    let err = child.stderr.take().expect("stderr was piped");
    let mut drain = std::pin::pin!(async {
        tokio::try_join!(drain_output(out, stdout), drain_output(err, stderr))
    });

    tokio::select! {
        status = child.wait() => {
            // A descendant may still hold the inherited pipe after the direct
            // child exits. Preserve output seen before the post-exit grace ends.
            if let Ok(drained) = tokio::time::timeout(Duration::from_millis(100), drain).await {
                drained?;
            }
            status
        }
        drained = &mut drain => {
            drained?;
            child.wait().await
        }
    }
}

async fn drain_output(mut reader: impl AsyncRead + Unpin, output: &mut Vec<u8>) -> io::Result<()> {
    let mut chunk = [0u8; 8192];
    loop {
        let count = reader.read(&mut chunk).await?;
        if count == 0 {
            break;
        }
        let remaining = MAX_OUTPUT_BYTES.saturating_sub(output.len());
        output.extend_from_slice(&chunk[..count.min(remaining)]);
    }
    Ok(())
}

struct ManagedExec {
    child: Child,
    group_pid: Option<u32>,
}

impl ManagedExec {
    fn new(child: Child) -> Self {
        let group_pid = child.id();
        Self { child, group_pid }
    }

    fn terminate(&mut self) {
        if let Some(pid) = self.group_pid.take() {
            #[cfg(unix)]
            if let Ok(pid) = libc::pid_t::try_from(pid) {
                // SAFETY: kill takes integers, and the child leads its own process group.
                unsafe { libc::kill(-pid, libc::SIGKILL) };
            }
            #[cfg(not(unix))]
            let _ = pid;
            let _ = self.child.start_kill();
        }
    }
}

impl Drop for ManagedExec {
    fn drop(&mut self) {
        self.terminate();
    }
}
