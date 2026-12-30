//! Connects RPC session and I/O adapters to the main legacy RPC loop.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use async_trait::async_trait;
use kiana_ext_api::LocalBoxFuture;
use kiana_ext_api::types::{ForkOptions, NewSessionOptions, SwitchSessionOptions};
use kiana_session::agent_session::AgentSession;
use kiana_session::agent_session_runtime::{
    AgentSessionRuntime, ForkSessionOptions, ForkSessionResult, NewSessionOptionsInput,
    ReplacedSessionCallback, SessionReplacementResult,
    SwitchSessionOptions as RuntimeSwitchOptions,
};
use tokio::io::AsyncRead;
use tokio_util::sync::CancellationToken;

use crate::RawStdout;

use super::{AgentSessionFacade, RpcServer, RpcSessionHost};

thread_local! {
    /// 线程本地的 runtime 注册表（`AgentSessionRuntime` 是 `!Send`）。
    static RUNTIME_SLOTS: RefCell<HashMap<u64, Rc<AgentSessionRuntime>>> =
        RefCell::new(HashMap::new());
}

static NEXT_RUNTIME_SLOT: AtomicU64 = AtomicU64::new(1);

/// 生产 [`RpcSessionHost`]：把 `AgentSessionRuntime` 装进线程本地槽位，只保留句柄。
struct RuntimeHostAdapter {
    slot: u64,
    /// 槽位不可用时的兜底会话（正常路径不会用到）。
    fallback: AgentSession,
}

impl RuntimeHostAdapter {
    /// 安装 runtime 并返回适配器。
    fn install(runtime: impl Into<Rc<AgentSessionRuntime>>) -> Arc<dyn RpcSessionHost> {
        let runtime = runtime.into();
        let fallback = runtime.session();
        let slot = NEXT_RUNTIME_SLOT.fetch_add(1, Ordering::SeqCst);
        RUNTIME_SLOTS.with(|slots| {
            slots.borrow_mut().insert(slot, runtime);
        });
        Arc::new(Self { slot, fallback })
    }

    fn runtime(&self) -> Option<Rc<AgentSessionRuntime>> {
        RUNTIME_SLOTS.with(|slots| slots.borrow().get(&self.slot).cloned())
    }

    async fn switch_runtime_session(
        runtime: &AgentSessionRuntime,
        session_path: &str,
        options: Option<SwitchSessionOptions>,
    ) -> Result<(SessionReplacementResult, bool), String> {
        let make_options = || {
            options.as_ref().map(|options| RuntimeSwitchOptions {
                cwd_override: None,
                with_session: options.with_session.clone().map(|callback| {
                    let callback: ReplacedSessionCallback = callback;
                    callback
                }),
                project_trust_context_factory: None,
            })
        };
        match runtime.switch_session(session_path, make_options()).await {
            Ok(result) => Ok((result, false)),
            Err(error) if error.is_session_busy() => runtime
                .switch_session_read_only(session_path, make_options())
                .await
                .map(|result| (result, !result.cancelled))
                .map_err(|error| error.to_string()),
            Err(error) => Err(error.to_string()),
        }
    }
}

impl Drop for RuntimeHostAdapter {
    fn drop(&mut self) {
        let _ = RUNTIME_SLOTS.try_with(|slots| {
            slots.borrow_mut().remove(&self.slot);
        });
    }
}

/// 生产 [`AgentSessionFacade`]：委托给真实的 [`AgentSession`]。
struct RuntimeSessionFacade {
    session: AgentSession,
}

#[async_trait(?Send)]
impl AgentSessionFacade for RuntimeSessionFacade {
    fn agent_session(&self) -> AgentSession {
        self.session.clone()
    }

    fn agent(&self) -> Option<kiana_agent_core::Agent> {
        Some(self.session.agent())
    }

    async fn user_bash_permission_refusal(&self, command: &str) -> Option<String> {
        self.session.user_bash_permission_refusal(command).await
    }

    async fn execute_user_bash(
        &self,
        command: String,
        options: kiana_session::agent_session::ExecuteBashOptions,
    ) -> Result<
        kiana_ext_api::tool_result::BashResult,
        kiana_session::agent_session::AgentSessionError,
    > {
        self.session
            .execute_user_bash(command, None, Some(options))
            .await
    }
}

#[async_trait(?Send)]
impl RpcSessionHost for RuntimeHostAdapter {
    fn session(&self) -> Arc<dyn AgentSessionFacade> {
        let session = match self.runtime() {
            Some(runtime) => runtime.session(),
            None => self.fallback.clone(),
        };
        Arc::new(RuntimeSessionFacade { session })
    }

    fn set_rebind_session(
        &self,
        callback: Arc<dyn Fn() -> LocalBoxFuture<'static, ()> + Send + Sync>,
    ) {
        if let Some(runtime) = self.runtime() {
            // runtime 的回调带 `AgentSession` 参数；本文件总是重新读 `host.session()`。
            runtime.set_rebind_session(Some(Arc::new(move |_session| callback())));
        }
    }

    async fn new_session(
        &self,
        options: Option<NewSessionOptions>,
    ) -> Result<SessionReplacementResult, String> {
        let runtime = self
            .runtime()
            .ok_or_else(|| "RPC host runtime is not available".to_string())?;
        let options = options.map(|options| NewSessionOptionsInput {
            parent_session: options.parent_session,
            setup: options.setup,
            with_session: options.with_session.map(|callback| {
                let callback: ReplacedSessionCallback = callback;
                callback
            }),
        });
        runtime
            .new_session(options)
            .await
            .map_err(|error| error.to_string())
    }

    async fn switch_session(
        &self,
        session_path: String,
        options: Option<SwitchSessionOptions>,
    ) -> Result<SessionReplacementResult, String> {
        let runtime = self
            .runtime()
            .ok_or_else(|| "RPC host runtime is not available".to_string())?;
        Self::switch_runtime_session(&runtime, &session_path, options)
            .await
            .map(|(result, _read_only)| result)
    }

    async fn switch_session_with_access(
        &self,
        session_path: String,
    ) -> Result<(SessionReplacementResult, bool), String> {
        let runtime = self
            .runtime()
            .ok_or_else(|| "RPC host runtime is not available".to_string())?;
        Self::switch_runtime_session(&runtime, &session_path, None).await
    }

    async fn fork(
        &self,
        entry_id: String,
        options: Option<ForkOptions>,
    ) -> Result<ForkSessionResult, String> {
        let runtime = self
            .runtime()
            .ok_or_else(|| "RPC host runtime is not available".to_string())?;
        let options = options.map(|options| ForkSessionOptions {
            position: options.position,
            with_session: options.with_session.map(|callback| {
                let callback: ReplacedSessionCallback = callback;
                callback
            }),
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

/// `runRpcMode(runtimeHost)`：用真实的 `AgentSessionRuntime` 运行 RPC 模式。
///
/// 返回进程退出码（EOF/扩展关停 0，`SIGTERM` 143，`SIGHUP` 129）。调用前 `io.take_over()`
/// 接管 stdout——普通输出改道 stderr，协议记录独占真实 stdout；返回后接管状态**不**回退
/// （`app.rs` 的 RPC 分支依赖这一点，进程很快退出）。必须在 current-thread 运行时的
/// `LocalSet` 上执行（`AgentSessionRuntime` 与扩展派发都是 `!Send`）。
pub async fn run_rpc_mode(runtime: AgentSessionRuntime, io: Arc<dyn RawStdout>) -> i32 {
    io.take_over();
    let host = RuntimeHostAdapter::install(runtime);
    RpcServer::new(host, io).run().await
}

/// 用真实的 `AgentSessionRuntime` 运行 RPC 模式，并显式提供 stdio `hello` 令牌。
pub async fn run_rpc_mode_with_token(
    runtime: AgentSessionRuntime,
    io: Arc<dyn RawStdout>,
    stdio_token: Option<String>,
) -> i32 {
    io.take_over();
    let host = RuntimeHostAdapter::install(runtime);
    RpcServer::new_with_stdio_token(host, io, stdio_token)
        .run()
        .await
}

/// Serve a runtime using host-provided JSONL streams on a `LocalSet`.
/// This entry point leaves the process's standard handles and environment to the caller.
/// Set `register_signals` to `false` when the caller owns shutdown signal handling.
/// A local view can retain an Rc to read the replacement session after the
/// server rebinds. All mutations still pass through the host's RPC handlers.
pub async fn run_rpc_mode_with_io<R: AsyncRead + Unpin>(
    runtime: impl Into<Rc<AgentSessionRuntime>>,
    input: R,
    output: Arc<dyn RawStdout>,
    stdio_token: Option<String>,
    cancellation: CancellationToken,
    register_signals: bool,
) -> i32 {
    let host = RuntimeHostAdapter::install(runtime);
    RpcServer::new_with_stdio_token(host, output, stdio_token)
        .run_with_input_options(input, cancellation, register_signals)
        .await
}

/// 用宿主 seam 运行 RPC 模式（测试与嵌入式调用方）。
///
/// 与 [`run_rpc_mode`] 的唯一区别是宿主由调用方提供（例如测试中的 `MockHost` 与记录型
/// `RawStdout`，绕过线程本地 runtime 槽位与进程级 stdout），`io.take_over()` 仍会执行。
/// 退出码语义相同；同样必须在 `LocalSet` 上执行。
pub async fn run_rpc_mode_with_host(host: Arc<dyn RpcSessionHost>, io: Arc<dyn RawStdout>) -> i32 {
    io.take_over();
    RpcServer::new(host, io).run().await
}
