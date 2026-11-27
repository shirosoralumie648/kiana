# WP05-S5（`shell.maxOutputChars` 接线：shell 类工具输出上限可配）

## 目标

让 `shell.maxOutputChars` 真正作用于内建 shell 类工具（`bash` / `powershell` / `shell`）
的输出预算，同时保持 `grep` 与其余工具的既有上限不变。规格见
`docs/plans/plan/WP05-shell-runtime.md` 的 AC13（294 行）与 S5（441 行）。

验收要点（逐字来源）：

- `shell.maxOutputChars = 1000` 时执行 `seq 1 5000`：进程内可见文本不超过 1000 字符外加
  wrapper 开销；完整输出落 artifact 且可回读非空；结果 details 的
  `truncation.truncated == true`。
- 未配置时默认 30_000，且既有输出预算测试全部保持绿色。
- 配置层校验拒绝 150_000 以上（`kiana-config` 已实现，本切片不改）；回落路径不新增。
- `shell.maxOutputChars = 120_000` 时 3000 行输出仍先受 bash 自身的行截断约束：
  `truncation.truncated == true`。
- `grep` 不受影响：`ToolOutputPolicy::for_tool("grep").max_chars == 30_000`，且 20_000
  字符输出不被覆盖值截断。

## 背景现状（已核实，均为当前代码事实）

1. `crates/kiana-core/src/output_budget.rs`
   - 常量（37–49 行）：`DEFAULT_MAX_CHARS = 50_000`、`EDIT_MAX_CHARS = 100_000`、
     `SHELL_MAX_CHARS = 30_000`、`READ_MAX_CHARS = usize::MAX`、
     `SPILL_THRESHOLD = 45_000`、`PREVIEW_CHARS = 40_000`。
   - `ToolOutputPolicy::for_tool(tool_name)`（69–84 行）：`"bash" | "powershell" | "shell" |
     "grep"` → 30_000；`"read"` → `usize::MAX`；`"edit" | "write" | "apply_patch" |
     "multi_edit" | "multiEdit"` → 100_000；其余 → 50_000。
   - `apply_output_budget(tool_name, content, store)`（114–183 行）：先取 `for_tool`，
     再判定 `needs_cap = orig > max_chars`、`needs_spill = orig > SPILL_THRESHOLD`；
     `!needs_cap && !(needs_spill && store.is_some())` 时原样返回。真正裁剪时
     `inline_limit = min(max_chars, preview_chars)`；只要没提前返回且 store 存在就先
     `store.save`，成功走 `build_persisted_output_message`（带 `<persisted-output>` 标签、
     `artifact://` URI 与预览），失败走 `build_truncated_message`。
   - 注意：在这个实现里，超过 45_000 字符且带 store 的内容即使未超过 `max_chars` 也会
     落盘；所以「按 120_000 覆盖 + 3000 行」用例的实际裁剪来源是 bash 自身行截断
     （见下条），预算层不参与。
2. `crates/kiana-tools/src/definition.rs`
   - `OutputBudgetOptions`（199–211 行）目前只有 `pub store: Arc<ArtifactStore>`，
     `#[derive(Clone)]`，Debug 手写打印 `store.root()`。
   - `BudgetedExecute`（214–286 行）持有 `inner`、`tool_name: String`、`store`；execute
     过滤纯文本块 → join → `apply_output_budget`；截断时替换 `content`，且在
     `spilled && artifact && details 是对象` 时向 details 插入 `"artifact"` 对象
     （`id` / `uri` / `path` / `bytes` / `redacted`）。
   - `wrap_tool_definition_with_output_budget`（288–297 行）与
     `wrap_agent_tool_with_output_budget`（302–317 行，取 `tool.name`）。
3. `crates/kiana-session/src/agent_session/tool_registry.rs`
   - `refresh_tool_registry` 在定义表两把锁写完后（165 行起）取 `self.runner()`，随后
     `let budget = self.artifact_store().map(|store| OutputBudgetOptions { store });`，
     闭包 `apply_output_budget` 同时包扩展工具与内建工具（166–198 行）。
   - `Core.settings_manager: SettingsManager`；`get_shell_settings(&self) -> ShellSettings`
     返回 owned 值（`kiana-config/src/settings/mod.rs:3989`），
     `ShellSettings.max_output_chars: u64`（`settings/shell.rs:39`）。
4. 热重载链路已通：`refresh_execution_policy_and_tools()` → `rebuild_builtin_tool_definitions`
   → `Core::refresh_tool_registry(None, false)`（`agent_session/builtin_tools.rs:32`、
   `:214`、`:233`）。设置变更后注册表重建时重新读取即可，**本切片不要新增调用点**。
5. `bash.rs::format_output`（1560–1601 行）在超过 2000 行时裁剪并追加
   `\n\n[Showing lines {start}-{end} of {total}. Full output: {path}]`，所以 3000 行输入
   会得到约 2000 行正文 + 空行 + 1 行脚注。
6. `OutputBudgetOptions` 的**全部构造点**（grep 已确认）：
   - `crates/kiana-session/src/agent_session/tool_registry.rs:168`（唯一非测试点）
   - `crates/kiana-tools/tests/output_budget.rs:69`、`:108`、`:142`
   - `crates/kiana-tools/tests/shell_persist_cwd.rs:369`

## 实现设计

### D1 `crates/kiana-core/src/output_budget.rs`：新增按策略应用入口

- 新增
  `pub fn apply_output_budget_with_policy(tool_name: &str, content: &str, store: Option<&ArtifactStore>, policy: ToolOutputPolicy) -> BudgetedOutput`，
  函数体就是现有 `apply_output_budget` 的完整实现（不再在内部调 `for_tool`，直接用传入的
  `policy`）。
- `apply_output_budget` 改成一行委托：
  `apply_output_budget_with_policy(tool_name, content, store, ToolOutputPolicy::for_tool(tool_name))`。
  签名与行为不变（既有调用方与测试零改动）。
- `ToolOutputPolicy` 保持不变（`Copy` 按值传递即可）。**不要改 `for_tool` 的映射，也不要改
  任何常量**。
- 中文文档注释说明：调用方需要绕过工具名映射时用这个入口（例如 shell 设置覆盖）。

### D2 `crates/kiana-tools/src/definition.rs`：预算选项带上 shell 覆盖值

- `OutputBudgetOptions` 增加
  `pub shell_max_output_chars: Option<usize>`。中文 doc 写清：只影响 `bash` /
  `powershell` / `shell` 三个工具名；`grep`、`read`、`edit` 等一律不受影响；`None`
  表示沿用 `ToolOutputPolicy::for_tool` 的默认值。
- 手写 `Debug` 增加 `.field("shell_max_output_chars", &self.shell_max_output_chars)`。
- `BudgetedExecute` 增加同名字段，在 `wrap_tool_definition_with_output_budget` 与
  `wrap_agent_tool_with_output_budget` 中从 `OutputBudgetOptions` 复制。
- `BudgetedExecute::execute` 里把直接调用 `apply_output_budget` 改为：

  ```rust
  let mut policy = kiana_core::output_budget::ToolOutputPolicy::for_tool(&self.tool_name);
  if let Some(max_chars) = self.shell_max_output_chars
      && matches!(self.tool_name.as_str(), "bash" | "powershell" | "shell")
  {
      policy.max_chars = max_chars;
  }
  let budgeted = kiana_core::output_budget::apply_output_budget_with_policy(
      &self.tool_name,
      &joined,
      Some(&self.store),
      policy,
  );
  ```

  其余逻辑（content 替换、details 插入 `artifact`）保持逐字不变。

### D3 `crates/kiana-session/src/agent_session/tool_registry.rs`：从设置注入

- 把

  ```rust
  let budget = self.artifact_store().map(|store| OutputBudgetOptions { store });
  ```

  改为先取 owned 设置再构造：

  ```rust
  let shell_max_output_chars = self
      .settings_manager
      .get_shell_settings()
      .max_output_chars
      .try_into()
      .ok();
  let budget = self
      .artifact_store()
      .map(|store| OutputBudgetOptions { store, shell_max_output_chars });
  ```

- `get_shell_settings()` 返回 owned 值，不持锁，可直接在 `refresh_tool_registry` 内调用。
  `u64 → usize` 用 `try_into().ok()`：32 位平台上溢出时回落 `None`（等价于默认 30_000），
  不 panic。加一行中文注释说明用途与回落。
- 不要新增调用点；热重载经既有 rebuild 链自动生效。

## 测试设计

### T1 `crates/kiana-core/src/output_budget.rs` 的 `#[cfg(test)] mod tests`

在本文件既有测试后新增两个用例（保持既有用例逐字不变）：

1. `default_shell_cap_remains_thirty_thousand`
   - 用 `"bash"` + 30_001 字符内容 + 一个临时 `ArtifactStore`。
   - 断言 `ToolOutputPolicy::for_tool("bash").max_chars == 30_000`。
   - 断言结果 `truncated == true` 且 `artifact.is_some()`、`spilled == true`。
2. `shell_override_caps_shell_tools_but_not_read`
   - 对 `"bash"` / `"powershell"` / `"shell"` 三个名字分别用 5_000 字符内容、policy
     `max_chars = 1_000`；断言 `truncated` 且产物文本含 `<persisted-output>`。
   - 对 `"read"` 用 5_000 字符、policy `max_chars = 1_000` 时用**默认** `for_tool("read")`；
     直接调用 `apply_output_budget("read", ...)` 验证 5_000 字符原样返回、无 artifact
     （read 上限仍是 `usize::MAX`，5_000 < 45_000 不会落盘）。

### T2 `crates/kiana-tools/tests/output_budget.rs`（既有文件）

- 三处构造点（69/108/142 行）补 `shell_max_output_chars: None`。
- 追加两个用例（复用文件里已有的 `FixedTextExecute` 与 `definition_with_text` 辅助）：
  1. `override_caps_shell_tool_via_wrapper`：`definition_with_text(cwd, "bash", 5_000 字符)`
     加上 `shell_max_output_chars: Some(1_000)` 的 `OutputBudgetOptions` 包装；断言输出含
     `<persisted-output>`、details 是对象、文本长度不超过 1_000 + 512。
  2. `override_does_not_affect_grep`：同样 5_000 字符、名字 `"grep"`、覆盖值 `Some(1_000)`；
     断言输出与原文逐字相同、无 artifact、且 `for_tool("grep").max_chars == 30_000`。
- 既有 3 个用例的断言一律不动。

### T3 新建 `crates/kiana-tools/tests/shell_max_output_chars.rs`

复用 `mod search_shell_test_support;`（`TestContext::new`、`execute`、`text_output`）。
`bash` 定义用
`create_bash_tool_definition(project.to_str().unwrap(), Some(BashToolOptions { expose_session_environment: false, ..BashToolOptions::default() }))`
再经 `wrap_tool_definition_with_output_budget(definition, None, OutputBudgetOptions { store, shell_max_output_chars })`。
`ArtifactStore::new(temp.path(), "session")`。三个用例：

1. `override_truncates_real_bash_output`
   - 覆盖值 `Some(1_000)`，命令 `seq 1 5000`。
   - 断言：文本含 `<persisted-output>`；文本 `chars().count() <= 1_000 + 512`；
     `details["artifact"]` 是对象且 `details["artifact"]["id"]` 可由 `store.read(id)`
     回读非空，内容含 `2000`（artifact 是 bash 已按 2000 行截断后的文本，不要求含 `5000`）；
     `details["truncation"]["truncated"] == true`；
     `structured_content["exit_code"] == 0`。
2. `large_override_still_respects_bash_line_truncation`
   - 覆盖值 `Some(120_000)`，命令 `seq 1 3000`。
   - 断言：`details["truncation"]["truncated"] == true`、
     `details["truncation"]["truncatedBy"] == "lines"`、
     `details["truncation"]["outputLines"] == 2000`；
     文本 `lines().count() <= 2000 + 2`（脚注）；无 `details["artifact"]`；
     `structured_content["exit_code"] == 0`。
     **预授权**：若因 wrapper 前缀在真实路径下超界，可放宽到 `<= 2000 + 4`，但必须在报告
     记录实测值，不得删除上界断言。
3. `grep_is_not_affected_by_shell_override`
   - 用文件里自建的 `FixedTextExecute`（名字 `"grep"`，20_000 字符文本），覆盖值
     `Some(1_000)`；断言输出与原文逐字相同、无 artifact、且
     `ToolOutputPolicy::for_tool("grep").max_chars == 30_000`。

### T4 新建 `crates/kiana-session/tests/shell_max_output_chars.rs`（接线验证，自加）

这是任务书对 plan 落点的补充（plan 只要求 tools/core 两层，见「与 plan 的已知偏差」）：
验证「设置 → 注册表 → 包装工具」这条链真的通了，避免单测全绿但接线没接。

- 复用 `mod common;`：`create_harness(HarnessOptions { settings: Some(settings_from_json(json!({
  "shell": {"maxOutputChars": 1000, "persistCwd": true, "snapshot": {"enabled": false}}
  }))), initial_active_tool_names: Some(vec!["bash".into()]), ..Default::default() }).await`；
  `set_permission_mode(PermissionMode::BypassPermissions)`。
- 从 `session.state().tools` 取 `bash`，直调 `json!({"command": "seq 1 5000"})`。
- 断言：文本含 `<persisted-output>`；长度 `<= 1_000 + 512`；
  `details["truncation"]["truncated"] == true`；`details["artifact"]` 是对象；
  `structured_content["exit_code"] == 0`；末尾 `session.dispose()`。
- 用 `#[tokio::test(flavor = "current_thread")]` + `run(async { ... })`，与
  `tests/shell_cwd_state.rs` 同风格。

## 与 plan 的已知偏差（需在报告逐条说明）

1. plan 的 S5 只写 `OutputBudgetOptions` 字段、`apply_output_budget_with_policy` 与
   `tool_registry` 注入；本任务书额外要求 `crates/kiana-session/tests/shell_max_output_chars.rs`
   作为接线验收（理由：单 crate 单测无法证明 settings 真的传到了注册表）。
2. plan 的 AC13 说「行数 ≤ 2000」，但 `bash.rs::format_output` 会追加一行脚注，实测
   约 2002 行；本任务书改为 `<= 2000 + 2` 并补 `truncatedBy == "lines"`、
   `outputLines == 2000` 精确断言，报告须记录这一解释。
3. plan 未提 `crates/kiana-tools/tests/shell_persist_cwd.rs:369` 的构造点；本任务书要求
   同步补 `shell_max_output_chars: None`（否则编译不过）。

## 触点表（只允许改这些文件）

| 文件 | 动作 |
| --- | --- |
| `crates/kiana-core/src/output_budget.rs` | 新增 `apply_output_budget_with_policy`；`apply_output_budget` 委托；新增 2 个测试 |
| `crates/kiana-tools/src/definition.rs` | `OutputBudgetOptions` / `BudgetedExecute` 增字段；execute 走策略入口 |
| `crates/kiana-session/src/agent_session/tool_registry.rs` | 从 `settings_manager.get_shell_settings()` 注入覆盖值 |
| `crates/kiana-tools/tests/output_budget.rs` | 三处构造点补 `None`；新增 2 个用例 |
| `crates/kiana-tools/tests/shell_persist_cwd.rs` | 369 行构造点补 `None` |
| `crates/kiana-tools/tests/shell_max_output_chars.rs` | 新建（3 个用例） |
| `crates/kiana-session/tests/shell_max_output_chars.rs` | 新建（1 个接线用例） |
| `docs/plans/slices/WP05-S5_result.md` | 新建验收报告 |

## 本切片不做

- 不改配置层（`kiana-config` 的默认值、上下限、schema 键都已存在）。
- 不改 `for_tool` 的工具名映射，不改任何预算常量。
- 不做 `background.maxConcurrency`（S6）、`background.retentionMs`（S7）、兼容/headless
  文档（S8）。
- 不改 TUI 状态栏展示、SDK Bash 路径、PowerShell 持久 cwd。
