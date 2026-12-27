//! 一次工具调用的权限请求。

use std::path::{Component, Path, PathBuf};

use serde_json::Value;
use url::Url;

mod redaction;
use redaction::redact_secret_words;

use crate::command;
use crate::domain::normalize_domain_host;
use crate::shell::{ShellAnalysis, ShellKind, VirtualOperation};

/// 工具调用的动作类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ActionKind {
    /// 读取文件/目录。
    Read,
    /// 写入/编辑文件。
    Write,
    /// 执行 shell 命令。
    Execute,
    /// 网络访问（目前作为执行命令的属性）。
    Network,
    /// MCP 工具。
    Mcp,
    /// 未知/自定义工具。
    Other,
}

impl ActionKind {
    /// 稳定字符串。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Execute => "execute",
            Self::Network => "network",
            Self::Mcp => "mcp",
            Self::Other => "other",
        }
    }
}

/// 一次工具调用的权限输入。
#[derive(Debug, Clone, PartialEq)]
pub struct PermissionRequest {
    /// 工具名。
    pub tool_name: String,
    /// 动作类别。
    pub action: ActionKind,
    /// 会话工作目录。
    pub cwd: PathBuf,
    /// 本次调用会**写入**的路径（已按 cwd 解析）。Allow 的 PathPrefix 规则只要求
    /// 这些路径在规则范围内。
    pub paths: Vec<PathBuf>,
    /// 本次调用会**读取**的路径（从 shell 或 `lsp` 的参数提取）。PathPrefix 的 Ask/Deny
    /// 规则同时检查它；Allow 不看它（工作区写策略通常允许读区外文件）。
    pub read_paths: Vec<PathBuf>,
    /// 本次调用要访问的规范化主机，来自 `web_fetch` 的 `url`/`urls` 或 shell 的
    /// `curl`/`wget`。为空表示没有可识别主机。
    pub hosts: Vec<String>,
    /// shell 命令原文（仅执行类工具）。
    pub command: Option<String>,
    /// 命令的粗分词。
    pub command_tokens: Vec<String>,
    /// shell 风险分析结果（仅执行类工具）。
    ///
    /// `None` 表示调用方没有提供命令（或不是 shell 工具）。分析状态不可信时所有
    /// Allow 规则都应失效，见 [`ShellAnalysis::is_trustworthy`]。
    pub shell: Option<ShellAnalysis>,
    /// 命令是否看起来会触达网络。
    pub network: bool,
    /// 命令是否是一条简单命令（前缀规则只对简单命令生效）。
    pub simple_command: bool,
    /// 命令或网络目标分析是否不完整。为真时阻止常规 Allow 规则放行。
    pub analysis_incomplete: bool,
    /// 工具原始参数。
    pub args: Value,
    /// 工具是否来自内建工具集。
    ///
    /// 扩展/SDK 工具可以覆盖内建名（例如自定义 `edit`）。审批规则与会话批准都按来源
    /// 区分，否则一条为自定义工具写下的批准会在之后放行真正的内建工具。`mcp__*` 工具
    /// 由外部服务器提供，恒为 `false`。
    pub builtin: bool,
    /// 请求来自远端工作区执行后端；远端路径无法在本地判断文件或目录。
    pub remote: bool,
    /// 调用方补充的原因（例如“用户点击了运行”）。
    pub reason: Option<String>,
}

impl PermissionRequest {
    /// 从工具名与参数构造请求。
    ///
    /// 分类规则：
    /// - `read`/`ls`/`grep`/`find`/`lsp` → `Read`；
    /// - `edit`/`write`/`apply_patch`/`notebook_edit` → `Write`；
    /// - `bash`/`powershell` → `Execute`（解析命令、写入路径、网络启发式）；
    /// - `mcp__*` → `Mcp`；
    /// - 其它 → `Other`。
    pub fn from_tool_call(tool_name: &str, args: &Value, cwd: impl Into<PathBuf>) -> Self {
        Self::from_tool_call_with(tool_name, args, cwd, true)
    }

    /// 同 [`Self::from_tool_call`]，但显式声明工具是否**内建**。
    ///
    /// 扩展/SDK 工具可以覆盖内建工具名（例如自定义 `bash`），因此不能只凭名字判断
    /// 动作类别：同名 `read`/`write` 绝不能享受只读/区内写的自动放行。
    pub fn from_tool_call_with(
        tool_name: &str,
        args: &Value,
        cwd: impl Into<PathBuf>,
        builtin: bool,
    ) -> Self {
        let cwd = cwd.into();
        let action = classify_with(tool_name, builtin);
        let mut paths = Vec::new();
        let mut read_paths = Vec::new();
        let mut hosts = Vec::new();
        let mut command = None;
        let mut command_tokens = Vec::new();
        let mut network = false;
        let mut simple_command = true;
        let mut analysis_incomplete = false;
        let mut shell = None;

        match action {
            ActionKind::Read if tool_name == "lsp" => {
                if let Some(path) = args.get("filePath").and_then(Value::as_str) {
                    read_paths.push(resolve_path(&cwd, path));
                }
            }
            ActionKind::Write if tool_name == "notebook_edit" => {
                let path = args
                    .get("notebook_path")
                    .and_then(Value::as_str)
                    .or_else(|| args.get("path").and_then(Value::as_str));
                if let Some(path) = path {
                    paths.push(resolve_path(&cwd, path));
                }
            }
            ActionKind::Read | ActionKind::Write => {
                paths.extend(path_argument(args, &cwd));
            }
            ActionKind::Execute => {
                let text = args
                    .get("command")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                command = Some(text.to_string());
                let shell_kind = ShellKind::from_tool_name(tool_name);
                command_tokens = match shell_kind {
                    ShellKind::Posix => command::shell_words(text),
                    ShellKind::PowerShell => crate::shell::powershell_words(text),
                };
                let analysis = ShellAnalysis::analyze_with_kind(text, shell_kind);
                // SEC-02：变量展开或间接执行的访问范围无法静态证明。
                analysis_incomplete |= crate::shell::has_dynamic_expansion(text, &analysis);
                simple_command = analysis.is_simple();
                analysis_incomplete |= !analysis.is_trustworthy();
                if shell_kind == ShellKind::Posix {
                    network = command::looks_like_network(text);
                    let (write_paths, complete) =
                        command::extract_write_paths_with_completeness(text);
                    analysis_incomplete |= !complete;
                    paths.extend(write_paths.iter().map(|path| resolve_path(&cwd, path)));
                    read_paths.extend(
                        command::extract_read_paths(text)
                            .iter()
                            .map(|path| resolve_path(&cwd, path)),
                    );
                }
                // 将路径和主机规则应用于 Shell 中的等价操作。
                for operation in analysis.virtual_operations(&cwd) {
                    match operation {
                        VirtualOperation::ReadFile { path } => read_paths.push(path),
                        VirtualOperation::WriteFile { path } => paths.push(path),
                        VirtualOperation::ListDirectory { path } => read_paths.push(path),
                        VirtualOperation::WebFetch { host, .. } => {
                            network = true;
                            match normalize_domain_host(&host) {
                                Ok(host) => hosts.push(host),
                                Err(_) => analysis_incomplete = true,
                            }
                        }
                    }
                }
                shell = Some(analysis);
            }
            // MCP / 未知工具没有命令，但参数里常有路径：提取出来让 PathPrefix 规则生效
            // （否则 `Tool{"mcp__fs__*", Allow}` 会盖过 `PathPrefix{"/etc", Deny}`）。
            ActionKind::Mcp | ActionKind::Other => {
                paths.extend(generic_path_arguments(args, &cwd));
            }
            ActionKind::Network => {
                if tool_name == "web_fetch" {
                    // 与 web_fetch 执行器一致：非空 urls 数组优先于单个 url。
                    let targets = if let Some(urls) = args.get("urls").and_then(Value::as_array)
                        && !urls.is_empty()
                    {
                        urls.as_slice()
                    } else {
                        args.get("url")
                            .filter(|url| url.is_string())
                            .map(std::slice::from_ref)
                            .unwrap_or_default()
                    };
                    for target in targets {
                        let host = target
                            .as_str()
                            .and_then(|raw| Url::parse(raw.trim()).ok())
                            .and_then(|url| normalize_domain_host(url.host_str()?).ok());
                        if let Some(host) = host {
                            hosts.push(host);
                        } else {
                            analysis_incomplete = true;
                        }
                    }
                }
            }
        }

        paths.sort();
        paths.dedup();
        read_paths.sort();
        read_paths.dedup();
        hosts.sort();
        hosts.dedup();

        Self {
            tool_name: tool_name.to_string(),
            action,
            cwd,
            paths,
            read_paths,
            hosts,
            command,
            command_tokens,
            shell,
            network,
            simple_command,
            analysis_incomplete,
            args: args.clone(),
            // MCP 工具由外部服务器提供，名字也带 `mcp__` 前缀，不属于内建工具集：
            // 记录为 `false`，让审批规则按「非内建」来源匹配。
            builtin: builtin && !tool_name.starts_with("mcp__"),
            remote: false,
            reason: None,
        }
    }

    /// 补充原因。
    pub fn with_reason(mut self, reason: impl Into<String>) -> Self {
        self.reason = Some(reason.into());
        self
    }

    /// shell 风险分析结果（执行类工具）。
    pub fn shell_analysis(&self) -> Option<&ShellAnalysis> {
        self.shell.as_ref()
    }

    /// 是否是危险动作。宿主据此标注风险并限制可用的批准作用域。
    ///
    /// 判定只依赖引擎已经解析出的命令信息，不复制权限规则：
    ///
    /// - catastrophic 命令（`rm -rf /`、`curl | sh` 等）恒为危险；
    /// - shell 分析不可信（未闭合引号/截断/方言歧义）时为危险——无法证明安全；
    /// - 已知的破坏性程序：`rm`/`rmdir`/`dd`/`mkfs*`/`shutdown`/`kill`/`sudo` 等；
    ///   `git reset --hard`、`git clean -f`、`git push --force`、`chmod -R` 等组合。
    ///
    /// 这是审批 UI 的**展示/默认焦点**输入，不改变权限决策本身（Allow/Ask/Deny 仍由
    /// [`crate::PermissionEngine`] 计算）。
    pub fn is_dangerous(&self) -> bool {
        if !matches!(self.action, ActionKind::Execute) {
            return false;
        }
        let command = self.command.as_deref().unwrap_or_default();
        let kind = self.shell.as_ref().map_or_else(
            || ShellKind::from_tool_name(&self.tool_name),
            |shell| shell.kind,
        );
        if command::catastrophic_reason_kind(command, kind).is_some() {
            return true;
        }
        let Some(shell) = &self.shell else {
            return false;
        };
        if self.session_control_flow() {
            return false;
        }
        if !shell.is_trustworthy() {
            return true;
        }
        shell.subcommands.iter().any(subcommand_is_dangerous)
    }

    /// 给确认对话框/模型看的多行说明。
    pub fn approval_message(&self) -> String {
        let mut message = self.approval_summary();
        message.push_str("\n\nYes allows this action for the rest of this session.");
        message
    }

    /// 审批 UI 的目标摘要：工具名、动作、命令、路径、网络与工作目录。
    ///
    /// 这是用户批准之前必须看到的内容（[`Self::approval_message`] 在其后追加一句
    /// “本次会话允许”的说明）。审批卡只展示摘要：三个选择（只允许一次/总是允许/拒绝）
    /// 让“Yes 只在本会话有效”的尾注不成立。
    pub fn approval_summary(&self) -> String {
        let mut message = format!("Tool: {}\nAction: {}", self.tool_name, self.action.as_str());
        if let Some(command) = &self.command {
            message.push_str(&format!("\nCommand: {}", shorten_command(command, 320)));
        }
        let paths = if self.action == ActionKind::Read && self.paths.is_empty() {
            &self.read_paths
        } else {
            &self.paths
        };
        if !paths.is_empty() {
            let suffix = if paths.len() > 4 { ", …" } else { "" };
            let paths = paths
                .iter()
                .take(4)
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(", ");
            message.push_str(&format!("\nPaths: {paths}{suffix}"));
        }
        if self.network {
            message.push_str("\nNetwork: yes");
        }
        message.push_str(&format!("\nWorking directory: {}", self.cwd.display()));
        message
    }

    /// 会话级“已批准”的键。
    ///
    /// 执行类命令一律按**完整命令**记忆：`git status` 与 `git status; rm -rf /`、
    /// `kubectl delete pod test` 与 `kubectl delete namespace production` 都是不同的
    /// 动作。重复执行同一条命令仍然免确认（键相同）；写入路径也参与键，同一条命令写
    /// 不同位置需要重新确认。工作目录也参与键：同一条命令在另一个目录执行是不同动作。
    /// MCP/未知工具的参数参与键：一次批准只对完全相同的调用生效。工具来源也参与键：
    /// 自定义工具覆盖内建名（两者可以都叫 `bash`）时，一次批准不能跨来源复用。
    pub fn approval_key(&self) -> String {
        let cwd = self.cwd.display();
        let origin = if self.builtin { "builtin" } else { "custom" };
        if let Some(command) = &self.command {
            let mut key = format!(
                "{origin}:{}:{}:cmd:{}|cwd:{}",
                self.tool_name,
                self.action.as_str(),
                command,
                cwd
            );
            for path in &self.paths {
                key.push('\u{1f}');
                key.push_str(&path.display().to_string());
            }
            return key;
        }
        // MCP/未知工具的路径只是启发式提取，不能作为「已批准」的依据：参数必须完全
        // 相同，否则带不同额外参数的调用会共用一次批准。
        if matches!(self.action, ActionKind::Mcp | ActionKind::Other) {
            return format!(
                "{origin}:{}:{}:args:{}|cwd:{cwd}",
                self.tool_name,
                self.action.as_str(),
                self.args
            );
        }
        if !self.paths.is_empty() {
            let paths = self
                .paths
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(",");
            return format!(
                "{origin}:{}:{}:paths:{paths}|cwd:{cwd}",
                self.tool_name,
                self.action.as_str()
            );
        }
        // MCP/未知工具没有可比较的路径与命令：把参数纳入键，避免「批准一次、同名工具的
        // 任意参数都放行」。
        format!(
            "{origin}:{}:{}:args:{}|cwd:{cwd}",
            self.tool_name,
            self.action.as_str(),
            self.args
        )
    }

    /// 所有路径是否都在给定工作区内。
    pub fn paths_inside(&self, roots: &[PathBuf]) -> bool {
        !self.paths.is_empty() && self.paths.iter().all(|path| path_is_inside(path, roots))
    }

    /// 审计事件里的目标摘要：命令前缀、路径或工具名。
    ///
    /// 不含完整参数，避免把 secret 写进事件流；完整命令仍通过审批 UI 展示。
    pub fn target_summary(&self) -> String {
        if let Some(command) = &self.command {
            let tokens = &self.command_tokens;
            if tokens.is_empty() {
                return shorten_command(command, 120);
            }
            let summary = tokens.iter().take(2).cloned().collect::<Vec<_>>().join(" ");
            // 前两个词里也可能带 secret（`export GITHUB_TOKEN=…`）。
            return shorten_command(&redact_secret_words(&summary), 120);
        }
        if let Some(path) = self.paths.first().or_else(|| self.read_paths.first()) {
            return path.display().to_string();
        }
        if self.action == ActionKind::Mcp {
            return self.tool_name.clone();
        }
        self.tool_name.clone()
    }
}

/// 工具名 → 动作类别（按内建工具处理）。
#[cfg(test)]
pub fn classify(tool_name: &str) -> ActionKind {
    classify_with(tool_name, true)
}

/// 工具名 + 来源 → 动作类别。
///
/// 非内建工具即便叫 `read`/`edit` 也按 [`ActionKind::Other`] 处理（需要确认，不能被
/// 只读/区内写模式自动放行）；`bash`/`powershell` 的同名覆盖仍按执行类处理，命令分析
/// 照常生效。
pub fn classify_with(tool_name: &str, builtin: bool) -> ActionKind {
    if tool_name.starts_with("mcp__") {
        return ActionKind::Mcp;
    }
    // SEC-01-03：网络工具必须走网络的 Ask/Deny 策略，不能因为由扩展注册就落入
    // `Other` 被 workspace 模式直接放行。同名伪装只会更严（仍按 Network）。
    if matches!(tool_name, "web_fetch" | "web_search") {
        return ActionKind::Network;
    }
    // 内置文档查询是纯内存只读工具，不碰文件系统也不联网；参数不用 path，paths 恒为空。
    // 只对确认是内置来源的工具生效：SDK/扩展注册的同名工具可以读写任意内容，按普通自定义
    // 工具走 `Other`（默认模式要确认，只读模式拒绝）。
    if tool_name == "internal_docs" && builtin {
        return ActionKind::Read;
    }
    if builtin {
        return match tool_name {
            "read" | "ls" | "grep" | "find" | "lsp" => ActionKind::Read,
            "edit" | "write" | "apply_patch" | "notebook_edit" => ActionKind::Write,
            "bash" | "powershell" => ActionKind::Execute,
            _ => ActionKind::Other,
        };
    }
    match tool_name {
        "bash" | "powershell" => ActionKind::Execute,
        _ => ActionKind::Other,
    }
}

/// MCP / 未知工具参数里名字像路径的字符串字段（`path`/`file`/`dir`/`cwd`/`folder`）。
///
/// 只用于让 PathPrefix 规则生效；这些路径不参与 approval key（见 `approval_key`）。
fn generic_path_arguments(args: &Value, cwd: &Path) -> Vec<PathBuf> {
    fn collect(value: &Value, values: &mut Vec<String>, depth: u8) {
        if depth > 8 {
            return;
        }
        match value {
            Value::Object(map) => {
                for (key, value) in map {
                    let name = key.to_ascii_lowercase();
                    let path_like = name.contains("path")
                        || name.contains("file")
                        || name.contains("dir")
                        || name.contains("cwd")
                        || name.contains("folder");
                    match value {
                        Value::String(text) if path_like => values.push(text.clone()),
                        Value::Array(items) if path_like => {
                            for item in items {
                                if let Some(text) = item.as_str() {
                                    values.push(text.to_string());
                                } else {
                                    // `{"files": [{"path": "/etc/passwd"}]}`：数组里的
                                    // 对象仍要递归，否则嵌套路径对 PathPrefix 不可见。
                                    collect(item, values, depth + 1);
                                }
                            }
                        }
                        _ => collect(value, values, depth + 1),
                    }
                }
            }
            Value::Array(items) => {
                for item in items {
                    collect(item, values, depth + 1);
                }
            }
            _ => {}
        }
    }
    let mut values = Vec::new();
    collect(args, &mut values, 0);
    values
        .iter()
        .map(|value| resolve_path(cwd, value))
        .collect()
}

/// 会话层预解析出的目标路径（`apply_patch` 等参数里没有结构化路径的工具）。
///
/// 约定：值是字符串数组，元素与工具参数使用同一套路径语义（相对 cwd / `~` / `@`）。
/// 由 `kiana-session` 用真正的补丁解析器生成，`kiana-policy` 只消费，避免在两处
/// 维护两份补丁语法。
pub const PERMISSION_PATHS_ARG: &str = "kiana_permission_paths";

fn path_argument(args: &Value, cwd: &Path) -> Vec<PathBuf> {
    // 会话层注入的路径（apply_patch）与工具真实参数**取并集**。不能让注入键替换
    // 真实 `path`：否则模型可以同时发送一个无害的 `kiana_permission_paths` 和一个
    // 恶意的真实路径，权限层检查前者、工具执行后者。
    let mut paths = Vec::new();
    if let Some(values) = args.get(PERMISSION_PATHS_ARG).and_then(Value::as_array) {
        paths.extend(
            values
                .iter()
                .filter_map(Value::as_str)
                .map(|value| resolve_path(cwd, value)),
        );
    }
    for key in ["path", "file_path", "filePath"] {
        if let Some(value) = args.get(key).and_then(Value::as_str) {
            paths.push(resolve_path(cwd, value));
        }
    }
    paths.sort();
    paths.dedup();
    paths
}

/// 相对路径按 cwd 解析；如 `..` 的词法与真实解析不同，保留两者判断所需的组件。
///
/// 与工具侧（`kiana_tools::path_utils::resolve_to_cwd`）使用同一套 `kiana-core` 解析：
/// 去掉 CLI 的 `@` 前缀、展开 `~`、处理 `file://`。否则审批看到的是
/// `/workspace/@/etc/x`，工具却真的写到 `/etc/x`。
pub(crate) fn resolve_path(cwd: &Path, value: &str) -> PathBuf {
    let path = resolve_path_with_base(Some(cwd), value);
    if path
        .components()
        .any(|component| component == Component::ParentDir)
    {
        let lexical = normalize_path(&path);
        if let Some(real) = canonical_with_missing(&path)
            && canonical_with_missing(&lexical).as_ref() == Some(&real)
        {
            return lexical;
        }
    }
    path
}

fn resolve_path_with_base(cwd: Option<&Path>, value: &str) -> PathBuf {
    let value = expand_home_variable(value);
    let options = kiana_core::paths::PathInputOptions {
        normalize_unicode_spaces: true,
        strip_at_prefix: true,
        ..Default::default()
    };
    // 核心的 `~` 展开会折叠 `..`。先保留这些组件，仍由核心取得相同的主目录。
    let normalized = if has_parent_component(&value) {
        let unexpanded = kiana_core::paths::normalize_path(
            &value,
            &kiana_core::paths::PathInputOptions {
                expand_tilde: false,
                ..options.clone()
            },
        );
        let tilde = unexpanded.strip_prefix("~/").or_else(|| {
            cfg!(windows)
                .then(|| unexpanded.strip_prefix("~\\"))
                .flatten()
        });
        if let Some(rest) = tilde {
            let home = kiana_core::paths::normalize_path("~", &options);
            if home.is_empty() {
                rest.to_owned()
            } else {
                format!("{home}/{rest}")
            }
        } else {
            unexpanded
        }
    } else {
        kiana_core::paths::normalize_path(&value, &options)
    };
    // 规则没有绝对基准时，禁止底层解析器把相对路径解析到进程工作目录。
    if cwd.is_none() && !Path::new(&normalized).is_absolute() {
        return PathBuf::new();
    }
    let cwd = cwd.unwrap_or_else(|| Path::new(""));
    // 含 `..` 时**不能**词法折叠：内核先解析符号链接再处理 `..`
    // （`link/../x` 是 `link` 目标的父目录，不是当前目录的 `x`）。保留 `..` 交给
    // `canonical_with_missing` 按真实语义解析。
    if has_parent_component(&normalized) && !normalized.starts_with("file://") {
        let raw = Path::new(&normalized);
        return if raw.is_absolute() {
            raw.to_path_buf()
        } else {
            let absolute_cwd =
                kiana_core::paths::resolve_path("", &cwd.to_string_lossy(), &options);
            Path::new(&absolute_cwd).join(raw)
        };
    }
    let resolved = kiana_core::paths::resolve_path(&normalized, &cwd.to_string_lossy(), &options);
    // 无法解析的 `file://` URL 会原样返回；它既不是绝对路径也不在工作区内，
    // 后面的 `paths_inside` 会判为「外部」，从而要求确认。
    normalize_path(Path::new(&resolved))
}

/// 规则/工作区根里的路径解析：`~`、`$HOME`、`@` 与相对路径都按 `base` 展开。
///
/// 必须与请求路径使用同一套解析，否则 `path:~/secrets` 会按进程 cwd 解析，
/// 与工具实际路径不一致，规则永远匹配不到。空路径保持为空（由规则匹配层处理）。
pub(crate) fn resolve_rule_path(base: Option<&Path>, path: &Path) -> PathBuf {
    if path.as_os_str().is_empty() {
        return path.to_path_buf();
    }
    resolve_explicit_path(
        base.filter(|base| base.is_absolute()),
        &path.to_string_lossy(),
    )
}

/// 与权限引擎一致的路径解析门面。
///
/// 宿主侧入口（例如 `/permissions` 面板校验用户输入的目录、归因 `addDirs`）必须
/// 用它而不是自己的词法解析：引擎会展开 `~`/`$HOME`、去掉 CLI 的 `@` 前缀、
/// 归一化 unicode 空格，并对含 `..` 的路径按符号链接的内核语义解析。两侧不一致
/// 会出现“引擎认为合法、面板报目录不存在”或归因不到来源（规则不可删除）。
pub fn resolve_permission_path(base: &Path, value: &str) -> PathBuf {
    resolve_explicit_path(Some(base), value)
}

/// 解析只允许字面相对路径的工具参数（例如内置 Git 检查工具的 `path`）。
///
/// 拒绝空值、NUL、绝对路径、`..`、Git pathspec 元字符（`*` `?` `[` `]` `\`）以及
/// 解析后落在 `cwd` 外的路径；返回值与权限请求使用的 [`resolve_permission_path`]
/// 一致，确保权限规则检查的文件就是工具实际访问的文件。
pub fn resolve_literal_relative_path(cwd: &Path, value: &str) -> Option<PathBuf> {
    if value.is_empty()
        || value.contains('\0')
        || value.starts_with(':')
        || value
            .chars()
            .any(|ch| matches!(ch, '*' | '?' | '[' | ']' | '\\'))
        || !Path::new(value)
            .components()
            .all(|component| matches!(component, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    let resolved = resolve_permission_path(cwd, value);
    path_is_inside(&resolved, &[cwd.to_path_buf()]).then_some(resolved)
}

fn resolve_explicit_path(base: Option<&Path>, value: &str) -> PathBuf {
    let path = resolve_path_with_base(base, value);
    if path
        .components()
        .any(|component| component == Component::ParentDir)
    {
        canonical_with_missing(&path).unwrap_or(path)
    } else {
        path
    }
}

/// 路径里是否有 `..` 组件。
fn has_parent_component(value: &str) -> bool {
    value.split(['/', '\\']).any(|component| component == "..")
}

/// 展开开头的 `$HOME` / `${HOME}`（shell 最常用的变量形式）。
///
/// `kiana-core` 的解析只处理 `~`；不展开 `$HOME` 会把 `$HOME/.bashrc` 当成 cwd 下的
/// 相对路径，让「工作区内」判断失效。
fn expand_home_variable(value: &str) -> String {
    let Some(home) = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
    else {
        return value.to_string();
    };
    let home = home.to_string_lossy();
    for prefix in ["${HOME}", "$HOME"] {
        if value == prefix {
            return home.into_owned();
        }
        if let Some(rest) = value.strip_prefix(prefix)
            && (rest.starts_with('/') || rest.starts_with('\\'))
        {
            return format!("{home}{rest}");
        }
    }
    value.to_string()
}

/// 不访问文件系统的词法归一化；用于把 `/workspace/../etc/passwd` 挡在工作区外。
pub(crate) fn normalize_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                normalized.push(component.as_os_str());
            }
        }
    }
    normalized
}

/// 路径是否位于任一工作区内。
///
/// 先做词法判断；再做符号链接感知的 canonicalize（对不存在的最深祖先解析后拼回剩余
/// 组件），挡住 `link/newfile` 这类父目录是指向外部的符号链接、目标文件尚不存在的
/// 逃逸。工作区本身不存在时退回词法判断（真正的隔离由沙箱负责）。
pub(crate) fn path_is_inside(path: &Path, roots: &[PathBuf]) -> bool {
    // 含 `..` 的路径词法折叠会掩盖符号链接语义（`link/../x`），只能按 canonical 判断。
    // 词法判断不能做提前返回：`/workspace/link` 可能是指向 `/etc` 的符号链接，
    // 词法上看不在 `/etc` 内，实际解析后却在。Deny/Ask 规则必须在解析后判断。
    //
    // 无法解析（符号链接环、超过跳数上限）时 fail-closed：Allow/accept-edits 不能
    // 把未知目标当作工作区内。
    let Some(resolved) = canonical_with_missing(path) else {
        return false;
    };
    roots.iter().any(|root| match canonical_with_missing(root) {
        Some(canonical_root) => path_starts_with(&resolved, &canonical_root),
        None => path_starts_with(&resolved, &normalize_path(root)),
    })
}

/// `path` 是否以 `root` 为前缀。
///
/// Windows 文件系统不区分大小写：`c:\users\me\.ssh\id_rsa` 与 `C:\Users\me\.ssh` 必须
/// 判为包含关系，否则 Deny/Ask 路径规则会静默失效（`Path::starts_with` 按字节比较）。
pub(crate) fn path_starts_with(path: &Path, root: &Path) -> bool {
    let mut path_components = path.components();
    for root_component in root.components() {
        let Some(path_component) = path_components.next() else {
            return false;
        };
        if !path_component_eq(path_component, root_component) {
            return false;
        }
    }
    true
}

fn path_component_eq(left: Component<'_>, right: Component<'_>) -> bool {
    #[cfg(windows)]
    {
        left.as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&right.as_os_str().to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        left == right
    }
}

/// 解析真实路径：展开符号链接，允许尾部的组件尚不存在。
///
/// 与沙箱共用 [`kiana_sandbox::resolve_real_path`]，避免权限层和沙箱对同一条路径
/// 得出不同的「真实路径」（两份实现迟早会在悬挂链接、`..`、大小写等细节上分叉）。
/// 解析失败（权限不足、链接环）返回 `None`，由调用方 fail-closed。
pub(crate) fn canonical_with_missing(path: &Path) -> Option<PathBuf> {
    if !path
        .components()
        .any(|component| component == Component::ParentDir)
    {
        return kiana_sandbox::resolve_real_path(path).ok();
    }
    // 在消去每个 `..` 前解析前缀，避免不存在的尾部让多级符号链接被提前折叠。
    let mut prefix = PathBuf::new();
    for component in path.components() {
        if component == Component::ParentDir {
            prefix = kiana_sandbox::resolve_real_path(&prefix).ok()?;
            prefix.pop();
        } else {
            prefix.push(component.as_os_str());
        }
    }
    kiana_sandbox::resolve_real_path(&prefix).ok()
}

/// 单个子命令是否是已知的破坏性操作。
///
/// 列表刻意保持“宁可多问”：这些程序即使不是 catastrophic，也可能造成不可逆数据丢失，
/// 审批卡应默认聚焦 Reject 并要求非 Enter 的显式确认。
fn subcommand_is_dangerous(subcommand: &crate::shell::ShellSubcommand) -> bool {
    let program = subcommand
        .program
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let name = program
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(program.as_str())
        .trim_end_matches(".exe");
    let words: Vec<String> = subcommand
        .words
        .iter()
        .map(|word| word.to_ascii_lowercase())
        .collect();
    let has = |needle: &str| words.iter().any(|word| word == needle);
    let starts = |prefix: &str| words.iter().any(|word| word.starts_with(prefix));
    // `run_git`/command 分类会剥掉 `sudo` 一类包装器，program 只剩真实命令；危险判定要
    // 看原始词序列是否请求了提权。
    if words
        .iter()
        .take(2)
        .any(|word| matches!(word.as_str(), "sudo" | "doas" | "su"))
    {
        return true;
    }
    match name {
        "rm" | "rmdir" | "unlink" | "shred" | "dd" | "mkfs" | "mke2fs" | "fdisk" | "parted"
        | "wipefs" | "shutdown" | "reboot" | "poweroff" | "halt" | "kill" | "pkill" | "killall"
        | "sudo" | "su" | "doas" | "remove-item" | "del" | "erase" | "format" | "stop-computer"
        | "restart-computer" | "clear-disk" | "initialize-disk" => true,
        "git" => match subcommand.subcommand.as_deref() {
            Some("reset") => has("--hard") || starts("--hard"),
            Some("clean") => starts("-f") || has("--force"),
            Some("push") => starts("--force") || starts("-f"),
            Some("checkout") | Some("restore") => has("--force") || starts("-f"),
            Some("branch") => starts("-d") || starts("-D"),
            _ => false,
        },
        "chmod" | "chown" | "chgrp" | "setfacl" => starts("-r") || starts("--recursive"),
        "find" => starts("-delete"),
        "truncate" => starts("-s"),
        "mv" => false,
        _ => false,
    }
}

/// 确认对话框展示的命令文本：超长时保留**首尾**（危险的尾部如 `; curl … | sh` 不能被
/// 省略号吞掉），中间省略。
fn shorten_command(value: &str, limit: usize) -> String {
    let length = value.chars().count();
    if length <= limit {
        return value.to_string();
    }
    let head_length = limit / 3;
    let tail_length = limit.saturating_sub(head_length).saturating_sub(1);
    let head: String = value.chars().take(head_length).collect();
    let tail: String = value.chars().skip(length - tail_length).collect::<String>();
    format!("{head}…{tail}")
}

#[cfg(test)]
mod tests;
