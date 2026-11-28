# WP06-S1 结果报告

## 1. 目标达成

- `HookEvent` 保留既有 11 个事件，在 `ConfigChange` 后追加 `SubagentStart`、`SubagentStop`、`PermissionRequest`、`Notification`。`metadata()` 集中定义事件名、matcher、退出码 2、stdout、工具名要求和必带输入字段。既有查询 API 委托给矩阵。
- `HookInput` 增加 10 个可选字段和 7 个链式构造器。构造器覆盖代理身份、工具调用 ID、停止标志、末条助手消息、子代理记录路径、通知和审批建议。未设置的字段省略。公开的 `to_json_string()` 继续使用 `kiana_json::stringify` 生成紧凑 JSON。
- `matcher_subject()` 按事件从 `agent_type`、`tool_name` 或 `notification_type` 取得新增事件的匹配值。crate 文档同步事件、matcher、stdin 字段和退出码 2 约定。
- 三组集成测试覆盖元数据及名称往返、v2 输入和 v1 字节兼容、旧 hooks 配置严格加载。六个快照随本次文件变更交付。

| 验收项 | 结论 |
| --- | --- |
| AC01 | 通过。四种代表性 v2 输入固定 JSON 字节，全部 15 个事件的最小输入省略空字段并准确输出事件名。 |
| AC04 | 通过。v1 子集仍输出相同的七个键及顺序。旧 command 和 HTTP hooks 在严格模式下零诊断，子树字节等价。 |
| AC05 | 通过。15 个事件按 `ALL` 顺序快照，名称可往返。四个新事件的 matcher、退出码 2 阻塞位及必带字段与任务矩阵一致。 |

## 2. 改动清单

| 文件 | 行号 | 增删 | 摘要 |
| --- | --- | --- | --- |
| `crates/kiana-hooks/src/event.rs` | 12-302、417-434 | +211 / -63 | 新增四事件和统一元数据矩阵，保留既有查询方法及 `ConfigChange` 断言。 |
| `crates/kiana-hooks/src/input.rs` | 16-275 | +100 / -2 | 增加 v2 字段和构造器，扩展 matcher 取值并公开 JSON 字符串接口。 |
| `crates/kiana-hooks/src/lib.rs` | 16-33、64-88 | +12 / -4 | 同步事件、matcher、stdin 与退出码的 crate 文档。 |
| `crates/kiana-hooks/Cargo.toml` | 24 | +1 / -0 | 增加工作区 `insta` 测试依赖。 |
| `crates/kiana-hooks/tests/hooks_event_matrix.rs` | 1-82 | +82 / -0 | 3 条测试覆盖 15 个事件及四个新事件的 matcher、阻塞和字段约定。 |
| `crates/kiana-hooks/tests/hooks_input_v2.rs` | 1-79 | +79 / -0 | 6 条测试覆盖 5 份字节快照及全事件最小输入。 |
| `crates/kiana-config/tests/hook_trust_settings.rs` | 1-30 | +30 / -0 | 1 条测试覆盖旧 command / HTTP hooks 的严格加载与完整保留。 |
| `crates/kiana-hooks/tests/snapshots/hooks_event_matrix__event_metadata_matrix_matches_snapshot.snap` | 1-201 | +201 / -0 | 锁定元数据矩阵。 |
| `crates/kiana-hooks/tests/snapshots/hooks_input_v2__notification_json_has_message_and_type.snap` | 1-5 | +5 / -0 | 锁定输入 JSON 字节。 |
| `crates/kiana-hooks/tests/snapshots/hooks_input_v2__permission_request_json_has_suggestions.snap` | 1-5 | +5 / -0 | 锁定输入 JSON 字节。 |
| `crates/kiana-hooks/tests/snapshots/hooks_input_v2__pre_tool_use_json_is_byte_stable.snap` | 1-5 | +5 / -0 | 锁定输入 JSON 字节。 |
| `crates/kiana-hooks/tests/snapshots/hooks_input_v2__subagent_stop_json_has_agent_fields.snap` | 1-5 | +5 / -0 | 锁定输入 JSON 字节。 |
| `crates/kiana-hooks/tests/snapshots/hooks_input_v2__v1_field_subset_unchanged.snap` | 1-5 | +5 / -0 | 锁定输入 JSON 字节。 |
| `docs/plans/slices/WP06-S1_result.md` | 1-1176 | +1176 / -0 | 记录验收、验证和后续接入边界。 |

`HookEvent::ALL` 按索引从 0 到 14 排列，`ConfigChange` 仍位于索引 10。

```text
PreToolUse, PostToolUse, PostToolUseFailure, PermissionDenied, UserPromptSubmit,
SessionStart, SessionEnd, Stop, PreCompact, PostCompact, ConfigChange,
SubagentStart, SubagentStop, PermissionRequest, Notification
```

`HookInput` 最终声明顺序如下。`agent_id`、`agent_type` 位于基础权限字段后，`tool_use_id` 位于 `tool_input` 前，七个事件专属字段接在 `file_path` 后。

```text
session_id, transcript_path, cwd, hook_event_name, permission_mode,
agent_id, agent_type, tool_name, tool_use_id, tool_input, tool_response, error,
prompt, source, reason, trigger, custom_instructions, file_path,
stop_hook_active, last_assistant_message, agent_transcript_path, message,
title, notification_type, permission_suggestions
```

已跟踪文件的 `git diff --stat` 原始输出包含开工前已有的计划文件修改。新测试、快照和本报告在 `git status --porcelain` 中显示为 `??`。

```text
 crates/kiana-hooks/Cargo.toml                      |   1 +
 crates/kiana-hooks/src/event.rs                    | 274 ++++++++++++++++-----
 crates/kiana-hooks/src/input.rs                    | 102 +++++++-
 crates/kiana-hooks/src/lib.rs                      |  16 +-
 docs/plans/README.md                               |  22 +-
 docs/plans/ROADMAP.md                              | 175 +++++++------
 docs/plans/plan/00-MASTER-PLAN.md                  |   2 +
 docs/plans/plan/WP09-plan-todo-ask.md              |  12 +
 docs/plans/plan/WP11-memory.md                     |   8 +
 docs/plans/plan/WP12-work-multiagent.md            |   3 +
 docs/plans/plan/WP17-mcp-governance.md             |   8 +
 docs/plans/plan/v2/WP15-commands-tui.v2.md         |  10 +
 .../plan/v2/WP21-control-plane-protocol.v2.md      |  10 +
 docs/plans/plan/v2/WP22-desktop-mvp.v2.md          |  10 +
 14 files changed, 503 insertions(+), 150 deletions(-)
```

快照文件位于 `crates/kiana-hooks/tests/snapshots/`。

- `hooks_event_matrix__event_metadata_matrix_matches_snapshot.snap`
- `hooks_input_v2__notification_json_has_message_and_type.snap`
- `hooks_input_v2__permission_request_json_has_suggestions.snap`
- `hooks_input_v2__pre_tool_use_json_is_byte_stable.snap`
- `hooks_input_v2__subagent_stop_json_has_agent_fields.snap`
- `hooks_input_v2__v1_field_subset_unchanged.snap`

`v1_field_subset_unchanged` 快照的 JSON 正文如下。

```json
{"session_id":"sess-1","transcript_path":"/tmp/transcript.jsonl","cwd":"/project","hook_event_name":"PreToolUse","permission_mode":"default","tool_name":"bash","tool_input":{"command":"git status"}}
```

## 3. 验证输出

构建命令使用 `RUSTC_WRAPPER=` 与 `CARGO_TARGET_DIR=/data/cargo-target`。AC 和 Cargo 回归在临时源码副本中执行，`cargo fmt --check` 与收尾检查在主工作区执行。全量测试进程的 `KIANA_CODING_AGENT_DIR` 指向临时目录，避免会话用例访问真实的 `~/.kiana`。

### 开工基线

```text
652a6bdd617906d50fa2f199bcf918293087d9a6 docs(trust): document project trust gates across guides and run full gate (WP07-S8)
```

`git log -1 --format='%H %s'` 与 `git status --porcelain` 均退出 0。开工状态共 58 项，含 10 项已跟踪的计划文档改动和 48 项既有未跟踪条目。

```text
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
?? docs/plans/logs/WP04-S4.exit
?? docs/plans/logs/WP04-S4.final.md
?? docs/plans/logs/WP04-S4b.exit
?? docs/plans/logs/WP04-S4b.final.md
?? docs/plans/logs/WP04-S5.exit
?? docs/plans/logs/WP04-S5.final.md
?? docs/plans/logs/WP04-S6.exit
?? docs/plans/logs/WP04-S6.final.md
?? docs/plans/logs/WP04-S7.exit
?? docs/plans/logs/WP04-S7.final.md
?? docs/plans/logs/WP05-S4b.exit
?? docs/plans/logs/WP05-S4b.final.md
?? docs/plans/logs/WP05-S5.exit
?? docs/plans/logs/WP05-S5.final.md
?? docs/plans/logs/WP05-S6.exit
?? docs/plans/logs/WP05-S6.final.md
?? docs/plans/logs/WP05-S7.exit
?? docs/plans/logs/WP05-S7.final.md
?? docs/plans/logs/WP05-S8.exit
?? docs/plans/logs/WP05-S8.final.md
?? docs/plans/logs/WP06-S1.final.md
?? docs/plans/logs/WP07-S2.exit
?? docs/plans/logs/WP07-S2.final.md
?? docs/plans/logs/WP07-S3.exit
?? docs/plans/logs/WP07-S3.final.md
?? docs/plans/logs/WP07-S4.exit
?? docs/plans/logs/WP07-S4.final.md
?? docs/plans/logs/WP07-S5.exit
?? docs/plans/logs/WP07-S5.final.md
?? docs/plans/logs/WP07-S6.exit
?? docs/plans/logs/WP07-S6.final.md
?? docs/plans/logs/WP07-S7.exit
?? docs/plans/logs/WP07-S7.final.md
?? docs/plans/logs/WP07-S8.exit
?? docs/plans/logs/WP07-S8.final.md
?? docs/plans/plan/WP-D0-domain-contracts.md
?? docs/plans/plan/WP-D1-dynamic-orchestration-repair.md
?? docs/plans/plan/WP-D2-context-compiler-invalidation.md
?? docs/plans/plan/WP-D3-independent-acceptance.md
?? docs/plans/plan/WP-D4-local-trust-approval.md
?? docs/plans/slices/WP06-S1_base.txt
?? docs/plans/slices/WP06-S1_head.md
?? docs/plans/slices/WP06-S1_tail.md
?? docs/plans/slices/WP06-S1_task.md
?? docs/research/work-dynamic-architecture-survey.md
```

### AC 门禁与回归

| 命令 | 退出码 | 关键输出 |
| --- | --- | --- |
| `INSTA_UPDATE=always cargo nextest run -p kiana-hooks -E 'binary(hooks_event_matrix)'` | 0 | `Summary [   0.222s] 3 tests run: 3 passed, 0 skipped` |
| `INSTA_UPDATE=always cargo nextest run -p kiana-hooks -E 'binary(hooks_input_v2)'` | 0 | `Summary [   0.216s] 6 tests run: 6 passed, 0 skipped` |
| `cargo nextest run -p kiana-hooks -E 'binary(hooks_event_matrix)'` | 0 | `Summary [   0.176s] 3 tests run: 3 passed, 0 skipped` |
| `cargo nextest run -p kiana-hooks -E 'binary(hooks_input_v2)'` | 0 | `Summary [   0.165s] 6 tests run: 6 passed, 0 skipped` |
| `cargo nextest run -p kiana-config -E 'binary(hook_trust_settings)'` | 0 | `Summary [   0.014s] 1 test run: 1 passed, 0 skipped` |

| 命令 | 退出码 | 关键输出 |
| --- | --- | --- |
| `cargo check -p kiana-hooks -p kiana-session -p kiana-interactive -p kiana-coding-agent` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 46s`` |
| `cargo nextest run -p kiana-hooks` | 100 | `Summary [   1.088s] 69 tests run: 62 passed, 7 failed, 0 skipped` |
| `cargo nextest run -p kiana-config` | 100 | `Summary [ 165.737s] 914 tests run: 893 passed (1 slow), 21 failed, 1 skipped` |
| `cargo nextest run -p kiana-session` | 100 | `Summary [  94.971s] 1074 tests run: 1067 passed, 7 failed, 5 skipped` |
| `cargo test --doc -p kiana-hooks` | 0 | `test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s` |
| `cargo clippy -p kiana-hooks -p kiana-config` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 3.33s`` |
| `cargo fmt --check -p kiana-hooks -p kiana-config` | 0 | 无输出 |

开工 `cargo clippy -p kiana-hooks -p kiana-config` 退出 0。各 crate 警告数如下。

| crate | 开工 | 收尾 |
| --- | --- | --- |
| `kiana-ai` | 8 | 8 |
| `kiana-config` | 4 | 4 |
| `kiana-core` | 4 | 4 |
| `kiana-hooks` | 0 | 0 |
| `kiana-permissions` | 8 | 8 |
| `kiana-session-core` | 4 | 4 |
| `kiana-telemetry` | 4 | 4 |
| `kiana-tui` | 1 | 1 |

开工和收尾均有 33 条警告，警告内容和位置一致。

独立核对退出 0，覆盖 15 条元数据记录、25 个字段的声明顺序、5 个输入快照的键序与紧凑格式，以及 `lib.rs` 的文档改动范围。

独立环境探针 `bwrap --unshare-net --ro-bind / / /bin/true` 退出 1，完整错误如下。

```text
bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted
```

会话 shell 在同一环境下无法启动 bwrap。仅出现后续断言错误的 shell 用例与 `WP07-S8_result.md` 中记录的相应用例核对。

全量测试使用临时 agent 目录，`work_context` 中上个切片记录为只读目录出错的 7 项均通过。已知时序用例 `config_audit::audit_failure_does_not_fail_the_write` 和 `regression_2835_tools_allowlist`、`regression_9789_context_system_messages` 两个二进制的 6 项均通过，未触发时序重试。

以下保留每条失败的测试标识及完整 nextest 测试输出。

#### 已知环境限制（沙箱 EPERM）

共 31 条。

<details>
<summary><code>kiana-hooks::http_hooks cross_origin_redirect_strips_all_configured_headers</code></summary>

```text
FAIL [   0.016s] (49/69) kiana-hooks::http_hooks cross_origin_redirect_strips_all_configured_headers
stdout ───

running 1 test
test cross_origin_redirect_strips_all_configured_headers ... FAILED

failures:

failures:
    cross_origin_redirect_strips_all_configured_headers

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 6 filtered out; finished in 0.00s

stderr ───

thread 'cross_origin_redirect_strips_all_configured_headers' (8865) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-hooks::http_hooks http_hook_timeout_is_reported_and_does_not_block</code></summary>

```text
FAIL [   0.019s] (50/69) kiana-hooks::http_hooks http_hook_timeout_is_reported_and_does_not_block
stdout ───

running 1 test
test http_hook_timeout_is_reported_and_does_not_block ... FAILED

failures:

failures:
    http_hook_timeout_is_reported_and_does_not_block

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 6 filtered out; finished in 0.00s

stderr ───

thread 'http_hook_timeout_is_reported_and_does_not_block' (8870) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-hooks::http_hooks loopback_http_hook_is_allowed_and_json_output_applies</code></summary>

```text
FAIL [   0.019s] (51/69) kiana-hooks::http_hooks loopback_http_hook_is_allowed_and_json_output_applies
stdout ───

running 1 test
test loopback_http_hook_is_allowed_and_json_output_applies ... FAILED

failures:

failures:
    loopback_http_hook_is_allowed_and_json_output_applies

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 6 filtered out; finished in 0.00s

stderr ───

thread 'loopback_http_hook_is_allowed_and_json_output_applies' (8875) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-hooks::http_hooks non_success_status_is_a_warning_only</code></summary>

```text
FAIL [   0.015s] (52/69) kiana-hooks::http_hooks non_success_status_is_a_warning_only
stdout ───

running 1 test
test non_success_status_is_a_warning_only ... FAILED

failures:

failures:
    non_success_status_is_a_warning_only

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 6 filtered out; finished in 0.00s

stderr ───

thread 'non_success_status_is_a_warning_only' (8876) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-hooks::http_hooks plain_text_http_body_is_rejected</code></summary>

```text
FAIL [   0.016s] (57/69) kiana-hooks::http_hooks plain_text_http_body_is_rejected
stdout ───

running 1 test
test plain_text_http_body_is_rejected ... FAILED

failures:

failures:
    plain_text_http_body_is_rejected

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 6 filtered out; finished in 0.00s

stderr ───

thread 'plain_text_http_body_is_rejected' (8889) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-hooks::http_hooks url_allowlist_blocks_non_matching_hosts</code></summary>

```text
FAIL [   0.012s] (58/69) kiana-hooks::http_hooks url_allowlist_blocks_non_matching_hosts
stdout ───

running 1 test
test url_allowlist_blocks_non_matching_hosts ... FAILED

failures:

failures:
    url_allowlist_blocks_non_matching_hosts

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 6 filtered out; finished in 0.00s

stderr ───

thread 'url_allowlist_blocks_non_matching_hosts' (8891) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-hooks::http_hooks redirect_to_cloud_metadata_is_rejected</code></summary>

```text
FAIL [   0.017s] (59/69) kiana-hooks::http_hooks redirect_to_cloud_metadata_is_rejected
stdout ───

running 1 test
test redirect_to_cloud_metadata_is_rejected ... FAILED

failures:

failures:
    redirect_to_cloud_metadata_is_rejected

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 6 filtered out; finished in 0.00s

stderr ───

thread 'redirect_to_cloud_metadata_is_rejected' (8890) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-config::model_catalog_protocol negotiates_the_catalog_for_its_version_and_reaches_the_openrouter_api</code></summary>

```text
FAIL [   0.012s] (376/914) kiana-config::model_catalog_protocol negotiates_the_catalog_for_its_version_and_reaches_the_openrouter_api
stdout ───

running 1 test
test negotiates_the_catalog_for_its_version_and_reaches_the_openrouter_api ... FAILED

failures:

failures:
    negotiates_the_catalog_for_its_version_and_reaches_the_openrouter_api

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

stderr ───

thread 'negotiates_the_catalog_for_its_version_and_reaches_the_openrouter_api' (10210) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-config::radius does_not_refresh_catalogs_over_the_network_by_default</code></summary>

```text
FAIL [   0.014s] (632/914) kiana-config::radius does_not_refresh_catalogs_over_the_network_by_default
stdout ───

running 1 test
test does_not_refresh_catalogs_over_the_network_by_default ... FAILED

failures:

failures:
    does_not_refresh_catalogs_over_the_network_by_default

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 5 filtered out; finished in 0.00s

stderr ───

thread 'does_not_refresh_catalogs_over_the_network_by_default' (11152) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-config::radius does_not_fetch_or_make_radius_models_available_without_configured_auth</code></summary>

```text
FAIL [   0.020s] (635/914) kiana-config::radius does_not_fetch_or_make_radius_models_available_without_configured_auth
stdout ───

running 1 test
test does_not_fetch_or_make_radius_models_available_without_configured_auth ... FAILED

failures:

failures:
    does_not_fetch_or_make_radius_models_available_without_configured_auth

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 5 filtered out; finished in 0.00s

stderr ───

thread 'does_not_fetch_or_make_radius_models_available_without_configured_auth' (11154) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-config::radius fetches_and_stores_the_catalog_for_configured_radius_auth</code></summary>

```text
FAIL [   0.015s] (637/914) kiana-config::radius fetches_and_stores_the_catalog_for_configured_radius_auth
stdout ───

running 1 test
test fetches_and_stores_the_catalog_for_configured_radius_auth ... FAILED

failures:

failures:
    fetches_and_stores_the_catalog_for_configured_radius_auth

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 5 filtered out; finished in 0.00s

stderr ───

thread 'fetches_and_stores_the_catalog_for_configured_radius_auth' (11156) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-config::radius supports_custom_radius_gateways_from_models_json</code></summary>

```text
FAIL [   0.018s] (641/914) kiana-config::radius supports_custom_radius_gateways_from_models_json
stdout ───

running 1 test
test supports_custom_radius_gateways_from_models_json ... FAILED

failures:

failures:
    supports_custom_radius_gateways_from_models_json

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 5 filtered out; finished in 0.00s

stderr ───

thread 'supports_custom_radius_gateways_from_models_json' (11169) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-config::remote_catalog_provider applies_catalog_with_us_slash_date_last_modified</code></summary>

```text
FAIL [   0.015s] (646/914) kiana-config::remote_catalog_provider applies_catalog_with_us_slash_date_last_modified
stdout ───

running 1 test
test applies_catalog_with_us_slash_date_last_modified ... FAILED

failures:

failures:
    applies_catalog_with_us_slash_date_last_modified

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

stderr ───

thread 'applies_catalog_with_us_slash_date_last_modified' (11183) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-config::remote_catalog_provider applies_catalog_with_utc_and_colon_offset_last_modified</code></summary>

```text
FAIL [   0.015s] (647/914) kiana-config::remote_catalog_provider applies_catalog_with_utc_and_colon_offset_last_modified
stdout ───

running 1 test
test applies_catalog_with_utc_and_colon_offset_last_modified ... FAILED

failures:

failures:
    applies_catalog_with_utc_and_colon_offset_last_modified

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

stderr ───

thread 'applies_catalog_with_utc_and_colon_offset_last_modified' (11185) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-config::remote_catalog_provider applies_catalog_with_zoneless_last_modified_as_local_time</code></summary>

```text
FAIL [   0.014s] (648/914) kiana-config::remote_catalog_provider applies_catalog_with_zoneless_last_modified_as_local_time
stdout ───

running 1 test
test applies_catalog_with_zoneless_last_modified_as_local_time ... FAILED

failures:

failures:
    applies_catalog_with_zoneless_last_modified_as_local_time

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

stderr ───

thread 'applies_catalog_with_zoneless_last_modified_as_local_time' (11184) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-config::remote_catalog_provider drops_a_stale_etag_when_the_overlay_becomes_unavailable</code></summary>

```text
FAIL [   0.014s] (650/914) kiana-config::remote_catalog_provider drops_a_stale_etag_when_the_overlay_becomes_unavailable
stdout ───

running 1 test
test drops_a_stale_etag_when_the_overlay_becomes_unavailable ... FAILED

failures:

failures:
    drops_a_stale_etag_when_the_overlay_becomes_unavailable

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

stderr ───

thread 'drops_a_stale_etag_when_the_overlay_becomes_unavailable' (11187) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-config::remote_catalog_provider empty_etag_is_not_forwarded</code></summary>

```text
FAIL [   0.013s] (651/914) kiana-config::remote_catalog_provider empty_etag_is_not_forwarded
stdout ───

running 1 test
test empty_etag_is_not_forwarded ... FAILED

failures:

failures:
    empty_etag_is_not_forwarded

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

stderr ───

thread 'empty_etag_is_not_forwarded' (11191) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-config::remote_catalog_provider keeps_partial_catalog_entries_in_the_overlay_and_store</code></summary>

```text
FAIL [   0.014s] (653/914) kiana-config::remote_catalog_provider keeps_partial_catalog_entries_in_the_overlay_and_store
stdout ───

running 1 test
test keeps_partial_catalog_entries_in_the_overlay_and_store ... FAILED

failures:

failures:
    keeps_partial_catalog_entries_in_the_overlay_and_store

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

stderr ───

thread 'keeps_partial_catalog_entries_in_the_overlay_and_store' (11196) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-config::remote_catalog_provider keeps_the_etag_and_overlay_after_a_transient_failure</code></summary>

```text
FAIL [   0.013s] (654/914) kiana-config::remote_catalog_provider keeps_the_etag_and_overlay_after_a_transient_failure
stdout ───

running 1 test
test keeps_the_etag_and_overlay_after_a_transient_failure ... FAILED

failures:

failures:
    keeps_the_etag_and_overlay_after_a_transient_failure

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

stderr ───

thread 'keeps_the_etag_and_overlay_after_a_transient_failure' (11195) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-config::remote_catalog_provider keeps_the_saved_list_and_saves_nothing_when_personalization_fails</code></summary>

```text
FAIL [   0.014s] (657/914) kiana-config::remote_catalog_provider keeps_the_saved_list_and_saves_nothing_when_personalization_fails
stdout ───

running 1 test
test keeps_the_saved_list_and_saves_nothing_when_personalization_fails ... FAILED

failures:

failures:
    keeps_the_saved_list_and_saves_nothing_when_personalization_fails

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

stderr ───

thread 'keeps_the_saved_list_and_saves_nothing_when_personalization_fails' (11198) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-config::remote_catalog_provider newer_request_bypasses_a_stalled_older_request_without_stale_publication</code></summary>

```text
FAIL [   0.013s] (658/914) kiana-config::remote_catalog_provider newer_request_bypasses_a_stalled_older_request_without_stale_publication
stdout ───

running 1 test
test newer_request_bypasses_a_stalled_older_request_without_stale_publication ... FAILED

failures:

failures:
    newer_request_bypasses_a_stalled_older_request_without_stale_publication

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

stderr ───

thread 'newer_request_bypasses_a_stalled_older_request_without_stale_publication' (11205) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-config::remote_catalog_provider overlays_image_and_classifier_models_and_drops_unknown_types</code></summary>

```text
FAIL [   0.014s] (659/914) kiana-config::remote_catalog_provider overlays_image_and_classifier_models_and_drops_unknown_types
stdout ───

running 1 test
test overlays_image_and_classifier_models_and_drops_unknown_types ... FAILED

failures:

failures:
    overlays_image_and_classifier_models_and_drops_unknown_types

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

stderr ───

thread 'overlays_image_and_classifier_models_and_drops_unknown_types' (11204) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-config::remote_catalog_provider parses_date_only_and_zoneless_last_modified</code></summary>

```text
FAIL [   0.011s] (660/914) kiana-config::remote_catalog_provider parses_date_only_and_zoneless_last_modified
stdout ───

running 1 test
test parses_date_only_and_zoneless_last_modified ... FAILED

failures:

failures:
    parses_date_only_and_zoneless_last_modified

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

stderr ───

thread 'parses_date_only_and_zoneless_last_modified' (11209) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-config::remote_catalog_provider parses_keyed_catalogs_sends_version_headers_and_observes_the_ttl</code></summary>

```text
FAIL [   0.011s] (662/914) kiana-config::remote_catalog_provider parses_keyed_catalogs_sends_version_headers_and_observes_the_ttl
stdout ───

running 1 test
test parses_keyed_catalogs_sends_version_headers_and_observes_the_ttl ... FAILED

failures:

failures:
    parses_keyed_catalogs_sends_version_headers_and_observes_the_ttl

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

stderr ───

thread 'parses_keyed_catalogs_sends_version_headers_and_observes_the_ttl' (11210) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-config::remote_catalog_provider prefers_the_newer_of_generated_and_remote_catalogs</code></summary>

```text
FAIL [   0.012s] (665/914) kiana-config::remote_catalog_provider prefers_the_newer_of_generated_and_remote_catalogs
stdout ───

running 1 test
test prefers_the_newer_of_generated_and_remote_catalogs ... FAILED

failures:

failures:
    prefers_the_newer_of_generated_and_remote_catalogs

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

stderr ───

thread 'prefers_the_newer_of_generated_and_remote_catalogs' (11213) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-config::remote_catalog_provider revalidates_with_etag_and_keeps_the_overlay_on_304</code></summary>

```text
FAIL [   0.012s] (666/914) kiana-config::remote_catalog_provider revalidates_with_etag_and_keeps_the_overlay_on_304
stdout ───

running 1 test
test revalidates_with_etag_and_keeps_the_overlay_on_304 ... FAILED

failures:

failures:
    revalidates_with_etag_and_keeps_the_overlay_on_304

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

stderr ───

thread 'revalidates_with_etag_and_keeps_the_overlay_on_304' (11221) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-config::remote_catalog_provider restores_a_saved_list_as_is_and_falls_back_only_when_it_is_empty</code></summary>

```text
FAIL [   0.014s] (667/914) kiana-config::remote_catalog_provider restores_a_saved_list_as_is_and_falls_back_only_when_it_is_empty
stdout ───

running 1 test
test restores_a_saved_list_as_is_and_falls_back_only_when_it_is_empty ... FAILED

failures:

failures:
    restores_a_saved_list_as_is_and_falls_back_only_when_it_is_empty

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

stderr ───

thread 'restores_a_saved_list_as_is_and_falls_back_only_when_it_is_empty' (11222) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-config::remote_catalog_provider treats_unimplemented_routes_as_an_unavailable_overlay</code></summary>

```text
FAIL [   0.012s] (670/914) kiana-config::remote_catalog_provider treats_unimplemented_routes_as_an_unavailable_overlay
stdout ───

running 1 test
test treats_unimplemented_routes_as_an_unavailable_overlay ... FAILED

failures:

failures:
    treats_unimplemented_routes_as_an_unavailable_overlay

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

stderr ───

thread 'treats_unimplemented_routes_as_an_unavailable_overlay' (11225) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-session::security_baseline default_shell_runs_in_the_workspace_sandbox</code></summary>

```text
FAIL [   0.699s] ( 915/1074) kiana-session::security_baseline default_shell_runs_in_the_workspace_sandbox
stdout ───

running 1 test
test default_shell_runs_in_the_workspace_sandbox ... FAILED

failures:

failures:
    default_shell_runs_in_the_workspace_sandbox

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 7 filtered out; finished in 0.68s

stderr ───

thread 'default_shell_runs_in_the_workspace_sandbox' (37828) panicked at crates/kiana-session/tests/security_baseline.rs:175:9:
bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted

note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-session::telemetry_wiring flush_exports_traces_logs_and_metrics</code></summary>

```text
FAIL [   0.021s] (1037/1074) kiana-session::telemetry_wiring flush_exports_traces_logs_and_metrics
stdout ───

running 1 test
test flush_exports_traces_logs_and_metrics ... FAILED

failures:

failures:
    flush_exports_traces_logs_and_metrics

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 2 filtered out; finished in 0.00s

stderr ───

thread 'flush_exports_traces_logs_and_metrics' (38576) panicked at crates/kiana-session/tests/telemetry_wiring.rs:28:10:
bind collector: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-session::sdk_session_manager exposes_current_session_state_to_the_builtin_bash_tool</code></summary>

```text
FAIL [  25.215s] (1057/1074) kiana-session::sdk_session_manager exposes_current_session_state_to_the_builtin_bash_tool
stdout ───

running 1 test
test exposes_current_session_state_to_the_builtin_bash_tool ... FAILED

failures:

failures:
    exposes_current_session_state_to_the_builtin_bash_tool

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 3 filtered out; finished in 25.19s

stderr ───

thread 'exposes_current_session_state_to_the_builtin_bash_tool' (37734) panicked at crates/kiana-session/tests/sdk_session_manager.rs:178:9:
assertion `left == right` failed
  left: ["bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted", "", "", "Command exited with code 1"]
 right: ["01a21ffe-1dc5-7017-bb9c-c392e4b536db", "/tmp/.tmpZKVRDB/agent/sessions/--tmp-.tmpZKVRDB-project--/2026-11-28T02-31-17-189Z_01a21ffe-1dc5-7017-bb9c-c392e4b536db.jsonl", "faux", "faux-1", "high"]
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

#### 已知环境限制（bwrap NETLINK_ROUTE EPERM 的后续断言失败）

共 4 条。

<details>
<summary><code>kiana-session::agent_session_bash_persistence executes_bash_commands_and_records_the_result</code></summary>

```text
FAIL [   0.837s] ( 404/1074) kiana-session::agent_session_bash_persistence executes_bash_commands_and_records_the_result
stdout ───

running 1 test
test executes_bash_commands_and_records_the_result ... FAILED

failures:

failures:
    executes_bash_commands_and_records_the_result

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 16 filtered out; finished in 0.80s

stderr ───

thread 'executes_bash_commands_and_records_the_result' (34471) panicked at crates/kiana-session/tests/agent_session_bash_persistence.rs:250:9:
assertion failed: result.output.contains("hello")
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-session::continuity_wiring bash_background_returns_task_id_and_delivers_terminal_notification</code></summary>

```text
FAIL [   0.981s] ( 712/1074) kiana-session::continuity_wiring bash_background_returns_task_id_and_delivers_terminal_notification
stdout ───

running 1 test
test bash_background_returns_task_id_and_delivers_terminal_notification ... FAILED

failures:

failures:
    bash_background_returns_task_id_and_delivers_terminal_notification

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 10 filtered out; finished in 0.95s

stderr ───

thread 'bash_background_returns_task_id_and_delivers_terminal_notification' (36455) panicked at crates/kiana-session/tests/continuity_wiring.rs:498:9:
assertion `left == right` failed: BackgroundTaskRecord { version: 1, task_id: "task_0d5e3e57-cb32-4752-b78f-93a07dc10c85", parent_session_id: "01a21ffd-7623-7383-98e5-26a6798704d6", parent_turn_id: "tool:call-bg", tool: "bash", description: Some("sleep 0.2; echo background-done"), status: Failed, terminal_seq: 1, terminal: Some(BackgroundTaskTerminal { status: Failed, reason: Some("Command exited with code 1"), exit_code: Some(1), usage: TaskUsage { input_tokens: 0, output_tokens: 0, total_tokens: 0 }, acceptance: Some(AcceptanceReport { leaves: [], status: Unverified, unchecked: [], workdir: "/tmp/kiana-wp06-s1.2H49Fy/workspace/crates/kiana-session" }), finished_at_ms: 1795833034474 }), output_path: "/tmp/.tmpBWAeSC/background/task_0d5e3e57-cb32-4752-b78f-93a07dc10c85.output", output_bytes: 108, output_truncated: false, notified: true, attempts: 1, created_at_ms: 1795833034386, updated_at_ms: 1795833034573, pid: Some(36451), work_backed: false, work_id: None, run_id: None }
  left: "failed"
 right: "completed"
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-session::porting_e2e workspace_write_shell_uses_real_bubblewrap_or_reports_backend_unavailable</code></summary>

```text
FAIL [   0.059s] ( 821/1074) kiana-session::porting_e2e workspace_write_shell_uses_real_bubblewrap_or_reports_backend_unavailable
stdout ───

running 1 test
test workspace_write_shell_uses_real_bubblewrap_or_reports_backend_unavailable ... FAILED

failures:

failures:
    workspace_write_shell_uses_real_bubblewrap_or_reports_backend_unavailable

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 11 filtered out; finished in 0.04s

stderr ───

thread 'workspace_write_shell_uses_real_bubblewrap_or_reports_backend_unavailable' (37257) panicked at crates/kiana-session/tests/porting_e2e.rs:405:5:
the shell must report why the write failed
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

<details>
<summary><code>kiana-session::sdk_session_manager derives_cwd_from_an_explicit_session_manager_when_cwd_is_omitted</code></summary>

```text
FAIL [  25.251s] (1056/1074) kiana-session::sdk_session_manager derives_cwd_from_an_explicit_session_manager_when_cwd_is_omitted
stdout ───

running 1 test
test derives_cwd_from_an_explicit_session_manager_when_cwd_is_omitted ... FAILED

failures:

failures:
    derives_cwd_from_an_explicit_session_manager_when_cwd_is_omitted

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 3 filtered out; finished in 25.22s

stderr ───

thread 'derives_cwd_from_an_explicit_session_manager_when_cwd_is_omitted' (37729) panicked at crates/kiana-session/tests/sdk_session_manager.rs:124:59:
canonical pwd: Os { code: 2, kind: NotFound, message: "No such file or directory" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

</details>

### 收尾检查

| 命令 | 退出码 | 结果 |
| --- | --- | --- |
| `git diff --stat -- Cargo.toml Cargo.lock` | 0 | 无输出。 |
| `git status --porcelain -- reference_project schemas ARCHITECTURE.md docs/implementation` | 0 | 无输出。 |
| `find . -name '*.snap.new' -not -path './target/*' -not -path './.git/*'` | 0 | 无输出。 |
| `git diff --check` | 0 | 无输出。 |
| `git diff --stat` | 0 | 原始输出见第 2 节。 |
| `git diff -- crates/kiana-hooks/src/event.rs crates/kiana-hooks/src/input.rs \| head -200` | 0 | 前 200 行复核通过。顺序见第 2 节。 |
| `git status --porcelain` | 0 | 新增条目见下方。 |
| `git status --porcelain -uall -- crates/kiana-hooks/tests/snapshots` | 0 | 逐文件列出六份快照，文件名见第 2 节。 |

开工的 58 条状态全部保留，收尾 HEAD 与开工相同。新增条目如下。

```text
 M crates/kiana-hooks/Cargo.toml
 M crates/kiana-hooks/src/event.rs
 M crates/kiana-hooks/src/input.rs
 M crates/kiana-hooks/src/lib.rs
?? crates/kiana-config/tests/hook_trust_settings.rs
?? crates/kiana-hooks/tests/hooks_event_matrix.rs
?? crates/kiana-hooks/tests/hooks_input_v2.rs
?? crates/kiana-hooks/tests/snapshots/
?? docs/plans/slices/WP06-S1_result.md
```

## 4. 与任务书的偏差

- WP06 规格按 10 个既有事件加 4 个新事件计为 14，漏计了 WP03 已引入的 `ConfigChange`。按任务书拍板保留它并固定在索引 10，最终为 15 个事件。AC01 和 AC05 覆盖全部 15 个事件，元数据快照含 15 条事件记录，按要求以双空格缩进的 JSON 展开。
- `insta` 已有锁定版本。Cargo 仍要求在 `Cargo.lock` 的 `kiana-hooks` 包条目里加入 `insta` 依赖边。主工作区 `cargo metadata --locked --offline --format-version 1` 退出 101，错误为 `cannot update the lock file /home/ctyun/code/kiana/Cargo.lock because --locked was passed to prevent this`。临时验证副本的锁文件只增加这一条依赖边，外部包版本保持原值。主工作区的 `Cargo.lock` 和根 `Cargo.toml` 与开工时字节一致。
- 任务目标概述提到两处 dev-dependency，硬性允许清单只列 `kiana-hooks/Cargo.toml` 的 `insta`，因此依赖清单改动采用后一口径。`HookEventMetadata` 的公开字段可通过 `metadata()` 返回值跨 crate 访问。按 `lib.rs` 仅改文档的限制，具体类型名位于私有 `event` 模块。
- 快照写入允许路径，按 Git 只读约束交付在工作树中。

## 5. 未做/偏离

- 新事件的 runner 与输出执行、配置解析的新字段、会话触发和字段填充，以及 `hookTrust` 配置键留给后续切片。
- `kiana-hooks`、`kiana-config`、`kiana-session` 的全量 nextest 仍需在允许测试 socket 和 bwrap 的本机复跑，使用隔离的 agent 目录。主工作区的 `--locked` 构建仍需同步 `kiana-hooks` 的锁文件依赖边。

## 6. 风险

- S2 配置、S4 会话、S6/S7 事件接入和 S10 信任逻辑依赖 `metadata()` 的字段名与矩阵语义。改动事件名、matcher 字段、退出码 2 或 stdout 语义时，同步相应矩阵快照与 `lib.rs` 契约文档。调整 matcher 字段时同时核对 `HookInput::matcher_subject()`。
- `HookInput` 声明顺序和 `kiana_json::stringify` 共同决定输出字节。变更字段顺序、字段名或省略条件时，同步 v2 输入快照、v1 子集断言和文档字段清单。
- receiver 后续接入以 `required_input_fields` 为事件必带字段约定。调用方需要在触发时填充这些字段，尤其是 `Stop` / `SubagentStop` 的停止信息和 `PermissionRequest` 的审批建议。变更清单时同步生产者、接收校验和矩阵快照。
