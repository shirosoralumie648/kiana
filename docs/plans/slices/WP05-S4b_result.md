# WP05-S4b 验收报告

## 一、改动文件与行为

| 文件 | 行为变化 |
| --- | --- |
| `crates/kiana-extensions/src/runner/mod.rs` | 新建上下文时依次取子代理作用域 cwd、按允许根校验的会话 shell cwd、构造期 cwd。读出绑定快照后释放锁，再校验目录。越界或失效时只读回落。临时 runner 共享同一份绑定。 |
| `crates/kiana-session/src/agent_session/builtin_tools.rs` | 执行策略刷新后同步 Runner 的 cwd 绑定。先复制 Runner 引用并释放锁，再读取 shell 设置和工作区根。关闭 `persistCwd` 时清除绑定。 |
| `crates/kiana-session/src/agent_session/session_init.rs` | 在初始化和重载的共同路径中，Runner 注册后立即绑定会话 cwd。 |
| `crates/kiana-session/src/agent_session/tool_policy.rs` | 内建工具权限请求按实际 cwd 解析，子代理作用域优先。扩展直调同时检查启动目录派生的路径。文件写入按动态 cwd 记账，会话 checkpoint 以启动目录为根。 |
| `crates/kiana-session/tests/shell_cwd_state.rs` | 用注册表包装后的真实 Bash、`read` 和 `ls` 验证顺序调用中的 cwd 跟随、越界回落和 Bash 复位消息。 |
| `docs/plans/slices/WP05-S4b_result.md` | 记录实现、验收和工作区状态。 |

## 二、新增验收

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
cargo nextest run -p kiana-session --test shell_cwd_state
```

退出码 0，3 项通过，0 项跳过。

- `session_cwd_follows_shell` 通过，既有断言完整保留。
- `builtin_tools_follow_shell_cwd` 通过。Bash 输出和 `session.session_cwd()` 都是 `P/sub` 的物理路径，相对 `read` 取得子目录内容，无参数 `ls` 列出子目录条目。
- `builtin_tools_fall_back_when_shell_cwd_is_outside` 通过。失败的 Bash 命令保留根外状态，`read` 和 `ls` 回落到 `P`，下一次 Bash 输出复位消息并恢复会话 cwd。

## 三、编译、回归与自检

```bash
cargo check -p kiana-extensions -p kiana-session --tests
cargo nextest run -p kiana-session --lib builtin_tools
cargo nextest run -p kiana-session --lib permission
cargo nextest run -p kiana-session --test agent_session_bash_persistence \
  --test agent_session_dynamic_tools --test agent_session_tool_orchestration \
  --test base_tools_override_authz --test cross_crate_wiring --test subagent_nested_authz
cargo nextest run -p kiana-extensions --lib
```

| 检查 | 结果 |
| --- | --- |
| 两个 crate 的 `cargo check --tests` | 退出码 0。 |
| `kiana-session --lib builtin_tools` | 退出码 0，2 项通过，365 项被筛选。 |
| `kiana-session --lib permission` | 退出码 0，15 项通过，352 项被筛选。 |
| `kiana-session` 六组集成回归 | 退出码 100，31 项运行，30 项通过，1 项环境失败。 |
| `kiana-extensions --lib` | 退出码 0，63 项通过，0 项跳过。 |

六组集成回归中，`agent_session_bash_persistence` 16 项通过、1 项失败，`agent_session_dynamic_tools` 5 项通过，`agent_session_tool_orchestration`、`base_tools_override_authz` 和 `subagent_nested_authz` 各 2 项通过，`cross_crate_wiring` 3 项通过。

`agent_session_bash_persistence::executes_bash_commands_and_records_the_result` 在改动前的缓存二进制与改动后重建的二进制中，均于 `agent_session_bash_persistence.rs:250` 的 `result.output.contains("hello")` 断言失败。改动后用薄包装调用原 `/usr/bin/bwrap`，采集了 `--unshare-net` 与 stderr，退出码 101。独立探针 `bwrap --unshare-net --bind / / /bin/true` 退出 1，输出相同的权限错误。回归用例保留原样。

```text
bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted
```

```bash
cargo fmt --check -p kiana-extensions > /tmp/WP05-S4b-fmt-extensions.txt 2>&1; echo $?
cargo fmt --check -p kiana-session > /tmp/WP05-S4b-fmt-session.txt 2>&1; echo $?
grep -c '^Diff in ' /tmp/WP05-S4b-fmt-extensions.txt
sed -E 's/^Diff in (.+):[0-9]+:$/\1/' /tmp/WP05-S4b-fmt-session.txt | sort -u
cargo clippy -p kiana-extensions -p kiana-session --all-targets \
  > /tmp/WP05-S4b-clippy.txt 2>&1; echo $?
git diff --check
git diff -- Cargo.lock ':(glob)**/Cargo.toml'
```

两条 `cargo fmt --check` 均退出 1，输出与改动前逐字一致。`kiana-extensions` 仅有 `src/index.rs` 的 1 处既有差异，`kiana-session` 有 54 处、18 个文件的既有差异。五个触点源码文件均无格式差异。

Clippy 退出码 0。按源码位置和诊断标题去重，70 条警告均与 S4a 或更早的 Clippy 日志匹配，对应源码与基线一致。触点文件无 Clippy 警告。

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

`git diff --check` 退出码 0，`Cargo.lock` 和各 `Cargo.toml` 的差异为空。既有用例和断言完整保留，新增用例直接执行真实 shell，均沿用当前线程的 `LocalSet` 测试方式。

## 四、与计划和任务书的偏差

1. `ShellCwdBinding` 同时保存状态与允许根。失败的 Bash 命令可能将根外 cwd 写入状态，后续 `ls {}` 又没有显式路径参数。Runner 在创建上下文时用 `current_or_initial(&roots)` 只读回落，确保实际执行目录在允许范围内，并保留下一次 Bash 的复位提示。
2. `set_shell_cwd` 接收状态和根列表，`clear_shell_cwd` 在关闭 `persistCwd` 时恢复使用构造期 cwd。`RunnerCore::new` 沿用现有签名，两种操作只更新共享绑定。
3. `Core::refresh_runner_shell_cwd()` 统一服务于 Runner 安装与执行策略刷新。模式切换、附加目录以及持久化工作区授权变化经刷新入口生效。基线的 `set_permission_rules` 只替换规则，首次建引擎使用同一组启动目录与附加目录，根集合因此相同。
4. 内建工具权限请求与 Runner 共用 cwd 选择规则，包含对子代理作用域的优先处理。扩展直调可能调用会话工具或同名独立工具，因此动态 cwd 偏离启动目录时，两套目录派生出的路径均参与校验。
5. `record_tool_effects` 以 `bash_cwd_for_spawn()` 取得工作目录，再用既有账本格式记录文件路径。`checkpoint_before_mutating_tool` 继续以会话启动目录生成快照。

两个新增用例按任务书断言。越界用例分别核对复位提示、标准输出首行的物理路径和复位后的会话状态。

## 五、范围与已知限制

- 已物化的长驻扩展 JS `ctx.cwd` 使用创建时的快照，其刷新归 WP15。新建工具和事件上下文读取当前 cwd。
- 状态栏、S5 输出限额、S6／S7 后台并发与保留期、S8，以及 SDK Bash 的 cwd 采集、PowerShell 持久 cwd、子代理作用域内的持久化均在本切片范围之外。
- checkpoint 与恢复以启动目录为根，附加目录中的文件仍受既有快照范围限制。启动目录下的子目录写入按该子目录入账，启动目录的恢复流程若找不到对应账本条目，会将文件列入 `skipped_no_ledger`。
- 权限预检、工具上下文构造和工具结果记账各取一次 cwd。并行调用期间 Bash 若更新状态，这些时点可能得到不同目录。验收覆盖顺序调用，每次 Runner 读取仍独立校验允许根。

## 六、工作区

HEAD 为 `a2aa797146d68011d31b826241aaa704b82e7890`。下列命令输出包含切片开始前已有以及验证期间并行出现的工作区改动。切片改动留在工作区，新报告以未跟踪文件出现在状态输出中。

```text
$ git status --short
 M crates/kiana-extensions/src/runner/mod.rs
 M crates/kiana-session/src/agent_session/builtin_tools.rs
 M crates/kiana-session/src/agent_session/session_init.rs
 M crates/kiana-session/src/agent_session/tool_policy.rs
 M crates/kiana-session/tests/shell_cwd_state.rs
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
?? docs/plans/design/work-design/00-DYNAMIC-AMENDMENT.md
?? docs/plans/logs/WP05-S4b.final.md
?? docs/plans/plan/WP-D0-domain-contracts.md
?? docs/plans/plan/WP-D1-dynamic-orchestration-repair.md
?? docs/plans/plan/WP-D2-context-compiler-invalidation.md
?? docs/plans/plan/WP-D3-independent-acceptance.md
?? docs/plans/plan/WP-D4-local-trust-approval.md
?? docs/plans/slices/WP05-S4b_base.txt
?? docs/plans/slices/WP05-S4b_head.md
?? docs/plans/slices/WP05-S4b_result.md
?? docs/plans/slices/WP05-S4b_tail.md
?? docs/plans/slices/WP05-S4b_task.md
?? docs/research/work-dynamic-architecture-survey.md

$ git diff --stat
 crates/kiana-extensions/src/runner/mod.rs          |  28 +++-
 .../src/agent_session/builtin_tools.rs             |  14 ++
 .../src/agent_session/session_init.rs              |   1 +
 .../kiana-session/src/agent_session/tool_policy.rs |  10 +-
 crates/kiana-session/tests/shell_cwd_state.rs      | 142 +++++++++++++++++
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
 15 files changed, 364 insertions(+), 83 deletions(-)
```
