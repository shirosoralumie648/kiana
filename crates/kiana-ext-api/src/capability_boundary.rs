//! 宿主为扩展构造的已授权调用边界。

use std::sync::Arc;

use indexmap::IndexMap;
use kiana_agent_core::ThinkingLevel;
use kiana_ai::types::{JsonValue, Model, UserContent};
use kiana_core::event_bus::Unsubscribe;
use kiana_core::mcp_servers::McpServerConfig;

use crate::capabilities::{ExtensionCapabilities, ExtensionCapability, check_capability};
use crate::events::{ExtensionEvent, ExtensionEventKind, ExtensionEventResult, ExtensionHandler};
use crate::tool_result::{ExecOptions, ExecResult};
use crate::types::{
    ExtensionApi, ExtensionContextApi, ProviderRegistration, SendMessageOptions,
    SendUserMessageOptions,
};
use crate::ui::TerminalInputHandler;
use crate::{ExtensionApiError, LocalBoxFuture};

/// 使用宿主批准的权限调用敏感 API。
///
/// 宿主应保留原始 API/上下文的所有权，仅将此边界交给受限扩展。宿主仍负责实例
/// 生命周期、底层 I/O 隔离及真正的进程和网络策略。旧实现自身的失败行为保持其原有契约。
pub struct CapabilityCheckedExtensionApi<'a> {
    api: &'a dyn ExtensionApi,
    granted: &'a ExtensionCapabilities,
    context: Option<&'a dyn ExtensionContextApi>,
}

impl<'a> CapabilityCheckedExtensionApi<'a> {
    /// 绑定宿主的 API 与已审定的授权。扩展提交的清单须先经宿主审核。
    pub fn new(api: &'a dyn ExtensionApi, granted: &'a ExtensionCapabilities) -> Self {
        Self {
            api,
            granted,
            context: None,
        }
    }

    /// 由宿主绑定当前会话上下文，用于环境读取和终端输入注册。
    pub fn with_context(mut self, context: &'a dyn ExtensionContextApi) -> Self {
        self.context = Some(context);
        self
    }

    /// 供同一宿主的文件、网络和资源预算边界使用。
    pub fn check(&self, capability: ExtensionCapability<'_>) -> Result<(), ExtensionApiError> {
        check_capability(self.granted, capability)
    }

    /// 授权后执行 shell 命令。省略的超时使用宿主批准的上限。
    pub async fn exec(
        &self,
        command: &str,
        args: &[String],
        options: Option<ExecOptions>,
    ) -> Result<ExecResult, ExtensionApiError> {
        self.check(ExtensionCapability::ShellExec)?;
        let mut options = options.unwrap_or_default();
        let limit = self.granted.timeout_ms;
        let default_timeout = limit as f64;
        let default_timeout = if default_timeout as u64 > limit {
            default_timeout.next_down()
        } else {
            default_timeout
        };
        let timeout = options.timeout.unwrap_or(default_timeout);
        let timeout_ms = if timeout.is_finite() && timeout > 0.0 {
            timeout.ceil() as u64
        } else {
            0
        };
        self.check(ExtensionCapability::TimeoutMs(timeout_ms))?;
        options.timeout = Some(timeout);
        Ok(self.api.exec(command, args, Some(options)).await)
    }

    /// 按订阅事件可访问的数据与可执行的修改检查能力。回调只接收事件数据，
    /// `ProjectTrust` 由宿主自己的信任流程处理。
    pub fn on(
        &self,
        kind: ExtensionEventKind,
        handler: impl Fn(
            ExtensionEvent,
        ) -> LocalBoxFuture<
            'static,
            Result<Option<ExtensionEventResult>, Box<dyn std::error::Error + Send + Sync>>,
        > + 'static,
    ) -> Result<Unsubscribe, ExtensionApiError> {
        use ExtensionCapability::{
            EnvRead, McpRegister, ProviderIntercept, SessionMutate, ShellExec,
        };
        use ExtensionEventKind::*;

        match kind {
            ProjectTrust => {
                return Err(ExtensionApiError::InvalidSchema {
                    message: "project trust is reserved for the host".into(),
                });
            }
            BeforeProviderRequest
            | BeforeProviderHeaders
            | AfterProviderResponse
            | ProviderStreamEvent => self.check(ProviderIntercept)?,
            UserBash => self.check(ShellExec)?,
            McpServersChange => {
                // 事件携带完整服务配置，含可能用于认证的环境与请求头数据。
                self.check(McpRegister)?;
                self.check(EnvRead)?;
            }
            ResourcesDiscover | SessionBeforeSwitch | SessionBeforeFork | SessionBeforeCompact
            | SessionBeforeTree | Context | ContextWithSystem | CacheWarmingDecision
            | BeforeAgentStart | AgentBeforeSettle | TurnEnd | MessageEnd | ToolCall
            | ToolResult | Input => self.check(SessionMutate)?,
            SessionStart | SessionInfoChanged | SessionCompact | SessionCompactFailed
            | SessionShutdown | SessionTree | AgentStart | AgentEnd | AgentSettled
            | UIPromptStart | UIPromptEnd | TurnStart | MessageStart | MessageUpdate
            | ToolExecutionStart | ToolExecutionUpdate | ToolExecutionEnd | ModelSelect
            | ThinkingLevelSelect => {}
        }
        Ok(self.api.on(
            kind,
            ExtensionHandler::Standard(Arc::new(move |event, _| handler(event))),
        ))
    }

    /// 需要 `ProviderRegister` 能力，检查通过后把 provider 注册转交给底层 API。
    pub fn register_provider(
        &self,
        registration: ProviderRegistration,
    ) -> Result<(), ExtensionApiError> {
        self.check(ExtensionCapability::ProviderRegister)?;
        self.api.register_provider(registration);
        Ok(())
    }

    /// 需要 `ProviderRegister` 能力，检查通过后注销同名 provider。
    pub fn unregister_provider(&self, name: &str) -> Result<(), ExtensionApiError> {
        self.check(ExtensionCapability::ProviderRegister)?;
        self.api.unregister_provider(name);
        Ok(())
    }

    /// 注册配置。宿主在解释凭据、启动 transport 或建立连接时继续检查相应能力。
    pub fn register_mcp_server(
        &self,
        name: &str,
        config: McpServerConfig,
    ) -> Result<(), ExtensionApiError> {
        self.check(ExtensionCapability::McpRegister)?;
        if matches!(&config, McpServerConfig::Stdio(_)) {
            self.check(ExtensionCapability::ShellExec)?;
        }
        self.api.register_mcp_server(name, config);
        Ok(())
    }

    /// 需要 `McpRegister` 能力，检查通过后注销同名 MCP 服务器。
    pub fn unregister_mcp_server(&self, name: &str) -> Result<(), ExtensionApiError> {
        self.check(ExtensionCapability::McpRegister)?;
        self.api.unregister_mcp_server(name);
        Ok(())
    }

    /// 需要 `TerminalRawInput` 能力，且必须绑定上下文（未绑定时返回 `ExtensionApiError::NotInitialized`）；返回退订句柄。
    pub fn on_terminal_input(
        &self,
        handler: TerminalInputHandler,
    ) -> Result<Unsubscribe, ExtensionApiError> {
        self.check(ExtensionCapability::TerminalRawInput)?;
        let context = self.context.ok_or(ExtensionApiError::NotInitialized)?;
        Ok(context.ui().on_terminal_input(handler))
    }

    /// 需要 `EnvRead` 能力，且必须绑定上下文（未绑定时返回 `ExtensionApiError::NotInitialized`）；返回上下文里的 MCP 设置环境变量。
    pub fn read_environment(&self) -> Result<Arc<IndexMap<String, String>>, ExtensionApiError> {
        self.check(ExtensionCapability::EnvRead)?;
        let context = self.context.ok_or(ExtensionApiError::NotInitialized)?;
        Ok(context.mcp_settings_env())
    }

    /// 需要 `SessionMutate` 能力，检查通过后透传给底层 API。
    pub fn send_message(&self, options: SendMessageOptions) -> Result<(), ExtensionApiError> {
        self.check(ExtensionCapability::SessionMutate)?;
        self.api.send_message(options);
        Ok(())
    }

    /// 需要 `SessionMutate` 能力，检查通过后透传给底层 API。
    pub fn send_user_message(
        &self,
        content: UserContent,
        options: Option<SendUserMessageOptions>,
    ) -> Result<(), ExtensionApiError> {
        self.check(ExtensionCapability::SessionMutate)?;
        self.api.send_user_message(content, options);
        Ok(())
    }

    /// 需要 `SessionMutate` 能力，检查通过后透传给底层 API。
    pub fn append_entry(
        &self,
        custom_type: &str,
        data: Option<JsonValue>,
    ) -> Result<(), ExtensionApiError> {
        self.check(ExtensionCapability::SessionMutate)?;
        self.api.append_entry(custom_type, data);
        Ok(())
    }

    /// 需要 `SessionMutate` 能力，检查通过后透传给底层 API。
    pub fn set_session_name(&self, name: &str) -> Result<(), ExtensionApiError> {
        self.check(ExtensionCapability::SessionMutate)?;
        self.api.set_session_name(name);
        Ok(())
    }

    /// 需要 `SessionMutate` 能力，检查通过后透传给底层 API。
    pub fn set_label(&self, entry_id: &str, label: Option<&str>) -> Result<(), ExtensionApiError> {
        self.check(ExtensionCapability::SessionMutate)?;
        self.api.set_label(entry_id, label);
        Ok(())
    }

    /// 需要 `SessionMutate` 能力，检查通过后透传给底层 API。
    pub fn set_active_tools(&self, tool_names: Vec<String>) -> Result<(), ExtensionApiError> {
        self.check(ExtensionCapability::SessionMutate)?;
        self.api.set_active_tools(tool_names);
        Ok(())
    }

    /// 需要 `SessionMutate` 能力，检查通过后透传给底层 API 并返回其结果。
    pub async fn set_model(&self, model: Model) -> Result<bool, ExtensionApiError> {
        self.check(ExtensionCapability::SessionMutate)?;
        Ok(self.api.set_model(model).await)
    }

    /// 需要 `SessionMutate` 能力，检查通过后透传给底层 API。
    pub fn set_thinking_level(&self, level: ThinkingLevel) -> Result<(), ExtensionApiError> {
        self.check(ExtensionCapability::SessionMutate)?;
        self.api.set_thinking_level(level);
        Ok(())
    }
}
