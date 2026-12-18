//! Hooks：在会话与工具生命周期中执行命令、HTTP 请求和 Prompt 处理器。
//!
//! # 这个模块解决什么问题
//!
//! 固定流程只能覆盖内置策略；用户需要在自己的仓库里做审计、格式化、策略拦截、
//! 上下文注入。本模块把 `{ Event: [{ matcher, hooks: [...] }] }` 配置编译成
//! 可执行 handler，并实现**退出码 / JSON 输出契约**、顺序聚合与安全边界。
//!
//! [`crate::PermissionEngine`] 处理权限判断，`kiana-session` 负责会话编排，
//! `kiana-config` 负责配置分层。本模块负责以下三项：
//!
//! 1. 某个事件应该跑哪些 hook、按什么顺序跑；
//! 2. 每个 hook 的 stdin / 退出码 / stdout 怎么解释；
//! 3. 多个 hook 的结果怎么合并成一个 [`HookOutcome`]。
//!
//! # 事件
//!
//! 支持 [`HookEvent`]：
//! `PreToolUse`、`PostToolUse`、`PostToolUseFailure`、`PermissionDenied`、
//! `UserPromptSubmit`、`SessionStart`、`SessionEnd`、`Stop`、`PreCompact`、
//! `PostCompact`、`ConfigChange`、`SubagentStart`、`SubagentStop`、`PermissionRequest`、
//! `Notification`。可匹配字段由 [`HookEvent::metadata`] 定义。
//!
//! | 事件 | matcher 匹配对象 |
//! |---|---|
//! | `PreToolUse` / `PostToolUse` / `PostToolUseFailure` / `PermissionDenied` | `tool_name` |
//! | `SessionStart` / `ConfigChange` | `source` |
//! | `SessionEnd` | `reason` |
//! | `PreCompact` / `PostCompact` | `trigger` |
//! | `UserPromptSubmit` / `Stop` | 无（配置了 matcher 也视为匹配全部） |
//! | `SubagentStart` / `SubagentStop` | `agent_type` |
//! | `PermissionRequest` | `tool_name` |
//! | `Notification` | `notification_type` |
//!
//! # 配置
//!
//! 把下列事件配置放在 settings 的 `hooks` 对象中。用户指南位于仓库的 `docs/wiki/reference/hooks-contract.md`。
//!
//! ```json
//! {
//!   "PreToolUse": [
//!     {
//!       "matcher": "Bash|Write",
//!       "hooks": [
//!         { "type": "command", "command": "scripts/guard.sh", "timeout": 30 },
//!         { "type": "http", "url": "https://policy.example/hook",
//!           "headers": { "Authorization": "Bearer $HOOK_TOKEN" },
//!           "allowedEnvVars": ["HOOK_TOKEN"] }
//!       ]
//!     }
//!   ]
//! }
//! ```
//!
//! - `matcher`：缺省、空串、`*` 和 `.*` 匹配全部。纯标识符（含 `.`、`-`、`:`）
//!   和用 `|` 分隔的标识符列表按精确名称匹配。其它形式在加载时按正则编译。
//!   工具名的精确匹配和正则匹配默认不区分大小写，也接受 `Glob`（`find`）等
//!   工具别名。非工具字段默认区分大小写。非法正则产生诊断并跳过该 matcher 组。
//! - `command` handler：`timeout` 单位是秒（默认 30s）。普通的 `async: true` 钩子
//!   后台运行，要求失败时阻断的钩子同步运行。
//! - `http` handler：同步执行，只允许 `http` / `https`。可省略 `if`、`once` 和
//!   `statusMessage` 以使用默认行为。设置时必须使用相应类型（字符串、布尔值、
//!   字符串），显式 `null` 会产生诊断并跳过该处理器。配置 `async` 或
//!   `asyncRewake` 也会跳过该处理器。`headers` 的值支持
//!   `$VAR` / `${VAR}`，但只有列在 `allowedEnvVars` 里的变量才会被替换，其它引用
//!   替换为空串。URL 与 header 值都会做注入清洗。
//!
//! 所有 handler 可配置 `if`、`once` 和 `statusMessage`。`if` 仅用于
//! `PreToolUse`、`PostToolUse`、`PostToolUseFailure` 和 `PermissionRequest`，语法为
//! `ToolName` 或 `ToolName(content)`。内容中的括号用 `\(` / `\)` 转义，shell 命令
//! 支持 `:*` 前缀匹配和 `*` 通配。`once` 表示首次成功后停止运行，`statusMessage` 提供
//! 执行中的状态文案。command 的 `asyncRewake` 隐含 `async: true`。
//! `enforcement` 默认为 `advisory`，`on_failure` 默认为 `warn`。配置 `enforcing`
//! 或 `on_failure: "block"` 时，执行或输出协议错误会阻断当前操作。
//! `prompt` handler 使用宿主提供的模型执行器，`timeout` 默认 30 秒，`model` 可覆盖会话当前模型。
//!
//! # 执行契约
//!
//! ## stdin
//!
//! 命令从 stdin 读取事件 JSON（[`HookInput`]），HTTP 处理器通过 POST 接收同样的 JSON。
//! 通用字段包括
//! `session_id`、`transcript_path`、`cwd`、`hook_event_name`、`permission_mode`，
//! 以及按事件出现的 `agent_id`、`agent_type`、`tool_name`、`tool_use_id`、
//! `tool_input`、`tool_response`、`error`、`prompt`、`source`、`reason`、`trigger`、
//! `custom_instructions`、`file_path`、`stop_hook_active`、`last_assistant_message`、
//! `agent_transcript_path`、`message`、`title`、`notification_type`、`permission_suggestions`。
//! `cwd` 与进程工作目录都固定为项目根（`HookRunnerConfig::project_root`）。
//!
//! ## 退出码
//!
//! | 退出码 | 行为 |
//! |---|---|
//! | `0` | 成功；解析 stdout（普通钩子可返回纯文本） |
//! | `2` | 阻塞；stderr 作为模型可见错误；审计记为 blocked |
//! | 其它 | 记录警告，按失败策略继续或拒绝 |
//! | 超时 | 终止子进程，按失败策略继续或拒绝 |
//!
//! 退出码 2 的“阻塞”按事件解释：`PreToolUse` 拒绝工具调用，`UserPromptSubmit`
//! 阻止提交，`Stop` 阻止结束回合，`PreCompact` 阻止压缩，`ConfigChange` 可阻止应用配置变更。
//! `PostToolUse` / `PostToolUseFailure` / `PermissionDenied` 把 stderr 作为模型反馈。
//! `SessionStart` / `SessionEnd` / `PostCompact` 忽略阻塞，只记警告。
//! `SubagentStop` / `PermissionRequest` 的退出码 2 按阻塞处理，
//! `SubagentStart` / `Notification` 忽略阻塞语义，只记警告。
//!
//! ## stdout JSON
//!
//! `0` 退出的 stdout 以 `{` 开头时按 JSON 解析，支持：
//! `continue`、`stopReason`、`suppressOutput`、`systemMessage`、
//! `hookSpecificOutput.hookEventName` / `permissionDecision` /
//! `permissionDecisionReason` / `updatedInput` / `additionalContext`；
//! 以及通用 `decision` / `reason`。失败关闭的钩子拒绝畸形 JSON。Prompt 返回
//! `ok: true` 时只有 `PermissionRequest` 会签发 `Allow`。
//!
//! # 顺序与聚合
//!
//! - 来源执行顺序为 `local → project → user → managed`（[`HookSource::priority`]）。
//! - 同一来源内按配置声明顺序执行（先 matcher 组顺序，再组内 `hooks` 顺序）；
//! - 决策按 `deny > ask > allow > passthrough` 合并，任一 deny 胜出；
//! - `updatedInput` **整体替换**当前工具参数，并顺序传给后续 hook：第二个 hook
//!   的 stdin 里看到的是第一个 hook 改写后的 `tool_input`；
//! - 可在后台执行的命令进入有界队列，最多同时运行 8 个并等待 32 个。失败关闭的
//!   命令同步完成。调用 [`HookRunner::shutdown`] 可取消并回收后台任务；
//! - 每轮（[`HookTurnState`]）的普通 deny 超过上限后降级为 `ask` 并告警。
//!   `Managed`、`Policy` 和失败关闭的拒绝免于此上限；
//!
//! 接线顺序必须是「hook 改写 → 权限判断 → 执行」：`updatedInput` 不能绕过
//! [`crate::PermissionEngine`] 的 deny。
//!
//! # 安全边界
//!
//! - 项目未受信时丢弃 `Project` / `Local` 来源的 hooks。`Managed` / `Policy` 来源无需审批。
//! - **策略配置变更**在 `ConfigChange` 的 `source` 为 `policy_settings` 时忽略普通
//!   hook 决策并记录警告，显式配置失败关闭的拒绝仍会阻断变更。
//! - **环境变量白名单**：command hook 只拿到 [`DEFAULT_HOOK_ENV_ALLOWLIST`] 中的变量，
//!   以及本模块注入的 `KIANA_PROJECT_DIR` / `KIANA_HOOK_EVENT` /
//!   `KIANA_HOOK_SOURCE` / `KIANA_HOOK_DEPTH`；API key 等默认不可见；
//! - **cwd 固定**：进程工作目录与 JSON `cwd` 都是项目根；
//! - **输出 64KB 截断**：stdout / stderr / HTTP body 单流最多保留
//!   [`MAX_HOOK_OUTPUT_BYTES`] 字节，超出部分继续读走但丢弃；
//! - **进程组**：Unix 上 command hook 在独立进程组中运行，超时对 `-pid` 发
//!   `SIGKILL`，并带取消保护（future 被 drop 时同样清理）；
//! - **SSRF**：HTTP handler 只接受 http/https，拒绝私网、链路本地、CGNAT 与云
//!   元数据地址，**允许 loopback**；DNS 解析在 connect 时校验（自定义
//!   `reqwest::dns::Resolve`）；普通钩子的重定向逐跳校验 URL，跨源时剥离自定义
//!   header 和请求体。失败关闭的 HTTP 钩子直接拒绝非 2xx 响应。
//! - **递归深度**：`HookTurnState::depth` 超过 `HookRunnerConfig::max_depth` 时返回
//!   [`HookError::RecursionLimit`]；command hook 子进程拿到 `KIANA_HOOK_DEPTH`
//!   （当前深度 + 1），由被 hook 启动的 Kiana 进程续接；
//! - **additionalContext 注入**：使用 [`HookOutcome::additional_context_xml`] 做
//!   XML 转义（`&` / `<` / `>`），不要直接把原始字符串拼进 prompt。
//!
//! # 一次典型调用
//!
//! ```
//! use std::path::PathBuf;
//! use serde_json::json;
//! use kiana_policy::hooks::{
//!     HookEvent, HookInput, HookRegistry, HookRunner, HookRunnerConfig, HookSource,
//!     HooksConfig,
//! };
//!
//! # async fn run() -> Result<(), kiana_policy::hooks::HookError> {
//! let load = HooksConfig::from_value(&json!({
//!     "PreToolUse": [{
//!         "matcher": "Bash",
//!         "hooks": [{ "type": "command", "command": "true" }]
//!     }]
//! }));
//! let mut registry = HookRegistry::new();
//! registry.add_source(HookSource::User, load, true);
//!
//! let runner = HookRunner::new(registry, HookRunnerConfig::new(PathBuf::from("/tmp")))?;
//! let input = HookInput::new(HookEvent::PreToolUse, "session", "/tmp")
//!     .with_tool_call("bash", json!({ "command": "ls" }));
//! let outcome = runner.run_event(&input).await?;
//! assert_eq!(outcome.runs.len(), 1);
//! assert!(!outcome.is_denied());
//! # Ok(())
//! # }
//! ```
//!
//! # 边界与失败模式
//!
//! - 配置解析是**宽松**的：未知事件、坏 matcher、坏 handler 都变成
//!   [`HookConfigDiagnostic`] 并跳过，不会让整个配置文件失效。
//! - 单个 hook 的 spawn 失败、非零退出、超时、非法 JSON 都不返回 `Err`；它们进入
//!   [`HookOutcome::warnings`] 与审计，配置失败关闭时另返回 `Deny`。只有递归超限、
//!   缺少必要事件字段、HTTP 策略正则非法等**调用方错误**返回 [`HookError`]。
//! - `HookRunner` 不持有全局状态；`HookTurnState` 由调用方按“回合”创建并在同一
//!   回合内复用。事件之间（例如 `PreToolUse` 与 `Stop`）是否共享 deny 计数由调用方
//!   决定；默认建议一轮一个 state。

mod audit;
mod command;
mod config;
mod error;
mod event;
mod http;
mod if_condition;
mod input;
mod matcher;
mod output;
mod prompt;
mod runner;
mod ssrf;
pub mod trust;

pub use audit::{HookAuditOutcome, HookAuditRecord, HookAuditSink, HookHandlerKind, NoopAuditSink};
pub use command::{CappedOutput, DEFAULT_HOOK_ENV_ALLOWLIST, MAX_HOOK_OUTPUT_BYTES};
pub use config::{
    CommandHookConfig, DEFAULT_COMMAND_TIMEOUT, DEFAULT_HTTP_TIMEOUT, HookConfigDiagnostic,
    HookConfigLoad, HookEnforcement, HookFailurePolicy, HookHandlerConfig, HookMatcherGroup,
    HooksConfig, HttpHookConfig,
};
pub use error::{HookConfigError, HookError};
pub use event::{HookDecision, HookEvent, HookSource};
pub use http::HttpHookPolicy;
pub use if_condition::{IF_SUPPORTED_EVENTS, IfCondition, IfConditionError, event_supports_if};
pub use input::{HookInput, POLICY_SETTINGS_SOURCE};
pub use matcher::{HookMatcher, MatcherError};
pub use output::{
    HookJsonOutput, HookSpecificOutput, ParsedStdout, escape_additional_context, parse_stdout,
};
pub use prompt::{
    DEFAULT_PROMPT_TIMEOUT, PromptHookConfig, PromptHookError, PromptHookExecutor,
    PromptHookFuture, PromptHookRequest, PromptHookResponse, PromptHookStatus,
};
pub use runner::{
    DEFAULT_MAX_DENIES_PER_TURN, DEFAULT_MAX_HOOK_DEPTH, HOOK_DEPTH_ENV, HookOutcome, HookRegistry,
    HookRunRecord, HookRunner, HookRunnerConfig, HookTurnState, current_hook_depth,
};
pub use trust::{HookTrust, HookTrustStatus, TrustHasher};
