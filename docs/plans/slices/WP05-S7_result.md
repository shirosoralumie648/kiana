# WP05-S7 验收报告

## 一、改动文件与行为

| 文件 | 行为变化 |
| --- | --- |
| `crates/kiana-session/src/background/retention.rs` | 定义 7 天默认保留期、内存清理报告和纯筛选函数。筛选按终态时间判定，兼容缺少终态详情的记录。 |
| `crates/kiana-session/src/background/mod.rs` | 导出保留期接口。管理器按创建时间和任务 ID 清理输出，累计实际字节数并报告缺失文件。组合入口在恢复及通知投递完成后取时钟并运行清理。 |
| `crates/kiana-session/src/background/journal.rs` | 新增 `list_delivered` 只读查询，内存实现返回已终态且已投递的记录。 |
| `crates/kiana-session/src/background/durable.rs` | 通过 `all_sessions` 对可访问的会话取快照并筛选已投递终态，扫描时跳过其他存活进程持锁的会话。 |
| `crates/kiana-session/src/continuity.rs` | 新增可选的后台输出保留期，两个构造入口均初始化为 `None`。 |
| `crates/kiana-session/src/agent_session/core_init.rs` | 一次读取已解析的后台设置，同时注入并发上限和保留期。 |
| `crates/kiana-session/src/agent_session/recovery_api.rs` | 启动恢复使用配置的保留期，缺省为 7 天，经 `sweep_and_prune` 返回原有的恢复报告。 |
| `crates/kiana-session/tests/background_retention.rs` | 五个独立用例覆盖 AC15 的保留期筛选、文件清理、恢复顺序和账本完整性。 |
| `docs/plans/slices/WP05-S7_result.md` | 记录验收、回归和工作区快照。 |

## 二、新增验收

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
cargo nextest run -p kiana-session --test background_retention
```

命令退出 0。Nextest 以独立进程运行五个用例。

```text
        PASS [   0.014s] (1/5) kiana-session::background_retention record_survives_prune_and_output_path_is_gone
        PASS [   0.014s] (2/5) kiana-session::background_retention prune_keeps_non_terminal_and_work_backed
        PASS [   0.014s] (3/5) kiana-session::background_retention prune_alone_never_removes_non_terminal_output
        PASS [   0.015s] (4/5) kiana-session::background_retention dead_process_records_are_terminalized_then_retained
        PASS [   0.016s] (5/5) kiana-session::background_retention prune_matrix
     Summary [   0.017s] 5 tests run: 5 passed, 0 skipped
```

| 用例 | 关键断言 |
| --- | --- |
| `prune_matrix` | 7 天保留期下只删除 A 的 3 字节输出，报告为 `removed=["A"]`、`removed_bytes=3`、`missing=[]`，B/C 输出仍可读。纯函数使用终态时间、严格截止边界和饱和减法，保留入参顺序。C 即使标记为已投递仍因非终态被筛掉，D 未投递、E 关联 Work 也均保留。F 回退到 `updated_at_ms`，报告按文件实际长度计数。保留期为 0 时输出保留。文件 M 已被外部删除时报告 `missing=["M"]`，删除列表为空且字节数为 0。 |
| `prune_keeps_non_terminal_and_work_backed` | 将时钟推进 30 天后，C/D/E 的清理报告仍为空，文件均可读，完整记录与清理前相等。 |
| `dead_process_records_are_terminalized_then_retained` | G/H 分别以 `never_started`、`process_lost` 终态化为 `Interrupted`，终态时间位于调用前后区间，通知各投递一次。I 被报告为 `skipped_work_backed`，记录和输出保留，首次清理报告为空。推进 8 天后只删除 G/H，计数等于两份文件大小之和。独立夹具还验证过期终态 D 先补投递再在同轮被清理，并验证 `removed`、`missing` 的创建时间与 ID 排序。 |
| `prune_alone_never_removes_non_terminal_output` | 仅以 30 天后的时间执行清理，G/H/I 的报告为空，完整记录仍分别为 `Queued`、`Running`、`Running`，输出保留，通知队列为空。 |
| `record_survives_prune_and_output_path_is_gone` | 只删除 A 的输出。清理前后 `list("parent")` 的完整记录相等，`output_bytes=7`、`output_truncated=false`，`task("A")` 可读。读取记录的 `output_path` 返回 `ErrorKind::NotFound`。 |

## 三、回归与自检

```bash
cargo check -p kiana-session --tests
cargo nextest run -p kiana-session --test background_concurrency
cargo nextest run -p kiana-session --test background_limits
cargo nextest run -p kiana-session --test continuity_wiring
cargo nextest run -p kiana-session --test recovery_ordering
cargo nextest run -p kiana-session --lib continuity
cargo nextest run -p kiana-config --test shell_settings
```

| 命令目标 | 退出码 | 结果 |
| --- | ---: | --- |
| `check -p kiana-session --tests` | 0 | 测试目标编译检查通过。 |
| `background_concurrency` | 0 | 2 项通过。 |
| `background_limits` | 0 | 4 项通过。 |
| `continuity_wiring` | 100 | 默认 bwrap 后端 10 项通过、1 项失败。Landlock 复跑 11 项通过。 |
| `recovery_ordering` | 0 | 1 项通过。 |
| `--lib continuity` | 0 | 20 项通过，347 项被名称筛选排除。 |
| `shell_settings` | 0 | 15 项通过。 |

默认后端下，`bash_background_returns_task_id_and_delivers_terminal_notification` 在 `tests/continuity_wiring.rs:498` 观察到后台 Bash 状态为 `Failed`，命令退出码为 1。独立运行 `bwrap --unshare-net --bind / / /bin/true` 退出 1，复现任务书记录的环境错误。

```text
bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted
```

按任务书切换到 Landlock 复跑同一组测试。补充运行 durable journal 的已有用例，覆盖目录租约跳过、重启和通知重放。

```bash
KIANA_SANDBOX=landlock cargo nextest run -p kiana-session --test continuity_wiring
cargo nextest run -p kiana-session --lib background::durable
```

Landlock 复跑退出 0，11 项通过。Durable 单元测试退出 0，8 项通过，359 项被名称筛选排除。

```bash
cargo fmt --check -p kiana-session > /tmp/WP05-S7-fmt-session.txt 2>&1
echo $? > /tmp/WP05-S7-fmt-session.exit
grep -c '^Diff in ' /tmp/WP05-S7-fmt-session.txt
grep '^Diff in ' /tmp/WP05-S7-fmt-session.txt | sed -E 's/:[0-9]+:?$//' | sort | uniq -c
cargo clippy -p kiana-session --all-targets > /tmp/WP05-S7-clippy.txt 2>&1
echo $? > /tmp/WP05-S7-clippy.exit
git diff --check
git diff -- Cargo.lock
```

格式检查退出 1，与改前基线同为 54 处、18 个文件。逐块比较结果一致。`core_init.rs` 的两处既有差异从 125、846 行移动到 126、847 行，其余触点和两个新 Rust 文件均无格式差异。`git diff --check` 退出 0，`Cargo.lock` 差异为空。

Clippy 退出 0，与改前基线逐条匹配，共 71 次诊断、70 条不同告警。其中 `agent_session_services.rs:521:11` 在库和库测试各报告一次。以下逐条列出既存告警。

- `crates/kiana-ai/src/api/openai_completions.rs:2149:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-ai/src/api/openai_completions.rs:711:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-ai/src/providers/mock.rs:156:1`，`clippy::derivable_impls`（既存）
- `crates/kiana-ai/src/request_policy/capabilities.rs:84:1`，`clippy::derivable_impls`（既存）
- `crates/kiana-ai/src/utils/sleep.rs:14:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-ai/src/utils/sleep.rs:15:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-ai/src/utils/streaming_json.rs:372:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-ai/src/utils/streaming_json.rs:373:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-compaction/src/pruning.rs:394:17`，`clippy::collapsible_if`（既存）
- `crates/kiana-compaction/src/pruning.rs:896:17`，`clippy::collapsible_match`（既存）
- `crates/kiana-compaction/src/recovery.rs:242:5`，`clippy::unnecessary_sort_by`（既存）
- `crates/kiana-compaction/src/recovery.rs:389:17`，`clippy::single_char_add_str`（既存）
- `crates/kiana-compaction/src/recovery.rs:460:5`，`clippy::unnecessary_sort_by`（既存）
- `crates/kiana-compaction/src/recovery.rs:530:5`，`clippy::unnecessary_sort_by`（既存）
- `crates/kiana-config/src/lib.rs:65:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-config/src/lib.rs:66:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-config/src/lib.rs:67:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-config/src/lib.rs:68:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-core/src/file_read_cache.rs:162:9`，`clippy::unnecessary_sort_by`（既存）
- `crates/kiana-core/src/git.rs:787:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-core/src/git.rs:788:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-core/src/mcp_servers.rs:1312:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-durable/src/harness/telemetry.rs:18:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-durable/src/harness/telemetry.rs:19:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-durable/src/tools/edit.rs:22:5`，`clippy::doc_overindented_list_items`（既存）
- `crates/kiana-durable/src/tools/edit.rs:24:5`，`clippy::doc_overindented_list_items`（既存）
- `crates/kiana-durable/src/tools/edit.rs:25:5`，`clippy::doc_overindented_list_items`（既存）
- `crates/kiana-durable/src/tools/edit.rs:26:5`，`clippy::doc_overindented_list_items`（既存）
- `crates/kiana-durable/src/tools/edit.rs:33:5`，`clippy::doc_overindented_list_items`（既存）
- `crates/kiana-extensions/src/ui/mod.rs:6698:58`，`clippy::missing_const_for_thread_local`（既存）
- `crates/kiana-extensions/src/virtual_modules.rs:2264:24`，`clippy::unnecessary_lazy_evaluations`（既存）
- `crates/kiana-extensions/src/virtual_modules.rs:2265:24`，`clippy::unnecessary_lazy_evaluations`（既存）
- `crates/kiana-permissions/src/command.rs:2715:20`，`clippy::collapsible_if`（既存）
- `crates/kiana-permissions/src/command.rs:2771:20`，`clippy::collapsible_if`（既存）
- `crates/kiana-permissions/src/policy.rs:1174:9`，`clippy::question_mark`（既存）
- `crates/kiana-permissions/src/policy.rs:1250:20`，`clippy::manual_map`（既存）
- `crates/kiana-permissions/src/policy.rs:2097:12`，`clippy::question_mark`（既存）
- `crates/kiana-permissions/src/policy.rs:685:32`，`clippy::unnecessary_map_or`（既存）
- `crates/kiana-permissions/src/request.rs:837:9`，`clippy::collapsible_if`（既存）
- `crates/kiana-permissions/src/request.rs:843:9`，`clippy::collapsible_if`（既存）
- `crates/kiana-permissions/src/shell.rs:1405:20`，`clippy::collapsible_if`（既存）
- `crates/kiana-resources/src/package/discover.rs:484:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-resources/src/package/discover.rs:485:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-resources/src/package/mod.rs:44:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-resources/src/package/mod.rs:45:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-resources/src/package/mod.rs:46:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-resources/src/skills/definition.rs:403:16`，`clippy::collapsible_if`（既存）
- `crates/kiana-resources/src/skills/discover.rs:22:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-resources/src/skills/discover.rs:23:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-resources/src/skills/ignore_match.rs:30:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-resources/src/skills/ignore_match.rs:31:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-resources/src/skills/ignore_match.rs:689:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-session-core/src/recovery.rs:224:1`，`clippy::large_enum_variant`（既存）
- `crates/kiana-session-core/src/session_manager.rs:5059:9`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-session-core/src/session_manager.rs:6493:9`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-session-core/src/session_manager.rs:6494:9`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-session/src/agent_session/core_init.rs:857:17`，`clippy::collapsible_if`（既存）
- `crates/kiana-session/src/agent_session/setup.rs:323:6`，`clippy::result_large_err`（既存）
- `crates/kiana-session/src/agent_session/tests.rs:193:11`，`clippy::needless_update`（既存）
- `crates/kiana-session/src/agent_session_services.rs:521:11`，`clippy::needless_update`（既存）
- `crates/kiana-session/src/subagent/runner.rs:455:9`，`clippy::collapsible_if`（既存）
- `crates/kiana-session/src/subagent/task_tool.rs:255:5`、`crates/kiana-session/src/subagent/task_tool.rs:254:5`，`clippy::field_reassign_with_default`（既存）
- `crates/kiana-session/src/subagent/task_tool.rs:260:5`、`crates/kiana-session/src/subagent/task_tool.rs:256:5`，`clippy::field_reassign_with_default`（既存）
- `crates/kiana-session/src/work_context.rs:77:5`，`clippy::double_ended_iterator_last`（既存）
- `crates/kiana-session/tests/approval_broker.rs:301:13`，`clippy::let_and_return`（既存）
- `crates/kiana-telemetry/src/timsort.rs:516:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-telemetry/src/timsort.rs:517:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-telemetry/src/timsort.rs:518:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-telemetry/src/timsort.rs:519:5`，`clippy::doc_lazy_continuation`（既存）
- `crates/kiana-tui/src/tui.rs:957:36`，`clippy::type_complexity`（既存）

## 四、与计划和任务书的偏差

1. 增加 `BackgroundTaskJournal::list_delivered`。计划 S7 的落点未列出两个 journal 文件。`list_recoverable` 返回该查询的补集，`list_for_session` 要求明确的会话 ID。跨会话保留期清理使用新增的只读查询，durable 实现沿用 `all_sessions` 在扫描时跳过其他进程持锁目录的行为。
2. 在 `ContinuityOptions` 增加 `background_retention_ms`，并由持有 `SettingsManager` 的 `core_init.rs` 注入。保留期与 S6 的并发上限共用一次 settings 读取。恢复接口经 `ContinuityRuntime::options()` 取已解析值，并提供缺省值。
3. `sweep_and_prune` 采用 AC15 的显式保留期参数。会话入口提供生效值，管理器按单次调用传入的值判定。
4. `sweep_background_tasks` 保持 `Result<Option<SweepReport>, BackgroundTaskError>`。清理报告留在管理器入口，SDK 的启动调用与 `continuity_wiring` 的既有恢复断言沿用原接口。
5. 按任务书使用可信本地 journal 的 `output_path`，未增加 `output_dir` 归属校验。对输出路径的最后一段使用 `symlink_metadata` 和 `remove_file`，符号链接本身被删除，链接目标保留。
6. `retention_ms=0` 在纯函数和管理器均立即返回空结果。管理器由此省去 durable journal 的跨会话快照与租约操作。
7. 在原有五个用例内增加顺序判别场景。过期且未投递的终态记录经恢复投递后，在同一次启动清理中被删除。若将清理提前，该条记录会被跳过，用例会失败。

## 五、范围与边界

- AC15 的清理入口随会话启动执行一次，周期调度超出本切片范围。
- 输出读取和专用过期错误归 WP19，通用读取仍以 `NotFound` 表示文件缺失。
- 无界面验收、旧格式兼容与产品文档归 S8。

保留全部 journal 记录和字段。`PruneReport` 只通过内存返回。测试使用显式时间和保留期参数，新增测试无环境变量修改或忽略标记。

## 六、工作区状态和差异统计

快照包含开始前已有的计划及文档改动。`git diff --stat` 统计已跟踪文件，新建的 Rust 文件与本报告列于 `git status --short`。

`git status --short`

```text
 M crates/kiana-session/src/agent_session/core_init.rs
 M crates/kiana-session/src/agent_session/recovery_api.rs
 M crates/kiana-session/src/background/durable.rs
 M crates/kiana-session/src/background/journal.rs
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
?? crates/kiana-session/src/background/retention.rs
?? crates/kiana-session/tests/background_retention.rs
?? docs/plans/design/work-design/00-DYNAMIC-AMENDMENT.md
?? docs/plans/logs/WP05-S4b.exit
?? docs/plans/logs/WP05-S4b.final.md
?? docs/plans/logs/WP05-S5.exit
?? docs/plans/logs/WP05-S5.final.md
?? docs/plans/logs/WP05-S6.exit
?? docs/plans/logs/WP05-S6.final.md
?? docs/plans/logs/WP05-S7.final.md
?? docs/plans/plan/WP-D0-domain-contracts.md
?? docs/plans/plan/WP-D1-dynamic-orchestration-repair.md
?? docs/plans/plan/WP-D2-context-compiler-invalidation.md
?? docs/plans/plan/WP-D3-independent-acceptance.md
?? docs/plans/plan/WP-D4-local-trust-approval.md
?? docs/plans/slices/WP05-S7_base.txt
?? docs/plans/slices/WP05-S7_head.md
?? docs/plans/slices/WP05-S7_result.md
?? docs/plans/slices/WP05-S7_tail.md
?? docs/plans/slices/WP05-S7_task.md
?? docs/research/work-dynamic-architecture-survey.md
```

`git diff --stat`

```text
 .../kiana-session/src/agent_session/core_init.rs   |   7 +-
 .../src/agent_session/recovery_api.rs              |  19 ++-
 crates/kiana-session/src/background/durable.rs     |  21 +++
 crates/kiana-session/src/background/journal.rs     |  18 +++
 crates/kiana-session/src/background/mod.rs         |  61 ++++++++
 crates/kiana-session/src/continuity.rs             |   5 +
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
 16 files changed, 298 insertions(+), 85 deletions(-)
```
