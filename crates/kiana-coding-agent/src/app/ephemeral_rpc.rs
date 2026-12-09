//! RPC host for an in-memory session. The protocol remains shared with the regular host.

use crate::cli::setup::Output;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use async_trait::async_trait;
use kiana_ext_api::LocalBoxFuture;
use kiana_ext_api::types::{ForkOptions, NewSessionOptions, SwitchSessionOptions};
use kiana_server::global_raw_stdout;
use kiana_server::rpc_mode::{AgentSessionFacade, RpcSessionHost, run_rpc_mode_with_host};
use kiana_session::agent_session::AgentSession;
use kiana_session::agent_session_runtime::{
    AgentSessionRuntime, ForkSessionOptions, ForkSessionResult, NewSessionOptionsInput,
    ReplacedSessionCallback, SessionReplacementResult,
};

thread_local! {
    // The runtime stays on its LocalSet while RpcSessionHost can be shared by protocol callbacks.
    static RUNTIMES: RefCell<HashMap<u64, Rc<AgentSessionRuntime>>> = RefCell::new(HashMap::new());
}

static NEXT_RUNTIME: AtomicU64 = AtomicU64::new(0);

/// Owns registration independently of the protocol host, whose rebind callback references it.
struct RuntimeRegistration(u64);

impl Drop for RuntimeRegistration {
    fn drop(&mut self) {
        let runtime = RUNTIMES
            .try_with(|runtimes| runtimes.borrow_mut().remove(&self.0))
            .ok()
            .flatten();
        if let Some(runtime) = runtime {
            runtime.set_rebind_session(None);
        }
    }
}

struct EphemeralRpcHost {
    runtime_id: u64,
    initial_session: AgentSession,
}

impl EphemeralRpcHost {
    fn runtime(&self) -> Option<Rc<AgentSessionRuntime>> {
        RUNTIMES.with(|runtimes| runtimes.borrow().get(&self.runtime_id).cloned())
    }
}

struct EphemeralRpcSession(AgentSession);

#[async_trait(?Send)]
impl AgentSessionFacade for EphemeralRpcSession {
    fn agent_session(&self) -> AgentSession {
        self.0.clone()
    }

    fn agent(&self) -> Option<kiana_agent_core::Agent> {
        Some(self.0.agent())
    }

    async fn bash_permission_refusal(&self, _command: &str) -> Option<String> {
        Some("Shell execution is disabled in an ephemeral session".to_owned())
    }
}

#[async_trait(?Send)]
impl RpcSessionHost for EphemeralRpcHost {
    fn session(&self) -> Arc<dyn AgentSessionFacade> {
        let session = self
            .runtime()
            .map_or_else(|| self.initial_session.clone(), |runtime| runtime.session());
        Arc::new(EphemeralRpcSession(session))
    }

    fn set_rebind_session(
        &self,
        callback: Arc<dyn Fn() -> LocalBoxFuture<'static, ()> + Send + Sync>,
    ) {
        if let Some(runtime) = self.runtime() {
            runtime.set_rebind_session(Some(Arc::new(move |_| callback())));
        }
    }

    async fn new_session(
        &self,
        options: Option<NewSessionOptions>,
    ) -> Result<SessionReplacementResult, String> {
        let runtime = self
            .runtime()
            .ok_or_else(|| "RPC session runtime is unavailable".to_owned())?;
        let options = options.map(|options| NewSessionOptionsInput {
            parent_session: options.parent_session,
            setup: options.setup,
            with_session: options
                .with_session
                .map(|callback| -> ReplacedSessionCallback { callback }),
        });
        runtime
            .new_session(options)
            .await
            .map_err(|error| error.to_string())
    }

    async fn switch_session(
        &self,
        _session_path: String,
        _options: Option<SwitchSessionOptions>,
    ) -> Result<SessionReplacementResult, String> {
        Err("Opening a saved session is disabled in an ephemeral session".to_owned())
    }

    async fn fork(
        &self,
        entry_id: String,
        options: Option<ForkOptions>,
    ) -> Result<ForkSessionResult, String> {
        let runtime = self
            .runtime()
            .ok_or_else(|| "RPC session runtime is unavailable".to_owned())?;
        let options = options.map(|options| ForkSessionOptions {
            position: options.position,
            with_session: options
                .with_session
                .map(|callback| -> ReplacedSessionCallback { callback }),
        });
        runtime
            .fork(&entry_id, options)
            .await
            .map_err(|error| error.to_string())
    }

    async fn dispose(&self) {
        if let Some(runtime) = self.runtime() {
            runtime.dispose().await;
        }
    }
}

pub(super) async fn run(runtime: AgentSessionRuntime, output: &Output) -> i32 {
    let initial_session = runtime.session();
    if initial_session.with_session_manager_mut(|manager| manager.is_persisted()) {
        output.write_line_stderr("Error: --ephemeral requires an in-memory RPC session");
        return 1;
    }

    let runtime_id = NEXT_RUNTIME.fetch_add(1, Ordering::Relaxed);
    RUNTIMES.with(|runtimes| runtimes.borrow_mut().insert(runtime_id, Rc::new(runtime)));
    let _registration = RuntimeRegistration(runtime_id);
    let host = Arc::new(EphemeralRpcHost {
        runtime_id,
        initial_session,
    });
    run_rpc_mode_with_host(host, global_raw_stdout()).await
}
