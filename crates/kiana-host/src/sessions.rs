//! Opens and prepares sessions for HTTP, ACP, and the stdio control protocol.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use kiana_config::logging::LogLevel;
use kiana_session::agent_session_runtime::{
    AgentSessionRuntime, AgentSessionRuntimeError, CreateAgentSessionRuntimeFactory,
    CreateAgentSessionRuntimeOptions, CreateAgentSessionRuntimeResult,
    create_agent_session_runtime,
};
use kiana_session::agent_session_services::{
    CreateAgentSessionFromServicesOptions, SessionRuntimeExtensions,
    create_agent_session_from_services_with_continuity_default,
};
use kiana_session_core::session_manager::{NewSessionOptions, SessionManager};
use kiana_session_core::session_writer_lease::{SessionWriterLease, SessionWriterLeaseError};
use kiana_session_core::work_protocol::errors::ErrorCode;

use crate::lifecycle::{start_log, workspace_directory};
use crate::logging::Diagnostics;
use crate::{runtime, sys, xlsx_form_guard};

pub(crate) fn migrate() -> io::Result<()> {
    kiana_server::protocol_migration::migrate_if_present(&kiana_core::config::get_agent_dir())
        .map(|_| ())
        .map_err(io::Error::other)
}

pub(crate) async fn open_wp21(
    path: &Path,
    cwd: Option<&Path>,
    log: Option<&Path>,
    no_extensions: bool,
    diagnostics: &Arc<Diagnostics>,
) -> io::Result<Option<(AgentSessionRuntime, bool)>> {
    let session = std::path::absolute(path)?;
    let parent = session
        .parent()
        .filter(|_| session.file_name().is_some())
        .ok_or_else(|| io::Error::other("invalid session path"))?;
    fs::create_dir_all(parent)?;
    // Guard the initial open as it may initialize an empty file or migrate legacy entries.
    let lease = match SessionWriterLease::acquire(&session) {
        Ok(lease) => lease,
        Err(error @ SessionWriterLeaseError::Busy { .. }) => {
            diagnostics.write_level(
                LogLevel::Warn,
                &format!("{}: {error}", ErrorCode::SessionBusy),
            );
            return Ok(None);
        }
        Err(error) => return Err(io::Error::other(error)),
    };
    if let Some(log) = log {
        match check_log_path(log, &session, lease.lock_path()) {
            Ok(()) => start_log(Some(log.to_path_buf()), diagnostics),
            Err(error) => {
                diagnostics.write_level(LogLevel::Warn, &format!("cannot use host log: {error}"))
            }
        }
    }
    let cwd = match cwd {
        Some(path) => workspace_directory(path)?,
        None => workspace_directory(&std::env::current_dir()?)?,
    };
    let cwd = utf8(&cwd)?.to_owned();
    let path = utf8(&session)?;
    match fs::metadata(&session) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => {
            return Err(io::Error::other(format!(
                "session is not a regular file: {path}"
            )));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            sys::create_session_file(&session)?
        }
        Err(error) => return Err(error),
    }
    let mut manager = SessionManager::open(path, None, Some(&cwd)).map_err(io::Error::other)?;
    manager
        .acquire_existing_writer_lease()
        .map_err(io::Error::other)?;
    drop(lease);

    migrate()?;
    let agent_dir = kiana_core::config::get_agent_dir();
    let replacement_ready = Arc::new(AtomicBool::new(false));
    let runtime = create_agent_session_runtime(
        factory(
            no_extensions,
            Arc::clone(diagnostics),
            Some(Arc::clone(&replacement_ready)),
        ),
        CreateAgentSessionRuntimeOptions {
            cwd,
            agent_dir: utf8(&agent_dir)?.to_owned(),
            session_manager: manager,
            session_start_event: None,
        },
    )
    .await
    .map_err(io::Error::other)?;
    let initial = runtime.session();
    let workspace_trusted = initial.settings_manager().is_project_trusted();
    // The injected RPC adapter keeps a fallback reference to the first session. Retire
    // that manager's lease once the runtime has settled writes and dispatched shutdown.
    // SessionManager clones preserve the snapshot and do not clone the lease.
    let initial = Mutex::new(Some(initial));
    runtime.set_before_session_invalidate(Some(Arc::new(move || {
        if !replacement_ready.swap(false, Ordering::AcqRel) {
            return;
        }
        let session = initial
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        if let Some(initial) = session {
            initial.with_session_manager_mut(|manager| *manager = manager.clone());
        }
    })));
    Ok(Some((runtime, workspace_trusted)))
}

pub(crate) async fn open_acp(
    requested: PathBuf,
    bound_cwd: Option<PathBuf>,
    agent_dir: PathBuf,
    no_extensions: bool,
    diagnostics: Arc<Diagnostics>,
) -> Result<AgentSessionRuntime, String> {
    if !requested.is_absolute() {
        return Err("ACP working directory must be absolute".into());
    }
    let cwd = workspace_directory(&requested).map_err(|error| error.to_string())?;
    if bound_cwd.is_some_and(|bound| bound != cwd) {
        return Err("ACP working directory differs from --cwd".into());
    }
    open_in_memory(&cwd, &agent_dir, None, no_extensions, diagnostics)
        .await
        .map_err(|error| error.to_string())
}

pub(crate) async fn open_http(
    cwd: &Path,
    agent_dir: &Path,
    source: crate::http::state::SessionSource,
    no_extensions: bool,
    diagnostics: Arc<Diagnostics>,
) -> io::Result<AgentSessionRuntime> {
    let cwd = utf8(cwd)?;
    let agent_dir = utf8(agent_dir)?;
    let manager = match source {
        crate::http::state::SessionSource::Memory(manager) => *manager,
        crate::http::state::SessionSource::File(path) => {
            let mut manager =
                SessionManager::open(utf8(&path)?, None, Some(cwd)).map_err(io::Error::other)?;
            manager
                .acquire_existing_writer_lease()
                .map_err(io::Error::other)?;
            manager
        }
    };
    create_agent_session_runtime(
        factory(no_extensions, diagnostics, None),
        CreateAgentSessionRuntimeOptions {
            cwd: cwd.to_owned(),
            agent_dir: agent_dir.to_owned(),
            session_manager: manager,
            session_start_event: None,
        },
    )
    .await
    .map_err(io::Error::other)
}

pub(crate) async fn open_in_memory(
    cwd: &Path,
    agent_dir: &Path,
    options: Option<NewSessionOptions>,
    no_extensions: bool,
    diagnostics: Arc<Diagnostics>,
) -> io::Result<AgentSessionRuntime> {
    let cwd = utf8(cwd)?;
    let agent_dir = utf8(agent_dir)?;
    let manager = SessionManager::in_memory(cwd, options, None).map_err(io::Error::other)?;
    create_agent_session_runtime(
        factory(no_extensions, diagnostics, None),
        CreateAgentSessionRuntimeOptions {
            cwd: cwd.to_owned(),
            agent_dir: agent_dir.to_owned(),
            session_manager: manager,
            session_start_event: None,
        },
    )
    .await
    .map_err(io::Error::other)
}

fn factory(
    no_extensions: bool,
    diagnostics: Arc<Diagnostics>,
    replacement_ready: Option<Arc<AtomicBool>>,
) -> CreateAgentSessionRuntimeFactory {
    #[allow(clippy::arc_with_non_send_sync)]
    let factory: CreateAgentSessionRuntimeFactory = Arc::new(move |options| {
        let diagnostics = Arc::clone(&diagnostics);
        let replacement_ready = replacement_ready.clone();
        Box::pin(async move {
            let replacing = options.session_start_event.is_some();
            let result = create_session(
                options.cwd,
                options.agent_dir,
                options.session_manager,
                options.session_start_event,
                no_extensions,
                &diagnostics,
            )
            .await?;
            if replacing && let Some(ready) = replacement_ready {
                ready.store(true, Ordering::Release);
            }
            Ok(result)
        })
    });
    factory
}

async fn create_session(
    cwd: String,
    agent_dir: String,
    session_manager: SessionManager,
    session_start_event: Option<kiana_ext_api::events::SessionStartEvent>,
    no_extensions: bool,
    diagnostics: &Arc<Diagnostics>,
) -> Result<CreateAgentSessionRuntimeResult, AgentSessionRuntimeError> {
    let started = Instant::now();
    let xlsx_guard = xlsx_form_guard::XlsxFormGuardState::new(cwd.clone());
    let services = runtime::create_services(
        cwd,
        agent_dir,
        no_extensions,
        diagnostics,
        Some(xlsx_guard.guard()),
    )
    .await?;
    runtime::refresh_catalog(&services, Arc::clone(diagnostics));
    let defaults = (!crate::http::state::is_ephemeral_active()).then(|| {
        kiana_session::continuity::ContinuityOptions::local_host(
            Path::new(&services.agent_dir).join("continuity"),
        )
    });
    let result = create_agent_session_from_services_with_continuity_default(
        CreateAgentSessionFromServicesOptions {
            services: services.clone(),
            session_manager,
            session_start_event,
            model: None,
            thinking_level: None,
            scoped_models: Vec::new(),
            tools: None,
            exclude_tools: None,
            no_tools: None,
            custom_tools: Vec::new(),
            loop_guard: None,
            budget_config: None,
            budget_overrides: None,
            loop_guard_overrides: None,
        },
        SessionRuntimeExtensions::default(),
        defaults,
    )
    .await
    .map_err(|error| AgentSessionRuntimeError::Other(error.to_string()))?;
    xlsx_guard.bind(&result.session);
    for diagnostic in &services.diagnostics {
        diagnostics.write(&diagnostic.message);
    }
    diagnostics.write(&format!(
        "host startup step=session elapsed_ms={}",
        started.elapsed().as_millis()
    ));
    Ok(CreateAgentSessionRuntimeResult {
        session: result.session,
        extensions_result: result.extensions_result,
        model_fallback_message: result.model_fallback_message,
        diagnostics: services.diagnostics.clone(),
        services,
    })
}

fn utf8(path: &Path) -> io::Result<&str> {
    path.to_str()
        .ok_or_else(|| io::Error::other("session and workspace paths must be UTF-8"))
}

fn check_log_path(log: &Path, session: &Path, lock: &Path) -> io::Result<()> {
    let session = resolved(session)?;
    let lock = resolved(lock)?;
    for index in 0..3 {
        let path = if index == 0 {
            log.to_path_buf()
        } else {
            kiana_config::logging::rotated_path(log, index)
        };
        let path = resolved(&path)?;
        for protected in [&session, &lock] {
            if &path == protected || sys::same_file(&path, protected) {
                return Err(io::Error::other(
                    "host log overlaps the session or its lease",
                ));
            }
        }
    }
    Ok(())
}

fn resolved(path: &Path) -> io::Result<PathBuf> {
    let path = std::path::absolute(path)?;
    if let Ok(canonical) = path.canonicalize() {
        return Ok(canonical);
    }
    let Some((parent, name)) = path.parent().zip(path.file_name()) else {
        return Ok(path);
    };
    Ok(parent
        .canonicalize()
        .map_or(path.clone(), |parent| parent.join(name)))
}
