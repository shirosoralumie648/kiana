# WP05-S5 验收报告

## 一、改动文件与行为

| 文件 | 行为变化 |
| --- | --- |
| `crates/kiana-core/src/output_budget.rs` | 新增 `apply_output_budget_with_policy`。原入口用默认策略委托给新入口，沿用工具名映射、预算常量和落盘流程。新增默认 30,000 字符及指定策略用例。 |
| `crates/kiana-tools/src/definition.rs` | 两个包装入口共用 `BudgetedExecute`，传递可选的 `shell_max_output_chars`，并将其加入 `OutputBudgetOptions` 的 `Debug`。覆盖只应用于 `bash`、`powershell`、`shell`。文本替换与 artifact 元数据沿用既有流程。 |
| `crates/kiana-session/src/agent_session/tool_registry.rs` | 注册表重建时读取 `get_shell_settings().max_output_chars`，通过 `try_into().ok()` 转成可选预算。转换溢出时沿用工具默认策略。热重载沿用已有的工具重建调用链。 |
| `crates/kiana-tools/tests/output_budget.rs` | 三处既有构造点补 `None`。新增 Bash 包装器覆盖、grep 5,000 字符原样返回用例。 |
| `crates/kiana-tools/tests/shell_persist_cwd.rs` | 既有退出码回归的构造点补 `None`。 |
| `crates/kiana-tools/tests/shell_max_output_chars.rs` | 执行真实 `seq`，验证 1,000 字符预算、预算 artifact 和 Bash 完整输出文件，以及高预算下 Bash 的行截断。另验证 grep 20,000 字符原样返回。 |
| `crates/kiana-session/tests/shell_max_output_chars.rs` | 在单线程 `LocalSet` 上从会话注册表执行内建 Bash，验证 `settings` 到包装器的接线。 |
| `docs/plans/slices/WP05-S5_result.md` | 记录实现、实测结果、偏差及工作区快照。 |

## 二、新增验收

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
cargo nextest run -p kiana-core --lib output_budget
cargo nextest run -p kiana-tools --test output_budget
cargo nextest run -p kiana-tools --test shell_max_output_chars
cargo nextest run -p kiana-session --test shell_max_output_chars
```

四条命令均退出 0，共 19 项通过。Core 命令按 `output_budget` 筛选了 96 项。

| 命令目标 | 用例 | 结果 |
| --- | --- | --- |
| Core `output_budget` | `small_output_is_untouched` | 通过。 |
| Core `output_budget` | `ten_megabyte_bash_output_wrapper_is_under_fifty_thousand_chars` | 通过。 |
| Core `output_budget` | `bash_cap_is_thirty_thousand_without_artifact` | 通过。 |
| Core `output_budget` | `edit_cap_is_one_hundred_thousand` | 通过。 |
| Core `output_budget` | `read_is_unbounded_but_spills_above_threshold` | 通过。 |
| Core `output_budget` | `middle_out_keeps_head_and_tail` | 通过。 |
| Core `output_budget` | `secret_is_redacted_in_preview_and_artifact` | 通过。 |
| Core `output_budget` | `spilled_json_includes_structural_outline_with_offsets` | 通过。 |
| Core `output_budget` | `default_shell_cap_remains_thirty_thousand` | 通过。默认 30,000，30,001 字符触发截断和落盘。 |
| Core `output_budget` | `shell_override_caps_shell_tools_but_not_read` | 通过。三个 shell 名称均可应用指定策略，`read` 默认入口原样返回 5,000 字符。 |
| Tools `output_budget` | `ten_megabyte_output_is_wrapped_under_50k_and_artifact_is_byte_exact` | 通过。10 MiB 的 artifact 回读与原文逐字节相同。 |
| Tools `output_budget` | `small_output_is_returned_unchanged` | 通过。 |
| Tools `output_budget` | `edit_output_cap_is_one_hundred_thousand` | 通过。 |
| Tools `output_budget` | `override_caps_shell_tool_via_wrapper` | 通过。1,000 字符预算触发落盘，预览连包装在 1,512 字符以内。 |
| Tools `output_budget` | `override_does_not_affect_grep` | 通过。grep 默认上限 30,000，5,000 字符原样返回。 |
| Tools `shell_max_output_chars` | `override_truncates_real_bash_output` | 通过。预览连包装在 1,512 字符以内，artifact 可回读，Bash 完整输出为 5,000 行，退出码为 0。 |
| Tools `shell_max_output_chars` | `large_override_still_respects_bash_line_truncation` | 通过。`truncatedBy == "lines"`，`outputLines == 2000`，预算层无 artifact，退出码为 0。 |
| Tools `shell_max_output_chars` | `grep_is_not_affected_by_shell_override` | 通过。grep 默认上限 30,000，20,000 字符原样返回且无 artifact。 |
| Session `shell_max_output_chars` | `session_shell_settings_limit_builtin_bash_output` | 通过。注册表中的 Bash 应用 1,000 字符预算，返回截断详情和 artifact 元数据，退出码为 0。 |

```bash
cargo nextest run -p kiana-tools --test shell_max_output_chars --success-output immediate
```

测量命令退出 0，3 项通过。`seq 1 5000` 的可见预览连包装共 1,155 字符，Bash 完整输出共 5,000 行。`seq 1 3000` 的可见结果共 2,002 行，包含 Bash 脚注。

## 三、编译、回归与自检

```bash
cargo check -p kiana-core -p kiana-tools -p kiana-session --tests
cargo nextest run -p kiana-tools --test shell_persist_cwd
cargo nextest run -p kiana-tools --test bash
cargo nextest run -p kiana-session --test shell_cwd_state
cargo nextest run -p kiana-session --lib builtin_tools
```

| 命令目标 | 退出码 | 结果 |
| --- | ---: | --- |
| 三个 crate 的 `check --tests` | 0 | 测试目标编译通过。 |
| `kiana-tools --test shell_persist_cwd` | 0 | 12 项通过。 |
| `kiana-tools --test bash` | 0 | 35 项通过。 |
| `kiana-session --test shell_cwd_state` | 0 | 3 项通过。 |
| `kiana-session --lib builtin_tools` | 0 | 2 项通过，365 项被筛选。 |

补充运行 `cargo nextest run -p kiana-config --test shell_settings`，退出 0，15 项通过。既有 `shell_settings_defaults` 验证默认 30,000，`validate_shell_matrix` 验证拒绝 150,001。配置解析沿用既有非法值回落。

```bash
cargo fmt --check -p kiana-core > /tmp/WP05-S5-fmt-core.txt 2>&1; echo $?
cargo fmt --check -p kiana-tools > /tmp/WP05-S5-fmt-tools.txt 2>&1; echo $?
cargo fmt --check -p kiana-session > /tmp/WP05-S5-fmt-session.txt 2>&1; echo $?
grep '^Diff in ' /tmp/WP05-S5-fmt-core.txt
grep -c '^Diff in ' /tmp/WP05-S5-fmt-tools.txt
sed -nE 's/^Diff in (.*):[0-9]+:?$/\1/p' /tmp/WP05-S5-fmt-session.txt | sort -u
cargo clippy -p kiana-core -p kiana-tools -p kiana-session --all-targets \
  > /tmp/WP05-S5-clippy.txt 2>&1; echo $?
git diff --check
git diff -- Cargo.lock
```

三个 crate 的 `cargo fmt --check` 输出均与基线逐字相同。Core 退出 1，差异仅在 `file_lock.rs:52`、`file_lock.rs:108` 和 `lib.rs:123`。Tools 退出 0，差异 0 处。Session 退出 1，差异 54 处，涉及 18 个文件。所有触点源码和新增测试均通过格式检查。

Clippy 退出 0。按源码位置和诊断标题去重，共 70 条警告，均与 S4b 或更早的 Clippy 日志匹配，诊断所在源码与基线一致。

- `crates/kiana-ai/src/api/openai_completions.rs:711:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-ai/src/api/openai_completions.rs:2149:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-ai/src/providers/mock.rs:156:1` · `clippy::derivable_impls`（既存）
- `crates/kiana-ai/src/request_policy/capabilities.rs:84:1` · `clippy::derivable_impls`（既存）
- `crates/kiana-ai/src/utils/sleep.rs:14:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-ai/src/utils/sleep.rs:15:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-ai/src/utils/streaming_json.rs:372:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-ai/src/utils/streaming_json.rs:373:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-compaction/src/pruning.rs:394:17` · `clippy::collapsible_if`（既存）
- `crates/kiana-compaction/src/pruning.rs:896:17` · `clippy::collapsible_match`（既存）
- `crates/kiana-compaction/src/recovery.rs:242:5` · `clippy::unnecessary_sort_by`（既存）
- `crates/kiana-compaction/src/recovery.rs:389:17` · `clippy::single_char_add_str`（既存）
- `crates/kiana-compaction/src/recovery.rs:460:5` · `clippy::unnecessary_sort_by`（既存）
- `crates/kiana-compaction/src/recovery.rs:530:5` · `clippy::unnecessary_sort_by`（既存）
- `crates/kiana-config/src/lib.rs:65:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-config/src/lib.rs:66:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-config/src/lib.rs:67:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-config/src/lib.rs:68:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-core/src/file_read_cache.rs:162:9` · `clippy::unnecessary_sort_by`（既存）
- `crates/kiana-core/src/git.rs:787:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-core/src/git.rs:788:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-core/src/mcp_servers.rs:1312:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-durable/src/harness/telemetry.rs:18:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-durable/src/harness/telemetry.rs:19:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-durable/src/tools/edit.rs:22:5` · `clippy::doc_overindented_list_items`（既存）
- `crates/kiana-durable/src/tools/edit.rs:24:5` · `clippy::doc_overindented_list_items`（既存）
- `crates/kiana-durable/src/tools/edit.rs:25:5` · `clippy::doc_overindented_list_items`（既存）
- `crates/kiana-durable/src/tools/edit.rs:26:5` · `clippy::doc_overindented_list_items`（既存）
- `crates/kiana-durable/src/tools/edit.rs:33:5` · `clippy::doc_overindented_list_items`（既存）
- `crates/kiana-extensions/src/ui/mod.rs:6698:58` · `clippy::missing_const_for_thread_local`（既存）
- `crates/kiana-extensions/src/virtual_modules.rs:2264:24` · `clippy::unnecessary_lazy_evaluations`（既存）
- `crates/kiana-extensions/src/virtual_modules.rs:2265:24` · `clippy::unnecessary_lazy_evaluations`（既存）
- `crates/kiana-permissions/src/command.rs:2715:20` · `clippy::collapsible_if`（既存）
- `crates/kiana-permissions/src/command.rs:2771:20` · `clippy::collapsible_if`（既存）
- `crates/kiana-permissions/src/policy.rs:685:32` · `clippy::unnecessary_map_or`（既存）
- `crates/kiana-permissions/src/policy.rs:1174:9` · `clippy::question_mark`（既存）
- `crates/kiana-permissions/src/policy.rs:1250:20` · `clippy::manual_map`（既存）
- `crates/kiana-permissions/src/policy.rs:2097:12` · `clippy::question_mark`（既存）
- `crates/kiana-permissions/src/request.rs:837:9` · `clippy::collapsible_if`（既存）
- `crates/kiana-permissions/src/request.rs:843:9` · `clippy::collapsible_if`（既存）
- `crates/kiana-permissions/src/shell.rs:1405:20` · `clippy::collapsible_if`（既存）
- `crates/kiana-resources/src/package/discover.rs:484:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-resources/src/package/discover.rs:485:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-resources/src/package/mod.rs:44:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-resources/src/package/mod.rs:45:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-resources/src/package/mod.rs:46:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-resources/src/skills/definition.rs:403:16` · `clippy::collapsible_if`（既存）
- `crates/kiana-resources/src/skills/discover.rs:22:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-resources/src/skills/discover.rs:23:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-resources/src/skills/ignore_match.rs:30:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-resources/src/skills/ignore_match.rs:31:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-resources/src/skills/ignore_match.rs:689:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-session-core/src/recovery.rs:224:1` · `clippy::large_enum_variant`（既存）
- `crates/kiana-session-core/src/session_manager.rs:5059:9` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-session-core/src/session_manager.rs:6493:9` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-session-core/src/session_manager.rs:6494:9` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-session/src/agent_session/core_init.rs:852:17` · `clippy::collapsible_if`（既存）
- `crates/kiana-session/src/agent_session/setup.rs:323:6` · `clippy::result_large_err`（既存）
- `crates/kiana-session/src/agent_session/tests.rs:193:11` · `clippy::needless_update`（既存）
- `crates/kiana-session/src/agent_session_services.rs:521:11` · `clippy::needless_update`（既存）
- `crates/kiana-session/src/subagent/runner.rs:455:9` · `clippy::collapsible_if`（既存）
- `crates/kiana-session/src/subagent/task_tool.rs:255:5` · `clippy::field_reassign_with_default`（既存）
- `crates/kiana-session/src/subagent/task_tool.rs:260:5` · `clippy::field_reassign_with_default`（既存）
- `crates/kiana-session/src/work_context.rs:77:5` · `clippy::double_ended_iterator_last`（既存）
- `crates/kiana-session/tests/approval_broker.rs:301:13` · `clippy::let_and_return`（既存）
- `crates/kiana-telemetry/src/timsort.rs:516:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-telemetry/src/timsort.rs:517:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-telemetry/src/timsort.rs:518:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-telemetry/src/timsort.rs:519:5` · `clippy::doc_lazy_continuation`（既存）
- `crates/kiana-tui/src/tui.rs:957:36` · `clippy::type_complexity`（既存）

`git diff --check` 退出 0。`git diff -- Cargo.lock` 输出为空，各 `Cargo.toml` 同样无差异。既有用例及其断言完整保留，新增用例无 `#[ignore]`，也未修改进程环境。

## 四、与计划和任务书的偏差

1. 按任务书补充 `kiana-session` 接线测试，覆盖 `settings`、注册表和内建 Bash 包装器整条链路。公共测试夹具默认使用内存 `SessionManager`，这条路径没有 artifact 存储，因此用例传入临时目录中的持久化 `SessionManager` 来运行既有包装流程。
2. AC13 的 2,000 行指标对应 Bash 保留的正文行数。`format_output` 还会追加空行和一行脚注，因此按任务书断言可见文本 `<= 2000 + 2`。实测 2,002 行，`truncatedBy == "lines"` 且 `outputLines == 2000`。
3. S5 计划列出 `tests/output_budget.rs` 的三个构造点。任务书另外补充 `tests/shell_persist_cwd.rs:369`，该处构造现在显式使用 `shell_max_output_chars: None`，供既有退出码用例继续使用默认策略。
4. T3 原拟在预算 artifact 里查找 `2000`。Bash 行截断实际保留 `seq 1 5000` 的末尾 2,000 行，因此 artifact 回读断言正文共 2,000 行、首尾为 `3001` 和 `5000`，并与 `details.truncation.content` 相等。单独沿 Bash 的 `details.fullOutputPath` 回读完整的 5,000 行，并在其中核对独立的 `2000` 行。

## 五、未做或偏离

本切片范围为内建 shell 工具的字符预算接线与相关验收。实现及测试偏差见第四节。后续的后台并发、保留期和兼容性工作分别由 S6、S7 和 S8 承接。

## 六、工作区状态和差异统计

快照包含任务启动前已有的改动和未跟踪文件。本切片新增的两个测试和本报告出现在 `git status --short` 中，`git diff --stat` 统计已跟踪文件。

`git status --short`

```text
 M crates/kiana-core/src/output_budget.rs
 M crates/kiana-session/src/agent_session/tool_registry.rs
 M crates/kiana-tools/src/definition.rs
 M crates/kiana-tools/tests/output_budget.rs
 M crates/kiana-tools/tests/shell_persist_cwd.rs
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
?? crates/kiana-session/tests/shell_max_output_chars.rs
?? crates/kiana-tools/tests/shell_max_output_chars.rs
?? docs/plans/design/work-design/00-DYNAMIC-AMENDMENT.md
?? docs/plans/logs/WP05-S4b.exit
?? docs/plans/logs/WP05-S4b.final.md
?? docs/plans/logs/WP05-S5.final.md
?? docs/plans/plan/WP-D0-domain-contracts.md
?? docs/plans/plan/WP-D1-dynamic-orchestration-repair.md
?? docs/plans/plan/WP-D2-context-compiler-invalidation.md
?? docs/plans/plan/WP-D3-independent-acceptance.md
?? docs/plans/plan/WP-D4-local-trust-approval.md
?? docs/plans/slices/WP05-S5_base.txt
?? docs/plans/slices/WP05-S5_head.md
?? docs/plans/slices/WP05-S5_result.md
?? docs/plans/slices/WP05-S5_tail.md
?? docs/plans/slices/WP05-S5_task.md
?? docs/research/work-dynamic-architecture-survey.md
```

`git diff --stat`

```text
 crates/kiana-core/src/output_budget.rs             |  50 +++++-
 .../src/agent_session/tool_registry.rs             |  14 +-
 crates/kiana-tools/src/definition.rs               |  15 +-
 crates/kiana-tools/tests/output_budget.rs          |  63 +++++++-
 crates/kiana-tools/tests/shell_persist_cwd.rs      |   5 +-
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
 15 files changed, 314 insertions(+), 85 deletions(-)
```
