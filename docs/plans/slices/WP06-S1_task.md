# WP06-S1 任务书：事件矩阵与 HookInput v2 字段契约

【上一切片已提交（全 hash）：652a6bdd617906d50fa2f199bcf918293087d9a6 docs(trust): document project trust gates across guides and run full gate (WP07-S8)】

## 目标

WP06 第一切片：把 `kiana-hooks` 的事件契约扩到 v2——

1. `HookEvent` 新增 `SubagentStart`、`SubagentStop`、`PermissionRequest`、`Notification`
   四个变体，并引入统一的 `HookEventMetadata` / `metadata()` 元数据矩阵（matcher 字段、
   exit 2 语义、stdout 语义、是否需要 tool_name、事件必带输入字段）。
2. `HookInput` 新增 v2 字段（`tool_use_id`、代理身份、Stop/SubagentStop、Notification、
   PermissionRequest 专属字段），字段顺序固定，序列化继续走 `kiana_json::stringify`。
3. 新增 `crates/kiana-hooks/tests/hooks_event_matrix.rs` 与 `tests/hooks_input_v2.rs`
   （insta 快照，需提交），以及 `crates/kiana-config/tests/hook_trust_settings.rs`
   的旧配置兼容用例。

**本切片只改事件模型、输入模型、`lib.rs` 文档与上述三个测试文件（外加两处 Cargo.toml
的 dev-dep）。不改 runner / config / output / audit / matcher / command 的行为，不改会话侧。**

## 现状事实（已核对，勿再推断）

- HEAD = `652a6bd`（WP07-S8）。WP07 S1–S8 已提交；本切片是 WP06-S1。
- `crates/kiana-hooks/src/event.rs` 当前 11 个事件：
  `PreToolUse`、`PostToolUse`、`PostToolUseFailure`、`PermissionDenied`、
  `UserPromptSubmit`、`SessionStart`、`SessionEnd`、`Stop`、`PreCompact`、
  `PostCompact`、`ConfigChange`。
  - `ALL: [HookEvent; 11]` 在 `:39`，`ConfigChange` 是 `ALL[10]`；
  - 元数据方法是 7 个独立 match：`as_str`（`:54`）、`matcher_field`（`:82`）、
    `blocks_on_exit_two`（`:96`）、`feedback_on_exit_two`（`:108`）、
    `plain_stdout_is_context`（`:118`）、`accepts_additional_context`（`:131`）、
    `requires_tool_name`（`:145`）；
  - 单元测试 `config_change_event_contract`（`:269`）断言 `ALL.len() == 11` 与
    `ALL[10] == ConfigChange`。
- `crates/kiana-hooks/src/input.rs` 当前 `HookInput` 字段顺序（`:16`-`:58`）：
  `session_id`、`transcript_path`、`cwd`、`hook_event_name`、`permission_mode`、
  `tool_name`、`tool_input`、`tool_response`、`error`、`prompt`、`source`、`reason`、
  `trigger`、`custom_instructions`、`file_path`；全部可选字段带
  `skip_serializing_if = "Option::is_none"`。
  - `matcher_subject()`（`:155`）按事件穷尽 match；
  - `to_json_string()`（`:169`）当前是 **`pub(crate)`**，必须改成 `pub`（AC01 的集成测试
    要直接调用它）。
- **规格计数漂移（本切片拍板，报告中必须记录）**：WP06 规格按「事件从 10 扩到 14」写，
  但当前代码已有 11 个事件（WP03 已加入 `ConfigChange`），再加 4 个是 **15**。
  本切片以 15 为准：
  - 保留 `ConfigChange`，4 个新事件**追加在 `ALL` 末尾**，顺序为
    `SubagentStart`、`SubagentStop`、`PermissionRequest`、`Notification`；
  - `ALL: [HookEvent; 15]`，保留 `ALL[10] == ConfigChange` 断言；
  - AC01 / AC05 中「14 个事件」按「`ALL` 全覆盖（15 个）」执行，快照 15 行；
    报告第 4 节写明该偏差及理由（规格未计入 WP03 的 `ConfigChange`）。
- JSON 键序机制：根 `Cargo.toml:90` 的 `serde_json` 开了 `preserve_order`，结构体字段
  声明顺序即 JSON 键序；`kiana_json::stringify` 等价 `JSON.stringify`（紧凑、无空格）。
- `crates/kiana-hooks/Cargo.toml` 的 `[dev-dependencies]` 当前只有
  `tempfile` / `wiremock` / `tokio(test-util)`，**无 insta**；根 `Cargo.toml:217` 已 pin
  `insta = "=1.43.2"`，`kiana-session` 已在用，因此新增 dev-dep **不会改变 `Cargo.lock`**。
- `crates/kiana-config` 的 `tempfile` 是**普通依赖**，测试里可直接 `tempfile::tempdir()`；
  `crates/kiana-config/tests/config_validation.rs` 已示范
  `ConfigLayer::load_file(source, path, LayerLoadMode::Strict)` +
  `kiana_json::js_object::stringify_pretty(value, 2)` 的写法。
  `ConfigLayer` 有 `pub diagnostics: Vec<StrictDiagnostic>`（`layers.rs:346`）。
  strict schema 中 `hooks` 是 `FieldSchema::object_any()`（`strict.rs:289`），因此旧
  hooks 配置不会产生诊断。
- 事件穷尽 match 只存在于 `event.rs` 与 `input.rs:156`；`crates/kiana-session`、
  `crates/kiana-interactive`、`crates/kiana-config` 无 `HookEvent` 的穷尽 match
  （已 grep 核对）。`runner.rs:131` 只遍历 `HookEvent::ALL` 注册；`output.rs`、
  `audit.rs`、`matcher.rs` 无 `HookEvent::` 引用。
- 参考实现（只读）：
  `reference_project/ClaudeCode/src/utils/hooks.ts:301-328`（`createBaseHookInput` 的
  字段序：session_id、transcript_path、cwd、permission_mode、agent_id、agent_type）；
  `reference_project/ClaudeCode/src/utils/hooks/hooksConfigManager.ts:26-268`（事件元数据）；
  `reference_project/codex/codex-rs/hooks/src/schema.rs:550`、`:568`、`:589`、`:607`
  （Subagent/Stop 输入字段名）；`reference_project/codex/codex-rs/protocol/src/hooks.rs:9`。

## 改动 1：`event.rs` —— 4 个新变体与统一元数据矩阵

### 1.1 新变体

在 `HookEvent` 枚举末尾（`ConfigChange` 之后）追加，doc comment 用中文：

```rust
    /// 子代理启动时（子代理首轮请求之前）。
    SubagentStart,
    /// 子代理即将结束时。
    SubagentStop,
    /// 某次工具调用需要用户审批时（弹出审批卡之前）。
    PermissionRequest,
    /// 需要通知用户的事件（审批提示、空闲、后台任务完成）。
    Notification,
```

`ALL` 改为 `[HookEvent; 15]`，末尾按上述顺序追加；`ConfigChange` 仍在 index 10。
`as_str` 返回逐字变体名（`"SubagentStart"` 等）；`from_name` 走 `ALL` 自动覆盖。

### 1.2 `HookEventMetadata` 与 `metadata()`

新增公开结构体（`event.rs`），并保持既有 7 个方法作为**委托**，避免两套表漂移：

```rust
/// 一个 hook 事件的完整元数据。
///
/// 这是事件语义的唯一真源：`matcher_field`、退出码 2 语义、stdout 语义、
/// 是否要求 `tool_name`、事件必带的输入字段都从这里读取。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HookEventMetadata {
    /// 事件名（等于 `as_str()`）。
    pub name: &'static str,
    /// matcher 匹配的 JSON 字段名；`None` 表示没有可匹配字段。
    pub matcher_field: Option<&'static str>,
    /// 退出码 2 是否表示“阻塞”。
    pub blocks_on_exit_two: bool,
    /// 退出码 2 在非阻塞事件里是否把 stderr 作为模型可见反馈。
    pub feedback_on_exit_two: bool,
    /// 纯文本 stdout（退出码 0）是否作为 `additionalContext` 注入。
    pub plain_stdout_is_context: bool,
    /// `hookSpecificOutput.additionalContext` 是否适用。
    pub accepts_additional_context: bool,
    /// 该事件是否必须有 `tool_name`。
    pub requires_tool_name: bool,
    /// 该事件触发时 `HookInput` 一定包含的字段名（顺序稳定，用于文档与校验）。
    pub required_input_fields: &'static [&'static str],
}

impl HookEvent {
    /// 完整元数据；这是事件语义的唯一真源。
    pub fn metadata(self) -> HookEventMetadata { /* 单一大 match */ }
}
```

`matcher_field()`、`blocks_on_exit_two()`、`feedback_on_exit_two()`、
`plain_stdout_is_context()`、`accepts_additional_context()`、`requires_tool_name()`
全部改为 `self.metadata().<field>`；`as_str()` 保持独立 match（或也从 metadata 取 `name`，
二者等价，任选一种）。

### 1.3 矩阵（逐字执行，不得自行调整）

| 事件 | matcher_field | blocks | feedback | plain_stdout | accepts_ctx | requires_tool_name | required_input_fields |
|---|---|---|---|---|---|---|---|
| PreToolUse | tool_name | true | false | false | true | true | tool_name, tool_input |
| PostToolUse | tool_name | false | true | true | true | true | tool_name, tool_input, tool_response |
| PostToolUseFailure | tool_name | false | true | true | true | true | tool_name, error |
| PermissionDenied | tool_name | false | true | false | false | true | tool_name, reason |
| UserPromptSubmit | None | true | false | true | true | false | prompt |
| SessionStart | source | false | false | true | true | false | source |
| SessionEnd | reason | false | false | false | false | false | reason |
| Stop | None | true | false | false | false | false | stop_hook_active, last_assistant_message |
| PreCompact | trigger | true | false | true | true | false | trigger |
| PostCompact | trigger | false | false | true | true | false | trigger |
| ConfigChange | source | true | false | false | false | false | source, file_path |
| SubagentStart | agent_type | false | false | true | true | false | agent_id, agent_type |
| SubagentStop | agent_type | true | false | false | false | false | agent_id, agent_type, agent_transcript_path, stop_hook_active, last_assistant_message |
| PermissionRequest | tool_name | true | false | false | false | true | tool_name, tool_input, permission_suggestions |
| Notification | notification_type | false | false | false | false | false | message, notification_type |

说明（写进代码注释，不要写进报告当疑问）：

- `SubagentStart`：exit 0 纯文本进入子代理上下文（AC14），exit 2 只警告不阻塞。
- `SubagentStop` / `PermissionRequest`：exit 2 是阻塞语义（AC05/AC15/AC16）；其中
  `feedback_on_exit_two` 为 false——stderr 的用途由会话层按事件解释，不在此处重复声明。
- `Notification`：三个语义位全 false（AC17 不可阻塞、不改变结果）。

### 1.4 既有单元测试

`config_change_event_contract` 的 `ALL.len()` 断言从 11 改为 15，
`ALL[10] == ConfigChange` 保留；其余断言不变。可追加一行断言新事件总数
（例如 `assert_eq!(HookEvent::ALL[14], HookEvent::Notification)`），但不得删除既有断言。

## 改动 2：`input.rs` —— `HookInput` v2

### 2.1 字段与顺序（逐字执行）

在保持全部 v1 字段相对顺序不变的前提下插入/追加新字段，最终字段声明顺序为：

```text
session_id
transcript_path
cwd
hook_event_name
permission_mode
agent_id              (Option<String>，新增)
agent_type            (Option<String>，新增)
tool_name
tool_use_id           (Option<String>，新增)
tool_input
tool_response
error
prompt
source
reason
trigger
custom_instructions
file_path
stop_hook_active      (Option<bool>，新增)
last_assistant_message (Option<String>，新增)
agent_transcript_path (Option<String>，新增)
message               (Option<String>，新增)
title                 (Option<String>，新增)
notification_type     (Option<String>，新增)
permission_suggestions (Option<Value>，新增)
```

全部新字段都要 `#[serde(skip_serializing_if = "Option::is_none")]`，doc comment 用中文
说明所属事件。`new()` 中全部初始化为 `None`。

- `agent_id` / `agent_type`：放在 `permission_mode` 之后（对齐
  `createBaseHookInput` 的字段序）。
- `tool_use_id`：放在 `tool_name` 之后、`tool_input` 之前（AC01 快照要求）。
- 其余 v2 字段追加在 `file_path` 之后，保证 v1 子集顺序完全不变（AC04）。

### 2.2 新构造器

```rust
/// 设置子代理身份。
pub fn with_agent(mut self, agent_id: impl Into<String>, agent_type: impl Into<String>) -> Self;

/// 设置模型发出的工具调用 ID（等于 `ToolCall.id`）。
pub fn with_tool_use_id(mut self, tool_use_id: impl Into<String>) -> Self;

/// 设置 `Stop` / `SubagentStop` 的“hook 已触发过阻塞”标志。
pub fn with_stop_hook_active(mut self, active: bool) -> Self;

/// 设置最近一条助手消息（`Stop` / `SubagentStop`）。
pub fn with_last_assistant_message(mut self, message: impl Into<String>) -> Self;

/// 设置子代理的会话记录路径（`SubagentStop`）。
pub fn with_agent_transcript_path(mut self, path: impl Into<String>) -> Self;

/// 设置通知内容（`Notification`）。
pub fn with_notification(
    mut self,
    notification_type: impl Into<String>,
    message: impl Into<String>,
    title: impl Into<String>,
) -> Self;

/// 设置审批建议（`PermissionRequest`，由权限层生成）。
pub fn with_permission_suggestions(mut self, suggestions: impl Into<Value>) -> Self;
```

### 2.3 `matcher_subject()`

按事件返回：

- `PreToolUse` / `PostToolUse` / `PostToolUseFailure` / `PermissionDenied` /
  `PermissionRequest` → `tool_name`；
- `SubagentStart` / `SubagentStop` → `agent_type`；
- `Notification` → `notification_type`；
- 其余分支保持不变（`SessionStart` / `ConfigChange` → `source`；`SessionEnd` → `reason`；
  `PreCompact` / `PostCompact` → `trigger`；`UserPromptSubmit` / `Stop` → `None`）。

### 2.4 `to_json_string()`

`pub(crate) fn` 改为 `pub fn`，doc comment 补一句“供集成测试与审计使用；输出字节稳定”。
实现不变。

## 改动 3：`lib.rs` 文档

同步 crate 文档（只改文档，不改代码逻辑）：

1. 事件列表加入 `SubagentStart`、`SubagentStop`、`PermissionRequest`、`Notification`；
2. matcher 表补 3 行：`SubagentStart` / `SubagentStop` → `agent_type`；
   `PermissionRequest` → `tool_name`；`Notification` → `notification_type`
   （`UserPromptSubmit` / `Stop` 那行的“无”保持不变）；
3. stdin 字段清单补：`agent_id`、`agent_type`、`tool_use_id`、`stop_hook_active`、
   `last_assistant_message`、`agent_transcript_path`、`message`、`title`、
   `notification_type`、`permission_suggestions`；
4. 退出码小节补一句：`SubagentStop` / `PermissionRequest` 的 exit 2 按阻塞处理，
   `SubagentStart` / `Notification` 忽略。

## 改动 4：测试

### 4.1 `crates/kiana-hooks/tests/hooks_input_v2.rs`（新建）

用 `insta::assert_snapshot!` 锁定输出字节。4 个 AC 用例 + 2 个补充用例：

1. `pre_tool_use_json_is_byte_stable`：构造
   `HookInput::new(HookEvent::PreToolUse, "sess-1", "/project")`
   `.with_transcript_path("/tmp/transcript.jsonl")`
   `.with_permission_mode("default")`
   `.with_agent("a1", "general")`
   `.with_tool_call("bash", json!({ "command": "git status" }))`
   `.with_tool_use_id("call_1")`；
   快照 `input.to_json_string()`。另断言 `tool_use_id` 在字符串中出现在 `tool_input`
   之前（用 `find` 的字节位置比较）。
2. `subagent_stop_json_has_agent_fields`：`HookEvent::SubagentStop` +
   `with_agent("a1", "general")` + `with_agent_transcript_path("/tmp/agent-a1.jsonl")` +
   `with_stop_hook_active(true)` + `with_last_assistant_message("done")`；快照；
   断言含 `"stop_hook_active":true`。
3. `notification_json_has_message_and_type`：`HookEvent::Notification` +
   `with_notification("permission_prompt", "需要批准 bash 调用", "权限请求")`；快照；
   断言三个字段都出现。
4. `permission_request_json_has_suggestions`：`HookEvent::PermissionRequest` +
   `with_tool_call("bash", json!({ "command": "rm -rf build" }))` +
   `with_permission_suggestions(json!([{ "type": "addRules", "toolName": "bash" }]))`；
   快照；断言 `permission_suggestions` 出现且是数组。
5. `v1_field_subset_unchanged`：只设 v1 字段（`with_transcript_path`、
   `with_permission_mode`、`with_tool_call`），快照 `to_json_string()`——输出必须**恰好**
   是改动前的字段集合与顺序（session_id、transcript_path、cwd、hook_event_name、
   permission_mode、tool_name、tool_input），没有任何新键。
6. `all_events_serialize_without_null`：遍历 `HookEvent::ALL`，对每个事件构造最小
   `HookInput` 并断言 `to_json_string()` 不含子串 `null`，且含
   `"hook_event_name":"<事件名>"`。

### 4.2 `crates/kiana-hooks/tests/hooks_event_matrix.rs`（新建）

1. `event_metadata_matrix_matches_snapshot`：遍历 `HookEvent::ALL`，每个事件构造一行
   JSON 对象（name / matcher_field / blocks_on_exit_two / feedback_on_exit_two /
   plain_stdout_is_context / accepts_additional_context / requires_tool_name /
   required_input_fields），组成数组后用 `kiana_json::stringify_pretty(&value, 2)`
   序列化并快照（`insta::assert_snapshot!`）。快照必须 15 行事件、顺序同 `ALL`。
2. `all_events_roundtrip_names`：对全部事件断言
   `HookEvent::from_name(e.as_str()) == Some(e)`、`e.to_string() == e.as_str()`、
   `e.as_str().parse::<HookEvent>().ok() == Some(e)`；并断言 `HookEvent::ALL.len() == 15`。
3. `new_event_metadata_matches_spec`：逐条断言 AC05 的通过判据——
   `SubagentStart` / `SubagentStop` 的 matcher 为 `Some("agent_type")`，
   `Notification` 为 `Some("notification_type")`，`PermissionRequest` 为
   `Some("tool_name")`；`blocks_on_exit_two` 在 `PermissionRequest` / `SubagentStop`
   为 true、在 `Notification` / `SubagentStart` 为 false；四个新事件的
   `required_input_fields` 与 §1.3 表一致。

快照生成方式（沙箱内可执行）：先 `INSTA_UPDATE=always cargo nextest run -p kiana-hooks
-E 'binary(hooks_event_matrix)'`、`... -E 'binary(hooks_input_v2)'`，确认
`crates/kiana-hooks/tests/snapshots/` 下生成 `*.snap`；再普通跑一遍确认通过。
**不得留下 `*.snap.new`**。

### 4.3 `crates/kiana-config/tests/hook_trust_settings.rs`（新建）

AC04 的配置侧落点（S10 会在此文件继续补 `hookTrust` 用例，本切片只建文件 + 一个用例）。
用例 `legacy_settings_load_clean`：

- `tempfile::tempdir()` 下写 `settings.json`，内容只含旧 hooks 键
  （`type` / `command` / `timeout` / `async`，以及一个 http handler），用
  `kiana_json::js_object::stringify_pretty(&value, 2)` 写盘（仓库规则：落盘 JSON 走
  `kiana-json`）；
- `ConfigLayer::load_file(ConfigLayerSource::Project, &path, LayerLoadMode::Strict)`
  返回 `Some(layer)`，且 `layer.diagnostics.is_empty()`（旧配置零诊断）；
- 断言 hooks 子树被完整保留（例如
  `layer.value["hooks"]["PreToolUse"][0]["hooks"][0]["command"] == "echo hi"`）。

### 4.4 `crates/kiana-hooks/Cargo.toml`

`[dev-dependencies]` 增加 `insta = { workspace = true }`。**不加任何其它依赖**。

## 不得触碰

- `crates/kiana-hooks/src/runner.rs`、`config.rs`、`output.rs`、`audit.rs`、
  `matcher.rs`、`command.rs`、`http.rs`、`error.rs`、`ssrf.rs`。
- `crates/kiana-session`、`crates/kiana-interactive`、`crates/kiana-coding-agent` 的任何
  文件（新事件的行为接入留给 S4/S6/S7）。
- `crates/kiana-config/src/**`（只允许新增 `tests/hook_trust_settings.rs`）。
- 根 `Cargo.toml`、`Cargo.lock`、`schemas/`、`ARCHITECTURE.md`、`docs/implementation/`、
  `reference_project/`、`CLAUDE.md`。
- 既有测试不得删除或放宽断言（`config_change_event_contract` 的计数更新属于契约同步，
  必须保留 index 10 断言）。

## 硬性约束（本切片）

1. **Git**：只允许读（`git log`/`git status`/`git diff`）。禁止 `git commit`、`git push`、
   `git stash`、`git reset`、`git checkout`、`git restore`、改分支、`git add`。
2. **只改下列文件**：
   - `crates/kiana-hooks/src/event.rs`
   - `crates/kiana-hooks/src/input.rs`
   - `crates/kiana-hooks/src/lib.rs`（仅文档）
   - `crates/kiana-hooks/Cargo.toml`（仅 `[dev-dependencies]` 加 `insta`）
   - `crates/kiana-hooks/tests/hooks_event_matrix.rs`（新建）
   - `crates/kiana-hooks/tests/hooks_input_v2.rs`（新建）
   - `crates/kiana-hooks/tests/snapshots/*.snap`（新建，须提交）
   - `crates/kiana-config/tests/hook_trust_settings.rs`（新建）
   - `docs/plans/slices/WP06-S1_result.md`（报告）
   其它任何文件都不改；`reference_project/`、`schemas/`、`ARCHITECTURE.md`、
   `docs/implementation/`、`docs/plans/` 的其它文件、根 `Cargo.toml`、`Cargo.lock` 一律不碰。
3. **格式**：禁止用 `cargo fmt` 修改文件；只能 `cargo fmt --check`。手写代码须符合 rustfmt
   风格（4 空格缩进、行宽 100、尾逗号）。若 `--check` 报差异，手工改代码而不是跑 fmt。
4. **依赖零变化**：`Cargo.lock` 必须无 diff；唯一允许的清单改动是
   `crates/kiana-hooks/Cargo.toml` 的 `[dev-dependencies]` 增加
   `insta = { workspace = true }`。不得升级版本、不得新增其它依赖。
5. **测试**：不得删除用例、不得加 `#[ignore]`、不得放宽既有断言。既有
   `config_change_event_contract` 只允许把 `ALL.len()` 的期望值从 11 改成 15（并按需追加
   新事件断言），`ALL[10] == ConfigChange` 必须保留。测试只使用 `tempfile` 临时目录，
   不得读写真实的 `~/.kiana`、不得改进程环境变量。
6. **JSON**：任何进入快照或落盘的 JSON 都经 `kiana_json`（`stringify` /
   `stringify_pretty`）；测试断言的是序列化后的字符串，不是 `Value` 的 Debug。
7. **语言**：新增/修改的注释、doc comment、测试名以外的说明文字一律简体中文；
   JSON 字段名、错误文案标识符保持英文。测试函数名英文。
8. **范围**：不得顺手实现后续切片的内容——不新增 `config.rs` 字段、不改 runner 行为、
   不改会话侧、不新增任何 handler 类型。`metadata()` 只做数据，不做执行逻辑。
9. **快照**：提交 `*.snap`，不得留下 `*.snap.new`（生成后普通跑一遍确认）。
10. **报告**：最后写 `docs/plans/slices/WP06-S1_result.md`（六节，简体中文）。

## 构建与验证自检（必须逐项执行并在报告中给退出码）

先设置环境（每个 shell 都要）：

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
```

### 1. 开工基线

```bash
git log -1 --format='%H %s'
git status --porcelain
```

期望：HEAD 为 `652a6bd`；工作区只有本切片开始前的已知条目（用户未提交的
`docs/plans/**` 修改、`Kiana_Work_*.md`、`docs/plans/logs/**` 等），不得包含本切片尚未
产生的结果文件。

### 2. AC 门禁（先生成快照，再普通跑）

```bash
INSTA_UPDATE=always cargo nextest run -p kiana-hooks -E 'binary(hooks_event_matrix)'
INSTA_UPDATE=always cargo nextest run -p kiana-hooks -E 'binary(hooks_input_v2)'
cargo nextest run -p kiana-hooks -E 'binary(hooks_event_matrix)'
cargo nextest run -p kiana-hooks -E 'binary(hooks_input_v2)'
cargo nextest run -p kiana-config -E 'binary(hook_trust_settings)'
```

通过判据：5 条全部退出 0；每条至少命中 1 个测试（hooks_event_matrix ≥ 3、
hooks_input_v2 ≥ 6、hook_trust_settings ≥ 1）；`git status --porcelain` 中出现
`crates/kiana-hooks/tests/snapshots/*.snap`（每个快照用例一个文件），且**没有**
`*.snap.new`。

### 3. 回归

```bash
cargo check -p kiana-hooks -p kiana-session -p kiana-interactive -p kiana-coding-agent
cargo nextest run -p kiana-hooks
cargo nextest run -p kiana-config
cargo nextest run -p kiana-session
cargo test --doc -p kiana-hooks
cargo clippy -p kiana-hooks -p kiana-config
cargo fmt --check -p kiana-hooks -p kiana-config
```

通过判据：全部退出 0。`kiana-hooks` 全量应 ≥ 60 个既有测试 + 新增测试；
`kiana-config` 全量 913 个左右；`kiana-session` 全量 1074 个左右（数字以实际为准，
零失败即可）。clippy 不得新增 warning（与开工基线同数或更少）。若出现已知时序 flake
（见 `CLAUDE.md`），重试两次并单独复跑，照实记录；不得改测试或加 `#[ignore]`。

**已知环境限制**：codex 沙箱不能创建 socket（wiremock / MockProvider / daemon bind 均
EPERM）。`kiana-session` / `kiana-config` 的部分测试在沙箱内可能失败；逐条记录测试名与
完整错误文本，标注「已知环境限制（沙箱 EPERM）」，不得修改测试绕过。

### 4. 收尾检查

```bash
git diff --stat -- Cargo.toml Cargo.lock
git status --porcelain -- reference_project schemas ARCHITECTURE.md docs/implementation
find . -name '*.snap.new' -not -path './target/*' -not -path './.git/*'
git diff --check
git diff --stat
git diff -- crates/kiana-hooks/src/event.rs crates/kiana-hooks/src/input.rs | head -200
```

期望：

- 第一条无输出（根 `Cargo.toml` 与 `Cargo.lock` 零改动）。
- 第二条无输出（受保护目录零改动）。
- `find` 无输出。
- `git diff --check` 退出 0。
- `git diff --stat` 只出现允许清单里的文件；新文件在 `git status` 中为 `??`。
- 最后一条用于人工核对事件与字段序（见报告逐项粘贴关键片段）。

## 报告要求（写入 `docs/plans/slices/WP06-S1_result.md`）

六节，简体中文：

1. **目标达成**：逐项说明 4 个新事件、`metadata()` 矩阵、`HookInput` v2 字段与构造器、
   `matcher_subject` 扩展、`lib.rs` 文档、三组测试的完成情况；对照 AC01 / AC04 / AC05
   逐条给结论。
2. **改动清单**：逐文件给出改动位置（行号区间）、增删行数、摘要；贴出 `HookInput`
   最终字段顺序与 `HookEvent::ALL` 最终顺序；贴出 `git diff --stat` 实际输出与
   `crates/kiana-hooks/tests/snapshots/` 下的快照文件名。
3. **验证输出**：上面每条命令的退出码与关键输出（AC 门禁各 Summary、回归各 Summary、
   clippy 各 crate warning 数、fmt --check 结果、四条收尾检查、`git status --porcelain`
   开工/收尾对比）。沙箱失败逐条列出测试名与错误。
4. **与任务书的偏差**（**必须记录规格计数漂移**）：实际实现与任务书写法不同的地方及原因；
   重点说明 WP06 规格的「14 事件」与实现的 15 事件（含 `ConfigChange`）之差，以及快照
   因此为 15 行；没有其它偏差则写「无」。
5. **未做/偏离**：明确列出本切片未覆盖、留给后续切片的内容（例如 runner 对新事件的
   执行语义、配置解析新字段、会话侧接入、`hookTrust` 配置键）；如实说明哪些测试因沙箱
   未跑通、本机是否需要复跑。
6. **风险**：后续切片（S2 配置、S4 会话侧、S6/S7 事件接入、S10 信任）会依赖的锚点——
   `metadata()` 的字段名与矩阵取值、`HookInput` 的字段顺序（字节快照）、`receiver` 侧的
   `required_input_fields` 约定；指出哪些取值一旦改动需要同步快照与 `lib.rs` 文档。

任务书的语义口径优先于你的个人判断；若发现任务书内部矛盾，选择更保守（更少承诺、
与现状更贴合）的一种并在报告第 4 节记录。
