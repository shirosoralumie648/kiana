//! 会话的公开数据类型和技能块解析。
//! 供 AgentSession 门面与调用方共享会话配置、事件、状态和错误。

use super::*;

// ============================================================================
// Skill Block Parsing
// ============================================================================

/// Parsed skill block from a user message.
///
/// TS: `agent-session.ts#ParsedSkillBlock`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedSkillBlock {
    /// 技能名。
    pub name: String,
    /// `SKILL.md` 路径。
    pub location: String,
    /// 技能正文。
    pub content: String,
    /// 技能块之后的可选用户消息（`trim()` 后非空）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_message: Option<String>,
}

/// Parse a skill block from message text.
///
/// TS: `agent-session.ts#parseSkillBlock`。正则逐字：
/// `^<skill name="([^"]+)" location="([^"]+)">\n([\s\S]*?)\n<\/skill>(?:\n\n([\s\S]+))?$`
pub fn parse_skill_block(text: &str) -> Option<ParsedSkillBlock> {
    static PATTERN: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let pattern = PATTERN.get_or_init(|| {
        regex::Regex::new(
            r#"(?s)^<skill name="([^"]+)" location="([^"]+)">\n(.*?)\n</skill>(?:\n\n(.+))?$"#,
        )
        .expect("valid skill block pattern")
    });
    let captures = pattern.captures(text)?;
    Some(ParsedSkillBlock {
        name: captures.get(1)?.as_str().to_string(),
        location: captures.get(2)?.as_str().to_string(),
        content: captures.get(3)?.as_str().to_string(),
        user_message: captures
            .get(4)
            .map(|value| js_trim(value.as_str()).to_string())
            .filter(|value| !value.is_empty()),
    })
}

/// `std::io::Error` → Node fs 异常 message（`ENOENT: no such file or directory, open '<path>'`）。
///
/// 调用方只读取 `error.message`，errno 文案属当前稳定契约，改动需同步测试。
pub(super) fn node_fs_error_message(syscall: &str, path: &str, error: &std::io::Error) -> String {
    // Node/libuv 在 read 阶段的 EISDIR 不带路径（`EISDIR: illegal operation on a directory, read`）。
    if syscall == "read" && error.kind() == std::io::ErrorKind::IsADirectory {
        return "EISDIR: illegal operation on a directory, read".to_string();
    }
    #[cfg(unix)]
    let mapped = error.raw_os_error().and_then(|raw| {
        const UNIX_ERRNO: [(i32, &str, &str); 16] = [
            (1, "EPERM", "operation not permitted"),
            (2, "ENOENT", "no such file or directory"),
            (13, "EACCES", "permission denied"),
            (17, "EEXIST", "file already exists"),
            (20, "ENOTDIR", "not a directory"),
            (21, "EISDIR", "illegal operation on a directory"),
            (24, "EMFILE", "too many open files"),
            (28, "ENOSPC", "no space left on device"),
            (30, "EROFS", "read-only file system"),
            (36, "ENAMETOOLONG", "name too long"),
            (40, "ELOOP", "too many symbolic links encountered"),
            (75, "EOVERFLOW", "value too large for defined data type"),
            (95, "EOPNOTSUPP", "operation not supported on socket"),
            (116, "ESTALE", "stale file handle"),
            (122, "EDQUOT", "disk quota exceeded"),
            (0, "", ""),
        ];
        UNIX_ERRNO
            .iter()
            .find(|entry| entry.0 == raw)
            .map(|entry| (entry.1, entry.2))
    });
    #[cfg(not(unix))]
    let mapped: Option<(&str, &str)> = None;
    let (code, description) = mapped.unwrap_or_else(|| match error.kind() {
        std::io::ErrorKind::NotFound => ("ENOENT", "no such file or directory"),
        std::io::ErrorKind::PermissionDenied => ("EACCES", "permission denied"),
        std::io::ErrorKind::AlreadyExists => ("EEXIST", "file already exists"),
        _ => ("UNKNOWN", "unknown error"),
    });
    if code == "UNKNOWN" {
        return error.to_string();
    }
    format!("{code}: {description}, {syscall} '{path}'")
}

/// JS `String.prototype.trim` 的空白语义：字符集是 ECMAScript 的 WhiteSpace +
/// LineTerminator（含 U+FEFF，不含 U+0085），与 Rust 的 `char::is_whitespace` 不同，
/// 因此显式列出字符而不是用 `char::is_whitespace`。
pub(super) fn js_trim(text: &str) -> &str {
    text.trim_matches(|character: char| {
        matches!(
            character,
            '\t' | '\n'
                | '\u{000B}'
                | '\u{000C}'
                | '\r'
                | ' '
                | '\u{00A0}'
                | '\u{1680}'
                | '\u{2000}'
                ..='\u{200A}'
                    | '\u{2028}'
                    | '\u{2029}'
                    | '\u{202F}'
                    | '\u{205F}'
                    | '\u{3000}'
                    | '\u{FEFF}'
        )
    })
}

/// `Object.fromEntries(Object.entries(headers).filter(([, v]) => v !== null))`。
///
/// TS: `agent-session.ts#withoutDeletedHeaders`。
pub(super) fn without_deleted_headers(headers: Option<ProviderHeaders>) -> Option<ProviderHeaders> {
    headers.map(|headers| {
        headers
            .into_iter()
            .filter_map(|(name, value)| value.map(|value| (name, Some(value))))
            .collect()
    })
}

/// `Σ estimateTokens(m)`。
///
/// TS: `agent-session.ts#estimateMessagesTokens`。
pub(super) fn estimate_messages_tokens(messages: &[AgentMessage]) -> u64 {
    messages.iter().map(estimate_tokens).sum()
}

// ============================================================================
// Public types
// ============================================================================

/// An automatic backend fallback observed by a live session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxDegradedEvent {
    pub policy: String,
    pub expected: String,
    pub actual: String,
    pub unprotected_subpaths: Vec<String>,
}

/// Session-specific events that extend the core [`AgentEvent`].
///
/// TS: `agent-session.ts#AgentSessionEvent`。字段顺序与 `JSON.stringify` 的键序一致；
/// `None` 字段按 TS 的 `undefined` 省略。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
#[allow(clippy::large_enum_variant)]
pub enum AgentSessionEvent {
    /// An explicitly configured sandbox fell back to a weaker backend.
    #[serde(rename = "sandbox_degraded")]
    SandboxDegraded(SandboxDegradedEvent),
    /// `agent_start`。
    #[serde(rename = "agent_start")]
    AgentStart,
    /// `agent_end`（带 `willRetry`）。
    #[serde(rename = "agent_end")]
    AgentEnd {
        /// 本次 run 的消息。
        messages: Vec<AgentMessage>,
        /// 是否会自动重试。
        will_retry: bool,
    },
    /// `agent_settled`。
    #[serde(rename = "agent_settled")]
    AgentSettled {
        /// 是否因中止而结束。
        aborted: bool,
    },
    /// `queue_update`。
    #[serde(rename = "queue_update")]
    QueueUpdate {
        /// 排队中的 steering 文本。
        steering: Vec<String>,
        /// 排队中的 follow-up 文本。
        follow_up: Vec<String>,
    },
    /// `compaction_start`。
    #[serde(rename = "compaction_start")]
    CompactionStart {
        /// 触发原因。
        reason: CompactionReason,
    },
    /// `compaction_end`。
    #[serde(rename = "compaction_end")]
    CompactionEnd {
        /// 触发原因。
        reason: CompactionReason,
        /// 压缩结果（失败/取消时省略）。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<CompactionResult>,
        /// 是否被取消/中止。
        aborted: bool,
        /// 是否会在压缩后重试。
        will_retry: bool,
        /// 失败文本。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error_message: Option<String>,
    },
    /// `condensation`：手动压缩的收敛观测结果。
    ///
    /// `compact()` 在提交压缩后以 token 下降并稳定为判据发出该事件；超时/失败时
    /// `event.phase` 为 `failed`。UI 与 RPC 都应展示 `saved_tokens`，而不是只报告
    /// “压缩完成”。
    #[serde(rename = "condensation")]
    Condensation {
        /// 观测事件。
        event: CondensationEvent,
    },
    /// 开始处理一批匹配同一事件的 hooks。
    #[serde(rename = "hook_started")]
    HookStarted {
        /// 事件名（`PreToolUse` 等）。
        hook_event: String,
        /// 配置中的执行状态文案。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status_message: Option<String>,
    },
    /// 完成处理同一批 hooks。
    #[serde(rename = "hook_finished")]
    HookFinished {
        /// 与 `HookStarted` 对应的事件名。
        hook_event: String,
    },
    /// `hook_notification`：hook 产生的用户可见消息。
    ///
    /// `level` 为 `"info"`（hook 的 `systemMessage`）或 `"warning"`（非阻塞警告：
    /// exit 1、超时、非法 JSON、HTTP 非 2xx、SSRF/白名单拒绝等）。`hook_event` 是
    /// 触发消息的事件名。`suppressOutput: true` 时 `systemMessage` 不产生 info 消息，
    /// 但 warning 仍会发出——诊断信息不应被 hook 隐藏。
    #[serde(rename = "hook_notification")]
    HookNotification {
        /// 消息文本。
        message: String,
        /// 级别：`info` / `warning`。
        level: String,
        /// 事件名（`PreToolUse` 等）。
        hook_event: String,
    },
    /// 一次外部配置变更已被处理（S7b）。
    ///
    /// `source` 与 `ConfigChange` hook stdin 的 `source` 一致；`applied` 为假时
    /// `block_reason` 给出原因（hook 阻止、项目未受信等）。
    #[serde(rename = "config_changed")]
    ConfigChanged {
        file: String,
        source: String,
        keys: Vec<String>,
        applied: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        block_reason: Option<String>,
    },
    /// `entry_appended`。
    #[serde(rename = "entry_appended")]
    EntryAppended {
        /// 新增条目。
        entry: SessionEntry,
    },
    /// `session_info_changed`。
    #[serde(rename = "session_info_changed")]
    SessionInfoChanged {
        /// 会话名；清除时省略。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// `thinking_level_changed`。
    #[serde(rename = "thinking_level_changed")]
    ThinkingLevelChanged {
        /// 新的 thinking level。
        level: ModelThinkingLevel,
    },
    /// `auto_retry_start`。
    #[serde(rename = "auto_retry_start")]
    AutoRetryStart {
        /// 第几次尝试。
        attempt: u64,
        /// 最大次数。
        max_attempts: u64,
        /// 退避毫秒。
        delay_ms: u64,
        /// 错误文本。
        error_message: String,
    },
    /// The current run switched to another model after consecutive overload responses.
    #[serde(rename = "fallback_model_switched")]
    FallbackModelSwitched {
        from: String,
        to: String,
        reason: String,
        attempts: u32,
        warning: String,
    },
    /// `auto_retry_end`。
    #[serde(rename = "auto_retry_end")]
    AutoRetryEnd {
        /// 是否成功。
        success: bool,
        /// 尝试次数。
        attempt: u64,
        /// 最终错误（失败时）。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        final_error: Option<String>,
    },
    /// `summarization_retry_scheduled`。
    #[serde(rename = "summarization_retry_scheduled")]
    SummarizationRetryScheduled {
        /// 第几次尝试。
        attempt: u64,
        /// 最大次数。
        max_attempts: u64,
        /// 退避毫秒。
        delay_ms: u64,
        /// 错误文本。
        error_message: String,
    },
    /// `summarization_retry_attempt_start`。
    #[serde(rename = "summarization_retry_attempt_start")]
    SummarizationRetryAttemptStart {
        /// 来源（`branchSummary` / `compaction`）。
        source: SummarizationRetrySource,
        /// 压缩原因（仅 `source: "compaction"`）。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<CompactionReason>,
    },
    /// `summarization_retry_finished`。
    #[serde(rename = "summarization_retry_finished")]
    SummarizationRetryFinished,
    /// `bash_execution_update`。
    #[serde(rename = "bash_execution_update")]
    BashExecutionUpdate {
        /// 可选标识。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        /// 输出增量。
        delta: String,
    },
    /// `permission_requested`：一次 `Ask` 即将询问用户。
    ///
    /// `summary` 是脱敏后的参数摘要；`target` 是命令前缀/路径/工具名。事件里不出现
    /// secret 明文，完整命令只在审批 UI 中展示。
    #[serde(rename = "permission_requested")]
    PermissionRequested {
        /// 工具名。
        tool_name: String,
        /// 动作类别（`read`/`write`/`execute`/...）。
        action: String,
        /// 脱敏后的参数摘要。
        summary: String,
        /// 目标摘要（命令前缀/路径/工具名）。
        target: String,
        /// 为什么要询问（模式/规则/安全策略）。
        reason: String,
        /// P3：审批 Broker 的 approvalId（主会话即时 UI 为 None）。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        approval_id: Option<String>,
    },
    /// `permission_decided`：用户对一次 `Ask` 做出了选择。
    #[serde(rename = "permission_decided")]
    PermissionDecided {
        /// 工具名。
        tool_name: String,
        /// `allow-once` / `allow-always` / `reject`。
        decision: String,
        /// `allow-always` 的作用域：`session` / `local` / `project`。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope: Option<String>,
        /// 用户给出的拒绝原因。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        /// 目标摘要。
        target: String,
        /// P3：审批 Broker 的 approvalId（主会话即时 UI 为 None）。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        approval_id: Option<String>,
    },
    /// `permission_denied`：一次调用最终被拒绝（策略或用户）。
    #[serde(rename = "permission_denied")]
    PermissionDenied {
        /// 工具名。
        tool_name: String,
        /// 拒绝原因（会回传给模型）。
        reason: String,
        /// 目标摘要。
        target: String,
    },
    /// `turn_start`。
    #[serde(rename = "turn_start")]
    TurnStart,
    /// `turn_end`。
    #[serde(rename = "turn_end")]
    TurnEnd {
        /// 本 turn 的最终消息。
        message: AgentMessage,
        /// 工具结果消息。
        tool_results: Vec<ToolResultMessage>,
    },
    /// `message_start`。
    #[serde(rename = "message_start")]
    MessageStart {
        /// 消息。
        message: AgentMessage,
    },
    /// `message_update`。
    ///
    /// 字段顺序同 TS 的 `{ type, message, assistantMessageEvent }`（serde 按声明顺序输出）。
    #[serde(rename = "message_update")]
    MessageUpdate {
        /// 消息。
        message: AgentMessage,
        /// provider 风格的 assistant 流事件。
        assistant_message_event: kiana_ai::types::AssistantMessageEvent,
    },
    /// `message_end`。
    #[serde(rename = "message_end")]
    MessageEnd {
        /// 消息。
        message: AgentMessage,
    },
    /// `tool_execution_start`。
    #[serde(rename = "tool_execution_start")]
    ToolExecutionStart {
        /// 调用 id。
        tool_call_id: String,
        /// 工具名。
        tool_name: String,
        /// 参数。
        args: serde_json::Value,
        /// 嵌套调用时指向父调用。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_tool_call_id: Option<String>,
    },
    /// `tool_execution_update`。
    #[serde(rename = "tool_execution_update")]
    ToolExecutionUpdate {
        /// 调用 id。
        tool_call_id: String,
        /// 工具名。
        tool_name: String,
        /// 参数。
        args: serde_json::Value,
        /// 部分结果。
        partial_result: serde_json::Value,
        /// 嵌套调用时指向父调用。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_tool_call_id: Option<String>,
    },
    /// `tool_execution_end`。
    #[serde(rename = "tool_execution_end")]
    ToolExecutionEnd {
        /// 调用 id。
        tool_call_id: String,
        /// 工具名。
        tool_name: String,
        /// 结果。
        result: serde_json::Value,
        /// 是否错误。
        is_error: bool,
        /// 工具执行耗时（毫秒）。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<f64>,
        /// 嵌套调用时指向父调用。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_tool_call_id: Option<String>,
    },
}

/// `summarization_retry_attempt_start` 的 `source`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SummarizationRetrySource {
    /// `"branchSummary"`。
    #[serde(rename = "branchSummary")]
    BranchSummary,
    /// `"compaction"`。
    #[serde(rename = "compaction")]
    Compaction,
}

/// Listener function for agent session events.
///
/// TS: `agent-session.ts#AgentSessionEventListener`。
pub type AgentSessionEventListener = Arc<dyn Fn(&AgentSessionEvent) + Send + Sync>;

/// 取消订阅句柄（TS 的 `subscribe()` 返回值）。只有显式调用才退订。
pub type AgentSessionUnsubscribe = Box<dyn Fn() + Send + Sync>;

/// `ExtensionBindings`。
///
/// TS: `agent-session.ts#ExtensionBindings`。Rust 侧的所有回调都已带 `Send + Sync`。
#[derive(Clone, Default)]
pub struct ExtensionBindings {
    /// 交互式 UI 上下文。
    pub ui_context: Option<Arc<dyn ExtensionUiContext>>,
    /// 运行模式。
    pub mode: Option<ExtensionMode>,
    /// 命令上下文动作（newSession/fork/...）。
    pub command_context_actions: Option<ExtensionCommandContextActions>,
    /// 中止处理。
    pub abort_handler: Option<Arc<dyn Fn() + Send + Sync>>,
    /// 优雅关闭处理。
    pub shutdown_handler: Option<ShutdownHandler>,
    /// 扩展错误监听。
    pub on_error: Option<ExtensionErrorListener>,
}

/// The user-facing text and stable identity of an entry in the agent queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedUserMessage {
    pub id: PendingMessageId,
    pub text: String,
}

/// `QueuedInputDisposition`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueuedInputDisposition {
    /// 被扩展处理。
    Handled,
    /// 已排队。
    Queued,
}

/// `PromptDisposition`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptDisposition {
    /// 被扩展处理。
    Handled,
    /// 已排队。
    Queued,
    /// 已开始 run。
    Started,
}

/// Options for `AgentSession.prompt()`.
///
/// TS: `agent-session.ts#PromptOptions`。
#[derive(Clone, Default)]
pub struct PromptOptions {
    /// 是否展开扩展命令 / skill 命令 / prompt 模板（默认 true）。
    pub expand_prompt_templates: Option<bool>,
    /// 图片附件。
    pub images: Option<Vec<ImageContent>>,
    /// 流式期间的排队方式。
    pub streaming_behavior: Option<StreamingBehavior>,
    /// 输入来源（默认 `interactive`）。
    pub source: Option<InputSource>,
    /// RPC 的 preflight 回调。
    pub preflight_result: Option<Arc<dyn Fn(PromptDisposition) + Send + Sync>>,
}

/// Options for model/thinking mutations.
///
/// TS: `agent-session.ts#ModelMutationOptions`。
#[derive(Clone, Copy, Default)]
pub struct ModelMutationOptions {
    /// 是否写入全局默认值（默认仅会话内）。
    pub persist: Option<bool>,
}

/// Result from `cycleModel()`.
///
/// TS: `agent-session.ts#ModelCycleResult`。
#[derive(Debug, Clone, PartialEq)]
pub struct ModelCycleResult {
    /// 新模型。
    pub model: Model,
    /// 新的 thinking level。
    pub thinking_level: ModelThinkingLevel,
    /// 是否在 scoped 模型间循环。
    pub is_scoped: bool,
}

/// `routedModel` 的返回值（`thinkingLevel` 可缺省）。
///
/// TS: `agent-session.ts#routedModel` 的返回类型。
#[derive(Debug, Clone, PartialEq)]
pub struct RoutedModel {
    /// 产生最新响应的物理模型。
    pub model: Model,
    /// 该响应的 thinking level；消息没有记录时为 `None`（TS 的 `undefined`）。
    pub thinking_level: Option<ModelThinkingLevel>,
}

/// 作用域模型（`--models` 的条目）。
///
/// TS: `Array<{ model: Model; thinkingLevel?: ThinkingLevel }>`。
#[derive(Debug, Clone, PartialEq)]
pub struct ScopedModel {
    /// 模型。
    pub model: Model,
    /// 可选的 thinking level。
    pub thinking_level: Option<ModelThinkingLevel>,
}

/// Session statistics for `/session`.
///
/// TS: `agent-session.ts#SessionStats`。键序固定（ca-rpc-print.md §2.5.4）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStats {
    /// 会话文件路径。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_file: Option<String>,
    /// 会话 id。
    pub session_id: String,
    /// 用户消息数。
    pub user_messages: u64,
    /// assistant 消息数。
    pub assistant_messages: u64,
    /// 工具调用数。
    pub tool_calls: u64,
    /// 工具结果数。
    pub tool_results: u64,
    /// 消息总数。
    pub total_messages: u64,
    /// 累计 token。
    pub tokens: SessionStatsTokens,
    /// 累计成本。
    pub cost: f64,
    /// 上下文用量。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_usage: Option<kiana_ext_api::types::ContextUsage>,
}

/// [`SessionStats`] 的 `tokens`。
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStatsTokens {
    /// 输入 token。
    pub input: f64,
    /// 输出 token。
    pub output: f64,
    /// 缓存读 token。
    pub cache_read: f64,
    /// 缓存写 token。
    pub cache_write: f64,
    /// 总计。
    pub total: f64,
}

/// `navigateTree()` 的结果。
///
/// TS: `{ editorText?: string; cancelled: boolean; aborted?: boolean; summaryEntry?: BranchSummaryEntry }`。
#[derive(Debug, Clone, Default)]
pub struct TreeNavigationResult {
    /// 目标为用户消息时的文本。
    pub editor_text: Option<String>,
    /// 是否取消。
    pub cancelled: bool,
    /// 是否因中止取消。
    pub aborted: Option<bool>,
    /// 新增的分支摘要条目。
    pub summary_entry: Option<SessionEntry>,
}

/// `navigateTree()` 的选项。
#[derive(Debug, Clone, Default)]
pub struct NavigateTreeOptions {
    /// 是否总结被放弃分支。
    pub summarize: Option<bool>,
    /// 自定义摘要指令。
    pub custom_instructions: Option<String>,
    /// 是否用自定义指令替换默认 prompt。
    pub replace_instructions: Option<bool>,
    /// 摘要条目的标签。
    pub label: Option<String>,
}

/// 会话的计划状态，供跟踪工具、pruning 保护与压缩恢复使用。
///
/// 从 `kiana.plan.state` 或旧 `plan-mode` 条目恢复。
/// 宿主也可以直接调用 [`AgentSession::set_plan_state`]。`content` 缺省时从 `path`
/// 读取（相对路径按会话 cwd 解析）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionPlanState {
    /// plan 文件路径（支持 `local://` 前缀）。
    pub path: Option<String>,
    /// plan 内容；`None` 时按 `path` 读取。
    pub content: Option<String>,
    /// 是否处于 plan mode。
    pub plan_mode: bool,
    /// plan 是否已获批准。
    pub approved: bool,
    /// 模型给出的计划步骤，保持原始顺序。
    pub steps: Vec<PlanStep>,
    /// 首次写入版本化状态时分配的计划标识。
    pub plan_id: Option<String>,
    /// 计划状态版本，未写入版本化状态时为 0。
    pub revision: u64,
    /// 进入计划模式前的权限模式。
    pub pre_plan_mode: Option<PermissionMode>,
    /// 最近一次更新的 Unix 毫秒时间戳。
    pub updated_at: Option<i64>,
    /// 最近一次更新提供的说明。
    pub explanation: Option<String>,
}

impl SessionPlanState {
    /// 转成压缩恢复输入。
    pub fn recovery(&self) -> PlanRecovery {
        PlanRecovery {
            path: self.path.clone(),
            content: self.content.clone(),
            plan_mode: self.plan_mode,
            approved: self.approved,
            steps: self
                .steps
                .iter()
                .map(|step| kiana_compaction::recovery::PlanRecoveryStep {
                    step: step.step.clone(),
                    status: step.status.as_str().to_string(),
                })
                .collect(),
            ..PlanRecovery::default()
        }
    }

    /// pruning 保护的 active plan 路径列表。
    pub fn prune_paths(&self) -> Vec<String> {
        self.path.iter().cloned().collect()
    }
}

/// `AgentSessionConfig`。
///
/// TS: `agent-session.ts#AgentSessionConfig`。
pub struct AgentSessionConfig {
    /// Agent 实例。
    pub agent: Agent,
    /// 会话管理器。
    pub session_manager: SessionManager,
    /// 设置管理器。
    pub settings_manager: SettingsManager,
    /// 工作目录。
    pub cwd: String,
    /// `--models` 的作用域模型。
    pub scoped_models: Vec<ScopedModel>,
    /// 资源加载器。
    pub resource_loader: Arc<dyn ResourceLoader>,
    /// SDK 自定义工具。
    pub custom_tools: Vec<ToolDefinition>,
    /// 模型/认证运行时。
    pub model_runtime: ModelRuntime,
    /// 缓存预热器。
    pub cache_warmer: Option<CacheWarmer>,
    /// 初始激活的内建工具名（默认 read/bash/edit/write）。
    pub initial_active_tool_names: Option<Vec<String>>,
    /// 初始工具是否来自 `defaultTools` 设置。
    pub uses_default_tools: Option<bool>,
    /// `+name`/`-name` 修正项。
    pub default_tool_modifiers: Vec<String>,
    /// `--tools` 允许列表（名字或 `*` 模式）。
    pub allowed_tool_names: Option<Vec<String>>,
    /// `--exclude-tools` 拒绝列表。
    pub excluded_tool_names: Option<Vec<String>>,
    /// 仅供宿主调用的工具名，缺省为空。
    pub host_only_tool_names: Vec<String>,
    /// 本会话的结构化输出契约，缺省为 `None`，仅保存在内存中。
    pub structured_output_schema: Option<JsonValue>,
    /// 覆盖基础工具。
    pub base_tools_override: Option<IndexMap<String, AgentTool>>,
    /// 可变 runner 引用（供 Agent 钩子读取当前 runner）。
    pub extension_runner_ref: Option<Arc<Mutex<Option<Arc<ExtensionRunner>>>>>,
    /// 扩展绑定时发出的 `session_start` 元数据。
    pub session_start_event: Option<SessionStartEvent>,
    /// 显式记忆接线选项，优先于会话开关、settings 和环境变量。
    pub memory: Option<MemoryWiringOptions>,
    /// 会话级记忆开关，覆盖 settings 和环境变量。
    pub memory_enabled_override: Option<bool>,
    /// 显式记忆写入审批策略。
    pub memory_writes: Option<MemoryWritePolicy>,
    /// 模型回答语言（`zh` / `en` / …），独立于 UI locale。缺省时依次查找 settings
    /// 的 `output_language`、`ui.outputLanguage`、`ui.output_language` 和环境默认值。
    pub output_language: Option<String>,
    /// 第 11 周后半的连续性接线（执行所有权 / checkpoint / ledger / 验收 / 后台任务）。
    /// `None` 时回退到 `KIANA_CONTINUITY` 环境变量（默认关闭）。
    pub continuity: Option<ContinuityOptions>,
    /// settings 显式关闭 continuity（`continuity: false` / `{enabled:false}`）。
    ///
    /// `continuity` 为 `None` 时不能再用环境变量回退：显式关闭必须压过
    /// `KIANA_CONTINUITY=1`。
    pub continuity_disabled: bool,
    /// 第 9 周遥测实例；`None` 时从环境变量构造（`OTEL_EXPORTER_OTLP_*`）。
    ///
    /// 测试/宿主注入后 `flush_telemetry()` 使用同一实例；不设置时行为不变。
    pub telemetry: Option<Arc<SessionTelemetry>>,
}

impl AgentSessionConfig {
    /// Apply a host's continuity default while preserving existing struct literal callers.
    pub fn with_continuity_default(mut self, default: Option<ContinuityOptions>) -> Self {
        if self.continuity.is_none()
            && !self.continuity_disabled
            && self
                .settings_manager
                .get_settings()
                .raw("continuity")
                .is_none()
        {
            self.continuity = default.and_then(ContinuityOptions::resolve_default);
        }
        self
    }
}

// ============================================================================
// Errors
// ============================================================================

/// `AgentSession` 的公开错误。`Display` 等于 TS 的 `error.message`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentSessionError {
    /// 压缩进行中提交 prompt。
    CompactionInProgress,
    /// 流式期间未指定 `streamingBehavior`。
    StreamingBehaviorRequired,
    /// 排队扩展命令。
    ExtensionCommandCannotBeQueued { command_name: String },
    /// 未选择模型。
    NoModelSelected,
    /// 没有可用 API key。
    NoApiKey { provider: String },
    /// OAuth 凭据失效。
    AuthenticationFailed { provider: String },
    /// 已压缩过。
    AlreadyCompacted,
    /// 没有可压缩内容。
    NothingToCompact,
    /// 压缩被取消。
    CompactionCancelled,
    /// 压缩失败。
    CompactionFailed { message: String },
    /// 没有可用于摘要的模型。
    NoModelForSummarization,
    /// 流式期间导航树。
    TreeWhileStreaming,
    /// 压缩/树导航期间导航树。
    TreeWhileCompacting,
    /// 目标条目不存在。
    EntryNotFound { id: String },
    /// 扩展失败阻止执行。
    ExtensionFailedBlocking { message: String },
    /// 会话头缺失。
    SessionHeaderMissing,
    /// recovery omission 无法找到来源条目。
    RecoveryOmissionUnresolved,
    /// 上下文作用域/attestation 失败（typed；零 provider 请求）。
    ContextScope(crate::work_context::ContextScopeError),
    /// 其它错误：消息原样透传（Display 直接输出，调用方按文本判断）。
    Other(String),
}

impl std::fmt::Display for AgentSessionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AgentSessionError::CompactionInProgress => formatter.write_str(
                "Cannot submit a prompt while compaction is in progress. Wait for compaction to finish and retry.",
            ),
            AgentSessionError::StreamingBehaviorRequired => formatter.write_str(
                "Agent is already processing. Specify streamingBehavior ('steer' or 'followUp') to queue the message.",
            ),
            AgentSessionError::ExtensionCommandCannotBeQueued { command_name } => write!(
                formatter,
                "Extension command \"/{command_name}\" cannot be queued. Use prompt() or execute the command when not streaming.",
            ),
            AgentSessionError::NoModelSelected => {
                formatter.write_str(&kiana_config::auth_guidance::format_no_model_selected_message())
            }
            AgentSessionError::NoApiKey { provider } => {
                formatter.write_str(&kiana_config::auth_guidance::format_no_api_key_found_message(provider))
            }
            AgentSessionError::AuthenticationFailed { provider } => write!(
                formatter,
                "Authentication failed for \"{provider}\". Credentials may have expired or network is unavailable. Run '/login {provider}' to re-authenticate.",
            ),
            AgentSessionError::AlreadyCompacted => formatter.write_str("Already compacted"),
            AgentSessionError::NothingToCompact => {
                formatter.write_str("Nothing to compact (session too small)")
            }
            AgentSessionError::CompactionCancelled => formatter.write_str("Compaction cancelled"),
            AgentSessionError::CompactionFailed { message } => {
                write!(formatter, "Compaction failed: {message}")
            }
            AgentSessionError::NoModelForSummarization => {
                formatter.write_str("No model available for summarization")
            }
            AgentSessionError::TreeWhileStreaming => formatter.write_str(
                "Wait for the current response to finish before navigating the session tree.",
            ),
            AgentSessionError::TreeWhileCompacting => formatter.write_str(
                "Wait for the current compaction or tree navigation to finish before navigating the session tree.",
            ),
            AgentSessionError::EntryNotFound { id } => write!(formatter, "Entry {id} not found"),
            AgentSessionError::ExtensionFailedBlocking { message } => {
                write!(formatter, "Extension failed, blocking execution: {message}")
            }
            AgentSessionError::SessionHeaderMissing => formatter.write_str("Session header is missing"),
            AgentSessionError::RecoveryOmissionUnresolved => formatter.write_str(
                "Cannot persist recovery omission because a projected message has no source entry",
            ),
            AgentSessionError::ContextScope(error) => write!(formatter, "{error}"),
            AgentSessionError::Other(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for AgentSessionError {}

/// 正在重放的 `InterruptedPrompt` 尾部 user。
pub(super) struct RecoveryReplaySeed {
    pub(super) entry_id: String,
    pub(super) message_key: String,
    pub(super) message: kiana_agent_core::AgentMessage,
}

/// 本轮召回注入的 `<memory-context>` 消息（typed per-run overlay）。
///
/// 保留完整 `AgentMessage` 与消息键：`prepare_request` 在重建请求时按消息键识别并
/// 重新附加；`MessageEnd`/`AgentEnd` 按同一键跳过持久化与公开事件。队列在每次 run
/// 开始时清空，因此不会跨轮泄漏。
#[derive(Debug, Clone)]
pub(super) struct PendingMemoryContext {
    pub(super) message: kiana_agent_core::AgentMessage,
    pub(super) message_key: String,
}

impl AgentSessionError {
    /// 包装任意错误文本（TS 的 `Error.message`）。
    pub fn other(message: impl Into<String>) -> Self {
        AgentSessionError::Other(message.into())
    }
}
