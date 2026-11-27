# WP05-S8：旧格式兼容、headless 验收与 shell 运行时文档

## 目标

实现 WP05（shell runtime）最后一片 S8，对应 `docs/plans/plan/WP05-shell-runtime.md` 的 AC16–AC19。本切片不新增产品行为，只交付三组回归测试、一个字节 golden、一篇运行时文档，以及 §4/附录 A 两处架构说明；生产代码如有真实缺陷，按“最小修复”处理并在报告列出。

### AC16 旧格式兼容（场景）

1. **旧 settings**：`agent/settings.json` 只有 `{"shellPath":"/opt/bash","shellCommandPrefix":"set -x"}`（无 `shell` 键）。
   - `SettingsManager::create(project, agent)` 后 `drain_errors()` 为空（旧键只产生 Warning，不产生 Error）。
   - `get_shell_settings().path == Some("/opt/bash")`、`command_prefix == Some("set -x")`。
   - `get_shell_path() == Some("/opt/bash")`。
   - `shell_settings_diagnostics()` 恰好 2 条，均为 `DiagnosticKind::Warning`，顺序 path → prefix，文案精确为
     `"shellPath is deprecated; use shell.path"` 与 `"shellCommandPrefix is deprecated; use shell.commandPrefix"`。
   - 用该 manager 启动会话成功（`create_harness` + `settings_manager` 注入）。
2. **迁移备份与回滚**：已由 S1 的 `settings_migrations.rs::shell_migration_backup_and_rollback` / `shell_migration_is_idempotent` 覆盖，本切片只回归，不在 S8 新增；回滚演练步骤写进 `docs/shell-runtime.md`。
3. **旧 session resume**：手写 v1 会话文件（首行 `{"type":"session","id":"old-session","cwd":<fixture.cwd>}`，无 `version`），`SessionManager::open` 后 `create_agent_session(cwd: None)`：
   - `session_cwd()` 精确等于记录的 cwd 字符串；bash `pwd` 的真实路径（canonicalize 后）等于该 cwd。
   - bash `cd sub` 后 `session_cwd()` 的 canonicalize 等于 `<cwd>/sub`。
   - `dispose()` 后重新 `open`（`cwd_override=None`）+ `create_agent_session(cwd: None)`：`session_cwd()` 仍等于记录的 cwd，首条 `pwd` 在项目目录（persistCwd 不跨 resume 恢复）。
   - `open` 对 v1 会立即迁移并重写文件，这是既有行为，不在本切片修改。
4. **旧 journal**：只有必填字段、无 `terminal`/`pid`/`workBacked`/`workId`/`runId` 的后台记录 JSON 可反序列化且默认值正确；`list` 可读；`sweep_and_prune(Some("parent"), 7*DAY)` 对旧记录判定正确（无 pid 的 running 记录被终态化为 `Interrupted` / `reason=="process_lost"`，过期已投递终态记录被清理输出，未终态记录保留）。
5. **旧 transcript 超时**：`shell_timeout.rs::timeout_unit_compat` 已覆盖 `timeout: 30` 仍为 30 秒，本切片只回归。

### AC17 落盘字节稳定

- `set_shell_login(true)` 落盘与 `crates/kiana-config/tests/fixtures/settings/shell_write_golden.json` 逐字节相等；重复写入字节不变——已由 S1 的 `shell_settings.rs::shell_write_byte_golden` / `shell_write_is_idempotent` 覆盖，本切片只回归。
- **新增**：`details.shellDiagnostics` 的 `ToolResultMessage` 经 `kiana_json::stringify(&serde_json::to_value(&message)?)` 与新增 fixture `crates/kiana-tools/tests/fixtures/shell_diagnostics_golden.json` 逐字节相等。
- 元素类型是 `kiana_ext_api::tool_types::ShellToolDiagnostic`（字段 `kind` serde 写为 `type`，值 `"warning"`；`message` 为字符串）。
- 禁止用 `stringify` + `sort_js_keys` 写 settings（会破坏插入序 golden）。

### AC18 完成定义（DoD）

- AC01–AC19 全部通过；`shell_compat`、`shell_headless`、`shell_diagnostics` 三组新用例全绿；五个 crate（kiana-config、kiana-tools、kiana-core、kiana-session、kiana-permissions）零失败。
- 每个 nextest 选择器先 `cargo nextest list ... -E 'test(<name>)'` 确认匹配数 > 0。
- clippy 五个 crate 无**新增** warning（开工前落基线，收尾逐行对比）。
- `cargo fmt --check` 只校验不修改；新 Rust 文件必须 rustfmt-clean，既有基线不增加（见 tail 的基线数字）。
- 文档：新增 `docs/shell-runtime.md`；`ARCHITECTURE.md` 仅 §4 新增一小节、附录 A 加一行；`schema.rs` 头注释与 `config_schemas.rs` 的 65/63 计数**只核验不回改**；`docs/implementation/kiana-v1/SPEC-V1.1-DELTA.md` 无 shell 章节，报告写“无需改”。
- `git status --porcelain` 只含本切片声明文件；`find crates -name '*.snap.new'` 为空；`Cargo.lock` 零差异。

### AC19 headless（无 UI）验收

- `create_harness`（`HarnessOptions { settings: Some(settings_from_json(json!({"permissions":{"mode":"bypass"},"shell":{"snapshot":{"enabled":false},"login":false}}))), continuity_disabled: true, .. }`）不依赖任何 UI：
  - bash 调用后 `prompt` 成功；`get_tool_result(&harness, "bash")` 的 `is_error == false`、文本含 `ok`、**`details == None`**（注意：`Some(Value::Null)` 表示显式 null，不能当作 None）。
  - `harness.session.session_cwd()` 等于 `harness.temp_dir.path().to_string_lossy()`。
  - `snapshot.enabled=false` + `login=false` 仍可执行命令。
  - 快照注入失败 + `snapshot.enabled=true` 时 `details["shellDiagnostics"]` 长度 1、`[0]["type"]=="warning"`、消息含 `"shell snapshot unavailable; falling back to login shell"`、content 不包含该诊断文本、`is_error == false`。
  - 无 UI 启动仍调后台 sweep：本切片用 `harness.session.sweep_background_tasks().await.expect("sweep").is_none()` 验证接口可用（无 manager 时返回 `Ok(None)`）。
- `cargo tree -p kiana-session --edges normal | grep -c kiana-interactive || true` 输出 `0`（kiana-session 不依赖 kiana-interactive）。

### 验证命令（codex 必须逐条跑并在报告贴结果）

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
cargo build -p kiana-env
cargo check -p kiana-session --tests
cargo check -p kiana-tools --tests
cargo nextest list -p kiana-session --test shell_compat
cargo nextest list -p kiana-session --test shell_headless -E 'test(headless_shell_smoke)'
cargo nextest list -p kiana-tools --test shell_diagnostics -E 'test(shell_diagnostics_byte_golden)'
cargo nextest run -p kiana-session --test shell_compat
cargo nextest run -p kiana-session --test shell_headless
cargo nextest run -p kiana-tools --test shell_diagnostics
```

## 背景与现状（已核实，直接照用，不要重新猜）

### 兼容测试需要的 API

- `SettingsManager::create(cwd: &str, agent_dir: &str) -> Self`（`crates/kiana-config/src/settings/mod.rs:1805`）；`drain_errors() -> Vec<SettingsError>`（:2930，`SettingsError` **没有** kind 字段）；`get_shell_settings() -> ShellSettings`、`get_shell_path() -> Option<String>`、`shell_settings_diagnostics() -> Vec<SettingsDiagnostic>`（:3994–3996）。
- 诊断生成处 `get_shell_settings_with_diagnostics()`（:3999–4021）：先 path 后 prefix；文案见上；类型 `kiana_config::settings::{DiagnosticKind, SettingsDiagnostic}`（`DiagnosticKind::{Info, Warning, Error}`），`SettingsDiagnostic` 有 `kind` 与 `message` 公共字段。
- `ShellSettings` 公共字段：`path: Option<String>`、`command_prefix: Option<String>`、`login: bool`、`persist_cwd: bool`、`default_timeout_ms`、`max_timeout_ms`、`max_output_chars`、`snapshot`。
- `kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session}`；`CreateAgentSessionOptions` 有 `#[derive(Default)]`，字段含 `cwd/agent_dir/model/model_runtime/settings_manager/session_manager/resource_loader/...`；导入先例 `crates/kiana-session/tests/sdk_session_manager.rs:6`。
- `SessionManager::open(path: &str, session_dir: Option<&str>, cwd_override: Option<&str>) -> Result<Self, _>`；v1（无 `version`）会被迁移并**立即重写**文件；header-only 会话文件合法，先例 `tests/agent_session_runtime.rs:250-280` 用 `format!("{}\n", json!({...}))` + `std::fs::write`。
- `session_support`：`run()`（LocalSet）、`sdk_fixture(settings: Option<Settings>) -> SdkFixture`、`empty_loader(cwd, agent_dir, &SettingsManager) -> Arc<dyn ResourceLoader>`、`settings(serde_json::Value) -> Settings`。`SdkFixture { engine, temp_dir, cwd: String, agent_dir: String, faux, model_runtime, settings_manager, auth_storage, models }`，`model(Some("faux-1"))`，`cleanup()` 为空。`sdk_fixture` 已创建 `cwd=temp_dir/project` 与 `agent_dir=temp_dir/agent` 两个目录。
- `common`：`HarnessOptions` 有 `#[derive(Default)]`，`settings_manager` 优先于 `settings`；字段含 `continuity_disabled: bool`。`create_harness(options) -> Harness`（:423）自建 tempdir 作为 cwd。`Harness { session, agent, settings_manager, faux, events, temp_dir, ... }`；`Harness.cleanup()`（:344）只调 `session.dispose()`。`settings_from_json(value) -> Settings`（:895）；`get_tool_result(&harness, "bash") -> ToolResultMessage`（:133）；`faux_text_response(impl Into<String>)`（:731）。两个测试辅助模块都在文件头 `#![allow(dead_code)]`，可整模块引入。
- `AgentSession::prompt(text: String, options: PromptOptions)`（`session_queue.rs:145`），`PromptOptions` 导入路径 `kiana_session::agent_session::PromptOptions`；`session_cwd()`（`accessors.rs:119`）；`dispose()`。
- bash 工具调用模板（`sdk_session_manager.rs:110-133`）：
  ```rust
  let bash = session.state().tools.into_iter().find(|tool| tool.name == "bash").expect("bash tool");
  let result = (bash.execute).execute("test", json!({ "command": "pwd" }), None, None).await.expect("bash");
  let output = tool_output_text(&result);
  ```
  `tool_output_text` 过滤 `UserContentBlock::Text(text) => Some(text.text.clone())` 后 `join("")`，测试文件内自备该 helper。

### headless 测试需要的 API

- `bash_step` 逐字来自 `crates/kiana-session/tests/telemetry_wiring.rs:75-85`：
  ```rust
  fn bash_step(command: &str) -> FauxResponseStep {
      let mut args = IndexMap::new();
      args.insert("command".to_string(), json!(command));
      FauxResponseStep::Message(kiana_ai::providers::faux::faux_assistant_message(
          faux_tool_call("bash", args),
          FauxAssistantMessageOptions {
              stop_reason: Some(StopReason::ToolUse),
              ..Default::default()
          },
      ))
  }
  ```
  依赖：`indexmap::IndexMap`、`serde_json::json`、`kiana_ai::providers::faux::{FauxAssistantMessageOptions, FauxResponseStep, faux_tool_call}`、`kiana_ai::types::StopReason`。
- `harness.set_responses(vec![bash_step("printf ok"), faux_text_response("done")])`；`harness.session.prompt("run".to_string(), PromptOptions::default()).await.expect("prompt")`。
- `harness.session.sweep_background_tasks()`（`recovery_api.rs:177`）返回 `Result<Option<SweepReport>, BackgroundTaskError>`，无 manager 时 `Ok(None)`。
- `ToolResultMessage`（`kiana-ai/src/types.rs:1055`）：`role: ToolResultRole`、`tool_call_id`、`tool_name`、`content: Vec<UserContentBlock>`、`details: Option<JsonValue>`、`usage`、`nested_calls`、`is_error`、`timestamp`、`duration_ms`；serde camelCase 且字段序即键序（workspace `serde_json` 开了 `preserve_order`）。`details` 的 `None` 与 `Some(Value::Null)` 语义不同。
- 快照失败注入：session 层没有 `with_command_runner` 注入点；用**不可创建的快照目录**触发同一 `SnapshotFailure::Failed` 分支：先建普通文件 `<blocked>/afile`，再令 `shell.snapshot.dir = "<blocked>/afile/child"`。`create_snapshot_directory` 的 io 错误映射为 `Failed`（`crates/kiana-tools/src/shell_snapshot.rs:188-200`），诊断文案常量 `SNAPSHOT_UNAVAILABLE = "shell snapshot unavailable; falling back to login shell"`（同文件 :18）。断言风格照 `crates/kiana-tools/tests/shell_login.rs:86-98`（`.contains(...)`）。

### 旧 journal 测试需要的 API

- `BackgroundTaskRecord`（`crates/kiana-session/src/background/journal.rs:113-171`，`rename_all="camelCase"`）：
  - 必填：`version`、`taskId`、`parentSessionId`、`parentTurnId`、`tool`、`status`、`terminalSeq`、`outputPath`、`outputBytes`、`outputTruncated`、`notified`、`attempts`、`createdAtMs`、`updatedAtMs`。
  - 可选/默认：`description`、`terminal`、`pid`、`workId`、`runId`（`Option` + `default` + skip-none）；`workBacked`（`bool` + `default` + `skip_serializing_if="std::ops::Not::not"`）。
- `BackgroundTaskStatus` snake_case：`queued/running/completed/failed/cancelled/timed_out/interrupted`；`BackgroundTaskTerminal { status, reason, exit_code, usage, acceptance, finished_at_ms }`。
- `record_is_live`（`background/mod.rs:378`）：pid None → false。sweep 顺序：live → `skipped_live`；终态 → 可能 `renotified`；`work_backed` → `skipped_work_backed`；否则 `record_attempt`（attempts+1）→ resumer 为 None 时 reason `never_started`（Queued）/`process_lost`（Running）→ `terminalize(Interrupted, reason)` 进 `sweep.terminalized`。
- `BackgroundTaskManager::new(BackgroundTaskOptions::new(dir: PathBuf, journal: Arc<dyn BackgroundTaskJournal>, notifier: Arc<dyn BackgroundTaskNotifier>))`；`MemoryTaskJournal::new()`、`RecordingNotifier::new()`；`manager.list(parent_session_id)`、`manager.task(task_id)`、`manager.sweep_and_prune(Some(parent), retention_ms) -> (SweepReport, PruneReport)`。断言与夹具风格照 `crates/kiana-session/tests/background_retention.rs`。

## 设计

### D1 新增 `crates/kiana-session/tests/shell_compat.rs`（3 个用例）

文件头（可按实际使用裁剪 import，但不得留下 unused import 警告）：

```rust
//! WP05-AC16：旧 settings、旧 session、旧 journal 的兼容性回归。
#![allow(clippy::arc_with_non_send_sync)]

mod common;
mod session_support;

use std::io::ErrorKind;
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use kiana_ai::types::UserContentBlock;
use kiana_config::settings::{DiagnosticKind, SettingsManager};
use kiana_json::stringify;
use kiana_session::background::{
    BackgroundTaskJournal, BackgroundTaskManager, BackgroundTaskOptions, BackgroundTaskRecord,
    BackgroundTaskStatus, BackgroundTaskTerminal, MemoryTaskJournal, RecordingNotifier, TaskUsage,
};
use kiana_session::sdk::{CreateAgentSessionOptions, create_agent_session};
use kiana_session_core::session_manager::SessionManager;
use serde_json::json;

use common::{HarnessOptions, create_harness};
use session_support::{empty_loader, run, sdk_fixture, settings};
```

注意：`common` 也有 `run()`，必须**选择性导入**（`use session_support::{...}`、`use common::{...}`），不要 `use common::*;`。

**用例 1 `legacy_settings_load_and_start_session`**（`#[tokio::test]` + `run(async { ... }).await`）：
1. tempdir 下建 `project/`、`agent/`；写 `agent/settings.json` 为字节 `br#"{"shellPath":"/opt/bash","shellCommandPrefix":"set -x"}"#`。
2. `let manager = SettingsManager::create(project_str, agent_str);` 断言：
   - `manager.drain_errors().is_empty()`；
   - `let shell = manager.get_shell_settings();` `shell.path.as_deref() == Some("/opt/bash")`、`shell.command_prefix.as_deref() == Some("set -x")`；
   - `manager.get_shell_path().as_deref() == Some("/opt/bash")`；
   - `let diagnostics = manager.shell_settings_diagnostics();` 长度 2、`all(|d| d.kind == DiagnosticKind::Warning)`、`[0].message`/`[1].message` 精确等于两条文案。
3. `let harness = create_harness(HarnessOptions { settings_manager: Some(manager), ..Default::default() }).await;` 成功即证明会话可启动；`harness.cleanup();`。

**用例 2 `legacy_session_resume_starts_in_the_recorded_cwd`**（`#[tokio::test]` + `run`）：
1. `let fixture = sdk_fixture(Some(settings(json!({"permissions":{"mode":"bypass"},"shell":{"snapshot":{"enabled":false},"login":false}})))).await;`
2. 建 `sessions` 目录与 `Path::new(&fixture.cwd).join("sub")`（`fixture.cwd` 是 `String`）。
3. 写 `sessions/old.jsonl`：首行 `stringify(&json!({"type":"session","id":"old-session","cwd": fixture.cwd.clone()}))` + `"\n"`，用 `std::fs::write`。
4. 第一次 `SessionManager::open(old_file, Some(sessions_dir_str), None).expect(...)`，用 `empty_loader(&fixture.cwd, &fixture.agent_dir, &fixture.settings_manager).await` 装配 `create_agent_session(CreateAgentSessionOptions { agent_dir: Some(fixture.agent_dir.clone()), model: fixture.model(Some("faux-1")), model_runtime: Some(fixture.model_runtime.clone()), settings_manager: Some(fixture.settings_manager.clone()), session_manager: Some(manager), resource_loader: Some(loader), ..Default::default() })`（**不传 `cwd`**，cwd 必须来自会话 header）。
5. 断言 `session.session_cwd() == fixture.cwd`；执行 `pwd`，canonicalize 后等于 `std::fs::canonicalize(&fixture.cwd)`；执行 `cd sub`，再 `pwd`，canonicalize 后等于 `canonicalize(Path::new(&fixture.cwd).join("sub"))`，且 `session.session_cwd()` 的 canonicalize 与之相等。
6. `let session_file = session.session_file().expect("session file"); session.dispose();`，重新 `SessionManager::open(&session_file, Some(sessions_dir_str), None)` + 新 loader + `create_agent_session`（同样不传 `cwd`）；断言 `session_cwd() == fixture.cwd` 且首条 `pwd` 仍在项目目录（persistCwd 不跨 resume）。
7. `dispose()`；`fixture.cleanup();`。

**用例 3 `legacy_background_journal_is_readable_and_pruned_by_retention`**（`#[tokio::test(flavor = "current_thread")]`，无需 `run`）：
1. 最小旧格式 JSON（只有必填字段，`status: "running"`）经 `serde_json::from_value::<BackgroundTaskRecord>(json!({...})).expect(...)`：断言 `description.is_none()`、`terminal.is_none()`、`pid.is_none()`、`!work_backed`、`work_id.is_none()`、`run_id.is_none()`、`terminal_seq == 0`。
2. 建 `TempDir` + `Arc<MemoryTaskJournal>` + `Arc<RecordingNotifier>` + manager（`output_dir` 用 tempdir 路径）。
3. A：`Completed`、`notified: true`、`created_at_ms: 1`、`updated_at_ms: now_ms() - 30*DAY`、`terminal = Some(BackgroundTaskTerminal { status: Completed, reason: None, exit_code: Some(0), usage: TaskUsage::default(), acceptance: None, finished_at_ms: updated_at_ms })`、`output_path = dir/A.output` 并写入 `b"abc"`、`output_bytes = 3`；`journal.save(a.clone()).await`。
4. `manager.list("parent").await.unwrap() == [a.clone()]`；`manager.task("A").await.unwrap() == Some(a.clone())`。
5. R：`Running`、`terminal_seq: 0`、`notified: false`、`terminal: None`、`created_at_ms: 2`、`updated_at_ms` 同 stale、`pid: None`、输出文件 `b"running"`；`journal.save(r.clone()).await`。
6. `let before = now_ms(); let (sweep, prune) = manager.sweep_and_prune(Some("parent"), 7*DAY).await.unwrap(); let after = now_ms();`
   - `sweep.terminalized == ["R"]`；`prune.removed == ["A"]`；`prune.missing.is_empty()`；`prune.removed_bytes == 3`。
   - R 记录：`status == Interrupted`、`terminal.status == Interrupted`、`terminal.reason.as_deref() == Some("process_lost")`、`finished_at_ms` 落在 `[before, after]`。
   - A 的输出文件已删除（`tokio::fs::read` 返回 `ErrorKind::NotFound`）；R 的输出文件保留且内容等于 `b"running"`、`output_bytes` 不变。
   - `manager.task("A").await.unwrap().is_some()`（记录不清）。

建议把记录构造与输出文件写入做成文件内小 helper（如 `save_record(journal, dir, spec)`），减少重复；断言消息用英文短句，注释用中文。

### D2 新增 `crates/kiana-session/tests/shell_headless.rs`（1 个用例，两个 harness）

文件头：`//! WP05-AC19：无 UI 启动下的 shell 执行、诊断与 sweep 接口。` + `#![allow(clippy::arc_with_non_send_sync)]` + `mod common;` + `use common::*;`；本地定义 D1 中给出的 `bash_step` 与 `tool_output_text`（helper 入参为 `&kiana_agent_core::types::AgentToolResult<serde_json::Value>`）。

**唯一用例 `headless_shell_smoke`**（`#[tokio::test]` + `run`），内部顺序建两个 harness：

主路径：
1. `let harness = create_harness(HarnessOptions { settings: Some(settings_from_json(json!({"permissions":{"mode":"bypass"},"shell":{"snapshot":{"enabled":false},"login":false}}))), continuity_disabled: true, ..Default::default() }).await;`
2. `harness.set_responses(vec![bash_step("printf ok"), faux_text_response("done")]);`
3. `harness.session.prompt("run".to_string(), PromptOptions::default()).await.expect("prompt");`
4. `let result = get_tool_result(&harness, "bash");`
   - `!result.is_error`；`tool_output_text`-等价的文本提取（`result.content` 上过滤 `UserContentBlock::Text`）含 `ok`；
   - **`result.details.is_none()`**（AC19 的显式断言，防 `Some(Value::Null)` 回归）。
5. `assert_eq!(harness.session.session_cwd(), harness.temp_dir.path().to_string_lossy().into_owned());`（若类型不符，用 `.as_ref()` 比较）。
6. `assert!(harness.session.sweep_background_tasks().await.expect("sweep").is_none());`
7. `harness.cleanup();`

失败路径：
8. 另建 `tempfile::tempdir()`，写普通文件 `blocked/afile`（内容任意），令 `snapshot_dir = blocked/afile/child`。
9. `create_harness(HarnessOptions { settings: Some(settings_from_json(json!({"permissions":{"mode":"bypass"},"shell":{"snapshot":{"enabled":true,"dir": snapshot_dir_str},"login":false}}))), continuity_disabled: true, ..Default::default() }).await;`
10. 同样 `set_responses` + `prompt`；断言 `is_error == false`、文本含 `ok`、`details` 为 `Some`、`details["shellDiagnostics"].as_array().unwrap().len() == 1`、`[0]["type"] == "warning"`、`[0]["message"].as_str().unwrap().contains("shell snapshot unavailable; falling back to login shell")`、文本不含该诊断文本。
11. `cleanup()`。

不要修改 `common`；两个 harness 共用同一文件顺序创建即可（`create_harness` 可在同一测试里多次调用，既有用例已如此使用）。

### D3 新增 `crates/kiana-tools/tests/shell_diagnostics.rs` 与 fixture

`#[test] fn shell_diagnostics_byte_golden()`：
1. `let details = BashToolDetails { shell_diagnostics: vec![ShellToolDiagnostic::warning("shell snapshot unavailable; falling back to login shell")], ..Default::default() };`
2. 构造 `ToolResultMessage { role: ToolResultRole::ToolResult, tool_call_id: "call-1".to_string(), tool_name: "bash".to_string(), content: vec![UserContentBlock::Text(TextContent { kind_text: TextKind::Text, text: "ok".to_string(), text_signature: None })], details: Some(serde_json::to_value(&details).expect("details json")), usage: None, nested_calls: None, is_error: false, timestamp: 1_700_000_000_000, duration_ms: None }`。
3. `assert_eq!(kiana_json::stringify(&serde_json::to_value(&message).expect("message json")), include_str!("fixtures/shell_diagnostics_golden.json"));`
4. 文件头 `//! WP05-AC17：`bash` 工具结果 `details.shellDiagnostics` 的落盘字节稳定性。`

fixture `crates/kiana-tools/tests/fixtures/shell_diagnostics_golden.json` 必须**无尾随换行**，字节精确为：

```json
{"role":"toolResult","toolCallId":"call-1","toolName":"bash","content":[{"type":"text","text":"ok"}],"details":{"shellDiagnostics":[{"type":"warning","message":"shell snapshot unavailable; falling back to login shell"}]},"isError":false,"timestamp":1700000000000}
```

生成方式：`printf '%s' '<上面的单行 JSON>' > crates/kiana-tools/tests/fixtures/shell_diagnostics_golden.json`，再用 `tail -c 1 | xxd` 确认最后字节是 `7d`（`}`），不是 `0a`。

### D4 新增 `docs/shell-runtime.md`（全中文）

章节：
1. **概述**：shell runtime 负责什么（执行、快照、cwd、超时、输出上限、后台设置）；指向 `ARCHITECTURE.md` §4.11。
2. **配置键全表**：`shell.path`、`shell.commandPrefix`、`shell.login`、`shell.persistCwd`、`shell.defaultTimeoutMs`、`shell.maxTimeoutMs`、`shell.maxOutputChars`、`shell.snapshot.enabled`、`shell.snapshot.dir`、`shell.snapshot.timeoutMs`、`background.maxConcurrency`、`background.retentionMs`——逐项写默认值、合法范围与校验文案（文案逐字取自 `crates/kiana-config/src/settings/shell.rs` 与 `background.rs`，如 `shell.defaultTimeoutMs must be > 0`、`shell.defaultTimeoutMs must be <= shell.maxTimeoutMs`、`shell.maxOutputChars must be >= 1000`、`shell.maxOutputChars must be <= 150000`、`shell.snapshot.timeoutMs must be >= 100`、`shell.snapshot.timeoutMs must be <= 60000`、`shell.snapshot.dir must be a non-empty path`、`background.maxConcurrency must be an integer between 1 and 4294967295`、`background.retentionMs must be a non-negative integer`）。
3. **Q1 超时语义**：默认 120 s；`maxTimeoutMs` 默认 600 s、协议上限 2147483647；`defaultTimeoutMs` 为 0 非法；default > max 报错；`!` 前缀与 RPC 调用不套默认超时；旧 transcript 的 `timeout: 30` 仍是 30 秒（`resolve_timeout_ms_with_policy(Some(30.0), default_policy) == 30_000.0`）；`maxOutputChars` 实际只能调小——2000 行 / 50 KiB 的更早截断仍然生效。
4. **Q2 决策**：每会话一份 `.sh` 快照 + `dir`（默认 `<agent_dir>/shell-snapshots`），否决了单一 `shell.snapshot.file` JSON 方案；理由（并发会话隔离、清理边界）。
5. **Q4 决策**：命令包装保存 `$?`、无条件捕获 cwd、`exit $?`；与 Claude Code 的 `cmd && pwd` 的差异及原因（`&&` 会掩盖失败状态）。
6. **Q5**：不捕获 `export` 环境变量（快照只固化可安全重放的 shell 初始化）。
7. **Q8**：`snapshot.timeoutMs` 默认 10 000 ms。
8. **旧键迁移**：`shellPath` → `shell.path`、`shellCommandPrefix` → `shell.commandPrefix`；迁移时机（首次写盘）；备份文件 `settings.json.pre-shell-migration.bak`；幂等。
9. **回滚步骤**：停进程 → 把 `settings.json.pre-shell-migration.bak` 拷回 `settings.json` → 重启后用 `get_shell_path()` / `get_shell_command_prefix()` 验证；说明备份不会被第二次迁移覆盖。
10. **两个诊断通道**：settings 侧 `shellSettingsDiagnostics`（Warning 列表，path 先于 prefix）与工具结果侧 `details.shellDiagnostics`（`{type:"warning", message}`，不进 content）；各给一个 JSON 片段。

### D5 `ARCHITECTURE.md` 与 schema 计数

1. `ARCHITECTURE.md` §4：在 `## 5. 每个 crate 的模块树` 之前的 `---` 之前新增 `### 4.11 Shell cwd 状态`，内容要点：
   - 所有权：`Core` 持有 `Arc<ShellCwdState>`，会话级唯一；
   - 传播：`BashToolOptions.shell_cwd` 注入内建 bash；`ExtensionRunner::set_shell_cwd` → `RunnerCore::cwd()` 供扩展读取；
   - 优先级：工具调用显式 scoped cwd > `ShellCwdState` > 构造时 cwd；
   - 越界或失效的 cwd 重置为会话启动目录；`persistCwd=false` 不跨命令保留；不跨 resume 恢复。
2. 附录 A（`:2099` 起的 intro 段之后）加一行：`- WP05（shell runtime）无新增依赖；下方 pin 表无变化。`
3. `crates/kiana-config/src/settings/schema.rs:242-243` 头注释当前为 `SettingsInput` 65 项 / `Settings` 63 项；`crates/kiana-config/tests/config_schemas.rs:710` 测试名为 `settings_input_mirrors_the_65_top_level_properties`，:780/:789 断言 65/63——**只核验，不得回改**（plan 里写的 63/61 已过时）。
4. grep `docs/implementation/kiana-v1/SPEC-V1.1-DELTA.md` 无 shell 章节（`grep -in shell` 无命中或只有无关命中），报告写“无需改”。

## 与 plan 的已知偏差（本切片按此执行；报告第 4 节必须逐条覆盖）

1. plan 的 known_keys 计数写 63/61，实际为 65/63（注释与 `_65_` 测试名均已就位）——只核验，不回改。
2. plan S8 落点称 `settings_migrations.rs`“新增备份/幂等用例”，实际 S1 已交付 `shell_migration_backup_and_rollback`、`shell_migration_is_idempotent`——S8 只回归，不回写。
3. AC17 的“两个 fixture”已有一个：`crates/kiana-config/tests/fixtures/settings/shell_write_golden.json` 已存在（S1）——S8 只新增 `shell_diagnostics_golden.json`。
4. AC19 的失败注入：`with_command_runner` 是 `#[doc(hidden)]` 且 session 层无注入点，改用不可创建的快照目录（父路径是普通文件 → ENOTDIR）触发同一 `Failed` 分支与同一诊断文案。
5. `ARCHITECTURE.md` 的通用禁改与 AC18 冲突：本切片白名单**仅** §4（新增 4.11）与附录 A（一行），报告说明理由；其他章节不得动。
6. `SPEC-V1.1-DELTA.md` 无 shell 章节 → 报告“无需改”。
7. plan 提到的“旧 transcript 回归”已由 `crates/kiana-tools/tests/shell_timeout.rs::timeout_unit_compat` 覆盖（S2 交付）——S8 只回归。

## 触点表（只允许改这些文件）

| 文件 | 动作 |
| --- | --- |
| `crates/kiana-session/tests/shell_compat.rs` | 新增（3 个用例） |
| `crates/kiana-session/tests/shell_headless.rs` | 新增（1 个用例） |
| `crates/kiana-tools/tests/shell_diagnostics.rs` | 新增（1 个用例） |
| `crates/kiana-tools/tests/fixtures/shell_diagnostics_golden.json` | 新增（无尾随换行） |
| `docs/shell-runtime.md` | 新增 |
| `ARCHITECTURE.md` | 仅 §4 新增 4.11、附录 A 加一行 |
| `docs/plans/slices/WP05-S8_result.md` | 新增（验收报告） |

若测试暴露真实产品缺陷，允许对相应 `crates/**/src/**` 做最小修复，但必须在报告第 4 节单独列出“发现的产品缺陷 + 修复”；不得顺手重构。

## 本切片不做

- 不新增配置键、不改任何默认值、不改迁移逻辑。
- 不改 `common` / `session_support` 测试夹具（`mod` 引入即可）。
- 不改既有测试文件（`shell_settings.rs`、`settings_migrations.rs`、`config_schemas.rs`、`shell_timeout.rs`、`background_retention.rs`、`shell_login.rs` 等只回归）。
- 不接 `kiana-interactive`，不做 TUI 侧改动。
- 不写桌面端/协议文档，不碰 `schemas/`、`docs/implementation/`。
