# WP05-S3（login、shell 快照与诊断通道）

【上一切片已提交（8667d14）：docs(plans): update progress after WP05-S2】

## 目标

实现 `plan/WP05-shell-runtime.md` 的 AC07、AC08、AC09 三条验收项，以及切片规格
`plan/WP05-shell-runtime.md:412-419` 的全部落点：

- 新增两个**纯函数**：`kiana_core::shell::shell_argv`（login 的 argv 映射）与
  `kiana_core::shell::compose_shell_script`（脚本组装），外加单引号引用函数
  `kiana_core::shell::shell_quote`。argv 以 `-lc` **单 token** 表达 login；WSL 旧式
  stdin 传输不支持 login，原样保留 argv 并返回诊断。
- 新增模块 `kiana-tools/src/shell_snapshot.rs`：生成、缓存、失效重建、清理旧文件。
- 脚本组装顺序：login profile（由 `-l` 隐含）→ `source <snapshot>` → `commandPrefix`
  → 用户命令。`commandPrefix` 仍由 `ShellExecute` 折进命令文本，compose 不接管它。
- 快照生成失败时回退 login，并通过**诊断通道**上报；诊断只进 `details`，不进模型可见
  `content`。
- 诊断通道三处落点：`BashExecOptions.login`、`BashExecResult.diagnostics`、
  `BashToolDetails.shell_diagnostics`（序列化为 `{"type":"warning","message":...}`，
  空时省略键，旧 JSON 逐字不变）。

### AC07（逐字要点）

- (a) `ShellConfig{args:["-c"], transport:None}`、login=true → `shell_argv` 返回
  `["-lc"]`（命令由调用方作为下一个 argv 元素追加），诊断空。
- (b) login=false、快照不可用 → `["-c"]`，诊断空。
- (c) login=false、`snapshot.enabled=true`、注入必然失败的生成 runner → 有效 login 变
  true，`shell_argv` 返回 `["-lc"]`，`details.shellDiagnostics` 恰好 1 条，message 含
  `shell snapshot unavailable; falling back to login shell`；模型可见 `content` 不含该文本。
- (d) `ShellConfig{args:["-s"], transport:Some(Stdin)}`（旧 WSL）、login=true → argv 仍
  `["-s"]`，诊断恰好 1 条 `shell.login is not supported on the legacy WSL stdin transport`，
  命令正常执行。
- (e) login=true 且快照可用 → argv `["-lc", script]`（快照与 login 不互斥）；脚本内顺序
  login profile（由 `-l` 隐含）→ `source <snapshot>` → `commandPrefix` → 用户命令。
- (f) login=true、`snapshot.enabled=false` → 端到端 `shopt -q login_shell && echo LOGIN || echo NOLOGIN`
  输出 `LOGIN`；login=false 输出 `NOLOGIN`。

验证：`cargo nextest run -p kiana-core --test shell_spawn_args`（4 个 `argv_login_*`）+
`cargo nextest run -p kiana-tools --test shell_login`（3 个）；7 个用例全绿；argv 用
`Vec<String>` 精确相等；WSL 诊断 `details["shellDiagnostics"]` 长度 `== 1` 且 message 子串
命中；`content` 不含诊断文本；`LOGIN`/`NOLOGIN` 端点逐字。

### AC08（逐字要点）

- `shell.snapshot.enabled=true`、`dir=<tempdir>`、独立 `HOME=<tempdir>/home`（内含
  `.bashrc`）；首次执行 `echo hi` → `<dir>` 下恰好 1 个 `snapshot-bash-*.sh`，第一行
  `# Kiana shell snapshot`，第二行含 `version=1`；正文包含
  `source "<tempdir>/home/.bashrc" < /dev/null`、`unalias -a`、`shopt -s expand_aliases`、
  `shopt -p`、`set -o`、`declare -f`（或 `declare -F`）、`alias --`；正文**不含**
  `export -p`。
- `.bashrc` 定义 `alias kk='echo snapshot-alias'` → 生成快照后执行 `kk` 输出
  `snapshot-alias`。
- `#[cfg(unix)]` 文件 `0600`（`PermissionsExt`）、目录 `0700`。
- 注入慢速 runner（`ShellSnapshot::with_command_runner`，`#[doc(hidden)]` 测试 seam，内部
  `sleep 30`）且 `snapshot.timeoutMs=200` → 200 ms 后放弃、删除半成品（文件计数 0）、
  诊断 `shell snapshot creation timed out after 200ms`，**首个命令仍执行成功**。
- `snapshot.enabled=false` → `<dir>` 为空，命令脚本无 `source` 行。
- 同一会话连续 3 条命令 → 只有 1 个快照文件，生成 runner 调用计数 `== 1`。

验证：`cargo nextest run -p kiana-tools --test shell_snapshot`（6 个）；通过判据：6 绿；
`contains`；`PermissionsExt` + `#[cfg(unix)]`；超时用例 `elapsed < 2s`、文件计数 `== 0`、
runner 计数 `== 1`；场景 1 单独断言第二行 `version=1`。

### AC09（逐字要点）

- 快照可用 → `compose_shell_script` 脚本文本以 `source '<snapshot>' 2>/dev/null || true`
  开头；`commandPrefix` 在 `source` **之后**、用户命令之前。断言直接比较纯函数返回值，
  不经过 `BashOperations`。
- 快照文件被外部删除 → 下一条命令检测缺失 → 诊断
  `shell snapshot file missing, recreating`，重新生成一次新快照，命令正常成功；
  第二次生成仍失败则回退 `login`（`shell_argv` 含 `-l`）并保留诊断。
- 快照含 `alias ll='ls -l'` → 注入的 `source` 行使 `type ll` 返回别名（端到端）。
- `shell.login=true` 且快照可用 → 脚本仍以 `source` 开头（`-l` 只影响 argv）。

验证：`cargo nextest run -p kiana-core --test shell_spawn_args -E 'test(script_)'`（2 个）+
`shell_snapshot` 追加 `missing_snapshot_recreates_once`、`snapshot_alias_visible`、
`login_keeps_source_line`（3 个），合计 5 个。通过判据：5 绿；顺序用 `find(substr)` 下标
比较；重建断言生成次数 1 → 2（见 D10 的等价解释）；端到端 `type ll` 输出含
`ll is aliased`。

## 背景与现状

### 已有代码

- `crates/kiana-core/src/shell.rs`：`CommandTransport { Argv, Stdin }`（`CommandTransport::Argv`
  是 `Option::None` 的语义替代，即普通 argv 传输）、
  `ShellConfig { shell: String, args: Vec<String>, command_transport: Option<CommandTransport> }`、
  `get_shell_config(custom_shell_path: Option<&str>) -> Result<ShellConfig, ShellConfigError>`。
  普通 bash 配置 `args: ["-c"]`、transport `None`；WSL 分支
  （`shell.rs:253`）`command_transport: Some(CommandTransport::Stdin)`、args `["-s"]`。
  本切片只新增纯函数，**不改** `bash_shell_config` 的返回值。
- `crates/kiana-tools/src/bash.rs`（2142 行）：
  - `LocalShellOperations { shell_name, resolve_shell_config, sandbox }`（:598-602），
    `SandboxSource`（:610-660）。
  - `impl BashOperations for LocalShellOperations::exec`（:783 起）阶段 1–6：timeout 校验 →
    abort 检查 → resolve shell → cwd 检查 → **组装 args/env** → sandbox resolve → 策略
    Deny → spawn（Direct/Relayed）→ stdin 后台写 → track pid → 三路 select → abort/timeout
    协议串 → relay 结论 → 返回 `BashExecResult`。目前 args 在 sandbox 解析之前就拼好、
    命令在非 stdin 传输时作为最后一个 argv 元素追加。
  - 工厂（:1056-1140）：`create_local_shell_operations(shell_name, resolve)`、
    `create_local_shell_operations_with_sandbox(...)`、`create_local_shell_operations_from_env(...)`、
    `create_local_bash_operations(shell_path)`、`create_local_bash_operations_from_env(...)`。
  - `format_output`（:1441 起）只在截断时返回
    `BashToolDetails { truncation, full_output_path }`；`details_value`（:1505）用
    `serde_json::to_value`（既有行为，不改）。
  - `ShellExecute`（:1518-1533）字段：`cwd/operations/command_prefix/expose_session_environment/
    settings_env/spawn_hook/trace_context/temp_file_prefix/timeout_policy`；
    `execute` 里 `resolved_command = format!("{prefix}\n{command}")`（prefix 非空时），
    `BashExecOptions` 字面量在 :1664；成功/非零退出码两条返回路径都要经过
    `details_value(details)`。
  - `create_shell_tool_definition`（:1806 起）：operations 缺省分支当前按
    `options.sandbox` 选择 `_with_sandbox` 或 `_from_env`；`ShellExecute` 字面量在
    :1868-1878。
- `crates/kiana-ext-api/src/tool_result.rs`：
  - `BashExecOptions<'a>`（:168）字段 `on_data/signal/timeout/env`，手写 `Debug`（:185）。
  - `BashExecResult`（:205）`#[serde(rename_all = "camelCase")]`，字段
    `exit_code`（永远写出）、`execution_status`（`skip_serializing_if = "Option::is_none"`），
    **无 `Default`**。
  - `BashOperations: Send + Sync`（:225）；`Arc<T>` 转发实现。
- `crates/kiana-ext-api/src/tool_types.rs`：`BashToolDetails`（:576，derive `Default`）字段
  `truncation/full_output_path`，`rename_all = "camelCase"`。
- `crates/kiana-config/src/settings/shell.rs`：`ShellSettings { path, command_prefix, login,
  persist_cwd, default_timeout_ms, max_timeout_ms, max_output_chars, snapshot }` 与
  `ShellSnapshotSettings { enabled, dir, timeout_ms }`。默认 `login=false`、
  `snapshot.enabled=true`、`snapshot.dir=<agent_dir>/shell-snapshots`、`timeout_ms=10_000`。
- `crates/kiana-session/src/agent_session/builtin_tools.rs`：`builtin_tool_options()`
  （:39-103）当前构造 `bash` 的 `BashToolOptions`（operations/command_prefix/shell_path/
  sandbox/trace_context/settings_env/timeout_policy）。`Core` 已有字段
  `snapshot: Arc<SessionSnapshot>`，**不能**用同名 `snapshot` 给快照提供者。
- `crates/kiana-session/src/agent_session/core_init.rs:305` 起 `Ok(Core { ... })` 构造字面量；
  `mod.rs:71` 已导入 `OnceLock`；`mod.rs:219-228` 是 `kiana_tools` 导入块。
- 测试支撑 `crates/kiana-tools/tests/search_shell_test_support/mod.rs`：
  `TestContext::new(cwd) -> Arc<dyn ExtensionToolContextApi>`、`execute(&definition, json, &ctx)`、
  `text_output(&result)`；`#![allow(dead_code)]`。`shell_timeout.rs` 是 fixture 风格模板
  （`SettingsManager::create` + `.kiana/settings.json` 走 `kiana_json::js_object::stringify`），
  本切片测试可直接构造 `ShellSnapshotSettings`，不必经设置文件。

### 字面量清单（行号会漂移，以 `grep` 全仓为准）

- `BashExecOptions {` **19 处**：`kiana-extensions/tests/dispatch.rs:2504`、
  `kiana-tools/tests/shell_timeout.rs:251`、`tests/sandbox_outcomes.rs:180`、
  `tests/bash.rs:298,478,535,974,1292,1312,1329`、`tests/powershell.rs:78`、`src/bash.rs:1664`、
  `src/bash_executor.rs:326`、`tests/execution_policy_gate.rs:319`、`tests/bash_sandbox.rs:64,109,140`、
  `kiana-ext-api/tests/tool_types.rs:589,615`。计划里写 18 处是 S2 之前的口径，S2 新增了
  `shell_timeout.rs:251`，报告第 4 节需说明。
- `BashExecResult {` **22 处**：`kiana-extensions/src/loader/mod.rs:5080`、
  `kiana-extensions/tests/dispatch.rs:1009`、`kiana-session/tests/agent_session_bash_persistence.rs:62,632,691,741`、
  `kiana-tools/tests/bash.rs:68`、`tests/powershell.rs:42`、`src/bash.rs:1005,1021,2070`、
  `kiana-ext-api/tests/tool_types.rs:547,555,575,601`、`serde_contracts.rs:489,497,570`、
  `kiana-tools/tests/bash_executor.rs:50,366`。（计划写 20 处，实际 S2 后为 22 处，
  报告说明。）
- `BashToolDetails {` **3 处**：`kiana-tools/src/bash.rs:1463`、
  `kiana-ext-api/tests/tool_types.rs:370`、`serde_contracts.rs:680`。

### 历史参照（ADR-016：仅作资料，不约束结构）

- `reference_project/ClaudeCode/src/utils/shell/bashProvider.ts:50-230`：bash 的 extglob
  guard 为 `shopt -u extglob 2>/dev/null || true`，**无论快照是否可用都插入**；
  `getSpawnArgs` 是 `['-c', ...(skipLoginShell ? [] : ['-l']), commandString]`
  （有快照时跳过 `-l`）。Kiana 有意不同：login 显式优先、`-lc` 单 token，见 D11。
- `reference_project/ClaudeCode/src/utils/bash/ShellSnapshot.ts`：生成产物与捕获通道
  （`shopt -p`/`set -o`/`declare -f`/`alias`），**从不用** `export -p`。
- `reference_project/codex/.../shell_snapshot_capture.rs`：**不抄** `SNAPSHOT_ENVIRONMENT`。

## 设计决定

### D1 三个纯函数（`crates/kiana-core/src/shell.rs`）

```rust
/// 单引号 POSIX shell 引用：始终加引号，内嵌 `'` 写成 `'\''`。
pub fn shell_quote(value: &str) -> String;

/// login 的 argv 映射。返回 `(argv, diagnostics)`。
pub fn shell_argv(config: &ShellConfig, login: bool) -> (Vec<String>, Vec<String>);

/// 脚本前置。`command` 已由调用方折入 commandPrefix。
pub struct ComposeShellScriptOptions<'a> {
    pub snapshot_path: Option<&'a Path>,
    pub extglob_guard: bool,
}
pub fn compose_shell_script(command: &str, options: &ComposeShellScriptOptions<'_>) -> String;
```

`shell_argv` 规则：

1. `login=false` → `(config.args.clone(), Vec::new())`（AC07(b)）。
2. `login=true` 且 `config.command_transport == Some(CommandTransport::Stdin)` →
   `(config.args.clone(), vec!["shell.login is not supported on the legacy WSL stdin transport".to_string()])`。
3. `login=true` 且 argv 传输 → 把 args 中**第一个** `"-c"` 替换为 `"-lc"`；
   没有 `-c` 时在首部插入 `"-l"`；诊断空。

`compose_shell_script` 规则（顺序固定）：

```
[source '<shell_quote(path)>' 2>/dev/null || true\n]   // 仅 snapshot_path 为 Some
[shopt -u extglob 2>/dev/null || true\n]              // 仅 extglob_guard
<command 原样>
```

- 快照行必须用**单引号**（AC09 逐字）。
- 不追加 `&&`、`;`、换行收尾；命令原样放在末尾，退出码自然取最后一条命令。
- cwd 收尾（`pwd -P`、`$?` 保退出码）属于 S4a，本切片**不做**。

### D2 compose 不接管 `commandPrefix`

`ShellExecute` 仍先做 `format!("{prefix}\n{}", input.command)`，再交给
`LocalShellOperations::exec`。compose 只负责在脚本前插入 source/extglob，因此生产顺序为
source → extglob → prefix → 用户命令，满足 AC09「source 之后、用户命令之前」。这样
`command_prefix` 对自定义 `BashOperations` 的既有语义（ops 收到 `echo hi` 原文）与
hook 输入都不变。AC09 的纯函数测试用 `format!("export A=1\n{user}")` 模拟 prefix。

### D3 诊断通道

1. `kiana-ext-api/src/tool_result.rs`：
   - `BashExecOptions` 末尾加 `pub login: bool`；文档注明「仅 bash 有意义，PowerShell 恒
     false」；手写 `Debug` 加 `.field("login", &self.login)`。
   - `BashExecResult` 加
     ```rust
     #[serde(default, skip_serializing_if = "Vec::is_empty")]
     pub diagnostics: Vec<String>,
     ```
     文档说明「执行通道诊断（模型不可见）」；旧 JSON 缺省反序列化为空。
2. `kiana-ext-api/src/tool_types.rs`（`BashToolDetails` 同文件、同风格）：

   ```rust
   #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
   #[serde(rename_all = "lowercase")]
   pub enum ShellToolDiagnosticKind { Warning }

   #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
   #[serde(rename_all = "camelCase")]
   pub struct ShellToolDiagnostic {
       #[serde(rename = "type")]
       pub kind: ShellToolDiagnosticKind,
       pub message: String,
   }
   impl ShellToolDiagnostic {
       pub fn warning(message: impl Into<String>) -> Self;
   }
   ```

   序列化为 `{"type":"warning","message":...}`。
3. `BashToolDetails` 加
   ```rust
   #[serde(default, skip_serializing_if = "Vec::is_empty")]
   pub shell_diagnostics: Vec<ShellToolDiagnostic>,
   ```
   空时省略键，既有 `{"fullOutputPath":"/tmp/out"}` 等断言逐字不变。
4. `LocalShellOperations::exec` 收集 `shell_argv` 诊断 + 快照诊断，只在 **Ok** 返回时
   写入 `BashExecResult.diagnostics`（沙箱 ConfirmedExit 与直连两条成功路径）。
   abort / timeout / 策略拒绝等错误路径没有 result，诊断随错误丢弃（决策：错误路径
   只保留错误文本，不扩协议）。
5. `ShellExecute` 把 `result.diagnostics` 映射为 `ShellToolDiagnostic::warning` 并折进
   `BashToolDetails`：无限截断时也要构造 `Some(BashToolDetails::default())`；两处返回
   （非零退出码与成功）都带诊断。`content` 永不含诊断文本。

### D4 快照模块 API（`crates/kiana-tools/src/shell_snapshot.rs`）

```rust
pub struct SnapshotCommandRequest {
    /// 目标快照文件绝对路径（自定义 runner 可直接写它）。
    pub path: PathBuf,
    pub shell: String,
    pub args: Vec<String>,
    pub script: String,
    pub cwd: String,
    pub env: Vec<(OsString, OsString)>,
}

pub struct ShellSnapshot { /* dir, timeout_ms, state: tokio::sync::Mutex<SnapshotState>, runner, created_once: AtomicBool, seq: AtomicU64 */ }

pub struct SnapshotPrepareOutcome {
    pub path: Option<PathBuf>,
    pub fallback_login: bool,
    pub diagnostics: Vec<String>,
}

impl ShellSnapshot {
    pub fn from_settings(settings: &ShellSnapshotSettings) -> Option<Self>; // enabled=false → None
    #[doc(hidden)]
    pub fn with_command_runner<F>(mut self, runner: F) -> Self
    where
        F: Fn(SnapshotCommandRequest) -> BoxFuture<'static, Result<(), String>>
            + Send + Sync + 'static;
    pub async fn prepare(&self, login: bool, request: SnapshotCommandRequest)
        -> SnapshotPrepareOutcome;
}

#[doc(hidden)]
pub fn default_command_runner(
    request: SnapshotCommandRequest,
) -> BoxFuture<'static, Result<(), String>>;
```

- `BoxFuture` 用 `kiana_ext_api::BoxFuture`；`BoxFuture<'static, _>` 本身 `Send`，
  `ShellSnapshot` 因此满足 `BashOperations: Send + Sync` 的要求。
- 默认 runner：`tokio::process::Command::new(&request.shell)`，
  `.args(&request.args).current_dir(&request.cwd).env_clear().envs(request.env)`
  （`env_clear` 后只保留调用方环境，避免把宿主额外变量带进 login profile）、
  stdin/stdout/stderr 全 `Stdio::null()`、`.kill_on_drop(true)`，
  `status().await`；非零退出 → `Err(format!("snapshot command exited with {status}"))`。
- `prepare` 的第二个参数由 `LocalShellOperations` 在每次 exec 前构造；`login` 只用于
  决定「初次失败是否发 unavailable 诊断」，不改变生成行为。

### D5 状态机与诊断矩阵

```rust
enum SnapshotState { Uninitialized, Ready(PathBuf), Unavailable }
```

`prepare(login, request)`：

1. 锁 `state`；若 `Ready(path)` 且 `path.exists()` → 直接返回该路径，`fallback_login=false`。
2. 若 `Ready(path)` 但文件被外部删除 → 置 `Uninitialized`，诊断
   `shell snapshot file missing, recreating`。
3. `Unavailable` → 返回 `path=None, fallback_login=true`，诊断空（静默回退）。
4. `Uninitialized` → 生成一次：
   - 成功 → `Ready(path)`，返回 `path=Some`，`fallback_login=false`，保留 recreation 诊断
     （若有）。
   - 超时（`tokio::time::timeout(Duration::from_millis(timeout_ms), runner(request))`）→
     删除目标文件、`Unavailable`，诊断**恰好** `shell snapshot creation timed out after
     {timeout_ms}ms`（不再叠加 unavailable）。
   - 失败（runner `Err`、目录创建失败、文件不存在）→ 删除目标文件、`Unavailable`；
     初次失败且 `login=false` → 诊断 `shell snapshot unavailable; falling back to login
     shell`；初次失败且 `login=true` → 诊断空；重建失败 → 只保留 recreation 诊断。

`LocalShellOperations` 里：`effective_login = options.login || outcome.fallback_login`；
`fallback_login` 仅在 prepare 失败/不可用时为 true。生成成功后不强制 login（AC07(e)）。

### D6 快照产物格式与生成脚本

产物是**可直接 source 的恢复脚本**，顺序固定：

```
# Kiana shell snapshot
# version=1
# Generated by kiana; sourced before each bash command.
source "<HOME>/.bashrc" < /dev/null          ← 仅当 rc 文件存在；双引号、绝对路径
# Unset all aliases to avoid conflicts with functions
unalias -a 2>/dev/null || true
# Shell options captured via: shopt -p / set -o
<shopt -p 的真实输出>
<set -o | grep "on" | awk '{print "set -o " $1}' 的真实输出>
shopt -s expand_aliases
# Functions captured via: declare -f
<declare -F | cut -d' ' -f3 | grep -vE '^_[^_]' 的每个函数输出 declare -f <name>>
# Aliases captured via: alias --
<alias | sed 's/^alias //g' | sed 's/^/alias -- /' 的真实输出>
```

- 全部 AC08 子串（`version=1`、`source "…" < /dev/null`、`unalias -a`、
  `shopt -s expand_aliases`、`shopt -p`、`set -o`、`declare -f`、`alias --`）都以真实行或
  如实出处注释命中；**绝不**出现 `export -p`。
- 生成脚本（通过 runner 以 `[shell, "-lc", script]` 运行，`shell` 取
  `ShellConfig.shell`，env 取本次 exec 的 env）先 `set -u`，先 source `$HOME/.bashrc`
  （存在时，`< /dev/null || true`），再 `{ ... } >| "$SNAPSHOT_FILE"` 写产物。块内一律用
  `printf '%s\n'` 写固定行；路径字面量用 `shell_quote` 拼进脚本，rc 行用
  `printf 'source "%s" < /dev/null\n' <shell_quote(rc_path)>`。**不要**给生成脚本加 `set -e`。
- HOME 从 `request.env` 里取（`key.to_str() == Some("HOME")`），随后
  `tokio::fs::metadata(home.join(".bashrc"))` 判断 rc 是否存在。取不到 HOME 或 rc 不存在
  时产物不含 source 行，其余不变。
- 建议用占位符模板 + `String::replace`（`@SNAPSHOT_FILE@`、`@RC_LOAD@`、`@RC_LINE@`），
  避免 `format!` 对 `{`/`}` 的转义噪音。

### D7 文件与权限

- 文件名 `snapshot-bash-{unix_ms}-{pid}-{seq}.sh`，`seq = self.seq.fetch_add(1, Ordering::SeqCst)`；
  `unix_ms` 用 `SystemTime::now().duration_since(UNIX_EPOCH)`；`pid = std::process::id()`。
- 目录：`tokio::fs::create_dir_all(&self.dir)`；unix 下
  `std::fs::set_permissions(&self.dir, Permissions::from_mode(0o700))`。
- 文件：生成成功后 unix 下 `set_permissions(path, 0o600)`；`#[cfg(unix)]` 包裹，
  Windows 跳过。
- 首次生成（`created_once.swap(true)` 返回 false）时 best-effort 清理目录内旧
  `snapshot-bash-*.sh`（`std::fs::read_dir`，只按文件名前缀/后缀匹配，忽略错误）；
  重建不清理由 seq 产生的新旧文件。
- 超时/失败删除目标文件（半成品计数 0）。

### D8 `LocalShellOperations::exec` 接线顺序

保持阶段 1–4 不变（timeout → abort → resolve shell → cwd），把「组装 args」从 sandbox
解析之前**后移**到策略 Deny 之后：

1. `command_from_stdin`、env、`spawn_options`（stdin 模式）保持原样。
2. sandbox resolve → abort 复检 → `execution_policy.resolve(..., &ToolInput::Shell { command })`
   Deny 检查（用原始 `command`，不受 compose 影响）。
3. `let mut diagnostics: Vec<String> = Vec::new();`
4. 若 `self.snapshot.is_some() && !command_from_stdin`：构造
   `SnapshotCommandRequest { path, shell: shell_config.shell.clone(), args: vec!["-lc".to_string()],
   script: generation_script(path, rc), cwd: cwd.to_string(), env: env.clone() }`，
   调 `prepare(options.login, request)`；`snapshot_path = outcome.path`；
   `effective_login = options.login || outcome.fallback_login`；`diagnostics.extend(outcome.diagnostics)`。
   目标路径由 prepare 内部决定 —— 为此 `prepare` 自己生成路径再填 request 的 `path` 字段
   （接口上 request 传初始占位 `PathBuf::new()`，prepare 覆盖后再交给 runner；文档写清）。
5. `let (mut args, argv_diagnostics) = shell_argv(&shell_config, effective_login);`
   `diagnostics.extend(argv_diagnostics);`
6. `let script = if command_from_stdin { command.to_string() } else {
   compose_shell_script(command, &ComposeShellScriptOptions { snapshot_path:
   snapshot_path.as_deref(), extglob_guard: self.shell_name == "bash" }) };`
   非 stdin 时 `args.push(script)`；stdin 时仍写原始 `command`。
7. spawn 与后续阶段不变；两条 `Ok(BashExecResult { ... })` 都带上
   `diagnostics`（`Vec` 只能移动一次，两条互斥返回路径可以各自移动）。

### D9 工厂、选项与会话接线

- `BashToolOptions` 新增：
  ```rust
  /// 是否以 login shell 启动（`shell.login`）。仅 bash 有意义。
  pub login: bool,
  /// 会话级 shell 快照提供者；`None` 表示不启用快照。仅 bash 本地执行使用。
  pub snapshot: Option<Arc<ShellSnapshot>>,
  ```
  `Default`：`false` / `None`；手写 `Debug` 加 `login` 与 `snapshot.is_some()`。
  `powershell.rs` 的 `BashToolOptions` 全字段字面量加 `login: false, snapshot: None,`。
- 内部 helper（bash.rs）：
  ```rust
  fn local_shell_operations(
      shell_name: String,
      resolve_shell_config: Arc<dyn Fn() -> Result<ShellConfig, ShellConfigError> + Send + Sync>,
      sandbox: SandboxSource,
      snapshot: Option<Arc<ShellSnapshot>>,
  ) -> Arc<dyn BashOperations>;
  ```
  既有 5 个工厂签名不变，委托 `local_shell_operations(..., snapshot=None)`。新增公开：
  ```rust
  pub fn create_local_shell_operations_with_snapshot(
      shell_name: impl Into<String>,
      resolve_shell_config: Arc<dyn Fn() -> Result<ShellConfig, ShellConfigError> + Send + Sync>,
      snapshot: Option<Arc<ShellSnapshot>>,
  ) -> Arc<dyn BashOperations>;   // SandboxSource::fixed(None)

  pub fn create_local_bash_operations_with_snapshot(
      shell_path: Option<&str>,
      snapshot: Option<Arc<ShellSnapshot>>,
  ) -> Arc<dyn BashOperations>;
  ```
- `create_shell_tool_definition` 的 operations 缺省分支改为
  `match options.sandbox.clone() { Some(s) => local_shell_operations(..., SandboxSource::fixed(Some(s)), options.snapshot.clone()), None => local_shell_operations(..., SandboxSource::from_env(cwd.clone()), options.snapshot.clone()) }`。
  **不能**把 `None` 分支改成固定无沙箱，否则会绕过 `KIANA_SANDBOX_POLICY`。
- `ShellExecute` 增加 `login: bool`，在 `BashExecOptions` 处写 `login: self.login`；
  `create_shell_tool_definition` 的 `ShellExecute` 字面量加 `login: options.login`。
- `kiana-session/src/agent_session/mod.rs`：
  - `use kiana_tools::shell_snapshot::ShellSnapshot;`
  - `Core` 加字段 `shell_snapshot: OnceLock<Option<Arc<ShellSnapshot>>>`（放在 `snapshot`
    附近，文档说明「会话级复用同一快照文件」）。
- `core_init.rs` 的 `Ok(Core { ... })` 加 `shell_snapshot: OnceLock::new(),`。
- `builtin_tools.rs`：
  ```rust
  let shell_snapshot = self
      .shell_snapshot
      .get_or_init(|| ShellSnapshot::from_settings(&shell_settings.snapshot).map(Arc::new))
      .clone();
  let bash_operations = if sandbox.is_none() {
      Some(kiana_tools::bash::create_local_bash_operations_with_snapshot(
          shell_path.as_deref(),
          shell_snapshot.clone(),
      ))
  } else {
      None
  };
  ```
  `BashToolOptions` 字面量加 `login: shell_settings.login, snapshot: shell_snapshot,`
  （注意先借 `shell_path.as_deref()` 调工厂，再把 `shell_path` 移进选项）。
- `crates/kiana-tools/src/lib.rs` 模块列表在 `renderers` 与 `truncate` 之间加
  `pub mod shell_snapshot;`。
- `crates/kiana-tools/src/index.rs`：bash 再导出追加两个新工厂；新增
  `pub use crate::shell_snapshot::{ShellSnapshot, SnapshotCommandRequest, SnapshotPrepareOutcome};`。
- 会话 `execute_bash` 直连路径（`bash_api.rs` → `bash_executor.rs:326`）本切片只加
  `login: false`，不接快照。

### D10 测试设计

#### `crates/kiana-core/tests/shell_spawn_args.rs`（纯函数，6 个）

1. `argv_login_flag_maps_c_to_lc`：`ShellConfig { shell: "bash", args: vec!["-c"], command_transport: None }`，
   login=true → `(vec!["-lc"], vec![])`。
2. `argv_login_without_login_keeps_c`：同上 login=false → `(vec!["-c"], vec![])`。
3. `argv_login_stdin_transport_keeps_s_with_diagnostic`：args `["-s"]`、
   `Some(CommandTransport::Stdin)`，login=true → args 仍 `["-s"]`，诊断恰好 1 条且等于
   `shell.login is not supported on the legacy WSL stdin transport`。
4. `argv_login_without_c_token_prepends_l`：args `["-o", "pipefail"]`，login=true →
   `(vec!["-l", "-o", "pipefail"], vec![])`。
5. `script_compose_starts_with_source`：`snapshot_path=Some(Path::new("/tmp/snap.sh"))`、
   `extglob_guard=false`、command `"echo hi"` → 以
   `"source '/tmp/snap.sh' 2>/dev/null || true\n"` 开头，且以 `"echo hi"` 结尾。
6. `script_compose_orders_source_prefix_command`：command
   `"export A=1\necho hi"`、`snapshot_path=Some(...)`、`extglob_guard=true`；用
   `find("source ")`、`find("shopt -u extglob")`、`find("export A=1")`、`find("echo hi")`
   的下标断言严格递增。

#### `crates/kiana-tools/tests/shell_login.rs`（3 个）

共用 fixture：`TempDir` 下 `project/`（cwd）与 `home/`（HOME，放 `.bashrc` 时按需）；
`settings_env: IndexMap::from([("HOME", home_str)])`、`expose_session_environment: false`。

1. `login_shell_behavior`：snapshot 为 `None`（等价 `snapshot.enabled=false`）；两个
   `create_bash_tool_definition`（分别 `login: true` / `login: false`），命令
   `shopt -q login_shell && echo LOGIN || echo NOLOGIN` → `LOGIN` / `NOLOGIN`。
2. `snapshot_failure_falls_back_to_login`：`ShellSnapshotSettings { enabled: true, dir:
   temp/snapshots, timeout_ms: 10_000 }`，`with_command_runner(|_| Box::pin(async { Err("boom".into()) }))`；
   ops 用 `create_local_bash_operations_with_snapshot(None, Some(snapshot))`；
   工具 `login: false`；命令同上 → 输出 `LOGIN`；`details["shellDiagnostics"]` 长度 1、
   `message` 含 `shell snapshot unavailable; falling back to login shell`；
   `text_output` 不含该文本。
3. `wsl_login_diagnostic`：resolve 返回
   `ShellConfig { shell: get_shell_config(None)?.shell, args: vec!["-s"], command_transport: Some(Stdin) }`；
   ops 用 `create_local_shell_operations_with_snapshot("bash", resolve, None)`；
   工具 `login: true`；命令 `echo hi` → 输出含 `hi`；`details["shellDiagnostics"]` 长度 1、
   `message` 含 `shell.login is not supported on the legacy WSL stdin transport`；
   `content` 不含该文本。

#### `crates/kiana-tools/tests/shell_snapshot.rs`（9 个）

共用 fixture：`tempdir` → `home/`（`home/.bashrc` 按需写入）、`snapshots/`；
`snapshot_settings(enabled, timeout_ms)`；工具构造走 `create_bash_tool_definition` +
`BashToolOptions { operations: Some(ops), login, settings_env, expose_session_environment: false }`。

AC08（6 个）：

1. `snapshot_contents`：默认 runner；`home/.bashrc` 写 `alias kk='echo snapshot-alias'`；
   执行 `echo hi` → `<snapshots>` 下恰好 1 个 `snapshot-bash-*.sh`；第一行
   `# Kiana shell snapshot`；第二行含 `version=1`；正文 `contains` 下列子串：
   `source "<home>/.bashrc" < /dev/null`（真实路径）、`unalias -a`、
   `shopt -s expand_aliases`、`shopt -p`、`set -o`、`declare -f`、`alias --`；
   `!contains("export -p")`。`#[cfg(unix)]` 文件权限 `0o600`、目录 `0o700`。
2. `snapshot_alias_from_rc`：同上 fixture；执行 `kk` → 输出含 `snapshot-alias`。
3. `snapshot_permissions`：断言 0600/0700（`#[cfg(unix)]`；非 unix 直接返回）。
4. `snapshot_creation_timeout_falls_back`：`with_command_runner` 慢 runner
   （`tokio::time::sleep(Duration::from_secs(30))` 后 `Ok(())`）并计数；`timeout_ms=200`；
   执行 `echo hi` → 成功、`elapsed < 2s`、文件计数 0、runner 计数 1、
   `details["shellDiagnostics"][0]["message"]` 含
   `shell snapshot creation timed out after 200ms`、`content` 不含该文本。
5. `snapshot_disabled_writes_nothing`：`from_settings` 在 `enabled=false` 时返回 `None`；
   ops 传 `snapshot=None`；执行 `echo hi` → `<snapshots>` 不存在或为空；另用
   `compose_shell_script("echo hi", &ComposeShellScriptOptions { snapshot_path: None,
   extglob_guard: true })` 断言不含 `source`。
6. `snapshot_cached_across_commands`：计数 runner 写最小合法快照
   （`# Kiana shell snapshot\n# version=1\n`）到 `request.path`；同一工具定义连续执行
   `true` 三次 → runner 计数 1、文件计数 1。

AC09 追加（3 个）：

7. `missing_snapshot_recreates_once`：计数 runner 记录每次 `request.path` 并写最小快照；
   第一次执行 `true`；外部删除当前快照文件；第二次执行 `true` → 成功；
   `details["shellDiagnostics"]` 恰好 1 条，`message` 含
   `shell snapshot file missing, recreating`；记录到的路径集合大小 1 → 2 且两次路径不同；
   磁盘现存文件 1 个。**说明**：AC09 写的「文件计数 1 → 2」指生成次数（每次新路径），
   外部删除后磁盘不可能同时留 2 个；任务书按生成次数验收，报告第 4 节说明。
8. `snapshot_alias_visible`：默认 runner；`home/.bashrc` 写 `alias ll='ls -l'`；
   执行 `type ll` → 输出含 `ll is aliased`。
9. `login_keeps_source_line`：默认 runner；`home/.bashrc` 写 `alias ll='ls -l'`；
   工具 `login: true`；执行 `shopt -q login_shell && echo LOGIN; type ll` → 输出同时含
   `LOGIN` 与 `ll is aliased`；快照文件计数 1（source 行确实执行）。

#### 序列化契约（`kiana-ext-api`）

- 既有全部逐字断言保持不变（`{"exitCode":0}`、`{"exitCode":null}`、
  `{"fullOutputPath":"/tmp/out"}` 等）。
- 新增一个用例（放 `tests/serde_contracts.rs`）：
  - `BashExecResult { exit_code: Some(0), execution_status: None, diagnostics: vec!["a".into()] }`
    序列化为 `{"exitCode":0,"diagnostics":["a"]}`；
  - 旧 JSON `{"exitCode":0}` 反序列化后 `diagnostics` 为空且重序列化逐字不变；
  - `BashToolDetails { shell_diagnostics: vec![ShellToolDiagnostic::warning("boom")],
    ..Default::default() }` 序列化为
    `{"shellDiagnostics":[{"type":"warning","message":"boom"}]}`；
  - `BashToolDetails::default()` 序列化为 `{}`（键省略）。

### D11 与 TS 的差异（报告需说明）

- TS 有快照时 `getSpawnArgs` **跳过** `-l`；Kiana 按 AC07(e) 尊重显式 `login`，快照可用时
  仍 `-lc`，只有快照失败才补 login。
- TS 用 `["-c", "-l", command]` 两 token；Kiana 用单 token `-lc`（AC 逐字要求）。
- 产物是 Kiana 自创的恢复脚本（含出处注释），不是 TS 的 `# Snapshot file` 格式；
  捕获通道对齐 `ShellSnapshot.ts`，不抄 `SNAPSHOT_ENVIRONMENT`、不含 `export -p`。
- extglob guard 对 bash **总是**插入（放在 source 之后），与 TS 一致；PowerShell 不插
  （`extglob_guard = shell_name == "bash"`）。

### D12 落盘/协议 JSON

本切片不新增任何落盘 JSON；`BashToolDetails`/`BashExecResult` 只走既有的
`serde_json::to_value` 与扩展协议（既有行为），新字段靠 `skip_serializing_if` 保持旧字节。
不引入 `kiana-json` 调用。

## 触点表

| 文件 | 改动 |
|---|---|
| `crates/kiana-core/src/shell.rs` | 新增 `shell_quote`、`shell_argv`、`ComposeShellScriptOptions`、`compose_shell_script`；`bash_shell_config` 不变 |
| `crates/kiana-core/tests/shell_spawn_args.rs` | 新建；6 个纯函数用例 |
| `crates/kiana-ext-api/src/tool_result.rs` | `BashExecOptions.login`（+Debug）、`BashExecResult.diagnostics` |
| `crates/kiana-ext-api/src/tool_types.rs` | `ShellToolDiagnosticKind`、`ShellToolDiagnostic`、`BashToolDetails.shell_diagnostics` |
| `crates/kiana-ext-api/tests/tool_types.rs` | 3 处 `BashToolDetails`/5 处 `BashExecResult`/2 处 `BashExecOptions` 字面量补字段 |
| `crates/kiana-ext-api/tests/serde_contracts.rs` | 字面量补字段；新增 diagnostics 序列化/兼容用例 |
| `crates/kiana-tools/src/bash.rs` | 新字段 `login`/`snapshot`；`LocalShellOperations.snapshot`；exec 接线；诊断合并；新工厂；`format_output` 字面量 |
| `crates/kiana-tools/src/shell_snapshot.rs` | 新建（见 D4–D7） |
| `crates/kiana-tools/src/powershell.rs` | `BashToolOptions` 字面量补 `login: false, snapshot: None` |
| `crates/kiana-tools/src/lib.rs` | `pub mod shell_snapshot;` |
| `crates/kiana-tools/src/index.rs` | 新再导出 |
| `crates/kiana-tools/src/bash_executor.rs` | `BashExecOptions` 字面量 `login: false` |
| `crates/kiana-tools/tests/*.rs` | 字面量补字段；新建 `shell_login.rs`、`shell_snapshot.rs` |
| `crates/kiana-session/src/agent_session/mod.rs` | `Core.shell_snapshot` 字段与导入 |
| `crates/kiana-session/src/agent_session/core_init.rs` | `Core` 字面量 |
| `crates/kiana-session/src/agent_session/builtin_tools.rs` | 快照懒初始化、`login`/`snapshot` 注入、ops 工厂 |
| 其余测试文件 | 按「字面量清单」补字段（`kiana-extensions`、`kiana-session/tests`） |

## 本切片不做

- 命令结束的 cwd 收尾（`pwd -P` 写入 cwd 文件、`$?` 保退出码、stdin 传输内联）→ S4a；
  extglob guard 例外，已在 compose 的 `extglob_guard` 选项里落地。
- 快照生成进程进沙箱 / 进 relay：本切片生成走裸 `tokio::process::Command`（与 TS 的
  snapshot 生成一致）；沙箱化留到后续切片评估。
- PowerShell 的 login/快照：`PowerShellToolOptions` 不变，`BashToolOptions` 投影恒
  `login: false, snapshot: None`。
- 会话 `execute_bash` 直连路径（`bash_api.rs`/`bash_executor.rs`）接快照或 login。
- 会话环境变量捕获（`export -p`/session env 回放）、hook 输入语义变化。
- 快照文件的跨进程/跨会话共享协议、快照版本迁移。

## 硬性约束

1. **不得**执行 `git commit`、`git push`、`git stash`、`git reset`、`git checkout`；工作区
   改动留给审查者。
2. **不得**升级或新增依赖；`Cargo.lock` 必须零变化。只允许使用 workspace 既有依赖
   （`tokio`、`kiana-config`、`kiana-ext-api`、`tempfile` 等）。
3. **禁止**用 `cargo fmt` 修改任何文件；只能 `cargo fmt --check -p <crate>`。
   已知格式化基线（**改动前先各自捕获基线到文件，改动后对比不得新增 `Diff in`**）：
   - `cargo fmt --check -p kiana-session` 当前 **54 处 `Diff in` / 18 个文件**
     （`tests.rs` 8、`subagent_nested_authz.rs` 7、`nested_host.rs` 5、`nested_scope.rs` 4、
     `work_api.rs` 4 等）；`builtin_tools.rs`、`core_init.rs`、`mod.rs` **不在**其中，
     这三个文件必须保持零新增。
   - `cargo fmt --check -p kiana-tools` 当前零输出。
   - `cargo fmt --check -p kiana-core`、`-p kiana-ext-api` 当前零输出。
   捕获命令示例：`cargo fmt --check -p kiana-tools > /tmp/WP05-S3-fmt-before-tools.txt 2>&1; true`。
4. **不得**删除既有用例、不得加 `#[ignore]`、不得放宽既有断言；既有序列化逐字断言必须原样通过。
5. 测试不得在 `ENV_LOCK`（或等价锁）之外修改进程环境变量；本切片测试用
   `settings_env`（`IndexMap`）传 `HOME`，不要 `std::env::set_var`。
6. 磁盘/协议 JSON 走既有通道：本切片不新增落盘 JSON；新字段靠
   `#[serde(default, skip_serializing_if = "Vec::is_empty")]` 保持旧字节。
7. 单线程事件循环：不得引入新的 `Send` 约束破坏点；`LocalSet` 上运行。取消语义走
   `CancellationToken`，不得用轮询/超时替代。
8. 只允许改动「触点表」列出的文件；若确有额外必要，必须在报告第 5 节逐条说明理由。
9. **不得**修改 `reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`、
   `docs/implementation/`、`docs/plans/`（任务书与报告除外）、`schemas/`。
10. 注释用简体中文，新增公开项必须有文档注释；错误消息/诊断 message 用英文（已逐字指定）。
11. 每个新测试都必须真实执行 shell（除纯函数用例外），不得 mock 掉命令执行路径。
12. `cargo check --tests` 的 `--tests` 只能出现一次；clippy 退出码用
    `cargo clippy ... > file 2>&1; echo $?` 单独取。

## 构建与自检

全部命令在 `/home/ctyun/code/kiana` 下执行，先导出：

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
```

按顺序执行并把**原始输出**贴进报告：

```bash
# 1. 编译
cargo check -p kiana-core -p kiana-ext-api -p kiana-tools -p kiana-session

# 2. 新增测试
cargo nextest run -p kiana-core --test shell_spawn_args
cargo nextest run -p kiana-tools --test shell_login --test shell_snapshot
cargo nextest run -p kiana-ext-api --test tool_types --test serde_contracts

# 3. 回归测试
cargo nextest run -p kiana-tools --lib
cargo nextest run -p kiana-tools --test bash --test bash_executor --test powershell \
  --test bash_sandbox --test sandbox_outcomes --test execution_policy_gate --test shell_timeout
cargo nextest run -p kiana-core --lib
cargo nextest run -p kiana-extensions --test dispatch
cargo nextest run -p kiana-session --test agent_session_bash_persistence
cargo nextest run -p kiana-session --lib builtin_tools

# 4. 格式（只校验；与第 3 节硬约束里的基线对比）
cargo fmt --check -p kiana-core > /tmp/WP05-S3-fmt-core.txt 2>&1; echo $?
cargo fmt --check -p kiana-ext-api > /tmp/WP05-S3-fmt-ext-api.txt 2>&1; echo $?
cargo fmt --check -p kiana-tools > /tmp/WP05-S3-fmt-tools.txt 2>&1; echo $?
cargo fmt --check -p kiana-session > /tmp/WP05-S3-fmt-session.txt 2>&1; echo $?

# 5. clippy
cargo clippy -p kiana-core -p kiana-ext-api -p kiana-tools -p kiana-session --all-targets > /tmp/WP05-S3-clippy.txt 2>&1; echo $?

# 6. 依赖与工作区
git diff --stat
git status --short
git diff -- Cargo.lock   # 必须为空
```

注意：`cargo nextest run -p kiana-session --lib builtin_tools` 若 nextest 不支持该
过滤写法，用 `cargo nextest run -p kiana-session --lib -E 'test(builtin_tools)'`，
报告里说明实际命令。

## 完成定义

- [ ] `cargo check` 四个 crate 全部通过，无 warning（新代码引入的 warning 必须清零）。
- [ ] `crates/kiana-core/tests/shell_spawn_args.rs` 6 个用例全绿：
      `argv_login_flag_maps_c_to_lc`、`argv_login_without_login_keeps_c`、
      `argv_login_stdin_transport_keeps_s_with_diagnostic`、
      `argv_login_without_c_token_prepends_l`、`script_compose_starts_with_source`、
      `script_compose_orders_source_prefix_command`。
- [ ] `crates/kiana-tools/tests/shell_login.rs` 3 个用例全绿（AC07）：
      `login_shell_behavior`（LOGIN/NOLOGIN 端点逐字）、
      `snapshot_failure_falls_back_to_login`（诊断恰好 1 条、content 不含）、
      `wsl_login_diagnostic`（argv 仍 `-s`、诊断恰好 1 条、命令正常执行）。
- [ ] `crates/kiana-tools/tests/shell_snapshot.rs` 9 个用例全绿（AC08 六个 + AC09 三个）：
      `snapshot_contents`（第一行/第二行逐字、全部子串命中、`!contains("export -p")`、
      0600/0700）、`snapshot_alias_from_rc`（`snapshot-alias`）、`snapshot_permissions`、
      `snapshot_creation_timeout_falls_back`（`elapsed < 2s`、文件 0、runner 1、
      诊断 `shell snapshot creation timed out after 200ms`、首个命令成功）、
      `snapshot_disabled_writes_nothing`、`snapshot_cached_across_commands`（runner 1、文件 1）、
      `missing_snapshot_recreates_once`（诊断恰好 1 条 recreation、生成次数 1→2、现存文件 1）、
      `snapshot_alias_visible`（`ll is aliased`）、`login_keeps_source_line`
      （同时含 `LOGIN` 与 `ll is aliased`）。
- [ ] `compose_shell_script` 输出以 `source '<snapshot>' 2>/dev/null || true` 开头（单引号），
      顺序 source → extglob → prefix → 用户命令。
- [ ] `BashExecOptions.login`、`BashExecResult.diagnostics`、
      `BashToolDetails.shell_diagnostics` 三处落点完成；全部 19/22/3 处字面量同步
      （数量与「字面量清单」一致；若与 grep 实测不符，以实测为准并在报告说明）。
- [ ] 既有序言化断言逐字通过；新增 serde 用例证明空字段省略与旧 JSON 兼容。
- [ ] 诊断只进 `details`，所有涉及用例都断言 `content`/`text_output` 不含诊断文本。
- [ ] `kiana-session` 的 `builtin_tools` 用例全绿：会话级快照提供者 `OnceLock` 懒构造、
      `login`/`snapshot` 注入、`sandbox` 两分支（`Some` 走 `with_sandbox` 语义、
      `None` 走 `from_env` 语义）不回归。
- [ ] 回归测试全部通过（第 3 节命令清单）。
- [ ] `cargo fmt --check` 与基线一致（只允许既有 `Diff in` 数量不变；`kiana-tools`、
      `kiana-core`、`kiana-ext-api` 零输出；`kiana-session` 不超过 54 处且
      `builtin_tools.rs`/`core_init.rs`/`mod.rs` 不新增）。
- [ ] `cargo clippy` 通过，无新增 warning。
- [ ] `git diff -- Cargo.lock` 为空。
- [ ] 报告 `docs/plans/slices/WP05-S3_result.md` 包含：
      1. 改动摘要（按文件）；
      2. 实现要点（状态机、诊断矩阵、脚本组装、接线）；
      3. 测试结果原始输出（第 2 节命令清单）；
      4. **取舍说明**：计划口径 18/20 处字面量 vs 实际 19/22/3；AC09(b)
          「文件计数 1 → 2」按生成次数验收的解释；`commandPrefix` 仍由
          `ShellExecute` 持有的理由；快照产物为 Kiana 自创恢复脚本的格式说明；
          `shell_argv` 与 TS `getSpawnArgs` 的差异（D11）；stdin 传输不 compose；
          `BashExecOptions` 文档注明仅 bash 有意义；
          `kiana-session` fmt 基线 54 处/18 文件（计划任务书写 2 处是旧口径错误）；
      5. 未做/偏离（如有，逐条理由）；
      6. `git status --short` 与 `git diff --stat` 原始输出。
