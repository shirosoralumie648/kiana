# WP05-S4a（`ShellCwdState`、bash 内的 persistCwd 与 `session_cwd()`）

【上一切片已提交（4b477b9）：docs(plans): update progress after WP05-S3】

## 目标

实现 `plan/WP05-shell-runtime.md` 的 AC10（bash 内与 `session_cwd()` 部分）、AC11、
AC12，以及切片规格 `plan/WP05-shell-runtime.md:420-426` 的全部落点：

- `kiana-core` 新增会话级可变 cwd 单元 `ShellCwdState`（`Arc<ShellCwdState>`，
  内部 `std::sync::Mutex<PathBuf>`）。`BashOperations::exec` 返回 `BoxFuture`（`Send`），
  跨 await 的状态必须 `Send + Sync`，因此不能用 `Rc<RefCell<_>>`，也不新增线程。
- bash 每条命令结束时用 `pwd -P` 把实际 cwd 写入临时文件，下一条命令以它作为 spawn
  cwd（`shell.persistCwd`，默认开启）。`pwd -P` 的收尾不得改变用户命令的退出码。
- cwd 越界（不在 `workspace_roots` 之下）或失效（目录被删除）时重置回会话初始目录，
  并在工具结果末尾追加消息 `Shell cwd was reset to <path>`。
- `Core::session_cwd()` 优先读 state；新增 public `AgentSession::session_cwd()` 薄包装。
- `BashToolOptions` 增加 `shell_cwd: Option<Arc<ShellCwdState>>`、
  `workspace_roots: Vec<PathBuf>`、`cwd_capture_temp_dir: Option<PathBuf>`。

本切片只做 bash 工具内部的持久 cwd 与 `session_cwd()`；跨工具（read/ls 等）跟随
`RunnerCore` 的动态 cwd 属 S4b，不在本切片。

### AC10（bash 内与 `session_cwd()` 部分，逐字要点）

- 连续两条 bash 命令：`mkdir -p sub && cd sub && pwd` 后，下一条命令的 spawn cwd 已是
  `P/sub`（`P` 为会话 cwd）；`session_cwd()` 精确等于 `P/sub`。
- 失败命令（`false`）但内部已 `cd` 仍捕获：下一条命令 cwd 仍是 `P/sub`（有意偏差，
  对应 Q4：只要 shell 正常退出就更新，不看用户命令退出码）。
- stdin 传输（`commandTransport = stdin`）同样生效。
- 本切片内验证相对路径在同工具内跟随持久 cwd（`printf x > after.txt` 落在 `P/sub`）；
  跨工具 `read`/`ls` 跟随是 S4b。
- 验证用例（tools）：`shell_persist_cwd` 中的 `cwd_captured_and_reused_as_spawn_cwd`、
  `failed_command_still_captures_cwd`、`stdin_transport_captures_cwd`、
  `relative_paths_follow_persisted_cwd`；验证用例（session）：`shell_cwd_state` 中的
  `session_cwd_follows_shell`。

### AC11（越界/失效重置，逐字要点）

- `cd /tmp && pwd` 越界：该条结果末尾含 `Shell cwd was reset to P`，下一条命令回到 `P`。
- `cd "$P/sub"`（绝对路径、仍在允许根内）不重置。
- `cd P/../..` 越界，重置。
- 命令删除了自己所在目录（`rm -rf ../sub && cd ../sub`）：下一条命令 cwd 回落到 `P`、
  消息 `Shell cwd was reset to P`、**不**返回 `Working directory does not exist` 错误。
- 越界后写相对路径落在 `P/x.txt`（不是外部目录）；权限判定不放宽（
  `crates/kiana-permissions/tests/cwd_roots.rs` 的 `cwd_does_not_widen_roots`）。
- `persistCwd=false` 时命令串不含 `pwd -P`（`persist_cwd_disabled_has_no_footer`）。
- 验证用例：`outside_cwd_resets_with_message`、`inside_cwd_does_not_reset`、
  `deleted_cwd_resets_without_error`、`persist_cwd_disabled_has_no_footer`、
  `cwd_does_not_widen_roots`。

### AC12（退出码与 pwd 收尾互不干扰，逐字要点）

- `exit 3` → `structuredContent.exit_code == 3`、`is_error == Some(true)`、content 含
  `Command exited with code 3`、不含 `pwd` 输出。
- `echo out; echo err >&2; exit 7` 保序保码；content 不含 cwd 临时文件路径。
- `cwd_capture_temp_dir` 指向不存在目录 → 命令按用户退出码返回、诊断
  `shell cwd capture unavailable` 进 `details.shellDiagnostics`（length == 1）、cwd 不变。
- 输出上限场景仍触发 `details.artifact`，`exit_code` 不变；content 不含 `kiana-cwd`。
- 验证用例：`exit_code_preserved_with_capture`、`stdout_stderr_order_preserved`、
  `capture_failure_is_nonfatal`、`output_cap_does_not_change_exit_code`。

## 背景与现状

### 已有代码

- `crates/kiana-core/src/shell.rs`（958 行）：`use std::path::Path;`（:51）与
  `use std::sync::Mutex;`（:55）；`pub fn shell_quote`（:101，
  `format!("'{}'", value.replace('\'', "'\\''"))`）；`ShellConfig`（:91-98）、
  `CommandTransport`（:78-83）、`get_shell_config`（:481）。毒锁惯例：
  `lock().unwrap_or_else(|poisoned| poisoned.into_inner())`（:640-646）。
- `crates/kiana-tools/src/bash.rs`（约 2260 行）：
  - `BashToolOptions`（:404-429，`#[derive(Clone)]`），`impl Default`（:431-449）与手写
    `Debug`（:451-472，trait 对象打 `is_some()`、`settings_env_count`）。**三处都要同步
    新字段**。
  - `ShellExecute`（:1611-1622）与 `create_shell_tool_definition` 里的字面量
    （:1971-1981）。
  - `execute` 阶段 1（:1643 起）：
    `let cwd = effective_cwd(&ctx, &self.cwd); let spawn_context = resolve_spawn_context(...)`。
  - exec 调用（:1755）：`self.operations.exec(&spawn_context.command, &spawn_context.cwd, ...)`。
  - 阶段 4a Err 分支（:1781-1812，早退路径）。
  - 阶段 4b（:1821-1841）：`format_output` → `let Some(exit_code) = result.exit_code`
    → 合并 `result.diagnostics`。
  - `format_output`（:1535-1580）：仅 `truncation.truncated` 时返回
    `Some(BashToolDetails)` 并追加脚注；`details_value`（:1597）。
  - `resolve_spawn_context`（:1262-1306）：env 构造后由 `spawn_hook` 最后改写。
  - `LocalShellOperations::exec`（:792-1080）：阶段 4 cwd 存在检查（`Working directory
    does not exist: {cwd}\nCannot execute {} commands.`）→ stdin/argv 传输、策略、
    快照、`compose_shell_script`。stdin 时把 `command` 原文写入 stdin（后台
    `tokio::spawn`）；`shell_config.command_transport == Some(Stdin)` 决定（:828）。
  - 公开构造 `create_local_shell_operations_with_snapshot(shell_name,
    resolve_shell_config, snapshot)`（:1169-1180）允许测试注入自定义 `ShellConfig`。
  - `effective_cwd`（read.rs:1466）返回 `String`；非 scoped 时与定义 `cwd` 字符串逐字相等。
- `crates/kiana-tools/src/definition.rs:217-283`：`BudgetedExecute` 仅在
  `budgeted.truncated` 时替换 content；仅当 `budgeted.spilled && result.details` 是对象时
  插入 `details["artifact"]`。bash 的 details 只有在截断/诊断时才存在。
- `crates/kiana-ext-api/src/tool_types.rs:605-615`：`BashToolDetails`（`truncation`、
  `full_output_path`、`shell_diagnostics`，后两者 `skip_serializing_if`）。
  `structuredContent` 是 `AgentToolResult::structured_content`，不在 details 里。
- `crates/kiana-session/src/agent_session/mod.rs:439` `pub(crate) struct Core`，`cwd: String`
  （:456）；`use kiana_core::artifact_store::ArtifactStore;`（:139）；已有
  `use std::path::{Path, PathBuf};`（:68）与 `use std::sync::{Arc, Mutex, MutexGuard,
  OnceLock, Weak};`（:71）。
- `core_init.rs`：`cwd` 为 `String`（:201 `cwd.as_str()`），`Ok(Core {`（:305），字面量
  `cwd,`（:314）；`pub(super) fn session_cwd()`（:912-914）当前是
  `self.with_session(|manager| manager.get_cwd().to_string())`。
- `accessors.rs:112` 的 `pub fn state()` 是 accessors 模板。
- `builtin_tools.rs`：`builtin_tool_options()`（:39-112），bash 字面量（:92-103，带
  `..Default::default()`）；`shell_settings.persist_cwd` 可用。测试模块模板
  `bash_snapshot_survives_builtin_tool_rebuild`（:268-340）。
- `tool_policy.rs:495-516`：roots 组装惯用法（`self.cwd` + `additional_writable_roots` +
  `engine.policy().workspace_roots`，sort/dedup）。
- `bash_api.rs:107` 与 `navigation.rs:352` 使用 `self.core.session_cwd()`。
- `crates/kiana-permissions/src/policy.rs`：`PermissionPolicy{pub mode, pub
  workspace_roots, pub rules}`（:838）、`PermissionEngine::new`（:963）、`policy()`
  （:1352）、`evaluate()`（:1475）；`request.rs:98`
  `PermissionRequest::from_tool_call(tool_name, args, cwd)`。
- `crates/kiana-tools/tests/search_shell_test_support/mod.rs`：`TestContext::new(cwd)`、
  `execute(definition, params, ctx)`、`text_output(result)`。
- `crates/kiana-tools/tests/shell_snapshot.rs`、`shell_timeout.rs`、`output_budget.rs`：
  fixture / `RecordingOps` / `wrap_tool_definition_with_output_budget` 模板。
- `crates/kiana-session/tests/common/mod.rs`：`HarnessOptions`（settings 字段）、
  `Harness{session, temp_dir, ...}`、`create_harness`、`settings_from_json`。
  `agent_session_dynamic_tools.rs:246` 演示 `session.state().tools` 找工具并执行。

### 字面量清单

`BashToolOptions {` 共 34 处，其中只有 `crates/kiana-tools/src/powershell.rs:241-253`
是完整字面量（11 字段、无 `..Default::default()`），必须补 3 个新字段；其余 33 处均带
`..Default::default()`，不需要改动。`kiana-durable` 内有同名结构体，与本切片无关，勿动。

### 历史参照（ADR-016：仅作资料，不约束结构）

CC 的 `setCwd`/`getCwd`（`reference_project/.../utils/shell.ts`）用 `realpathSync`
写回 state；`persistCwd` 在命令结尾拼 `; pwd -P >| <tmpfile>`；越界/失效时 reset 并
向模型输出 `Shell cwd was reset to ...`。Rust 侧按键名/行为对齐，不抄结构。

## 设计决定

### D1 `ShellCwdState`（`kiana-core/src/shell.rs`）

`use std::path::Path;` 改为 `use std::path::{Path, PathBuf};`，在 `shell_quote` 之后新增：

```rust
/// 会话级可变 shell cwd。
///
/// `bash` 工具每条命令结束后通过 `pwd -P` 捕获实际目录，下一条命令以它作为 spawn
/// cwd，使 `cd` 在会话内持续生效；定义/runner 上的静态 cwd 保持不变。
///
/// 内部只有一把 `std::sync::Mutex<PathBuf>`，类型本身 `Send + Sync`：`BashOperations::exec`
/// 返回 `Send` future，跨 await 的状态不能是 `Rc<RefCell<_>>`。不新增线程或后台任务。
pub struct ShellCwdState {
    initial: PathBuf,
    current: Mutex<PathBuf>,
}

impl ShellCwdState {
    /// `initial` 原样保存（不 canonicalize），保证会话初始 `session_cwd()` 与启动时的
    /// cwd 字符串逐字一致；它也是越界/失效时重置的目标。
    pub fn new(initial: impl Into<PathBuf>) -> Self;

    /// 会话启动目录（重置目标）。
    pub fn initial(&self) -> PathBuf;

    /// 当前目录快照。
    pub fn current(&self) -> PathBuf;

    /// 记录新目录：`std::fs::canonicalize` 成功时保存物理路径（对齐 CC 的
    /// `realpathSync`），失败（目录已删除）时原样保存，交给下一次
    /// [`ShellCwdState::reset_if_outside`] 判断。
    pub fn set(&self, path: &Path);

    /// 当前目录失效（不存在/不是目录）或不在任一 root 之下时，重置为 `initial` 并返回它；
    /// 否则返回 `None`。`roots` 为空时只检查有效性。越界判定按组件边界（`Path::starts_with`），
    /// root 与当前目录都先 `canonicalize`（失败时用原值）。
    pub fn reset_if_outside(&self, roots: &[PathBuf]) -> Option<PathBuf>;
}
```

实现要求：

- 全部锁访问用 `lock().unwrap_or_else(|poisoned| poisoned.into_inner())`（模块惯例）。
- `reset_if_outside` 的伪代码：

  ```rust
  let current = self.current();
  let physical = std::fs::canonicalize(&current).unwrap_or(current.clone());
  let roots: Vec<PathBuf> = roots
      .iter()
      .map(|root| std::fs::canonicalize(root).unwrap_or_else(|_| root.clone()))
      .collect();
  let invalid = !physical.is_dir();
  let outside = !roots.is_empty() && !roots.iter().any(|root| physical.starts_with(root));
  if invalid || outside {
      *lock = self.initial.clone();
      Some(self.initial.clone())
  } else {
      None
  }
  ```

- 文档注释用中文，说明 `Send + Sync` 的理由与「不新增线程」。

### D2 `bash.rs` 新字段与构造

导入：

- `use std::path::{Path, PathBuf};`
- `use std::sync::atomic::{AtomicU64, Ordering};`
- `kiana_core::shell::{...}` 追加 `ShellCwdState, shell_quote`。

`BashToolOptions` 新增三个字段（放在 `snapshot` 之后），中文文档：

- `pub shell_cwd: Option<Arc<ShellCwdState>>`：会话级持久 cwd；`None` 表示
  `shell.persistCwd=false` 或调用方不需要持久化，此时命令串不追加 `pwd` 收尾。
- `pub workspace_roots: Vec<PathBuf>`：持久 cwd 允许停留的根；为空时只检查目录有效性。
- `pub cwd_capture_temp_dir: Option<PathBuf>`：`pwd -P` 临时文件目录；`None` 用
  `std::env::temp_dir()`。

同步 `Default`（`shell_cwd: None, workspace_roots: Vec::new(), cwd_capture_temp_dir: None`）
与手写 `Debug`（`shell_cwd.is_some()`、`workspace_roots` 与 `cwd_capture_temp_dir` 直接输出）。
`ShellExecute` 同样加这三个字段，`create_shell_tool_definition` 的字面量从 `options`
填入。`powershell.rs:241-253` 的完整字面量补 `shell_cwd: None, workspace_roots:
Vec::new(), cwd_capture_temp_dir: None`（PowerShell 本切片不接持久 cwd）。

### D3 执行时的 cwd 决策（子代理隔离）

阶段 1 现有：

```rust
let cwd = effective_cwd(&ctx, &self.cwd);
let spawn_context = resolve_spawn_context(resolved_command, cwd, ...);
```

改为（保持 `resolved_command` 逻辑不变）：

```rust
let base_cwd = effective_cwd(&ctx, &self.cwd);
// 会话级 shell cwd 只对“非 scoped”调用生效：ctx 的 cwd 与定义 cwd 逐字相等（普通会话），
// 或与 state 当前值相等（S4b 的 RunnerCore 动态 cwd）。否则是子代理 with_cwd_override
// 的 scoped 覆盖，绝不能读写会话 state，否则子代理会污染父会话、`cd` 也可能逃出隔离。
let active_shell_cwd = self
    .shell_cwd
    .as_ref()
    .filter(|state| base_cwd == self.cwd || base_cwd == state.current().to_string_lossy().as_ref())
    .cloned();
let mut reset_notice = None;
let cwd = match &active_shell_cwd {
    Some(state) => {
        // spawn 前先做越界/失效判定：上一条命令留下的目录可能已被删除。
        reset_notice = state.reset_if_outside(&self.workspace_roots);
        state.current().to_string_lossy().into_owned()
    }
    None => base_cwd,
};
let mut capture_diagnostics: Vec<ShellToolDiagnostic> = Vec::new();
let cwd_capture = active_shell_cwd.as_ref().and_then(|_| {
    let dir = self
        .cwd_capture_temp_dir
        .clone()
        .unwrap_or_else(std::env::temp_dir);
    let capture = CwdCapture::new(&dir);
    if capture.is_none() {
        capture_diagnostics.push(ShellToolDiagnostic::warning(format!(
            "shell cwd capture unavailable: {} is not a directory",
            dir.display()
        )));
    }
    capture
});
let mut spawn_context = resolve_spawn_context(resolved_command, cwd, ...);
if let Some(capture) = &cwd_capture {
    spawn_context.command = append_cwd_capture(&spawn_context.command, capture.path());
}
```

要点：

- `reset_notice` 与 `capture_diagnostics` 在阶段 1 声明，阶段 4b 使用。
- 子代理 scoped 时 `active_shell_cwd` 为 `None`：不追加尾巴、不 reset、不读取/写入
  state、不产生采集诊断。`shell_cwd` 为 `None`（persistCwd 关闭）同理。
- 采集临时目录不存在时只产生诊断（AC12），命令照常执行，cwd 不变。
- 尾巴在 `resolve_spawn_context` 之后追加，因此覆盖 spawn hook 的改写，也同时覆盖
  argv 与 stdin 两种传输（stdin 时整段文本写入 stdin）。

### D4 脚本尾巴与采集文件

模块级（`ShellExecute` 附近）：

```rust
/// 采集文件序号：`kiana-cwd-<pid>-<seq>`，避免同进程并发命令互相覆盖。
static CWD_CAPTURE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// 命令结尾的 cwd 采集尾巴：先保存用户命令退出码，`pwd -P` 写文件（失败不影响退出码），
/// 再以保存的退出码退出。用户命令里显式 `exit N` 会跳过尾巴，此时静默不更新 cwd。
fn append_cwd_capture(command: &str, path: &Path) -> String {
    let quoted = shell_quote(&path.to_string_lossy());
    format!(
        "{command}\nkiana_shell_exit=$?\ncommand pwd -P > {quoted} 2>/dev/null || true\nexit $kiana_shell_exit\n"
    )
}
```

- 用 `command pwd -P`：跳过用户 rc 里可能的 `pwd` 别名/函数（快照会开
  `expand_aliases`），且 `command` 在 bash/dash/zsh 都可用。
- 用普通 `>`（文件名唯一，不存在覆盖风险）；不用 `>|`。
- 命令文本前补 `\n`，避免用户命令以 `#` 注释结尾时把尾巴吞掉。

```rust
/// 采集文件的 RAII 句柄：`Drop` 时尽力删除，覆盖 Err/超时/无退出码等早退路径。
struct CwdCapture {
    path: PathBuf,
}

impl CwdCapture {
    fn new(dir: &Path) -> Option<Self> { /* dir.is_dir() 才创建；fetch_add 取序号 */ }
    fn path(&self) -> &Path;
    /// 读取并 trim 尾部换行；空文件/不存在返回 `None`。
    fn read(&self) -> Option<PathBuf>;
}

impl Drop for CwdCapture {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}
```

### D5 读回、重置与消息（阶段 4b）

在 `format_output` 之后、`let Some(exit_code) = result.exit_code` 之前插入：

```rust
if let Some(capture) = &cwd_capture
    && let Some(captured) = capture.read()
    && let Some(state) = &active_shell_cwd
{
    // 无论退出码都更新：`cd sub && false` 也要记住 P/sub（AC10，Q4 有意偏差）。
    state.set(&captured);
    // 只在命令成功时做“采集后”的越界判定。失败命令留给下一条命令的 spawn 前检查：
    // 删除自己所在目录（exit != 0）时，消息会落在下一条命令上（AC11）。
    if result.exit_code == Some(0)
        && let Some(reset_to) = state.reset_if_outside(&self.workspace_roots)
    {
        reset_notice = Some(reset_to);
    }
}
let mut shell_diagnostics: Vec<ShellToolDiagnostic> = result
    .diagnostics
    .into_iter()
    .map(ShellToolDiagnostic::warning)
    .collect();
shell_diagnostics.extend(capture_diagnostics);
if !shell_diagnostics.is_empty() {
    details
        .get_or_insert_with(BashToolDetails::default)
        .shell_diagnostics = shell_diagnostics;
}
if let Some(reset_to) = &reset_notice {
    output_text.push_str(&format!(
        "\nShell cwd was reset to {}",
        reset_to.display()
    ));
}
```

- `output_text` 由 `let (output_text, ...)` 改为 `let (mut output_text, ...)`。
- 消息用 `\n` 前缀、无其它标点；重置目标用 `initial`（原样路径）。
- 采集读回失败（文件缺失/为空）静默：用户命令里的显式 `exit N` 会跳过尾巴，这属正常。
- `capture_diagnostics` 为空时 details 行为不变；有诊断时经
  `ShellToolDiagnostic::warning` 合并，`result.diagnostics` 在前。

### D6 会话侧接线

- `mod.rs`：`use kiana_core::shell::ShellCwdState;`；`Core` 增加
  `pub(super) shell_cwd: Arc<ShellCwdState>`（放在 `cwd` 之后）。
- `core_init.rs`：`Ok(Core {` 之前 `let shell_cwd = Arc::new(ShellCwdState::new(cwd.as_str()));`，
  字面量里 `cwd,` 之后加 `shell_cwd,`。`session_cwd()` 改为
  `self.shell_cwd.current().to_string_lossy().into_owned()`。计划里“无 state 时回落
  `SessionManager.get_cwd()`”不可达（`Core` 恒有 state 且初值相同），在报告里说明。
- `accessors.rs`：新增

  ```rust
  /// 当前会话的 shell cwd（bash 持久 `cd` 的结果）。
  ///
  /// 与 [`AgentSession::state`] 里的静态 cwd 不同：这个值会随 bash 命令里的 `cd`
  /// 变化；越界或失效时回到会话启动目录。
  pub fn session_cwd(&self) -> String {
      self.core.session_cwd()
  }
  ```

- `builtin_tools.rs`：bash 字面量加

  ```rust
  shell_cwd: shell_settings.persist_cwd.then(|| Arc::clone(&self.shell_cwd)),
  workspace_roots: self.bash_cwd_roots(),
  cwd_capture_temp_dir: None,
  ```

  并新增 `fn bash_cwd_roots(&self) -> Vec<PathBuf>`，逐字照抄 `tool_policy.rs:495-516`
  的组装方式（`self.cwd` + `additional_writable_roots` + `permissions.policy().workspace_roots`，
  sort/dedup）。
- `bash_api.rs:107`、`navigation.rs:352` 无需改动，自动跟随 state。

### D7 测试设计

#### `crates/kiana-tools/tests/shell_persist_cwd.rs`（12 个）

`mod search_shell_test_support;`，fixture：`TempDir` 下 `project`（= P）与 `captures`
两个目录；`state: Arc<ShellCwdState>`；definition 用
`create_local_bash_operations_with_snapshot(None, None)`，`shell_cwd: Some(state)`、
`workspace_roots: vec![project]`、`cwd_capture_temp_dir: Some(captures)`、
`settings_env: {LC_ALL: "C"}`、`expose_session_environment: false`；`TestContext::new(&project)`。
辅助函数 `run(&definition, ctx, command)` 与 `reset_message(p)`。

1. `cwd_captured_and_reused_as_spawn_cwd`：命令 1 `mkdir -p sub && cd sub && pwd`，输出
   等于 canonical `P/sub`；`state.current()` 等于 canonical `P/sub`；命令 2 `pwd` 输出
   等于 `P/sub`；`captures` 目录为空（RAII 清理）。
2. `failed_command_still_captures_cwd`：命令 1 `mkdir -p sub && cd sub && false`
   （`is_error == Some(true)`、content 含 `Command exited with code 1`）；`state.current()`
   已 `P/sub`；命令 2 `pwd` 无重置消息、输出 `P/sub`。
3. `stdin_transport_captures_cwd`：用 `create_local_shell_operations_with_snapshot("bash",
   resolve, None)` 注入 `ShellConfig { shell: get_shell_config(None)?.shell, args: vec![],
   command_transport: Some(CommandTransport::Stdin) }`；命令 1 `mkdir -p sub && cd sub`，
   命令 2 `pwd` 输出 `P/sub`。
4. `relative_paths_follow_persisted_cwd`：命令 1 `mkdir -p sub && cd sub`；命令 2
   `printf x > after.txt`；断言 `P/sub/after.txt` 存在、`P/after.txt` 不存在。
5. `outside_cwd_resets_with_message`：命令 1 `cd /tmp && pwd`，content 以
   `\nShell cwd was reset to {P}` 结尾；`state.current()` 等于 P；命令 2 `printf x >
   kiana-s4a-outside-<pid>.txt` 落在 P 且 `/tmp/<同名>` 不存在、结果无重置消息。
6. `inside_cwd_does_not_reset`：命令 1 `mkdir -p sub`；命令 2 `cd "$P/sub"`（绝对路径，
   用 shell 引用拼接）不产生 `Shell cwd was reset`；`state.current()` 是 canonical `P/sub`；
   命令 3 `cd P/../..` 产生重置消息（越界）。
7. `deleted_cwd_resets_without_error`：命令 1 `mkdir -p sub`；命令 2 `cd sub`（state 已
   `P/sub`）；命令 3 `rm -rf ../sub && cd ../sub`：`is_error == Some(true)`、content 含
   `Command exited with code 1`、不含 `Working directory does not exist`；命令 4 `pwd`：
   输出等于 `P` 且以 `\nShell cwd was reset to {P}` 结尾、不含 `Working directory does
   not exist`。
8. `persist_cwd_disabled_has_no_footer`：`RecordingOps` 包装
   `create_local_bash_operations(None)`（模板见 `shell_timeout.rs`），definition 的
   `shell_cwd: None`；命令 1 `mkdir -p sub && cd sub`；断言记录的命令串都不含 `pwd -P`、
   结果不含重置消息；命令 2 `pwd` 输出仍是 `P`。
9. `exit_code_preserved_with_capture`：命令 `exit 3`；`structured_content.exit_code == 3`、
   `is_error == Some(true)`、content 含 `Command exited with code 3`、不含 P 的路径文本；
   `state.current()` 仍是 P。
10. `stdout_stderr_order_preserved`：命令 `echo out; echo err >&2; exit 7`；
    `exit_code == 7`、`is_error == Some(true)`、content 里 `out` 在 `err` 之前、不含
    `kiana-cwd`。若连续 3 次运行顺序不稳定，改用 `exec 2>&1; echo out; echo err; exit 7`
    并在测试注释与报告中注明（退出码/顺序断言不得放宽）。
11. `capture_failure_is_nonfatal`：`cwd_capture_temp_dir: Some(P.join("missing"))`；
    命令 `true`；`exit_code == 0`、`is_error` 为 `None`、`details.shellDiagnostics`
    length == 1 且 message 含 `shell cwd capture unavailable`；`state.current()` 不变；
    content 不含诊断文本。
12. `output_cap_does_not_change_exit_code`：definition 用
    `wrap_tool_definition_with_output_budget(definition, None, OutputBudgetOptions { store:
    ArtifactStore::new(temp.path(), "session") })`；命令 `printf '%060000d' 0 | tr 0 x`
    （单行 60000 字节：bash 先按 50 KiB 字节截断，details 因此成为对象；截断后约 51200
    字符再超 30000 的输出预算，触发 spill）；断言 content 含 `<persisted-output>`、
    `details.artifact` 存在、`structured_content.exit_code == 0`、content 不含
    `kiana-cwd`。

#### `crates/kiana-session/tests/shell_cwd_state.rs`（1 个）

`session_cwd_follows_shell`：`LocalSet` + `create_harness(HarnessOptions { settings:
Some(settings_from_json(json!({"shell": {"persistCwd": true, "snapshot": {"enabled":
false}}})), initial_active_tool_names: Some(vec!["bash".into()]), ..Default })`；
`set_permission_mode(PermissionMode::BypassPermissions)`；
初值 `harness.session.session_cwd() == harness.temp_dir.path().to_string_lossy()`；
执行 `mkdir -p sub && cd sub && pwd` 后 `session_cwd()` 等于 canonical `P/sub`；再执行
`pwd` 输出 canonical `P/sub`；结束 `harness.session.dispose()`。

#### `crates/kiana-permissions/tests/cwd_roots.rs`（1 个）

`cwd_does_not_widen_roots`：`tempdir` 内建 `workspace` 与 `outside` 两个目录；
`ShellCwdState::new(&workspace)`，`state.set(&outside)`；
`PermissionEngine::new(...)` 的 workspace 模式与 roots 只含 `workspace`；记录
`engine.policy().workspace_roots.clone()`；`PermissionRequest::from_tool_call("write",
json!({"path": "x.txt", "content": "x"}), state.current())` 的判定不是 `Allow`（Ask/Deny
均可），事后 `engine.policy().workspace_roots` 与之前相等。

### D8 文案与序列化契约

- 消息（content，英文）：`Shell cwd was reset to {path}`。
- 诊断（details.shellDiagnostics，英文）：`shell cwd capture unavailable: {dir} is not a
  directory`。
- 不新增落盘 JSON；details 仍走现有 `details_value`（serde_json），本切片只复用
  `BashToolDetails`/`ShellToolDiagnostic`。
- 新增注释/文档全部中文；用户可见提示文案保持英文（本切片没有 TUI/CLI 文案）。

### D9 已知限制（写进报告）

- 沙箱会话的 `/tmp` 是 tmpfs，宿主侧采集文件读不回：每条命令会得到一次
  `shell cwd capture unavailable` 诊断。plan:484-485 明确该组合留 WP08/WP20；沙箱默认
  关闭时 WP05 全部可验收。本切片保持 `std::env::temp_dir()` 默认。
- 用户命令显式 `exit N` 会跳过采集尾巴：cwd 不更新，无诊断（与 CC 一致）。
- 用户 rc 开启 `set -e` 时尾巴可能失效：已知限制。
- `execute_bash`（SDK API）不经过 `BashToolOptions`，其执行不会更新 state；仅内建
  bash 工具会捕获。
- 超时/取消/Err 路径不读回采集文件，state 不变。
- PowerShell 未接持久 cwd。

## 触点表

| 文件 | 改动 |
|---|---|
| `crates/kiana-core/src/shell.rs` | 新增 `ShellCwdState`；`Path` 导入改 `{Path, PathBuf}` |
| `crates/kiana-tools/src/bash.rs` | 3 个新字段（Options 结构/Default/Debug、ShellExecute、定义字面量）；`append_cwd_capture`、`CwdCapture`、`CWD_CAPTURE_SEQUENCE`；阶段 1/4b 接线 |
| `crates/kiana-tools/src/powershell.rs` | 完整 `BashToolOptions` 字面量补 3 字段 |
| `crates/kiana-session/src/agent_session/mod.rs` | 导入 + `Core.shell_cwd` |
| `crates/kiana-session/src/agent_session/core_init.rs` | 初始化 state；`session_cwd()` 读 state |
| `crates/kiana-session/src/agent_session/accessors.rs` | public `session_cwd()` |
| `crates/kiana-session/src/agent_session/builtin_tools.rs` | bash 选项注入 + `bash_cwd_roots()` |
| `crates/kiana-tools/tests/shell_persist_cwd.rs`（新） | 12 个用例 |
| `crates/kiana-session/tests/shell_cwd_state.rs`（新） | 1 个用例 |
| `crates/kiana-permissions/tests/cwd_roots.rs`（新） | 1 个用例 |
| `docs/plans/slices/WP05-S4a_result.md`（新） | 验收报告 |

## 本切片不做

- S4b：`RunnerCore`/`ExtensionRunner::cwd()` 动态 cwd、内建 read/ls 跨工具跟随、
  `builtin_tools_follow_shell_cwd` 用例、AC10 跨工具部分。**S4b 必须在
  `RunnerCore::cwd()` 返回 `shell_cwd.current()` 之前做失效/越界重置**（或等价处理），
  否则已删除目录会让内建工具路径报 `Working directory does not exist`；本切片的测试
  已覆盖 `bash` 内的这条规则，S4b 直接复用。
- footer/状态栏展示当前 cwd。
- S5 `shell.maxOutputChars`（AC13）、S6/S7 后台并发与保留期、S8。
- 沙箱与采集目录的组合（WP08/WP20）。
- `execute_bash` 的 cwd 捕获、PowerShell 持久 cwd、子代理 scoped 下的持久化。

## 硬性约束

1. 不得执行 `git commit`、`git push`、`git stash`、`git reset`、`git checkout` 等任何
   改写仓库状态或历史的操作；改动留在工作区。
2. 不升级、不新增任何依赖；`Cargo.lock` 必须零变化（不出现 `Cargo.lock` diff）。
3. 禁止用 `cargo fmt` 修改文件，只能 `cargo fmt --check`。改动前基线：
   `kiana-session` 54 处/18 文件（既有 `file_read_cache` 导入等问题；
   `builtin_tools.rs`/`core_init.rs`/`mod.rs` 不在其中，必须零新增）；
   `kiana-core` 3 处（`file_lock.rs`、`lib.rs`，均为既有）；`kiana-tools` 零输出。
   `kiana-permissions` 以你改动前实测为准；本切片新增的 3 个测试文件必须 rustfmt-clean。
4. 不得删除既有用例、不得新增 `#[ignore]`、不得放宽既有断言。
5. 测试不得在 `ENV_LOCK`（或 `search_shell_test_support::ENV_LOCK`）之外修改进程环境
   变量。
6. 不新增落盘 JSON；本次没有新的磁盘/协议序列化格式（details 仍走现有
   `BashToolDetails`）。
7. 保持单线程 `LocalSet` 语义；不得引入新线程/后台任务；取消仍用 `CancellationToken`。
8. 只改「触点表」列出的文件；发现必须触及其它文件时，先在报告里说明理由，不要静默扩大
   范围。
9. 不修改 `reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`、`docs/implementation/`、
   `schemas/`；`docs/plans/` 只写 `WP05-S4a_result.md`。
10. 新增注释/文档全部中文；错误消息与用户可见工具文案保持英文。
11. 测试必须真实执行 shell（不要 mock `BashOperations` 声称验证 `pwd -P`），唯一例外是
    `persist_cwd_disabled_has_no_footer` 用 `RecordingOps` 记录命令串（仍委托真实执行）。
12. `cargo check --tests` 中的 `--tests` 只能出现一次；clippy/fmt 的退出码要重定向到文件
    后单独 `echo $?`。

## 构建与自检

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target

# 编译
cargo check -p kiana-core -p kiana-tools -p kiana-session -p kiana-permissions --tests

# 新增验收（三组）
cargo nextest run -p kiana-tools --test shell_persist_cwd
cargo nextest run -p kiana-session --test shell_cwd_state
cargo nextest run -p kiana-permissions --test cwd_roots

# 回归
cargo nextest run -p kiana-tools --lib
cargo nextest run -p kiana-tools --test bash --test bash_executor --test powershell \
  --test bash_sandbox --test sandbox_outcomes --test execution_policy_gate \
  --test shell_timeout --test shell_login --test shell_snapshot --test output_budget
cargo nextest run -p kiana-core --lib
cargo nextest run -p kiana-session --lib builtin_tools
cargo nextest run -p kiana-session --test agent_session_bash_persistence \
  --test agent_session_dynamic_tools

# 格式（只校验）
cargo fmt --check -p kiana-core > /tmp/WP05-S4a-fmt-core.txt 2>&1; echo $?
cargo fmt --check -p kiana-tools > /tmp/WP05-S4a-fmt-tools.txt 2>&1; echo $?
cargo fmt --check -p kiana-session > /tmp/WP05-S4a-fmt-session.txt 2>&1; echo $?
cargo fmt --check -p kiana-permissions > /tmp/WP05-S4a-fmt-permissions.txt 2>&1; echo $?

# clippy
cargo clippy -p kiana-core -p kiana-tools -p kiana-session -p kiana-permissions \
  --all-targets > /tmp/WP05-S4a-clippy.txt 2>&1; echo $?

# 工作区
git diff --stat
git status --short
git diff -- Cargo.lock
```

已知环境限制：本机 bubblewrap 在 `--unshare-net` 时可能拒绝创建 `NETLINK_ROUTE`
socket，导致沙箱相关用例失败；若失败，先确认改动前基线也复现（同一命令在本切片改动前
的二进制上失败），并在报告中注明，不得修改用例绕过。

## 完成定义

- [ ] `crates/kiana-tools/tests/shell_persist_cwd.rs` 12 个用例全部通过，名称逐字为：
      `cwd_captured_and_reused_as_spawn_cwd`、`failed_command_still_captures_cwd`、
      `stdin_transport_captures_cwd`、`relative_paths_follow_persisted_cwd`、
      `outside_cwd_resets_with_message`、`inside_cwd_does_not_reset`、
      `deleted_cwd_resets_without_error`、`persist_cwd_disabled_has_no_footer`、
      `exit_code_preserved_with_capture`、`stdout_stderr_order_preserved`、
      `capture_failure_is_nonfatal`、`output_cap_does_not_change_exit_code`。
- [ ] `crates/kiana-session/tests/shell_cwd_state.rs` 的 `session_cwd_follows_shell` 通过。
- [ ] `crates/kiana-permissions/tests/cwd_roots.rs` 的 `cwd_does_not_widen_roots` 通过。
- [ ] `BashToolOptions` 三处（结构/Default/Debug）与 `ShellExecute`、定义字面量、
      `powershell.rs` 完整字面量均已同步，工作区可编译。
- [ ] 回归命令全部通过（既有沙箱环境失败需给出改动前基线同因复现证据）。
- [ ] `Cargo.lock`、各 `Cargo.toml` 零差异；`cargo fmt --check` 与基线一致；
      clippy `--all-targets` 退出码 0 或只有既存警告（逐条列出并注明既存）。
- [ ] 未删除用例、未新增 `#[ignore]`、未放宽断言；新增注释/文档为中文。
- [ ] `docs/plans/slices/WP05-S4a_result.md` 报告包含六节：
      1. 改动文件与每个文件的行为变化；
      2. 三组新增验收的原始命令与结果（用例名逐条列出）；
      3. 回归的原始命令与结果；
      4. 与任务书的偏差（逐条理由；至少覆盖：`pwd` 收尾用 `command pwd -P`、
         失败退出码不做采集后越界判定、`session_cwd()` 无 state 回落不可达、
         `stdout_stderr_order_preserved` 若改用 `exec 2>&1` 的原因）；
      5. 未做/偏离（如有，逐条理由）；
      6. `git status --short` 与 `git diff --stat` 原始输出。
