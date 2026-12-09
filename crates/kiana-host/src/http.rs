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
use kiana_session_core::work_protocol::{SCHEMA_VERSION, framing::encode_frame};
use serde_json::json;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use crate::cli::Options;
use crate::lifecycle::{start_log, workspace_directory};
use crate::logging::Diagnostics;
use crate::sessions;

#[path = "http_state.rs"]
mod state;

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
            &state.session_path,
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
) -> Result<kiana_session::agent_session_runtime::AgentSessionRuntime, String> {
    let opened = match state::prepare_space_session(&agent_dir, &root) {
        Ok(session_path) => {
            match sessions::open_http(
                &root,
                &agent_dir,
                &session_path,
                no_extensions,
                Arc::clone(&diagnostics),
            )
            .await
            {
                Ok(opened) => Ok(opened),
                Err(_) => {
                    sessions::open_in_memory(
                        &root,
                        &agent_dir,
                        None,
                        no_extensions,
                        Arc::clone(&diagnostics),
                    )
                    .await
                }
            }
        }
        Err(_) => {
            sessions::open_in_memory(
                &root,
                &agent_dir,
                None,
                no_extensions,
                Arc::clone(&diagnostics),
            )
            .await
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
            Err(error.to_string())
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
        let thinking: Option<ModelThinkingLevel> = data
            .get("thinking_level")
            .and_then(|value| serde_json::from_value(value.clone()).ok());
        let active_sessions: Vec<AgentSession> = sessions.borrow().clone();
        let mut effective: Option<ModelThinkingLevel> = None;
        let mut error_message: Option<String> = None;
        for session in active_sessions {
            session.settings_manager().reload().await;
            let mut refresh = default_options_for(ModelRuntime::refresh);
            refresh.allow_network = Some(false);
            refresh.providers = Some(vec![provider.to_owned()]);
            let _ = session.model_runtime().refresh(refresh).await;
            let Some(model) = session.model_runtime().get_model(provider, model_id) else {
                if error_message.is_none() {
                    error_message = Some(format!("Unknown chat model '{provider}/{model_id}'"));
                }
                continue;
            };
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
            match applied {
                Ok(()) => effective = Some(session.thinking_level()),
                Err(error) => {
                    if error_message.is_none() {
                        error_message = Some(error.to_string());
                    }
                }
            }
        }
        let _ = feed.publish(
            EventChannel::Volatile,
            "model.active_applied",
            &json!({
                "request_id": request_id,
                "ok": error_message.is_none(),
                "error": error_message,
                "effective_thinking": effective,
            }),
        );
    }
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
