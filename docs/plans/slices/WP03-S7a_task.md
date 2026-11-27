# WP03-S7a：ConfigChange hook 事件、policy 来源与不可阻塞降级

【上一切片已提交（fbfa34ddb105025381b400b45af32ed52a8da325）：WP03-S6 配置热加载 watcher（防抖、内部写抑制、删除宽限、heartbeat）与 doctor config.watch】

## 目标

1. `HookEvent` 新增 `ConfigChange` 变体，并把它接进事件契约：`ALL` 变 11 项、`as_str`/`from_name` 自动生效、matcher 匹配 `source` 字段、退出码 2 表示阻塞。
2. `HookInput` 新增 `file_path: Option<String>` 与 `with_file_path()`；新增 `POLICY_SETTINGS_SOURCE` 常量（`"policy_settings"`），作为 ConfigChange 的 `source` 取值约定。
3. `HookSource` 新增 `Policy` 变体：管理员策略层（System/Managed/Enterprise）的 hooks，不需要项目信任，执行顺序在 user 之后。
4. runner 的不可阻塞语义：`ConfigChange` 事件且 `input.source == "policy_settings"` 时，任何非 `Passthrough` 决策在 `run_event_with_state` 返回前被强制降级为 `Passthrough`，只留一条 warning。
5. `AgentSession` 的 `build_hook_runner` 从 System/Managed/Enterprise 层加载 hooks 为 `HookSource::Policy`（此前被 `_ => continue` 丢弃）。
6. 测试覆盖本层契约（hooks 单元 / 集成 + session 加载路径）。

**切片拆分说明**：WP03-S7 原为一片，实际拆成三片——S7a（本片：hooks 层）、S7b（config 应用层 + session 订阅与信任门 + headless）、S7c（interactive 主题刷新与提示）。S7a 不实现 watcher 订阅、`apply_external_change`、blocked/skipped 审计或任何 UI 行为。

## 已定实现决策

### D1 `HookEvent::ConfigChange` 契约

在 `crates/kiana-hooks/src/event.rs`：

```rust
pub enum HookEvent {
    // ... 现有 10 个变体 ...
    /// 配置热加载检测到外部变更时（在应用变更之前）。
    ConfigChange,
}

pub const ALL: [HookEvent; 11] = [ /* 现有 10 项 + ConfigChange（末尾） */ ];
```

各谓词的取值（**逐项照做，不要按对称性顺手扩展**）：

| 方法 | 返回值 | 理由 |
|---|---|---|
| `as_str` | `"ConfigChange"` | 配置 key = stdin 的 `hook_event_name` |
| `from_name` | 自动（遍历 `ALL`） | 不需要单独改 |
| `matcher_field` | `Some("source")` | 与 `SessionStart` 共用分支：`SessionStart | ConfigChange => Some("source")` |
| `blocks_on_exit_two` | `true` | AC22(a)：exit 2 阻断本次应用 |
| `feedback_on_exit_two` | `false` | 不把 stderr 当模型反馈 |
| `plain_stdout_is_context` | `false` | 纯文本 stdout 不进 `additionalContext` |
| `accepts_additional_context` | `false` | 不接受 `hookSpecificOutput.additionalContext` |
| `requires_tool_name` | `false` | 不是工具事件 |

`serde` 的变体名即 `"ConfigChange"`（现有 derive 已覆盖），`Display`/`FromStr` 走 `as_str`/`from_name`。

### D2 `HookInput.file_path` 与来源映射常量

在 `crates/kiana-hooks/src/input.rs`：

```rust
/// 策略层（管理员）配置变更在 hook stdin 里的 `source` 值（Claude Code 兼容）。
pub const POLICY_SETTINGS_SOURCE: &str = "policy_settings";

pub struct HookInput {
    // ... 现有字段，顺序不变 ...
    /// 发生变更的配置文件路径（`ConfigChange`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_path: Option<String>,
}

impl HookInput {
    /// 设置变更文件路径。
    pub fn with_file_path(mut self, path: impl Into<String>) -> Self;
}
```

- `file_path` 追加在结构体字段**末尾**（`custom_instructions` 之后），`new()` 初始化为 `None`；不改现有字段顺序。
- `matcher_subject` 新增分支：`HookEvent::SessionStart | HookEvent::ConfigChange => self.source.as_deref()`。
- `crates/kiana-hooks/src/lib.rs` 的导出改为 `pub use input::{HookInput, POLICY_SETTINGS_SOURCE};`。
- `source` 的四档 CC 兼容取值（`policy_settings` / `user_settings` / `project_settings` / `local_settings`）由 S7b 的 session 层负责映射；本切片只定义 policy 常量并供 runner 判定。

### D3 `HookSource::Policy`

在 `crates/kiana-hooks/src/event.rs`：

```rust
pub enum HookSource {
    Local,
    Project,
    User,
    /// 管理员策略层（System / Managed / Enterprise 配置里的 hooks）。
    /// 不需要项目信任；执行顺序在 user 之后。
    Policy,
}
```

- `priority()`：`Policy => 3`（现有 Local=0、Project=1、User=2 保持不变）。
- `requires_trust()`：`false`（既有的 `matches!(self, Local | Project)` 无需改）。
- `as_str()`：`"policy"`。
- 文档（`event.rs` 的枚举注释、`lib.rs` 顶部的来源优先级说明）同步更新为 `local → project → user → policy`。

### D4 runner 的不可阻塞降级

在 `crates/kiana-hooks/src/runner.rs` 的 `run_event_with_state` 末尾（`outcome.updated_input = updated_input;` 之后、`Ok(outcome)` 之前）调用一个新的私有方法：

```rust
fn downgrade_policy_config_change(
    &self,
    input: &HookInput,
    outcome: &mut HookOutcome,
) {
    if outcome.event != HookEvent::ConfigChange
        || input.source.as_deref() != Some(POLICY_SETTINGS_SOURCE)
        || outcome.decision == HookDecision::Passthrough
    {
        return;
    }
    outcome.decision = HookDecision::Passthrough;
    outcome.reason = None;
    outcome.warnings.push(
        "policy settings hooks cannot block config changes; decision downgraded to passthrough"
            .to_string(),
    );
}
```

要点：

- 判定依据是**变更来源**（`input.source`），不是 hook 自身来源：一个 user hook 处理 `policy_settings` 变更同样不能阻塞；`HookSource::Policy` 的 hook 在 `PreToolUse` 等事件上仍可正常 deny。
- 降级只改 `decision` 与 `reason`；`runs`、`warnings`（含本方法追加的一条）、`deny_cap_reached`、`updated_input` 全部保留。
- 不新增 `HookRunnerConfig` 字段，不改 `HookDecision` 的 API。
- 降级对 async hook 无影响（async 不参与决策）；HTTP hook 与 command hook 共用该出口。

### D5 session 加载 policy 层 hooks

`crates/kiana-session/src/agent_session/setup.rs` 的 `build_hook_runner`，把来源映射改为：

```rust
let source = match layer.source {
    ConfigLayerSource::System
    | ConfigLayerSource::Managed
    | ConfigLayerSource::Enterprise => HookSource::Policy,
    ConfigLayerSource::User => HookSource::User,
    ConfigLayerSource::Project => HookSource::Project,
    ConfigLayerSource::Local => HookSource::Local,
    _ => continue,
};
```

- `add_source(source, load, trusted)` 的 `trusted` 参数照传现值（`Policy` 不要求信任，参数被忽略）。
- 三层都参与：若 System/Managed/Enterprise 都配置了 hooks，会按层序追加注册，匹配时同 priority 内保持注册顺序。
- `allow_managed_hooks_only` 分支**保持现状**（仍然 `return (None, diagnostics)`，文案不变）。「只加载 managed hooks」的完整语义属于 WP06，本切片不提前实现，也不改该诊断文案。
- 同文件 `build_hook_runner` 的文档注释补一句：policy 层 hooks 不需要项目信任。

## 触点

- 修改 `crates/kiana-hooks/src/event.rs`
- 修改 `crates/kiana-hooks/src/input.rs`
- 修改 `crates/kiana-hooks/src/runner.rs`
- 修改 `crates/kiana-hooks/src/lib.rs`（导出 + 模块文档）
- 修改 `crates/kiana-hooks/tests/hooks_integration.rs`
- 修改 `crates/kiana-session/src/agent_session/setup.rs`
- 修改 `crates/kiana-session/tests/hooks_wiring.rs`

## 实现要求

### A. 事件与来源单元测试（`event.rs` 内联 `#[cfg(test)]`）

`config_change_event_contract`：

- `HookEvent::ALL.len() == 11`，`ALL[10] == HookEvent::ConfigChange`；
- `ConfigChange.as_str() == "ConfigChange"`；`HookEvent::from_name("ConfigChange")` 与 `from_name("configchange")` 都返回它；
- `matcher_field() == Some("source")`；`blocks_on_exit_two()` 为 true；`feedback_on_exit_two()`、`plain_stdout_is_context()`、`accepts_additional_context()`、`requires_tool_name()` 均为 false；
- `HookSource::Policy.priority() == 3`、`!requires_trust()`、`as_str() == "policy"`。

### B. 输入序列化单元测试（`input.rs` 内联）

`serializes_config_change_fields`：

- `HookInput::new(HookEvent::ConfigChange, "s1", "/project")` 不带 `file_path` 时，序列化 JSON 不含 `file_path` 键；
- `with_source("project_settings").with_file_path("/project/.kiana/settings.json")` 后，JSON 的 `hook_event_name`、`source`、`file_path` 都是预期值；
- `matcher_subject()` 返回 `Some("project_settings")`。

### C. hooks 集成测试（`crates/kiana-hooks/tests/hooks_integration.rs`）

沿用文件顶部已有的 `add_source`/`build_runner`/`command_hook` 辅助。

1. `config_change_hook_exit_two_denies`（AC22 指定名）：
   - project 源（`HookSource::Project`，`trusted = true`），hook 为 `sh` 脚本或内联命令：把 stdin 存到 `<temp>/stdin.json`、向 stderr 写 `settings blocked`、`exit 2`；
   - input：`HookInput::new(HookEvent::ConfigChange, "session-7", root).with_source("project_settings").with_file_path("<root>/.kiana/settings.json")`；
   - 断言：`outcome.decision == HookDecision::Deny`、`blocking_error() == Some("settings blocked")`、`runs.len() == 1`、`runs[0].outcome == HookAuditOutcome::Blocked`；
   - 读回 `stdin.json`：`hook_event_name == "ConfigChange"`、`source == "project_settings"`、`file_path` 为预期路径、`cwd` 为项目根、`session_id == "session-7"`，且没有 `permission_mode`/`tool_name` 键。
2. `config_change_hook_timeout_is_warning`（AC22 指定名）：
   - hook `sleep 5`、`"timeout": 0.2`（秒，沿用 `timeout_kills_the_whole_process_group` 的写法）；
   - 断言：`decision == HookDecision::Passthrough`、`blocking_error() == None`、`runs[0].outcome == HookAuditOutcome::Timeout`、`warnings` 中存在含 `"timed out"` 的一条。
3. `policy_config_change_hook_cannot_block`：
   - 注册两个来源：`HookSource::Policy` 的 hook 输出 `{"decision":"deny","reason":"managed says no"}`（合法 JSON 决策），`HookSource::Project` 的 hook 也输出同样的 JSON；
   - input `source = POLICY_SETTINGS_SOURCE`；
   - 断言：`runs.len() == 2`（两个 hook 都执行了）、`decision == HookDecision::Passthrough`、`reason == None`、`warnings.len() == 1` 且含 `"downgraded"`、`blocking_error() == None`。
4. `policy_hooks_can_still_deny_tool_events`：
   - 同一个 `HookSource::Policy` 的 `PreToolUse` exit-2 hook，input 为 `pre_tool_input(root, "bash", json!({}))`；
   - 断言 `decision == HookDecision::Deny`（不可阻塞只限 ConfigChange 事件，不是 policy 来源）。
5. `config_change_matcher_filters_on_source`：
   - Policy 与 Project 各注册一个 ConfigChange hook，matcher 分别为 `"policy_settings"` 与 `"project_settings"`；
   - input `source = "policy_settings"` → 只有 Policy 那个运行（`runs.len() == 1`、`runs[0].source == HookSource::Policy`）；再以 `source = "project_settings"` 跑一次 → 只有 Project 那个运行；
   - 断言 `warnings` 为空（两个 hook 都正常退出 0）。

### D. session 加载路径测试（`crates/kiana-session/tests/hooks_wiring.rs`）

`policy_layer_hooks_are_loaded_even_when_project_is_untrusted`：

- 构造 `ConfigPaths`（四个字段都指向 `tempfile::tempdir()` 下的绝对路径），把 `{"hooks":{"PreToolUse":[{"matcher":"bash","hooks":[{"type":"command","command":"printf 'managed blocks' >&2; exit 2"}]}]}}` 写入 `managed_settings`；
- `SettingsManager::create_with_config_paths(&cwd, &cwd, Default::default(), &paths)`，clone 一份用于断言 `!manager.is_project_trusted()`，把另一份放进 `HarnessOptions { settings_manager: Some(manager), ..Default::default() }`；
- 用 `harness.set_responses(vec![tool_call_step("touch .should-not-exist"), text_step("done")])` 跑一次 prompt；
- 断言：工具结果 `is_error` 且文本含 `managed blocks`；`hook_audit_records()` 中存在 `event == HookEvent::PreToolUse && source == HookSource::Policy && outcome == HookAuditOutcome::Blocked` 的记录；
- 该测试直接锁住 D5：policy 层 hooks 在项目未受信时仍然加载并执行。

注意：`create_harness` 的 cwd 是 Harness 自己的临时目录，manager 的 cwd 是上面的 tempdir；本测试只依赖 policy 文件的绝对路径，不要断言两处 cwd 相同。

### E. 文档与格式

- 更新 `crates/kiana-hooks/src/lib.rs` 顶部「来源优先级」与「安全边界」相关句子（policy 不需要信任；ConfigChange 不可被 policy 阻塞）。
- 新增/修改的注释与文档一律简体中文（代码标识符、JSON 字段、错误码英文）；warning 文本沿用现有 hook warning 的英文风格。
- `cargo fmt --check -p kiana-hooks`、`-p kiana-session` 必须通过；不得用 `cargo fmt` 修改文件。

## 本切片不做

- 不实现 watcher 订阅、`SettingsManager::apply_external_change`、`ConfigChangeOutcome`、`AgentSessionEvent::ConfigChanged`、blocked/skipped 审计（S7b）。
- 不实现 interactive 的主题刷新、warning 展示与端到端测试（S7c）。
- 不改 `permissions_api.rs` 的「Restart to load them」文案（S7b）。
- 不实现 `allowManagedHooksOnly` 的 managed-only 语义（WP06）。
- 不新增依赖，不改 `Cargo.toml`/`Cargo.lock`。

## 硬性约束

- **不升级、不新增依赖**：`Cargo.toml`/`Cargo.lock` 不得有任何变化。`kiana-hooks` 与 `kiana-session` 现有依赖足够；`tempfile`/`serde_json` 已是 dev-dependency。
- **禁止用 `cargo fmt` 修改文件**，只能 `cargo fmt --check -p <crate>`；不要为了通过检查而重排无关代码。
- 不修改 `reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`、`docs/implementation/`、`docs/plans/`、`schemas/`。
- 不删除既有测试、不加 `#[ignore]`、不放宽既有断言。`HookEvent::ALL` 从 10 变 11 是接口变化；任何依赖长度的既有测试按新契约更新，其余断言原样保留。
- 写入磁盘、输出给模型或进入协议流的 JSON 必须走 `kiana-json`；本切片的 stdin 序列化沿用 `HookInput::to_json_string()`（内部已走 `kiana_json::stringify`），不要改为 `serde_json::to_string`。
- 单线程事件循环：本切片不引入线程或 `spawn`；hooks 的 command/HTTP 执行路径不变。
- 取消用 `CancellationToken`：本切片不新增取消点。
- 测试不得在 `ENV_LOCK` 之外改进程环境变量；`hooks_integration` 与 `hooks_wiring` 的既有约定不变。
- 不执行 `git commit`/`git push`/`git stash`/`git reset`；所有变更留在工作区。
- 本切片允许改动的文件仅限：
  - `crates/kiana-hooks/src/event.rs`
  - `crates/kiana-hooks/src/input.rs`
  - `crates/kiana-hooks/src/runner.rs`
  - `crates/kiana-hooks/src/lib.rs`（仅导出与文档）
  - `crates/kiana-hooks/tests/hooks_integration.rs`
  - `crates/kiana-session/src/agent_session/setup.rs`
  - `crates/kiana-session/tests/hooks_wiring.rs`
  - `docs/plans/slices/WP03-S7a_result.md`（报告本身）
- 新增测试必须是纯新增；修改文件里不得顺手重构无关代码。若确需越界，在报告第 4 节说明理由与必要性。

## 构建与自检

所有 cargo 命令先设置：

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
```

按顺序执行并把原始结果贴进报告：

```bash
cargo check -p kiana-hooks
cargo check -p kiana-session
cargo nextest run -p kiana-hooks
cargo nextest run -p kiana-session --test hooks_wiring --test permissions_integration
cargo fmt --check -p kiana-hooks
cargo fmt --check -p kiana-session
cargo clippy -p kiana-hooks
cargo clippy -p kiana-session
git diff --stat
git status --short
```

说明：

- 若 `hooks_integration` 的进程组/超时用例因沙箱限制失败，记录失败的命令与原因并继续；不要因此改测试或放宽断言。
- 已知 flake：`kiana-interactive import_reports_a_missing_file_as_a_non_fatal_error`（本切片不涉及）；如遇其他时序失败，先重试两次并如实记录。
- 不要运行 `cargo test --workspace`（体积与耗时）；全量门禁由 Claude 执行。
- `Cargo.lock` 必须保持不变：`git status --short` 中出现 `Cargo.lock` 即为失败。

## 完成定义

- `HookEvent::ConfigChange` 的 8 个谓词取值与 D1 表格逐项一致；`ALL` 为 11 项且 ConfigChange 在末尾。
- `HookInput.file_path`/`with_file_path`/`POLICY_SETTINGS_SOURCE` 按 D2 实现，`matcher_subject` 支持 ConfigChange。
- `HookSource::Policy` 按 D3 实现，`build_hook_runner` 按 D5 加载 System/Managed/Enterprise 三层。
- runner 的降级按 D4 实现：仅 `ConfigChange` + `source == "policy_settings"` + 非 Passthrough 时生效，`reason` 清空，恰一条 warning。
- A–D 的测试名全部落地并通过；既有 hooks 与 session 测试全部通过。
- 报告六节齐全（目标与结论、变更清单、验证结果、越界与取舍说明、遗留问题、`git status --short`），末尾附 `git status --short` 一行。
