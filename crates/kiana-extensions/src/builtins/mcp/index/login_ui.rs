//! 协调 `/mcp login` 的交互与通知。
//! 将 OAuth 回调转发给 TUI 管理器或当前会话的交互界面。

use std::rc::Rc;
use std::sync::Arc;
use std::sync::Mutex;

use kiana_ext_api::types::ExtensionCommandContextApi;
#[cfg(feature = "tui")]
use kiana_ext_api::types::ExtensionMode;
use kiana_ext_api::ui::{ExtensionUIDialogOptions, NotifyKind};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::builtins::mcp::oauth::McpSignInPrompt;
#[cfg(feature = "tui")]
use crate::builtins::mcp::ui::{McpManagerView, McpUi, show_mcp_manager};

#[cfg(feature = "tui")]
use super::lookup_local;
use super::server_actions::sign_in;
use super::state_helpers::find_server;
use super::tool_registration::ensure_discovery_active;
use super::{LocalOnly, McpExtensionOptions, SharedState, lock};

/// TUI 登录页的请求。
pub enum RedirectRequest {
    Redirect {
        url: String,
        signal: CancellationToken,
        reply: tokio::sync::oneshot::Sender<Option<String>>,
    },
}

/// 交互入口共用的回调通道，不经模型或聊天历史。
struct ChannelSignInPrompt {
    sender: mpsc::UnboundedSender<RedirectRequest>,
    authorization_url: Mutex<String>,
    open_url: Arc<dyn Fn(&str) + Send + Sync>,
}

#[async_trait::async_trait]
impl McpSignInPrompt for ChannelSignInPrompt {
    fn show_authorization_url(&self, url: &Url) {
        let href = url.as_str().to_string();
        *self
            .authorization_url
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = href.clone();
        (self.open_url)(&href);
    }

    async fn prompt_for_redirect_url(&self, signal: CancellationToken) -> Option<String> {
        let (reply, receiver) = tokio::sync::oneshot::channel();
        let url = self
            .authorization_url
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        self.sender
            .send(RedirectRequest::Redirect { url, signal, reply })
            .ok()?;
        receiver.await.ok().flatten()
    }
}

pub(super) fn redirect_prompt(
    options: &McpExtensionOptions,
    sender: mpsc::UnboundedSender<RedirectRequest>,
) -> Arc<dyn McpSignInPrompt> {
    let open_url = options
        .open_url
        .clone()
        .unwrap_or_else(|| Arc::new(kiana_core::clipboard::open_browser));
    Arc::new(ChannelSignInPrompt {
        sender,
        authorization_url: Mutex::new(String::new()),
        open_url,
    })
}

/// TUI 登录：管理器视图的登录页。TS: `signInWithUi`。
///
/// `McpSignInPrompt` 要求 `Send + Sync`，而 [`McpManagerView`] 内部是 `Rc`；因此这里起一个
/// 本地任务消费 `RedirectRequest`，在本地线程上调用 `view.redirect_url`，prompt 侧只通过
/// 通道发送请求。`cancel` 同时接到视图的取消键与登录流程的取消信号上。
#[cfg(feature = "tui")]
pub(super) async fn sign_in_with_ui(
    local: &Rc<LocalOnly>,
    state: &SharedState,
    options: &McpExtensionOptions,
    view: &McpManagerView,
    name: &str,
) -> Option<String> {
    let title = format!("Sign in to {name}");
    let cancel = CancellationToken::new();
    let on_cancel: Rc<dyn Fn()> = {
        let cancel = cancel.clone();
        Rc::new(move || cancel.cancel())
    };
    view.status(
        &title,
        "Contacting the authorization server…",
        Some(on_cancel),
    );
    let (sender, mut receiver) = mpsc::unbounded_channel::<RedirectRequest>();
    {
        let view = view.clone();
        let title = title.clone();
        let cancel = cancel.clone();
        tokio::task::spawn_local(async move {
            while let Some(request) = receiver.recv().await {
                let RedirectRequest::Redirect { url, signal, reply } = request;
                let value = view.redirect_url(&title, &url, signal).await;
                let cancel_for_status = cancel.clone();
                let on_cancel: Rc<dyn Fn()> = Rc::new(move || cancel_for_status.cancel());
                view.status(&title, "Connecting…", Some(on_cancel));
                let _ = reply.send(value);
            }
        });
    }
    let prompt = redirect_prompt(options, sender);
    sign_in(local, state, name, prompt, Some(cancel)).await
}

/// 非 TUI 登录的请求。
enum ChatRequest {
    NotifyAndOpen {
        message: String,
        url: String,
    },
    Input {
        title: String,
        placeholder: String,
        signal: CancellationToken,
        reply: tokio::sync::oneshot::Sender<Option<String>>,
    },
}

/// 非 TUI 登录：用 `ctx.ui().notify`/`input` 的 prompt。
struct ChatSignInPrompt {
    name: String,
    sender: mpsc::UnboundedSender<ChatRequest>,
}

#[async_trait::async_trait]
impl McpSignInPrompt for ChatSignInPrompt {
    fn show_authorization_url(&self, url: &Url) {
        let message = format!(
            "Sign in to MCP server \"{}\" in your browser:\n{}",
            self.name,
            url.as_str()
        );
        let _ = self.sender.send(ChatRequest::NotifyAndOpen {
            message,
            url: url.as_str().to_string(),
        });
    }

    async fn prompt_for_redirect_url(&self, signal: CancellationToken) -> Option<String> {
        let (reply, receiver) = tokio::sync::oneshot::channel();
        let title = format!(
            "Waiting for sign-in to \"{}\". If the browser cannot reach this machine, paste the URL it was redirected to.",
            self.name
        );
        self.sender
            .send(ChatRequest::Input {
                title,
                placeholder: "http://127.0.0.1:.../callback?code=...".to_string(),
                signal,
                reply,
            })
            .ok()?;
        receiver.await.ok().flatten()
    }
}

/// 非 TUI 登录。TS: `loginCommand` 的非 `tui` 分支。
///
/// 与 TUI 分支同样的 `Send + Sync` 约束：prompt 通过通道把“通知并打开 URL”与“请求粘贴
/// 回调 URL”两种请求转给本地任务，由本地任务调用 `ctx.ui().notify`/`ctx.ui().input`。
async fn non_tui_login(
    ctx: &Arc<dyn ExtensionCommandContextApi>,
    local: &Rc<LocalOnly>,
    state: &SharedState,
    options: &McpExtensionOptions,
    name: &str,
) -> Option<String> {
    let (sender, mut receiver) = mpsc::unbounded_channel::<ChatRequest>();
    let open_url = options
        .open_url
        .clone()
        .unwrap_or_else(|| Arc::new(kiana_core::clipboard::open_browser));
    {
        let ctx = Arc::clone(ctx);
        tokio::task::spawn_local(async move {
            while let Some(request) = receiver.recv().await {
                match request {
                    ChatRequest::NotifyAndOpen { message, url } => {
                        ctx.ui().notify(&message, Some(NotifyKind::Info));
                        (open_url)(&url);
                    }
                    ChatRequest::Input {
                        title,
                        placeholder,
                        signal,
                        reply,
                    } => {
                        let value = ctx
                            .ui()
                            .input(
                                &title,
                                Some(&placeholder),
                                Some(ExtensionUIDialogOptions {
                                    signal: Some(signal),
                                    timeout: None,
                                }),
                            )
                            .await;
                        let _ = reply.send(value);
                    }
                }
            }
        });
    }
    let prompt: Arc<dyn McpSignInPrompt> = Arc::new(ChatSignInPrompt {
        name: name.to_string(),
        sender,
    });
    sign_in(local, state, name, prompt, None).await
}

/// TUI 登录。返回失败消息。
///
/// 结果由视图闭包写进 `slot`，`show_mcp_manager` 返回后再读出。闭包必须是 `Send`，所以它
/// 只捕获 `Arc<State>`、选项与 token，在视图线程上再用 `lookup_local` 取回 `Rc<LocalOnly>`；
/// 实例已销毁时闭包直接返回，`slot` 保持 `None`（调用方会把它当成成功）。
#[cfg(feature = "tui")]
async fn tui_login(
    ctx: Arc<dyn ExtensionCommandContextApi>,
    token: u64,
    state: SharedState,
    options: Arc<McpExtensionOptions>,
    name: String,
) -> Option<String> {
    let slot: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let slot_manage = Arc::clone(&slot);
    let state_manage = Arc::clone(&state);
    let options_manage = Arc::clone(&options);
    let name_manage = name.clone();
    let manage = move |ui: McpManagerView| {
        let state = Arc::clone(&state_manage);
        let options = Arc::clone(&options_manage);
        let name = name_manage.clone();
        let slot = Arc::clone(&slot_manage);
        async move {
            let Some(local) = lookup_local(token) else {
                return Ok(());
            };
            let failure = sign_in_with_ui(&local, &state, &options, &ui, &name).await;
            *slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = failure;
            Ok(())
        }
    };
    show_mcp_manager(Arc::clone(&ctx), manage).await;
    slot.lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// 登录命令。TS: `loginCommand`。
///
/// 非交互模式直接报错；TUI 用管理器视图的登录页，其它模式用 `ctx.ui()` 的通知与输入框。
/// 登录返回后如果会话已取消就静默返回（上下文已过期）；有失败消息时按“是否取消”选择
/// info/error，否则激活 discovery 并报告拿到多少个工具。
pub(super) async fn login_command(
    ctx: Arc<dyn ExtensionCommandContextApi>,
    local: &Rc<LocalOnly>,
    state: &SharedState,
    options: &Arc<McpExtensionOptions>,
    name: &str,
) {
    if !ctx.has_ui() {
        ctx.ui().notify(
            &format!("Signing in to MCP server \"{name}\" requires interactive mode."),
            Some(NotifyKind::Error),
        );
        return;
    }
    let session = lock(state).session.clone();
    #[cfg(feature = "tui")]
    let failure = if ctx.mode() == ExtensionMode::Tui {
        tui_login(
            Arc::clone(&ctx),
            local.token,
            Arc::clone(state),
            Arc::clone(options),
            name.to_string(),
        )
        .await
    } else {
        non_tui_login(&ctx, local, state, options, name).await
    };
    #[cfg(not(feature = "tui"))]
    let failure = non_tui_login(&ctx, local, state, options, name).await;
    // 会话期间结束（例如登录中），ctx 已过期。
    if session.is_cancelled() {
        return;
    }
    if let Some(failure) = failure {
        let kind = if failure == "Sign-in cancelled." {
            NotifyKind::Info
        } else {
            NotifyKind::Error
        };
        ctx.ui().notify(&failure, Some(kind));
        return;
    }
    ensure_discovery_active(local, state, ctx.as_ref());
    let tools = find_server(state, name)
        .and_then(|server| server.connection)
        .map(|connection| connection.tools().len())
        .unwrap_or(0);
    ctx.ui().notify(
        &format!("Signed in to MCP server \"{name}\" ({tools} tools)."),
        Some(NotifyKind::Info),
    );
}
