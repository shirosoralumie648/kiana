# WP07-S2 结果报告

## 1. 目标达成

- **WP07-AC05（D7）**。默认加载器签名为 `pub fn with_default_roots(cwd: impl AsRef<Path>, project_trusted: bool) -> Self`。构造时仅在 `project_trusted` 为 `true` 时添加 `<cwd>/.kiana/agents` 的 Project root。User root 和 Unix 上的 Policy root 按原规则添加，`load()` 仍按既有规则加载已注册的来源。`default_roots_include_project_agents_only_when_trusted` 使用临时目录中的 `wp07_probe.md`，断言 `false` 时 roots 中没有 Project 且报告中查不到 `wp07_probe`，`true` 时 Project root 指向临时项目目录且报告中的定义来源为 Project。两种信任状态都检查 User root，并在 Unix 上检查 Policy root。
- **WP07-AC06（D5）**。`AgentSession::load_subagent_definition` 每次调用 `self.settings_manager().is_project_trusted()`，用该结论构造加载器并立即加载。`project_subagent_definition_requires_project_trust` 为 `Some(false)` 和 `Some(true)` 分别创建独立 harness，各自写入相同的 `.kiana/agents/echoer.md`。未受信时断言 `SubagentError::Agent`，消息以 ``unknown subagent `echoer`; available:`` 加一个空格开头，列表中没有 `echoer`，且 faux 队列仍有 1 条响应。受信时断言子代理完成一次模型循环，终态结果为 `project subagent finished`，队列剩余 0 条响应。

## 2. 改动清单

| 文件 | 位置 | 新增 / 删除 | 内容 |
| --- | --- | ---: | --- |
| `crates/kiana-session/src/agent_definition/mod.rs` | `with_default_roots`、`default_roots_include_project_agents_only_when_trusted` | 68 / 5 | 构造时按信任值注册 Project root，新增 AC05 单测。 |
| `crates/kiana-session/src/agent_session/subagent.rs` | `load_subagent_definition`、`spawn_named_subagent` 的文档注释 | 6 / 2 | 从会话设置访问器传入信任值，补充项目目录的加载条件。 |
| `crates/kiana-session/tests/subagent_runner.rs` | 导入区、`project_subagent_definition_requires_project_trust` | 83 / 3 | 新增 AC06 集成测试，覆盖错误内容、响应未消费和成功路径。 |
| `docs/plans/slices/WP07-S2_result.md` | 本报告 | 105 / 0 | 记录实现、验收和范围。 |

下表行号对应改后文件。

| 文件与行 | 原文 | 改后 |
| --- | --- | --- |
| `crates/kiana-session/src/agent_definition/mod.rs:468–469` | 含默认用户/项目/策略目录的加载器。 | 含默认用户/项目/策略目录的加载器。<br>项目目录仅在项目受信时加载。 |
| `crates/kiana-session/src/agent_session/subagent.rs:212–213` | 按名字从默认 agent 目录加载定义；名字不存在时列出可用名字。 | 按名字从默认 agent 目录加载定义；名字不存在时列出可用名字。<br>项目目录仅在项目受信时加载。 |
| `crates/kiana-session/src/agent_session/subagent.rs:236–239` | 按名字从默认 agent 目录（用户/项目/策略）加载定义并启动子代理。<br><br>名字不存在时错误里列出可用名字（内置 `general-purpose` / `explore` 始终存在）。 | 按名字从默认 agent 目录（用户/项目/策略）加载定义并启动子代理。<br>项目目录仅在项目受信时加载。<br><br>名字不存在时错误里列出可用名字（内置 `general-purpose` / `explore` 始终存在）。 |

## 3. 验证输出

构建环境使用空的 `RUSTC_WRAPPER`，`CARGO_TARGET_DIR=/data/cargo-target`。格式检查使用 `rustfmt 1.10.0-stable`。

| 命令 | 退出码 | 关键输出 |
| --- | ---: | --- |
| `cargo check -p kiana-session` | 0 | `Finished dev profile`，会话库编译通过。 |
| `cargo check -p kiana-coding-agent -p kiana-interactive` | 0 | `kiana-coding-agent` 和 `kiana-interactive` 编译通过。 |
| `cargo nextest run -p kiana-session -E 'test(/default_roots_include_project_agents_only_when_trusted\|project_subagent_definition_requires_project_trust/)'` | 0 | `Summary [   1.227s] 2 tests run: 2 passed, 1077 skipped`。 |
| `cargo nextest run -p kiana-session` | 100 | `Summary [  94.631s] 1074 tests run: 1060 passed, 14 failed, 5 skipped`。两个新增测试均通过。 |
| `KIANA_CODING_AGENT_DIR="$wp07_agent_dir" cargo nextest run -p kiana-session` | 100 | `Summary [  94.796s] 1074 tests run: 1067 passed, 7 failed, 5 skipped`。两个新增测试均通过。 |
| `cargo clippy -p kiana-session` | 开工 0，改后 0 | 两轮 `kiana-session` 均为 7 条警告，含依赖共 67 条。各 crate 的警告数量一致，警告标题及所在文件无增减。 |
| `cargo fmt --check -p kiana-session` | 开工 1，改后 1 | 两轮输出逐字一致，均为 18 个文件、54 处既有差异。三个改动的 Rust 文件在两轮输出中均无差异。 |
| `git diff --stat -- Cargo.toml Cargo.lock schemas` | 0 | 无输出。补充检查各 crate 的 `Cargo.toml` 也无输出。 |
| `git diff --stat` | 0 | 13 个受跟踪文件有差异，扣除开工已有 10 个计划文件，本切片仅含上表三个 Rust 文件，合计新增 157 行、删除 10 行。报告在状态中显示为未跟踪。 |
| `git diff --check` | 0 | 无输出。 |
| `git status --porcelain` | 0 | 开工 44 条、收尾 48 条，新增项为三个 Rust 文件和本报告。无移除项、无 `*.snap.new`。 |

格式检查两轮的文件清单与差异数如下，路径相对 `crates/kiana-session/`。

| 文件 | 开工与改后各自的差异数 |
| --- | ---: |
| `src/agent_session/core_init.rs` | 2 |
| `src/agent_session/mod.rs` | 2 |
| `src/agent_session/nested_host.rs` | 5 |
| `src/agent_session/setup.rs` | 1 |
| `src/agent_session/startup_recovery.rs` | 1 |
| `src/agent_session/tests.rs` | 8 |
| `src/agent_session/work_api.rs` | 4 |
| `src/agent_session/work_lifecycle.rs` | 1 |
| `src/panel_commands.rs` | 1 |
| `src/subagent/mod.rs` | 3 |
| `src/subagent/nested_scope.rs` | 4 |
| `src/subagent/runtime.rs` | 3 |
| `src/subagent/work_store.rs` | 2 |
| `src/work_context.rs` | 1 |
| `tests/agent_session_tool_orchestration.rs` | 3 |
| `tests/base_tools_override_authz.rs` | 3 |
| `tests/cross_crate_wiring.rs` | 3 |
| `tests/subagent_nested_authz.rs` | 7 |

首轮全量失败集中在会话目录和 socket 权限。七个 `work_context` 用例写默认会话目录下的 `.jsonl.lock` 时遇到 `EROFS`。两个 shell 用例直接报告 `bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted`，其余四个 shell 用例的输出缺失、命令退出码或找不到预期文件与此启动失败一致。`flush_exports_traces_logs_and_metrics` 绑定回环监听地址时返回 `Operation not permitted`。本机独立探针创建 `NETLINK_ROUTE` socket 和绑定 IPv4 回环监听也都返回 `EPERM`。

复跑用 `mktemp -d` 创建 `wp07_agent_dir`，仅给该次 nextest 命令及其子进程传入 `KIANA_CODING_AGENT_DIR`，会话写入临时目录。测试源码和沙箱策略沿用首轮。

| 测试 | 首轮 | 临时目录复跑 |
| --- | --- | --- |
| `work_context::tests::clearing_the_focus_marker_and_corrupt_data_fail_closed` | 失败 | 通过 |
| `work_context::tests::delegate_created_works_do_not_require_focus` | 失败 | 通过 |
| `work_context::tests::resolve_scope_applies_focus_and_excludes_other_work` | 失败 | 通过 |
| `work_context::tests::resolve_scope_survives_a_marker_that_is_pruned_from_the_projection` | 失败 | 通过 |
| `work_context::tests::unavailable_scope_fails_closed_unless_explicitly_degraded` | 失败 | 通过 |
| `work_context::tests::work_focus_required_when_a_user_work_exists_without_focus` | 失败 | 通过 |
| `work_context::tests::legacy_opt_in_bypasses_focus_required` | 失败 | 通过 |
| `agent_session_bash_persistence::executes_bash_commands_and_records_the_result` | 失败 | 失败 |
| `continuity_wiring::bash_background_returns_task_id_and_delivers_terminal_notification` | 失败 | 失败 |
| `porting_e2e::workspace_write_shell_uses_real_bubblewrap_or_reports_backend_unavailable` | 失败 | 失败 |
| `security_baseline::default_shell_runs_in_the_workspace_sandbox` | 失败 | 失败 |
| `telemetry_wiring::flush_exports_traces_logs_and_metrics` | 失败 | 失败 |
| `sdk_session_manager::derives_cwd_from_an_explicit_session_manager_when_cwd_is_omitted` | 失败 | 失败 |
| `sdk_session_manager::exposes_current_session_state_to_the_builtin_bash_tool` | 失败 | 失败 |

## 4. 与任务书的偏差

- 实现无偏差。AC05 先绑定 `trusted.load()` 的报告，再从报告借用定义，以保持引用在来源断言时有效。
- 开工快照已有 44 条工作区状态，其中 10 个受跟踪计划文件已有差异。全局 `git diff --stat` 因此包含这 10 个原有条目。本切片以开工与收尾的差异对照验收三个代码文件及新增报告。
- 全量 nextest 两轮均退出 100。临时目录复跑使七个 `work_context` 用例恢复通过，仍有七个 shell 和遥测用例失败，见第 3 节。

## 5. 未做/偏离

- S8 更新 `docs/guide/subagents.md` 的签名和信任说明。
- WP12 处理加载器缓存。本切片继续在每次解析名称时构造并加载定义。
- 技能、hooks 和指令文件的加载门禁按各自工作包处理。
- 后续可让 WP12 新增的名称解析或恢复入口复用 `load_subagent_definition`，让同一信任检查覆盖各入口。
- 全量回归仍需在允许 Bubblewrap `NETLINK_ROUTE` 和本地回环监听的环境确认。既有 `work_context` 夹具可另行指定临时会话目录，减少对运行者环境的依赖。

## 6. 风险

- WP12 新增的默认加载器调用必须传入信任参数，并从 `SettingsManager::is_project_trusted()` 取得结论。硬编码信任值会绕过项目目录门禁。
- 未受信时，仅由 Project 来源提供的名称会从 `available` 消失。错误格式与列表构造规则沿用原实现，同名 User 或 Policy 定义仍按现有规则解析。
- 在技能、hooks 等项目资源的门禁各自落地前，项目代理定义与这些资源的加载条件可能不同。
