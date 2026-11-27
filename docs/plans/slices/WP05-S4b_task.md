# WP05-S4b（`RunnerCore` 动态 cwd：内建工具跨工具跟随）

【上一切片已提交（a2aa797146d68011d31b826241aaa704b82e7890）：docs(plans): update progress after WP05-S4a】

## 目标

实现 `plan/WP05-shell-runtime.md` 的 AC10 跨工具部分与切片规格
`plan/WP05-shell-runtime.md:428-444`。S4a 已交付 `ShellCwdState`、bash 内的持久
cwd 与 `session_cwd()`；本切片让**内建工具**（read/ls/write/edit 等）在每次执行时
按同一份状态解析 cwd，使 `cd` 之后的内建工具跟随。

核心链路（已核实）：`tool_registry.rs:176,196` 用 `wrap_registered_tools` 包装每件
工具；`wrapper.rs:84-97` 的 execute 闭包在**每次执行**调用
`runner.create_tool_context(...)`；`runner/mod.rs:779-801` 新建 `ExtensionContext`，
其 cwd 来自 `RunnerHost::cwd()`（`runner/mod.rs:857-859`）→ `RunnerCore::cwd()`
（`runner/mod.rs:544-546`）。因此只需让 `RunnerCore::cwd()` 动态读取会话状态，不必改
`BashOperations`，也不必给每件工具加 `ToolCwd`。

### AC10（跨工具部分，逐字要点）

- `mkdir -p sub && cd sub && pwd` 之后：
  - `session.session_cwd()` 精确等于 canonical `P/sub`（S4a 已验证）；
  - 内建 `read` 以相对路径 `f.txt` 读取成功，内容来自 `P/sub/f.txt`；
  - 内建 `ls` 不带参数（`{}`）列出 `P/sub` 的条目，而不是 `P` 的条目。
- 跟随只靠 cwd 状态，不放宽权限根（`cwd_does_not_widen_roots` 已在 S4a 覆盖）。
- 长驻扩展脚本已持有的 `ctx.cwd` 保持冻结，不在本切片范围（见「本切片不做」）。

## 设计要点（必须落实）

### D1 `ShellCwdBinding`：状态 + 允许根

`RunnerCore` 新增私有结构：

```rust
#[derive(Clone)]
struct ShellCwdBinding {
    state: Arc<ShellCwdState>,
    roots: Vec<PathBuf>,
}
```

以及字段 `shell_cwd: Mutex<Option<ShellCwdBinding>>`，`RunnerCore::new` 中初始化为
`Mutex::new(None)`。**不改变 `RunnerCore::new` 的签名**：`kiana-extensions` 的测试直接
构造 runner，新增方法即可，不引入新参数。

`roots` 由会话层 `Core::bash_cwd_roots()`（`builtin_tools.rs:38-47`）提供，与权限层与
bash 工具使用**同一份**根列表。绑定必须能在 `RunnerCore` 内独立判定越界，不能依赖调用
方传入已解析好的 cwd。

### D2 `cwd()` 的优先级与「非变更回落」

```rust
fn cwd(&self) -> PathBuf {
    if let Some(cwd) = scoped_cwd() {
        return cwd;
    }
    let binding = lock(&self.shell_cwd).clone();
    match binding {
        Some(binding) => binding.state.current_or_initial(&binding.roots),
        None => self.cwd.clone(),
    }
}
```

三条硬要求：

1. **最高优先仍是 `scoped_cwd()`**（子代理隔离工作区）。权限层
   `tool_permission_request` 已优先用 `current_cwd_override()`，两边一致。
2. **getter 不得调用 `current_or_reset` / `reset_if_outside` 等会写 state 的方法**。
   原因：bash 工具执行时，wrapper 先创建 ctx（`cwd()` 被调用），随后 bash 阶段 1 才做
   `current_or_reset` 并决定是否追加 `Shell cwd was reset to P`。若 getter 先静默重置，
   bash 看到的就是合法 cwd，AC11 的复位消息永远不会出现，用户失去提示。
3. **必须带 roots 做越界判定（`current_or_initial(&binding.roots)`），不能只查目录
   存在性（等价于 `current_or_initial(&[])`，即 `cwd_is_valid` 的 roots 为空分支）**。
   原因：S4a 规定失败命令仍写回 state，`cd /tmp && false` 会把 state 留在允许根之外；
   若按「存在即用」，`read`/`ls` 会在 `/tmp` 执行，而权限层（`bash_cwd_for_spawn()`）
   用 `P` 解析请求——`ls {}` 没有任何路径参数，权限层无从拦截，构成越权列目录。
   `current_or_initial` 在越界/失效时**只返回** initial、不改 state（S4a 注释：
   「重置和提示留给工具执行入口」）；下一次 bash 仍会 `current_or_reset` 并给出复位
   消息，两者不冲突。

`ShellCwdBinding` 先克隆出锁（`Arc` + `Vec<PathBuf>` 克隆），再调用
`current_or_initial`：`is_dir()`/`canonicalize()` 是文件系统调用，不在锁内做。

### D3 `ExtensionRunner::set_shell_cwd` / `clear_shell_cwd`

在 `impl ExtensionRunner` 中（`set_ui_context` 附近）新增：

```rust
pub fn set_shell_cwd(&self, state: Arc<ShellCwdState>, roots: Vec<PathBuf>);
pub fn clear_shell_cwd(&self);
```

- 只写 `self.core.shell_cwd`；绑定由 `Arc<RunnerCore>` 共享，`from_parts` 构造的临时
  runner 自动继承，不需要重复注入。
- `clear_shell_cwd` 服务于 `shell.persistCwd=false`：runner 必须与
  `Core::bash_cwd_for_spawn()` 的规则一致（关闭持久化时一律使用构造期 cwd），否则
  热重载关掉 persistCwd 后，runner 仍可能读到旧 state 值，权限与执行再次分叉。

### D4 注入与刷新：`Core::refresh_runner_shell_cwd()`

`builtin_tools.rs` 新增：

```rust
pub(super) fn refresh_runner_shell_cwd(&self) {
    let Some(runner) = lock(&self.extension_runner).clone() else {
        return;
    };
    if self.settings_manager.get_shell_settings().persist_cwd {
        runner.set_shell_cwd(Arc::clone(&self.shell_cwd), self.bash_cwd_roots());
    } else {
        runner.clear_shell_cwd();
    }
}
```

- **先克隆出 runner，再取 `bash_cwd_roots()` 与写绑定**：不得在持有
  `extension_runner` 锁时去锁 `permissions` / `additional_writable_roots`（另一条
  路径的锁序相反，会死锁）。克隆 `Arc` 后锁已释放。
- 调用点一：`refresh_execution_policy_and_tools()`（`builtin_tools.rs:32-35`）在
  `refresh_execution_policy()` 之后调用它。权限模式、`addDirs`、
  `set_permission_rules` 都会走这里，roots 变化必须同步给 runner；将来 WP03 的
  shell 设置热重载也复用同一入口。
- 调用点二：`session_init.rs`：runner 存入 `extension_runner` /
  `extension_runner_ref`（`session_init.rs:162-166`）之后调用
  `self.core.refresh_runner_shell_cwd()`。`build_runtime` 在 reload 时重建 runner，
  这一处保证新 runner 重新绑定。

### D5 权限层对齐（安全关键）

现状（`tool_policy.rs`）：只有 `bash` 的权限请求用持久 cwd，其余内建工具一律用启动
目录 `self.cwd`。内建工具的执行 cwd 已变为动态，权限必须用**同一个**解析结果，否则
出现「权限按 P 判定、执行在 P/sub」或反之的裂隙。

1. `tool_permission_request`（`tool_policy.rs:203-212`）改为：

   ```rust
   let cwd = if builtin {
       kiana_extensions::current_cwd_override().unwrap_or_else(|| self.bash_cwd_for_spawn())
   } else {
       PathBuf::from(&self.cwd)
   };
   ```

   `bash_cwd_for_spawn()`（`builtin_tools.rs:50-56`）已经实现与 runner 完全相同的
   规则：`persistCwd` 开 → `current_or_initial(bash_cwd_roots())`，关 → `P`。非内建
   （宿主 override / 扩展工具）保持启动目录。`current_cwd_override()` 只在子代理
   scoped 派发中为 `Some`（安装点见 `tool_bridge.rs`、`background/tool.rs`、
   `loader/mod.rs`），不改变现有子代理语义。

2. `tool_permission_refusal`（扩展**直接**执行工具的路径，`tool_policy.rs:235-252`）：
   合并启动目录路径的条件从
   `request.builtin && tool_name == "bash" && request.cwd != startup` 放宽为
   `request.builtin && request.cwd != startup`。原因：扩展直调无法区分会话内建工具与
   扩展自行构造的同名工具；只要解析 cwd 偏离启动目录，就必须同时保留启动目录的路径
   检查（fail-closed）。注释同步更新。

3. `record_tool_effects`（`tool_policy.rs:67-89`）：`workdir` 从
   `Path::new(&self.cwd)` 改为 `self.bash_cwd_for_spawn()`（先按值保存 `PathBuf`，
   记录时传 `&workdir`）。文件工具的 ledger 记录必须与执行 cwd 一致，否则相对写入
   会被记到错误根。

4. `checkpoint_before_mutating_tool`（`tool_policy.rs:54-64`）**保持 `self.cwd`
   不动**：checkpoint 是会话级快照点，语义上以启动目录为根；`addDirs` 外部目录本就是
   既有局限，报告注明即可，不在本切片扩大。

### D6 行为边界

- runner 的**运行时新建上下文**（工具执行、事件派发）都会读到动态 cwd；已物化的长驻
  JS `ctx` 对象（`context.rs:410,527-530` 在构造时捕获）保持旧值——这正是 plan 的
  「明确不跟随」，属 WP15。
- `RunnerCore::Debug` 仍打印构造期 `cwd`（作为基准目录），不改输出格式。
- 不新增线程、不新增后台任务；`ShellCwdState` 已是 `Send + Sync`，跨线程读取沿用
  同步互斥锁（`lock` 帮助函数）。

## 背景与现状（基线 `a2aa797`）

### `crates/kiana-extensions/src/runner/mod.rs`

- `use kiana_core::...` 在 `:211-212`（`diagnostics` / `event_bus`）；新增
  `use kiana_core::shell::ShellCwdState;` 即可。
- `RunnerCore`（`:449-473`）：字段 `runtime` / `cwd: PathBuf` / `session_manager` /
  `model_registry` / 若干 `Mutex` / `AtomicU64`。手写 `Debug`（`:475-483`）。
- `RunnerCore::new`（`:505-533`）逐字段初始化。
- `RunnerCore::cwd`（`:539-546`）现状：

  ```rust
  fn cwd(&self) -> PathBuf {
      scoped_cwd().unwrap_or_else(|| self.cwd.clone())
  }
  ```

- `RunnerHost::cwd`（`:857-859`）调用 `self.core.cwd()`；`RunnerHost::create_tool_context`
  （`:779-801`）每次执行新建 `ExtensionContext`，因此 cwd 在**执行时**解析。
- `ExtensionRunner`（`:1200` 起），`new`（`:1239`），`from_parts` 共享同一个
  `Arc<RunnerCore>`；`set_ui_context`（`:1582`）、`set_flag_value`（`:1666`）可作
  方法位置参考。
- `crates/kiana-extensions/Cargo.toml:24` 已有 `kiana-core = { workspace = true }`，
  无需改依赖。

### `crates/kiana-core/src/shell.rs`

- `ShellCwdState`（`:104-183`）：`new` / `initial` / `current` / `set` /
  `set_or_reset` / `reset_if_outside` / `current_or_reset` / `current_or_initial`。
  - `current_or_initial(&self, roots: &[PathBuf]) -> PathBuf`（`:168-175`）是只读回落：
    失效/越界时返回 `initial()`，**不写 state**；注释明确「重置和提示留给工具执行
    入口」。
  - `cwd_is_valid`（`:188-195`）：`physical.is_dir() && (roots.is_empty() ||
    roots.any(|root| physical.starts_with(physical_cwd(root))))`；roots 会被
    canonicalize。
  - 毒锁恢复：`lock_current`（`:177-182`）。
- S4a 的 `shell_persist_cwd` 用例与 `session_cwd_follows_shell` 已覆盖 bash 内语义，
  本切片直接复用其规则，不重复验证。

### `crates/kiana-session/src/agent_session/`

- `mod.rs:458` `pub(super) shell_cwd: Arc<ShellCwdState>`；`core_init.rs:305`
  `Arc::new(ShellCwdState::new(cwd.as_str()))`；`mod.rs:471`
  `extension_runner: Mutex<Option<Arc<ExtensionRunner>>>`。
- `builtin_tools.rs`：
  - `refresh_execution_policy_and_tools`（`:32-35`）：`refresh_execution_policy()` →
    `rebuild_builtin_tool_definitions()`。
  - `bash_cwd_roots`（`:38-47`）：`P` + `additional_writable_roots` + 权限引擎
    `policy().workspace_roots`，sort/dedup。
  - `bash_cwd_for_spawn`（`:50-56`）：`persist_cwd` 开 →
    `shell_cwd.current_or_initial(&bash_cwd_roots())`；关 → `PathBuf::from(&self.cwd)`。
- `session_init.rs`：`build_runtime`（`:100` 起）在 `:150-157` 创建
  `ExtensionRunner::new(...)`；`:162-166` 存入 `extension_runner` 与
  `extension_runner_ref`；随后安装扩展直调权限回调、`bind_extension_core`、
  `apply_extension_bindings`、`refresh_tool_registry`。reload 也走 `build_runtime`。
- `tool_policy.rs`：
  - `checkpoint_before_mutating_tool`（`:54-64`）用 `Path::new(&self.cwd)`。
  - `record_tool_effects`（`:67-89`）workdir 用 `Path::new(&self.cwd)`。
  - `tool_permission_request`（`:203-212`）仅 `builtin && tool_name == "bash"` 用
    `current_cwd_override().unwrap_or_else(|| self.bash_cwd_for_spawn())`，其余用
    `PathBuf::from(&self.cwd)`。
  - `tool_permission_refusal`（`:235-252`）在 `request.builtin && tool_name == "bash"
    && request.cwd != startup` 时合并启动目录的 `paths` / `read_paths`。
  - `safety_floor_refusal` 使用 `bash_cwd_roots()`，无需改动。
- `bash_api.rs`（SDK `execute_bash` / `bash_permission_refusal`）S4a 已接线，无需改动。

### 权限请求的路径来源（为什么 `ls {}` 是安全关键）

`crates/kiana-permissions/src/request.rs` 的 `from_tool_call_with`（`:106` 起）对
Read/Write 用 `path_argument(args, &cwd)`；对 Execute（bash）解析命令 token 到
`paths` / `read_paths`。`ls` 的参数没有路径字段，**空参数时请求里没有任何路径**，
权限层只能依赖 `request.cwd` 本身。这决定了：

- 执行 cwd 与权限 cwd 必须是同一个回落结果（D5.1）；
- runner 的回落必须做 roots 判定而不是仅存在性（D2.3），否则失败的 `cd` 之后可以借
  `ls {}` 列出根外目录。

### `crates/kiana-session/tests/shell_cwd_state.rs`（现 111 行）

已有 `run_bash`（直调 `AgentTool::execute`，断言 `is_error == None`、取唯一文本块、
trim 尾随换行）、`session_cwd_follows_shell`（persistCwd + Bypass + bash 直调 +
`with_cwd_override` 子代理 + 权限规则）。本切片在文件末尾追加两个用例，不动既有用例。

### 依赖事实

`kiana-session` 测试可直接 `use kiana_core::shell::shell_quote;`（普通依赖）。
`kiana-extensions` 已有 `kiana-core` 依赖。`Cargo.lock` 必须零变化。

## 测试（`crates/kiana-session/tests/shell_cwd_state.rs`，新增 2 个）

新增一个测试辅助（放在 `run_bash` 旁，无需改 `run_bash`）：

```rust
async fn run_tool_text(
    tool: &AgentTool,
    tool_call_id: &str,
    args: serde_json::Value,
) -> (bool, String) {
    let result = tool
        .execute
        .execute(tool_call_id, args, None, None)
        .await
        .expect("run tool");
    let [UserContentBlock::Text(output)] = result.content.as_slice() else {
        panic!("Expected text output, got {:?}", result.content);
    };
    (result.is_error == Some(true), output.text.clone())
}
```

两个用例的共同准备：`create_harness(HarnessOptions { settings:
Some(settings_from_json(json!({"shell": {"persistCwd": true, "snapshot": {"enabled":
false}}})), initial_active_tool_names: Some(vec!["bash".into(), "read".into(),
"ls".into()]), ..Default::default() })`；`session.set_permission_mode(
PermissionMode::BypassPermissions)`；`P = harness.temp_dir.path()`；从
`session.state().tools` 取 `bash` / `read` / `ls`（不存在则 `expect` 失败）。
结束时 `session.dispose()`。

### 1. `builtin_tools_follow_shell_cwd`

1. 写 `P/root-only.txt`（内容 `root only`）、`P/sub/f.txt`（内容 `inside sub`）。
2. `run_bash(&bash, "change-cwd", "mkdir -p sub && cd sub && pwd")`：输出等于
   `P/sub` 的 canonical 字符串；`session.session_cwd()` 与之精确相等。
3. `run_tool_text(&read, "read-relative", json!({"path": "f.txt"}))`：`is_error ==
   false`、文本含 `inside sub`。
4. `run_tool_text(&ls, "ls-cwd", json!({}))`：`is_error == false`、文本含
   `f.txt`、不含 `root-only.txt`。

### 2. `builtin_tools_fall_back_when_shell_cwd_is_outside`

这个用例守住 D2 的两条设计约束：读取不得静默重置、越界时回落 initial 而不是根外目录。

1. `let outside = tempfile::tempdir().unwrap();`，写 `outside/marker-outside.txt`。
2. `run_bash(&bash, "enter-sub", "mkdir -p sub && cd sub && pwd")`（state = `P/sub`）。
3. 用绝对路径执行失败命令：
   `format!("cd {} && false", shell_quote(&outside.path().to_string_lossy()))`，通过
   `run_tool_text(&bash, "leave-roots", json!({"command": command}))`；断言
   `is_error == true`（S4a 规定失败命令仍写回 state）。
4. 读取不得静默重置：
   `assert_eq!(session.session_cwd(), outside.path().canonicalize().unwrap()
   .to_string_lossy())`。
5. `run_tool_text(&read, "read-fallback", json!({"path": "root-only.txt"}))`：
   `is_error == false`、文本含 `root only`（回落 initial `P`）。
6. `run_tool_text(&ls, "ls-fallback", json!({}))`：`is_error == false`、文本含
   `root-only.txt`、不含 `marker-outside.txt`（不得列出根外目录）。
7. `run_tool_text(&bash, "reset-after-outside", json!({"command": "pwd"}))`：
   `is_error == false`；文本含 `format!("Shell cwd was reset to {}", P.display())`
   （消息里是初始目录原样值）；去掉尾随换行后的首行等于 canonical `P`；
   `session.session_cwd()` 等于 `P.to_string_lossy()`（复位由 bash 完成）。

若第 7 步因输出格式（空行数量）与预期不同而失败，只允许调整断言到「含复位消息 +
首行等于 P」，不得放宽「必须出现复位消息」。

## 与 plan 的已知偏差（实现后写进报告）

1. plan 写的是 `shell_cwd: Mutex<Option<Arc<ShellCwdState>>>`；本切片改为
   `Mutex<Option<ShellCwdBinding>>`，多带 `roots`。理由见 D2.3（安全）。
2. plan 的 `set_shell_cwd(&self, Arc<ShellCwdState>)` 增加 `roots` 参数，并新增
   `clear_shell_cwd`。理由见 D2.3 与 D3。
3. plan 只说在 `session_init.rs` 注入；本切片增加统一的
   `Core::refresh_runner_shell_cwd()`，同时在 `refresh_execution_policy_and_tools`
   刷新（roots/模式/addDirs 变化后不失同步）。理由见 D4。
4. plan 未提权限层；本切片把全部内建工具的权限 cwd 对齐到同一回落，并放宽扩展直调
   的启动目录合并条件。理由见 D5（`ls {}` 无路径参数）。
5. `record_tool_effects` 的 workdir 改为动态（D5.3）；checkpoint 保持启动目录（D5.4）。

## 触点表

| 文件 | 改动 |
|---|---|
| `crates/kiana-extensions/src/runner/mod.rs` | 引入 `ShellCwdState`；`ShellCwdBinding`；`RunnerCore.shell_cwd` 字段/初始化/`cwd()`；`ExtensionRunner::set_shell_cwd` / `clear_shell_cwd` |
| `crates/kiana-session/src/agent_session/builtin_tools.rs` | 新增 `refresh_runner_shell_cwd()`；`refresh_execution_policy_and_tools` 调用它 |
| `crates/kiana-session/src/agent_session/session_init.rs` | runner 存表后调用 `self.core.refresh_runner_shell_cwd()` |
| `crates/kiana-session/src/agent_session/tool_policy.rs` | `tool_permission_request` 内建工具统一用 `bash_cwd_for_spawn()`；`tool_permission_refusal` 合并条件放宽；`record_tool_effects` workdir 动态化；注释更新 |
| `crates/kiana-session/tests/shell_cwd_state.rs` | `run_tool_text` 辅助 + 2 个用例 |
| `docs/plans/slices/WP05-S4b_result.md`（新） | 验收报告 |

## 本切片不做

- 长驻扩展脚本已持有的 `ctx.cwd` 刷新（WP15：改扩展宿主契约）。
- footer/状态栏展示当前 cwd。
- S5 `shell.maxOutputChars`、S6/S7 后台并发与保留期、S8。
- `execute_bash`（SDK）的 cwd 捕获、PowerShell 持久 cwd、子代理 scoped 下的持久化
  （S4a 遗留限制）。
- checkpoint 的 `addDirs` 外部目录局限（既有行为，报告中注明）。
- 不新增任何磁盘/协议 JSON 格式。

## 硬性约束

1. 不得执行 `git commit`、`git push`、`git stash`、`git reset`、`git checkout` 等任何
   改写仓库状态或历史的操作；改动留在工作区。
2. 不升级、不新增任何依赖；`Cargo.lock` 必须零变化（不出现 `Cargo.lock` diff）。
3. 禁止用 `cargo fmt` 修改文件，只能 `cargo fmt --check`。改动前基线（本机实测）：
   `kiana-extensions` 1 处（`src/index.rs`，既有）；`kiana-session` 54 处/18 文件
   （既有）；**本切片触点文件 `crates/kiana-extensions/src/runner/mod.rs`、
   `crates/kiana-session/src/agent_session/{builtin_tools,session_init,tool_policy}.rs`、
   `crates/kiana-session/tests/shell_cwd_state.rs` 不在基线内，必须零新增**。
4. 不得删除既有用例、不得新增 `#[ignore]`、不得放宽既有断言。
5. 测试不得在 `ENV_LOCK`（或 `search_shell_test_support::ENV_LOCK`）之外修改进程环境
   变量。
6. 不新增落盘 JSON；本次没有新的磁盘/协议序列化格式（`ShellCwdState` 只在内存）。
7. 保持单线程 `LocalSet` 语义；不得引入新线程/后台任务；取消仍用 `CancellationToken`。
8. 只改「触点表」列出的文件；发现必须触及其它文件时，先在报告里说明理由，不要静默扩大
   范围。
9. 不修改 `reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`、`docs/implementation/`、
   `schemas/`；`docs/plans/` 只写 `WP05-S4b_result.md`。
10. 新增注释/文档全部中文；错误消息与用户可见工具文案保持英文。
11. 测试必须真实执行 shell（不要 mock `BashOperations`）；两个新用例通过
    `session.state().tools` 拿到包装后的内建工具直调，与既有
    `session_cwd_follows_shell` 同一风格。
12. `cargo check --tests` 中的 `--tests` 只能出现一次；clippy/fmt 的退出码要重定向到文件
    后单独 `echo $?`。

## 构建与自检

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target

# 编译
cargo check -p kiana-extensions -p kiana-session --tests

# 新增验收
cargo nextest run -p kiana-session --test shell_cwd_state

# 回归
cargo nextest run -p kiana-session --lib builtin_tools
cargo nextest run -p kiana-session --lib permission
cargo nextest run -p kiana-session --test agent_session_bash_persistence \
  --test agent_session_dynamic_tools --test agent_session_tool_orchestration \
  --test base_tools_override_authz --test cross_crate_wiring --test subagent_nested_authz
cargo nextest run -p kiana-extensions --lib

# 格式（只校验）
cargo fmt --check -p kiana-extensions > /tmp/WP05-S4b-fmt-extensions.txt 2>&1; echo $?
cargo fmt --check -p kiana-session > /tmp/WP05-S4b-fmt-session.txt 2>&1; echo $?
# 统计与基线对比（extensions 应仍为 1 处且只有 src/index.rs；session 应仍为 54 处/18 文件）
grep -c '^Diff in ' /tmp/WP05-S4b-fmt-extensions.txt
sed -E 's/^Diff in (.+):[0-9]+:$/\1/' /tmp/WP05-S4b-fmt-session.txt | sort -u

# clippy
cargo clippy -p kiana-extensions -p kiana-session --all-targets \
  > /tmp/WP05-S4b-clippy.txt 2>&1; echo $?

# 工作区
git diff --stat
git status --short
git diff -- Cargo.lock
```

已知环境限制：本机偶尔出现网络/沙箱环境导致的无关失败；若出现，先确认与改动无关并在
报告中注明，不得修改用例绕过。

## 完成定义

- [ ] `crates/kiana-session/tests/shell_cwd_state.rs` 三个用例全部通过，名称逐字为：
      `session_cwd_follows_shell`（既有，不得改动其断言）、
      `builtin_tools_follow_shell_cwd`、`builtin_tools_fall_back_when_shell_cwd_is_outside`。
- [ ] `RunnerCore::cwd()` 优先级为 scoped → 绑定 → 构造期 cwd；getter 不写
      `ShellCwdState`；越界/失效回落 `current_or_initial(&roots)`。
- [ ] `ExtensionRunner::set_shell_cwd` / `clear_shell_cwd` 存在且只写
      `RunnerCore.shell_cwd`；`RunnerCore::new` 签名未变。
- [ ] `Core::refresh_runner_shell_cwd()` 在 `refresh_execution_policy_and_tools()` 与
      `build_runtime` 存表后各调用一次，且先克隆 runner 出锁再取
      `bash_cwd_roots()`。
- [ ] `tool_permission_request` 的全部内建工具与 `record_tool_effects` 使用
      `bash_cwd_for_spawn()`（scoped 覆盖优先）；`tool_permission_refusal` 的启动目录
      合并条件已放宽为 `request.builtin && request.cwd != startup`；
      `checkpoint_before_mutating_tool` 保持 `self.cwd`。
- [ ] 回归命令全部通过；`kiana-extensions --lib` 通过。
- [ ] `Cargo.lock`、各 `Cargo.toml` 零差异；`cargo fmt --check` 与基线一致（触点文件
      零新增）；clippy `--all-targets` 退出码 0 或只有既存警告（逐条列出并注明既存）。
- [ ] 未删除用例、未新增 `#[ignore]`、未放宽断言；新增注释/文档为中文。
- [ ] `docs/plans/slices/WP05-S4b_result.md` 报告包含六节：
      1. 改动文件与每个文件的行为变化；
      2. 新增验收的原始命令与结果（三个用例逐条列出）；
      3. 回归的原始命令与结果；
      4. 与任务书的偏差（逐条理由；**至少覆盖任务书「与 plan 的已知偏差」5 条**：
         `ShellCwdBinding` 多带 roots、`set_shell_cwd` 增加 roots 与
         `clear_shell_cwd`、统一 `refresh_runner_shell_cwd`、全内建工具权限对齐与
         扩展直调条件放宽、`record_tool_effects` 动态化 + checkpoint 保持启动目录；
         以及若第 7 步断言按允许范围调整，说明调整点）；
      5. 未做/偏离（如有，逐条理由）；
      6. `git status --short` 与 `git diff --stat` 原始输出。
