# WP05-S8 验收报告

起点提交为 `4a9552a98407b7efd31921d790b2eb594e00efc0`。

## 1. 改动文件

| 文件 | 内容 |
| --- | --- |
| `crates/kiana-session/tests/shell_compat.rs` | 新增三个旧格式兼容用例，覆盖 settings 启动、v1 会话恢复及后台 journal 清理。 |
| `crates/kiana-session/tests/shell_headless.rs` | 新增一个无 UI 用例，覆盖执行、cwd、sweep 和快照失败后的诊断。 |
| `crates/kiana-tools/tests/shell_diagnostics.rs` | 新增工具结果 JSON 的逐字节回归。 |
| `crates/kiana-tools/tests/fixtures/shell_diagnostics_golden.json` | 固定带快照警告的完整工具结果字节。 |
| `docs/shell-runtime.md` | 记录运行时配置、五项设计决策、迁移与回滚、两个诊断通道。 |
| `ARCHITECTURE.md` | §4.11 记录 cwd 状态所有权与传播，附录 A 补充一行依赖说明。 |
| `docs/plans/slices/WP05-S8_result.md` | 记录本切片的命令、结果和验收环境。 |

## 2. 新增验收

构建、检查和 nextest 命令使用 `RUSTC_WRAPPER=` 与 `CARGO_TARGET_DIR=/data/cargo-target`。以下命令的退出码均为 `0`，各 nextest 选择器均先确认有匹配项。

| 原始命令 | 实测结果 |
| --- | --- |
| `cargo build -p kiana-env` | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 7.35s``。 |
| `cargo check -p kiana-session --tests` | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.60s``。 |
| `cargo check -p kiana-tools --tests` | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 28.73s``。 |
| `cargo nextest list -p kiana-session --test shell_compat` | 3 个匹配。 |
| `cargo nextest list -p kiana-session --test shell_headless -E 'test(headless_shell_smoke)'` | 1 个匹配。 |
| `cargo nextest list -p kiana-tools --test shell_diagnostics -E 'test(shell_diagnostics_byte_golden)'` | 1 个匹配。 |
| `cargo nextest run -p kiana-session --test shell_compat` | `3 tests run: 3 passed, 0 skipped`。 |
| `cargo nextest run -p kiana-session --test shell_headless` | `1 test run: 1 passed, 0 skipped`。 |
| `cargo nextest run -p kiana-tools --test shell_diagnostics` | `1 test run: 1 passed, 0 skipped`。 |

- `legacy_settings_load_and_start_session` 验证旧配置读取无错误，两个有效字段和旧 path getter 返回指定值。两个诊断均为 Warning，顺序为 path、prefix，文案逐字匹配，注入该 SettingsManager 后会话启动成功。
- `legacy_session_resume_starts_in_the_recorded_cwd` 验证 v1 header 提供初始 cwd，首条 `pwd` 的规范路径为项目目录。`cd sub` 后会话 cwd 和 `pwd` 均指向子目录。dispose 后用同一文件恢复，cwd 字符串和首条 `pwd` 都回到记录的项目目录。
- `legacy_background_journal_is_readable_and_pruned_by_retention` 验证最小旧 JSON 的可选字段默认值以及 `list`、`task` 读出。无 PID 的 R 被终态化为 `Interrupted`，原因是 `process_lost`，终态时间位于 sweep 调用范围内，输出和记录字节数均保留。过期且已投递的 A 只删除输出文件，任务记录可读。清理报告为 `removed=["A"]`、`missing=[]`、`removed_bytes=3`。
- `headless_shell_smoke` 验证关闭快照和登录模式时 `prompt` 成功、命令输出含 `ok`、`is_error == false`、`details.is_none()`。会话 cwd 等于临时目录，无后台 manager 时 sweep 返回 `Ok(None)`。快照目录创建失败时命令仍成功，输出含 `ok`，详情仅有一条类型为 `warning` 的快照回退诊断，命令正文无这条诊断。
- `shell_diagnostics_byte_golden` 使用类型化的 `ShellToolDiagnostic` 构造工具结果，对 `serde_json::to_value` 经 `kiana_json::stringify` 得到的完整字符串与 `include_str!` 载入的 263 字节 fixture 逐字节比较。诊断项字段顺序为 `type`、`message`，无尾随换行。

```text
$ tail -c 1 crates/kiana-tools/tests/fixtures/shell_diagnostics_golden.json | xxd
00000000: 7d                                       }
```

## 3. 回归与自检

### 既有回归

| 选择器核对命令 | 匹配数 | 回归命令 | 实测结果 |
| --- | ---: | --- | --- |
| `cargo nextest list -p kiana-config --test shell_settings` | 15 | `cargo nextest run -p kiana-config --test shell_settings` | 15 通过，退出 0。 |
| `cargo nextest list -p kiana-config --test settings_migrations` | 12 | `cargo nextest run -p kiana-config --test settings_migrations` | 12 通过，退出 0。 |
| `cargo nextest list -p kiana-config --test config_schemas` | 19 | `cargo nextest run -p kiana-config --test config_schemas` | 19 通过，退出 0。 |
| `cargo nextest list -p kiana-tools --test shell_timeout` | 11 | `cargo nextest run -p kiana-tools --test shell_timeout` | 11 通过，退出 0。 |
| `cargo nextest list -p kiana-tools --test shell_login` | 3 | `cargo nextest run -p kiana-tools --test shell_login` | 3 通过，退出 0。 |
| `cargo nextest list -p kiana-session --test shell_cwd_state` | 3 | `cargo nextest run -p kiana-session --test shell_cwd_state` | 3 通过，退出 0。 |
| `cargo nextest list -p kiana-session --test sdk_session_manager` | 4 | `cargo nextest run -p kiana-session --test sdk_session_manager` | 默认 bwrap 下 2 通过、2 失败，退出 100。 |
| `cargo nextest list -p kiana-session --test background_retention` | 5 | `cargo nextest run -p kiana-session --test background_retention` | 5 通过，退出 0。 |

SDK 默认回归中，`exposes_current_session_state_to_the_builtin_bash_tool` 的工具输出包含 `bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted`。`derives_cwd_from_an_explicit_session_manager_when_cwd_is_omitted` 未得到可规范化的 `pwd` 输出。改用项目支持的后端后，`KIANA_SANDBOX=landlock cargo nextest run -p kiana-session --test sdk_session_manager` 退出 0，原始摘要为 `4 tests run: 4 passed, 0 skipped`。

### 补充选择器核对

以下命令均退出 0。对应测试由五 crate 全量运行覆盖。

| 原始命令 | 匹配数 |
| --- | ---: |
| `cargo nextest list -p kiana-config --test shell_settings -E 'test(validate_shell_matrix)'` | 1 |
| `cargo nextest list -p kiana-tools --test tool_definitions_golden` | 4 |
| `cargo nextest list -p kiana-core --test shell_spawn_args` | 6 |
| `cargo nextest list -p kiana-core --test shell_spawn_args -E 'test(script_)'` | 2 |
| `cargo nextest list -p kiana-tools --test shell_snapshot` | 9 |
| `cargo nextest list -p kiana-tools --test shell_persist_cwd` | 12 |
| `cargo nextest list -p kiana-permissions --test cwd_roots` | 1 |
| `cargo nextest list -p kiana-tools --test output_budget` | 5 |
| `cargo nextest list -p kiana-tools --test shell_max_output_chars` | 3 |
| `cargo nextest list -p kiana-session --test shell_max_output_chars` | 1 |
| `cargo nextest list -p kiana-session --test background_limits` | 4 |
| `cargo nextest list -p kiana-config --test settings_migrations -E 'test(shell_migration_backup_and_rollback)'` | 1 |
| `cargo nextest list -p kiana-config --test settings_migrations -E 'test(shell_migration_is_idempotent)'` | 1 |
| `cargo nextest list -p kiana-tools --test shell_timeout -E 'test(timeout_unit_compat)'` | 1 |
| `cargo nextest list -p kiana-config --test shell_settings -E 'test(shell_write_byte_golden)'` | 1 |
| `cargo nextest list -p kiana-config --test shell_settings -E 'test(shell_write_is_idempotent)'` | 1 |
| `cargo nextest list -p kiana-session --test shell_compat -E 'test(legacy_settings_load_and_start_session)'` | 1 |
| `cargo nextest list -p kiana-session --test shell_compat -E 'test(legacy_session_resume_starts_in_the_recorded_cwd)'` | 1 |
| `cargo nextest list -p kiana-session --test shell_compat -E 'test(legacy_background_journal_is_readable_and_pruned_by_retention)'` | 1 |

AC06 的工具定义 golden 以 S2 提交 `bce744b` 的父提交为对照。两份 JSON 都用以下过滤器删除 plan 指定的四个描述字段，`cmp` 退出 0。

```bash
golden_path=crates/kiana-tools/tests/fixtures/tool-definitions.golden.json
s8_golden_filter='del(.bash.description, .bash.parameters.properties.timeout.description, .powershell.description, .powershell.parameters.properties.timeout.description)'
git show "bce744b^:$golden_path" > /tmp/wp05-s8/tool-definitions-before-s2.json
jq -S "$s8_golden_filter" /tmp/wp05-s8/tool-definitions-before-s2.json > /tmp/wp05-s8/tool-definitions-before-s2-stripped.json
jq -S "$s8_golden_filter" "$golden_path" > /tmp/wp05-s8/tool-definitions-current-stripped.json
cmp /tmp/wp05-s8/tool-definitions-before-s2-stripped.json /tmp/wp05-s8/tool-definitions-current-stripped.json
```

### WP05 用例与五 crate 全量

单独选择 WP05 相关的 19 个测试二进制，选择器匹配 118 个用例，全部通过。下列两条命令均退出 0，运行摘要为 `118 tests run: 118 passed, 0 skipped`。

```bash
s8_filter='binary(shell_settings) | binary(settings_migrations) | binary(config_schemas) | binary(shell_timeout) | binary(tool_definitions_golden) | binary(shell_spawn_args) | binary(shell_login) | binary(shell_snapshot) | binary(shell_persist_cwd) | binary(shell_cwd_state) | binary(cwd_roots) | binary(output_budget) | binary(shell_max_output_chars) | binary(background_limits) | binary(background_retention) | binary(shell_compat) | binary(shell_diagnostics) | binary(shell_headless)'
KIANA_SANDBOX=landlock cargo nextest list -p kiana-config -p kiana-tools -p kiana-core -p kiana-session -p kiana-permissions -E "$s8_filter"
KIANA_SANDBOX=landlock cargo nextest run -p kiana-config -p kiana-tools -p kiana-core -p kiana-session -p kiana-permissions -E "$s8_filter"
```

AC01–AC03 由 `shell_settings` 和 `config_schemas` 覆盖，AC04–AC05 由 `shell_timeout` 覆盖，AC06 由工具定义 golden 覆盖。AC07–AC09 对应 shell 参数、登录和快照用例，AC10–AC12 对应 cwd 状态、权限边界和退出码用例，AC13 对应输出预算和截断用例。AC14–AC15 的后台并发和保留期用例、AC16–AC17 的旧格式和字节 golden、AC19 的 headless 用例均通过。

```text
$ cargo nextest list -p kiana-config -p kiana-tools -p kiana-core -p kiana-session -p kiana-permissions
退出 0，列出 3416 个用例。
$ cargo nextest run -p kiana-config -p kiana-tools -p kiana-core -p kiana-session -p kiana-permissions
    Starting 3416 tests across 283 binaries (7 tests skipped)
     Summary [ 181.500s] 3416 tests run: 3332 passed (1 slow), 84 failed, 7 skipped
退出 100。
```

默认全量中，68 个失败报告 `Operation not permitted` 或 `PermissionDenied`，主要发生在 HTTP 测试绑定本地端口时。7 个 `work_context` 用例在默认 agent 目录写会话锁文件时得到 `EROFS`。其余失败见下方复跑结果。`concurrent_setters_are_never_dropped_from_the_write_queue` 被标记为慢用例并通过。

`KIANA_SANDBOX=landlock cargo nextest list -p kiana-session --test continuity_wiring` 退出 0，匹配 11 个用例。默认全量中该组的后台 Bash 用例因工具未正常执行失败，`KIANA_SANDBOX=landlock cargo nextest run -p kiana-session --test continuity_wiring` 补充复跑退出 0，`11 tests run: 11 passed, 0 skipped`。

为复跑全部用例，同时应用 Landlock 和项目支持的 agent 目录覆盖。该目录通过 `mktemp -d /tmp/wp05-s8/agent.XXXXXX` 创建。

```text
$ KIANA_SANDBOX=landlock KIANA_CODING_AGENT_DIR=/tmp/wp05-s8/agent.7Y6Ln4 cargo nextest list -p kiana-config -p kiana-tools -p kiana-core -p kiana-session -p kiana-permissions
退出 0，列出 3416 个用例。
$ KIANA_SANDBOX=landlock KIANA_CODING_AGENT_DIR=/tmp/wp05-s8/agent.7Y6Ln4 cargo nextest run -p kiana-config -p kiana-tools -p kiana-core -p kiana-session -p kiana-permissions
     Summary [ 177.174s] 3416 tests run: 3344 passed (1 slow), 72 failed, 7 skipped
退出 100。
```

复跑恢复了 7 个 `work_context` 用例和 5 个默认 shell 后端相关用例。剩余 72 个失败如下。

| 数量 | 出错位置与证据 |
| ---: | --- |
| 68 | 既有 HTTP 或遥测用例在创建或绑定本地 TCP 监听器时被当前执行沙箱拒绝。独立的 Python `socket(AF_INET, SOCK_STREAM)` 与 loopback bind 探针同样返回 `PermissionError: [Errno 1] Operation not permitted`。 |
| 2 | `porting_e2e::workspace_write_shell_uses_real_bubblewrap_or_reports_backend_unavailable` 直接指定 bwrap，`execution_policy_gate::execute_bash_entry_point_uses_the_same_workspace_write_policy` 在构造执行器前清除后端覆盖。两者继续走 bwrap。独立探针 `bwrap --unshare-net --ro-bind / / /bin/true` 退出 1，输出 `bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted`。 |
| 2 | `find` 的两个 `fd_argv_*` 用例在 `/tmp` 下构造工作区外夹具。当前执行沙箱可见的 `/tmp/.git` 命中工具的父目录探测，因此构造的参数缺少仓库外才使用的 `--no-require-git`。 |

两轮全量的慢用例均通过。剩余失败在复跑中仍可重现，AC18 的五 crate 零失败门禁未达成。完整本机日志位于 `/tmp/wp05-s8/run-full.log` 和 `/tmp/wp05-s8/run-full-landlock.log`。

### 格式、lint 与依赖

```bash
cargo fmt --check -p kiana-config -p kiana-tools -p kiana-core -p kiana-session > /tmp/WP05-S8-fmt.txt 2>&1
echo $?
grep -c '^Diff in ' /tmp/WP05-S8-fmt.txt
grep '^Diff in ' /tmp/WP05-S8-fmt.txt | sed -E 's/:[0-9]+:?$//' | sort | uniq -c
cmp /tmp/wp05-s8/fmt-before.txt /tmp/WP05-S8-fmt.txt
echo $?
rustfmt --check --edition 2024 --config skip_children=true crates/kiana-session/tests/shell_compat.rs crates/kiana-session/tests/shell_headless.rs crates/kiana-tools/tests/shell_diagnostics.rs
```

`cargo fmt --check` 前后均退出 1，均有 57 处差异。逐文件聚合为 `kiana-session` 54 处、18 文件，`kiana-core` 3 处、2 文件，`kiana-config` 和 `kiana-tools` 各 0 处。`cmp` 退出 0，两份完整日志相同。三个新增 Rust 文件的独立检查退出 0。

```bash
cargo clippy -p kiana-config -p kiana-tools -p kiana-core -p kiana-session -p kiana-permissions --all-targets --message-format=short > /tmp/wp05-s8/clippy-before.log 2>&1
echo $?
grep -E 'warning:|error:' /tmp/wp05-s8/clippy-before.log | sort | uniq -c > target/wp05-s8-clippy-baseline.txt
cargo clippy -p kiana-config -p kiana-tools -p kiana-core -p kiana-session -p kiana-permissions --all-targets --message-format=short > /tmp/wp05-s8/clippy-after.log 2>&1
echo $?
grep -E 'warning:|error:' /tmp/wp05-s8/clippy-after.log | sort | uniq -c > target/wp05-s8-clippy-after.txt
diff target/wp05-s8-clippy-baseline.txt target/wp05-s8-clippy-after.txt
```

clippy 开工前和收尾均退出 0。两份排序聚合日志各 55 行，`diff` 无输出，退出 0。

```text
$ cargo tree -p kiana-session --edges normal | grep -c kiana-interactive || true
0
```

`find crates -name '*.snap.new'` 无输出。`git diff -- Cargo.lock` 无输出。`git diff --check` 退出 0。`git diff -- ARCHITECTURE.md` 仅有两处增加，共 11 行，其中附录 A 增加一行。`grep -in shell docs/implementation/kiana-v1/SPEC-V1.1-DELTA.md` 无输出，退出 1。

## 4. 与 plan 的偏差

1. plan 的 known_keys 计数写作 63/61。已核对现有 `schema.rs` 注释和 `config_schemas.rs` 的 `settings_input_mirrors_the_65_top_level_properties`，实际为 `SettingsInput` 65 项、`Settings` 63 项。已核对，无需改动。
2. `shell_migration_backup_and_rollback` 与 `shell_migration_is_idempotent` 已由 S1 交付，S8 通过既有 `settings_migrations` 二进制回归。回滚演练记入运行时文档。
3. AC17 的 `shell_write_golden.json` 已由 S1 交付，S8 回归 `shell_write_byte_golden` 和 `shell_write_is_idempotent`，新增的字节 fixture 为 `shell_diagnostics_golden.json`。
4. 会话层没有 `with_command_runner` 注入点。headless 测试把普通文件作为快照目录的父路径，以 ENOTDIR 进入同一个 `SnapshotFailure::Failed` 分支，断言相同回退警告。
5. 架构文档的通用禁改约定与 AC18 的文档交付冲突。本切片按任务白名单新增 §4.11 和附录 A 一行，分别记录 Shell cwd 状态与依赖结论。
6. `SPEC-V1.1-DELTA.md` 无 shell 章节。无需改。
7. S2 的 `shell_timeout.rs::timeout_unit_compat` 已覆盖旧 transcript 的 `timeout: 30`。S8 在既有 `shell_timeout` 二进制中回归，仍按 30 秒解析。

Q4 按实际包装脚本记录为保存 `$?` 后执行 `exit $kiana_shell_exit`。Claude Code 的 `cmd && pwd` 在命令失败时跳过 cwd 捕获，原命令的非零状态仍会传出。

### 发现的产品缺陷与修复

新增用例全部通过，未发现需要修复的产品缺陷。源代码无差异。

## 5. 未做与偏离

AC18 的文档项已核对。运行时文档和两处白名单架构说明已完成，现有 schema 计数 65/63 已满足当前约定，`SPEC-V1.1-DELTA.md` 无 shell 章节，无需改。

五 crate 全量门禁因 §3 所列执行环境限制未达成。WP05 专项和既有 SDK、continuity 回归已完成。

新增测试无 `#[ignore]`，既有测试及夹具无改动。用例以显式参数与文件驱动，不调用进程环境修改 API。所有测试均使用 nextest 验收。

工作区在开始前已有 32 条状态。完整的状态和统计输出见 §6，按开工前快照求差集只有本切片触点。

## 6. 工作区原始输出

```text
$ git status --short
 M ARCHITECTURE.md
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
?? crates/kiana-session/tests/shell_compat.rs
?? crates/kiana-session/tests/shell_headless.rs
?? crates/kiana-tools/tests/fixtures/shell_diagnostics_golden.json
?? crates/kiana-tools/tests/shell_diagnostics.rs
?? docs/plans/design/work-design/00-DYNAMIC-AMENDMENT.md
?? docs/plans/logs/WP05-S4b.exit
?? docs/plans/logs/WP05-S4b.final.md
?? docs/plans/logs/WP05-S5.exit
?? docs/plans/logs/WP05-S5.final.md
?? docs/plans/logs/WP05-S6.exit
?? docs/plans/logs/WP05-S6.final.md
?? docs/plans/logs/WP05-S7.exit
?? docs/plans/logs/WP05-S7.final.md
?? docs/plans/logs/WP05-S8.final.md
?? docs/plans/plan/WP-D0-domain-contracts.md
?? docs/plans/plan/WP-D1-dynamic-orchestration-repair.md
?? docs/plans/plan/WP-D2-context-compiler-invalidation.md
?? docs/plans/plan/WP-D3-independent-acceptance.md
?? docs/plans/plan/WP-D4-local-trust-approval.md
?? docs/plans/slices/WP05-S8_base.txt
?? docs/plans/slices/WP05-S8_head.md
?? docs/plans/slices/WP05-S8_result.md
?? docs/plans/slices/WP05-S8_tail.md
?? docs/plans/slices/WP05-S8_task.md
?? docs/research/work-dynamic-architecture-survey.md
?? docs/shell-runtime.md
```

```text
$ git diff --stat
 ARCHITECTURE.md                                    |  11 ++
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
 11 files changed, 186 insertions(+), 77 deletions(-)
```

按开工前后的 `git status --porcelain=v1` 求差集，新增 7 条状态，均为本切片声明的文件。原有 32 条状态仍在。`git diff --stat` 统计已跟踪文件，新建文件见状态输出。
