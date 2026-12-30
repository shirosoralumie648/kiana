//! Local HTTP startup, session opening, and the sidecar readiness handshake.

use std::cell::RefCell;
use std::fs::File;
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use kiana_config::logging::LogLevel;
use kiana_config::models::runtime::ModelRuntime;
use kiana_config::settings::schema::ModelThinkingLevel;
use kiana_server::daemon::DaemonConfig;
use kiana_server::event_feed::{EventChannel, EventFeed, Subscription};
use kiana_session::agent_session::{AgentSession, ModelMutationOptions};
use kiana_session_core::session_manager::SessionManagerError;
use kiana_session_core::session_writer_lease::SessionWriterLeaseError;
use kiana_session_core::work_protocol::{SCHEMA_VERSION, errors::ErrorCode, framing::encode_frame};
use serde_json::json;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use crate::cli::Options;
use crate::lifecycle::{start_log, workspace_directory};
use crate::logging::Diagnostics;
use crate::sessions;

#[path = "http_state.rs"]
pub(crate) mod state;

pub(crate) async fn serve(
    options: Options,
    listen: SocketAddr,
    print_ready: bool,
    mut output: File,
    token: String,
    cancel: &CancellationToken,
    diagnostics: &Arc<Diagnostics>,
) -> io::Result<u8> {
    start_log(options.log, diagnostics);
    let cwd = workspace_directory(&match options.cwd {
        Some(cwd) => cwd,
        None => std::env::current_dir()?,
    })?;
    let listener = TcpListener::bind(listen).await?;
    let address = listener.local_addr()?;
    let agent_dir = kiana_core::config::get_agent_dir();
    let state = state::State::open(&agent_dir, &cwd)?;
    let runtime = tokio::select! {
        biased;
        () = cancel.cancelled() => return Ok(0),
        opened = sessions::open_http(
            &cwd,
            &agent_dir,
            state.session,
            options.no_extensions,
            Arc::clone(diagnostics),
        ) => opened?,
    };
    let config = DaemonConfig {
        bind_addr: address,
        auth_token: Some(token),
        ..DaemonConfig::default()
    };
    let live_sessions: Rc<RefCell<Vec<AgentSession>>> =
        Rc::new(RefCell::new(vec![runtime.session()]));
    let sync_subscription = state.feed.subscribe(None).subscription;
    let sync_cancel = cancel.child_token();
    let sync_task = tokio::task::spawn_local(sync_active_models(
        state.feed.clone(),
        sync_subscription,
        Rc::clone(&live_sessions),
        sync_cancel.clone(),
    ));
    let diagnostics = Arc::clone(diagnostics);
    let tracked_sessions = Rc::clone(&live_sessions);
    let open_space = move |root: PathBuf| {
        open_space_session(
            root,
            agent_dir.clone(),
            options.no_extensions,
            Arc::clone(&diagnostics),
            Rc::clone(&tracked_sessions),
        )
    };
    let server = crate::ide::fleet_api::local_daemon(
        &cwd,
        runtime.session(),
        config,
        open_space,
        state.feed.clone(),
    )?;
    // Optional, separate authority for same-checkout project terminals.
    // A read-only, ephemeral or unconfigured profile still has the IDE card.
    let _terminal_approvals = if cfg!(target_os = "linux")
        && std::env::var("KIANA_IDE_PROJECT_APPROVALS").as_deref() == Ok("1")
        && !state::is_ephemeral_active()
    {
        kiana_server::daemon::dispatch_approvals::bind_editor(&runtime.session())
            .await
            .ok()
    } else {
        None
    };
    if print_ready {
        output.write_all(ready_frame(address)?.as_bytes())?;
        output.flush()?;
    }
    let served = tokio::select! {
        biased;
        () = cancel.cancelled() => Ok(()),
        result = server.serve(listener) => result,
    };
    sync_cancel.cancel();
    let _ = sync_task.await;
    runtime.dispose().await;
    served.map(|()| 0)
}

async fn open_space_session(
    root: PathBuf,
    agent_dir: PathBuf,
    no_extensions: bool,
    diagnostics: Arc<Diagnostics>,
    tracked_sessions: Rc<RefCell<Vec<AgentSession>>>,
) -> Result<kiana_session::agent_session_runtime::AgentSessionRuntime, ErrorCode> {
    // Only an explicit ephemeral request may bypass persistent storage. A failed
    // lease or damaged session must be visible instead of silently losing history.
    let opened = if state::is_ephemeral_active() {
        sessions::open_in_memory(
            &root,
            &agent_dir,
            None,
            no_extensions,
            Arc::clone(&diagnostics),
        )
        .await
    } else {
        match state::prepare_space_session(&agent_dir, &root) {
            Ok(path) => {
                sessions::open_http(
                    &root,
                    &agent_dir,
                    state::SessionSource::File(path),
                    no_extensions,
                    Arc::clone(&diagnostics),
                )
                .await
            }
            Err(error) => Err(error),
        }
    };
    match opened {
        Ok(opened) => {
            tracked_sessions.borrow_mut().push(opened.session());
            Ok(opened)
        }
        Err(error) => {
            diagnostics.write_level(
                LogLevel::Warn,
                &format!("cannot open Space session: {error}"),
            );
            let cause = error.get_ref();
            let busy = matches!(
                cause.and_then(|e| e.downcast_ref::<SessionWriterLeaseError>()),
                Some(SessionWriterLeaseError::Busy { .. })
            ) || matches!(
                cause.and_then(|e| e.downcast_ref::<SessionManagerError>()),
                Some(SessionManagerError::SessionBusy { .. })
            );
            Err(if busy {
                ErrorCode::SessionBusy
            } else {
                ErrorCode::Invalid
            })
        }
    }
}

async fn sync_active_models(
    feed: EventFeed,
    subscription: Subscription,
    sessions: Rc<RefCell<Vec<AgentSession>>>,
    cancel: CancellationToken,
) {
    loop {
        let event = tokio::select! {
            biased;
            () = cancel.cancelled() => break,
            event = subscription.recv() => match event {
                Some(event) => event,
                None => break,
            },
        };
        if event.event_type() != "model.active_apply" {
            continue;
        }
        let Ok(envelope) = event.payload() else {
            continue;
        };
        let data = &envelope["data"];
        let Some(request_id) = data["request_id"].as_str() else {
            continue;
        };
        let Some(provider) = data["provider"].as_str() else {
            continue;
        };
        let Some(model_id) = data["model_id"].as_str() else {
            continue;
        };
        let unconfigured_only = data["unconfigured_only"] == true;
        let thinking: Option<ModelThinkingLevel> = data
            .get("thinking_level")
            .and_then(|value| serde_json::from_value(value.clone()).ok());
        let active_sessions = sessions.borrow().clone();
        let (effective, error_message) = apply_active_model(
            active_sessions,
            provider,
            model_id,
            thinking,
            unconfigured_only,
        )
        .await;
        let _ = feed.publish(
            EventChannel::Volatile,
            "model.active_applied",
            &json!({
                "request_id": request_id,
                "ok": error_message.is_none(),
                "applied": effective.is_some(),
                "error": error_message,
                "effective_thinking": effective,
            }),
        );
    }
}

async fn apply_active_model(
    active_sessions: Vec<AgentSession>,
    provider: &str,
    model_id: &str,
    thinking: Option<ModelThinkingLevel>,
    unconfigured_only: bool,
) -> (Option<ModelThinkingLevel>, Option<String>) {
    let mut effective: Option<ModelThinkingLevel> = None;
    let mut error_message: Option<String> = None;
    // Resolve every eligible space before changing a session model.
    let mut prepared = Vec::new();
    for session in active_sessions {
        session.settings_manager().reload().await;
        let mut refresh = default_options_for(ModelRuntime::refresh);
        refresh.allow_network = Some(false);
        refresh.providers = Some(vec![provider.to_owned()]);
        let _ = session.model_runtime().refresh(refresh).await;
        if unconfigured_only && session.selected_model().is_some() {
            continue;
        }
        let Some(model) = session.model_runtime().get_model(provider, model_id) else {
            error_message = Some(format!("Unknown chat model '{provider}/{model_id}'"));
            break;
        };
        if !matches!(
            session
                .model_runtime()
                .check_auth(provider, Default::default())
                .await,
            Ok(Some(_))
        ) {
            error_message = Some("Provider authentication is unavailable in a live session".into());
            break;
        }
        prepared.push((session, model));
    }
    if error_message.is_some() {
        return (None, error_message);
    }
    if unconfigured_only {
        for (session, model) in prepared {
            match session.initialize_model(model, thinking).await {
                Ok(true) => effective = Some(session.thinking_level()),
                Ok(false) => {}
                Err(error) => {
                    // Restoring a placeholder could clobber a concurrent explicit choice.
                    return (
                        effective,
                        Some(format!(
                            "{error}. Some sessions may already use the selected model. The saved default did not change"
                        )),
                    );
                }
            }
        }
        return (effective, None);
    }

    let mut previous = Vec::new();
    for (session, model) in prepared {
        previous.push((session.clone(), session.model(), session.thinking_level()));
        let mutation = ModelMutationOptions {
            persist: Some(false),
        };
        let applied = match thinking {
            Some(level) => {
                session
                    .set_model_with_thinking(model, level, mutation)
                    .await
            }
            None => session.set_model(model, mutation).await,
        };
        if let Err(error) = applied {
            let mut restored = true;
            for (session, model, level) in previous.into_iter().rev() {
                let Some(model) = model else {
                    restored = false;
                    continue;
                };
                restored &= session
                    .set_model_with_thinking(
                        model,
                        level,
                        ModelMutationOptions {
                            persist: Some(false),
                        },
                    )
                    .await
                    .is_ok();
            }
            error_message = Some(if restored {
                error.to_string()
            } else {
                format!("{error}. Some sessions could not be restored")
            });
            break;
        }
        effective = Some(session.thinking_level());
    }
    (effective, error_message)
}

fn default_options_for<S, Options: Default, Output>(_: fn(S, Options) -> Output) -> Options {
    Options::default()
}

fn ready_frame(address: SocketAddr) -> io::Result<String> {
    encode_frame(&json!({
        "ok": true,
        "protocol": "kiana-local-http-v1",
        "base_url": format!("http://{address}"),
        "ws_url": format!("ws://{address}"),
        "pid": std::process::id(),
        "protocol_schema": SCHEMA_VERSION,
        "capabilities": [
            "rpc_v3", "workspace_fs", "lsp_bridge", "git_ops", "pty_terminal", "models",
            "fleet", "workflows", "charters",
        ],
    }))
    .map_err(io::Error::other)
}
