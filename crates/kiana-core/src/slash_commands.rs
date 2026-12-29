//! Kiana 斜杠命令注册表。内置命令、会话面板与交互命令共享同一份分派元数据。
//!
//! `SlashCommandInfo.sourceInfo` 是 [`crate::source_info::SourceInfo`]，`quit` 的描述含
//! `APP_NAME`（[`crate::config`]）。`kiana-ext-api`（L7）的 `extensions/types.ts` 与
//! `kiana-resources` 都要用，故定义在此而非 `kiana-resources`（`docs/wiki/reference/ARCHITECTURE.md` §3.5、§3.7）。
//!
//! TS: `packages/coding-agent/src/core/slash-commands.ts`。
//!
//! ## 展示字段与分派
//!
//! `BUILTIN_SLASH_COMMANDS` 的 49 项固定了 UI 顺序和 `name` / `description` / `argumentHint`。
//! `quit` 的 description 是 `Quit ${APP_NAME}`，在**首次访问**时运行期拼接（`APP_NAME` 可由
//! `package.json.kianaConfig.name` 覆盖，虽然当前取值是 `"kiana"`）。
//!
//! `docs/slash-commands.md` 里的 `/llama` 与 `/mcp` **不在**本表中：它们由扩展注册。不要添加。
//!
//! ## 设计原因与使用方式
//!
//! - 表用 `LazyLock<Vec<_>>` 而不是 `const`：`quit` 的 description 由 `format!` 在运行期
//!   分配 `String`，const/static 初始化器无法执行它（[`crate::config::APP_NAME`] 本身是
//!   编译期常量，问题在于拼接结果需要堆分配）；初始化只发生一次，
//!   `builtin_slash_commands()` 把同一份只读切片交给所有调用方。
//! - 本表**只有**内置命令。扩展注册的命令（`/llama`、`/mcp` 等）不在这里：
//!   `kiana-interactive` 的基座自动补全以本表为起点，并用本表的 `name` 集合在
//!   `get_built_in_command_conflict_diagnostics` 中检测扩展命令与内置命令重名。
//! - [`SlashCommandInfo`] 是扩展 API `getCommands()` 的返回元素；`kiana-server` 把它
//!   再导出为 `RpcSlashCommand`，camelCase 字段名是跨进程契约。`description` 为 `None`
//!   时整个键被省略（`skip_serializing_if`）。
//! - 改表中任何 `name` / `description` / `argument_hint` 都会让
//!   `crates/kiana-core/tests/slash_commands.rs` 与 fixture 的逐项对比失败。

use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

use crate::source_info::SourceInfo;

/// 斜杠命令的来源。TS: `slash-commands.ts#SlashCommandSource`
/// （`"extension" | "prompt" | "skill"`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SlashCommandSource {
    /// `"extension"`：扩展注册的命令。
    Extension,
    /// `"prompt"`：prompt 模板。
    Prompt,
    /// `"skill"`：技能命令。
    Skill,
}

/// 一条可执行的斜杠命令（扩展/prompt/技能）。
/// TS: `slash-commands.ts#SlashCommandInfo`。
///
/// 字段顺序是跨进程序列化契约：`name`、`description`、`source`、`sourceInfo`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlashCommandInfo {
    /// 命令名（不含 `/`）。
    pub name: String,
    /// 描述（扩展可以不给）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// 来源种类。
    pub source: SlashCommandSource,
    /// 定义该命令的资源的来源信息。
    pub source_info: SourceInfo,
}

/// 内置斜杠命令表的一项。TS: `slash-commands.ts#BuiltinSlashCommand`。
///
/// 字段顺序是序列化契约：`name`、`description`、`argumentHint`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuiltinSlashCommand {
    /// 命令名（不含 `/`）。
    pub name: String,
    /// 描述（逐字，供自动补全与帮助使用）。
    pub description: String,
    /// 参数提示（如 `<provider/model>`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub argument_hint: Option<String>,
}

/// How text print mode dispatches a registered slash command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadlessPolicy {
    Text,
    Host,
    Unsupported,
    Prompt,
}

/// Surfaces on which a command is available.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandSurface {
    Tui,
    Headless,
    Both,
}

impl CommandSurface {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tui => "tui",
            Self::Headless => "headless",
            Self::Both => "both",
        }
    }
}

/// Dispatch metadata kept outside the RPC-visible builtin command shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandMetadata {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub headless_policy: HeadlessPolicy,
    pub surface: CommandSurface,
    pub is_panel: bool,
}

use HeadlessPolicy::{Host, Prompt, Text, Unsupported};

impl CommandMetadata {
    const fn new(
        name: &'static str,
        aliases: &'static [&'static str],
        headless_policy: HeadlessPolicy,
        is_panel: bool,
    ) -> Self {
        let surface = match headless_policy {
            Unsupported => CommandSurface::Tui,
            Text | Host | Prompt => CommandSurface::Both,
        };
        Self {
            name,
            aliases,
            headless_policy,
            surface,
            is_panel,
        }
    }
}

struct CommandRegistration {
    metadata: CommandMetadata,
    presentation: Option<(&'static str, Option<&'static str>)>,
}

const fn builtin(
    name: &'static str,
    description: &'static str,
    argument_hint: Option<&'static str>,
    policy: HeadlessPolicy,
) -> CommandRegistration {
    CommandRegistration {
        metadata: CommandMetadata::new(name, &[], policy, false),
        presentation: Some((description, argument_hint)),
    }
}

const fn panel(name: &'static str) -> CommandRegistration {
    panel_with_policy(name, Text)
}

const fn panel_with_policy(name: &'static str, policy: HeadlessPolicy) -> CommandRegistration {
    CommandRegistration {
        metadata: CommandMetadata::new(name, &[], policy, true),
        presentation: None,
    }
}

// The registry has 64 entries: 49 built-ins with presentation, 13 panels, and
// the interactive /queue and /agent commands. Panel descriptions live in
// kiana-session. Extensions such as /mcp register independently.
const COMMANDS: &[CommandRegistration] = &[
    builtin("settings", "Open settings menu", None, Prompt),
    builtin(
        "config",
        "Read or update a setting with get or set",
        None,
        Prompt,
    ),
    builtin(
        "doctor",
        "Run read-only environment diagnostics",
        None,
        Host,
    ),
    builtin(
        "model",
        "Select model (opens selector UI)",
        Some("<provider/model>"),
        Prompt,
    ),
    builtin(
        "tree",
        "Navigate session tree (switch branches)",
        None,
        Prompt,
    ),
    builtin("thinking", "Set thinking level", Some("<level>"), Prompt),
    builtin(
        "scoped-models",
        "Choose models for the current session",
        None,
        Prompt,
    ),
    builtin(
        "export",
        "Export this session to a new .html or .jsonl file",
        None,
        Prompt,
    ),
    builtin(
        "bug",
        "Prepare a local diagnostic report without sending it",
        Some("<description>"),
        Prompt,
    ),
    builtin("copy", "Copy last agent message to clipboard", None, Prompt),
    builtin("name", "Set session display name", None, Prompt),
    builtin("session", "Show session info and stats", None, Prompt),
    CommandRegistration {
        metadata: CommandMetadata::new("rewind", &["checkpoint"], Unsupported, false),
        presentation: Some((
            "Rewind code or conversation to an earlier turn",
            Some("[list|show]"),
        )),
    },
    builtin(
        "undo",
        "Rewind the most recent user turn",
        None,
        Unsupported,
    ),
    builtin(
        "diff",
        "Show all workspace changes since the session baseline",
        Some("[path]"),
        Prompt,
    ),
    builtin(
        "stats",
        "Show usage statistics across sessions",
        Some(
            "[--days N] [--since DATE] [--until DATE] [--model MODEL] [--project PROJECT] [--no-cache] [--json]",
        ),
        Prompt,
    ),
    builtin(
        "release-notes",
        "Show release notes",
        Some("[latest|all|<version>|--since <ver>|<from>..<to>] [--json]"),
        Prompt,
    ),
    builtin(
        "ide",
        "Inspect or manage the IDE connection",
        Some("status [--json] | connect | disconnect | reconnect"),
        Prompt,
    ),
    builtin(
        "review",
        "Review changes with a read-only reviewer",
        Some(
            "[--scope uncommitted|base:<ref>|commit:<sha>|path:<spec>] [--effort low|medium|high] [--fix] [--gate]",
        ),
        Prompt,
    ),
    builtin("commit", "Prepare a Git commit", None, Prompt),
    builtin(
        "pr",
        "Prepare or update a GitHub pull request",
        Some("[--dry-run | --checks]"),
        Prompt,
    ),
    builtin(
        "worktree",
        "Create, list, or remove managed Git worktrees",
        Some("create [name] | list | remove <name> [--force]"),
        Prompt,
    ),
    builtin(
        "security-review",
        "Review changes for high-confidence security issues",
        Some("[--scope ...] [--effort ...] [--fix] [--gate]"),
        Prompt,
    ),
    builtin(
        "changelog",
        "Show full local CHANGELOG.md entries",
        None,
        Prompt,
    ),
    builtin("hotkeys", "Show all keyboard shortcuts", None, Prompt),
    builtin(
        "plan",
        "Enter, inspect, approve, or exit plan mode",
        Some("[prompt|status|edit|approve|off]"),
        Prompt,
    ),
    builtin(
        "goal",
        "Work toward a goal across turns until evidence proves it is done",
        Some("<goal>"),
        Prompt,
    ),
    builtin(
        "fork",
        "Create a new fork from a previous user message",
        None,
        Prompt,
    ),
    builtin(
        "trust",
        "Save project trust decision for future sessions",
        None,
        Prompt,
    ),
    builtin(
        "login",
        "Configure provider authentication",
        Some("<provider>"),
        Prompt,
    ),
    builtin("logout", "Remove provider authentication", None, Prompt),
    builtin("new", "Start a new session", None, Prompt),
    builtin(
        "compact",
        "Manually compact the session context",
        None,
        Prompt,
    ),
    builtin(
        "memory",
        "Show, edit, and rebuild persistent memory",
        Some("[status|list|show|edit|rebuild|audit]"),
        Prompt,
    ),
    builtin("dream", "Consolidate persistent memory", None, Unsupported),
    builtin(
        "fast",
        "Switch to the configured fast model or inspect fast mode",
        Some("[on|off]"),
        Prompt,
    ),
    builtin("resume", "Resume a different session", None, Prompt),
    builtin(
        "reload",
        "Reload keybindings, extensions, skills, prompts, themes, and context files",
        None,
        Prompt,
    ),
    builtin("quit", "Quit", None, Prompt),
    builtin(
        "help",
        "Show help and available slash commands",
        Some("[query]"),
        Text,
    ),
    builtin(
        "status",
        "Show session status, model, and config files",
        Some("[--json]"),
        Text,
    ),
    builtin(
        "cost",
        "Show session token usage and cost breakdown",
        Some("[--json]"),
        Text,
    ),
    builtin(
        "usage",
        "Show session token bucket and cache hit summary",
        Some("[--json]"),
        Text,
    ),
    builtin(
        "autocompact",
        "Show or toggle automatic context compaction",
        Some("[on|off]"),
        Text,
    ),
    builtin(
        "init",
        "Generate or refine AGENTS.md project instructions",
        Some("[instructions]"),
        Prompt,
    ),
    builtin(
        "setup-github",
        "Create the GitHub Actions workflow for Kiana",
        None,
        Unsupported,
    ),
    builtin(
        "skills",
        "Inspect loaded skills and diagnostics",
        None,
        Unsupported,
    ),
    builtin(
        "hooks",
        "Inspect configured hooks and policy status",
        None,
        Unsupported,
    ),
    builtin(
        "theme",
        "Preview and switch color themes",
        Some("[name]"),
        Unsupported,
    ),
    panel("permissions"),
    panel("sandbox"),
    panel("tasks"),
    panel("work"),
    panel_with_policy("fleet", Unsupported),
    panel("workflow"),
    panel("flow"),
    panel_with_policy("charter", Unsupported),
    panel("restore"),
    panel("todos"),
    panel("agents"),
    panel("requirements"),
    panel("context"),
    CommandRegistration {
        metadata: CommandMetadata::new("agent", &[], Unsupported, false),
        presentation: None,
    },
    CommandRegistration {
        metadata: CommandMetadata::new("queue", &[], Unsupported, false),
        presentation: None,
    },
];

/// Builtin descriptions and argument hints in UI order.
pub static BUILTIN_SLASH_COMMANDS: LazyLock<Vec<BuiltinSlashCommand>> = LazyLock::new(|| {
    COMMANDS
        .iter()
        .filter_map(|entry| {
            let (description, hint) = entry.presentation?;
            let name = entry.metadata.name;
            Some(BuiltinSlashCommand {
                name: name.to_owned(),
                description: if name == "quit" {
                    format!("{description} {}", crate::config::APP_NAME)
                } else {
                    description.to_owned()
                },
                argument_hint: hint.map(str::to_owned),
            })
        })
        .collect()
});

/// Registered builtin, panel, and interactive-only command metadata.
pub fn builtin_command_metadata() -> &'static [CommandMetadata] {
    static METADATA: LazyLock<Vec<CommandMetadata>> =
        LazyLock::new(|| COMMANDS.iter().map(|entry| entry.metadata).collect());
    &METADATA
}

/// Finds a canonical command or alias, without the leading slash.
pub fn lookup_command_metadata(name: &str) -> Option<&'static CommandMetadata> {
    builtin_command_metadata()
        .iter()
        .find(|entry| entry.name == name || entry.aliases.contains(&name))
}

/// Read-only Work commands.
pub const WORK_READ_SUBCOMMANDS: &[&str] = &[
    "list",
    "timeline",
    "status",
    "runs",
    "receipts",
    "evidence",
    "facts",
    "budget",
    "compile",
    "subpm",
    "handoff",
    "inbox",
    "return",
    "focus",
    "approvals",
    "decisions",
];

/// Work commands that require an interactive surface.
pub const WORK_WRITE_SUBCOMMANDS: &[&str] = &[
    "home",
    "new",
    "pick",
    "create",
    "use",
    "submit",
    "verify",
    "rework",
    "acceptance",
    "close",
    "fork",
    "plan",
    "contract",
    "pause",
    "resume",
    "run-now",
    "accept",
    "abandon",
    "approve",
    "deny",
    "board",
    "memory",
    "pin",
    "unpin",
    "link",
    "schedule",
    "profile",
    "workspace",
    "portfolio",
    "grants",
    "recovery",
    "connector",
    "audit",
    "model",
    "integration",
];

/// 内置斜杠命令表的只读视图（`LazyLock` 首次访问时构建）。
/// TS: `slash-commands.ts#BUILTIN_SLASH_COMMANDS`。
///
/// 返回 `'static` 切片，与 [`BUILTIN_SLASH_COMMANDS`] 指向同一存储；调用方无需克隆。
pub fn builtin_slash_commands() -> &'static [BuiltinSlashCommand] {
    BUILTIN_SLASH_COMMANDS.as_slice()
}

/// Resolve aliases before dispatch without adding duplicate help entries.
pub fn canonical_slash_command_name(name: &str) -> &str {
    lookup_command_metadata(name).map_or(name, |entry| entry.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_has_the_registered_builtin_entries_in_order() {
        let names: Vec<&str> = builtin_slash_commands()
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(names.len(), 49);
        assert!(
            builtin_slash_commands()
                .iter()
                .all(|c| !c.description.trim().is_empty())
        );
        assert_eq!(
            names,
            [
                "settings",
                "config",
                "doctor",
                "model",
                "tree",
                "thinking",
                "scoped-models",
                "export",
                "bug",
                "copy",
                "name",
                "session",
                "rewind",
                "undo",
                "diff",
                "stats",
                "release-notes",
                "ide",
                "review",
                "commit",
                "pr",
                "worktree",
                "security-review",
                "changelog",
                "hotkeys",
                "plan",
                "goal",
                "fork",
                "trust",
                "login",
                "logout",
                "new",
                "compact",
                "memory",
                "dream",
                "fast",
                "resume",
                "reload",
                "quit",
                "help",
                "status",
                "cost",
                "usage",
                "autocompact",
                "init",
                "setup-github",
                "skills",
                "hooks",
                "theme",
            ]
        );
    }

    #[test]
    fn argument_hints_match_the_builtin_table() {
        let hints: Vec<(&str, Option<&str>)> = builtin_slash_commands()
            .iter()
            .filter(|c| c.argument_hint.is_some())
            .map(|c| (c.name.as_str(), c.argument_hint.as_deref()))
            .collect();
        assert_eq!(
            hints,
            [
                ("model", Some("<provider/model>")),
                ("thinking", Some("<level>")),
                ("bug", Some("<description>")),
                ("rewind", Some("[list|show]")),
                ("diff", Some("[path]")),
                (
                    "stats",
                    Some(
                        "[--days N] [--since DATE] [--until DATE] [--model MODEL] [--project PROJECT] [--no-cache] [--json]"
                    )
                ),
                (
                    "release-notes",
                    Some("[latest|all|<version>|--since <ver>|<from>..<to>] [--json]"),
                ),
                (
                    "ide",
                    Some("status [--json] | connect | disconnect | reconnect")
                ),
                (
                    "review",
                    Some(
                        "[--scope uncommitted|base:<ref>|commit:<sha>|path:<spec>] [--effort low|medium|high] [--fix] [--gate]"
                    ),
                ),
                ("pr", Some("[--dry-run | --checks]")),
                (
                    "worktree",
                    Some("create [name] | list | remove <name> [--force]")
                ),
                (
                    "security-review",
                    Some("[--scope ...] [--effort ...] [--fix] [--gate]")
                ),
                ("plan", Some("[prompt|status|edit|approve|off]")),
                ("goal", Some("<goal>")),
                ("login", Some("<provider>")),
                ("memory", Some("[status|list|show|edit|rebuild|audit]")),
                ("fast", Some("[on|off]")),
                ("help", Some("[query]")),
                ("status", Some("[--json]")),
                ("cost", Some("[--json]")),
                ("usage", Some("[--json]")),
                ("autocompact", Some("[on|off]")),
                ("init", Some("[instructions]")),
                ("theme", Some("[name]")),
            ]
        );
    }

    #[test]
    fn quit_uses_app_name_and_docs_commands_are_absent() {
        let quit = builtin_slash_commands()
            .iter()
            .find(|c| c.name == "quit")
            .expect("quit");
        assert_eq!(
            quit.description,
            format!("Quit {}", crate::config::APP_NAME)
        );
        assert!(
            builtin_slash_commands()
                .iter()
                .all(|c| c.name != "llama" && c.name != "mcp")
        );
    }
}
