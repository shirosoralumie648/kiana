## 硬性约束

- **不升级、不新增依赖**：`Cargo.toml`/`Cargo.lock` 不得有任何变化。`tokio-util`、`kiana-json`、
  `kiana-config`、`kiana-hooks` 已是 `kiana-session` 的现有依赖；`tempfile`/`serde_json` 已是
  dev-dependency。
- **禁止用 `cargo fmt` 修改文件**，只能 `cargo fmt --check -p <crate>`；不要为了通过检查而
  重排无关代码。fmt 基线：`cargo fmt --check -p kiana-config` 当前是干净的（必须保持零输出）；
  `cargo fmt --check -p kiana-session` 当前有 54 处 `Diff in`、分布在 18 个既有文件，本切片
  **不得新增差异**（`Diff in` 数量不得增加）。
- 不修改 `reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`、`docs/implementation/`、
  `docs/plans/`（本切片任务书/报告除外）、`schemas/`。
- 不删除既有测试、不加 `#[ignore]`、不放宽既有断言。`event_type_name` 的穷举 match 是接口
  变化，按新契约补臂；其余测试保持原样。
- 写入磁盘、输出给模型或进入协议流的 JSON 必须走 `kiana-json`；测试里写设置文件用
  `kiana_json::stringify`。读取审计 JSONL 用 `serde_json::from_str`（只约束序列化）。
- 单线程事件循环：watcher 与消费循环跑在会话线程的常驻 `LocalSet` 上（`spawn_local`），
  不要引入线程或 `Send` 约束改造。
- 取消用 `CancellationToken`：watcher 与消费循环共用 `Core::config_watch_cancel`；
  `dispose()` 取消它，消费循环收到取消后立即返回。
- 应用层审计必须写 `actor: "session"`；skipped 由 `kiana-config` 写，blocked 由 session 写。
- 测试不得在 `ENV_LOCK` 之外改进程环境变量。
- 不执行 `git commit`/`git push`/`git stash`/`git reset`；所有变更留在工作区。
- 本切片允许改动的文件仅限：
  - `crates/kiana-config/src/settings/mod.rs`
  - `crates/kiana-config/src/settings/watch.rs`
  - `crates/kiana-config/src/settings/audit.rs`
  - `crates/kiana-config/tests/config_watch.rs`
  - `crates/kiana-session/src/agent_session/mod.rs`
  - `crates/kiana-session/src/agent_session/config_watch.rs`（新建）
  - `crates/kiana-session/src/agent_session/core_init.rs`
  - `crates/kiana-session/src/agent_session/session_init.rs`
  - `crates/kiana-session/src/agent_session/builtin_tools.rs`
  - `crates/kiana-session/src/agent_session/permissions_api.rs`
  - `crates/kiana-session/src/agent_session/recovery_api.rs`
  - `crates/kiana-session/src/agent_session/hooks.rs`
  - `crates/kiana-session/src/agent_session/accessors.rs`
  - `crates/kiana-session/src/agent_session/types.rs`
  - `crates/kiana-session/tests/common/mod.rs`
  - `crates/kiana-session/tests/config_reload.rs`（新建）
  - `docs/plans/slices/WP03-S7b_result.md`（报告本身）
- 新增测试必须是纯新增；修改文件里不得顺手重构无关代码。若确需越界，在报告第 4 节说明
  理由与必要性。

## 构建与自检

所有 cargo 命令先设置：

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
```

按顺序执行并把原始结果贴进报告：

```bash
cargo check -p kiana-config
cargo check -p kiana-session
cargo nextest run -p kiana-config
cargo nextest run -p kiana-session --test config_reload --test hooks_wiring --test permissions_integration
cargo fmt --check -p kiana-config
cargo fmt --check -p kiana-session
cargo clippy -p kiana-config
cargo clippy -p kiana-session
git diff --stat
git status --short
```

说明：

- 已知 flake：`kiana-interactive import_reports_a_missing_file_as_a_non_fatal_error`（本切片
  不涉及）；如遇其他时序失败，先重试两次并如实记录。
- 若 `hooks_wiring` 的 `http_hooks` 相关用例在沙箱内失败（wiremock 环境限制），记录失败的
  命令与原因并继续；不要因此改测试或放宽断言。
- 不要运行 `cargo test --workspace`（体积与耗时）；全量门禁由 Claude 执行。
- `Cargo.lock` 必须保持不变：`git status --short` 中出现 `Cargo.lock` 即为失败。
- `cargo fmt --check -p kiana-session` 的 `Diff in` 数量必须仍为 54；如果新增，先自行修掉
  本切片引入的格式问题（只改自己新增/改动的行，不要用 `cargo fmt` 批量重排）。

## 完成定义

- D1–D3 的 config 层接口按文中的签名落地：`SettingsWatchSource`、`watch_source()`、
  `agent_dir()`、`ConfigChangeOutcome`、`apply_external_change`、`ACTOR_SESSION`；三个构造点
  的 `watch_source` 取值符合「文件后端有值、内存后端 None」。
- `apply_external_change` 的信任门只对 Project/Local 生效；未受信时写 skipped 审计并返回固定
  `block_reason`，受信或其它层调用 `reload()` 并返回 `applied: true`。
- `AgentSessionEvent::ConfigChanged` 的 JSON 形状为
  `{"type":"config_changed","file":...,"source":...,"keys":[...],"applied":bool[,"blockReason":...]}`；
  `event_type_name` 已补臂。
- Core 的三个配置字段被 `ConfigSnapshot` + `config_diagnostics_tail` + `config_watch_cancel`
  替换；三个 getter 从快照克隆返回，所有调用点编译通过。
- `config_watch.rs` 按 D6 实现：`start_config_watch` 同步构造 watcher、消费循环持
  `Weak<Core>` 且响应取消；`apply_config_change` 顺序为 hooks → 阻止分支（审计 + warning +
  事件）或 信任门/重载 → 重建 → 审计告警 → 事件。
- `dispose()` 取消 `config_watch_cancel`；`session_init` 在返回前启动 watcher。
- D8 的 3 个 config 测试与 5 个 session 测试全部落地并通过；既有 `kiana-config` 与
  `hooks_wiring`、`permissions_integration` 测试全部通过。
- 报告六节齐全（目标与结论、变更清单、验证结果、越界与取舍说明、遗留问题、
  `git status --short`），末尾附 `git status --short` 一行。
