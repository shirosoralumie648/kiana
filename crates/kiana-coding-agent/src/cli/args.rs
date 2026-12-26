//! `cli/args.ts`（479 行）：`Args` / `Diagnostic` / `parse_args` / `print_help` / thinking 校验。
//!
//! 逐条复刻 `parseArgs` 的分支顺序与边角行为（docs/wiki/reference/spec/ca-cli.md §2.5.2 + Audit §A.1）：
//! 末尾缺值的长选项落入未知长选项分支、`--name` 会消费以 `-` 开头的值、
//! `--print` 只消费非 `@` 且（非 `-` 或 `---`）开头的下一项，等等。
//!
//! TS: `packages/coding-agent/src/cli/args.ts`
//!
//! # 这个文件解决什么问题
//! 启动流程在创建会话、加载扩展之前，必须先把原始 argv 分成几类：内置选项（[`Args`] 的
//! 具名字段）、扩展注册的 flag（此时还不知道有哪些扩展，只能先暂存）、消息文本与 `@file`。
//! [`parse_args`] 就是这个纯分类层：只读 `&[String]`，不访问环境变量、文件系统或网络，
//! 返回一个 [`Args`] 值。没有它，后续每条命令都得自己重复处理 `--`、`@file`、缺值与
//! 未知选项的优先级。
//!
//! 直接调用方：`app::main`（对所有 argv 做一次全局解析）、`app::run_auth_command` /
//! `execute_auth_command`（对 `auth` 命令剥离后的剩余参数再解析一次）；另外
//! `sdk_exports` 把 [`parse_args`] 以 `parseArgs` 的名字再导出给 SDK 使用者。
//!
//! # 解析流程
//! 单趟从左到右扫描，分支顺序本身是契约（`tests/args.rs` 的 `audit_*` 用例锁定）：
//! 1. `--`：其后所有 token 不再按选项识别，`@` 开头的进 `file_args`（去掉 `@`），
//!    其余进 `messages`，然后结束循环；
//! 2. 内置选项按固定顺序精确匹配；带值选项大多带 `i + 1 < len` 前置条件；
//! 3. 单独的 `@...` 进 `file_args`；
//! 4. 其余 `--long` 进 `unknown_flags`（`--long=value` 先按 `=` 切分）；
//! 5. 其余 `-...` 记一条 `Unknown option` 错误；
//! 6. 剩下的 token 作为位置消息。
//!
//! 顺序不能调整：`--print` 与未知长选项都可能“顺带”消费下一项；若把未知长选项分支
//! 提前，很多带值内置选项的取值与消息会被误吞。
//!
//! # 失败模式
//! [`parse_args`] **不返回 `Result`**：缺值、非法枚举值都累积在 [`Args::diagnostics`]，
//! 由调用方统一消费（`app::main` 打印每条诊断，计划选项用法错误返回 2，其余错误返回 1；
//! `--thinking` 的非法值只是 warning）。因此调用方必须检查 `diagnostics`，只读具名字段
//! 会把错误输入当成默认值继续执行。未知长选项不进 `diagnostics`：它可能是扩展在运行时
//! 注册的 flag，是否真的未知由扩展加载后的下游判定。
//!
//! # 输出侧契约
//! 顶层帮助按使用场景分组，`--help=full` 保留完整参数参考。扩展选项动态追加。

use std::path::Path;

use crate::ephemeral::SecretString;
use indexmap::IndexMap;
use kiana_agent_core::types::ThinkingLevel;
use kiana_config::settings::cli_overrides::{CliConfigInput, CliConfigSource};
use kiana_config::settings::schema::FieldTypeSchema;
use kiana_config::settings::tools::get_tool_list_error;
use kiana_config::settings::{PlanMode, SandboxBackendSetting, SandboxModeSetting, TuiMode};
use kiana_ext_api::types::FlagValue;
use kiana_policy::path_glob::compile;
use kiana_policy::{
    GlobRoots, PermissionMode, PermissionRule, RuleDecision, RuleSeverity, parse_rule_spec,
};
use kiana_tui::text::trim_js;
use serde_json::{Map, Value, json};

mod remote;
pub(crate) use remote::{RemoteLocation, availability_error as remote_availability_error};
mod help;

pub(crate) use help::pad_end_utf16;
pub use help::{
    help_text, help_text_with_style, print_full_help, print_help, print_help_with_output,
    print_help_with_style,
};

/// CLI output or protocol mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// `"text"`。
    Text,
    /// `"json"`。
    Json,
    /// `"rpc"`。
    Rpc,
    /// Agent Client Protocol over stdio.
    Acp,
}

impl Mode {
    /// TS 字面量。
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Text => "text",
            Mode::Json => "json",
            Mode::Rpc => "rpc",
            Mode::Acp => "acp",
        }
    }

    /// 从 TS 字面量解析；非法值返回 `None`。
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "text" => Some(Mode::Text),
            "json" => Some(Mode::Json),
            "rpc" => Some(Mode::Rpc),
            "acp" => Some(Mode::Acp),
            _ => None,
        }
    }
}

impl std::fmt::Display for Mode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// 无头运行的输出格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    Text,
    Json,
    StreamJson,
}

/// 无头运行的输入格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputFormat {
    Text,
    StreamJson,
}

/// `listModels?: string | true` 的 Rust 表达。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListModelsArg {
    /// `--list-models`（无搜索模式）。
    True,
    /// `--list-models <search>`。
    Search(String),
}

/// `diagnostics[].type`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticKind {
    /// `"warning"`。
    Warning,
    /// `"error"`。
    Error,
}

/// 一条参数解析诊断。
///
/// 只携带类型与裸消息；`app::main` 负责加 `Error: ` / `Warning: ` 前缀、着色并写 stderr，
/// 错误会终止启动（warning 不阻止启动）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// 类型。
    pub kind: DiagnosticKind,
    /// 逐字消息（不含 `Error: `/`Warning: ` 前缀）。
    pub message: String,
}

/// The initial product surface, independent of the I/O protocol and screen buffer.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Application {
    Agent,
    Work,
}

/// Project-side operations are mutually exclusive. The answer text itself
/// travels over stdin, never in a process argument or environment variable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Handoff {
    Take {
        id: String,
        reviewed: Option<String>,
    },
    Reconcile {
        id: String,
    },
    Result {
        id: String,
    },
    Decision {
        id: String,
        reply_key: Option<String>,
        answer: Option<crate::ephemeral::SecretString>,
    },
}

impl Handoff {
    pub fn id(&self) -> &str {
        match self {
            Self::Take { id, .. }
            | Self::Reconcile { id }
            | Self::Result { id }
            | Self::Decision { id, .. } => id,
        }
    }

    pub fn reads_stdin(&self) -> bool {
        matches!(
            self,
            Self::Decision {
                reply_key: Some(_),
                ..
            }
        )
    }
}

/// `Args`（docs/wiki/reference/spec/ca-cli.md §2.5.1 全字段）。
///
/// 纯数据产物：`Option` 表示“用户是否给了这个选项”（因此 `--name ""` 是
/// `Some("")`，非空校验留给调用方）；`bool` 只表示选项出现；可重复选项追加进
/// `Vec`（如 `--append-system-prompt`、`--extension`），不可重复的后者覆盖前者
/// （如 `--model`）。[`Args::unknown_flags`] 用 `IndexMap` 保留插入顺序（重复项更新
/// 值但保留首次出现的位置），[`Args::diagnostics`] 按解析顺序累积。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Args {
    /// Direct Agent workspace or personal PM Home.
    pub application: Option<Application>,
    /// Use the persistent Personal PM workspace instead of the caller's project.
    pub pm_desk: bool,
    /// Open the Personal PM in the Kiana conversation view.
    pub pm_classic: bool,
    /// Serve only the dedicated Personal PM Home in a local browser.
    pub pm_web: bool,
    /// Explicit access to the personal fact editor and preference changes.
    pub pm_personal_settings: bool,
    /// Allow the link holder to confirm cross-device proposals.
    pub pm_device_handoffs: bool,
    /// Registered local directories nominated for this terminal or browser launch only.
    pub pm_project_dirs: Vec<String>,
    /// Local directories eligible only for prerequisite version checks.
    pub pm_source_dirs: Vec<String>,
    /// A local operation on a single handoff in this project.
    pub pm_handoff: Option<Handoff>,
    /// SSH endpoint and optional remote workspace directory.
    pub remote: Option<String>,
    /// Explicit remote working directory, overriding the endpoint's path.
    pub remote_cwd: Option<String>,
    /// `--worktree`，空字符串表示自动命名。
    pub worktree: Option<String>,
    /// 工作树参数不符合用法。
    pub worktree_usage_error: bool,
    /// `--provider`。
    pub provider: Option<String>,
    /// `--model`。
    pub model: Option<String>,
    /// Ordered per-run override for fallbackModels.
    pub fallback_models: Vec<String>,
    /// A fallback flag was given without its required value.
    pub fallback_model_usage_error: bool,
    /// `--api-key`，清除并隐藏临时凭据。
    pub api_key: Option<SecretString>,
    /// Read the API key from standard input instead of argv.
    pub api_key_stdin: bool,
    /// `--system-prompt`。
    pub system_prompt: Option<String>,
    /// `--append-system-prompt`（可多次）。
    pub append_system_prompt: Option<Vec<String>>,
    /// `--thinking`。
    pub thinking: Option<ThinkingLevel>,
    /// `--continue` / `-c`。
    pub r#continue: bool,
    /// Explicit interrupted-task recovery action (`continue` or `discard`).
    pub recover: Option<String>,
    /// Whether `--recover` had a missing, invalid, or duplicate value.
    pub recover_usage_error: bool,
    /// `--resume` / `-r`。
    pub resume: bool,
    /// `--help` / `-h`。
    pub help: bool,
    /// Show the complete option and environment reference.
    pub full_help: bool,
    /// `--version` / `-v`。
    pub version: bool,
    /// `--mode`（重复出现时后者覆盖前者；`kiana-rpc` 入口依赖这一点，让用户传入的
    /// `--mode` 覆盖它强制添加的 `rpc`）。
    pub mode: Option<Mode>,
    /// `--output-format`。
    pub output_format: Option<OutputFormat>,
    /// `--input-format`。
    pub input_format: Option<InputFormat>,
    /// `--json-schema` 的原始参数。
    pub json_schema: Option<String>,
    /// `--permission-prompt-tool`。
    pub permission_prompt_tool: Option<String>,
    /// `-o` / `--output-last-message`。
    pub output_last_message: Option<String>,
    /// `--agents <json|@file>`。
    pub agents: Option<String>,
    /// `--name` / `-n`。
    pub name: Option<String>,
    /// `--no-session`。
    pub no_session: bool,
    /// `--ephemeral`：凭据与会话只保留在进程内存中。
    pub ephemeral: bool,
    /// `--memory` / `--no-memory`，最后出现的开关优先。
    pub memory: Option<bool>,
    /// `--session`。
    pub session: Option<String>,
    /// `--session-id`。
    pub session_id: Option<String>,
    /// `--fork`。
    pub fork: Option<String>,
    /// `--session-dir`。
    pub session_dir: Option<String>,
    /// `--models`。
    pub models: Option<Vec<String>>,
    /// `--tools` / `-t`。
    pub tools: Option<Vec<String>>,
    /// `--exclude-tools` / `-xt`。
    pub exclude_tools: Option<Vec<String>>,
    /// `--max-turns <n>`：本地 turn 预算（覆盖 settings.budget.maxTurns）。
    pub max_turns: Option<u64>,
    /// `--max-tokens <n>`：本地累计 token 预算。
    pub max_tokens: Option<u64>,
    /// `--max-cost-usd <usd>`：本地累计费用预算。
    pub max_cost_usd: Option<f64>,
    /// `--max-wall-clock-ms <ms>`：本地墙钟预算。
    pub max_wall_clock_ms: Option<u64>,
    /// `--no-loop-guard`：关闭 loop guard（覆盖 settings.loopGuard）。
    pub no_loop_guard: bool,
    /// `--loop-guard-stop`：loop guard 命中即硬停。
    pub loop_guard_stop: bool,
    /// `--no-tools` / `-nt`。
    pub no_tools: bool,
    /// `--no-builtin-tools` / `-nbt`。
    pub no_builtin_tools: bool,
    /// `--permission-mode`：覆盖 settings/env 的权限模式。
    pub permission_mode: Option<PermissionMode>,
    /// `--plan` 或旧的 `--permission-mode plan`。
    pub start_in_plan_mode: bool,
    /// `--planning` 指定的计划模式档位。
    pub planning_mode_override: Option<PlanMode>,
    /// `--plans-dir` 指定的计划文件目录。
    pub plans_dir_override: Option<String>,
    /// 计划选项有用法错误，CLI 以状态码 2 退出。
    pub planning_usage_error: bool,
    /// `--allow`（可多次）：放行规则，语法见 `kiana_policy::parse_rule_spec`。
    pub permission_allow: Vec<String>,
    /// `--deny`（可多次）：拒绝规则。
    pub permission_deny: Vec<String>,
    /// `--ask`（可多次）：要求审批的规则。
    pub permission_ask: Vec<String>,
    /// `--yes` / `-y`：print/json 无头模式下把 `Ask` 当作 `Allow once` 自动批准。
    ///
    /// 只在 `-p` / `--mode json` 的 print/json 路径生效；不是 `bypass`——`Deny` 规则、
    /// 灾难性命令检查与权限模式仍然生效。
    pub yes: bool,
    /// `--add-dir`（可多次）：追加可写工作区根。
    pub add_dirs: Vec<String>,
    /// `--sandbox`：本次启动请求的沙箱模式。
    pub sandbox: Option<String>,
    /// `--sandbox-backend`：本次启动请求的沙箱后端。
    pub sandbox_backend: Option<String>,
    /// `--no-sandbox`：本次启动请求 `danger-full-access` 和 `none`。
    pub no_sandbox: bool,
    /// `--extension` / `-e`。
    pub extensions: Option<Vec<String>>,
    /// `--no-extensions` / `-ne`。
    pub no_extensions: bool,
    /// `--no-mcp`。
    pub no_mcp: bool,
    /// `--print` / `-p`。
    pub print: bool,
    /// `--export`。
    pub export: Option<String>,
    /// `--no-skills` / `-ns`。
    pub no_skills: bool,
    /// `--skill`。
    pub skills: Option<Vec<String>>,
    /// `--prompt-template`。
    pub prompt_templates: Option<Vec<String>>,
    /// `--no-prompt-templates` / `-np`。
    pub no_prompt_templates: bool,
    /// `--theme`。
    pub themes: Option<Vec<String>>,
    /// `--use-theme`。
    pub use_theme: Option<String>,
    /// `--no-themes`。
    pub no_themes: bool,
    /// `--no-context-files` / `-nc`。
    pub no_context_files: bool,
    /// `--list-models [search]`。
    pub list_models: Option<ListModelsArg>,
    /// `--offline`：禁止启动期网络操作。
    pub offline: bool,
    /// `--settings`、`--config-json`、`--config`，按 argv 顺序保存。
    pub config_assignments: Vec<CliConfigInput>,
    /// `--profile`。
    pub profile: Option<String>,
    /// `--no-config`。
    pub no_config: bool,
    /// `--tui-mode`。
    pub tui_mode: Option<TuiMode>,
    /// `--verbose`。
    pub verbose: bool,
    /// `--trust-project` / `--no-trust-project` (also `--approve` / `--no-approve`).
    pub project_trust_override: Option<bool>,
    /// `--serve`：启动 daemon 事件服务（SSE / WebSocket / REST），不进入交互/打印模式。
    pub serve: bool,
    /// `--serve-addr <host:port>`：daemon 监听地址（默认 `127.0.0.1:0`）。
    pub serve_addr: Option<String>,
    /// `--serve-token <token>`：覆盖自动生成的 bearer token。
    pub serve_token: Option<String>,
    /// Opt-in control capabilities for the daemon.
    pub serve_control: bool,
    /// 位置参数（消息）。
    pub messages: Vec<String>,
    /// `@file` 参数（已去掉 `@`）。
    pub file_args: Vec<String>,
    /// 未知 flag（可能是扩展 flag）：名字 → `true` 或字符串值，保持插入顺序。
    pub unknown_flags: IndexMap<String, FlagValue>,
    /// 诊断。
    pub diagnostics: Vec<Diagnostic>,
}

impl Args {
    /// 显式输出格式优先于旧的 JSON 模式。
    pub fn effective_output_format(&self) -> OutputFormat {
        self.output_format.unwrap_or(match self.mode {
            Some(Mode::Json) => OutputFormat::StreamJson,
            _ => OutputFormat::Text,
        })
    }

    /// 任一无头选项都隐含非交互运行。
    pub fn implies_non_interactive(&self) -> bool {
        self.output_format.is_some()
            || self.input_format.is_some()
            || self.json_schema.is_some()
            || self.permission_prompt_tool.is_some()
            || self.output_last_message.is_some()
            || self.recover.is_some()
    }

    /// Sandbox settings supplied by dedicated flags for this invocation.
    pub fn sandbox_cli_overlay(&self) -> Option<Value> {
        if self.no_sandbox {
            return Some(json!({"sandbox": {"mode": "danger-full-access", "backend": "none"}}));
        }
        let mut sandbox = Map::new();
        if let Some(mode) = &self.sandbox {
            sandbox.insert("mode".to_owned(), json!(mode));
        }
        if let Some(backend) = &self.sandbox_backend {
            sandbox.insert("backend".to_owned(), json!(backend));
        }
        (!sandbox.is_empty()).then(|| json!({"sandbox": sandbox}))
    }
}

/// `VALID_THINKING_LEVELS`（顺序即错误消息里的顺序）。
pub const VALID_THINKING_LEVELS: [&str; 7] =
    ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

/// `isValidThinkingLevel(level)`。
pub fn is_valid_thinking_level(level: &str) -> bool {
    VALID_THINKING_LEVELS.contains(&level)
}

/// 把合法的 thinking 字面量解析成枚举。
pub fn parse_thinking_level(level: &str) -> Option<ThinkingLevel> {
    Some(match level {
        "off" => ThinkingLevel::Off,
        "minimal" => ThinkingLevel::Minimal,
        "low" => ThinkingLevel::Low,
        "medium" => ThinkingLevel::Medium,
        "high" => ThinkingLevel::High,
        "xhigh" => ThinkingLevel::Xhigh,
        "max" => ThinkingLevel::Max,
        _ => return None,
    })
}

/// `normalizeSessionName(value)`：JS `trim()` 后非空则返回。
///
/// 去空白使用 `trim_js`（JS 的 whitespace 集合，含 BOM 等 Rust `str::trim` 不处理的字符）。
/// 只有空白时返回 `None`；`app.rs` 据此输出 `Error: --name requires a non-empty value` 并退出 1。
pub fn normalize_session_name(value: &str) -> Option<String> {
    let name = trim_js(value);
    (!name.is_empty()).then(|| name.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SettingsStdinError {
    #[error("cannot read --settings from a terminal")]
    Terminal,
    #[error("--settings - cannot share stdin with the prompt")]
    PromptConflict,
}

pub fn settings_stdin_policy(
    is_terminal: bool,
    prompt_from_stdin: bool,
) -> Result<(), SettingsStdinError> {
    if is_terminal {
        Err(SettingsStdinError::Terminal)
    } else if prompt_from_stdin {
        Err(SettingsStdinError::PromptConflict)
    } else {
        Ok(())
    }
}

fn push_error(result: &mut Args, message: impl Into<String>) {
    result.diagnostics.push(Diagnostic {
        kind: DiagnosticKind::Error,
        message: message.into(),
    });
}

fn push_warning(result: &mut Args, message: impl Into<String>) {
    result.diagnostics.push(Diagnostic {
        kind: DiagnosticKind::Warning,
        message: message.into(),
    });
}

fn option_value<'a>(
    inline: Option<&'a str>,
    args: &'a [String],
    index: &mut usize,
) -> Option<&'a str> {
    inline.or_else(|| {
        let next = args.get(*index + 1).filter(|next| !next.starts_with('-'))?;
        *index += 1;
        Some(next.as_str())
    })
}

fn parse_api_key_flag(args: &[String], index: &mut usize, result: &mut Args) -> bool {
    let arg = &args[*index];
    let (option, inline) = arg
        .split_once('=')
        .map_or((arg.as_str(), None), |(name, value)| (name, Some(value)));
    match option {
        "--api-key" => match option_value(inline, args, index) {
            Some(value) => result.api_key = Some(value.to_owned().into()),
            None => push_error(result, "--api-key requires a value"),
        },
        "--api-key-stdin" if inline.is_none() => result.api_key_stdin = true,
        "--api-key-stdin" => push_error(result, "--api-key-stdin does not take a value"),
        _ => return false,
    }
    true
}

fn validate_api_key_flags(result: &mut Args) {
    if !result.api_key_stdin {
        return;
    }
    if result.api_key.is_some() {
        push_error(result, "--api-key-stdin cannot be combined with --api-key");
    }
    if matches!(result.mode, Some(Mode::Rpc | Mode::Acp))
        || result.input_format == Some(InputFormat::StreamJson)
        || result
            .config_assignments
            .iter()
            .any(CliConfigInput::reads_stdin)
    {
        push_error(
            result,
            "--api-key-stdin cannot share stdin with RPC, ACP, stream-json or --settings -",
        );
    }
}

fn validate_headless_combinations(result: &mut Args) {
    let rpc = result.mode == Some(Mode::Rpc);
    let acp = result.mode == Some(Mode::Acp);
    let output = result.effective_output_format();
    let stream_input = result.input_format == Some(InputFormat::StreamJson);

    for (invalid, message) in [
        (
            rpc && result.output_format.is_some(),
            "--output-format cannot be used with --mode rpc.",
        ),
        (
            rpc && result.input_format.is_some(),
            "--input-format cannot be used with --mode rpc.",
        ),
        (
            rpc && result.permission_prompt_tool.is_some(),
            "--permission-prompt-tool cannot be used with --mode rpc.",
        ),
        (
            rpc && result.output_last_message.is_some(),
            "-o/--output-last-message cannot be used with --mode rpc.",
        ),
        (
            rpc && result.json_schema.is_some(),
            "--json-schema requires output-format json or stream-json.",
        ),
        (
            stream_input && output != OutputFormat::StreamJson,
            "--input-format=stream-json requires output-format=stream-json.",
        ),
        (
            result.permission_prompt_tool.as_deref() == Some("stdio") && !stream_input,
            "--permission-prompt-tool stdio requires --input-format=stream-json.",
        ),
        (
            !rpc && result.json_schema.is_some() && output == OutputFormat::Text,
            "--json-schema requires output-format json or stream-json.",
        ),
        (
            stream_input && (!result.messages.is_empty() || !result.file_args.is_empty()),
            "--input-format=stream-json cannot be combined with positional prompt arguments.",
        ),
        (
            acp && (result.output_format.is_some()
                || result.input_format.is_some()
                || result.output_last_message.is_some()
                || result.permission_prompt_tool.is_some()
                || result.json_schema.is_some()
                || result.serve
                || !result.messages.is_empty()
                || !result.file_args.is_empty()),
            "--mode acp uses ACP for input, output, permissions, and prompts.",
        ),
        (
            !result.serve && result.serve_control,
            "--serve-control requires --serve.",
        ),
    ] {
        if invalid {
            push_error(result, message);
        }
    }
}

pub(crate) const PLAN_ALIAS_DEPRECATION: &str = "--permission-mode plan is deprecated; use --plan";
const PLANNING_MODES: &str = "off, advisory, approval, strict";

fn parse_planning_mode(value: &str) -> Option<PlanMode> {
    match value {
        "off" => Some(PlanMode::Off),
        "advisory" => Some(PlanMode::Advisory),
        "approval" => Some(PlanMode::Approval),
        "strict" => Some(PlanMode::Strict),
        _ => None,
    }
}

/// 计划模式环境变量的档位。关闭开关优先于同层的档位，显式 `--plan` 可覆盖环境层关闭。
pub(crate) fn planning_mode_from_env(
    enabled: Option<&str>,
    mode: Option<&str>,
    start_in_plan_mode: bool,
) -> Option<PlanMode> {
    let mode = match enabled.map(str::trim) {
        Some("0") => Some(PlanMode::Off),
        enabled => mode
            .and_then(|value| parse_planning_mode(value.trim()))
            .or_else(|| (enabled == Some("1")).then_some(PlanMode::Approval)),
    };
    mode.filter(|mode| !start_in_plan_mode || *mode != PlanMode::Off)
}

fn push_planning_error(result: &mut Args, message: impl Into<String>) {
    result.planning_usage_error = true;
    push_error(result, message);
}

fn parse_permission_mode(result: &mut Args, value: &str, used_plan_alias: &mut bool) {
    if value.trim().eq_ignore_ascii_case("plan") {
        result.start_in_plan_mode = true;
        if !*used_plan_alias {
            push_warning(result, PLAN_ALIAS_DEPRECATION);
            *used_plan_alias = true;
        }
    } else if let Some(mode) = PermissionMode::parse(value) {
        result.permission_mode = Some(mode);
    } else {
        push_error(
            result,
            format!(
                "Invalid permission mode \"{value}\". Valid values: read-only, workspace, default, accept-edits, bypass"
            ),
        );
    }
}

fn push_permission_rule(result: &mut Args, value: &str, decision: RuleDecision) {
    let rules = match decision {
        RuleDecision::Allow => &mut result.permission_allow,
        RuleDecision::Deny => &mut result.permission_deny,
        RuleDecision::Ask => &mut result.permission_ask,
    };
    rules.push(value.to_owned());

    let outcome = parse_rule_spec(value, decision);
    let mut errors = outcome
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == RuleSeverity::Error)
        .map(|diagnostic| diagnostic.summary())
        .collect::<Vec<_>>();
    // 用固定的绝对根检查 glob 语法，保持参数解析不依赖当前目录或环境变量。
    let root = Path::new(if cfg!(windows) { "C:/" } else { "/" });
    let roots = GlobRoots {
        workspace_root: Some(root),
        home: Some(root),
    };
    if errors.is_empty()
        && let Some(PermissionRule::PathGlob { pattern, .. }) = &outcome.rule
        && let Err(diagnostic) = compile(pattern, &roots)
    {
        errors.push(diagnostic.summary());
    }
    let option = decision.as_str();
    if !errors.is_empty() {
        push_error(
            result,
            format!("Invalid --{option} rule \"{value}\": {}", errors.join("; ")),
        );
    } else if outcome.rule.is_none() {
        push_error(result, format!("Invalid --{option} rule \"{value}\""));
    }
}

/// 逗号分割 → JS `trim()` → 过滤空串（`--models` / `--tools` / `--exclude-tools`）。
fn split_list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(trim_js)
        .filter(|entry| !entry.is_empty())
        .map(str::to_string)
        .collect()
}

fn parse_handoff_option(arg: &str, args: &[String], i: &mut usize, result: &mut Args) {
    let value = args
        .get(*i + 1)
        .filter(|s| !s.is_empty() && !s.starts_with('-'));
    match (arg, value) {
        ("--pm-expect" | "--reply-stdin", Some(key)) => {
            let (field, length) = match (arg, result.pm_handoff.as_mut()) {
                ("--pm-expect", Some(Handoff::Take { reviewed, .. })) => (reviewed, 64),
                ("--reply-stdin", Some(Handoff::Decision { reply_key, .. })) => (reply_key, 24),
                _ => return push_error(result, "unexpected handoff option"),
            };
            if field.is_some() || key.len() != length || !key.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return push_error(result, "invalid handoff review key");
            }
            *field = Some(key.clone());
        }
        ("--pm-expect" | "--reply-stdin", _) => {
            return push_error(result, "invalid handoff review key");
        }
        ("--project-dir", Some(dir)) if result.pm_project_dirs.len() < 4 => {
            result.pm_project_dirs.push(dir.clone());
        }
        ("--source-dir", Some(dir)) if result.pm_source_dirs.len() < 8 => {
            result.pm_source_dirs.push(dir.clone());
        }
        ("--source-dir", _) => {
            return push_error(
                result,
                "use --source-dir <registered-directory> up to eight times",
            );
        }
        ("--project-dir", _) => {
            return push_error(
                result,
                "use --project-dir <registered-directory> up to four times",
            );
        }
        ("--pm-take" | "--pm-reconcile" | "--pm-decision" | "--pm-result", Some(id))
            if result.pm_handoff.is_none() =>
        {
            let id = id.clone();
            result.pm_handoff = Some(match arg {
                "--pm-decision" => Handoff::Decision {
                    id,
                    reply_key: None,
                    answer: None,
                },
                "--pm-reconcile" => Handoff::Reconcile { id },
                "--pm-result" => Handoff::Result { id },
                _ => Handoff::Take { id, reviewed: None },
            });
        }
        _ => return push_error(result, "provide exactly one handoff ID"),
    }
    *i += 1;
}

fn parse_application_option(arg: &str, args: &[String], i: &mut usize, result: &mut Args) {
    let value = option_value(None, args, i);
    if arg == "--app" {
        result.application = match value {
            Some("agent") => Some(Application::Agent),
            Some("work") => Some(Application::Work),
            _ => {
                push_error(result, "--app requires agent or work");
                None
            }
        };
    } else {
        match value {
            Some("regular") => result.tui_mode = Some(TuiMode::Regular),
            Some("fullscreen") => result.tui_mode = Some(TuiMode::Fullscreen),
            Some(mode) => push_error(
                result,
                format!("Invalid TUI mode \"{mode}\". Valid values: regular, fullscreen"),
            ),
            None => push_error(result, "--tui-mode requires regular or fullscreen"),
        }
    }
}

fn parse_explicit_mode(arg: &str, args: &[String], index: &mut usize, result: &mut Args) -> bool {
    match option_value(arg.strip_prefix("--mode="), args, index) {
        None => push_error(result, "--mode requires text, json, rpc, or acp"),
        Some(mode) => match Mode::parse(mode) {
            Some(parsed) => {
                result.mode = Some(parsed);
                return parsed != Mode::Acp;
            }
            None => push_error(
                result,
                format!("Invalid mode \"{mode}\". Valid values: text, json, rpc, acp"),
            ),
        },
    }
    false
}

/// `parseArgs(args)`（逐字规则见 docs/wiki/reference/spec/ca-cli.md §2.5.2）。
///
/// # 输入与输出
/// 输入是**不含程序名**的参数切片（调用方先去掉 `argv[0]`）；输出总是 [`Args`]，
/// 解析过程中不产生 `Result`、不打印任何东西。未知长选项与诊断分别落在
/// `unknown_flags` / `diagnostics`，调用方必须自行处理。
///
/// # 关键边界（`tests/args.rs` 逐条锁定）
/// - 大多数带值选项恰好位于末尾时：不报缺值错误、不赋值，继续走后面的分支——
///   长选项 `--model` 变成 `unknown_flags["model"] = Bool(true)`，短选项 `-t` 变成
///   `Unknown option: -t` 错误诊断。例外：`--name` / `-n` 在末尾缺值会报
///   `--name requires a value` 错误（`reports_missing_value`）。
/// - `--app` / `--mode` / `--use-theme` / `--tui-mode` 是“缺值即 error 且不消费下一项”的
///   选项；`--mode` 的下一项即使以 `-` 开头也不会被当作值消费。
/// - 无头选项支持 `--flag=value`；分离取值时，缺值不会消费后续以 `-` 开头的选项。
/// - `--name` / `-n` 只要还有下一项就消费，哪怕它是 `--foo`。
/// - `--print` 只把“不以 `@` 开头且（不以 `-` 开头或以 `---` 开头）”的下一项当
///   消息，因此 `-p "---\ntitle: ..."` 这类 YAML frontmatter 不会被当成选项。
/// - `--list-models` 的可选搜索值不能以 `-`/`@` 开头，否则取 [`ListModelsArg::True`]。
/// - `--permission-mode` / `--allow` / `--deny` / `--ask` / `--add-dir` / `--sandbox` /
///   `--sandbox-backend` 的取值不能以 `-` 开头（`--flag=value` 形式除外）：缺值或后面
///   紧跟另一个选项时记 error 诊断，且不消费该选项，后面的 flag 继续按正常流程解析。
/// - 未知长选项：`--x=v` 一定取 `v`（`v` 可为空串）；`--x v` 仅在 `v` 不以
///   `-`/`@` 开头时消费 `v`，否则记 `Bool(true)` 且 `v` 留给后续分支。
pub fn parse_args(args: &[String]) -> Args {
    parse_with_position(args).0
}

/// Index of the first bare word, if it could be a command. An option value,
/// a print prompt, a file, or a literal following `--` never names a command.
pub(crate) fn first_command_word(args: &[String]) -> Option<usize> {
    parse_with_position(args).1
}

fn parse_recover_flag(
    result: &mut Args,
    inline_value: Option<&str>,
    args: &[String],
    i: &mut usize,
) {
    let value = option_value(inline_value, args, i);
    if result.recover.is_some() || result.recover_usage_error {
        result.recover_usage_error = true;
        return;
    }
    match value {
        Some("continue") | Some("discard") => result.recover = value.map(str::to_owned),
        _ => result.recover_usage_error = true,
    }
}

fn parse_with_position(args: &[String]) -> (Args, Option<usize>) {
    let mut result = Args::default();
    let mut first_word = None;
    let mut used_plan_alias = false;
    let mut acp_alias = false;
    let mut saw_non_acp_mode = false;
    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();

        // 选项终止符：其后的 token 全部按位置参数处理，不再识别任何 flag。
        if arg == "--" {
            for positional_arg in &args[i + 1..] {
                if let Some(file) = positional_arg.strip_prefix('@') {
                    result.file_args.push(file.to_string());
                } else {
                    result.messages.push(positional_arg.clone());
                }
            }
            break;
        } else if matches!(arg, "--help" | "-h" | "--help=full") {
            result.help = true;
            result.full_help |= arg == "--help=full";
        } else if arg == "--worktree" || arg.starts_with("--worktree=") {
            if result.worktree.is_some() {
                result.worktree_usage_error = true;
                push_error(&mut result, "--worktree may only be supplied once");
            } else if let Some(name) = arg.strip_prefix("--worktree=") {
                match crate::worktree_cli::slug(name) {
                    Ok(name) => result.worktree = Some(name),
                    Err(error) => {
                        result.worktree_usage_error = true;
                        push_error(&mut result, error);
                    }
                }
            } else {
                result.worktree = Some(String::new());
                if args
                    .get(i + 1)
                    .is_some_and(|next| !next.starts_with(['-', '@']))
                {
                    result.worktree_usage_error = true;
                    push_error(
                        &mut result,
                        "Use --worktree=<name> to name the worktree, or -- before a prompt",
                    );
                }
            }
        } else if matches!(arg, "--version" | "-v" | "-V") {
            result.version = true;
        } else if arg == "--acp" {
            acp_alias = true;
        } else if arg == "--mode" || arg.starts_with("--mode=") {
            saw_non_acp_mode |= parse_explicit_mode(arg, args, &mut i, &mut result);
        } else if arg == "--continue" || arg == "-c" {
            result.r#continue = true;
        } else if arg == "--resume" || arg == "-r" {
            result.resume = true;
        } else if arg == "--provider" && i + 1 < args.len() {
            i += 1;
            result.provider = Some(args[i].clone());
        } else if arg == "--model" && i + 1 < args.len() {
            i += 1;
            result.model = Some(args[i].clone());
        } else if arg == "--fallback-model" {
            match args.get(i + 1) {
                Some(value) if !value.starts_with('-') => {
                    i += 1;
                    if value.is_empty() {
                        push_warning(&mut result, "empty --fallback-model ignored");
                    } else {
                        result.fallback_models.push(value.clone());
                    }
                }
                _ => {
                    result.fallback_model_usage_error = true;
                    push_error(&mut result, "--fallback-model requires a value");
                }
            }
        } else if parse_api_key_flag(args, &mut i, &mut result) {
        } else if arg == "--system-prompt" && i + 1 < args.len() {
            i += 1;
            result.system_prompt = Some(args[i].clone());
        } else if arg == "--append-system-prompt" && i + 1 < args.len() {
            i += 1;
            result
                .append_system_prompt
                .get_or_insert_with(Vec::new)
                .push(args[i].clone());
        } else if arg == "--name" || arg == "-n" {
            if i + 1 < args.len() {
                i += 1;
                result.name = Some(args[i].clone());
            } else {
                push_error(&mut result, "--name requires a value");
            }
        } else if matches!(arg, "--no-session" | "--ephemeral") {
            result.no_session = true;
            result.ephemeral |= arg == "--ephemeral";
        } else if arg == "--memory" {
            result.memory = Some(true);
        } else if arg == "--no-memory" {
            result.memory = Some(false);
        } else if arg == "--session" && i + 1 < args.len() {
            i += 1;
            result.session = Some(args[i].clone());
        } else if arg == "--session-id" && i + 1 < args.len() {
            i += 1;
            result.session_id = Some(args[i].clone());
        } else if arg == "--fork" && i + 1 < args.len() {
            i += 1;
            result.fork = Some(args[i].clone());
        } else if arg == "--session-dir" && i + 1 < args.len() {
            i += 1;
            result.session_dir = Some(args[i].clone());
        } else if arg == "--models" && i + 1 < args.len() {
            i += 1;
            result.models = Some(split_list(&args[i]));
        } else if arg == "--no-tools" || arg == "-nt" {
            result.no_tools = true;
        } else if arg == "--no-builtin-tools" || arg == "-nbt" {
            result.no_builtin_tools = true;
        } else if (arg == "--tools" || arg == "-t") && i + 1 < args.len() {
            i += 1;
            let tools = split_list(&args[i]);
            match get_tool_list_error(&tools) {
                Some(error) => push_error(&mut result, format!("{arg}: {error}")),
                None => result.tools = Some(tools),
            }
        } else if (arg == "--exclude-tools" || arg == "-xt") && i + 1 < args.len() {
            i += 1;
            result.exclude_tools = Some(split_list(&args[i]));
        } else if arg == "--max-turns" && i + 1 < args.len() {
            i += 1;
            match args[i].parse::<u64>() {
                Ok(value) if value > 0 => result.max_turns = Some(value),
                _ => push_error(&mut result, "--max-turns requires a positive integer"),
            }
        } else if arg == "--max-tokens" && i + 1 < args.len() {
            i += 1;
            match args[i].parse::<u64>() {
                Ok(value) if value > 0 => result.max_tokens = Some(value),
                _ => push_error(&mut result, "--max-tokens requires a positive integer"),
            }
        } else if arg == "--max-cost-usd" && i + 1 < args.len() {
            i += 1;
            match args[i].parse::<f64>() {
                Ok(value) if value.is_finite() && value > 0.0 => result.max_cost_usd = Some(value),
                _ => push_error(&mut result, "--max-cost-usd requires a positive number"),
            }
        } else if arg == "--max-wall-clock-ms" && i + 1 < args.len() {
            i += 1;
            match args[i].parse::<u64>() {
                Ok(value) if value > 0 => result.max_wall_clock_ms = Some(value),
                _ => push_error(
                    &mut result,
                    "--max-wall-clock-ms requires a positive integer",
                ),
            }
        } else if arg == "--no-loop-guard" {
            result.no_loop_guard = true;
        } else if arg == "--loop-guard-stop" {
            result.loop_guard_stop = true;
        } else if arg == "--plan" {
            result.start_in_plan_mode = true;
        } else if let Some(value) = arg.strip_prefix("--permission-mode=") {
            parse_permission_mode(&mut result, value, &mut used_plan_alias);
        } else if arg == "--permission-mode" {
            match args.get(i + 1) {
                // 下一个 token 也是选项时不能把它当成模式值：`--deny --permission-mode
                // read-only` 里的 `--permission-mode` 必须留给后续分支，否则会同时丢掉
                // 真正的模式和一条本不存在的规则。
                Some(next) if next.starts_with('-') => push_error(
                    &mut result,
                    "--permission-mode requires read-only, workspace, default, accept-edits, or bypass",
                ),
                Some(next) => {
                    i += 1;
                    parse_permission_mode(&mut result, next, &mut used_plan_alias);
                }
                None => push_error(
                    &mut result,
                    "--permission-mode requires read-only, workspace, default, accept-edits, or bypass",
                ),
            }
        } else if let Some(value) = arg.strip_prefix("--allow=") {
            push_permission_rule(&mut result, value, RuleDecision::Allow);
        } else if arg == "--allow" {
            match args.get(i + 1) {
                Some(next) if !next.starts_with('-') => {
                    i += 1;
                    push_permission_rule(&mut result, next, RuleDecision::Allow);
                }
                _ => push_error(&mut result, "--allow requires a rule value"),
            }
        } else if let Some(value) = arg.strip_prefix("--deny=") {
            push_permission_rule(&mut result, value, RuleDecision::Deny);
        } else if arg == "--deny" {
            match args.get(i + 1) {
                Some(next) if !next.starts_with('-') => {
                    i += 1;
                    push_permission_rule(&mut result, next, RuleDecision::Deny);
                }
                _ => push_error(&mut result, "--deny requires a rule value"),
            }
        } else if let Some(value) = arg.strip_prefix("--ask=") {
            push_permission_rule(&mut result, value, RuleDecision::Ask);
        } else if arg == "--ask" {
            match args.get(i + 1) {
                Some(next) if !next.starts_with('-') => {
                    i += 1;
                    push_permission_rule(&mut result, next, RuleDecision::Ask);
                }
                _ => push_error(&mut result, "--ask requires a rule value"),
            }
        } else if let Some(value) = arg.strip_prefix("--add-dir=") {
            if value.is_empty() {
                push_error(&mut result, "--add-dir requires a directory");
            } else {
                result.add_dirs.push(value.to_string());
            }
        } else if arg == "--add-dir" {
            match args.get(i + 1) {
                Some(next) if !next.starts_with('-') => {
                    i += 1;
                    result.add_dirs.push(next.clone());
                }
                _ => push_error(&mut result, "--add-dir requires a directory"),
            }
        } else if arg == "--thinking" && i + 1 < args.len() {
            i += 1;
            let level = args[i].as_str();
            match parse_thinking_level(level) {
                Some(thinking) => result.thinking = Some(thinking),
                None => push_warning(
                    &mut result,
                    format!(
                        "Invalid thinking level \"{level}\". Valid values: {}",
                        VALID_THINKING_LEVELS.join(", ")
                    ),
                ),
            }
        } else if arg == "--print" || arg == "-p" {
            result.print = true;
            // TS 规则：只把“非 @ 且（非 - 或以 --- 开头）”的下一项当消息；
            // `---` 开头的 YAML frontmatter 因此可作为 prompt 紧跟 -p。
            if let Some(next) = args.get(i + 1)
                && !next.starts_with('@')
                && (!next.starts_with('-') || next.starts_with("---"))
            {
                result.messages.push(next.clone());
                i += 1;
            }
        } else if arg == "--yes" || arg == "-y" {
            result.yes = true;
        } else if arg == "--export" && i + 1 < args.len() {
            i += 1;
            result.export = Some(args[i].clone());
        } else if (arg == "--extension" || arg == "-e") && i + 1 < args.len() {
            i += 1;
            result
                .extensions
                .get_or_insert_with(Vec::new)
                .push(args[i].clone());
        } else if arg == "--no-extensions" || arg == "-ne" {
            result.no_extensions = true;
        } else if arg == "--no-mcp" {
            result.no_mcp = true;
        } else if arg == "--skill" && i + 1 < args.len() {
            i += 1;
            result
                .skills
                .get_or_insert_with(Vec::new)
                .push(args[i].clone());
        } else if arg == "--prompt-template" && i + 1 < args.len() {
            i += 1;
            result
                .prompt_templates
                .get_or_insert_with(Vec::new)
                .push(args[i].clone());
        } else if arg == "--theme" && i + 1 < args.len() {
            i += 1;
            result
                .themes
                .get_or_insert_with(Vec::new)
                .push(args[i].clone());
        } else if arg == "--use-theme" {
            match args.get(i + 1) {
                None => push_error(&mut result, "--use-theme requires a theme name"),
                Some(theme) if theme.starts_with('-') => {
                    push_error(&mut result, "--use-theme requires a theme name");
                }
                Some(theme) => {
                    result.use_theme = Some(theme.clone());
                    i += 1;
                }
            }
        } else if arg == "--no-skills" || arg == "-ns" {
            result.no_skills = true;
        } else if arg == "--no-prompt-templates" || arg == "-np" {
            result.no_prompt_templates = true;
        } else if arg == "--no-themes" {
            result.no_themes = true;
        } else if arg == "--no-context-files" || arg == "-nc" {
            result.no_context_files = true;
        } else if arg == "--list-models" {
            match args.get(i + 1) {
                Some(next) if !next.starts_with('-') && !next.starts_with('@') => {
                    result.list_models = Some(ListModelsArg::Search(next.clone()));
                    i += 1;
                }
                _ => result.list_models = Some(ListModelsArg::True),
            }
        } else if matches!(
            arg,
            "--pm-take" | "--pm-reconcile" | "--pm-decision" | "--pm-result"
        ) || matches!(arg, "--pm-expect" | "--reply-stdin") && result.pm_handoff.is_some()
            || arg == "--project-dir" && result.pm_desk
            || arg == "--source-dir" && (result.pm_desk || result.pm_handoff.is_some())
        {
            parse_handoff_option(arg, args, &mut i, &mut result);
        } else if arg == "--pm-desk" {
            result.pm_desk = true;
        } else if arg == "--classic" && result.pm_desk {
            result.pm_classic = true;
        } else if arg == "--web" && result.pm_desk {
            result.pm_web = true;
        } else if arg == "--personal-settings" && result.pm_desk {
            result.pm_personal_settings = true;
        } else if arg == "--device-handoffs" && result.pm_desk {
            result.pm_device_handoffs = true;
        } else if arg == "--app" || arg == "--tui-mode" {
            parse_application_option(arg, args, &mut i, &mut result);
        } else if arg == "--serve" {
            result.serve = true;
        } else if arg == "--serve-control" {
            result.serve_control = true;
        } else if arg == "--serve-addr" && i + 1 < args.len() {
            i += 1;
            result.serve_addr = Some(args[i].clone());
        } else if arg == "--serve-token" && i + 1 < args.len() {
            i += 1;
            result.serve_token = Some(args[i].clone());
        } else if arg == "--verbose" {
            result.verbose = true;
        } else if matches!(arg, "--trust-project" | "--approve" | "-a") {
            result.project_trust_override = Some(true);
        } else if matches!(arg, "--no-trust-project" | "--no-approve" | "-na") {
            result.project_trust_override = Some(false);
        } else if arg == "--offline" {
            result.offline = true;
        } else if let Some(file) = arg.strip_prefix('@') {
            result.file_args.push(file.to_string());
        } else if remote::parse_flag(arg, args, &mut i, &mut result) {
        } else if arg.starts_with("--") || arg == "-o" || arg.starts_with("-o=") {
            let (flag, inline_value) = arg
                .split_once('=')
                .map_or((arg, None), |(name, value)| (name, Some(value)));
            let name = flag.strip_prefix("--").unwrap_or("output-last-message");
            match name {
                "recover" => parse_recover_flag(&mut result, inline_value, args, &mut i),
                "output-format" => match option_value(inline_value, args, &mut i) {
                    Some("text") => result.output_format = Some(OutputFormat::Text),
                    Some("json") => result.output_format = Some(OutputFormat::Json),
                    Some("stream-json") => result.output_format = Some(OutputFormat::StreamJson),
                    Some(value) => push_error(
                        &mut result,
                        format!(
                            "Invalid output format \"{value}\". Valid values: text, json, stream-json"
                        ),
                    ),
                    None => push_error(
                        &mut result,
                        "--output-format requires text, json, or stream-json",
                    ),
                },
                "input-format" => match option_value(inline_value, args, &mut i) {
                    Some("text") => result.input_format = Some(InputFormat::Text),
                    Some("stream-json") => result.input_format = Some(InputFormat::StreamJson),
                    Some(value) => push_error(
                        &mut result,
                        format!(
                            "Invalid input format \"{value}\". Valid values: text, stream-json"
                        ),
                    ),
                    None => push_error(&mut result, "--input-format requires text or stream-json"),
                },
                "json-schema" | "permission-prompt-tool" | "output-last-message" | "agents" => {
                    let (target, missing) = match name {
                        "json-schema" => {
                            (&mut result.json_schema, "--json-schema requires a value")
                        }
                        "permission-prompt-tool" => (
                            &mut result.permission_prompt_tool,
                            "--permission-prompt-tool requires a value",
                        ),
                        "agents" => (&mut result.agents, "--agents requires a value"),
                        _ => (
                            &mut result.output_last_message,
                            "-o/--output-last-message requires a value",
                        ),
                    };
                    if let Some(value) =
                        option_value(inline_value, args, &mut i).filter(|value| !value.is_empty())
                    {
                        *target = Some(value.to_owned());
                    } else {
                        push_error(&mut result, missing);
                    }
                }
                "sandbox" | "sandbox-backend" => {
                    let value = option_value(inline_value, args, &mut i);
                    let (target, allowed, expected) = if name == "sandbox" {
                        (
                            &mut result.sandbox,
                            SandboxModeSetting::allowed_values(),
                            "auto, read-only, workspace-write, or danger-full-access",
                        )
                    } else {
                        (
                            &mut result.sandbox_backend,
                            SandboxBackendSetting::allowed_values(),
                            "auto, bubblewrap, landlock, seatbelt, or none",
                        )
                    };
                    match value.filter(|value| !value.is_empty()) {
                        Some(value) if allowed.contains(&value) => *target = Some(value.to_owned()),
                        Some(value) => push_error(
                            &mut result,
                            format!("--{name}: invalid value '{value}' (expected {expected})"),
                        ),
                        None => push_error(
                            &mut result,
                            format!("--{name} requires a value: {expected}"),
                        ),
                    }
                }
                "no-sandbox" => {
                    if inline_value.is_some() {
                        push_error(&mut result, "--no-sandbox does not take a value");
                    } else {
                        result.no_sandbox = true;
                    }
                }
                "planning" | "plans-dir" => {
                    let value = option_value(inline_value, args, &mut i);
                    if name == "planning" {
                        match value {
                            Some(value) => match parse_planning_mode(value) {
                                Some(mode) => result.planning_mode_override = Some(mode),
                                None => push_planning_error(
                                    &mut result,
                                    format!(
                                        "Invalid planning mode \"{value}\". Valid values: {PLANNING_MODES}"
                                    ),
                                ),
                            },
                            None => push_planning_error(
                                &mut result,
                                format!("--planning requires a mode: {PLANNING_MODES}"),
                            ),
                        }
                    } else if let Some(value) = value.filter(|value| !value.is_empty()) {
                        result.plans_dir_override = Some(value.to_owned());
                    } else {
                        push_planning_error(&mut result, "--plans-dir requires a directory");
                    }
                }
                "no-config" => {
                    if inline_value.is_some() {
                        push_error(&mut result, "--no-config does not take a value");
                    } else {
                        result.no_config = true;
                    }
                }
                "settings" | "config-json" | "config" | "profile" => {
                    let value = inline_value.or_else(|| {
                        let next = args.get(i + 1)?;
                        if !next.starts_with('-') || (name == "settings" && next == "-") {
                            i += 1;
                            Some(next.as_str())
                        } else {
                            None
                        }
                    });
                    if let Some(value) = value.filter(|value| !value.is_empty()) {
                        let raw = value.to_string();
                        match name {
                            "settings" => result
                                .config_assignments
                                .push(CliConfigSource::Settings { raw }.into()),
                            "config-json" => result
                                .config_assignments
                                .push(CliConfigSource::ConfigJson { raw }.into()),
                            "config" => result
                                .config_assignments
                                .push(CliConfigSource::Config { raw }.into()),
                            _ => result.profile = Some(raw),
                        }
                    } else {
                        push_error(&mut result, format!("--{name} requires a value"));
                    }
                }
                _ => {
                    // 未知长选项可能是扩展注册的 flag，留给扩展加载后的下游判定。
                    let value = match inline_value {
                        Some(value) => FlagValue::Str(value.to_string()),
                        None => match args.get(i + 1) {
                            Some(next) if !next.starts_with('-') && !next.starts_with('@') => {
                                i += 1;
                                FlagValue::Str(next.clone())
                            }
                            _ => FlagValue::Bool(true),
                        },
                    };
                    result.unknown_flags.insert(name.to_string(), value);
                }
            }
        } else if arg.starts_with('-') {
            // 短选项没有扩展注册机制，无法延后判定，直接记错误。
            push_error(&mut result, format!("Unknown option: {arg}"));
        } else {
            // 其余 token 是位置消息；`@file` 已在上面的分支单独收集。
            if !result.print && result.messages.is_empty() && result.file_args.is_empty() {
                first_word = Some(i);
            }
            result.messages.push(arg.to_string());
        }

        i += 1;
    }

    if result.no_sandbox && (result.sandbox.is_some() || result.sandbox_backend.is_some()) {
        push_error(
            &mut result,
            "--no-sandbox cannot be combined with --sandbox or --sandbox-backend",
        );
    } else if result.sandbox.as_deref() == Some("danger-full-access")
        && result
            .sandbox_backend
            .as_deref()
            .is_some_and(|backend| backend != "none")
    {
        push_error(
            &mut result,
            "--sandbox-backend cannot be combined with --sandbox danger-full-access",
        );
    }

    if result.start_in_plan_mode {
        if result.permission_mode == Some(PermissionMode::BypassPermissions) {
            push_planning_error(
                &mut result,
                "cannot combine --plan with --permission-mode bypass",
            );
        }
        if result.planning_mode_override == Some(PlanMode::Off) {
            push_planning_error(&mut result, "cannot combine --plan with --planning=off");
        }
    }

    if acp_alias {
        if saw_non_acp_mode {
            push_error(
                &mut result,
                "--acp cannot be combined with a non-ACP --mode",
            );
        }
        result.mode = Some(Mode::Acp);
    }
    validate_combinations(&mut result);
    (result, first_word)
}

fn validate_combinations(args: &mut Args) {
    validate_api_key_flags(args);
    if let Some(error) = remote_availability_error(args) {
        push_error(args, error);
    }
    validate_headless_combinations(args);
}

#[cfg(test)]
mod tests;
