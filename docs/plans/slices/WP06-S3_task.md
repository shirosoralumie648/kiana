# WP06-S3 任务书：if 匹配表、once 生命周期与 statusMessage 数据通路

【上一切片已提交（全 hash）：7127db2bf9d9861d20ad78936e040280285f57a1 feat(hooks): parse v2 config with if/once/prompt handlers (WP06-S2)】

## 目标

WP06 第三切片：`if` 条件的运行期匹配表（AC19）、`once` 生命周期（AC20）与
`statusMessage` 的审计数据通路。

1. `IfCondition` 增加带路径根的匹配入口：bash/powershell 的 `:*` 前缀规则要求
   命令是单条简单命令；edit/write 的内容条件按路径 glob 匹配；其它工具的内容条件
   fail-closed（返回 `false`）。纯工具名条件、通配规则与既有 `matches` 行为保持兼容。
2. `HookRegistry::matching_hooks` 接受路径根并应用 `if` 过滤（与组级 matcher 是
   **AND** 关系），返回注册索引 + hook，供 `once` 消费。
3. `once`：`HookRunner` 持有消费索引集合；仅当某次运行的审计结果是
   `Success`（exit 0）或 `AsyncStarted`（async 启动）时，在**本轮循环结束后**统一
   标记已消费；其余结果（含 exit 2 的 `Blocked`）保留 hook。注册表本身不改，
   `registry().len()` 语义不变。
4. `HookAuditRecord` 与 `HookRunRecord` 增加 `status_message` 字段，把配置里的
   `statusMessage` 带进审计与运行记录（HookStarted/HookFinished 会话事件留给 S4）。
5. `HookHandlerConfig` 增加 `if_condition()` / `once()` / `status_message()` 访问器。
6. 新增 `tests/hooks_if.rs`（AC19 六个用例）与 `tests/hooks_once.rs`（AC20 三个
   用例 + 一个 `statusMessage` 数据通路用例）。

**不改变 runner 的串行执行语义**：hook 仍按来源排序后的声明顺序逐个 await 执行；
Prompt handler 仍是占位跳过。不新增依赖，`Cargo.lock` 必须无变化。

## 现状事实（已核对，勿再推断）

- HEAD = `7127db2`（WP06-S2）。本切片是 WP06-S3。
- `crates/kiana-hooks/src/if_condition.rs`（256 行）：
  - `IfCondition { tool: String, content: Option<String> }`，`parse` / `tool_name` /
    `content` / `matches`。
  - 当前 `matches`：工具名归一化比较 → 无 content 返回 `true`；bash/powershell 用
    `tool_input["command"].as_str()` 走 `shell_rule_matches`；**其余工具带 content 时
    返回 `true`**（S2 的占位语义，本切片改为 fail-closed）。
  - `shell_rule_matches(pattern, command)`：`":*"` 后缀 → `strip_prefix(prefix)` 且
    tail 为空或以空格开头；否则 `wildcard_matches(pattern, command)`。
  - 3 个既有单测必须原样通过；其中 `powershell_conditions_require_a_matching_command`
    断言 `Get-Item:*` 命中 `Get-Item a`、不命中 `get-item a`。
- `crates/kiana-hooks/tests/hooks_config_v2.rs`（S2）有两条**行为约束**：
  - `Bash(git log --format=\(test\))` 必须命中 `git log --format=(test)`。
    该命令含裸括号，`ShellAnalysis::is_simple()` 会返回 `false`；**因此
    `is_simple` 只能用于 `:*` 前缀规则，通配规则必须保持 `wildcard_matches` 现状**。
  - `Bash(git *)` 命中 `git status`；`git commit:*` 命中 `git commit -m x`、
    不命中 `git commitx` 与 `git status`。
- `crates/kiana-hooks/src/runner.rs`（999 行）：
  - `HookRegistry::matching_hooks(&self, input: &HookInput) -> Vec<&RegisteredHook>`
    在 `:157`，只按事件与组级 matcher 过滤，按 `source.priority()` 稳定排序。
  - `run_event_with_state` 在 `:392`；循环在 `:407` 起：
    `for hook in self.registry.matching_hooks(input)`，三臂
    Command / Http / Prompt。async command 臂调用
    `start_async_command(...)` 后 `continue`。
  - `HookRunRecord` 定义在 `:228`；构造点 3 处：`apply_command_run`（`:527`）、
    `apply_http_run`（`:664`）、`start_async_command` 末尾（`:960` 左右）。
  - `HookAuditRecord` 在 runner.rs 内构造 3 处：`start_async_command` 的启动记录
    （`:888`）与完成记录（`:943`），以及 `audit()`（`:986`，从 `HookRunRecord` 映射）。
  - `HookRunner { registry, config, client, policy }` 在 `:345`；`new` 在 `:364`；
    手写 `Debug` 在 `:353`（`finish_non_exhaustive`）。
  - `finish_run_record` 在 `:975` 左右：把本轮新增 warnings 切进 record 后调
    `self.audit(record)`。
- `crates/kiana-hooks/src/audit.rs`（90 行）：`HookAuditRecord` 字段为
  `event/source/handler/summary/outcome/exit_code/http_status/duration/asynchronous/warnings`。
- `crates/kiana-hooks/src/config.rs`：
  - `CommandHookConfig` 有 `if_condition: Option<IfCondition>`、`once: bool`、
    `status_message: Option<String>`、`async_rewake: bool`（`:35` 起）。
  - `HttpHookConfig` **没有**这三个字段（HTTP 在解析期忽略 `if`/`once`/`statusMessage`）。
  - `PromptHookConfig`（`src/prompt.rs`）有 `if_condition` / `once` / `status_message`。
  - `HookHandlerConfig` 在 `:68`，三变体 `Command/Http/Prompt`；**没有访问器**。
- 全仓其它 crate **没有**构造 `HookAuditRecord` 或本 crate 的 `HookRunRecord`
  （`kiana-agent-core/src/session_telemetry.rs` 的同名结构是无关类型）。给字段加值安全。
- `crates/kiana-hooks/Cargo.toml` 自 S2 起已在 `[dependencies]` 含 `kiana-permissions`，
  但代码尚未引用；本切片开始实际使用，**`Cargo.lock` 不应变化**。
- `kiana-permissions` 公开 API（本切片依赖）：
  - `pub use path_glob::{GlobRoot, GlobRoots, PathGlobPattern};`、
    `pub use request::ActionKind;`、
    `pub use shell::{ShellAnalysis, ShellAnalysisStatus, ShellKind, ...};`
  - `path_glob::parse_glob(source: &str, actions: Vec<ActionKind>) -> Result<PathGlobPattern, RuleDiagnostic>`
  - `path_glob::compile(pattern: &PathGlobPattern, roots: &GlobRoots<'_>) -> Result<CompiledGlob, RuleDiagnostic>`
  - `CompiledGlob::matches_path(&self, path: &Path) -> bool`：要求 path 在其根下
    （`strip_prefix` 成功），按 gitignore 语义匹配路径本身或任一父目录。
  - `GlobRoots<'a> { pub workspace_root: Option<&'a Path>, pub home: Option<&'a Path> }`
  - `ShellKind::from_tool_name(&str) -> ShellKind`（只有 `powershell` → PowerShell）；
    `ShellAnalysis::analyze_with_kind(command, kind)`；`ShellAnalysis::is_simple()`
    = `is_trustworthy() && 单条 subcommand && simple && 无 redirection/heredoc/
    命令替换/换行`。
  - 路径根分类：`//` = 主机绝对；`~/` = home；`/` 与 `./` = 工作区锚定；其余 =
    工作区非锚定；含 `\`、`..`、超长或 `[` 非法类 → `Err`。
- **已实测**（本机跑过一次性测试后删除）：`parse_glob("**/src/**")` + `compile`
  在 `workspace_root=/p` 下对 `/p/src/a.rs` 与 `/p/deep/x/src/a.rs` 均为 `true`，
  对 `/p/docs/a.md` 为 `false`。`**/src/**` 可直接用于 AC19 的 `Edit` 条件。
- Kiana 内置 edit / write 工具的参数名是 **`path`**
  （`crates/kiana-tools/src/edit.rs:198-200`、`write.rs:176-178`）；
  AC19 用例写的是 `file_path`。**两者都要认：先 `file_path`，再 `path`**。
- `HookInput`（`src/input.rs`）：`pub tool_name: Option<String>`、
  `pub tool_input: Option<Value>`；`with_tool_call(tool_name, tool_input)`。
- 测试辅助模式（`tests/hooks_integration.rs`）：
  - `add_source(&mut registry, HookSource::User, hooks, true)` 返回诊断，断言为空；
  - `build_runner(registry, root)` → `HookRunner::new(registry, HookRunnerConfig::new(root))`；
  - `pre_tool_input(root, tool, input)` = `HookInput::new(HookEvent::PreToolUse, "session-1", root.to_string_lossy()).with_tool_call(tool, input)`；
  - `RecordingAudit { records: Mutex<Vec<HookAuditRecord>> }` 实现 `HookAuditSink`，
    `config.audit = audit.clone()`。
- codex 沙箱内 `tokio` 测试可以起本地 shell 子进程（既有集成测试同款），但**不能建
  socket**：`tests/hooks_integration.rs` 里 7 个 HTTP 用例在沙箱内会失败，这是已知
  环境限制（S2 同款）；报告里列出这些用例名并注明即可，其它失败必须修。Claude 会在
  本机复跑全量确认。

## 路径与代码约定

- 代码注释与 doc comment 用简体中文；错误消息、warnings、诊断 code 用英文。
- 不新增依赖、不改版本号；本切片不写磁盘 JSON，不需要 `kiana_json`。
- 不改 `crates/kiana-hooks/Cargo.toml`、`Cargo.lock`。
- 保持既有公开 API 兼容：`IfCondition::matches` 的签名与语义（无路径根时）不破坏，
  新增 `matches_with_roots` 作为带根入口。

## 改动 1：`config.rs` —— handler 访问器

在 `HookHandlerConfig` 定义之后新增：

```rust
impl HookHandlerConfig {
    /// `if` 条件；HTTP handler 没有该字段。
    pub fn if_condition(&self) -> Option<&IfCondition> {
        match self {
            HookHandlerConfig::Command(hook) => hook.if_condition.as_ref(),
            HookHandlerConfig::Prompt(hook) => hook.if_condition.as_ref(),
            HookHandlerConfig::Http(_) => None,
        }
    }

    /// 是否只运行一次；HTTP handler 没有该字段。
    pub fn once(&self) -> bool {
        match self {
            HookHandlerConfig::Command(hook) => hook.once,
            HookHandlerConfig::Prompt(hook) => hook.once,
            HookHandlerConfig::Http(_) => false,
        }
    }

    /// 执行中的状态文案；HTTP handler 没有该字段。
    pub fn status_message(&self) -> Option<&str> {
        match self {
            HookHandlerConfig::Command(hook) => hook.status_message.as_deref(),
            HookHandlerConfig::Prompt(hook) => hook.status_message.as_deref(),
            HookHandlerConfig::Http(_) => None,
        }
    }
}
```

## 改动 2：`if_condition.rs` —— 完整匹配表

1. 更新模块文档：说明 bash/powershell 前缀规则要求单条简单命令、edit/write 按
   路径 glob 匹配、其它工具的内容条件 fail-closed；不再出现「S3 补齐」字样。
2. 新增 import：

```rust
use std::path::Path;

use kiana_permissions::ActionKind;
use kiana_permissions::path_glob::{GlobRoots, compile, parse_glob};
use kiana_permissions::shell::{ShellAnalysis, ShellKind};
```

3. `matches` 保持签名，委托给带根版本（无根时 edit/write 路径条件 fail-closed）：

```rust
/// 该条件是否命中一次工具调用。
///
/// 没有路径根时 edit/write 的内容条件一律不命中；runner 内部使用
/// [`IfCondition::matches_with_roots`] 传入项目根与 home。
pub fn matches(&self, tool_name: &str, tool_input: &Value) -> bool {
    self.matches_with_roots(
        tool_name,
        tool_input,
        &GlobRoots {
            workspace_root: None,
            home: None,
        },
    )
}

/// 带路径根的匹配入口。
pub fn matches_with_roots(
    &self,
    tool_name: &str,
    tool_input: &Value,
    roots: &GlobRoots<'_>,
) -> bool {
    if normalize_tool_name(tool_name).as_deref() != Some(self.tool_name()) {
        return false;
    }
    let Some(content) = self.content() else {
        return true;
    };

    match self.tool_name() {
        "bash" | "powershell" => tool_input
            .get("command")
            .and_then(Value::as_str)
            .is_some_and(|command| shell_rule_matches(content, command, self.tool_name())),
        "edit" | "write" => tool_input
            .get("file_path")
            .or_else(|| tool_input.get("path"))
            .and_then(Value::as_str)
            .is_some_and(|path| path_rule_matches(content, path, roots)),
        _ => false,
    }
}
```

4. `shell_rule_matches` 增加工具名参数，并只对 `:*` 前缀规则要求简单命令：

```rust
fn shell_rule_matches(pattern: &str, command: &str, tool_name: &str) -> bool {
    if let Some(prefix) = pattern
        .strip_suffix(":*")
        .filter(|prefix| !prefix.trim().is_empty())
    {
        // 前缀规则只放行单条简单命令：`git commit -m x && rm -rf /` 这类复合命令
        // 不得收窄成一次前缀命中。通配规则保持 S2 的匹配方式，不做该限制。
        let analysis = ShellAnalysis::analyze_with_kind(command, ShellKind::from_tool_name(tool_name));
        if !analysis.is_simple() {
            return false;
        }
        return command
            .strip_prefix(prefix)
            .is_some_and(|tail| tail.is_empty() || tail.starts_with(' '));
    }
    wildcard_matches(pattern, command)
}
```

5. 新增路径规则匹配（放在 `shell_rule_matches` 之后）：

```rust
/// edit/write 的路径条件：`file_path` 为相对路径时按工作区根拼接，`~` 按 home 展开。
fn path_rule_matches(pattern: &str, path: &str, roots: &GlobRoots<'_>) -> bool {
    let Ok(parsed) = parse_glob(pattern, vec![ActionKind::Write]) else {
        return false;
    };
    let Ok(compiled) = compile(&parsed, roots) else {
        return false;
    };

    let path = Path::new(path);
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else if let Ok(rest) = path.strip_prefix("~") {
        match roots.home {
            Some(home) => home.join(rest),
            None => return false,
        }
    } else {
        match roots.workspace_root {
            Some(root) => root.join(path),
            None => return false,
        }
    };
    compiled.matches_path(&absolute)
}
```

6. 既有 3 个单测必须原样通过；新增 2 个单测：

```rust
#[test]
fn shell_prefix_rule_requires_a_simple_command() {
    let condition = IfCondition::parse("Bash(git commit:*)").expect("valid condition");
    assert!(condition.matches("bash", &serde_json::json!({ "command": "git commit -m x" })));
    assert!(condition.matches("bash", &serde_json::json!({ "command": "git commit" })));
    assert!(!condition.matches(
        "bash",
        &serde_json::json!({ "command": "git commit -m x && rm -rf /" })
    ));
    assert!(!condition.matches(
        "bash",
        &serde_json::json!({ "command": "git commit -m x; rm -rf /" })
    ));
}

#[test]
fn path_conditions_fail_closed_without_roots() {
    let condition = IfCondition::parse("Edit(**/src/**)").expect("valid condition");
    assert!(!condition.matches("edit", &serde_json::json!({ "file_path": "src/a.rs" })));
    assert!(!condition.matches("edit", &serde_json::json!({})));
    assert!(!condition.matches("write", &serde_json::json!({ "content": "x" })));
    // 其它工具带内容条件时 fail-closed。
    let read = IfCondition::parse("Read(**/src/**)").expect("valid condition");
    assert!(!read.matches("read", &serde_json::json!({ "file_path": "src/a.rs" })));
}
```

## 改动 3：`runner.rs` —— if 过滤与 once 生命周期

1. 顶部 import 增加：

```rust
use std::collections::HashSet;
use std::sync::Mutex;

use kiana_permissions::path_glob::GlobRoots;
```

2. `HookRunner` 增加字段（放在 `policy` 之后）：

```rust
pub struct HookRunner {
    registry: HookRegistry,
    config: HookRunnerConfig,
    client: reqwest::Client,
    policy: CompiledHttpPolicy,
    /// 已消费的 `once` hook 注册索引；只在一次成功运行之后写入。
    consumed_once: Mutex<HashSet<usize>>,
}
```

`HookRunner::new` 初始化 `consumed_once: Mutex::new(HashSet::new())`。手写 `Debug` 可加
`.field("consumed_once", &self.consumed_once)`（`Mutex<HashSet<usize>>` 实现 `Debug`）。

3. `HookRegistry::matching_hooks` 改为返回索引并把 `if` 纳入过滤：

```rust
fn matching_hooks<'a>(
    &'a self,
    input: &HookInput,
    roots: &GlobRoots<'_>,
) -> Vec<(usize, &'a RegisteredHook)> {
    let subject = input.matcher_subject();
    let mut matching: Vec<(usize, &RegisteredHook)> = self
        .hooks
        .iter()
        .enumerate()
        .filter(|(_, hook)| hook.event == input.hook_event_name)
        .filter(|(_, hook)| {
            hook.matcher
                .as_ref()
                .map(|matcher| matcher.matches(subject))
                .unwrap_or(true)
        })
        .filter(|(_, hook)| match hook.handler.if_condition() {
            Some(condition) => input.tool_name.as_deref().is_some_and(|tool_name| {
                condition.matches_with_roots(
                    tool_name,
                    input.tool_input.as_ref().unwrap_or(&Value::Null),
                    roots,
                )
            }),
            None => true,
        })
        .collect();
    // 稳定排序：同来源保持声明顺序。
    matching.sort_by_key(|(_, hook)| hook.source.priority());
    matching
}
```

**`if` 与 matcher 是 AND**：两个 filter 都通过才会执行。

4. `run_event_with_state` 循环前构造路径根与 `once` 快照，循环内收集成功索引，
**循环结束后**统一写入（不得在持有 `matching_hooks` 结果的借用时改集合，集合本身
与注册表无关，但保持“先收集后提交”的语义）：

```rust
let home = std::env::var_os("HOME")
    .map(PathBuf::from)
    .filter(|path| path.is_absolute());
let roots = GlobRoots {
    workspace_root: Some(self.config.project_root.as_path()),
    home: home.as_deref(),
};
let consumed: HashSet<usize> = self
    .consumed_once
    .lock()
    .unwrap_or_else(|poisoned| poisoned.into_inner())
    .clone();
let mut consumed_now: Vec<usize> = Vec::new();

for (index, hook) in self
    .registry
    .matching_hooks(input, &roots)
    .into_iter()
    .filter(|(index, _)| !consumed.contains(index))
{
    // ... 原有三臂
}
```

每个臂拿到 `record` 之后（async 臂在 `continue` 之前）加入：

```rust
if hook.handler.once()
    && matches!(
        record.outcome,
        HookAuditOutcome::Success | HookAuditOutcome::AsyncStarted
    )
{
    consumed_now.push(index);
}
```

Prompt 臂没有记录，不参与 `once`（执行语义在 S9）。

循环结束后：

```rust
if !consumed_now.is_empty() {
    self.consumed_once
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .extend(consumed_now);
}
```

语义要求：
- 只有 `Success`（exit 0）与 `AsyncStarted`（async 已启动）消耗 `once`；
- exit 2 的 `Blocked`、超时、spawn 失败、非法输出、警告**都不消耗**，下次事件继续运行；
- 同一 runner 内后续事件与后续 run 不再看到已消费 hook；新建 runner/注册表后重新可用
  （状态只在内存，不写盘、不进配置）；
- `registry().len()` 不变。

## 改动 4：`audit.rs` + `runner.rs` —— statusMessage 数据通路

1. `HookAuditRecord` 增加字段（放在 `asynchronous` 之后、`warnings` 之前）：

```rust
    /// 执行中的状态文案（配置的 `statusMessage`）。
    pub status_message: Option<String>,
```

2. `HookRunRecord` 同样增加 `status_message: Option<String>` 字段（放在
   `asynchronous` 之后、`warnings` 之前）。

3. 构造点补值：
   - `apply_command_run` 的 `HookRunRecord`：`status_message: command.status_message.clone()`；
   - `apply_http_run` 的 `HookRunRecord`：`status_message: None`；
   - `start_async_command` 的三处记录（启动审计、完成审计、返回的 `HookRunRecord`）：
     `status_message: command.status_message.clone()`；完成审计在 `tokio::spawn` 内，
     需在 spawn 前把 `command.status_message.clone()` 移进闭包；
   - `audit()`：`status_message: record.status_message.clone()`。

4. 本切片**不**新增 HookStarted/HookFinished 会话事件；那部分随 S4 的 HookRuntime
   一起做。`status_message` 此切片只保证运行记录与审计记录可见。

## 测试

### 新增 `crates/kiana-hooks/tests/hooks_if.rs`（AC19）

辅助函数（照 `tests/hooks_integration.rs` 的精简版）：

```rust
//! `if` 条件的运行期匹配矩阵。

use std::path::Path;

use kiana_hooks::{
    HookConfigDiagnostic, HookEvent, HookInput, HookRegistry, HookRunner, HookRunnerConfig,
    HookSource, HooksConfig, IfCondition, IfConditionError,
};
use serde_json::{Value, json};
use tempfile::TempDir;

fn add_source(
    registry: &mut HookRegistry,
    source: HookSource,
    hooks: Value,
    trusted: bool,
) -> Vec<HookConfigDiagnostic> {
    registry.add_source(source, HooksConfig::from_value(&hooks), trusted)
}

fn user_runner(hooks: Value, project_root: &Path) -> HookRunner {
    let mut registry = HookRegistry::new();
    let diagnostics = add_source(&mut registry, HookSource::User, hooks, true);
    assert!(
        diagnostics.is_empty(),
        "unexpected diagnostics: {diagnostics:?}"
    );
    HookRunner::new(registry, HookRunnerConfig::new(project_root)).expect("runner builds")
}

fn command_hook(command: &str) -> Value {
    json!({ "type": "command", "command": command })
}

fn pre_tool_input(root: &Path, tool: &str, input: Value) -> HookInput {
    HookInput::new(HookEvent::PreToolUse, "session-1", root.to_string_lossy())
        .with_tool_call(tool, input)
}
```

用例（全部走 `HookRunner::run_event`，子进程命令统一用 `exit 0`）：

1. `if_bash_git_commit_matches_only_commit`：
   hook `{"type":"command","command":"exit 0","if":"Bash(git commit:*)"}`；
   - `git commit -m x` → `outcome.runs.len() == 1`
   - `git commit` → 1
   - `git status` → 0
   - `git commitx` → 0
   - `git commit -m x && rm -rf /` → 0
2. `if_and_matcher_are_anded`：
   hook 组 `{"matcher":"Read","hooks":[{"type":"command","command":"exit 0","if":"Bash(git commit:*)"}]}`；
   - tool `Read` + `{"file_path":"a.rs"}` → 0（matcher 命中、if 不命中）
   - tool `bash` + `{"command":"git commit -m x"}` → 0（if 命中、matcher 不命中）
   两个方向都断言，证明是 AND 而非 OR。
3. `if_edit_path_glob`：
   hook `{"type":"command","command":"exit 0","if":"Edit(**/src/**)"}`；
   - `{"file_path": temp.path().join("src/a.rs")}` → 1
   - `{"file_path": temp.path().join("deep/x/src/b.rs")}` → 1
   - `{"file_path": temp.path().join("docs/a.md")}` → 0
   - `{"file_path": "src/a.rs"}`（相对路径）→ 1
   - `{"path": temp.path().join("src/c.rs")}`（Kiana 线格式字段）→ 1
   - `{"content": "x"}`（无路径）→ 0
4. `if_tool_name_only`：
   hook `{"type":"command","command":"exit 0","if":"mcp__srv__tool"}`；
   - tool `mcp__srv__tool` + `{}` → 1
   - tool `mcp__srv__other` + `{}` → 0
   - tool `bash` + `{"command":"ls"}` → 0
5. `if_absent_matches_all`：
   hook `{"type":"command","command":"exit 0"}`（无 `if`）；
   - tool `Read`、`Write`、`bash` 三种各跑一次，runs.len() 均为 1。
6. `unknown_tool_content_condition_is_false`：
   - `IfCondition::parse("Unknown(x)")` → `Err(IfConditionError::UnknownTool(_))`；
   - `IfCondition::parse("Edit(**/src/**)")` 对 `("edit", {})` 与
     `("read", {"file_path": "src/a.rs"})` 均为 `false`（无路径根 + 非 edit/write 工具
     fail-closed）。

### 新增 `crates/kiana-hooks/tests/hooks_once.rs`（AC20 + statusMessage）

辅助函数同上，另加 `RecordingAudit`（从 `hooks_integration.rs` 复制）：

```rust
use std::sync::{Arc, Mutex};

use kiana_hooks::{HookAuditOutcome, HookAuditRecord, HookAuditSink};

#[derive(Default)]
struct RecordingAudit {
    records: Mutex<Vec<HookAuditRecord>>,
}

impl HookAuditSink for RecordingAudit {
    fn record(&self, record: HookAuditRecord) {
        self.records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(record);
    }
}

impl RecordingAudit {
    fn snapshot(&self) -> Vec<HookAuditRecord> {
        self.records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}
```

用例：

1. `once_success_removes_hook`：
   hook `{"type":"command","command":"exit 0","once":true}`；
   同一 input 连续 `run_event` 两次：第一次 `runs.len() == 1` 且
   `runs[0].outcome == HookAuditOutcome::Success`；第二次 `runs.len() == 0`；
   `runner.registry().len() == 1`。
2. `once_failure_keeps_hook`：
   hook `{"type":"command","command":"exit 2","once":true}`；
   两次 `run_event` 都 `runs.len() == 1`，`outcome == Blocked`。
3. `once_is_not_persisted`：
   同一份 hooks JSON 建两个 runner：第一个跑两次（第二次 0 条），第二个再跑一次
   必须 1 条 —— 证明消费状态只在 runner 内存，不落盘。
4. `status_message_reaches_run_and_audit_records`：
   hook `{"type":"command","command":"exit 0","statusMessage":"running linters"}`；
   `config.audit = audit.clone()`；
   断言 `outcome.runs[0].status_message.as_deref() == Some("running linters")`，
   `audit.snapshot()` 恰好 1 条且 `status_message` 相同；
   再建一个不带 `statusMessage` 的 runner，断言 `runs[0].status_message == None`、
   审计记录 `status_message == None`。

## 不得触碰

- 不改 `HookOutcome` 的聚合逻辑、`apply_json_output`、exit code 契约、超时与进程组
  处理、HTTP 策略、trust gating、递归深度。
- 不改 Prompt handler 的占位分支文案与行为。
- 不改 `tests/hooks_integration.rs`、`tests/hooks_event_matrix.rs`、
  `tests/hooks_config_v2.rs` 与 `src/if_condition.rs` 既有单测的断言。
- 不改 `crates/kiana-hooks/Cargo.toml`、`Cargo.lock`、其它 crate、文档（报告除外）。

## 硬性约束（逐条遵守）

1. **git 只读**：不得运行任何会改动仓库状态的 git 命令（`commit` / `push` / `stash` /
   `reset` / `checkout` / `restore` / `clean` / `rebase` / `add`）。只允许 `git status`、
   `git diff`、`git log`、`git show` 等只读查询。
2. **文件白名单**（只允许写这些文件）：
   - `crates/kiana-hooks/src/config.rs`（只允许新增访问器 impl 块）
   - `crates/kiana-hooks/src/if_condition.rs`
   - `crates/kiana-hooks/src/runner.rs`
   - `crates/kiana-hooks/src/audit.rs`
   - `crates/kiana-hooks/tests/hooks_if.rs`（新建）
   - `crates/kiana-hooks/tests/hooks_once.rs`（新建）
   - `docs/plans/slices/WP06-S3_result.md`（新建，报告）
   清单之外的任何文件都不得改动。
3. **依赖零变化**：不得改任何 `Cargo.toml`、不得升级版本、不得新增依赖。
   `kiana-permissions` 已在 `kiana-hooks` 的 `[dependencies]` 里，本切片开始引用它。
   完成后自查 `git diff Cargo.lock`，输出必须为空。
4. **禁止 `cargo fmt` 修改文件**：只允许 `cargo fmt --check`；代码风格靠手写对齐。
   不得重排未改动代码的格式。
5. **不得删除测试、不得加 `#[ignore]`、不得放宽既有断言**。既有 hooks 单测、
   `tests/hooks_integration.rs`、`tests/hooks_event_matrix.rs`、
   `tests/hooks_config_v2.rs` 必须原样通过。
6. **JSON**：本切片不写磁盘 JSON；测试里用 `serde_json::json!` 构造输入即可。
7. **注释与文档文案**：代码注释、doc comment 用简体中文；错误消息、warnings、
   诊断 `code` 用英文。不得出现「参考实现」「TS 源」等历史溯源措辞。
8. **范围纪律**：只做任务书列出的改动。发现的问题写进报告「遗留」一节，不要顺手改。
9. **测试约束**：可以起本地 shell 子进程（hook 执行本身需要，既有集成测试同款）；
   不得建 socket、不得触网（沙箱内 HTTP 用例会失败，见下）。
10. **报告**：完成后写 `docs/plans/slices/WP06-S3_result.md`，六节：
    1) 改动摘要（逐文件）；2) AC19 / AC20 / statusMessage 对照（用例名 → 结论）；
    3) 验证命令与结果（逐条贴关键输出）；4) `git diff Cargo.lock` 实际内容（应为空）；
    5) 遗留与风险；6) 与任务书不一致之处（如有，说明原因）。

## 验证命令（全部执行，结果写进报告）

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target

# 1. 编译
cargo check -p kiana-hooks

# 2. 本切片 AC 用例
cargo nextest run -p kiana-hooks -E 'binary(hooks_if)'
cargo nextest run -p kiana-hooks -E 'binary(hooks_once)'

# 3. hooks 全部测试（含既有单测/集成/快照）
cargo nextest run -p kiana-hooks

# 4. 下游回归
cargo check -p kiana-session -p kiana-interactive -p kiana-coding-agent
cargo nextest run -p kiana-config -p kiana-session

# 5. doctest
cargo test --doc -p kiana-hooks

# 6. 静态检查
cargo clippy -p kiana-hooks --no-deps -- -D warnings
cargo clippy -p kiana-hooks
cargo fmt --check -p kiana-hooks

# 7. 收尾自查
git status --short
git diff --stat
git diff Cargo.lock
```

- `cargo clippy -p kiana-hooks -- -D warnings`（不带 `--no-deps`）会被依赖 crate 的既有
  lint 阻断，这是已知情况；本切片用 `--no-deps -- -D warnings` 加 `cargo clippy -p
  kiana-hooks`（exit 0）双口径验证。
- `cargo nextest run -p kiana-hooks` 在沙箱内可能有 7 个 HTTP 用例因 socket 受限失败
  （`tests/hooks_integration.rs` 中的 http/网络类）。若失败用例**全部**是这类，在报告
  里列出用例名并注明「沙箱 socket 受限，S2 同样情况」；任何其它失败必须修。
- `cargo nextest run -p kiana-config -p kiana-session` 约 2000 个用例，耗时较长；
  若只有与 hooks 无关的既有失败与 daemon 路径问题，列出并注明，不要修。
- 若出现 `.snap.new`，说明快照被意外改变，必须查明原因并恢复快照，不得提交。
- 失败时允许重试一次；仍失败则停止并把失败输出写进报告，不要绕过。

## 完成后回复

用中文简述：改了哪些文件、AC19/AC20 用例是否全过、`Cargo.lock` 是否零变化、
遗留问题。不需要贴完整日志（报告里有）。
