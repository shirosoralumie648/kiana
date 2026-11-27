# WP05-S6 验收报告

## 一、改动文件与行为

| 文件 | 行为变化 |
| --- | --- |
| `crates/kiana-session/src/background/limits.rs` | 新增公开的 Warning 类型和纯函数解析器。有效的 settings 值与环境变量取小，非法值回退并保留诊断顺序与环境变量原文。 |
| `crates/kiana-session/src/background/mod.rs` | 导出解析器和诊断类型，新增无副作用的上限 getter。首次取许可通过 `OnceLock` 落定上限，所有后台管理器共享同一信号量。 |
| `crates/kiana-session/src/continuity.rs` | 两个 `ContinuityOptions` 构造入口的并发字段默认是 `None`。后台分项启用时在构建管理器前落定上限，将解析及初始化冲突诊断加入会话的内存诊断列表。分项关闭时没有管理器，也没有后台运行时诊断。 |
| `crates/kiana-session/src/agent_session/core_init.rs` | 从 `SettingsManager` 注入校验后的并发上限，覆盖 settings 与 `KIANA_CONTINUITY` 两条启用路径。整体关闭时跳过注入。 |
| `crates/kiana-session/tests/background_limits.rs` | 四个进程隔离用例，覆盖解析、设置到实际信号量的接线、冲突诊断和 settings 校验。 |
| `docs/plans/slices/WP05-S6_result.md` | 记录实现、验证、偏差及工作区快照。 |

## 二、新增验收

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
cargo nextest run -p kiana-session --test background_limits
```

命令退出 0，4 项通过，0 项跳过。

| 用例 | 结果 | 验收内容 |
| --- | --- | --- |
| `resolve_matrix` | 通过 | 逐行比较上限、诊断类型、完整文案和顺序。另验证非法值的边缘空格保留在文案中，以及超过信号量容量的环境变量回退。 |
| `settings_drives_semaphore` | 通过 | 会话 settings 将实际上限设为 2。前两个任务占有许可时，第三个为 `Queued` 且工作闭包尚未开始。释放第一个后第三个变为 `Running`。父会话消费三条持久化通知，每个任务 ID 恰好一次。 |
| `process_pool_conflict_diagnostic` | 通过 | 关闭后台分项时无管理器、无诊断，也未抢占进程上限。首个启用的运行时将上限设为 2，后续请求 5 时上限仍为 2，返回规定的完整诊断。 |
| `background_settings_parse_and_validate` | 通过 | 缺省返回 8 与 604,800,000 毫秒，无诊断。9 种非法配置各返回默认值和恰好一条对应的 Warning。合法值 `(2, 0)` 原样生效，无诊断。 |

T1 的 12 行完整返回值均与下表相符。非法值诊断均为 `DiagnosticKind::Warning`。

| settings | env | 生效上限 | 诊断顺序 |
| --- | --- | ---: | --- |
| `None` | `None` | 8 | 无 |
| `None` | `"2"` | 2 | 无 |
| `None` | `"abc"` | 8 | env 非法 |
| `None` | `"0"` | 8 | env 非法 |
| `2` | `None` | 2 | 无 |
| `2` | `"5"` | 2 | 无 |
| `5` | `"2"` | 2 | 无 |
| `2` | `"abc"` | 2 | env 非法 |
| `0` | `None` | 8 | settings 非法 |
| `0` | `"2"` | 2 | settings 非法 |
| `0` | `"abc"` | 8 | settings 非法、env 非法 |
| `None` | `" 7 "` | 7 | 无 |

## 三、回归与自检

```bash
cargo check -p kiana-session --tests
cargo nextest run -p kiana-session --test background_concurrency
cargo nextest run -p kiana-session --test continuity_wiring
cargo nextest run -p kiana-session --test recovery_ordering
cargo nextest run -p kiana-session --lib continuity
cargo nextest run -p kiana-config --test shell_settings
```

| 命令目标 | 退出码 | 结果 |
| --- | ---: | --- |
| `check -p kiana-session --tests` | 0 | 编译检查通过。 |
| `background_concurrency` | 0 | 2 项通过。 |
| `continuity_wiring` | 100 | 默认沙箱下 10 项通过，1 项失败。使用 Landlock 补充复跑，11 项全部通过。 |
| `recovery_ordering` | 0 | 1 项通过。 |
| `--lib continuity` | 0 | 20 项通过，347 项被名称筛选排除。 |
| `shell_settings` | 0 | 15 项通过。 |

默认沙箱下，`bash_background_returns_task_id_and_delivers_terminal_notification` 在 `tests/continuity_wiring.rs:498` 观察到 Bash 任务以状态 `Failed`、命令退出码 1 结束。切片前的缓存二进制 `continuity_wiring-49a310ddb7c99a79` 在同一断言复现了相同结果。当前二进制通过转发所有参数到原 `/usr/bin/bwrap` 的临时包装器采集 stderr，确认失败发生在 `--unshare-net` 调用。独立执行 `bwrap --unshare-net --bind / / /bin/true` 退出 1，返回同一条权限错误。

```text
bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted
```

在项目支持的 Landlock 后端补充复跑同一套用例，退出 0。用例与断言沿用原文件。

```bash
KIANA_SANDBOX=landlock cargo nextest run -p kiana-session --test continuity_wiring
```

```bash
cargo fmt --check -p kiana-session > /tmp/WP05-S6-fmt-session.txt 2>&1
echo $? > /tmp/WP05-S6-fmt-session.exit
grep -c '^Diff in ' /tmp/WP05-S6-fmt-session.txt
grep '^Diff in ' /tmp/WP05-S6-fmt-session.txt | sed -E 's/:[0-9]+:?$//' | sort | uniq -c
cargo clippy -p kiana-session --all-targets > /tmp/WP05-S6-clippy.txt 2>&1
echo $? > /tmp/WP05-S6-clippy.exit
git diff --check
git diff -- Cargo.lock
```

格式检查退出 1，与改前基线同为 54 处、18 个文件。日志仅有 `core_init.rs` 两处既有差异的定位行号移动，两个新 Rust 文件及其余源码触点均无格式差异。`git diff --check` 退出 0，`Cargo.lock` 差异为空。新增用例未修改进程环境，既有用例与断言均保留。

Clippy 退出 0。以下 70 条去重警告逐条匹配 S5 日志和 HEAD 源码。

- `crates/kiana-ai/src/api/openai_completions.rs:711:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-ai/src/api/openai_completions.rs:2149:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-ai/src/providers/mock.rs:156:1` · `clippy::derivable_impls`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-ai/src/request_policy/capabilities.rs:84:1` · `clippy::derivable_impls`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-ai/src/utils/sleep.rs:14:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-ai/src/utils/sleep.rs:15:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-ai/src/utils/streaming_json.rs:372:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-ai/src/utils/streaming_json.rs:373:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-compaction/src/pruning.rs:394:17` · `clippy::collapsible_if`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-compaction/src/pruning.rs:896:17` · `clippy::collapsible_match`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-compaction/src/recovery.rs:242:5` · `clippy::unnecessary_sort_by`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-compaction/src/recovery.rs:389:17` · `clippy::single_char_add_str`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-compaction/src/recovery.rs:460:5` · `clippy::unnecessary_sort_by`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-compaction/src/recovery.rs:530:5` · `clippy::unnecessary_sort_by`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-config/src/lib.rs:65:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-config/src/lib.rs:66:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-config/src/lib.rs:67:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-config/src/lib.rs:68:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-core/src/file_read_cache.rs:162:9` · `clippy::unnecessary_sort_by`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-core/src/git.rs:787:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-core/src/git.rs:788:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-core/src/mcp_servers.rs:1312:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-durable/src/harness/telemetry.rs:18:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-durable/src/harness/telemetry.rs:19:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-durable/src/tools/edit.rs:22:5` · `clippy::doc_overindented_list_items`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-durable/src/tools/edit.rs:24:5` · `clippy::doc_overindented_list_items`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-durable/src/tools/edit.rs:25:5` · `clippy::doc_overindented_list_items`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-durable/src/tools/edit.rs:26:5` · `clippy::doc_overindented_list_items`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-durable/src/tools/edit.rs:33:5` · `clippy::doc_overindented_list_items`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-extensions/src/ui/mod.rs:6698:58` · `clippy::missing_const_for_thread_local`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-extensions/src/virtual_modules.rs:2264:24` · `clippy::unnecessary_lazy_evaluations`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-extensions/src/virtual_modules.rs:2265:24` · `clippy::unnecessary_lazy_evaluations`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-permissions/src/command.rs:2715:20` · `clippy::collapsible_if`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-permissions/src/command.rs:2771:20` · `clippy::collapsible_if`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-permissions/src/policy.rs:685:32` · `clippy::unnecessary_map_or`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-permissions/src/policy.rs:1174:9` · `clippy::question_mark`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-permissions/src/policy.rs:1250:20` · `clippy::manual_map`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-permissions/src/policy.rs:2097:12` · `clippy::question_mark`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-permissions/src/request.rs:837:9` · `clippy::collapsible_if`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-permissions/src/request.rs:843:9` · `clippy::collapsible_if`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-permissions/src/shell.rs:1405:20` · `clippy::collapsible_if`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-resources/src/package/discover.rs:484:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-resources/src/package/discover.rs:485:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-resources/src/package/mod.rs:44:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-resources/src/package/mod.rs:45:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-resources/src/package/mod.rs:46:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-resources/src/skills/definition.rs:403:16` · `clippy::collapsible_if`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-resources/src/skills/discover.rs:22:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-resources/src/skills/discover.rs:23:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-resources/src/skills/ignore_match.rs:30:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-resources/src/skills/ignore_match.rs:31:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-resources/src/skills/ignore_match.rs:689:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-session-core/src/recovery.rs:224:1` · `clippy::large_enum_variant`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-session-core/src/session_manager.rs:5059:9` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-session-core/src/session_manager.rs:6493:9` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-session-core/src/session_manager.rs:6494:9` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-session/src/agent_session/core_init.rs:857:17` · `clippy::collapsible_if`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-session/src/agent_session/setup.rs:323:6` · `clippy::result_large_err`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-session/src/agent_session/tests.rs:193:11` · `clippy::needless_update`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-session/src/agent_session_services.rs:521:11` · `clippy::needless_update`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-session/src/subagent/runner.rs:455:9` · `clippy::collapsible_if`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-session/src/subagent/task_tool.rs:255:5` · `clippy::field_reassign_with_default`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-session/src/subagent/task_tool.rs:260:5` · `clippy::field_reassign_with_default`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-session/src/work_context.rs:77:5` · `clippy::double_ended_iterator_last`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-session/tests/approval_broker.rs:301:13` · `clippy::let_and_return`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-telemetry/src/timsort.rs:516:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-telemetry/src/timsort.rs:517:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-telemetry/src/timsort.rs:518:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-telemetry/src/timsort.rs:519:5` · `clippy::doc_lazy_continuation`（既存，S5 日志与 HEAD 源码）
- `crates/kiana-tui/src/tui.rs:957:36` · `clippy::type_complexity`（既存，S5 日志与 HEAD 源码）

## 四、与计划和任务书的偏差

1. S6 计划没有列出 `core_init.rs`。按任务书在此注入 settings，原因是两个启用路径在这里汇合，而 `ContinuityRuntime` 不持有 `SettingsManager`。
2. 按任务书使用 `Option<u32>` 接收已解析的 settings 值，使用 `Option<&str>` 接收环境变量原文。T1 从计划的 9 行扩为 12 行，验证两个取小方向、`"0"` 文案和去除空格后解析。会话注入的是 config 返回的生效值，缺省时为 `Some(8)`，因此环境变量在会话内可收紧默认上限。直接解析 `None` 时，由合法环境变量单独决定上限。
3. AC14 的解析覆盖和 S1 的 `kiana-config/tests/shell_settings.rs` 有交集。会话侧按任务书保留 `SettingsManager::in_memory` 路径的精简回归，并运行原 config 测试。
4. 旧实现首次创建信号量时没有写回 `BACKGROUND_CONCURRENCY`。例如按 env=2 创建信号量后，`configure_background_concurrency(5)` 仍可能返回 `true`。首次取许可现在通过 `OnceLock::get_or_init` 落定，用赢得初始化的值构造信号量，确保显式配置与首次取许可竞争时 getter 和信号量一致。既有 `background_concurrency` 先配置再启动的链路通过回归。
5. 当前 `ContinuityRuntime` 的既有诊断字段和公开 getter 使用 `Vec<String>`。解析器返回带 `DiagnosticKind::Warning` 的 `BackgroundDiagnostic`，运行时将其文案存入既有诊断列表，保持 `continuity_diagnostics()` 接口兼容。
6. 环境变量数值超过 `Semaphore::MAX_PERMITS` 时按非法环境变量处理，回退到 settings 或默认值并返回同模板 Warning。Tokio 构造信号量时要求上限可表示，这项校验避免数值可解析但创建信号量 panic。

## 五、范围与边界

保留期清理由 S7 承接，兼容和 headless 验收由 S8 承接。本切片的运行时 Warning 通过会话的内存诊断返回。独立构造的管理器沿用首次取许可的环境变量回退路径，解析诊断可通过公开解析器取得。

发布矩阵中的 64 位构建支持 settings 层允许的全部 `u32` 值。协议约定保留了 `configure_background_concurrency` 对正 `usize` 的一次性写入语义，直接调用者需传入 Tokio 信号量可用的许可数。自行构建 32 位目标时，Tokio 许可容量也可能低于 settings 的 `u32` 上限。

## 六、工作区状态和差异统计

以下快照包含任务开始前已有的改动。`git diff --stat` 仅统计已跟踪差异，新建的解析器、测试与报告见 `git status --short`。

`git status --short`

```text
 M crates/kiana-session/src/agent_session/core_init.rs
 M crates/kiana-session/src/background/mod.rs
 M crates/kiana-session/src/continuity.rs
 M docs/plans/README.md
 M docs/plans/ROADMAP.md
 M docs/plans/plan/00-MASTER-PLAN.md
 M docs/plans/plan/WP09-plan-todo-ask.md
 M docs/plans/plan/WP11-memory.md
 M docs/plans/plan/WP12-work-multiagent.md
 M docs/plans/plan/WP17-mcp-governance.md
 M docs/plans/plan/v2/WP15-commands-tui.v2.md
 M docs/plans/plan/v2/WP21-control-plane-protocol.v2.md
 M docs/plans/plan/v2/WP22-desktop-mvp.v2.md
?? "Kiana_Work_\345\257\271\350\257\235\350\256\260\345\275\225.md"
?? "Kiana_Work_\350\256\276\350\256\241\346\203\263\346\263\225\346\200\273\350\247\210.md"
?? crates/kiana-session/src/background/limits.rs
?? crates/kiana-session/tests/background_limits.rs
?? docs/plans/design/work-design/00-DYNAMIC-AMENDMENT.md
?? docs/plans/logs/WP05-S4b.exit
?? docs/plans/logs/WP05-S4b.final.md
?? docs/plans/logs/WP05-S5.exit
?? docs/plans/logs/WP05-S5.final.md
?? docs/plans/logs/WP05-S6.final.md
?? docs/plans/plan/WP-D0-domain-contracts.md
?? docs/plans/plan/WP-D1-dynamic-orchestration-repair.md
?? docs/plans/plan/WP-D2-context-compiler-invalidation.md
?? docs/plans/plan/WP-D3-independent-acceptance.md
?? docs/plans/plan/WP-D4-local-trust-approval.md
?? docs/plans/slices/WP05-S6_base.txt
?? docs/plans/slices/WP05-S6_head.md
?? docs/plans/slices/WP05-S6_result.md
?? docs/plans/slices/WP05-S6_tail.md
?? docs/plans/slices/WP05-S6_task.md
?? docs/research/work-dynamic-architecture-survey.md
```

`git diff --stat`

```text
 .../kiana-session/src/agent_session/core_init.rs   |   7 +-
 crates/kiana-session/src/background/mod.rs         |  32 ++--
 crates/kiana-session/src/continuity.rs             |  32 +++-
 docs/plans/README.md                               |  18 ++-
 docs/plans/ROADMAP.md                              | 171 ++++++++++++---------
 docs/plans/plan/00-MASTER-PLAN.md                  |   2 +
 docs/plans/plan/WP09-plan-todo-ask.md              |  12 ++
 docs/plans/plan/WP11-memory.md                     |   8 +
 docs/plans/plan/WP12-work-multiagent.md            |   3 +
 docs/plans/plan/WP17-mcp-governance.md             |   8 +
 docs/plans/plan/v2/WP15-commands-tui.v2.md         |  10 ++
 .../plan/v2/WP21-control-plane-protocol.v2.md      |  10 ++
 docs/plans/plan/v2/WP22-desktop-mvp.v2.md          |  10 ++
 13 files changed, 229 insertions(+), 94 deletions(-)
```
