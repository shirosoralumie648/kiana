# WP07-S8 结果报告

## 1. 目标达成

| 文件 | 对应要求与结果 |
| --- | --- |
| `docs/guide/settings.md` | 要求 1，「项目信任对项目设置的影响」补全七步判定，列出触发资源及第 2 步短路条件，补上项目 agents 和指令文件的门禁效果。 |
| `docs/guide/subagents.md` | 要求 2，更新两参加载示例、`spawn_named_subagent` 和默认目录说明。在排查表说明未受信时跳过项目 agents，以及如何解除。 |
| `docs/guide/headless.md` | 要求 3，在「限制与排查」增加「项目信任」，记录默认判定、逐字告警、stderr 与退出码、两种临时覆盖和忽略范围。 |
| `docs/guide/cli.md` | 要求 4，在「权限」主表补全 `--approve` 与 `--no-approve` 的资源范围和当次生效规则。 |
| `docs/guide/troubleshooting.md` | 要求 5，在「MCP 连接失败」加入项目 agents 与指令说明，在「磁盘与日志位置」补路径与锁重试参数，在「限制与排查边界」加入两条排查项。 |
| `docs/guide/memory.md` | 要求 6，复核第 346 行。原句「记忆子系统不检查项目信任状态」仍成立。初始化按记忆配置启用状态创建项目作用域，默认项目路径仍为 `<cwd>/.kiana/memory`，没有读取项目信任决定。原文保留。 |

AC09 五组均退出 0，hooks、builtin-extensions 和 config 各通过 1 条，resources 通过 5 条，coding-agent 通过 2 条。指南措辞定稿后复跑，命中数和结果保持一致。

DoD 先构建 `kiana-env`，退出 0，随后跑完七个 crate。合计 4381 条通过、126 条失败、11 条跳过。`kiana-config`、`kiana-resources`、`kiana-session`、`kiana-coding-agent`、`kiana-interactive`、`kiana-builtin-extensions`、`kiana-hooks` 退出非零，全量零失败门禁未达成。

## 2. 改动清单

行号为修改后的位置。五份指南的增删行数来自 `git diff --numstat`。

| 文件 | 标题与行号 | 增删 | 摘要 |
| --- | --- | --- | --- |
| `docs/guide/settings.md` | 「项目信任对项目设置的影响」582–595，「什么会让项目需要信任」602–610 | +17 / −6 | 七步判定、门禁效果及触发清单。 |
| `docs/guide/subagents.md` | 「加载并启动」37–40、78，「文件位置与覆盖顺序」91、99–100，「限制与排查」373 | +8 / −6 | 两参签名、生产信任来源、默认查找和排查。 |
| `docs/guide/headless.md` | 「限制与排查」下的「项目信任」338–349 | +13 / −0 | 无头判定、告警、覆盖和资源范围。 |
| `docs/guide/cli.md` | 「权限」207–208 | +2 / −2 | 主 flag 表的覆盖范围及持久化规则。 |
| `docs/guide/troubleshooting.md` | 「MCP 连接失败」323，「磁盘与日志位置」459–461，「限制与排查边界」568–569 | +6 / −1 | 信任检查、锁诊断和项目文件位置。 |
| `docs/plans/slices/WP07-S8_result.md` | 第 1–6 节，1–654 | +654 / −0 | 新建本报告。 |

「什么会让项目需要信任」最终文本

````markdown
### 什么会让项目需要信任

满足任一条件即触发项目信任判定。

- `<cwd>/.kiana/` 下存在 `settings.json`、`mcp.json`、`extensions`、`skills`、`prompts`、`themes`、`SYSTEM.md`、`APPEND_SYSTEM.md` 或 `agents`。目录存在即可触发。
- 从 `<cwd>` 逐级向上到根目录，任一级存在 `AGENTS.override.md`、`AGENTS.md`、`AGENTS.MD`、`CLAUDE.md` 或 `CLAUDE.MD` 文件。
- `<cwd>` 或任一祖先目录存在项目级 `.agents/skills`。用户主目录下的 `.agents/skills` 属于用户级技能，单凭它不会触发判定。

`settings.local.json` 只在项目受信后读取，单独存在时不会触发判定。没有命令行覆盖且没有触发项时，第 2 步直接判为受信，跳过 `trust.json`，因此文件损坏也不影响启动。
````

无头指南「项目信任」最终文本

````markdown
### 项目信任

- **无头模式没有交互 UI**。需要信任的项目在没有命令行覆盖、扩展决定或已保存决定时，`defaultProjectTrust` 的默认值 `ask` 会按不受信处理。
- 未受信项目的下列**告警只写一次 stderr**，包括 `--mode json` 和 `--mode rpc`。stdout 与退出码均不受影响，正常完成时仍退出 `0`。

  ```text
  Warning: This project is not trusted. Project resources (including .kiana settings, agents, hooks, MCP servers, and instruction files) are ignored. Use --approve to trust it for this run, or /trust in interactive mode to save a decision.
  ```

- `--approve` **信任项目**，`--no-approve` **强制忽略项目资源**。两者只影响本次运行，都不写 `trust.json`。
- **未受信时忽略项目资源**，包括项目 `.kiana` 设置（含 `settings.local.json`）、agents、hooks、MCP、扩展、技能（含项目级 `.agents/skills`）、提示词、主题、`SYSTEM.md`、`APPEND_SYSTEM.md`，以及项目目录和祖先目录的指令文件。
- 项目没有[需要信任的资源](settings.md#什么会让项目需要信任)时**跳过告警**。`--help` 和 `--list-models` 也不会输出这条告警。
````

`git diff --stat` 实际输出。全局结果包含开工已有的计划文件改动。

```text
 docs/guide/cli.md                                  |   4 +-
 docs/guide/headless.md                             |  13 ++
 docs/guide/settings.md                             |  23 ++-
 docs/guide/subagents.md                            |  14 +-
 docs/guide/troubleshooting.md                      |   7 +-
 docs/plans/README.md                               |  22 ++-
 docs/plans/ROADMAP.md                              | 175 ++++++++++++---------
 docs/plans/plan/00-MASTER-PLAN.md                  |   2 +
 docs/plans/plan/WP09-plan-todo-ask.md              |  12 ++
 docs/plans/plan/WP11-memory.md                     |   8 +
 docs/plans/plan/WP12-work-multiagent.md            |   3 +
 docs/plans/plan/WP17-mcp-governance.md             |   8 +
 docs/plans/plan/v2/WP15-commands-tui.v2.md         |  10 ++
 .../plan/v2/WP21-control-plane-protocol.v2.md      |  10 ++
 docs/plans/plan/v2/WP22-desktop-mvp.v2.md          |  10 ++
 15 files changed, 225 insertions(+), 96 deletions(-)
```

限定到五份指南的 `git diff --stat -- <五个文档路径>` 实际输出。

```text
 docs/guide/cli.md             |  4 ++--
 docs/guide/headless.md        | 13 +++++++++++++
 docs/guide/settings.md        | 23 +++++++++++++++++------
 docs/guide/subagents.md       | 14 ++++++++------
 docs/guide/troubleshooting.md |  7 ++++++-
 5 files changed, 46 insertions(+), 15 deletions(-)
```

`git diff --name-only` 实际输出。

```text
docs/guide/cli.md
docs/guide/headless.md
docs/guide/settings.md
docs/guide/subagents.md
docs/guide/troubleshooting.md
docs/plans/README.md
docs/plans/ROADMAP.md
docs/plans/plan/00-MASTER-PLAN.md
docs/plans/plan/WP09-plan-todo-ask.md
docs/plans/plan/WP11-memory.md
docs/plans/plan/WP12-work-multiagent.md
docs/plans/plan/WP17-mcp-governance.md
docs/plans/plan/v2/WP15-commands-tui.v2.md
docs/plans/plan/v2/WP21-control-plane-protocol.v2.md
docs/plans/plan/v2/WP22-desktop-mvp.v2.md
```

## 3. 验证输出

开工 HEAD 为 `aa8339d41740a6654029cbabc30eabe7442d9774`。Cargo 命令使用 `RUSTC_WRAPPER=` 与 `CARGO_TARGET_DIR=/data/cargo-target`。clippy 按管道首项记录退出码。

### 开工基线与静态检查

| 命令 | 退出码 | 关键输出 |
| --- | --- | --- |
| `cargo clippy -p kiana-config -p kiana-resources -p kiana-session -p kiana-coding-agent -p kiana-interactive 2>&1 \| tail -40`（开工） | 0 | config 4、resources 11、session 7、coding-agent 2、interactive 7 条告警。Cargo、tee 与 tail 均退出 0。 |
| `cargo fmt --check -p kiana-config -p kiana-resources -p kiana-session -p kiana-coding-agent -p kiana-interactive`（开工） | 1 | 仅 `kiana-session` 出现 18 个文件、54 处差异，首处为 `src/agent_session/core_init.rs:126`。 |
| `git status --porcelain`（开工） | 0 | 56 条。10 条已跟踪修改，46 条未跟踪路径。 |
| `cargo clippy -p kiana-config -p kiana-resources -p kiana-session -p kiana-coding-agent -p kiana-interactive 2>&1 \| tail -40`（收尾） | 0 | config 4、resources 11、session 7、coding-agent 2、interactive 7 条告警。16 个 crate 的告警计数行与基线一致，含传递依赖。 |
| `cargo fmt --check -p kiana-config -p kiana-resources -p kiana-session -p kiana-coding-agent -p kiana-interactive`（收尾） | 1 | 输出与开工逐字一致。两轮均为检查模式。 |

两轮 clippy 中有告警的其他依赖 crate 及条数相同。kiana-telemetry 4、kiana-ai 8、kiana-tui 1、kiana-core 4、kiana-session-core 4、kiana-permissions 8、kiana-compaction 6、kiana-mcp 1、kiana-extensions 3、kiana-durable 7、kiana-builtin-extensions 1。

### AC09 门禁回归

| 命令 | 首轮退出码及 Summary | 最终文档完成后复跑退出码及 Summary |
| --- | --- | --- |
| `cargo nextest run -p kiana-hooks -E 'test(untrusted_project_and_local_sources_are_not_loaded)'` | 0，`Summary [   0.112s] 1 test run: 1 passed, 59 skipped` | 0，`Summary [   0.041s] 1 test run: 1 passed, 59 skipped` |
| `cargo nextest run -p kiana-builtin-extensions -E 'test(merges_global_and_trusted_project_servers_and_validates_entries)'` | 0，`Summary [   0.015s] 1 test run: 1 passed, 295 skipped` | 0，`Summary [   0.014s] 1 test run: 1 passed, 295 skipped` |
| `cargo nextest run -p kiana-config -E 'test(should_skip_project_settings_when_project_is_not_trusted)'` | 0，`Summary [   0.016s] 1 test run: 1 passed, 913 skipped` | 0，`Summary [   0.056s] 1 test run: 1 passed, 913 skipped` |
| `cargo nextest run -p kiana-resources -E 'test(/should_skip_project_resources_that_require_trust\|should_discover_system_md_from_cwd_kiana\|should_discover_append_system_md\|should_load_user_extensions_before_trust_and_reuse_them_after_trust_resolves\|should_apply_project_built_in_extension_overrides_after_trust_resolves/)'` | 0，`Summary [   0.607s] 5 tests run: 5 passed, 566 skipped` | 0，`Summary [   0.644s] 5 tests run: 5 passed, 566 skipped` |
| `cargo nextest run -p kiana-coding-agent -E 'test(/trust_store_read_error_aborts_startup_instead_of_warning\|trust_store_write_error_aborts_startup/)'` | 0，`Summary [   1.177s] 2 tests run: 2 passed, 589 skipped` | 0，`Summary [   1.283s] 2 tests run: 2 passed, 589 skipped` |

中间一轮文档措辞复核后也执行了相同的五组命令，全部退出 0，各组命中数及跳过数与表中一致。

### DoD 七 crate 全量门禁

先构建 daemon，再依次执行七个 crate 的全量用例。

| 命令 | 退出码 | 关键输出 |
| --- | --- | --- |
| `cargo build -p kiana-env` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.42s`` |
| `cargo nextest run -p kiana-config` | 100 | `Summary [ 217.907s] 913 tests run: 892 passed (1 slow), 21 failed, 1 skipped` |
| `cargo nextest run -p kiana-resources` | 100 | `Summary [   3.296s] 571 tests run: 569 passed, 2 failed, 0 skipped` |
| `cargo nextest run -p kiana-session` | 100 | `Summary [  95.338s] 1074 tests run: 1060 passed, 14 failed, 5 skipped` |
| `cargo nextest run -p kiana-coding-agent` | 100 | `Summary [  30.994s] 586 tests run: 536 passed, 50 failed, 5 skipped` |
| `cargo nextest run -p kiana-interactive` | 100 | `Summary [  20.989s] 1007 tests run: 1006 passed, 1 failed, 0 skipped` |
| `cargo nextest run -p kiana-builtin-extensions` | 100 | `Summary [  27.391s] 296 tests run: 265 passed, 31 failed, 0 skipped` |
| `cargo nextest run -p kiana-hooks` | 100 | `Summary [   1.154s] 60 tests run: 53 passed, 7 failed, 0 skipped` |

七个全量命令的 Summary 共跳过 11 条。通过 `cargo nextest list --run-ignored only --message-format json -p kiana-config -p kiana-resources -p kiana-session -p kiana-coding-agent -p kiana-interactive -p kiana-builtin-extensions -p kiana-hooks` 复核，退出 0。这些测试在源码中标为 `#[ignore]`。

| 测试二进制 | 跳过的测试 | 既有原因 |
| --- | --- | --- |
| `kiana-config::v0_baseline_gen` | `generate_v0_effective_baseline` | 生成基线黄金文件 |
| `kiana-session::agent_session_compaction_live` | `should_emit_compaction_events_during_manual_compaction`、`should_maintain_valid_session_state_after_compaction`、`should_persist_compaction_to_session_file`、`should_trigger_manual_compaction_via_compact`、`should_work_with_in_memory_only_mode` | 需要真实 `ANTHROPIC_API_KEY` |
| `kiana-coding-agent` | `cli::config_selector::tests::select_config_manually`、`cli::session_picker::tests::select_session_manually`、`cli::startup_ui::tests::show_first_time_setup_manually`、`cli::startup_ui::tests::show_startup_selector_manually` | 手动 TTY 测试 |
| `kiana-coding-agent::package_command_paths` | `refreshes_only_model_catalogs_with_update_models` | 需要访问真实模型目录服务 |

AC09 的跳过数还包含过滤式未选中的测试，按组记在上表。

下列失败与本切片的 Markdown 改动无关。115 条用例直接报告 socket 权限错误，7 条使用只读的默认 agent 目录而报 EROFS，另有 4 条 shell 用例在沙箱命令执行失败后未取得预期输出。后四条的原始错误单列。没有发现与本切片文档改动相关的失败。

独立环境探针 `bwrap --unshare-net --ro-bind / / /bin/true` 退出 1，输出如下。session 和 interactive 全量用例也直接报告了相同错误。

```text
bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted
```

针对只读 agent 目录的 7 条用例，用仓库已有的 `KIANA_CODING_AGENT_DIR` 覆盖默认目录，指向 `/tmp/kiana-wp07-s8.5q78Cz/session-test-agent`。诊断命令退出 0，原始全量结果仍按上表记录。

```bash
KIANA_CODING_AGENT_DIR=/tmp/kiana-wp07-s8.5q78Cz/session-test-agent cargo nextest run -p kiana-session -E 'test(/work_context::tests::(clearing_the_focus_marker_and_corrupt_data_fail_closed|delegate_created_works_do_not_require_focus|resolve_scope_survives_a_marker_that_is_pruned_from_the_projection|work_focus_required_when_a_user_work_exists_without_focus|resolve_scope_applies_focus_and_excludes_other_work|unavailable_scope_fails_closed_unless_explicitly_degraded|legacy_opt_in_bypasses_focus_required)$/)'
```

```text
Summary [   0.068s] 7 tests run: 7 passed, 1072 skipped
```

全量 coding-agent 中的 AC18 决策表用例 `cli::project_trust::tests::should_warn_untrusted_project_follows_the_decision_table` 通过。相关产品 e2e 在启动 mock provider 时被沙箱阻止，见下方错误。

已知时序用例 `kiana-interactive::interactive_mode_commands import_reports_a_missing_file_as_a_non_fatal_error` 首轮通过。`kiana-config::config_audit audit_failure_does_not_fail_the_write` 也通过，因此未触发时序失败重试。

以下逐条保留失败测试名、panic 位置和完整错误正文。相同正文合并展示，终端边框的行尾填充空格已去掉。

#### 已知环境限制（沙箱 EPERM）

共 115 条。

下列用例的错误正文相同。每条用例保留实际 panic 首行，随后列出完整的共同正文。

```text
kiana-config::model_catalog_protocol negotiates_the_catalog_for_its_version_and_reaches_the_openrouter_api
thread 'negotiates_the_catalog_for_its_version_and_reaches_the_openrouter_api' (4358) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-config::radius does_not_fetch_or_make_radius_models_available_without_configured_auth
thread 'does_not_fetch_or_make_radius_models_available_without_configured_auth' (5304) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-config::radius does_not_refresh_catalogs_over_the_network_by_default
thread 'does_not_refresh_catalogs_over_the_network_by_default' (5305) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-config::radius fetches_and_stores_the_catalog_for_configured_radius_auth
thread 'fetches_and_stores_the_catalog_for_configured_radius_auth' (5313) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-config::radius supports_custom_radius_gateways_from_models_json
thread 'supports_custom_radius_gateways_from_models_json' (5316) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-config::remote_catalog_provider applies_catalog_with_us_slash_date_last_modified
thread 'applies_catalog_with_us_slash_date_last_modified' (5331) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-config::remote_catalog_provider applies_catalog_with_zoneless_last_modified_as_local_time
thread 'applies_catalog_with_zoneless_last_modified_as_local_time' (5333) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-config::remote_catalog_provider applies_catalog_with_utc_and_colon_offset_last_modified
thread 'applies_catalog_with_utc_and_colon_offset_last_modified' (5334) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-config::remote_catalog_provider drops_a_stale_etag_when_the_overlay_becomes_unavailable
thread 'drops_a_stale_etag_when_the_overlay_becomes_unavailable' (5342) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-config::remote_catalog_provider keeps_partial_catalog_entries_in_the_overlay_and_store
thread 'keeps_partial_catalog_entries_in_the_overlay_and_store' (5347) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-config::remote_catalog_provider keeps_the_saved_list_and_saves_nothing_when_personalization_fails
thread 'keeps_the_saved_list_and_saves_nothing_when_personalization_fails' (5346) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-config::remote_catalog_provider empty_etag_is_not_forwarded
thread 'empty_etag_is_not_forwarded' (5349) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-config::remote_catalog_provider keeps_the_etag_and_overlay_after_a_transient_failure
thread 'keeps_the_etag_and_overlay_after_a_transient_failure' (5348) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-config::remote_catalog_provider newer_request_bypasses_a_stalled_older_request_without_stale_publication
thread 'newer_request_bypasses_a_stalled_older_request_without_stale_publication' (5353) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-config::remote_catalog_provider overlays_image_and_classifier_models_and_drops_unknown_types
thread 'overlays_image_and_classifier_models_and_drops_unknown_types' (5358) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-config::remote_catalog_provider parses_date_only_and_zoneless_last_modified
thread 'parses_date_only_and_zoneless_last_modified' (5362) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-config::remote_catalog_provider parses_keyed_catalogs_sends_version_headers_and_observes_the_ttl
thread 'parses_keyed_catalogs_sends_version_headers_and_observes_the_ttl' (5365) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-config::remote_catalog_provider prefers_the_newer_of_generated_and_remote_catalogs
thread 'prefers_the_newer_of_generated_and_remote_catalogs' (5369) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-config::remote_catalog_provider restores_a_saved_list_as_is_and_falls_back_only_when_it_is_empty
thread 'restores_a_saved_list_as_is_and_falls_back_only_when_it_is_empty' (5370) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-config::remote_catalog_provider revalidates_with_etag_and_keeps_the_overlay_on_304
thread 'revalidates_with_etag_and_keeps_the_overlay_on_304' (5371) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-config::remote_catalog_provider treats_unimplemented_routes_as_an_unavailable_overlay
thread 'treats_unimplemented_routes_as_an_unavailable_overlay' (5375) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::config_cli extends_cycle_exits_one
thread 'extends_cycle_exits_one' (32602) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::config_cli inline_settings_set_model
thread 'inline_settings_set_model' (32616) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::config_cli later_settings_wins
thread 'later_settings_wins' (32637) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::config_cli legacy_session_still_resumes
thread 'legacy_session_still_resumes' (32640) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::config_cli no_config_ignores_user_settings
thread 'no_config_ignores_user_settings' (32642) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::config_cli no_config_skips_bootstrap_proxy
thread 'no_config_skips_bootstrap_proxy' (32644) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::config_cli no_config_still_applies_cli
thread 'no_config_still_applies_cli' (32648) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::config_cli profile_sets_model
thread 'profile_sets_model' (32650) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::config_cli removing_flags_restores_baseline_fingerprint
thread 'removing_flags_restores_baseline_fingerprint' (32653) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::config_cli settings_file_sets_model
thread 'settings_file_sets_model' (32656) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::config_cli source_order_is_argv_order
thread 'source_order_is_argv_order' (32657) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::config_cli stdin_settings_set_model
thread 'stdin_settings_set_model' (32662) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::config_cli unknown_env_profile
thread 'unknown_env_profile' (32664) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::config_cli unknown_profile_exits_one
thread 'unknown_profile_exits_one' (32667) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::config_headless headless_denies_bash_with_reason
thread 'headless_denies_bash_with_reason' (32686) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::config_headless headless_output_has_no_ansi
thread 'headless_output_has_no_ansi' (32687) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::package_command_paths accepts_a_managed_install_marker_with_a_utf8_bom
thread 'accepts_a_managed_install_marker_with_a_utf8_bom' (33448) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::package_command_paths allows_explicit_self_update_checks_when_automatic_checks_are_disabled
thread 'allows_explicit_self_update_checks_when_automatic_checks_are_disabled' (33450) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::package_command_paths fails_self_update_when_renamed_npm_package_installation_fails
thread 'fails_self_update_when_renamed_npm_package_installation_fails' (33475) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::package_command_paths installs_the_active_package_name_from_the_update_check_during_self_update
thread 'installs_the_active_package_name_from_the_update_check_during_self_update' (33482) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::package_command_paths keeps_npm_self_updates_non_managed_when_the_managed_environment_is_inherited
thread 'keeps_npm_self_updates_non_managed_when_the_managed_environment_is_inherited' (33487) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::package_command_paths keeps_the_managed_release_active_when_its_update_fails
thread 'keeps_the_managed_release_active_when_its_update_fails' (33495) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::package_command_paths prints_a_pnpm_metadata_hint_when_self_update_fails
thread 'prints_a_pnpm_metadata_hint_when_self_update_fails' (33504) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::package_command_paths rejects_a_concurrent_managed_update
thread 'rejects_a_concurrent_managed_update' (33516) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::package_command_paths rejects_forced_managed_reinstalls
thread 'rejects_forced_managed_reinstalls' (33525) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::package_command_paths removes_older_managed_releases_after_an_update
thread 'removes_older_managed_releases_after_an_update' (33528) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::package_command_paths reports_mkdtemp_failures_with_the_node_mkdtemp_syscall
thread 'reports_mkdtemp_failures_with_the_node_mkdtemp_syscall' (33529) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::package_command_paths reports_invalid_managed_install_markers
thread 'reports_invalid_managed_install_markers' (33532) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::package_command_paths reports_self_update_unavailable_with_the_executable_location
thread 'reports_self_update_unavailable_with_the_executable_location' (33537) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::package_command_paths reports_self_update_check_failures
thread 'reports_self_update_check_failures' (33539) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::package_command_paths reports_stale_lock_removal_failures_with_the_rmdir_syscall
thread 'reports_stale_lock_removal_failures_with_the_rmdir_syscall' (33542) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::package_command_paths retries_a_transient_self_update_version_check
thread 'retries_a_transient_self_update_version_check' (33546) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::package_command_paths updates_installer_managed_kiana_through_a_staged_immutable_release
thread 'updates_installer_managed_kiana_through_a_staged_immutable_release' (33570) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-coding-agent::package_command_paths uses_the_current_package_name_when_the_update_check_omits_package_name
thread 'uses_the_current_package_name_when_the_update_check_omits_package_name' (33590) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-builtin-extensions::llama_extension hides_unloaded_presets_when_router_autoload_is_disabled
thread 'hides_unloaded_presets_when_router_autoload_is_disabled' (39259) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-builtin-extensions::mcp_command login_rejects_timeouts_that_abort_signal_timeout_rejects
thread 'login_rejects_timeouts_that_abort_signal_timeout_rejects' (39299) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-builtin-extensions::mcp_connections sends_the_provider_token_and_asks_for_the_provider_login_when_the_server_rejects_it
thread 'sends_the_provider_token_and_asks_for_the_provider_login_when_the_server_rejects_it' (39432) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-hooks::http_hooks url_allowlist_blocks_non_matching_hosts
thread 'url_allowlist_blocks_non_matching_hosts' (39847) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-hooks::http_hooks plain_text_http_body_is_rejected
thread 'plain_text_http_body_is_rejected' (39829) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-hooks::http_hooks http_hook_timeout_is_reported_and_does_not_block
thread 'http_hook_timeout_is_reported_and_does_not_block' (39824) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-hooks::http_hooks loopback_http_hook_is_allowed_and_json_output_applies
thread 'loopback_http_hook_is_allowed_and_json_output_applies' (39828) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-hooks::http_hooks non_success_status_is_a_warning_only
thread 'non_success_status_is_a_warning_only' (39827) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-hooks::http_hooks redirect_to_cloud_metadata_is_rejected
thread 'redirect_to_cloud_metadata_is_rejected' (39839) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
kiana-hooks::http_hooks cross_origin_redirect_strips_all_configured_headers
thread 'cross_origin_redirect_strips_all_configured_headers' (39823) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:

Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

下列用例的错误正文相同。每条用例保留实际 panic 首行，随后列出完整的共同正文。

```text
kiana-resources::bug_report upload_success_requires_ok_true_and_a_string_id
thread 'upload_success_requires_ok_true_and_a_string_id' (6932) panicked at crates/kiana-resources/tests/bug_report.rs:1025:10:
kiana-resources::bug_report upload_failure_detail_uses_js_truthiness_and_string_conversion
thread 'upload_failure_detail_uses_js_truthiness_and_string_conversion' (6926) panicked at crates/kiana-resources/tests/bug_report.rs:1025:10:
kiana-builtin-extensions::llama_extension aborted_requests_surface_the_signal_reason
thread 'aborted_requests_surface_the_signal_reason' (39227) panicked at crates/kiana-builtin-extensions/tests/llama_support/mod.rs:211:59:
kiana-builtin-extensions::llama_extension buffers_partial_sse_frames_and_multiline_data
thread 'buffers_partial_sse_frames_and_multiline_data' (39226) panicked at crates/kiana-builtin-extensions/tests/llama_support/mod.rs:211:59:
kiana-builtin-extensions::llama_extension classifies_with_selectable_models_through_llama_server
thread 'classifies_with_selectable_models_through_llama_server' (39225) panicked at crates/kiana-builtin-extensions/tests/llama_support/mod.rs:211:59:
kiana-builtin-extensions::llama_extension discovers_chat_template_thinking_support_for_loaded_models
thread 'discovers_chat_template_thinking_support_for_loaded_models' (39244) panicked at crates/kiana-builtin-extensions/tests/llama_support/mod.rs:211:59:
kiana-builtin-extensions::llama_extension download_finished_during_catalog_poll_returns_without_an_extra_poll
thread 'download_finished_during_catalog_poll_returns_without_an_extra_poll' (39246) panicked at crates/kiana-builtin-extensions/tests/llama_support/mod.rs:211:59:
kiana-builtin-extensions::llama_extension downloads_with_byte_progress_and_returns_the_refreshed_catalog
thread 'downloads_with_byte_progress_and_returns_the_refreshed_catalog' (39245) panicked at crates/kiana-builtin-extensions/tests/llama_support/mod.rs:211:59:
kiana-builtin-extensions::llama_extension empty_api_key_sends_no_authorization_header
thread 'empty_api_key_sends_no_authorization_header' (39250) panicked at crates/kiana-builtin-extensions/tests/llama_support/mod.rs:211:59:
kiana-builtin-extensions::llama_extension empty_hugging_face_token_sends_no_authorization_header
thread 'empty_hugging_face_token_sends_no_authorization_header' (39252) panicked at crates/kiana-builtin-extensions/tests/llama_support/mod.rs:211:59:
kiana-builtin-extensions::llama_extension exposes_decision_models_reported_by_the_catalog_as_native_system_one_classifiers
thread 'exposes_decision_models_reported_by_the_catalog_as_native_system_one_classifiers' (39254) panicked at crates/kiana-builtin-extensions/tests/llama_support/mod.rs:211:59:
kiana-builtin-extensions::llama_extension exposes_unloaded_presets_only_when_router_autoload_is_enabled
thread 'exposes_unloaded_presets_only_when_router_autoload_is_enabled' (39257) panicked at crates/kiana-builtin-extensions/tests/llama_support/mod.rs:211:59:
kiana-builtin-extensions::llama_extension load_failure_uses_js_truthiness_and_undefined_checks
thread 'load_failure_uses_js_truthiness_and_undefined_checks' (39262) panicked at crates/kiana-builtin-extensions/tests/llama_support/mod.rs:211:59:
kiana-builtin-extensions::llama_extension loads_with_sse_progress_and_waits_for_the_loaded_catalog_state
thread 'loads_with_sse_progress_and_waits_for_the_loaded_catalog_state' (39264) panicked at crates/kiana-builtin-extensions/tests/llama_support/mod.rs:211:59:
kiana-builtin-extensions::llama_extension persists_and_restores_selectable_models_for_cache_only_startup_refreshes
thread 'persists_and_restores_selectable_models_for_cache_only_startup_refreshes' (39269) panicked at crates/kiana-builtin-extensions/tests/llama_support/mod.rs:211:59:
kiana-builtin-extensions::llama_extension preserves_cached_llama_cpp_context_for_unloaded_autoload_presets
thread 'preserves_cached_llama_cpp_context_for_unloaded_autoload_presets' (39271) panicked at crates/kiana-builtin-extensions/tests/llama_support/mod.rs:211:59:
kiana-builtin-extensions::llama_extension searches_hugging_face_and_reads_quantizations_plus_access_requirements
thread 'searches_hugging_face_and_reads_quantizations_plus_access_requirements' (39275) panicked at crates/kiana-builtin-extensions/tests/llama_support/mod.rs:211:59:
kiana-builtin-extensions::llama_extension watch_rejects_null_body_statuses
thread 'watch_rejects_null_body_statuses' (39278) panicked at crates/kiana-builtin-extensions/tests/llama_support/mod.rs:211:59:
kiana-builtin-extensions::llama_extension stays_dormant_until_configured_and_stores_url_plus_optional_key
thread 'stays_dormant_until_configured_and_stores_url_plus_optional_key' (39279) panicked at crates/kiana-builtin-extensions/tests/llama_support/mod.rs:211:59:

bind: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

```text
kiana-session::security_baseline default_shell_runs_in_the_workspace_sandbox
thread 'default_shell_runs_in_the_workspace_sandbox' (30732) panicked at crates/kiana-session/tests/security_baseline.rs:175:9:

bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted

note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

```text
kiana-session::telemetry_wiring flush_exports_traces_logs_and_metrics
thread 'flush_exports_traces_logs_and_metrics' (31468) panicked at crates/kiana-session/tests/telemetry_wiring.rs:28:10:

bind collector: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

```text
kiana-session::sdk_session_manager exposes_current_session_state_to_the_builtin_bash_tool
thread 'exposes_current_session_state_to_the_builtin_bash_tool' (30636) panicked at crates/kiana-session/tests/sdk_session_manager.rs:178:9:

assertion `left == right` failed
  left: ["bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted", "", "", "Command exited with code 1"]
 right: ["01a21fdd-e378-708c-916d-9aacf379fda0", "/tmp/.tmpDdSwCO/agent/sessions/--tmp-.tmpDdSwCO-project--/2026-11-28T01-56-05-112Z_01a21fdd-e378-708c-916d-9aacf379fda0.jsonl", "faux", "faux-1", "high"]
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

下列用例的错误正文相同。每条用例保留实际 panic 首行，随后列出完整的共同正文。

```text
kiana-coding-agent::config_crash kill_minus_nine_leaves_valid_session
thread 'kill_minus_nine_leaves_valid_session' (32669) panicked at crates/kiana-coding-agent/tests/config_crash.rs:135:10:
kiana-coding-agent::config_env_e2e project_env_cannot_override_path
thread 'project_env_cannot_override_path' (32671) panicked at crates/kiana-coding-agent/tests/config_env_e2e.rs:32:14:
kiana-coding-agent::config_env_e2e project_env_does_not_set_provider_key
thread 'project_env_does_not_set_provider_key' (32676) panicked at crates/kiana-coding-agent/tests/config_env_e2e.rs:32:14:
kiana-coding-agent::config_env_e2e settings_env_reaches_bash_child
thread 'settings_env_reaches_bash_child' (32680) panicked at crates/kiana-coding-agent/tests/config_env_e2e.rs:32:14:
kiana-coding-agent::config_env_e2e user_env_sets_provider_key
thread 'user_env_sets_provider_key' (32682) panicked at crates/kiana-coding-agent/tests/config_env_e2e.rs:32:14:
kiana-coding-agent::product_e2e approve_flag_loads_project_instructions_without_warning
thread 'approve_flag_loads_project_instructions_without_warning' (33621) panicked at crates/kiana-coding-agent/tests/product_e2e.rs:33:57:
kiana-coding-agent::product_e2e e2e_a_create_zero_run_work_and_carry_its_header_into_the_request
thread 'e2e_a_create_zero_run_work_and_carry_its_header_into_the_request' (33620) panicked at crates/kiana-coding-agent/tests/product_e2e.rs:33:57:
kiana-coding-agent::product_e2e e2e_b_work_scope_isolates_a_from_b_across_a_b_a
thread 'e2e_b_work_scope_isolates_a_from_b_across_a_b_a' (33623) panicked at crates/kiana-coding-agent/tests/product_e2e.rs:33:57:
kiana-coding-agent::product_e2e e2e_default_permissions_allow_inside_and_deny_escape_paths
thread 'e2e_default_permissions_allow_inside_and_deny_escape_paths' (33631) panicked at crates/kiana-coding-agent/tests/product_e2e.rs:33:57:
kiana-coding-agent::product_e2e e2e_c_rpc_approval_allow_executes_and_reject_has_no_side_effect
thread 'e2e_c_rpc_approval_allow_executes_and_reject_has_no_side_effect' (33632) panicked at crates/kiana-coding-agent/tests/product_e2e.rs:33:57:
kiana-coding-agent::product_e2e e2e_d_verify_never_accepts_without_evidence_and_records_user_override
thread 'e2e_d_verify_never_accepts_without_evidence_and_records_user_override' (33633) panicked at crates/kiana-coding-agent/tests/product_e2e.rs:33:57:
kiana-coding-agent::product_e2e e2e_nested_disallowed_tool_is_denied_by_the_subagent_scope
thread 'e2e_nested_disallowed_tool_is_denied_by_the_subagent_scope' (33638) panicked at crates/kiana-coding-agent/tests/product_e2e.rs:33:57:
kiana-coding-agent::product_e2e help_and_list_models_never_print_the_untrusted_warning
thread 'help_and_list_models_never_print_the_untrusted_warning' (33640) panicked at crates/kiana-coding-agent/tests/product_e2e.rs:33:57:
kiana-coding-agent::product_e2e no_approve_overrides_stored_trust_true
thread 'no_approve_overrides_stored_trust_true' (33642) panicked at crates/kiana-coding-agent/tests/product_e2e.rs:33:57:
kiana-coding-agent::product_e2e untrusted_project_warns_once_and_skips_project_instructions_in_headless_mode
thread 'untrusted_project_warns_once_and_skips_project_instructions_in_headless_mode' (33643) panicked at crates/kiana-coding-agent/tests/product_e2e.rs:33:57:

bind mock provider: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

```text
kiana-coding-agent::cli_smoke serve_mode_serves_health_and_events_then_shuts_down_on_sigint
thread 'serve_mode_serves_health_and_events_then_shuts_down_on_sigint' (32540) panicked at crates/kiana-coding-agent/tests/cli_smoke.rs:507:13:

daemon exited before listening: ExitStatus(unix_wait_status(256))
stderr=Error: failed to start daemon on 127.0.0.1:0: Operation not permitted (os error 1)

note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

```text
kiana-interactive::interactive_mode_commands bash_command_runs_and_clears_bash_mode
thread 'bash_command_runs_and_clears_bash_mode' (36018) panicked at crates/kiana-interactive/tests/interactive_mode_commands.rs:621:9:


────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
 $ echo hi

 bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted


 (exit 1)
────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────

────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
 $ exit 7

 bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted


 (exit 1)
────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

下列用例的错误正文相同。每条用例保留实际 panic 首行，随后列出完整的共同正文。

```text
kiana-builtin-extensions::mcp_oauth_refresh fails_instead_of_registering_when_the_server_does_not_support_documents
thread 'fails_instead_of_registering_when_the_server_does_not_support_documents' (39456) panicked at crates/kiana-builtin-extensions/tests/mcp_oauth_support/mod.rs:104:66:
kiana-builtin-extensions::mcp_oauth_refresh accepts_the_authorization_response_only_on_the_server_specific_redirect_uri
thread 'accepts_the_authorization_response_only_on_the_server_specific_redirect_uri' (39455) panicked at crates/kiana-builtin-extensions/tests/mcp_oauth_support/mod.rs:104:66:
kiana-builtin-extensions::mcp_oauth_refresh refreshes_once_when_several_processes_find_the_same_token_rejected
thread 'refreshes_once_when_several_processes_find_the_same_token_rejected' (39459) panicked at crates/kiana-builtin-extensions/tests/mcp_oauth_support/mod.rs:104:66:
kiana-builtin-extensions::mcp_oauth_refresh keeps_the_granted_scope_when_the_server_asks_for_more
thread 'keeps_the_granted_scope_when_the_server_asks_for_more' (39460) panicked at crates/kiana-builtin-extensions/tests/mcp_oauth_support/mod.rs:104:66:
kiana-builtin-extensions::mcp_oauth_refresh rejects_an_authorization_response_from_another_issuer
thread 'rejects_an_authorization_response_from_another_issuer' (39466) panicked at crates/kiana-builtin-extensions/tests/mcp_oauth_support/mod.rs:104:66:
kiana-builtin-extensions::mcp_oauth_refresh registers_dynamically_by_default_even_when_the_server_supports_documents
thread 'registers_dynamically_by_default_even_when_the_server_supports_documents' (39465) panicked at crates/kiana-builtin-extensions/tests/mcp_oauth_support/mod.rs:104:66:
kiana-builtin-extensions::mcp_oauth_refresh uses_a_document_and_callback_path_specific_to_the_mcp_server_without_the_iss_parameter
thread 'uses_a_document_and_callback_path_specific_to_the_mcp_server_without_the_iss_parameter' (39467) panicked at crates/kiana-builtin-extensions/tests/mcp_oauth_support/mod.rs:104:66:
kiana-builtin-extensions::mcp_oauth_refresh replaces_a_registered_client_when_switching_to_the_document
thread 'replaces_a_registered_client_when_switching_to_the_document' (39470) panicked at crates/kiana-builtin-extensions/tests/mcp_oauth_support/mod.rs:104:66:
kiana-builtin-extensions::mcp_oauth_refresh uses_the_configured_authorization_server_metadata_url
thread 'uses_the_configured_authorization_server_metadata_url' (39474) panicked at crates/kiana-builtin-extensions/tests/mcp_oauth_support/mod.rs:104:66:
kiana-builtin-extensions::mcp_oauth_refresh uses_its_document_when_authorization_responses_name_their_issuer
thread 'uses_its_document_when_authorization_responses_name_their_issuer' (39473) panicked at crates/kiana-builtin-extensions/tests/mcp_oauth_support/mod.rs:104:66:
kiana-builtin-extensions::mcp_oauth_refresh waits_for_a_running_refresh_to_save_the_new_tokens
thread 'waits_for_a_running_refresh_to_save_the_new_tokens' (39478) panicked at crates/kiana-builtin-extensions/tests/mcp_oauth_support/mod.rs:104:66:

called `Result::unwrap()` on an `Err` value: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

#### 已知环境限制（默认 agent 目录只读，EROFS）

共 7 条。

```text
kiana-session work_context::tests::clearing_the_focus_marker_and_corrupt_data_fail_closed
thread 'work_context::tests::clearing_the_focus_marker_and_corrupt_data_fail_closed' (27340) panicked at crates/kiana-session/src/work_context.rs:1002:14:

focus: Io(Custom { kind: ReadOnlyFilesystem, error: "EROFS: read-only file system, open '/home/ctyun/.kiana/agent/sessions/--tmp--/.2026-11-28T01-54-57-404Z_01a21fdc-dafb-70e0-b722-c82820b23150.jsonl.lock'" })
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

```text
kiana-session work_context::tests::delegate_created_works_do_not_require_focus
thread 'work_context::tests::delegate_created_works_do_not_require_focus' (27341) panicked at crates/kiana-session/src/work_context.rs:1043:18:

message: Io(Custom { kind: ReadOnlyFilesystem, error: "EROFS: read-only file system, open '/home/ctyun/.kiana/agent/sessions/--tmp--/.2026-11-28T01-54-57-406Z_01a21fdc-dafe-73da-a8d8-29b19ae0d26d.jsonl.lock'" })
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

```text
kiana-session work_context::tests::resolve_scope_survives_a_marker_that_is_pruned_from_the_projection
thread 'work_context::tests::resolve_scope_survives_a_marker_that_is_pruned_from_the_projection' (27351) panicked at crates/kiana-session/src/work_context.rs:1043:18:

message: Io(Custom { kind: ReadOnlyFilesystem, error: "EROFS: read-only file system, open '/home/ctyun/.kiana/agent/sessions/--tmp--/.2026-11-28T01-54-57-413Z_01a21fdc-db05-7704-bd5a-0c6772d79d9c.jsonl.lock'" })
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

```text
kiana-session work_context::tests::work_focus_required_when_a_user_work_exists_without_focus
thread 'work_context::tests::work_focus_required_when_a_user_work_exists_without_focus' (27352) panicked at crates/kiana-session/src/work_context.rs:1043:18:

message: Io(Custom { kind: ReadOnlyFilesystem, error: "EROFS: read-only file system, open '/home/ctyun/.kiana/agent/sessions/--tmp--/.2026-11-28T01-54-57-413Z_01a21fdc-db05-72a3-b5c4-4eeec247e197.jsonl.lock'" })
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

```text
kiana-session work_context::tests::resolve_scope_applies_focus_and_excludes_other_work
thread 'work_context::tests::resolve_scope_applies_focus_and_excludes_other_work' (27344) panicked at crates/kiana-session/src/work_context.rs:1043:18:

message: Io(Custom { kind: ReadOnlyFilesystem, error: "EROFS: read-only file system, open '/home/ctyun/.kiana/agent/sessions/--tmp--/.2026-11-28T01-54-57-411Z_01a21fdc-db02-77f3-9b65-8c3ec2075cf3.jsonl.lock'" })
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

```text
kiana-session work_context::tests::unavailable_scope_fails_closed_unless_explicitly_degraded
thread 'work_context::tests::unavailable_scope_fails_closed_unless_explicitly_degraded' (27354) panicked at crates/kiana-session/src/work_context.rs:1039:22:

focus: Io(Custom { kind: ReadOnlyFilesystem, error: "EROFS: read-only file system, open '/home/ctyun/.kiana/agent/sessions/--tmp--/.2026-11-28T01-54-57-414Z_01a21fdc-db06-757a-9668-28591c116f3c.jsonl.lock'" })
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

```text
kiana-session work_context::tests::legacy_opt_in_bypasses_focus_required
thread 'work_context::tests::legacy_opt_in_bypasses_focus_required' (27343) panicked at crates/kiana-session/src/work_context.rs:1043:18:

message: Io(Custom { kind: ReadOnlyFilesystem, error: "EROFS: read-only file system, open '/home/ctyun/.kiana/agent/sessions/--tmp--/.2026-11-28T01-54-57-410Z_01a21fdc-db02-7703-8082-8a9b20dfb4be.jsonl.lock'" })
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

#### 已知环境限制（bwrap NETLINK_ROUTE EPERM 的后续断言失败）

共 4 条。

```text
kiana-session::agent_session_bash_persistence executes_bash_commands_and_records_the_result
thread 'executes_bash_commands_and_records_the_result' (27423) panicked at crates/kiana-session/tests/agent_session_bash_persistence.rs:250:9:

assertion failed: result.output.contains("hello")
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

```text
kiana-session::continuity_wiring bash_background_returns_task_id_and_delivers_terminal_notification
thread 'bash_background_returns_task_id_and_delivers_terminal_notification' (29402) panicked at crates/kiana-session/tests/continuity_wiring.rs:498:9:

assertion `left == right` failed: BackgroundTaskRecord { version: 1, task_id: "task_d6cdd6b9-9833-4fb4-96d7-ed506283ae4b", parent_session_id: "01a21fdd-24a5-74a9-bd7b-68ce80409e80", parent_turn_id: "tool:call-bg", tool: "bash", description: Some("sleep 0.2; echo background-done"), status: Failed, terminal_seq: 1, terminal: Some(BackgroundTaskTerminal { status: Failed, reason: Some("Command exited with code 1"), exit_code: Some(1), usage: TaskUsage { input_tokens: 0, output_tokens: 0, total_tokens: 0 }, acceptance: Some(AcceptanceReport { leaves: [], status: Unverified, unchecked: [], workdir: "/home/ctyun/code/kiana/crates/kiana-session" }), finished_at_ms: 1795830916447 }), output_path: "/tmp/.tmpbR9Zsj/background/task_d6cdd6b9-9833-4fb4-96d7-ed506283ae4b.output", output_bytes: 108, output_truncated: false, notified: true, attempts: 1, created_at_ms: 1795830916386, updated_at_ms: 1795830916599, pid: Some(29399), work_backed: false, work_id: None, run_id: None }
  left: "failed"
 right: "completed"
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

```text
kiana-session::porting_e2e workspace_write_shell_uses_real_bubblewrap_or_reports_backend_unavailable
thread 'workspace_write_shell_uses_real_bubblewrap_or_reports_backend_unavailable' (30158) panicked at crates/kiana-session/tests/porting_e2e.rs:405:5:

the shell must report why the write failed
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

```text
kiana-session::sdk_session_manager derives_cwd_from_an_explicit_session_manager_when_cwd_is_omitted
thread 'derives_cwd_from_an_explicit_session_manager_when_cwd_is_omitted' (30633) panicked at crates/kiana-session/tests/sdk_session_manager.rs:124:59:

canonical pwd: Os { code: 2, kind: NotFound, message: "No such file or directory" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
```

### 收尾检查与工作树对比

| 命令 | 退出码 | 输出 |
| --- | --- | --- |
| `git diff --stat -- Cargo.toml Cargo.lock ARCHITECTURE.md schemas` | 0 | 无输出。 |
| `git diff --stat -- crates/kiana-config/tests/fixtures/trust` | 0 | 无输出。 |
| `git diff --name-only` | 0 | 第 2 节列出全部 15 个路径。开工的 10 个已跟踪计划文档差异逐字相同。 |
| `git diff --check` | 0 | 无输出。 |
| `git status --porcelain`（收尾） | 0 | 62 条。15 条已跟踪修改，47 条未跟踪路径。 |
| `find . -name '*.snap.new' -not -path './target/*' -not -path './.git/*'` | 0 | 无输出。 |
| `git status --porcelain -- reference_project` | 0 | 无输出。 |
| `git diff --name-only -- crates tests schemas Cargo.toml Cargo.lock ARCHITECTURE.md CLAUDE.md docs/guide/memory.md docs/implementation spec reference_project` | 0 | 无输出。 |
| `git rev-parse HEAD`（开工及收尾） | 0 | `aa8339d41740a6654029cbabc30eabe7442d9774`。 |

开工与收尾的状态快照无移除条目。以下是全部 6 个新增条目。

```text
 M docs/guide/cli.md
 M docs/guide/headless.md
 M docs/guide/settings.md
 M docs/guide/subagents.md
 M docs/guide/troubleshooting.md
?? docs/plans/slices/WP07-S8_result.md
```

## 4. 与任务书的偏差

- 触发条件还包括当前目录及祖先目录的项目级 `.agents/skills`。信任管理器排除用户主目录中的用户级技能路径，并继续检查到文件系统根。设置、无头模式和 CLI 指南据此补齐触发项及技能范围。实现位于 `crates/kiana-config/src/trust/manager.rs` 的 `has_trust_requiring_project_resources` 及 `crates/kiana-resources/src/package/resolve.rs` 的项目技能发现逻辑。
- 排查表区分 `<cwd>/.kiana` 内的 `SYSTEM.md` / `APPEND_SYSTEM.md` 与当前目录及祖先目录内的五个指令文件名。后者的位置和大小写以 `crates/kiana-resources/src/loader/context_files.rs` 为准。
- `trust.json` 的读取与写入共用目录锁。`crates/kiana-config/src/auth/lock.rs` 的 10 次是含首次的尝试总数，锁竞争时相邻尝试间隔 20 ms，最多等待 9 次。指南按此表述。
- 无头告警不改变退出码。文档把 `0` 指定为正常完成时的退出码，以保留模型、参数、信任存储等其他错误的既有行为。
- 子代理章节实际标题为「文件位置与覆盖顺序」，CLI 主 flag 位于「权限」，排查文档对应章节标题为「限制与排查边界」。
- 开工已存在 10 个已跟踪计划文档改动。全局 `git diff --name-only` 因此列出 15 条，扣除开工快照后是指定的 5 份指南。开工格式检查已退出 1，收尾复现同一输出。
- 七个 crate 的全量命令均退出 100。失败归因和补充诊断见第 3 节。任务书要求的全量零失败门禁仍未满足。

## 5. 未做/偏离

- 七个全量命令都已执行。第 3 节所列的 126 条仍是原始全量失败。七条 EROFS 用例在可写临时 agent 目录中通过定向诊断，其余受限用例尚未在具备所需权限的环境验证通过。需要在允许本地 socket 绑定和 bwrap 网络命名空间、且 agent 目录可写的本机环境复跑七个 crate，以确认零失败门禁。
- 格式检查已有 54 处基线差异。代码、测试、夹具、快照与依赖的修改均在本切片范围之外，既有格式问题留待独立处理。

## 6. 风险

- 触发项清单和第 2 步短路分别依赖 `has_trust_requiring_project_resources` 和 `resolve_project_trusted`。新增触发项、调整资源门禁或改变判定顺序时，同步更新 `settings.md`，并复核 `headless.md` 和 `cli.md` 的资源范围。
- 无头告警依赖 `format_untrusted_project_warning` 与 `should_warn_untrusted_project`。文案、模式排除条件或输出通道变化时，同步更新 `headless.md` 的逐字告警和适用条件。
- `trust.json.lock` 的路径由信任存储定义，重试参数由 `auth/lock.rs` 定义。两处变动都需要同步 `troubleshooting.md` 的磁盘表与排查条目。
- WP06 如变更 hooks 来源或信任门禁，复核 `settings.md` 的设置门禁、`cli.md` 的覆盖范围、`headless.md` 的忽略范围及 `troubleshooting.md` 的磁盘说明。
- WP10 如变更指令候选名、搜索边界或加载条件，同步更新 `settings.md` 的触发清单和效果表、`headless.md` 与 `cli.md` 的资源范围，以及 `troubleshooting.md` 的指令路径与排查项。若同时改动项目 agents 的门禁，复核 `subagents.md` 的定义查找和排查表。

## 7. 审查者独立验证（Claude，2026-11-28）

在允许本地 socket、bwrap 与可写 agent 目录的本机环境复跑：

- AC09 五组：全部退出 0，命中 1/1/1/5/2。
- DoD 七 crate 全量（先 `cargo build -p kiana-env`）：七个命令全部退出 0，
  913 + 571 + 1074 + 586 + 1007 + 296 + 60 = 4507 条通过、11 条既有 `#[ignore]` 跳过、零失败。
  第 3 节记录的 126 条失败在本环境中全部转绿，确认为沙箱 EPERM / 只读 agent 目录导致。
- clippy 五个 crate：退出 0，各 crate 告警数与开工基线一致（config 4、resources 11、
  session 7、coding-agent 2、interactive 7，传递依赖 crate 计数也一致）。
- `cargo fmt --check`：退出 1，54 处差异全部位于 `kiana-session`（18 个文件），本切片未改动
  任何 crate，与开工基线逐字一致；按 WP07 DoD「对改动 crate 全部通过」，本切片无 crate 改动。
- 依赖、`ARCHITECTURE.md`、`schemas`、trust fixture 零 diff；无 `*.snap.new`；`reference_project/` 零改动。
- 审查修正：`settings.md` 触发清单原写「目录存在即可触发」，实现为 `Path::exists()`（文件同样
  触发），改为「条目存在即可触发（文件或目录均可）」。
