WP05-S2：shell 默认/上限超时与 Bash 工具 schema、描述 golden

【上一切片已提交（bc92891）：docs(plans): update progress after WP03-S8b】

## 目标

实现 WP05-S2：把 `shell.defaultTimeoutMs` / `shell.maxTimeoutMs` 接入 bash/powershell
工具，覆盖 WP05 的 AC04、AC05、AC06、AC16（timeout 单位兼容部分）。

具体交付：

- (a) AC04：`ShellExecute::execute` 在 spawn 前把**生效秒数**写进
  `BashExecOptions.timeout`。缺省时用 `TimeoutPolicy.default_ms`（内置 120000ms → 1 秒
  策略下 1.0）；`LocalShellOperations::exec` 仍是“只做协议校验、不注入默认值”
  （`!`/RPC 直连路径保持 `None`）。
- (b) AC05：显式 `timeout` 按策略上限校验；超限在 spawn 前失败，文案逐字
  `Invalid timeout: maximum is {max 秒} seconds`；非法值文案不变。
- (c) AC06：`bash_parameters_schema` / 工具描述里的 timeout 文案改为
  `default {default}`、`maximum {max}`，数字按 JS 数字格式（`300` 不是 `300.0`/`3e2`）；
  黄金 fixture 只允许 4 个 path 变化。
- (d) AC16：旧 transcript 的 `timeout: 30` 仍是 30 秒（`30_000.0` 毫秒），
  换算逻辑不变（`timeout * 1000.0`）。

## 背景与现状

- `crates/kiana-tools/src/bash.rs`：
  - `pub const MAX_TIMEOUT_MS: f64 = 2_147_483_647.0;`、`MAX_TIMEOUT_SECONDS`（协议上限，
    144 行附近）与 [`resolve_timeout_ms`]（178 行）保持原样：它只做协议校验，返回
    `Option<f64>`（毫秒），`None → Ok(None)`。本地 ops 在 `exec` 首步调用它（约 700 行），
    **不得改成注入默认值**。
  - `fn js_number_text(value: f64) -> String` 是 JS `String(number)`；`BashOperationError`
    （146 行）的 `message` 逐字上浮。
  - `fn bash_parameters_schema() -> JsonValue`（467 行）目前用 `serde_json::json!` 硬编码
    timeout 描述 `"Timeout in seconds (optional, no default timeout)"`；唯一调用点是
    `create_shell_tool_definition`（1758 行）。
  - `create_shell_tool_definition` 的 description 目前以
    `"Optionally provide a timeout in seconds."` 结尾（`format!` 代入 `shell_name` 与
    `DEFAULT_MAX_BYTES / 1024`）。
  - `ShellExecute`（1429 行）字段：`cwd`、`operations`、`command_prefix`、
    `expose_session_environment`、`settings_env`、`spawn_hook`、`trace_context`、
    `temp_file_prefix`；执行注入点是 1550 行的 `let timeout = input.timeout;`，随后直接
    进入 `BashExecOptions { ... timeout, ... }`。
  - 错误映射（约 1598–1620 行）把 ops 的 `"timeout:<秒>"` 协议串转成
    `Command timed out after {timeout_secs} seconds`；空输出时 `append_status` 只返回
    status 行，因此静默命令的 tool error.message 精确等于
    `Command timed out after 1 seconds`。
  - `BashToolOptions`（324 行）已有 `operations`/`command_prefix`/`shell_path`/
    `expose_session_environment`/`settings_env`/`spawn_hook`/`sandbox`/`trace_context`，
    手写 `Default`（345 行）与手写 `Debug`（362 行，trait 对象只打印 `is_some()`）。
  - 模块文档第 54 行“`timeout` 以**秒**传入本模块，[`resolve_timeout_ms`] 校验后换算成
    毫秒”需要补上“工具层已先注入生效默认值”。
  - 顶部导入：`use kiana_ai::types::{JsonValue, ...};`、`use serde_json` 由 `json!` 宏使用、
    `kiana_json` 已导入（`js_num::format_js_number`）。`Cargo.toml:29` 已有 `kiana-config`，
    只需新增 `use kiana_config::settings::ShellSettings;`。
- `crates/kiana-config/src/settings/shell.rs`：`ShellSettings`（字段
  `default_timeout_ms`/`max_timeout_ms` 为 `u64`）、`ShellSettings::defaults(agent_dir)`
  = 120_000/600_000；`parse_shell_settings` 的尾段已把 `0` / `default > max` 回落为
  `DEFAULT_TIMEOUT_MS.min(max)`（读代码确认，测试需锁定 `defaultTimeoutMs: 0` → 120_000）。
  `pub use shell::{ShellSettings, ...}` 位于 `kiana-config/src/settings/mod.rs:107`。
- `crates/kiana-config` 的 `SettingsManager::create(cwd: &str, agent_dir: &str)`（1805 行）、
  `get_shell_settings() -> ShellSettings`（3989 行）。
- `crates/kiana-tools/src/powershell.rs`：`PowerShellToolOptions`（96 行）字段
  `operations`/`expose_session_environment`/`spawn_hook`/`sandbox`，`Default`（110 行）与
  手写 `Debug`（123 行）。`create_power_shell_tool_definition`（221 行）在 237 行构造
  **完整** `BashToolOptions` 字面量（无 `..Default`），必须补 `timeout_policy`。
- `crates/kiana-tools/src/index.rs:78` 再导出 `crate::bash` 的公共面（`BashToolOptions` 等），
  本切片把 `TimeoutPolicy` 加进去（`resolve_timeout_ms*` 函数仍只在 `bash` 模块路径下）。
- `crates/kiana-session/src/agent_session/builtin_tools.rs` 的 `builtin_tool_options()`
  目前 `let shell_path = self.settings_manager.get_shell_path();`，bash 选项与 powershell
  选项各自 `..Default::default()`；`ToolsOptions` 的 bash/powershell 字段是唯一接线点。
- `crates/kiana-tools/tests/shell_timeout.rs` **不存在**（新建）；共享测试上下文
  `tests/search_shell_test_support/mod.rs` 提供 `TestContext::new(cwd)`、`execute(...)`、
  `text_output(...)`。`tests/bash.rs` 的 `bash_definition`、`should_respect_timeout`、
  `local_operations_validate_timeout_before_any_other_check` 是可直接复用的模式。
- `crates/kiana-tools/tests/tool_definitions_golden.rs`：`GOLDEN` 与手工重建的
  `definition_json`；`descriptions_are_the_verbatim_ts_texts`（61 行）列出 8 条描述，
  bash/powershell 两条都以 `... Optionally provide a timeout in seconds.` 结尾。
  `tests/fixtures/tool-definitions.golden.json` 顶层键即工具名，bash/powershell 各含
  两处旧 timeout 文案（共 4 处）。
- 穷尽字面量清单（新增字段必须显式补）：`src/powershell.rs:237`（`BashToolOptions`）、
  `tests/powershell.rs:104`、`tests/powershell.rs:204`（`PowerShellToolOptions`）。
  其余 `BashToolOptions`/`PowerShellToolOptions` 字面量都带 `..Default::default()` 或
  `..BashToolOptions::default()`（已 grep 全仓核对）。
- `kiana-durable`（`src/tools/bash.rs`、`tests/fixtures/tools_schemas.json`）与
  `kiana-extensions/tests/fixtures/virtual/tool_cases.json` 是独立实现/JS 虚拟模块金样，
  不消费 `kiana-tools` 的定义，**本切片不改**。
- 既有设置/描述断言：`tests/tool_definitions_golden.rs` 的 `all_tool_definitions_match_...`、
  `descriptions_are_the_verbatim_ts_texts`、`every_definition_has_an_object_parameter_schema_...`；
  `tests/bash.rs` 的 `timeout_validation_matches_ts`、golden 行为 fixture 不涉及描述文本。
- 测试环境：`jq` 在 `/usr/bin/jq`；`cargo fmt --check -p kiana-tools` 零输出，
  `-p kiana-session` 有 2 处既有 `Diff in`（`src/agent_session/core_init.rs:120`、`:838`），
  本切片不得新增。本机默认 Bubblewrap 后端有 NETLINK_ROUTE 问题，新测试必须显式
  `create_local_bash_operations(None)` 避沙箱。

## 设计决定

### D1 `TimeoutPolicy`（`crates/kiana-tools/src/bash.rs`）

放在 `resolve_timeout_ms` 之前；文件顶部新增 `use kiana_config::settings::ShellSettings;`。

```rust
/// shell 超时策略（毫秒）：默认值来自 `shell.defaultTimeoutMs`，
/// 上限来自 `shell.maxTimeoutMs`。
///
/// 工具构造时解析一次（[`TimeoutPolicy::from_shell_settings`]），之后每次调用在
/// spawn 前把**生效值**注入 `BashExecOptions.timeout`（秒）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeoutPolicy {
    /// 未提供 `timeout` 参数时使用的默认值（毫秒）。
    pub default_ms: u64,
    /// 显式 `timeout` 允许的上限（毫秒）。
    pub max_ms: u64,
}

impl Default for TimeoutPolicy {
    fn default() -> Self {
        Self::builtin()
    }
}

impl TimeoutPolicy {
    /// 内置默认（与 `ShellSettings::defaults` 同源：120000/600000）。
    pub fn builtin() -> Self {
        let settings = ShellSettings::defaults(std::path::Path::new(""));
        Self {
            default_ms: settings.default_timeout_ms,
            max_ms: settings.max_timeout_ms,
        }
    }

    /// 从生效的 `ShellSettings` 构造。
    ///
    /// `kiana_config` 的解析流程已把 `0` 与 `default > max` 回落为默认值；这里再做
    /// 一层防御，保证策略永远可用（畸形设置不能让 shell 工具无法执行）。
    pub fn from_shell_settings(settings: &ShellSettings) -> Self {
        let builtin = Self::builtin();
        let max_ms = if settings.max_timeout_ms == 0 {
            builtin.max_ms
        } else {
            settings.max_timeout_ms
        };
        let default_ms = if settings.default_timeout_ms == 0 || settings.default_timeout_ms > max_ms {
            builtin.default_ms.min(max_ms)
        } else {
            settings.default_timeout_ms
        };
        Self { default_ms, max_ms }
    }
}
```

### D2 `resolve_timeout_ms_with_policy`

紧邻 `resolve_timeout_ms`，返回**裸 `f64`（毫秒，恒为生效值）**：

```rust
/// 按策略解析生效超时（毫秒）：`None` 使用 `policy.default_ms`；显式值按
/// `policy.max_ms` 校验。
///
/// 与 [`resolve_timeout_ms`] 的区别：后者是本地 ops 的**协议校验**（`None` 原样返回、
/// 上限 2^31-1）；本函数是工具层的**策略解析**，返回值恒为实际下传的超时。
pub fn resolve_timeout_ms_with_policy(
    timeout: Option<f64>,
    policy: &TimeoutPolicy,
) -> Result<f64, BashOperationError> {
    match timeout {
        None => Ok(policy.default_ms as f64),
        Some(seconds) => {
            if !seconds.is_finite() || seconds <= 0.0 {
                return Err(BashOperationError::new(
                    "Invalid timeout: must be a finite number of seconds",
                ));
            }
            let timeout_ms = seconds * 1000.0;
            if timeout_ms > policy.max_ms as f64 {
                return Err(BashOperationError::new(format!(
                    "Invalid timeout: maximum is {} seconds",
                    js_number_text(policy.max_ms as f64 / 1000.0)
                )));
            }
            Ok(timeout_ms)
        }
    }
}
```

`resolve_timeout_ms` 与两个常量、`js_number_text` 一律不动。

### D3 `ShellExecute` 注入生效值

- `ShellExecute` 增加字段 `timeout_policy: TimeoutPolicy`（默认策略由工厂填）。
- 把 `let timeout = input.timeout;` 替换为：

```rust
            // 工具层策略：缺省用 shell.defaultTimeoutMs，显式值按 shell.maxTimeoutMs 校验；
            // 非法值在 spawn 前失败，错误文案与本地 ops 的协议错误逐字一致。
            let timeout = Some(
                resolve_timeout_ms_with_policy(input.timeout, &self.timeout_policy)
                    .map_err(|error| tool_error(error.message))?
                    / 1000.0,
            );
```

- `create_shell_tool_definition` 里在构造 `ToolDefinition` 之前取
  `let timeout_policy = options.timeout_policy.unwrap_or_default();`，`ShellExecute`
  字面量补 `timeout_policy`。

ms→s 用 `/ 1000.0`；AC 的关键值（1.0、900.0、30_000.0）都精确，报告第 4 节说明
一般小数可能有一位误差。

### D4 schema 与描述随策略

- 新增 `fn timeout_seconds_text(ms: u64) -> String { js_number_text(ms as f64 / 1000.0) }`。
- `fn bash_parameters_schema(policy: &TimeoutPolicy) -> JsonValue`：timeout 描述改为

```rust
"timeout": {
    "type": "number",
    "description": format!(
        "Timeout in seconds (optional, default {}, maximum {})",
        timeout_seconds_text(policy.default_ms),
        timeout_seconds_text(policy.max_ms)
    )
}
```

  `command` 的描述与 `required` 不动。
- 工厂 description 尾句改为
  `"Optionally provide a timeout in seconds (default {default}, maximum {maximum})."`
  （`format!` 增加两个 `timeout_seconds_text(...)` 参数）。
- 新增 bash 单测 `schema_timeout_text_uses_js_number_formatting`：默认策略的 timeout
  描述精确为 `"Timeout in seconds (optional, default 120, maximum 600)"`；
  `TimeoutPolicy { default_ms: 300_000, max_ms: 1_800_000 }` 时为
  `"Timeout in seconds (optional, default 300, maximum 1800)"`。

### D5 选项透传与再导出

- `BashToolOptions` 加 `pub timeout_policy: Option<TimeoutPolicy>`：`Default` 里 `None`；
  手写 `Debug` 加 `.field("timeout_policy", &self.timeout_policy)`。
- `PowerShellToolOptions` 同样加字段（`Default` = `None`、`Debug` 加一行），
  `create_power_shell_tool_definition` 的完整 `BashToolOptions` 字面量补
  `timeout_policy: options.timeout_policy,`。
- `index.rs:78` 的 `pub use crate::bash::{...}` 增加 `TimeoutPolicy`（按字母序放在
  `ShellToolConfig` 之后）。
- `tests/powershell.rs:104`、`:204` 两个穷尽字面量补 `timeout_policy: None,`。

### D6 会话接线（`crates/kiana-session/src/agent_session/builtin_tools.rs`）

把 `let shell_path = self.settings_manager.get_shell_path();` 替换为：

```rust
        let shell_settings = self.settings_manager.get_shell_settings();
        let shell_path = shell_settings.path.clone();
        let timeout_policy = kiana_tools::bash::TimeoutPolicy::from_shell_settings(&shell_settings);
```

bash 与 powershell 选项各加 `timeout_policy: Some(timeout_policy),`（`Copy`，两处复用）。
`get_shell_path()` 内部本就调用 `get_shell_settings()`，解析成本不变。其余字段不动。

### D7 集成测试（新建 `crates/kiana-tools/tests/shell_timeout.rs`）

文件头模块文档用中文说明：覆盖 AC04/AC05/AC06/AC16 的 timeout 部分；真实本地 ops
用 `create_local_bash_operations(None)` 显式避沙箱；记录型 ops 包装真实 ops 以观察
`BashExecOptions.timeout`。

```rust
//! WP05-S2：shell 默认/上限超时与 Bash 工具 schema（AC04/AC05/AC06/AC16）。
//!
//! 证据分三类：
//! - `ShellExecute::execute` 在 spawn 前把生效秒数写进 `BashExecOptions.timeout`；
//! - 显式 timeout 按 `shell.maxTimeoutMs` 校验，超限在 spawn 前失败且文案精确；
//! - `LocalShellOperations::exec` 仍只做协议校验、不注入默认值。

mod search_shell_test_support;

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kiana_config::settings::{SettingsManager, ShellSettings};
use kiana_ext_api::BoxFuture;
use kiana_ext_api::tool_result::{BashExecOptions, BashExecResult, BashOperations};
use kiana_ext_api::tool_types::ToolDefinition;
use kiana_tools::bash::{
    BashToolOptions, TimeoutPolicy, create_bash_tool_definition, create_local_bash_operations,
    resolve_timeout_ms, resolve_timeout_ms_with_policy,
};
use serde_json::json;
use tempfile::TempDir;

use search_shell_test_support::{TestContext, execute, text_output};

/// 临时项目目录 + 由 settings 真实解析出的策略。
struct PolicyFixture {
    _temp: TempDir,
    cwd: PathBuf,
    policy: TimeoutPolicy,
}

/// 在临时 `cwd/.kiana/settings.json` 写 `shell.defaultTimeoutMs/maxTimeoutMs`，
/// 经 `SettingsManager` 解析后构造策略（与 `builtin_tools` 接线同一条路径）。
fn policy_fixture(default_ms: u64, max_ms: u64) -> PolicyFixture {
    let temp = TempDir::new().expect("temp dir");
    let agent_dir = temp.path().join("agent");
    let cwd = temp.path().join("project");
    std::fs::create_dir_all(&agent_dir).expect("agent dir");
    std::fs::create_dir_all(cwd.join(".kiana")).expect("project settings dir");
    let value = json!({ "shell": { "defaultTimeoutMs": default_ms, "maxTimeoutMs": max_ms } });
    std::fs::write(
        cwd.join(".kiana/settings.json"),
        kiana_json::js_object::stringify(&value),
    )
    .expect("write project settings");
    let manager = SettingsManager::create(
        cwd.to_str().expect("utf-8 cwd"),
        agent_dir.to_str().expect("utf-8 agent dir"),
    );
    let policy = TimeoutPolicy::from_shell_settings(&manager.get_shell_settings());
    PolicyFixture { _temp: temp, cwd, policy }
}

/// 记录每次 exec 收到的 `timeout` 与调用次数，再委托给真实本地操作。
struct RecordingOps {
    inner: Arc<dyn BashOperations>,
    timeouts: Arc<Mutex<Vec<Option<f64>>>>,
    calls: Arc<AtomicUsize>,
}

impl RecordingOps {
    fn new() -> Self {
        Self {
            inner: create_local_bash_operations(None),
            timeouts: Arc::new(Mutex::new(Vec::new())),
            calls: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn timeouts(&self) -> Vec<Option<f64>> {
        self.timeouts.lock().expect("timeouts").clone()
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl BashOperations for RecordingOps {
    fn exec<'a>(
        &'a self,
        command: &'a str,
        cwd: &'a str,
        options: BashExecOptions<'a>,
    ) -> BoxFuture<'a, Result<BashExecResult, Box<dyn std::error::Error + Send + Sync>>> {
        self.timeouts
            .lock()
            .expect("timeouts")
            .push(options.timeout);
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.inner.exec(command, cwd, options)
    }
}

fn fixture_definition(fixture: &PolicyFixture, operations: Arc<dyn BashOperations>) -> ToolDefinition {
    create_bash_tool_definition(
        fixture.cwd.to_string_lossy().into_owned(),
        Some(BashToolOptions {
            operations: Some(operations),
            expose_session_environment: false,
            timeout_policy: Some(fixture.policy),
            ..BashToolOptions::default()
        }),
    )
}
```

11 个用例（名字即 AC 要求的名字）：

1. `missing_timeout_uses_default`：`policy_fixture(1000, 600_000)`；`RecordingOps`
   包装真实 ops；执行 `json!({"command": "sleep 2"})`：
   - 结果为 `Err`，`error.message` 精确 `Command timed out after 1 seconds`；
     `!error.message.contains("timeout:0")`；`recorded.timeouts() == vec![Some(1.0)]`；
     `recorded.calls() == 1`；`elapsed < Duration::from_secs(5)`。
   - `#[cfg(unix)]`：有界重试（≤8 次、每次 50ms）跑
     `pgrep -f "sleep 2"`，最终必须非成功（进程已随超时被杀）。
2. `effective_seconds_passed_to_operations`：`policy_fixture(1000, 600_000)`，
   `echo hi` 成功，`recorded.timeouts() == vec![Some(1.0)]`（精确相等），
   `text_output(&result).contains("hi")`。
3. `resolve_uses_builtin_default`：`TimeoutPolicy::default()` 的
   `default_ms == 120_000`、`max_ms == 600_000`；
   `resolve_timeout_ms_with_policy(None, &policy).unwrap() == 120_000.0`。
4. `invalid_default_falls_back_to_builtin`：
   - settings 层：临时项目写 `{"shell": {"defaultTimeoutMs": 0}}`，
     `get_shell_settings()` 的 `default_timeout_ms == 120_000`、`max_timeout_ms == 600_000`；
     `from_shell_settings` 得 120_000/600_000。
   - 直接构造：`ShellSettings::defaults(Path::new(""))` 改
     `default_timeout_ms = 0` → 120_000；再改为 900_000（> max 600_000）→ 120_000、
     `max_ms == 600_000`。
5. `fast_command_not_killed`：`policy_fixture(1000, 600_000)`，`true` 成功，
   `is_error` 不是 `Some(true)`，`structured_content["exit_code"] == 0`，
   `recorded.timeouts() == vec![Some(1.0)]`，文本不含 `timed out`。
6. `direct_exec_keeps_no_default`：
   - `resolve_timeout_ms(None).unwrap() == None`；
   - `create_local_bash_operations(None)` 直接 `exec("sleep 0.8", cwd,
     BashExecOptions { on_data, signal: None, timeout: None, env: None })`（`on_data`
     用 `let on_data = |_: &[u8]| {};`），外面套
     `tokio::time::timeout(Duration::from_millis(200), exec)`，**必须外层超时**；
   - 随后 `tokio::time::sleep(Duration::from_millis(900)).await` 让子进程自然退出。
7. `explicit_timeout_over_max_rejected`：`policy_fixture(120_000, 600_000)`；
   marker = `fixture.cwd.join("marker")`，命令
   `format!("sh -c 'touch {}'", marker.display())` + `"timeout": 900`：
   `error.message == "Invalid timeout: maximum is 600 seconds"`、
   `recorded.calls() == 0`、`!marker.exists()`；再 `"timeout": 600` + `true` 成功；
   再 `"timeout": 600.0001` 拒绝、同文案、`recorded.calls()` 仍为 1。
8. `max_timeout_from_settings`：`policy_fixture(120_000, 1_800_000)`；
   `timeout: 900` + `true` 成功、`recorded.timeouts() == vec![Some(900.0)]`；
   `timeout: 1801` 报 `Invalid timeout: maximum is 1800 seconds`。
9. `timeout_unit_conversion`：`TimeoutPolicy { default_ms: 120_000, max_ms: 1_800_000 }`；
   `resolve_timeout_ms_with_policy(Some(900.0), &policy)` 的值满足
   `899_999.999 < value && value < 900_000.001`，且 `== 900_000.0`。
10. `invalid_timeout_text_unchanged`：`policy_fixture(1000, 600_000)`；对
    `0`、`-1`、`null`、`"5"` 四个参数依次执行 `true`，均 `Err`，`error.message` 逐字
    `Invalid timeout: must be a finite number of seconds`；`recorded.calls() == 0`。
11. `timeout_unit_compat`：`resolve_timeout_ms_with_policy(Some(30.0),
    &TimeoutPolicy::default()).unwrap() == 30_000.0`。

注意点（写进测试注释）：

- AC04 文本里的 `content.starts_with("timeout:1")` 在工具层不可达：工具把 ops 的
  `"timeout:1"` 映射成人类文案。用“recorded == Some(1.0) + 精确的 `Command timed out
  after 1 seconds` + 无 `timeout:0`”作为等价证据（报告第 4 节说明）。
- `pgrep` 只用于确认子进程已退出，带 8×50ms 有界重试（kiana-durable 并发跑同名
  `sleep 2` 时有噪声窗口）。
- 显式 `timeout: 600`/`900` 的 ops 仍会在真实 sleep 前返回（命令是 `true`），
  不会拖慢测试。

### D8 黄金 fixture 与描述测试

`crates/kiana-tools/tests/fixtures/tool-definitions.golden.json` 只允许 4 个 path 变化：

- `/bash/description` 尾句 → `... Optionally provide a timeout in seconds (default 120, maximum 600).`
- `/bash/parameters/properties/timeout/description` → `Timeout in seconds (optional, default 120, maximum 600)`
- `/powershell/description` → 同上尾句
- `/powershell/parameters/properties/timeout/description` → 同上

`crates/kiana-tools/tests/tool_definitions_golden.rs`：

- 模块文档补一句：WP05（ADR-016）起 bash/powershell 的 timeout 描述按生效策略生成，
  fixture 在这 4 个 path 上与 TS 参考实现有意不同，其余仍逐字节一致。
- `descriptions_are_the_verbatim_ts_texts` 改名 `descriptions_match_the_expected_texts`，
  bash/powershell 两条期望串改成新版（`... in seconds (default 120, maximum 600).`）；
  其余 6 条不动。
- 新增用例：

```rust
#[test]
fn shell_description_reflects_timeout_settings() {
    let policy = kiana_tools::bash::TimeoutPolicy {
        default_ms: 300_000,
        max_ms: 600_000,
    };
    let definitions = create_all_tool_definitions(
        "/workspace",
        Some(kiana_tools::index::ToolsOptions {
            bash: Some(kiana_tools::bash::BashToolOptions {
                timeout_policy: Some(policy),
                ..Default::default()
            }),
            powershell: Some(kiana_tools::powershell::PowerShellToolOptions {
                timeout_policy: Some(policy),
                ..Default::default()
            }),
            ..Default::default()
        }),
    );
    for name in [ToolName::Bash, ToolName::PowerShell] {
        let definition = definitions.get(&name).expect("defined");
        assert!(
            definition
                .description
                .contains("Optionally provide a timeout in seconds (default 300, maximum 600)."),
            "{name}: {}",
            definition.description
        );
        assert!(!definition.description.contains("300.0"), "{name}");
        assert!(!definition.description.contains("3e2"), "{name}");
        assert_eq!(
            definition.parameters["properties"]["timeout"]["description"],
            "Timeout in seconds (optional, default 300, maximum 600)"
        );
    }
}
```

- `bash.rs` 单测 `schema_timeout_text_uses_js_number_formatting`（D4）与上面互补：
  一个测 schema 函数的策略入参，一个测整份定义的接线。

### D9 报告

`docs/plans/slices/WP05-S2_result.md` 六节齐全。第 4 节必须写明：

- AC04 的 `content.starts_with("timeout:1")` 在工具层不可达（`"timeout:1"` 只存在于 ops
  协议错误串，工具已映射为 `Command timed out after 1 seconds`），改用“记录到的
  `Some(1.0)` + 精确文案 + 无 `timeout:0`”作为等价证据；
- `resolve_timeout_ms_with_policy` 返回**裸毫秒 `f64`**（不是 `Option`）；AC04 的
  `Some(120_000.0)` 与 AC16 的 `30_000.0` 按“生效毫秒值”理解；
- AC05 的 `timeout_unit_conversion` 文本里 `maxTimeoutMs=600000` 与 900 秒自相矛盾
  （600 秒上限下 900 秒必然被拒），按数值判据用 `max_ms = 1_800_000` 验证
  `value == 900_000.0`；
- `descriptions_are_the_verbatim_ts_texts` 改名为 `descriptions_match_the_expected_texts`
  （ADR-016 后不再逐字对齐 TS），fixture 只动 4 个 path，已用 jq `del(...)` + `cmp`
  机器验证；
- `kiana-durable` 与 `kiana-extensions` 里的旧 timeout 文案属独立实现/JS 金样，不随
  本切片变化。

## 触点表

| 文件 | 动作 |
|---|---|
| `crates/kiana-tools/src/bash.rs` | 改：`TimeoutPolicy`、`resolve_timeout_ms_with_policy`、schema/描述、`ShellExecute`/`BashToolOptions` 字段、单测、模块文档 |
| `crates/kiana-tools/src/powershell.rs` | 改：`PowerShellToolOptions.timeout_policy`（Default/Debug/透传） |
| `crates/kiana-tools/src/index.rs` | 改：再导出 `TimeoutPolicy` |
| `crates/kiana-tools/tests/shell_timeout.rs` | 新建：11 个用例 |
| `crates/kiana-tools/tests/tool_definitions_golden.rs` | 改：改名、两条描述、新用例、模块文档 |
| `crates/kiana-tools/tests/fixtures/tool-definitions.golden.json` | 改：仅 4 个 path |
| `crates/kiana-tools/tests/powershell.rs` | 改：两个穷尽字面量补字段 |
| `crates/kiana-session/src/agent_session/builtin_tools.rs` | 改：策略接线 |
| `docs/plans/slices/WP05-S2_result.md` | 新建：报告 |

## 本切片不做

- 不改 `resolve_timeout_ms`、`MAX_TIMEOUT_MS`/`MAX_TIMEOUT_SECONDS` 与 ops 的
  `timeout:<秒>` 协议串。
- 不改 `kiana-durable`、`kiana-extensions` 的独立实现与 fixture。
- 不改 `resolve_timeout_ms` 的 `Option` 返回语义，也不给 `LocalShellOperations` 加默认值。
- 不改 `shell.snapshot.*`、`shell.maxOutputChars`、`shell.persistCwd` 等其他设置。
- 不新增依赖、不改 `Cargo.toml`/`Cargo.lock`。
- 不改 `schemas/`、`docs/implementation/`、`reference_project/`、`CLAUDE.md`、
  `ARCHITECTURE.md`、`docs/plans/plan/`。
- 不删除既有测试、不加 `#[ignore]`、不放宽既有断言。

## 硬性约束

- **不升级、不新增依赖**：`Cargo.toml`/`Cargo.lock` 不得有任何变化。`kiana-tools` 已含
  `kiana-config`、`kiana-json`、`kiana-core`、`kiana-ext-api`、`kiana-agent-core`、
  `kiana-session-core`、`serde_json`、`indexmap`、`tempfile`（集成测试可直接用主依赖）；
  `kiana-session` 已依赖 `kiana-tools`。任何一处出现 `Cargo.lock` 变化即为失败。
- **禁止用 `cargo fmt` 修改文件**，只能 `cargo fmt --check -p <crate>`；不要重排无关代码。
  fmt 基线：`kiana-tools` 必须零输出；`kiana-session` 有 2 处既有 `Diff in`
  （`src/agent_session/core_init.rs:120`、`src/agent_session/core_init.rs:838`），
  本切片**不得新增**，也不得顺手“修掉”这 2 处。
- 不修改 `reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`、`docs/implementation/`、
  `docs/plans/`（本切片任务书/报告除外）、`schemas/`。
- 不删除既有测试、不加 `#[ignore]`、不放宽既有断言。`tests/tool_definitions_golden.rs`
  允许把 `descriptions_are_the_verbatim_ts_texts` **改名**并更新 bash/powershell 两条
  期望串（ADR-016），其余 6 条描述断言与全部结构断言不得放宽。
- 写入磁盘的 JSON 必须走 `kiana-json`：新测试里写项目设置用
  `kiana_json::js_object::stringify`。工具 schema 本身继续用既有 `serde_json::json!`
  （与现状一致，不经磁盘）。
- 单线程事件循环：本切片不涉及 `spawn_local`/`Rc`/`RefCell`，新增测试用
  `#[tokio::test]` 即可；不要引入线程或 `Send` 改造。
- **测试不得在 `ENV_LOCK` 之外改进程环境变量**；新增测试不要调用 `std::env::set_var`。
- 本地 ops 一律显式 `create_local_bash_operations(None)`，避开本机 Bubblewrap 后端的
  NETLINK_ROUTE 问题；测试不得依赖默认沙箱路径。
- `LocalShellOperations::exec` 的 `resolve_timeout_ms` 调用与 `timeout:<秒>` 协议串
  保持原样；不得给 ops 层加默认值。
- 不执行 `git commit`/`git push`/`git stash`/`git reset`；所有变更留在工作区。
- 本切片允许改动的文件仅限：
  - `crates/kiana-tools/src/bash.rs`
  - `crates/kiana-tools/src/powershell.rs`
  - `crates/kiana-tools/src/index.rs`
  - `crates/kiana-tools/tests/shell_timeout.rs`（新建）
  - `crates/kiana-tools/tests/tool_definitions_golden.rs`
  - `crates/kiana-tools/tests/fixtures/tool-definitions.golden.json`
  - `crates/kiana-tools/tests/powershell.rs`
  - `crates/kiana-session/src/agent_session/builtin_tools.rs`
  - `docs/plans/slices/WP05-S2_result.md`（报告本身）
- 修改文件里不得顺手重构无关代码。若确需越界，在报告第 4 节说明理由与必要性。

## 构建与自检

所有 cargo 命令先设置：

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
```

按顺序执行并把原始结果贴进报告：

```bash
cargo check -p kiana-tools -p kiana-session
cargo nextest run -p kiana-tools --test shell_timeout
cargo nextest run -p kiana-tools --test tool_definitions_golden
cargo nextest run -p kiana-tools --test bash
cargo nextest run -p kiana-tools --test powershell
cargo nextest run -p kiana-tools --test index
cargo nextest run -p kiana-tools --lib
cargo nextest run -p kiana-session --lib builtin_tools
cargo fmt --check -p kiana-tools
cargo fmt --check -p kiana-session
cargo clippy -p kiana-tools -p kiana-session
git diff --stat
git status --short
```

黄金 fixture 的“只动 4 个 path”用机器检查（不要凭肉眼）：

```bash
git show HEAD:crates/kiana-tools/tests/fixtures/tool-definitions.golden.json > /tmp/tool-definitions.base.json
jq 'del(.["bash"]["description"],
        .["bash"]["parameters"]["properties"]["timeout"]["description"],
        .["powershell"]["description"],
        .["powershell"]["parameters"]["properties"]["timeout"]["description"])' \
  crates/kiana-tools/tests/fixtures/tool-definitions.golden.json > /tmp/tool-definitions.stripped.json
jq 'del(.["bash"]["description"],
        .["bash"]["parameters"]["properties"]["timeout"]["description"],
        .["powershell"]["description"],
        .["powershell"]["parameters"]["properties"]["timeout"]["description"])' \
  /tmp/tool-definitions.base.json > /tmp/tool-definitions.base.stripped.json
cmp /tmp/tool-definitions.base.stripped.json /tmp/tool-definitions.stripped.json && echo "ONLY_EXPECTED_PATHS_CHANGED"
```

（`jq` 输出格式差异不影响结论：两个输入走同一 `jq` 过滤，`cmp` 比的是两边过滤后的字节。）

说明：

- `cargo fmt --check -p kiana-tools` 必须零输出；`-p kiana-session` 的 `Diff in` 必须仍是
  2 处且文件集合不变。
- `cargo check`/`clippy` 不得出现 error；既有 warning 可以保留，但不得新增本切片引入的
  warning。
- 已知 flake：`kiana-interactive import_reports_a_missing_file_as_a_non_fatal_error`
  （不在本切片运行的测试二进制里）。如遇其他时序失败，先重试两次并如实记录；
  不要改测试或放宽断言。
- 不要运行 `cargo test --workspace`（体积与耗时）；全量门禁由 Claude 执行。

## 完成定义

- `TimeoutPolicy`（`default_ms`/`max_ms`）落在 `crates/kiana-tools/src/bash.rs` 并公开
  导出到 `kiana_tools::bash`；`TimeoutPolicy::default()` = 120000/600000；
  `from_shell_settings` 对 0 / default>max / max=0 防御式回落。
- `resolve_timeout_ms_with_policy` 返回裸毫秒 `f64`：`None → default_ms`；
  非法值文案逐字 `Invalid timeout: must be a finite number of seconds`；
  超限文案逐字 `Invalid timeout: maximum is {max 秒} seconds`；`resolve_timeout_ms`
  行为不变。
- `ShellExecute::execute` 在 spawn 前把生效秒数写入 `BashExecOptions.timeout`
  （`missing_timeout_uses_default` 与 `effective_seconds_passed_to_operations` 记录到
  精确 `Some(1.0)`）；非法/超限值在 spawn 前失败，ops 调用次数为 0。
- `LocalShellOperations` 直连路径仍是“不注入默认值”（`direct_exec_keeps_no_default`）。
- schema 的 timeout 描述为 `Timeout in seconds (optional, default 120, maximum 600)`
  （默认策略），工具描述尾句为
  `Optionally provide a timeout in seconds (default 120, maximum 600).`；
  自定义 300000/600000 时描述为 `default 300`（`schema_timeout_text_uses_js_number_formatting`
  与 `shell_description_reflects_timeout_settings` 通过）。
- `crates/kiana-tools/tests/shell_timeout.rs` 的 11 个用例全部通过：
  `missing_timeout_uses_default`、`effective_seconds_passed_to_operations`、
  `resolve_uses_builtin_default`、`invalid_default_falls_back_to_builtin`、
  `fast_command_not_killed`、`direct_exec_keeps_no_default`、
  `explicit_timeout_over_max_rejected`、`max_timeout_from_settings`、
  `timeout_unit_conversion`、`invalid_timeout_text_unchanged`、`timeout_unit_compat`。
- 黄金 fixture 只变化 4 个 path（jq + cmp 输出 `ONLY_EXPECTED_PATHS_CHANGED`）；
  `tool_definitions_golden` 全部用例通过；`tests/bash.rs`、`tests/powershell.rs`、
  `tests/index.rs`、`--lib` 全部通过（既有 timeout 用例不受影响）。
- `builtin_tools.rs` 用 `get_shell_settings()` 接线：bash 与 powershell 选项都带
  `timeout_policy: Some(...)`；`cargo nextest run -p kiana-session --lib builtin_tools`
  通过。
- `cargo check`/`cargo clippy` 两个 crate 通过；fmt 基线不退化；`Cargo.lock` 无变化。
- 报告六节齐全，第 4 节写明 D9 要求的五处取舍。
