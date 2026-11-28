# WP06-S2 任务书：hooks 配置 v2 解析与诊断

【上一切片已提交（全 hash）：f18f38683cb237fbc8a0d4bbaf0c8013d43f14b3 feat(hooks): add event matrix and HookInput v2 contract (WP06-S1)】

## 目标

WP06 第二切片：hooks 配置 v2 的解析、校验与诊断（AC06 / AC07 / AC08）。

1. `CommandHookConfig` 增加 `if_condition` / `once` / `status_message` / `async_rewake`；
   `HookHandlerConfig` 增加 `Prompt(PromptHookConfig)`（只解析、不执行）。
2. 新增 `src/if_condition.rs`：`ToolName` / `ToolName(content)` 的解析、工具名归一化、
   bash/powershell 命令的前缀与通配匹配；完整匹配表与 runner 接入留给 S3。
3. 新增 `src/prompt.rs`：`PromptHookConfig` 配置类型与默认超时（执行留给 S9）。
4. 新增 typed 错误 `HookConfigError { path, code, message }`；`HookConfigDiagnostic`
   增加 `code` 与 `path` 字段；新增严格入口 `HooksConfig::from_value_strict`。
5. 新增 `crates/kiana-hooks/tests/hooks_config_v2.rs`，覆盖 8 个 AC 具名用例 + 3 个补充。
6. `crates/kiana-hooks/Cargo.toml` 的 `[dependencies]` 增加 `kiana-permissions`
   （为 S3 的完整匹配表预留；本切片不引用它的 API）。

**不改变 runner 执行语义**：只加 Prompt 的占位跳过分支，并把 `add_source` 里的诊断
结构体字面量改成构造函数调用。不改会话侧、不改 audit、不改输出解析。

## 现状事实（已核对，勿再推断）

- HEAD = `f18f386`（WP06-S1）。本切片是 WP06-S2。
- `crates/kiana-hooks/src/config.rs`（467 行）现状：
  - 公开类型 `CommandHookConfig{command,timeout,is_async}`、
    `HttpHookConfig{url,headers,allowed_env_vars,timeout}`、
    `HookHandlerConfig{Command,Http}`、`HookMatcherGroup{matcher,hooks}`、
    `HooksConfig{events: BTreeMap<..>}`、`HookConfigLoad{config,diagnostics}`、
    `HookConfigDiagnostic{event,message}`（`new` 是**私有** fn）。
  - 常量 `DEFAULT_COMMAND_TIMEOUT` / `DEFAULT_HTTP_TIMEOUT`（均 30s）、私有
    `MAX_HOOK_TIMEOUT`（3600s）。
  - 解析流程：`from_value` → 逐事件 `HookEvent::from_name` → 逐组 `parse_group`
    → 组内 `parse_handler`（返回 `Result<HookHandlerConfig, String>`）；
    `parse_timeout` 也返回 `Result<Duration, String>`。
  - 组内 handler 全部非法时 `parse_group` 返回 `None`，`from_value` 追加一条
    `hooks[{index}] is invalid; entry ignored` 诊断。
  - 6 个既有单元测试（`parses_command_and_http_handlers`、
    `defaults_type_to_command_and_timeout_to_30s`、`bad_entries_are_skipped_with_diagnostics`、
    `http_url_is_validated_at_load_time`、`timeout_must_be_positive_and_bounded`、
    `from_settings_reads_hooks_key`）**必须继续通过**；其中两个用例断言
    `load.diagnostics.len() >= 4`，新实现产生的诊断条数不得少于 4。
- `crates/kiana-hooks/src/error.rs` 只有 `HookError{RecursionLimit,InvalidInput,Config}`。
- `crates/kiana-hooks/src/runner.rs`：
  - `:122-127` 在 `add_source` 内用**结构体字面量**构造
    `HookConfigDiagnostic { event: None, message: format!(...) }`；
    文本含 `not trusted`，被 `tests/hooks_integration.rs:335`、`:347` 断言，**不得改文本**。
  - `:150` `pub fn len(&self) -> usize` 存在（AC06 用它验证禁用 hook 未进 registry）。
  - `:416` / `:453` 是 `match &hook.handler` 仅有的两个分支（Command / Http）；
    新增 `Prompt` 变体后此 match 会编译失败，按改动 5 补分支。
  - `warnings` 全部是英文（如 `"policy settings hooks cannot block config changes; ..."`），
    本切片新增的占位 warning 也用英文，保持同文件一致。
- `crates/kiana-hooks/src/lib.rs`：`:176-186` 模块声明；`:188-207` re-export；
  `# 配置` 文档小节在 `:35-61`。
- `crates/kiana-hooks/Cargo.toml`：`[dependencies]` 含 kiana-json/serde/serde_json/
  thiserror/tokio/regex/url/reqwest；`[dev-dependencies]` 已含 insta/tempfile/wiremock/tokio。
  根 `Cargo.toml` 的 `[workspace.dependencies]` 已 pin `kiana-permissions = { path = ... }`；
  `kiana-permissions` **不依赖** `kiana-hooks`（无循环）。
- 其它 crate 对 `HookHandlerConfig` 的穷尽 match 为 **0 处**（已 grep）；
  其它 crate 构造 `HookConfigDiagnostic` 为 **0 处**；`kiana-session/src/agent_session/setup.rs:250`
  只读 `diagnostic.message`。因此给诊断加字段安全。
- 参考语义（只读，勿修改）：
  - `reference_project/ClaudeCode/src/utils/permissions/permissionRuleParser.ts:93`
    `permissionRuleValueFromString`：Tab 结构 `ToolName` 或 `ToolName(content)`；
    内容里的 `(`/`)` 用 `\(`/`\)` 转义（反斜杠奇偶判定）；`)` 必须在末尾；
    空 content 或 `*` 等价于纯工具名条件。
  - `reference_project/ClaudeCode/src/utils/hooks.ts:1390-1421`
    `prepareIfConditionMatcher`：只在 PreToolUse / PostToolUse / PostToolUseFailure /
    PermissionRequest 有效。
  - `reference_project/ClaudeCode/src/utils/permissions/shellRuleMatching.ts:90`
    `matchWildcardPattern`：`\*` 转义成字面 `*`，`\\` 转义成字面 `\`，其余 `*` 通配。
  - `reference_project/ClaudeCode/src/tools/BashTool/BashTool.tsx:445-470`：
    `permissionRuleExtractPrefix`（`/^(.+):\*$/`）命中时用
    `cmd === prefix || cmd.startsWith(prefix + " ")`，否则 `matchWildcardPattern`。
- Kiana 内置工具名（`crates/kiana-tools/src/index.rs:132-235`）：`read`、`bash`、
  `powershell`、`edit`、`write`、`grep`、`find`、`ls`；`apply_patch` 另为常量
  （`apply_patch.rs:86`）。`kiana-permissions` 的私有 `normalize_tool`
  （`rule_parse.rs:392`）已示范归一化方向：小写、`glob`→`find`、`mcp__` 原样保留。

## 路径与代码约定（全切片统一）

- **JSON 字段路径**：`hooks.<Event>.<组下标>.hooks.<handler下标>.<字段>`，
  例如 `hooks.PreToolUse.0.hooks.1.once`；组级路径是 `hooks.<Event>.<下标>`，
  事件级是 `hooks.<Event>`，根路径是 `hooks`。
- **诊断代码**（`HookConfigDiagnostic.code` / `HookConfigError.code`，英文稳定标识符）：
  - `hook_config_invalid`：结构性问题（hooks 非对象、未知事件、hooks 非数组、
    command/url 缺失、未知 handler 类型等），宽松解析的默认值。
  - `hook_config_invalid_type`：字段类型错误（`once`/`asyncRewake`/`statusMessage`/
    `model`/`matcher` 类型不对等）。
  - `hook_config_invalid_if`：`if` 解析失败或事件不支持 `if`。
  - `hook_config_invalid_prompt`：prompt 缺失/为空/非字符串。
  - `hook_config_invalid_timeout`：timeout 越界或非数字（阈值沿用既有
    「正数且 ≤ 3600 秒」）。
  - `hook_config_untrusted_source`：runner 丢弃未受信来源（改动 5）。
- **AC06 的「诊断数量/级别/hook_index」映射**：级别以 `code` 表达（S2 不引入
  severity 枚举，诊断都是 warning 级）；`hook_index` 以 `path` 表达。

## 改动 1：`error.rs` —— `HookConfigError`

在文件末尾新增（保留 `HookError` 不动）：

```rust
/// hooks 配置条目的 typed 错误。
///
/// `path` 是 JSON 字段路径（形如 `hooks.PreToolUse.0.hooks.1.once`），`code` 是稳定
/// 错误代码（进入诊断的 `code` 字段），`message` 是人类可读说明。宽松解析把它折成
/// 一条诊断并跳过该条目；严格解析（`HooksConfig::from_value_strict`）把它返回调用方。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("hooks config error at {path}: {message}")]
pub struct HookConfigError {
    /// JSON 字段路径。
    pub path: String,
    /// 稳定错误代码（`hook_config_*`）。
    pub code: &'static str,
    /// 人类可读说明。
    pub message: String,
}

impl HookConfigError {
    /// 构造一条错误。
    pub fn new(
        path: impl Into<String>,
        code: &'static str,
        message: impl Into<String>,
    ) -> Self {
        Self {
            path: path.into(),
            code,
            message: message.into(),
        }
    }
}
```

`Display` 必须形如 `hooks config error at hooks.PreToolUse.0.hooks.0.once: ...`
（AC07 断言 `to_string()` 含完整字段路径）。

## 改动 2：新增 `src/if_condition.rs`

### 2.1 公开 API（名字与签名逐字执行）

```rust
//! Hook `if` 条件：`ToolName` / `ToolName(content)` 的解析与匹配。
//!
//! 语法来自权限规则文本：内容里的括号用 `\(` / `\)` 转义，`)` 必须在末尾；
//! 内容为空或 `*` 等价于纯工具名条件。工具名归一化为 Kiana 线格式（大小写不敏感，
//! `Glob` → `find`，`ApplyPatch` → `apply_patch`，`mcp__<server>__<tool>` 原样保留）。
//!
//! 本切片只实现 bash/powershell 的命令匹配；其余工具的内容匹配在 S3 补齐，
//! 当前对非命令工具返回 `true`（fail-safe：`if` 不参与过滤，但也不会误杀）。

use serde_json::Value;

use crate::event::HookEvent;

/// 支持 `if` 条件的事件（参考实现 `prepareIfConditionMatcher` 的白名单）。
pub const IF_SUPPORTED_EVENTS: [HookEvent; 4] = [
    HookEvent::PreToolUse,
    HookEvent::PostToolUse,
    HookEvent::PostToolUseFailure,
    HookEvent::PermissionRequest,
];

/// 事件是否支持 `if` 条件。
pub fn event_supports_if(event: HookEvent) -> bool;

/// 把工具名归一化成 Kiana 线格式；未知工具返回 `None`。
pub fn normalize_tool_name(name: &str) -> Option<String>;

/// `if` 文本的解析错误。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IfConditionError {
    /// 条件为空。
    #[error("`if` condition must not be empty")]
    Empty,
    /// 括号前没有工具名。
    #[error("`if` condition {0:?} is missing a tool name")]
    MissingToolName(String),
    /// 缺右括号，或右括号不在末尾。
    #[error("malformed `if` condition {0:?}: missing closing `)` at the end")]
    UnbalancedParens(String),
    /// 工具名未知。
    #[error("unknown tool name {0:?} in `if` condition")]
    UnknownTool(String),
}

/// 编译后的 `if` 条件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IfCondition {
    tool: String,
    content: Option<String>,
}

impl IfCondition {
    /// 解析 `if` 文本。
    pub fn parse(text: &str) -> Result<Self, IfConditionError>;
    /// 归一化后的工具名。
    pub fn tool_name(&self) -> &str;
    /// 内容模式（已去转义、已 trim）；`None` 表示只看工具名。
    pub fn content(&self) -> Option<&str>;
    /// 该条件是否命中一次工具调用。
    pub fn matches(&self, tool_name: &str, tool_input: &Value) -> bool;
}
```

### 2.2 `normalize_tool_name`

```text
1. trim；空 → None。
2. 以 "mcp__" 开头 → 原样返回（大小写敏感）。
3. 其余转 ASCII 小写；"glob" → "find"；"applypatch" → "apply_patch"。
4. 命中已知集合 {read, bash, powershell, edit, write, grep, find, ls, apply_patch}
   → Some(归一化名)；否则 None。
```

### 2.3 `IfCondition::parse`

```text
1. trim；空 → Err(Empty)。
2. 找第一个**未转义**的 `(`（字符前有奇数个 `\` 视为转义）。
   - 没有：整个字符串是工具名，content = None。
   - 有：工具名 = 前缀；找最后一个未转义 `)`；若不存在，或它的下标不是
     `trimmed.len()-1`，或早于 `(` → Err(UnbalancedParens(原文))。
     内容 = `(` 与 `)` 之间。
3. 工具名 trim 后为空 → Err(MissingToolName(原文))。
4. `normalize_tool_name` 失败 → Err(UnknownTool(工具名原文))。
5. 内容去转义（`\(`→`(`、`\)`→`)`、`\\`→`\`，其它 `\x` 原样保留）后 trim；
   空串或 `"*"` → None。
6. 返回 `Self { tool, content }`（`tool` 是归一化后的名字，`content` 已去转义）。
```

### 2.4 `IfCondition::matches`

```text
1. `normalize_tool_name(tool_name)` 为 None，或 != self.tool → false。
2. self.content 为 None → true。
3. self.tool 是 "bash" / "powershell"：
   - `tool_input["command"]` 不是字符串 → false；
   - 调用 `shell_rule_matches(content, command)`。
4. 其它工具 → true（S3 补内容匹配，见模块文档）。
```

`shell_rule_matches(pattern, command)`：

- `pattern` 以 `:*` 结尾且前缀 trim 后非空 → 前缀匹配：
  `command == prefix || command.starts_with(&format!("{prefix} "))`。注意这里必须
  支持「`git commit` 与 `git commit -m x` 都命中、`git commitx` 不命中」。
- 否则按通配匹配：以**未转义** `*` 切分模式（`\*` 为字面 `*`，`\\` 为字面 `\`，
  其余 `\x` 原样）。只有一段时等价精确相等；多段时首段必须是命令前缀、末段必须是
  命令后缀、中间段按顺序在剩余文本中查找（`*` 可匹配空串）。大小写敏感。

私有辅助函数（`find_first_unescaped` / `find_last_unescaped` / `unescape_rule_content` /
`shell_rule_matches` / `wildcard_matches`）不导出。文件内加 `#[cfg(test)]` 单元测试
覆盖 §2.5 的表（可选，但建议）。

### 2.5 解析判定表（必须全部成立）

| 输入 | 结果 |
|---|---|
| `Bash` | tool=`bash`, content=None |
| `bash(git status)` | tool=`bash`, content=`git status` |
| `Bash(git commit:*)` | content=`git commit:*` |
| `Bash(git *)` | content=`git *`（通配） |
| `Bash(git log --format=\(test\))` | content=`git log --format=(test)` |
| `Glob(src/**)` | tool=`find`, content=`src/**` |
| `ApplyPatch` | tool=`apply_patch` |
| `mcp__github__search` | tool=`mcp__github__search` |
| `NotATool(x)` | `Err(UnknownTool)` |
| `Bash(` / `Bash(git commit` | `Err(UnbalancedParens)` |
| `Bash(git commit)x` | `Err(UnbalancedParens)` |
| `(x)` | `Err(MissingToolName)` |
| ``（空串/空白） | `Err(Empty)` |

## 改动 3：新增 `src/prompt.rs`

```rust
//! Prompt handler 的配置类型；执行语义（模型调用、`$ARGUMENTS`、`{ok, reason}`）
//! 在 WP06-S9 实现。

use std::time::Duration;

use crate::if_condition::IfCondition;

/// Prompt hook 默认超时（秒）。
pub const DEFAULT_PROMPT_TIMEOUT: Duration = Duration::from_secs(30);

/// Prompt handler 配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptHookConfig {
    /// prompt 模板；`$ARGUMENTS` 在执行时替换成 hook 输入的 JSON（S9）。
    pub prompt: String,
    /// 超时；默认 [`DEFAULT_PROMPT_TIMEOUT`]，允许范围 (0, 3600] 秒。
    pub timeout: Duration,
    /// 模型覆盖；`None` 由会话选默认小模型。
    pub model: Option<String>,
    /// 可选的 `if` 条件。
    pub if_condition: Option<IfCondition>,
    /// 只执行一次（生命周期在 S3 实现）。
    pub once: bool,
    /// 执行中的状态文案。
    pub status_message: Option<String>,
}
```

## 改动 4：`config.rs` —— 配置 v2

### 4.1 结构体字段（追加，不重排既有字段）

`CommandHookConfig` 追加（在 `is_async` 之后）：

```rust
    /// 可选的 `if` 条件；只在 PreToolUse/PostToolUse/PostToolUseFailure/
    /// PermissionRequest 上合法。
    pub if_condition: Option<IfCondition>,
    /// 该 hook 只执行一次（生命周期在 S3 实现）。
    pub once: bool,
    /// 执行中的状态文案。
    pub status_message: Option<String>,
    /// 异步执行结束后若 hook 需要模型继续，唤醒本轮；隐含 `is_async = true`。
    pub async_rewake: bool,
```

`HookHandlerConfig` 追加 `Prompt(PromptHookConfig)` 变体（doc comment 中文，
说明「只在解析层存在，执行在 S9」）。

### 4.2 `HookConfigDiagnostic`

```rust
pub struct HookConfigDiagnostic {
    /// 关联事件（能定位时）。
    pub event: Option<HookEvent>,
    /// 稳定诊断代码（`hook_config_*`）。
    pub code: String,
    /// JSON 字段路径；无法定位时为空串。
    pub path: String,
    /// 人类可读原因。
    pub message: String,
}
```

配套（`pub(crate)`，供同 crate 的 runner 使用）：

```rust
impl HookConfigDiagnostic {
    /// 构造诊断；`code` 默认 `hook_config_invalid`，`path` 默认空串。
    pub(crate) fn new(event: Option<HookEvent>, message: impl Into<String>) -> Self;
    /// 覆盖代码。
    pub(crate) fn with_code(mut self, code: &'static str) -> Self;
    /// 覆盖路径。
    pub(crate) fn with_path(mut self, path: impl Into<String>) -> Self;
    /// 从 typed 错误构造。
    pub(crate) fn from_error(event: Option<HookEvent>, error: &HookConfigError) -> Self;
}
```

### 4.3 解析重构（宽松入口保持「按条目跳过」）

新增两个内部函数：

```rust
fn parse_group_at(
    event: HookEvent,
    group_index: usize,
    value: &Value,
    errors: &mut Vec<HookConfigError>,
) -> Option<HookMatcherGroup>;

fn parse_handler(
    value: &Value,
    event: HookEvent,
    base_path: &str,
) -> Result<HookHandlerConfig, HookConfigError>;
```

- `parse_group_at` 的 `base_path = format!("hooks.{}.{}", event.as_str(), group_index)`；
  组不是对象 / matcher 非法 / 缺 `hooks` / `hooks` 非数组 → 推入 `errors` 并返回 `None`；
  handler 逐个用 `parse_handler(value, event, &format!("{base_path}.hooks.{index}"))`
  解析，失败的错误推入 `errors`、成功的进 `hooks` 向量；
  `hooks` 为空 → 返回 `None`（**不再**追加组级「entry ignored」诊断，错误已足够定位）。
  注意：既有两个单元测试断言 `diagnostics.len() >= 4`，本设计的计数分别为 5 与 4，
  继续满足；不得修改这两个测试的断言。
- `parse_handler` 的错误一律带完整字段路径：
  - 非对象 → `(base, hook_config_invalid_type)`；
  - `type` 非字符串 → `({base}.type, hook_config_invalid_type)`；
  - 未知 `type` → `({base}.type, hook_config_invalid)`；
  - command 缺失/空白 → `({base}.command, hook_config_invalid)`；
  - `async` 非 bool → `({base}.async, hook_config_invalid_type)`；
  - `once` 非 bool → `({base}.once, hook_config_invalid_type)`；
  - `asyncRewake` 非 bool → `({base}.asyncRewake, hook_config_invalid_type)`；
  - `statusMessage` 非字符串 → `({base}.statusMessage, hook_config_invalid_type)`；
  - `if` 非字符串 → `({base}.if, hook_config_invalid_type)`；
  - http 的 `url` / `headers` / `allowedEnvVars` 错误沿用既有文案，
    代码分别用 `hook_config_invalid` / `hook_config_invalid_type`，
    路径 `{base}.url` / `{base}.headers` / `{base}.allowedEnvVars`。
- `parse_timeout(value, default, path)` 改成返回 `Result<Duration, HookConfigError>`，
  代码固定 `hook_config_invalid_timeout`，路径由调用方传入 `{base}.timeout`。

### 4.4 `if` 字段（command 与 prompt 共用）

```rust
fn parse_if_condition(
    object: &serde_json::Map<String, Value>,
    event: HookEvent,
    base_path: &str,
) -> Result<Option<IfCondition>, HookConfigError>;
```

- `None` / `null` → `Ok(None)`；
- 非字符串 → `({base}.if, hook_config_invalid_type)`；
- **先**校验 `event_supports_if(event)`：不支持 →
  `Err(({base}.if, hook_config_invalid_if, "`if` is only supported on PreToolUse, PostToolUse, PostToolUseFailure and PermissionRequest"))`；
- 再 `IfCondition::parse`：失败 → `({base}.if, hook_config_invalid_if)`，
  消息用 `IfConditionError` 的 Display 文本。
- **http handler 上的 `if` 不解析、不诊断、直接忽略**（规格开放问题 10：
  http 暂不支持 `if`；`once`/`statusMessage` 在 http 上同样忽略）。在代码注释里写明。

### 4.5 `once` / `asyncRewake` / `statusMessage` 解析（command 与 prompt）

- `once`：缺省/null → false；bool 用值；其它类型报错（见 4.3）。
- `statusMessage`：缺省/null → None；字符串用值；其它类型报错。
- `asyncRewake`（**仅 command**）：缺省/null → false；bool 用值；其它类型报错；
  `async_rewake = true` 时最终 `is_async = async || async_rewake`。
- prompt handler 的 schema：`prompt` 必填非空（trim 后非空），`timeout` 用
  `parse_timeout(.., DEFAULT_PROMPT_TIMEOUT, ..)`，`model` 缺省/null → None /
  字符串用值 / 其它 `hook_config_invalid_type`，`if`/`once`/`statusMessage` 同上；
  **无** `async` / `asyncRewake` 字段（配了也忽略，不诊断）。

### 4.6 `from_value`（宽松）

保留现结构：外层结构性错误用 `HookConfigDiagnostic::new(...).with_path(...)`；
事件循环内改为：

```rust
let mut errors = Vec::new();
let group = parse_group_at(event, index, group_value, &mut errors);
load.diagnostics
    .extend(errors.iter().map(|error| HookConfigDiagnostic::from_error(Some(event), error)));
if let Some(group) = group {
    load.config.events.entry(event).or_default().push(group);
}
```

未知事件诊断路径 `hooks.<name>`；hooks 非对象路径 `hooks`；事件值非数组路径
`hooks.<Event>`。

### 4.7 `from_value_strict`（严格，供 AC06/07/08 的负例使用）

```rust
/// 严格解析：任何非法条目都返回第一个 [`HookConfigError`]。
///
/// `null` 视为空配置；其余与 [`Self::from_value`] 的语法完全相同，但不容忍任何被
/// 跳过的条目。
pub fn from_value_strict(value: &Value) -> Result<Self, HookConfigError>;
```

实现：`null` → `Ok(default)`；非对象 → `Err((\"hooks\", hook_config_invalid, ...))`；
逐事件：未知事件 `Err((hooks.<name>, hook_config_invalid, ...))`、非数组
`Err((hooks.<Event>, hook_config_invalid, ...))`；逐组调用 `parse_group_at`，
**先看 `errors`**：非空就返回 `errors.into_iter().next().unwrap()`；否则把 `Some(group)`
推入配置。返回值是 `HooksConfig`（不是 `HookConfigLoad`）。

### 4.8 `HttpHookConfig` 不变；`MAX_HOOK_TIMEOUT` 不变

prompt 的 timeout 复用同一 `parse_timeout` 与 3600 秒上限。

## 改动 5：`runner.rs`（最小）

1. `add_source` 里的结构体字面量改为：

```rust
diagnostics.push(
    HookConfigDiagnostic::new(
        None,
        format!("{source} hooks were not loaded because the project is not trusted"),
    )
    .with_code("hook_config_untrusted_source"),
);
```

文本 `not trusted` 逐字保留。

2. `run_event` 的 `match &hook.handler` 补第三臂（放在 `Http` 之后）：

```rust
HookHandlerConfig::Prompt(_) => {
    // Prompt hook 只完成了解析（S2）；执行在 WP06-S9。
    outcome
        .warnings
        .push("prompt hooks are not executed yet; hook skipped".to_string());
}
```

不得推 audit 记录、不得改 `HookHandlerKind`（仍两个变体）、不得改其它分支。

## 改动 6：`lib.rs`

1. 模块声明加 `mod if_condition;` 与 `mod prompt;`（保持字母序：在 `http` 之后、
   `input` 之前插 `if_condition`；`prompt` 在 `output` 之后、`runner` 之前）。
2. re-export 追加：

```rust
pub use config::{/* 既有 */, HookConfigError}; // 实际写法：在既有列表里加
pub use error::{HookConfigError, HookError};
pub use if_condition::{IF_SUPPORTED_EVENTS, IfCondition, IfConditionError, event_supports_if};
pub use prompt::{DEFAULT_PROMPT_TIMEOUT, PromptHookConfig};
```

（`HookConfigError` 定义在 `error.rs`，因此只在 `pub use error::{...}` 里加。）

3. `# 配置` 文档小节追加一段中文说明：`if`（只在四个工具事件有效、语法
   `ToolName` 或 `ToolName(content)`、内容支持 `\(`/`\)` 转义与 `:*` 前缀 / `*` 通配）、
   `once`、`statusMessage`、`asyncRewake`（隐含 async）、`prompt` handler
   （`prompt` 必填、默认 30s、`model` 可选；执行在后续切片）。

## 改动 7：`Cargo.toml`

`[dependencies]` 增加一行 `kiana-permissions = { workspace = true }`（按字母序放在
`kiana-json` 之后或与既有 `kiana-*` 行相邻）。**不加其它依赖**。本切片代码不引用它，
仅按规格为 S3 的完整匹配表预留（未启用 `unused_crate_dependencies`，不会告警）。

## 改动 8：新增 `crates/kiana-hooks/tests/hooks_config_v2.rs`

文件头注明「WP06-S2，AC06/AC07/AC08；只做配置解析，不启动进程、不建 socket」。
建议辅助函数：

```rust
fn first_command(load: &HookConfigLoad) -> &CommandHookConfig;
fn first_prompt(load: &HookConfigLoad) -> &PromptHookConfig;
```

（都取 `PreToolUse` 的第 0 组第 0 个 handler。）

### 8.1 `valid_if_compiles`

```rust
let load = HooksConfig::from_value(&json!({
    "PreToolUse": [{ "hooks": [{ "command": "guard.sh", "if": "Bash(git commit:*)" }] }]
}));
assert!(load.diagnostics.is_empty(), "{:?}", load.diagnostics);
let condition = first_command(&load).if_condition.as_ref().expect("if 已编译");
assert_eq!(condition.tool_name(), "bash");
assert_eq!(condition.content(), Some("git commit:*"));
assert!(condition.matches("bash", &json!({ "command": "git commit -m x" })));
assert!(condition.matches("Bash", &json!({ "command": "git commit" })));
assert!(!condition.matches("bash", &json!({ "command": "git commitx" })));
assert!(!condition.matches("bash", &json!({ "command": "git status" })));
assert!(!condition.matches("read", &json!({ "file_path": "a.txt" })));
```

### 8.2 `invalid_if_is_disabled_with_diagnostic`

```rust
let load = HooksConfig::from_value(&json!({
    "PreToolUse": [{ "hooks": [
        { "command": "bad.sh", "if": "Bash(git commit" },
        { "command": "good.sh", "if": "Bash(git status:*)" }
    ]}]
}));
assert_eq!(load.diagnostics.len(), 1, "{:?}", load.diagnostics);
assert_eq!(load.diagnostics[0].code, "hook_config_invalid_if");
assert_eq!(load.diagnostics[0].path, "hooks.PreToolUse.0.hooks.0.if");
assert_eq!(load.diagnostics[0].event, Some(HookEvent::PreToolUse));
assert_eq!(load.config.event_groups(HookEvent::PreToolUse)[0].hooks.len(), 1);

let mut registry = HookRegistry::new();
let diagnostics = registry.add_source(HookSource::User, load, true);
assert_eq!(diagnostics.len(), 1);
assert_eq!(registry.len(), 1, "被禁用的 hook 不进入 registry");
```

### 8.3 `if_on_unsupported_event_is_diagnostic`

```rust
assert!(!event_supports_if(HookEvent::SessionStart));
let load = HooksConfig::from_value(&json!({
    "SessionStart": [{ "hooks": [{ "command": "setup.sh", "if": "Bash(git status)" }] }]
}));
assert_eq!(load.diagnostics.len(), 1, "{:?}", load.diagnostics);
assert_eq!(load.diagnostics[0].code, "hook_config_invalid_if");
assert_eq!(load.diagnostics[0].path, "hooks.SessionStart.0.hooks.0.if");
assert!(load.config.event_groups(HookEvent::SessionStart).is_empty());
let mut registry = HookRegistry::new();
registry.add_source(HookSource::User, load, true);
assert_eq!(registry.len(), 0);
```

### 8.4 `once_status_message_async_rewake_parse`

```rust
let load = HooksConfig::from_value(&json!({
    "PreToolUse": [{ "hooks": [{
        "command": "lint.sh", "once": true, "asyncRewake": true, "statusMessage": "linting"
    }]}]
}));
assert!(load.diagnostics.is_empty(), "{:?}", load.diagnostics);
let command = first_command(&load);
assert!(command.once);
assert!(command.async_rewake);
assert!(command.is_async, "asyncRewake 隐含 async");
assert_eq!(command.status_message.as_deref(), Some("linting"));

// 缺省值
let load = HooksConfig::from_value(&json!({
    "PreToolUse": [{ "hooks": [{ "command": "plain.sh" }] }]
}));
let command = first_command(&load);
assert!(!command.once);
assert!(!command.async_rewake);
assert!(!command.is_async);
assert!(command.status_message.is_none());
assert!(command.if_condition.is_none());
```

### 8.5 `wrong_types_are_typed_errors_with_field_path`

用 `serde_json::Map` 构造可变字段名，三个字段各跑一遍
`("once", json!("yes"))`、`("asyncRewake", json!(1))`、`("statusMessage", json!(42))`：

- `HooksConfig::from_value_strict(&hooks)` 返回 `Err`，`code == "hook_config_invalid_type"`，
  `path == format!("hooks.PreToolUse.0.hooks.0.{field}")`，且
  `error.to_string().contains(&path)`；
- 同一配置走 `from_value`：恰好 1 条诊断，`code`/`path` 相同，
  `event_groups(PreToolUse)` 为空（该 handler 被禁用）。

### 8.6 `prompt_handler_requires_prompt`

- 正例 `{"type":"prompt","prompt":"check $ARGUMENTS"}`：无诊断；`prompt.prompt`
  精确相等；`timeout == DEFAULT_PROMPT_TIMEOUT == Duration::from_secs(30)`；
  `model`/`status_message`/`if_condition` 均为 None、`once == false`。
- 负例逐个走 `from_value_strict`：缺 `prompt`、`prompt: ""`、`prompt: "   "`、
  `prompt: 42` → `code == "hook_config_invalid_prompt"`、
  `path == "hooks.PreToolUse.0.hooks.0.prompt"`；宽松入口各 1 条诊断且组被丢弃。

### 8.7 `prompt_handler_timeout_bounds`

- 负例 `0`、`-1`、`3601`、`"30"` → `hook_config_invalid_timeout`，
  路径 `hooks.PreToolUse.0.hooks.0.timeout`；
- 正例 `60` → 60s，`0.5` → 500ms（`Duration::from_millis(500)`）。

### 8.8 `prompt_handler_model_optional`

缺省 → None；`"model": "small"` → `Some("small")`；`"model": 3` →
`from_value_strict` 返回 `hook_config_invalid_type`、路径
`hooks.PreToolUse.0.hooks.0.model`。

### 8.9 补充：`http_if_is_ignored`

http handler 配 `"if": "Bash(git commit:*)"`、`"once": true`、`"statusMessage": "checking"`
→ 宽松入口零诊断，handler 仍是 `HookHandlerConfig::Http(_)`
（url 用 `http://127.0.0.1:8080/hook`，与既有单元测试一致，避免 SSRF 规则干扰）。

### 8.10 补充：`strict_and_lenient_agree_on_valid_config`

一份同时含 command（`if`/`once`/`statusMessage`）与 prompt（`model`/`timeout`）以及
http handler 的配置：`from_value_strict` 为 `Ok`，`from_value` 零诊断，
两者 `event_counts()` 序列相等、`PreToolUse` 第 0 组 handler 数为 2。

### 8.11 补充：`if_condition_parsing_table`

直接测 `IfCondition::parse`，逐条覆盖 §2.5 表：`Bash`、`bash(git status)`、
`Bash(git *)`（通配：`git status` 命中、`npm install` 不命中）、
`Bash(git log --format=\(test\))`（content 为 `git log --format=(test)` 且精确命中）、
`Glob(src/**)` → `find`、`mcp__github__search` 原样、`NotATool(x)` / `Bash(` /
`Bash(git commit` / `Bash(git commit)x` / `Bash)x(` / `(x)` / 空串 / 空白串均为 `Err`。

## 不得触碰

- `crates/kiana-hooks/src/{audit,command,event,http,input,matcher,output,ssrf}.rs`。
- `crates/kiana-hooks/src/runner.rs` 只允许改动 5 的两处；其它任何行不动。
- `crates/kiana-hooks/tests/{hooks_integration.rs,hooks_event_matrix.rs,hooks_input_v2.rs,http_hooks.rs}` 与 `tests/snapshots/`。
- `crates/kiana-config`、`crates/kiana-session`、`crates/kiana-interactive`、
  `crates/kiana-coding-agent` 的任何文件。
- 根 `Cargo.toml`、`schemas/`、`ARCHITECTURE.md`、`docs/implementation/`、
  `reference_project/`、`CLAUDE.md`。
- 既有测试不得删除或放宽断言；不得新增 `#[ignore]`。


## 硬性约束（逐条遵守）

1. **git 只读**：不得运行任何会改动仓库状态的 git 命令（`commit` / `push` / `stash` /
   `reset` / `checkout` / `restore` / `clean` / `rebase` / `add`）。只允许 `git status`、
   `git diff`、`git log`、`git show` 等只读查询。
2. **文件白名单**（只允许写这些文件）：
   - `crates/kiana-hooks/src/config.rs`
   - `crates/kiana-hooks/src/error.rs`
   - `crates/kiana-hooks/src/if_condition.rs`（新建）
   - `crates/kiana-hooks/src/prompt.rs`（新建）
   - `crates/kiana-hooks/src/runner.rs`（只允许改动 5 的两处）
   - `crates/kiana-hooks/src/lib.rs`
   - `crates/kiana-hooks/Cargo.toml`（只允许 `[dependencies]` 加一行 `kiana-permissions`）
   - `crates/kiana-hooks/tests/hooks_config_v2.rs`（新建）
   - `Cargo.lock`（只允许因上面那条依赖新增**恰好一行**依赖边）
   - `docs/plans/slices/WP06-S2_result.md`（新建，报告）
   清单之外的任何文件都不得改动。
3. **依赖零升级**：不得改动任何版本号，不得新增除 `kiana-permissions` 以外的依赖。
   完成后自查 `git diff Cargo.lock`，内容必须只有一行（形如 `"kiana-permissions",`）。
4. **禁止 `cargo fmt` 修改文件**：只允许 `cargo fmt --check`；代码风格靠手写对齐。
   不得重排未改动代码的格式。
5. **不得删除测试、不得加 `#[ignore]`、不得放宽既有断言**。既有 6 个 config 单测与
   `tests/hooks_integration.rs` / `tests/hooks_event_matrix.rs` 必须原样通过。
6. **JSON 输出**：本切片不写磁盘 JSON；若需要序列化，走 `kiana_json`，不得直接用
   `serde_json::to_string` 写输出（`serde_json` 只用于解析与测试构造）。
7. **注释与文档文案**：代码注释、doc comment 用简体中文；错误消息、诊断 `code`、
   `warnings` 用英文。不得出现「参考实现」「TS 源」等历史溯源措辞。
8. **范围纪律**：只做任务书列出的改动。发现的问题写进报告「遗留」一节，不要顺手改。
9. **测试不得建 socket、不得起子进程、不得触网**（只测配置解析）。
10. **报告**：完成后写 `docs/plans/slices/WP06-S2_result.md`，六节：
    1) 改动摘要（逐文件）；2) AC06/AC07/AC08 对照（用例名 → 结论）；
    3) 验证命令与结果（逐条贴关键输出）；4) `git diff Cargo.lock` 实际内容；
    5) 遗留与风险；6) 与任务书不一致之处（如有，说明原因）。

## 验证命令（全部执行，结果写进报告）

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target

# 1. 编译
cargo check -p kiana-hooks

# 2. 本切片 AC 用例
cargo nextest run -p kiana-hooks -E 'binary(hooks_config_v2)'

# 3. hooks 全部测试（含既有单测/集成/快照）
cargo nextest run -p kiana-hooks

# 4. 下游回归
cargo check -p kiana-session -p kiana-interactive -p kiana-coding-agent
cargo nextest run -p kiana-config -p kiana-session

# 5. doctest
cargo test --doc -p kiana-hooks

# 6. 静态检查
cargo clippy -p kiana-hooks -- -D warnings
cargo fmt --check -p kiana-hooks

# 7. 收尾自查
git status --short
git diff --stat
git diff Cargo.lock
```

注意：`cargo nextest run -p kiana-hooks` 若出现 `.snap.new`，说明快照被意外改变，
必须查明原因并恢复快照，不得提交 `*.snap.new`。若 `cargo fmt --check -p kiana-hooks`
在你改动前就已有差异，报告里贴出原始差异并说明你未引入新差异（用
`git stash` 被禁止——改为对比 `git diff` 中你改动文件的 hunk）。

失败时允许重试一次；仍失败则停止并把失败输出写进报告，不要绕过。
