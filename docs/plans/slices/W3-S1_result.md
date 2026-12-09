# W3-S1 结果报告

M0 收口和 M1 独立核心已实现，任务书指定的七条验收命令均已逐条执行。新增集成测试 10/10 通过，库单测重跑 394/394 通过。整体验收仍有一项编译阻塞。

`cargo check -p kiana-session --all-targets` 返回 101。新增的公开字段 `SubagentRunOptions.thinking_level` 让既有测试夹具的结构体字面量触发 `E0063`。该夹具与旧 50K 阈值无关，按任务书的文件所有权限制保留原样。解除阻塞需要允许该夹具补入一行 `thinking_level: None`。[旧测试夹具](../../../crates/kiana-session/tests/subagent_runner.rs#L133)

## 本切片交付

- M0 子代理思考档位按“运行选项显式值 → 角色的命名 `effort` → 父会话当前档位”选择，随后按子模型支持的档位钳制。非 reasoning 模型的流请求不携带推理档位。数值 `effort` 表示 token 预算，在档位选择中继续回退。生产代码中唯一的 `SubagentRunOptions` 字面量使用继承默认值。
- M0 预算改为严格超过 120,000 token 时批量回收最旧可清理结果，目标为 40,000 token。水位内的请求保留原投影，越线时用 `ContextEdit` 替换可清理结果，原始消息和工具调用配对仍保留。真正能回收的数量受受保护结果和占位符成本约束。核查了现有测试中的 50,000 常量及聚合预算调用，未发现针对旧会话端 50K 阈值的断言。
- M1 提供独立库入口，默认 `M0Only`。显式选择 `M1WorkbenchClm` 后可生成 Master PM、Scout、Builder、Verifier 的共享内核角色定义，并编译工作台。Scout 使用只读权限，Builder 申请工作区权限及独立 worktree，Verifier 仅开放只读检视与受控验收能力。现有会话直接获得 M0 修复。`Off` 可作为调用方的消融模式标记，现有会话路径中没有回退到旧逻辑的开关。
- Zone A 原样保留已冻结的合同、硬约束和 `must_not`，并渲染锁定事实与决策哈希。Zone B 同时约束 Unicode 字符数及 Kiana 的估算 token 数，按最旧更新顺序淘汰整条记录，整份工作台的估算上限为 10,000 token。观察与待核验假设分区，过期或被反证的旧正文撤出。请求分发回调验证冻结前缀的 SHA-256、当前账本修订和编译模式。
- `peek_source` 支持文件内 1 基闭区间，单次至多 100 行、4 KiB 输出，定位行号最多扫描 8 MiB。`peek_artifact` 单次至多 4 KiB，回执绑定 Artifact ID、相对路径、起始字节和结果内容。两种工具共用每轮两次调用额度，并拒绝父路径、绝对路径、符号链接和非普通文件。Artifact ID 与路径的映射由可信宿主账本提供。
- M1 验收对象是本地核心 API。宿主工具注册、真实模型配对消融，以及 macOS、Windows 路径分支的运行验证在本次验收覆盖之外。

## 验收记录

| 检查 | 结果 |
| --- | --- |
| M1 新建生产文件行数 | 37、433、118、469 行，均在 600 行内 |
| 新函数体积 | M1 最长函数 97 行，新增 M0 解析函数 26 行 |
| 指定范围 JSON 扫描 | 零命中 |
| 包格式检查 | 通过 |
| 包全目标编译检查 | 旧夹具缺少新增字段，退出码 101 |
| 两个新增集成测试二进制 | 10 通过，0 失败 |
| 库单测首跑 | 387 通过，7 个会话用例因默认目录写入返回 `EROFS` 而失败 |
| 库单测隔离重跑 | 394 通过，0 失败 |
| 切片范围 `git diff --check` | 通过 |

保留了开始时已有的本地改动。Git 仅用于只读检查，格式化只运行了检查模式。以下为验收命令的标准输出与标准错误原始记录，包含库单测的首跑和重跑。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

### 1. `wc -l crates/kiana-session/src/work_pm_v2/*.rs`

退出码 `0`。

<details>
<summary>原始输出</summary>

````text
   37 crates/kiana-session/src/work_pm_v2/mod.rs
  433 crates/kiana-session/src/work_pm_v2/peek.rs
  118 crates/kiana-session/src/work_pm_v2/roles.rs
  469 crates/kiana-session/src/work_pm_v2/workbench_clm.rs
 1057 总计
````

</details>

### 2. `rg -n "serde_json::to_string" crates/kiana-session/src/work_pm_v2/ crates/kiana-session/src/subagent/runner.rs crates/kiana-session/src/agent_session/plan_artifacts.rs || echo "CLEAN: zero hits"`

退出码 `0`。

<details>
<summary>原始输出</summary>

````text
CLEAN: zero hits
````

</details>

### 3. `cargo fmt --check -p kiana-session`

退出码 `0`。

<details>
<summary>原始输出</summary>

````text
````

</details>

### 4. `cargo check -p kiana-session --all-targets`

退出码 `101`。

<details>
<summary>原始输出</summary>

````text
    Blocking waiting for file lock on build directory
    Checking tokio-util v0.7.20
    Checking tower v0.5.3
    Checking tokio-tungstenite v0.30.0
    Checking kiana-memory v0.1.0 (/home/ctyun/code/kiana/crates/kiana-memory)
    Checking kiana-headless-protocol v0.1.0 (/home/ctyun/code/kiana/crates/kiana-headless-protocol)
    Checking h2 v0.4.20
    Checking tower-http v0.6.11
    Checking kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
    Checking kiana-lsp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-lsp)
    Checking kiana-codemode v0.1.0 (/home/ctyun/code/kiana/crates/kiana-codemode)
    Checking hyper v1.12.0
    Checking hyper-util v0.1.21
    Checking hyper-rustls v0.27.10
    Checking reqwest v0.13.5
    Checking kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
    Checking kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-chord v0.1.0 (/home/ctyun/code/kiana/crates/kiana-chord)
    Checking kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
    Checking kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
    Checking kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
    Checking kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
    Checking kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
    Checking kiana-hooks v0.1.0 (/home/ctyun/code/kiana/crates/kiana-hooks)
    Checking kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
    Checking kiana-compaction v0.1.0 (/home/ctyun/code/kiana/crates/kiana-compaction)
    Checking kiana-theme v0.1.0 (/home/ctyun/code/kiana/crates/kiana-theme)
    Checking kiana-ext-api v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ext-api)
    Checking kiana-ui-kit v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ui-kit)
    Checking kiana-tools v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tools)
    Checking kiana-export v0.1.0 (/home/ctyun/code/kiana/crates/kiana-export)
    Checking kiana-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-extensions)
    Checking kiana-resources v0.1.0 (/home/ctyun/code/kiana/crates/kiana-resources)
    Checking kiana-session v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session)
error[E0063]: missing field `thinking_level` in initializer of `SubagentRunOptions`
   --> crates/kiana-session/tests/subagent_runner.rs:133:5
    |
133 |     SubagentRunOptions {
    |     ^^^^^^^^^^^^^^^^^^ missing `thinking_level`

For more information about this error, try `rustc --explain E0063`.
error: could not compile `kiana-session` (test "subagent_runner") due to 1 previous error
warning: build failed, waiting for other jobs to finish...
````

</details>

### 5. `cargo nextest run -p kiana-session --test pm_v2_m0_hardening --test pm_v2_m1_workbench --test-threads 4`

退出码 `0`。

<details>
<summary>原始输出</summary>

````text
    Blocking waiting for file lock on build directory
   Compiling tokio-util v0.7.20
   Compiling tower v0.5.3
   Compiling tokio-tungstenite v0.30.0
   Compiling kiana-memory v0.1.0 (/home/ctyun/code/kiana/crates/kiana-memory)
   Compiling kiana-headless-protocol v0.1.0 (/home/ctyun/code/kiana/crates/kiana-headless-protocol)
   Compiling h2 v0.4.20
   Compiling tower-http v0.6.11
   Compiling kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
   Compiling kiana-lsp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-lsp)
   Compiling kiana-codemode v0.1.0 (/home/ctyun/code/kiana/crates/kiana-codemode)
   Compiling hyper v1.12.0
   Compiling hyper-util v0.1.21
   Compiling hyper-rustls v0.27.10
   Compiling reqwest v0.13.5
   Compiling kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
   Compiling kiana-chord v0.1.0 (/home/ctyun/code/kiana/crates/kiana-chord)
   Compiling kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
   Compiling kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
   Compiling kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
   Compiling kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
   Compiling kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
   Compiling kiana-hooks v0.1.0 (/home/ctyun/code/kiana/crates/kiana-hooks)
   Compiling kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
   Compiling kiana-compaction v0.1.0 (/home/ctyun/code/kiana/crates/kiana-compaction)
   Compiling kiana-theme v0.1.0 (/home/ctyun/code/kiana/crates/kiana-theme)
   Compiling kiana-ext-api v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ext-api)
   Compiling kiana-ui-kit v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ui-kit)
   Compiling kiana-tools v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tools)
   Compiling kiana-export v0.1.0 (/home/ctyun/code/kiana/crates/kiana-export)
   Compiling kiana-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-extensions)
   Compiling kiana-resources v0.1.0 (/home/ctyun/code/kiana/crates/kiana-resources)
   Compiling kiana-session v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session)
    Finished `test` profile [unoptimized] target(s) in 5m 10s
────────────
 Nextest run ID 689a3427-4b9a-4707-9693-7d613224a896 with nextest profile: default
    Starting 10 tests across 2 binaries
        PASS [   0.010s] ( 1/10) kiana-session::pm_v2_m1_workbench artifact_peek_reads_bounded_segments_and_verifies_the_receipt
        PASS [   0.009s] ( 2/10) kiana-session::pm_v2_m1_workbench both_peek_routes_reject_symlinks_that_leave_the_workspace
        PASS [   0.009s] ( 3/10) kiana-session::pm_v2_m1_workbench contract_prefix_is_verbatim_and_dispatch_checks_hash_revision_and_mode
        PASS [   0.011s] ( 4/10) kiana-session::pm_v2_m1_workbench peeks_reject_parent_components_absolute_paths_and_directories
        PASS [   0.010s] ( 5/10) kiana-session::pm_v2_m1_workbench roles_share_the_engine_and_expose_only_their_respective_capabilities
        PASS [   0.011s] ( 6/10) kiana-session::pm_v2_m1_workbench rolling_zone_respects_character_and_token_limits_and_retires_old_text
        PASS [   0.010s] ( 7/10) kiana-session::pm_v2_m1_workbench source_peek_is_inclusive_bounded_and_shares_the_turn_quota
        PASS [   0.582s] ( 8/10) kiana-session::pm_v2_m0_hardening subagent_inherits_parent_thinking_in_the_session_spawn_path
        PASS [   0.671s] ( 9/10) kiana-session::pm_v2_m0_hardening explicit_thinking_precedes_role_and_parent_and_is_clamped_for_child_model
        PASS [   2.184s] (10/10) kiana-session::pm_v2_m0_hardening request_pruning_waits_for_high_water_then_reaches_low_water_in_one_batch
────────────
     Summary [   2.185s] 10 tests run: 10 passed, 0 skipped
````

</details>

### 6. `cargo nextest run -p kiana-session --lib --test-threads 4`

退出码 `100`。

<details>
<summary>原始输出</summary>

````text
    Blocking waiting for file lock on build directory
   Compiling kiana-session v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session)
    Finished `test` profile [unoptimized] target(s) in 3m 26s
────────────
 Nextest run ID 3d6878f2-9e58-4fa1-8a36-b75a6803e505 with nextest profile: default
    Starting 394 tests across 1 binary
        PASS [   0.016s] (  1/394) kiana-session agent_definition::frontmatter::tests::apostrophes_in_plain_scalars_do_not_open_quotes
        PASS [   0.019s] (  2/394) kiana-session acceptance::tests::report_records_the_resolved_workdir
        PASS [   0.021s] (  3/394) kiana-session acceptance::tests::legacy_report_without_workdir_decodes
        PASS [   0.022s] (  4/394) kiana-session agent_definition::frontmatter::tests::an_unclosed_quote_at_a_token_start_stays_plain_text
        PASS [   0.014s] (  5/394) kiana-session agent_definition::frontmatter::tests::deeply_nested_inline_values_are_rejected_without_overflowing_the_stack
        PASS [   0.014s] (  6/394) kiana-session agent_definition::frontmatter::tests::duplicate_inline_map_keys_are_rejected
        PASS [   0.014s] (  7/394) kiana-session agent_definition::frontmatter::tests::escaped_quotes_inside_scalars_do_not_end_the_string
        PASS [   0.014s] (  8/394) kiana-session agent_definition::frontmatter::tests::duplicate_keys_and_missing_delimiters_error
        PASS [   0.014s] (  9/394) kiana-session agent_definition::frontmatter::tests::indentationless_sequences_inside_items_are_rejected_not_silently_truncated
        PASS [   0.013s] ( 10/394) kiana-session agent_definition::frontmatter::tests::parses_flat_fields_and_body
        PASS [   0.013s] ( 11/394) kiana-session agent_definition::frontmatter::tests::parses_inline_and_block_lists
        PASS [   0.013s] ( 12/394) kiana-session agent_definition::frontmatter::tests::parses_nested_maps_for_hooks_and_mcp_servers
        PASS [   0.014s] ( 13/394) kiana-session agent_definition::frontmatter::tests::quotes_and_comments_are_handled
        PASS [   0.014s] ( 14/394) kiana-session agent_definition::frontmatter::tests::tabs_inside_scalar_values_are_preserved
        PASS [   0.013s] ( 15/394) kiana-session agent_definition::frontmatter::tests::unsupported_yaml_features_are_rejected
        PASS [   0.014s] ( 16/394) kiana-session agent_definition::frontmatter::tests::unsupported_yaml_features_error_instead_of_guessing
        PASS [   0.016s] ( 17/394) kiana-session agent_definition::tests::builtins_exist
        PASS [   0.015s] ( 18/394) kiana-session agent_definition::tests::disallowed_string_list_keeps_a_star_alongside_other_patterns
        PASS [   0.016s] ( 19/394) kiana-session agent_definition::tests::disallowed_star_denies_every_tool
        PASS [   0.019s] ( 20/394) kiana-session agent_definition::tests::default_roots_include_project_agents_only_when_trusted
        PASS [   0.015s] ( 21/394) kiana-session agent_definition::tests::name_defaults_to_file_stem
        PASS [   0.016s] ( 22/394) kiana-session agent_definition::tests::invalid_typed_fields_are_reported
        PASS [   0.022s] ( 23/394) kiana-session agent_definition::tests::flag_json_overrides_everything_and_bad_entries_do_not_abort
        PASS [   0.023s] ( 24/394) kiana-session agent_definition::tests::load_continues_after_one_bad_file
        PASS [   0.016s] ( 25/394) kiana-session agent_definition::tests::null_stages_means_no_stages
        PASS [   0.016s] ( 26/394) kiana-session agent_definition::tests::parses_all_documented_fields
        PASS [   0.015s] ( 27/394) kiana-session agent_definition::tests::parses_declared_stages
        PASS [   0.015s] ( 28/394) kiana-session agent_definition::tests::parses_stages_from_json_definitions
        PASS [   0.015s] ( 29/394) kiana-session agent_definition::tests::profile_facets_are_parsed_and_version_gated
        PASS [   0.015s] ( 30/394) kiana-session agent_definition::tests::rejects_invalid_stage_declarations
        PASS [   0.016s] ( 31/394) kiana-session agent_definition::tests::source_precedence_is_fixed
        PASS [   0.014s] ( 32/394) kiana-session agent_definition::tests::tool_selection_intersects_with_definition_denylist
        PASS [   0.014s] ( 33/394) kiana-session agent_definition::tests::unknown_field_is_an_error
        PASS [   0.418s] ( 34/394) kiana-session agent_session::builtin_tools::tests::shell_definitions_use_session_timeout_settings
        PASS [   0.469s] ( 35/394) kiana-session agent_session::builtin_tools::tests::session_permissions_filter_builtin_discovery_candidates
        PASS [   0.504s] ( 36/394) kiana-session agent_session::builtin_tools::tests::bash_snapshot_survives_builtin_tool_rebuild
        PASS [   0.499s] ( 37/394) kiana-session agent_session::extension_api::tests::reload_refreshes_memory_without_a_runner
        PASS [   0.161s] ( 38/394) kiana-session agent_session::sandbox_config::tests::default_sessions_match_legacy_resolution
        PASS [   0.016s] ( 39/394) kiana-session agent_session::setup::permission_tests::permission_execution_context_worker
        PASS [   0.028s] ( 40/394) kiana-session agent_session::setup::tests::session_layers_keep_explicit_overrides_with_no_config
        PASS [   0.019s] ( 41/394) kiana-session agent_session::tests::a_failed_release_after_finish_is_repaired_by_recovery
        PASS [   0.015s] ( 42/394) kiana-session agent_session::tests::equal_stage_and_work_deadlines_are_owned_by_the_work_timer
        PASS [   0.016s] ( 43/394) kiana-session agent_session::tests::fingerprint_is_stable_across_resolutions
        PASS [   0.223s] ( 44/394) kiana-session agent_session::setup::permission_tests::permission_execution_context_uses_the_workspace_sandbox_baseline
        PASS [   0.016s] ( 45/394) kiana-session agent_session::tests::finish_without_writing_a_terminal_is_reported_as_a_store_error
        PASS [   0.019s] ( 46/394) kiana-session agent_session::tests::message_update_serializes_in_ts_key_order
        PASS [   0.024s] ( 47/394) kiana-session agent_session::tests::normalize_prompt_snippet_uses_js_whitespace_class
        PASS [   0.018s] ( 48/394) kiana-session agent_session::tests::output_language_prefers_settings_over_env_default
        PASS [   0.017s] ( 49/394) kiana-session agent_session::tests::permission_card_request_marks_dangerous_commands
        PASS [   0.020s] ( 50/394) kiana-session agent_session::tests::precheck_counts_only_undeclared_tool_deltas
        PASS [   0.374s] ( 51/394) kiana-session agent_session::request::tests::request_without_a_model_keeps_queued_hook_context
        PASS [   0.014s] ( 52/394) kiana-session agent_session::tests::request_policy_rejects_vision_for_a_text_model
        PASS [   0.016s] ( 53/394) kiana-session agent_session::tests::request_policy_writes_budget_and_cache_breakpoints
        PASS [   0.409s] ( 54/394) kiana-session agent_session::session_queue::tests::drains_tracked_queue_content_with_attachments
        PASS [   0.014s] ( 55/394) kiana-session agent_session::tests::stage_deadline_never_overrides_completed_or_work_cancellation
        PASS [   0.015s] ( 56/394) kiana-session agent_session::tests::staged_stage_budget_shares_the_work_level_limit
        PASS [   0.019s] ( 57/394) kiana-session agent_session::tests::sweep_keep_set_includes_resumable_interrupted_records
        PASS [   0.020s] ( 58/394) kiana-session agent_session::tests::sweep_keep_set_is_bounded_after_a_successor_exists
        PASS [   0.020s] ( 59/394) kiana-session agent_session::tests::sweep_keep_set_keeps_the_current_workspace_owner_pid
        PASS [   0.016s] ( 60/394) kiana-session agent_session::tests::sweep_keep_set_scopes_anchors_to_the_parent_session
        PASS [   0.234s] ( 61/394) kiana-session agent_session::tests::provider_status_participates_in_retry_decisions
        PASS [   0.015s] ( 62/394) kiana-session agent_session::tests::sweep_state_dirs_include_a_declared_custom_state_dir_without_a_header
        PASS [   0.015s] ( 63/394) kiana-session agent_session::tests::sweep_state_dirs_include_the_default_state_dir_of_a_declared_workdir
        PASS [   0.016s] ( 64/394) kiana-session agent_session::tests::timeout_does_not_override_parent_cancellation
        PASS [   0.016s] ( 65/394) kiana-session agent_session::tests::work_store_errors_are_not_dropped_from_failures
        PASS [   0.016s] ( 66/394) kiana-session approval_broker::tests::args_digest_is_canonical_and_sensitive
        PASS [   0.025s] ( 67/394) kiana-session approval_broker::tests::fold_keeps_the_first_request_and_first_decision
        PASS [   0.023s] ( 68/394) kiana-session background::durable::tests::all_sessions_claims_unowned_directories_for_this_process
        PASS [   0.019s] ( 69/394) kiana-session background::durable::tests::all_sessions_skips_a_store_held_by_a_flock_holder
        PASS [   0.035s] ( 70/394) kiana-session background::durable::tests::load_after_a_restart_scan_reuses_the_records_parent_session
        PASS [   0.344s] ( 71/394) kiana-session agent_session::tests::provider_registration_error_throws_like_ts
        PASS [   0.067s] ( 72/394) kiana-session background::durable::tests::notification_delivery_is_idempotent_by_task_and_terminal_seq
        PASS [   0.018s] ( 73/394) kiana-session background::durable::tests::take_notifications_for_drains_only_the_requested_parent_session
        PASS [   0.079s] ( 74/394) kiana-session background::durable::tests::records_survive_a_new_journal_instance_and_finish_is_a_cas
        PASS [   0.038s] ( 75/394) kiana-session background::tool::execution_tests::cancellation_reaches_the_underlying_tool
        PASS [   0.018s] ( 76/394) kiana-session background::tool::execution_tests::nonzero_exit_uses_a_short_reason_and_keeps_output_in_the_file
        PASS [   0.017s] ( 77/394) kiana-session background::tool::tests::appends_only_the_new_tail_of_a_growing_snapshot
        PASS [   0.016s] ( 78/394) kiana-session background::tool::tests::longest_overlap_is_exact
        PASS [   0.163s] ( 79/394) kiana-session background::durable::tests::replay_is_scoped_to_the_requested_parent_session
        PASS [   0.113s] ( 80/394) kiana-session background::durable::tests::unconsumed_deliveries_are_replayed_after_restart
        PASS [   0.015s] ( 81/394) kiana-session background::tool::tests::overlapping_snapshots_respect_utf8_boundaries
        PASS [   0.014s] ( 82/394) kiana-session background::tool::tests::rewritten_snapshots_do_not_lose_output
        PASS [   0.015s] ( 83/394) kiana-session background::tool::tests::rolling_truncated_snapshots_append_only_new_output
        PASS [   0.014s] ( 84/394) kiana-session context_shadow::tests::encoding_uses_kiana_json
        PASS [   0.014s] ( 85/394) kiana-session context_shadow::tests::duplicate_labels_pair_by_occurrence_order
        PASS [   0.017s] ( 86/394) kiana-session context_shadow::tests::shadow_is_read_only_and_reports_differences
        PASS [   0.015s] ( 87/394) kiana-session continuity::tests::apply_patch_headers_are_all_extracted_for_the_agent_write_ledger
        PASS [   0.015s] ( 88/394) kiana-session continuity::tests::acceptance_records_are_runtime_stamped_and_evaluable
        PASS [   0.016s] ( 89/394) kiana-session continuity::tests::continuity_settings_enable_the_runtime_without_environment_variables
        PASS [   0.016s] ( 90/394) kiana-session continuity::tests::enabling_one_feature_does_not_create_other_components
        PASS [   0.015s] ( 91/394) kiana-session continuity::tests::env_lookup_allows_a_single_feature_without_the_master_switch
        PASS [   0.016s] ( 92/394) kiana-session continuity::tests::env_lookup_matrix_matches_the_feature_resolution_rules
        PASS [   0.015s] ( 93/394) kiana-session continuity::tests::every_feature_can_be_enabled_alone
        PASS [   0.019s] ( 94/394) kiana-session continuity::tests::execution_claim_is_released_as_clean_shutdown_and_blocks_a_second_live_owner
        PASS [   0.015s] ( 95/394) kiana-session continuity::tests::explicit_settings_disable_is_distinguishable_from_absence
        PASS [   0.014s] ( 96/394) kiana-session continuity::tests::feature_resolution_matrix_treats_the_master_switch_as_a_default
        PASS [   0.015s] ( 97/394) kiana-session continuity::tests::from_env_enables_one_feature_without_the_master_switch
        PASS [   0.017s] ( 98/394) kiana-session continuity::tests::options_are_all_on_by_default_and_directories_are_lazy
        PASS [   0.086s] ( 99/394) kiana-session continuity::tests::background_manager_persists_records_in_the_durable_journal
        PASS [   0.016s] (100/394) kiana-session continuity::tests::settings_allow_one_feature_without_the_master_switch
        PASS [   0.015s] (101/394) kiana-session continuity::tests::settings_options_still_honor_environment_kill_switches
        PASS [   0.017s] (102/394) kiana-session continuity::tests::settings_disable_signal_matches_from_settings_for_all_shapes
        PASS [   0.017s] (103/394) kiana-session continuity::tests::settings_without_enabled_still_default_to_all_features_on
        PASS [   0.620s] (104/394) kiana-session agent_session::tests::session_exposes_profile_metadata
        PASS [   0.015s] (105/394) kiana-session continuity::tests::work_store_is_created_only_when_work_is_enabled
        PASS [   0.020s] (106/394) kiana-session continuity::tests::written_paths_are_only_extracted_for_file_tools
        PASS [   0.036s] (107/394) kiana-session continuity::tests::shutdown_releases_durable_directory_leases
        PASS [   0.021s] (108/394) kiana-session durable_store::tests::a_released_store_rejects_new_opens
        PASS [   0.021s] (109/394) kiana-session durable_store::tests::all_sessions_metered_stops_after_release
        PASS [   0.015s] (110/394) kiana-session durable_store::tests::invalid_pids_are_not_interpreted_as_process_groups
        PASS [   0.023s] (111/394) kiana-session durable_store::tests::concurrent_slot_for_is_single_flight
        PASS [   0.016s] (112/394) kiana-session durable_store::tests::non_utf8_state_dirs_are_rejected_instead_of_lossily_opened
        PASS [   0.020s] (113/394) kiana-session durable_store::tests::owner_marker_lives_as_long_as_any_slot_reference
        PASS [   0.016s] (114/394) kiana-session durable_store::tests::scan_session_directories_counts_unrepresentable_entries
        PASS [   0.018s] (115/394) kiana-session durable_store::tests::same_process_stores_share_one_session_impl
        PASS [   0.020s] (116/394) kiana-session durable_store::tests::scan_skips_a_directory_that_cannot_be_opened
        PASS [   0.017s] (117/394) kiana-session durable_store::tests::scanning_does_not_pin_directories_for_the_process_lifetime
        PASS [   0.019s] (118/394) kiana-session durable_store::tests::slot_for_rejects_a_directory_held_by_a_flock_holder
        PASS [   0.020s] (119/394) kiana-session durable_store::tests::slot_for_reclaims_an_invalid_owner_pid
        PASS [   0.017s] (120/394) kiana-session integrations::git::status::porcelain_tests::retains_unstaged_status_column
        PASS [   0.015s] (121/394) kiana-session memory_config::tests::memory_explicit_options_win_over_settings
        PASS [   0.015s] (122/394) kiana-session memory_config::tests::memory_settings_precedence_and_mapping
        PASS [   0.014s] (123/394) kiana-session memory_config::tests::memory_settings_validation_fails_closed
        PASS [   0.107s] (124/394) kiana-session memory_wiring::tests::default_mode_ask_requires_an_approval_token_before_writing
        PASS [   0.064s] (125/394) kiana-session memory_wiring::tests::deny_rule_wins_over_auto_approve
        PASS [   0.197s] (126/394) kiana-session memory_wiring::tests::concurrent_extractions_claim_exactly_one_lease
        PASS [   0.189s] (127/394) kiana-session memory_wiring::tests::crashed_extraction_retries_without_duplicates
        PASS [   0.018s] (128/394) kiana-session memory_wiring::tests::disabled_options_do_not_create_a_store
        PASS [   0.067s] (129/394) kiana-session memory_wiring::tests::empty_index_is_not_injected_and_mid_session_writes_stay_frozen
        PASS [   0.091s] (130/394) kiana-session memory_wiring::tests::extraction_denied_when_auto_approve_disabled
        PASS [   0.050s] (131/394) kiana-session memory_wiring::tests::extraction_skips_current_and_subagent_sessions
        PASS [   0.147s] (132/394) kiana-session memory_wiring::tests::extraction_auto_approves_protected_project_paths
        PASS [   0.402s] (133/394) kiana-session memory_config::tests::memory_settings_diagnostics_are_exposed_by_the_session
        PASS [   0.185s] (134/394) kiana-session memory_wiring::tests::extraction_runs_from_persisted_sessions_and_is_idempotent
        PASS [   0.092s] (135/394) kiana-session memory_wiring::tests::memory_writes_fail_closed_without_engine
        PASS [   0.143s] (136/394) kiana-session memory_wiring::tests::memory_trust_gates_project_index_and_recall_but_preserves_user_scope
        PASS [   0.048s] (137/394) kiana-session memory_wiring::tests::missing_permission_engine_fails_closed
        PASS [   0.016s] (138/394) kiana-session memory_wiring::tests::permission_gate_can_be_enabled_after_construction
        PASS [   0.182s] (139/394) kiana-session memory_wiring::tests::invalid_memory_id_is_denied_before_engine
        PASS [   0.066s] (140/394) kiana-session memory_wiring::tests::read_only_permissions_deny_memory_writes
        PASS [   0.091s] (141/394) kiana-session memory_wiring::tests::recall_uses_the_provider_selector_and_falls_back_on_failure
        PASS [   0.085s] (142/394) kiana-session memory_wiring::tests::summary_changes_refresh_the_prompt_after_compaction
        PASS [   0.018s] (143/394) kiana-session memory_wiring::tests::user_scope_denied_when_not_configured
        PASS [   0.014s] (144/394) kiana-session panel_commands::tests::panel_commands_do_not_include_mcp_or_builtins
        PASS [   0.083s] (145/394) kiana-session memory_wiring::tests::trusted_writes_when_permissions_disabled_are_audited_and_redacted
        PASS [   0.019s] (146/394) kiana-session panel_commands::tests::sanitize_strips_ansi_and_controls
        PASS [   0.016s] (147/394) kiana-session sdk::tests::cache_context_is_current_accepts_shallow_copies_and_extensions
        PASS [   0.020s] (148/394) kiana-session panel_commands::tests::task_kind_mapping_matches_panel
        PASS [   0.017s] (149/394) kiana-session sdk::tests::cache_context_is_current_rejects_prefix_removal_and_model_changes
        PASS [   0.020s] (150/394) kiana-session sdk::tests::request_text_verbosity_overrides_settings
        PASS [   0.020s] (151/394) kiana-session sdk::tests::request_timeout_overrides_http_idle_timeout
        PASS [   0.017s] (152/394) kiana-session subagent::canonical_tool::tests::display_is_namespaced_and_stable
        PASS [   0.026s] (153/394) kiana-session sdk::tests::request_websocket_connect_timeout_overrides_settings
        PASS [   0.027s] (154/394) kiana-session subagent::canonical_tool::tests::intersection_never_widens_either_side
        PASS [   0.016s] (155/394) kiana-session subagent::canonical_tool::tests::parses_builtin_mcp_plugin_and_extension_names
        PASS [   0.017s] (156/394) kiana-session subagent::canonical_tool::tests::patterns_match_both_namespaced_and_raw_forms
        PASS [   0.015s] (157/394) kiana-session subagent::canonical_tool::tests::real_server_named_resources_cannot_shadow_a_builtin_resource_tool
        PASS [   0.136s] (158/394) kiana-session memory_wiring::tests::user_and_project_scopes_stay_isolated_and_project_wins_dedup
        PASS [   0.015s] (159/394) kiana-session subagent::canonical_tool::tests::resolve_accepts_raw_mcp_patterns
        PASS [   0.019s] (160/394) kiana-session subagent::canonical_tool::tests::resolve_does_not_treat_a_real_server_named_resources_as_bare_names
        PASS [   0.017s] (161/394) kiana-session subagent::canonical_tool::tests::resolve_matches_mcp_resource_tools_by_their_bare_names
        PASS [   0.015s] (162/394) kiana-session subagent::canonical_tool::tests::resolve_star_against_parent_pool_yields_parent_subset
        PASS [   0.017s] (163/394) kiana-session subagent::canonical_tool::tests::tool_selection_parses_star_and_lists
        PASS [   0.016s] (164/394) kiana-session subagent::canonical_tool::tests::wildcard_matcher_handles_multiple_stars
        PASS [   0.015s] (165/394) kiana-session subagent::isolation::overlay_path_tests::rejects_option_delimiters_in_each_mount_path
        PASS [   0.017s] (166/394) kiana-session subagent::isolation::tests::adopt_workspace_loads_a_valid_record_for_a_nested_workspace
        PASS [   0.016s] (167/394) kiana-session subagent::isolation::tests::adopt_workspace_refuses_a_record_owned_by_another_live_process
        PASS [   0.074s] (168/394) kiana-session subagent::isolation::tests::baseline_captures_staged_unstaged_and_untracked
        PASS [   0.020s] (169/394) kiana-session subagent::isolation::tests::claim_workspace_ownership_refreshes_the_record_pid
        PASS [   0.098s] (170/394) kiana-session subagent::isolation::tests::baseline_skipped_untracked_paths_cannot_be_deltaed
        PASS [   0.109s] (171/394) kiana-session subagent::isolation::tests::baseline_and_delta_ignore_repository_diff_configuration
        PASS [   0.112s] (172/394) kiana-session subagent::isolation::tests::apply_delta_rejects_a_subdirectory_root
        PASS [   0.021s] (173/394) kiana-session subagent::isolation::tests::cleanup_rejects_an_ownership_record_pointing_at_the_state_dir_itself
        PASS [   0.016s] (174/394) kiana-session subagent::isolation::tests::copy_tree_excludes_only_a_state_dir_inside_the_source
        PASS [   0.017s] (175/394) kiana-session subagent::isolation::tests::cow_clone_refuses_a_nested_linked_worktree_git_pointer
        PASS [   0.050s] (176/394) kiana-session subagent::isolation::tests::cow_clone_of_a_git_subdirectory_is_refused
        PASS [   0.023s] (177/394) kiana-session subagent::isolation::tests::cow_clone_rejects_a_state_dir_equal_to_the_workspace
        PASS [   0.058s] (178/394) kiana-session subagent::isolation::tests::cow_clone_refuses_a_linked_worktree_git_pointer
        PASS [   0.049s] (179/394) kiana-session subagent::isolation::tests::cow_clone_reports_explicit_refusal_on_unsupported_fs
        PASS [   0.049s] (180/394) kiana-session subagent::isolation::tests::create_workspace_rejects_a_symlinked_state_path
        PASS [   0.162s] (181/394) kiana-session subagent::isolation::tests::committed_and_gitignored_deliverables_count_as_workspace_changes
        PASS [   0.092s] (182/394) kiana-session subagent::isolation::tests::deleted_baseline_untracked_file_appears_as_deletion_patch
        PASS [   0.118s] (183/394) kiana-session subagent::isolation::tests::deleted_nested_repository_is_reported_instead_of_silently_dropped
        PASS [   0.100s] (184/394) kiana-session subagent::isolation::tests::delta_rejects_a_different_repository
        PASS [   0.119s] (185/394) kiana-session subagent::isolation::tests::delta_is_relative_to_a_dirty_baseline
        PASS [   0.108s] (186/394) kiana-session subagent::isolation::tests::delta_round_trips_byte_identically_through_git_apply
        PASS [   0.096s] (187/394) kiana-session subagent::isolation::tests::modified_baseline_untracked_file_appears_as_modification_patch
        PASS [   0.116s] (188/394) kiana-session subagent::isolation::tests::mode_only_untracked_change_is_captured_and_applied
        PASS [   0.330s] (189/394) kiana-session subagent::isolation::tests::delta_includes_untracked_symlinks_and_large_files
        PASS [   0.074s] (190/394) kiana-session subagent::isolation::tests::nested_repo_scan_does_not_follow_symlinks
        PASS [   0.015s] (191/394) kiana-session subagent::isolation::tests::overlay_creation_leaves_no_layout_when_it_is_refused
        PASS [   0.146s] (192/394) kiana-session subagent::isolation::tests::nested_repo_is_captured_and_delta_is_separate
        PASS [   0.100s] (193/394) kiana-session subagent::isolation::tests::new_nested_repository_is_reported_instead_of_being_dropped
        PASS [   0.019s] (194/394) kiana-session subagent::isolation::tests::ownership_record_id_must_match_its_file_name
        PASS [   0.021s] (195/394) kiana-session subagent::isolation::tests::ownership_records_reject_a_sibling_worktree_target
        PASS [   0.017s] (196/394) kiana-session subagent::isolation::tests::ownership_records_round_trip_and_reject_outside_paths
        PASS [   0.016s] (197/394) kiana-session subagent::isolation::tests::ownership_writes_reject_symlinked_directories_and_temp_files
        PASS [   0.017s] (198/394) kiana-session subagent::isolation::tests::path_traversal_isolation_id_is_rejected
        PASS [   0.076s] (199/394) kiana-session subagent::isolation::tests::non_utf8_untracked_paths_fail_closed_instead_of_being_dropped
        PASS [   0.019s] (200/394) kiana-session subagent::isolation::tests::retain_keeps_the_pid_claimed_by_the_current_process
        PASS [   0.024s] (201/394) kiana-session subagent::isolation::tests::reflink_copy_preserves_nested_layout_and_read_only_directories
        PASS [   0.022s] (202/394) kiana-session subagent::isolation::tests::shared_backend_ownership_records_are_never_trusted
        PASS [   0.022s] (203/394) kiana-session subagent::isolation::tests::shared_mode_does_not_create_a_record
        PASS [   0.024s] (204/394) kiana-session subagent::isolation::tests::sweep_cleans_reflink_workspace_and_removes_record
        PASS [   0.021s] (205/394) kiana-session subagent::isolation::tests::sweep_does_not_follow_a_symlinked_ownership_directory
        PASS [   0.017s] (206/394) kiana-session subagent::isolation::tests::sweep_keeps_the_record_when_cleanup_fails
        PASS [   0.020s] (207/394) kiana-session subagent::isolation::tests::sweep_does_not_follow_symlinked_state_ancestors
        PASS [   0.015s] (208/394) kiana-session subagent::isolation::tests::sweep_quarantines_corrupt_records
        PASS [   0.019s] (209/394) kiana-session subagent::isolation::tests::sweep_keeps_workspaces_referenced_by_recoverable_work
        PASS [   0.017s] (210/394) kiana-session subagent::isolation::tests::sweep_quarantines_records_with_tampered_cleanup_targets
        PASS [   0.017s] (211/394) kiana-session subagent::isolation::tests::sweep_quarantines_symlinked_and_oversized_ownership_records
        PASS [   0.019s] (212/394) kiana-session subagent::isolation::tests::sweep_rejects_overlay_records_that_are_not_the_expected_layout
        PASS [   0.016s] (213/394) kiana-session subagent::isolation::tests::sweep_skips_records_owned_by_a_live_process
        PASS [   0.020s] (214/394) kiana-session subagent::isolation::tests::sweep_skips_records_owned_by_this_process
        PASS [   0.017s] (215/394) kiana-session subagent::isolation::tests::workspace_ownership_candidates_recognize_every_isolation_layout
        PASS [   0.021s] (216/394) kiana-session subagent::isolation::tests::workspace_cleanup_failure_keeps_the_ownership_record
        PASS [   0.094s] (217/394) kiana-session subagent::isolation::tests::workspace_changes_are_detected_and_retained_records_survive_sweep
        PASS [   0.072s] (218/394) kiana-session subagent::isolation::tests::worktree_is_created_and_cleaned_up
        PASS [   0.086s] (219/394) kiana-session subagent::isolation::tests::worktree_from_subdirectory_keeps_relative_cwd
        PASS [   0.018s] (220/394) kiana-session subagent::isolation::tests::worktree_outside_git_is_rejected_explicitly
        PASS [   0.094s] (221/394) kiana-session subagent::isolation::tests::worktree_creation_rolls_back_when_the_mapped_subdirectory_cannot_be_created
        PASS [   0.017s] (222/394) kiana-session subagent::nested_scope::tests::disallowed_tools_never_reach_their_executor
        PASS [   0.018s] (223/394) kiana-session subagent::nested_scope::tests::an_inactive_run_rejects_captured_delayed_calls
        PASS [   0.021s] (224/394) kiana-session subagent::nested_scope::tests::allowed_tools_run_in_the_scope_cwd
        PASS [   0.017s] (225/394) kiana-session subagent::permissions::tests::child_cannot_gain_workspace_from_a_non_workspace_parent
        PASS [   0.025s] (226/394) kiana-session subagent::permissions::tests::child_can_narrow_permission_mode
        PASS [   0.027s] (227/394) kiana-session subagent::nested_scope::tests::nested_apply_patch_checks_the_target_even_with_forged_permission_paths
        PASS [   0.016s] (228/394) kiana-session subagent::permissions::tests::child_cannot_widen_permission_mode
        PASS [   0.016s] (229/394) kiana-session subagent::permissions::tests::headless_ask_becomes_deny
        PASS [   0.019s] (230/394) kiana-session subagent::permissions::tests::deny_list_is_checked_before_engine_rules
        PASS [   0.017s] (231/394) kiana-session subagent::permissions::tests::interactive_ask_is_returned_to_caller
        PASS [   0.087s] (232/394) kiana-session subagent::isolation::tests::worktree_registration_is_rolled_back_when_git_worktree_add_fails
        PASS [   0.016s] (233/394) kiana-session subagent::permissions::tests::missing_parent_permission_layer_still_enforces_tool_set
        PASS [   0.019s] (234/394) kiana-session subagent::permissions::tests::mcp_annotations_still_force_confirmation_inside_a_subagent
        PASS [   0.017s] (235/394) kiana-session subagent::permissions::tests::tool_set_is_enforced_before_engine_rules
        PASS [   0.014s] (236/394) kiana-session subagent::permissions::tests::workspace_parent_only_narrows_to_read_only
        PASS [   0.016s] (237/394) kiana-session subagent::result::tests::oversized_tool_outputs_keep_only_the_digest
        PASS [   0.015s] (238/394) kiana-session subagent::result::tests::receipts_are_ordered_and_hash_arguments_and_output
        PASS [   0.016s] (239/394) kiana-session subagent::result::tests::sha256_matches_known_vectors
        PASS [   0.018s] (240/394) kiana-session subagent::result::tests::terminal_race_has_exactly_one_winner
        PASS [   0.016s] (241/394) kiana-session subagent::result::tests::unfinished_receipts_are_finalized_once
        PASS [   0.018s] (242/394) kiana-session subagent::result::tests::terminal_serializes_with_snake_case_contract
        PASS [   0.021s] (243/394) kiana-session subagent::result::tests::usage_accumulates_from_incremental_chunks
        PASS [   0.019s] (244/394) kiana-session subagent::result::tests::usage_preserves_provider_totals_across_turns
        PASS [   0.016s] (245/394) kiana-session subagent::result::tests::usage_snapshot_merge_preserves_provider_extra
        PASS [   0.020s] (246/394) kiana-session subagent::runtime::tests::a_custom_tool_shadowing_bash_is_not_shell_evidence
        PASS [   0.022s] (247/394) kiana-session subagent::runtime::tests::budget_exhaustion_sets_token_capped_terminal_once
        PASS [   0.022s] (248/394) kiana-session subagent::runtime::tests::direct_dispatch_of_denied_tool_fails
        PASS [   0.026s] (249/394) kiana-session subagent::runtime::tests::allowed_tool_executes_and_records_receipt
        PASS [   0.016s] (250/394) kiana-session subagent::runtime::tests::effective_pool_is_parent_intersect_requested
        PASS [   0.016s] (251/394) kiana-session subagent::runtime::tests::finalize_pending_receipts_records_an_in_flight_call_once
        PASS [   0.017s] (252/394) kiana-session subagent::runtime::tests::headless_ask_becomes_deny
        PASS [   0.016s] (253/394) kiana-session subagent::runtime::tests::max_turns_sets_turn_capped_terminal_once
        PASS [   0.019s] (254/394) kiana-session subagent::runtime::tests::prompt_cache_sharing_is_off_by_default_and_requires_capability
        PASS [   0.071s] (255/394) kiana-session subagent::runtime::tests::dropping_an_isolated_runtime_cleans_the_worktree
        PASS [   0.038s] (256/394) kiana-session subagent::runtime::tests::resume_ignores_a_recorded_cwd_outside_the_parent_workspace
        PASS [   0.082s] (257/394) kiana-session subagent::runtime::tests::resume_adopts_the_recorded_isolated_workspace
        PASS [   0.038s] (258/394) kiana-session subagent::runtime::tests::resume_rejects_a_different_agent
        PASS [   0.091s] (259/394) kiana-session subagent::runtime::tests::resume_maps_permission_roots_to_the_recorded_isolated_workspace
        PASS [   0.029s] (260/394) kiana-session subagent::runtime::tests::resume_restores_the_recorded_working_directory
        PASS [   0.079s] (261/394) kiana-session subagent::runtime::tests::resume_refuses_a_workspace_owned_by_another_live_process
        PASS [   0.036s] (262/394) kiana-session subagent::runtime::tests::resume_reuses_transcript_without_duplicating_messages
        PASS [   0.026s] (263/394) kiana-session subagent::runtime::tests::shared_mode_preserves_parent_workspace_roots
        PASS [   0.029s] (264/394) kiana-session subagent::runtime::tests::shell_command_prefix_is_checked_but_applied_once
        PASS [   0.018s] (265/394) kiana-session subagent::runtime::tests::staged_definitions_are_rejected_by_the_exported_runtime_api
        PASS [   0.019s] (266/394) kiana-session subagent::runtime::tests::subagent_apply_patch_uses_real_targets_instead_of_supplied_permission_paths
        PASS [   0.020s] (267/394) kiana-session subagent::runtime::tests::yield_tool_is_built_only_when_contract_is_present
        PASS [   0.072s] (268/394) kiana-session subagent::runtime::tests::retain_isolation_reports_a_record_write_failure_but_keeps_the_workspace
        PASS [   0.023s] (269/394) kiana-session subagent::stages::tests::artifact_schemas_accept_and_reject_the_expected_shapes
        PASS [   0.017s] (270/394) kiana-session subagent::stages::tests::collect_reports_missing_and_invalid_artifacts
        PASS [   0.015s] (271/394) kiana-session subagent::stages::tests::only_implicit_review_stages_default_to_the_read_only_reviewer
        PASS [   0.019s] (272/394) kiana-session subagent::stages::tests::persist_review_rejects_symlinked_state_directories
        PASS [   0.077s] (273/394) kiana-session subagent::runtime::tests::shell_execution_record_supports_tests_passed_acceptance
        PASS [   0.014s] (274/394) kiana-session subagent::stages::tests::review_gate_accumulates_severities_and_blocks_only_on_errors
        PASS [   0.021s] (275/394) kiana-session subagent::stages::tests::review_round_trip_rejects_missing_invalid_and_stale_files
        PASS [   0.014s] (276/394) kiana-session subagent::stages::tests::session_keys_are_hashed_and_bounded
        PASS [   0.016s] (277/394) kiana-session subagent::stages::tests::reviews_from_two_stages_do_not_overwrite_each_other
        PASS [   0.014s] (278/394) kiana-session subagent::stages::tests::stage_prompt_lists_inputs_deterministically
        PASS [   0.014s] (279/394) kiana-session subagent::stages::tests::write_temporary_does_not_follow_a_symlink
        PASS [   0.015s] (280/394) kiana-session subagent::stages::tests::stage_prompt_renders_the_produced_artifact_schemas
        PASS [   0.015s] (281/394) kiana-session subagent::tool_pool::tests::dispatch_rechecks_allow_set
        PASS [   0.016s] (282/394) kiana-session subagent::stages::tests::yield_contract_requires_every_produced_artifact
        PASS [   0.016s] (283/394) kiana-session subagent::tool_pool::tests::dispatch_rechecks_denylist_even_if_pool_contains_the_tool
        PASS [   0.016s] (284/394) kiana-session subagent::tool_pool::tests::schemas_only_contain_allowed_tools
        PASS [   0.016s] (285/394) kiana-session subagent::transcript::tests::in_memory_transcript_records_parent_and_sidechain_link
        PASS [   0.017s] (286/394) kiana-session subagent::transcript::tests::duplicate_tail_messages_are_skipped
        PASS [   0.016s] (287/394) kiana-session subagent::transcript::tests::parent_spawn_record_is_readable
        PASS [   0.028s] (288/394) kiana-session subagent::transcript::tests::incremental_count_matches_the_projection_over_many_appends
        PASS [   0.031s] (289/394) kiana-session subagent::transcript::tests::resume_without_link_entry_fails
        PASS [   0.019s] (290/394) kiana-session subagent::transcript::tests::seed_initial_prompt_only_fires_once
        PASS [   0.014s] (291/394) kiana-session subagent::work::tests::event_wire_has_stable_envelope
        PASS [   0.041s] (292/394) kiana-session subagent::transcript::tests::resume_reuses_transcript_without_duplicating_messages
        PASS [   0.014s] (293/394) kiana-session subagent::work::tests::legacy_work_evidence_without_raw_references_still_decodes
        PASS [   0.015s] (294/394) kiana-session subagent::work::tests::interrupted_result_is_failed_with_stop_reason
        PASS [   0.015s] (295/394) kiana-session subagent::work::tests::legacy_work_result_without_review_gate_still_decodes
        PASS [   0.015s] (296/394) kiana-session subagent::work::tests::memory_store_allocation_skips_explicit_work_ids
        PASS [   0.015s] (297/394) kiana-session subagent::work::tests::memory_store_anchor_is_scoped_to_its_session_and_can_be_released
        PASS [   0.025s] (298/394) kiana-session subagent::work::tests::memory_store_advances_updated_at_on_transitions
        PASS [   0.014s] (299/394) kiana-session subagent::work::tests::memory_store_lists_records_in_durable_order
        PASS [   0.015s] (300/394) kiana-session subagent::work::tests::memory_store_persists_request_and_result
        PASS [   0.015s] (301/394) kiana-session subagent::work::tests::memory_store_rejects_invalid_begin_records
        PASS [   0.016s] (302/394) kiana-session subagent::work::tests::memory_store_rejects_the_unrepresentable_next_id
        PASS [   0.015s] (303/394) kiana-session subagent::work::tests::memory_store_release_is_refused_while_a_successor_claims_the_record
        PASS [   0.017s] (304/394) kiana-session subagent::work::tests::memory_store_scopes_records_and_counters_by_session
        PASS [   0.017s] (305/394) kiana-session subagent::work::tests::memory_store_uses_the_injected_clock
        PASS [   0.016s] (306/394) kiana-session subagent::work::tests::request_wire_uses_camel_case_and_omits_none
        PASS [   0.016s] (307/394) kiana-session subagent::work::tests::profile_hash_tracks_behavior_but_not_source_paths
        PASS [   0.015s] (308/394) kiana-session subagent::work::tests::require_passed_leaves_non_success_terminals_untouched
        PASS [   0.019s] (309/394) kiana-session subagent::work::tests::require_passed_failure_turns_the_work_terminal_into_failure
        PASS [   0.015s] (310/394) kiana-session subagent::work::tests::terminal_failure_fields_use_camel_case
        PASS [   0.017s] (311/394) kiana-session subagent::work::tests::skipped_result_has_no_run_id
        PASS [   0.015s] (312/394) kiana-session subagent::work::tests::work_id_is_a_bare_number
        PASS [   0.017s] (313/394) kiana-session subagent::work::tests::validation_accepts_interactive_and_rejects_empty_require_passed
        PASS [   0.024s] (314/394) kiana-session subagent::work::tests::terminal_is_a_tagged_union
        PASS [   0.022s] (315/394) kiana-session subagent::work::tests::terminal_mapping_covers_all_subagent_states
        PASS [   0.017s] (316/394) kiana-session subagent::work::tests::work_isolation_keeps_the_retain_error
        PASS [   0.017s] (317/394) kiana-session subagent::work_graph::tests::encoding_writes_identity_as_decimal_strings
        PASS [   0.014s] (318/394) kiana-session subagent::work_graph::tests::only_a_resumable_interrupted_tip_is_runnable_after_terminal
        PASS [   0.015s] (319/394) kiana-session subagent::work_graph::tests::lineage_edges_and_roots_follow_resumed_from
        PASS [   0.079s] (320/394) kiana-session subagent::work_store::tests::a_resume_anchor_can_only_have_one_successor
        PASS [   0.083s] (321/394) kiana-session subagent::work_store::tests::attach_session_is_durable_and_recoverable
        PASS [   0.094s] (322/394) kiana-session subagent::work_graph::tests::store_view_rebuilds_from_the_authoritative_ledger
        PASS [   0.036s] (323/394) kiana-session subagent::work_store::tests::begin_fails_closed_when_the_records_map_is_missing
        PASS [   0.017s] (324/394) kiana-session subagent::work_store::tests::duplicate_live_guards_share_one_registration
        PASS [   0.063s] (325/394) kiana-session subagent::work_store::tests::begin_is_idempotent_and_finish_is_a_cas
        PASS [   0.151s] (326/394) kiana-session subagent::work_store::tests::a_resume_claim_cannot_be_released_while_a_successor_claims_the_record
        PASS [   0.106s] (327/394) kiana-session subagent::work_store::tests::create_work_supports_multiple_runs_with_a_stable_work_id
        PASS [   0.064s] (328/394) kiana-session subagent::work_store::tests::finish_accepts_a_result_without_a_run_id
        PASS [   0.064s] (329/394) kiana-session subagent::work_store::tests::finish_without_a_running_record_reports_missing_or_not_applied
        PASS [   0.014s] (330/394) kiana-session subagent::work_store::tests::invalid_resumed_from_fails_closed
        PASS [   0.098s] (331/394) kiana-session subagent::work_store::tests::explicit_work_ids_advance_the_allocation_counter
        PASS [   0.059s] (332/394) kiana-session subagent::work_store::tests::large_u64_fields_survive_the_durable_round_trip
        PASS [   0.057s] (333/394) kiana-session subagent::work_store::tests::large_work_ids_survive_the_durable_round_trip
        PASS [   0.064s] (334/394) kiana-session subagent::work_store::tests::list_all_sessions_sees_every_ledger
        PASS [   0.109s] (335/394) kiana-session subagent::work_store::tests::fork_copy_allocates_a_new_uid_and_keeps_runs
        PASS [   0.016s] (336/394) kiana-session subagent::work_store::tests::live_guard_marks_work_as_live
        PASS [   0.049s] (337/394) kiana-session subagent::work_store::tests::list_and_load_fail_closed_on_a_missing_records_field
        PASS [   0.045s] (338/394) kiana-session subagent::work_store::tests::list_fails_closed_on_a_corrupt_record
        PASS [   0.015s] (339/394) kiana-session subagent::work_store::tests::next_work_id_accepts_numeric_and_string_forms
        PASS [   0.018s] (340/394) kiana-session subagent::work_store::tests::next_work_id_fails_closed_instead_of_reusing_record_ids
        PASS [   0.017s] (341/394) kiana-session subagent::work_store::tests::non_owner_cannot_append_runs
        PASS [   0.015s] (342/394) kiana-session subagent::work_store::tests::records_mut_rejects_a_missing_records_field
        PASS [   0.023s] (343/394) kiana-session subagent::work_store::tests::records_mut_rejects_a_non_object_records_field
        PASS [   0.097s] (344/394) kiana-session subagent::work_store::tests::list_for_session_returns_all_records_sorted_and_scoped
        PASS [   0.081s] (345/394) kiana-session subagent::work_store::tests::non_finite_cost_cannot_corrupt_the_ledger
        PASS [   0.049s] (346/394) kiana-session subagent::work_store::tests::v1_records_are_readable_and_migrate_on_the_next_write
        PASS [   0.091s] (347/394) kiana-session subagent::work_store::tests::releasing_a_resume_claim_allows_a_retry
        PASS [   0.039s] (348/394) kiana-session subagent::work_store::tests::work_commits_emit_orchestration_spans
        PASS [   0.036s] (349/394) kiana-session subagent::work_store::tests::work_id_counter_is_stored_as_a_string
        PASS [   0.020s] (350/394) kiana-session subagent::work_store::tests::work_state_fields_use_camel_case
        PASS [   0.081s] (351/394) kiana-session subagent::work_store::tests::v2_work_id_uid_and_runs_survive_reopen
        PASS [   0.018s] (352/394) kiana-session subagent::yield_tool::tests::additional_properties_false_rejects_undeclared_labels
        PASS [   0.016s] (353/394) kiana-session subagent::yield_tool::tests::all_of_required_properties_make_incremental_submissions_incomplete
        PASS [   0.017s] (354/394) kiana-session subagent::yield_tool::tests::arrays_append_and_scalars_replace
        PASS [   0.025s] (355/394) kiana-session subagent::yield_tool::tests::attempts_exhausted_tracks_strict_validation_failures
        PASS [   0.078s] (356/394) kiana-session subagent::work_store::tests::work_ids_are_allocated_durably_and_survive_reopen
        PASS [   0.023s] (357/394) kiana-session subagent::yield_tool::tests::combinator_root_schemas_keep_a_single_label_wrapped
        PASS [   0.016s] (358/394) kiana-session subagent::yield_tool::tests::combinator_roots_skip_whole_schema_validation_until_finish
        PASS [   0.018s] (359/394) kiana-session subagent::yield_tool::tests::failed_submission_does_not_mutate_assembler_state
        PASS [   0.018s] (360/394) kiana-session subagent::yield_tool::tests::finish_rejects_an_incomplete_assembly
        PASS [   0.020s] (361/394) kiana-session subagent::yield_tool::tests::invalid_incremental_values_are_not_committed_before_the_contract_is_complete
        PASS [   0.017s] (362/394) kiana-session subagent::yield_tool::tests::label_schema_named_like_the_envelope_still_accepts_envelopes
        PASS [   0.020s] (363/394) kiana-session subagent::yield_tool::tests::label_form_is_supported
        PASS [   0.100s] (364/394) kiana-session subagent::work_store::tests::work_state_transitions_are_owner_checked_and_close_rejects_running
        PASS [   0.017s] (365/394) kiana-session subagent::yield_tool::tests::malformed_and_unknown_label_submissions_consume_retries
        PASS [   0.017s] (366/394) kiana-session subagent::yield_tool::tests::malformed_payloads_error
        PASS [   0.017s] (367/394) kiana-session subagent::yield_tool::tests::output_projection_matches_finish_for_a_single_result_label
        PASS [   0.022s] (368/394) kiana-session subagent::yield_tool::tests::object_contract_keeps_a_single_result_label_wrapped
        PASS [   0.025s] (369/394) kiana-session subagent::yield_tool::tests::permissive_mode_accepts_schema_errors_with_warnings
        PASS [   0.017s] (370/394) kiana-session subagent::yield_tool::tests::properties_keep_a_single_result_label_wrapped_without_type_object
        PASS [   0.018s] (371/394) kiana-session subagent::yield_tool::tests::property_schemas_validate_without_an_explicit_object_type
        PASS [   0.021s] (372/394) kiana-session subagent::yield_tool::tests::property_schemas_resolve_refs_against_the_output_root
        PASS [   0.021s] (373/394) kiana-session subagent::yield_tool::tests::schema_declared_label_field_is_output_not_envelope
        PASS [   0.020s] (374/394) kiana-session subagent::yield_tool::tests::schema_declared_labels_field_is_output_not_envelope
        PASS [   0.018s] (375/394) kiana-session subagent::yield_tool::tests::single_result_label_is_unwrapped
        PASS [   0.018s] (376/394) kiana-session subagent::yield_tool::tests::strict_mode_rejects_label_type_changes
        PASS [   0.019s] (377/394) kiana-session subagent::yield_tool::tests::strict_retries_are_finite_and_then_exhaust
        PASS [   0.021s] (378/394) kiana-session subagent::yield_tool::tests::strict_mode_rejects_missing_required_fields_at_finish
        PASS [   0.019s] (379/394) kiana-session subagent::yield_tool::tests::unknown_label_is_rejected_when_label_schemas_are_declared
        PASS [   0.019s] (380/394) kiana-session subagent::yield_tool::tests::trivial_object_contract_does_not_unwrap_a_single_result_label
        PASS [   0.021s] (381/394) kiana-session subagent::yield_tool::tests::yield_tool_text_uses_js_json_formatting
        PASS [   0.023s] (382/394) kiana-session subagent::yield_tool::tests::yield_tool_executes_incrementally_and_reports_errors
        FAIL [   0.026s] (383/394) kiana-session work_context::tests::delegate_created_works_do_not_require_focus
  stdout ───

    running 1 test
    test work_context::tests::delegate_created_works_do_not_require_focus ... FAILED

    failures:

    failures:
        work_context::tests::delegate_created_works_do_not_require_focus

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 393 filtered out; finished in 0.01s

  stderr ───

    thread 'work_context::tests::delegate_created_works_do_not_require_focus' (7756) panicked at crates/kiana-session/src/work_context.rs:1145:18:
    message: Io(Custom { kind: ReadOnlyFilesystem, error: "EROFS: read-only file system, open '/home/ctyun/.kiana/agent/sessions/--tmp--/.2026-12-02T06-00-12-412Z_01a23556-d37c-71f9-8223-9549ccc86b66.jsonl.lock'" })
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.028s] (384/394) kiana-session work_context::tests::clearing_the_focus_marker_and_corrupt_data_fail_closed
  stdout ───

    running 1 test
    test work_context::tests::clearing_the_focus_marker_and_corrupt_data_fail_closed ... FAILED

    failures:

    failures:
        work_context::tests::clearing_the_focus_marker_and_corrupt_data_fail_closed

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 393 filtered out; finished in 0.01s

  stderr ───

    thread 'work_context::tests::clearing_the_focus_marker_and_corrupt_data_fail_closed' (7755) panicked at crates/kiana-session/src/work_context.rs:1104:14:
    focus: Io(Custom { kind: ReadOnlyFilesystem, error: "EROFS: read-only file system, open '/home/ctyun/.kiana/agent/sessions/--tmp--/.2026-12-02T06-00-12-412Z_01a23556-d37c-7255-aed4-f2081614bc29.jsonl.lock'" })
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.030s] (385/394) kiana-session work_context::tests::legacy_opt_in_bypasses_focus_required
  stdout ───

    running 1 test
    test work_context::tests::legacy_opt_in_bypasses_focus_required ... FAILED

    failures:

    failures:
        work_context::tests::legacy_opt_in_bypasses_focus_required

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 393 filtered out; finished in 0.00s

  stderr ───

    thread 'work_context::tests::legacy_opt_in_bypasses_focus_required' (7762) panicked at crates/kiana-session/src/work_context.rs:1145:18:
    message: Io(Custom { kind: ReadOnlyFilesystem, error: "EROFS: read-only file system, open '/home/ctyun/.kiana/agent/sessions/--tmp--/.2026-12-02T06-00-12-433Z_01a23556-d391-7611-b6d2-fbec331431a7.jsonl.lock'" })
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.021s] (386/394) kiana-session work_context::tests::project_request_digest_is_stable_and_sensitive
        FAIL [   0.022s] (387/394) kiana-session work_context::tests::resolve_scope_applies_focus_and_excludes_other_work
  stdout ───

    running 1 test
    test work_context::tests::resolve_scope_applies_focus_and_excludes_other_work ... FAILED

    failures:

    failures:
        work_context::tests::resolve_scope_applies_focus_and_excludes_other_work

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 393 filtered out; finished in 0.00s

  stderr ───

    thread 'work_context::tests::resolve_scope_applies_focus_and_excludes_other_work' (7764) panicked at crates/kiana-session/src/work_context.rs:1145:18:
    message: Io(Custom { kind: ReadOnlyFilesystem, error: "EROFS: read-only file system, open '/home/ctyun/.kiana/agent/sessions/--tmp--/.2026-12-02T06-00-12-440Z_01a23556-d397-749a-b2ea-5cf4e7edb5c9.jsonl.lock'" })
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.041s] (388/394) kiana-session work_context::tests::focus_marker_round_trips_through_the_session_file
        FAIL [   0.019s] (389/394) kiana-session work_context::tests::resolve_scope_survives_a_marker_that_is_pruned_from_the_projection
  stdout ───

    running 1 test
    test work_context::tests::resolve_scope_survives_a_marker_that_is_pruned_from_the_projection ... FAILED

    failures:

    failures:
        work_context::tests::resolve_scope_survives_a_marker_that_is_pruned_from_the_projection

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 393 filtered out; finished in 0.00s

  stderr ───

    thread 'work_context::tests::resolve_scope_survives_a_marker_that_is_pruned_from_the_projection' (7769) panicked at crates/kiana-session/src/work_context.rs:1145:18:
    message: Io(Custom { kind: ReadOnlyFilesystem, error: "EROFS: read-only file system, open '/home/ctyun/.kiana/agent/sessions/--tmp--/.2026-12-02T06-00-12-456Z_01a23556-d3a8-72c8-86d1-6299ae01719d.jsonl.lock'" })
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.022s] (390/394) kiana-session work_context::tests::unavailable_scope_fails_closed_unless_explicitly_degraded
  stdout ───

    running 1 test
    test work_context::tests::unavailable_scope_fails_closed_unless_explicitly_degraded ... FAILED

    failures:

    failures:
        work_context::tests::unavailable_scope_fails_closed_unless_explicitly_degraded

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 393 filtered out; finished in 0.00s

  stderr ───

    thread 'work_context::tests::unavailable_scope_fails_closed_unless_explicitly_degraded' (7770) panicked at crates/kiana-session/src/work_context.rs:1141:22:
    focus: Io(Custom { kind: ReadOnlyFilesystem, error: "EROFS: read-only file system, open '/home/ctyun/.kiana/agent/sessions/--tmp--/.2026-12-02T06-00-12-459Z_01a23556-d3ab-77ab-87ce-575ae7b513a8.jsonl.lock'" })
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.022s] (391/394) kiana-session work_context::tests::wire_digest_matches_the_dispatch_shape_and_is_sensitive
        FAIL [   0.022s] (392/394) kiana-session work_context::tests::work_focus_required_when_a_user_work_exists_without_focus
  stdout ───

    running 1 test
    test work_context::tests::work_focus_required_when_a_user_work_exists_without_focus ... FAILED

    failures:

    failures:
        work_context::tests::work_focus_required_when_a_user_work_exists_without_focus

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 393 filtered out; finished in 0.00s

  stderr ───

    thread 'work_context::tests::work_focus_required_when_a_user_work_exists_without_focus' (7774) panicked at crates/kiana-session/src/work_context.rs:1145:18:
    message: Io(Custom { kind: ReadOnlyFilesystem, error: "EROFS: read-only file system, open '/home/ctyun/.kiana/agent/sessions/--tmp--/.2026-12-02T06-00-12-467Z_01a23556-d3b3-755b-b65a-f8ee31ccba0f.jsonl.lock'" })
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.016s] (393/394) kiana-session work_d0::observation::tests::work_d0_observation_archive_detects_tampered_blob
        PASS [   0.102s] (394/394) kiana-session work_ops::audit_private_key_tests::removes_multiline_pem_body_and_preserves_adjacent_text
────────────
     Summary [   4.556s] 394 tests run: 387 passed, 7 failed, 0 skipped
        FAIL [   0.026s] (383/394) kiana-session work_context::tests::delegate_created_works_do_not_require_focus
        FAIL [   0.028s] (384/394) kiana-session work_context::tests::clearing_the_focus_marker_and_corrupt_data_fail_closed
        FAIL [   0.030s] (385/394) kiana-session work_context::tests::legacy_opt_in_bypasses_focus_required
        FAIL [   0.022s] (387/394) kiana-session work_context::tests::resolve_scope_applies_focus_and_excludes_other_work
        FAIL [   0.019s] (389/394) kiana-session work_context::tests::resolve_scope_survives_a_marker_that_is_pruned_from_the_projection
        FAIL [   0.022s] (390/394) kiana-session work_context::tests::unavailable_scope_fails_closed_unless_explicitly_degraded
        FAIL [   0.022s] (392/394) kiana-session work_context::tests::work_focus_required_when_a_user_work_exists_without_focus
error: test run failed
````

</details>

### 7. `git status --short -- crates/kiana-session/`

退出码 `0`。

<details>
<summary>原始输出</summary>

````text
 M crates/kiana-session/src/acceptance.rs
 M crates/kiana-session/src/agent_session/approval.rs
 M crates/kiana-session/src/agent_session/builtin_tools.rs
 M crates/kiana-session/src/agent_session/core_init.rs
 M crates/kiana-session/src/agent_session/core_model.rs
 M crates/kiana-session/src/agent_session/mod.rs
 M crates/kiana-session/src/agent_session/nested_host.rs
 M crates/kiana-session/src/agent_session/plan_artifacts.rs
 M crates/kiana-session/src/agent_session/startup_recovery.rs
 M crates/kiana-session/src/agent_session/subagent.rs
 M crates/kiana-session/src/agent_session_runtime.rs
 M crates/kiana-session/src/approval_broker.rs
 M crates/kiana-session/src/background/durable.rs
 M crates/kiana-session/src/integrations/git/process.rs
 M crates/kiana-session/src/integrations/git/status.rs
 M crates/kiana-session/src/integrations/worktree.rs
 M crates/kiana-session/src/lib.rs
 M crates/kiana-session/src/memory_wiring.rs
 M crates/kiana-session/src/subagent/isolation.rs
 M crates/kiana-session/src/subagent/result.rs
 M crates/kiana-session/src/subagent/runner.rs
 M crates/kiana-session/src/subagent/runtime.rs
 M crates/kiana-session/src/subagent/work.rs
 M crates/kiana-session/src/subagent/work_store.rs
 M crates/kiana-session/src/work_context.rs
 M crates/kiana-session/src/work_d0/ledger.rs
 M crates/kiana-session/src/work_d0/migration.rs
 M crates/kiana-session/src/work_ops.rs
 M crates/kiana-session/tests/agent_session_runtime.rs
 M crates/kiana-session/tests/agent_session_tool_orchestration.rs
 M crates/kiana-session/tests/memory_compat.rs
 M crates/kiana-session/tests/verify_gate.rs
 M crates/kiana-session/tests/verify_work.rs
 M crates/kiana-session/tests/work_context_projection.rs
 M crates/kiana-session/tests/work_ops_and_worktree.rs
 M crates/kiana-session/tests/wp20_review_commands_worktree.rs
?? crates/kiana-session/src/work_pm_v2/
?? crates/kiana-session/tests/pm_v2_m0_hardening.rs
?? crates/kiana-session/tests/pm_v2_m1_workbench.rs
````

</details>

### 8. 库单测隔离重跑

重跑保持相同编译环境和 nextest 命令，仅将项目支持的会话根目录配置指向可写临时目录。本次实际目录为 `/tmp/kiana-w3s1-agent.HrBju6`。

```bash
export KIANA_CODING_AGENT_DIR="$(mktemp -d /tmp/kiana-w3s1-agent.XXXXXX)"
cargo nextest run -p kiana-session --lib --test-threads 4
```

退出码 `0`。

<details>
<summary>原始输出</summary>

````text
    Finished `test` profile [unoptimized] target(s) in 0.54s
────────────
 Nextest run ID faf444e8-b3aa-496d-b39f-13e61663e9d8 with nextest profile: default
    Starting 394 tests across 1 binary
        PASS [   0.015s] (  1/394) kiana-session agent_definition::frontmatter::tests::an_unclosed_quote_at_a_token_start_stays_plain_text
        PASS [   0.015s] (  2/394) kiana-session acceptance::tests::report_records_the_resolved_workdir
        PASS [   0.016s] (  3/394) kiana-session agent_definition::frontmatter::tests::apostrophes_in_plain_scalars_do_not_open_quotes
        PASS [   0.016s] (  4/394) kiana-session acceptance::tests::legacy_report_without_workdir_decodes
        PASS [   0.016s] (  5/394) kiana-session agent_definition::frontmatter::tests::escaped_quotes_inside_scalars_do_not_end_the_string
        PASS [   0.016s] (  6/394) kiana-session agent_definition::frontmatter::tests::duplicate_inline_map_keys_are_rejected
        PASS [   0.016s] (  7/394) kiana-session agent_definition::frontmatter::tests::duplicate_keys_and_missing_delimiters_error
        PASS [   0.018s] (  8/394) kiana-session agent_definition::frontmatter::tests::deeply_nested_inline_values_are_rejected_without_overflowing_the_stack
        PASS [   0.015s] (  9/394) kiana-session agent_definition::frontmatter::tests::indentationless_sequences_inside_items_are_rejected_not_silently_truncated
        PASS [   0.016s] ( 10/394) kiana-session agent_definition::frontmatter::tests::parses_inline_and_block_lists
        PASS [   0.014s] ( 11/394) kiana-session agent_definition::frontmatter::tests::parses_nested_maps_for_hooks_and_mcp_servers
        PASS [   0.016s] ( 12/394) kiana-session agent_definition::frontmatter::tests::parses_flat_fields_and_body
        PASS [   0.015s] ( 13/394) kiana-session agent_definition::frontmatter::tests::unsupported_yaml_features_are_rejected
        PASS [   0.016s] ( 14/394) kiana-session agent_definition::frontmatter::tests::quotes_and_comments_are_handled
        PASS [   0.019s] ( 15/394) kiana-session agent_definition::frontmatter::tests::tabs_inside_scalar_values_are_preserved
        PASS [   0.019s] ( 16/394) kiana-session agent_definition::frontmatter::tests::unsupported_yaml_features_error_instead_of_guessing
        PASS [   0.016s] ( 17/394) kiana-session agent_definition::tests::builtins_exist
        PASS [   0.017s] ( 18/394) kiana-session agent_definition::tests::default_roots_include_project_agents_only_when_trusted
        PASS [   0.015s] ( 19/394) kiana-session agent_definition::tests::disallowed_star_denies_every_tool
        PASS [   0.017s] ( 20/394) kiana-session agent_definition::tests::disallowed_string_list_keeps_a_star_alongside_other_patterns
        PASS [   0.015s] ( 21/394) kiana-session agent_definition::tests::invalid_typed_fields_are_reported
        PASS [   0.017s] ( 22/394) kiana-session agent_definition::tests::flag_json_overrides_everything_and_bad_entries_do_not_abort
        PASS [   0.019s] ( 23/394) kiana-session agent_definition::tests::name_defaults_to_file_stem
        PASS [   0.022s] ( 24/394) kiana-session agent_definition::tests::load_continues_after_one_bad_file
        PASS [   0.017s] ( 25/394) kiana-session agent_definition::tests::null_stages_means_no_stages
        PASS [   0.019s] ( 26/394) kiana-session agent_definition::tests::parses_all_documented_fields
        PASS [   0.019s] ( 27/394) kiana-session agent_definition::tests::parses_stages_from_json_definitions
        PASS [   0.025s] ( 28/394) kiana-session agent_definition::tests::parses_declared_stages
        PASS [   0.018s] ( 29/394) kiana-session agent_definition::tests::profile_facets_are_parsed_and_version_gated
        PASS [   0.017s] ( 30/394) kiana-session agent_definition::tests::rejects_invalid_stage_declarations
        PASS [   0.017s] ( 31/394) kiana-session agent_definition::tests::tool_selection_intersects_with_definition_denylist
        PASS [   0.022s] ( 32/394) kiana-session agent_definition::tests::source_precedence_is_fixed
        PASS [   0.018s] ( 33/394) kiana-session agent_definition::tests::unknown_field_is_an_error
        PASS [   0.456s] ( 34/394) kiana-session agent_session::builtin_tools::tests::shell_definitions_use_session_timeout_settings
        PASS [   0.492s] ( 35/394) kiana-session agent_session::builtin_tools::tests::bash_snapshot_survives_builtin_tool_rebuild
        PASS [   0.482s] ( 36/394) kiana-session agent_session::builtin_tools::tests::session_permissions_filter_builtin_discovery_candidates
        PASS [   0.482s] ( 37/394) kiana-session agent_session::extension_api::tests::reload_refreshes_memory_without_a_runner
        PASS [   0.161s] ( 38/394) kiana-session agent_session::sandbox_config::tests::default_sessions_match_legacy_resolution
        PASS [   0.015s] ( 39/394) kiana-session agent_session::setup::permission_tests::permission_execution_context_worker
        PASS [   0.023s] ( 40/394) kiana-session agent_session::setup::tests::session_layers_keep_explicit_overrides_with_no_config
        PASS [   0.197s] ( 41/394) kiana-session agent_session::setup::permission_tests::permission_execution_context_uses_the_workspace_sandbox_baseline
        PASS [   0.017s] ( 42/394) kiana-session agent_session::tests::a_failed_release_after_finish_is_repaired_by_recovery
        PASS [   0.015s] ( 43/394) kiana-session agent_session::tests::equal_stage_and_work_deadlines_are_owned_by_the_work_timer
        PASS [   0.016s] ( 44/394) kiana-session agent_session::tests::finish_without_writing_a_terminal_is_reported_as_a_store_error
        PASS [   0.017s] ( 45/394) kiana-session agent_session::tests::fingerprint_is_stable_across_resolutions
        PASS [   0.016s] ( 46/394) kiana-session agent_session::tests::message_update_serializes_in_ts_key_order
        PASS [   0.020s] ( 47/394) kiana-session agent_session::tests::normalize_prompt_snippet_uses_js_whitespace_class
        PASS [   0.016s] ( 48/394) kiana-session agent_session::tests::permission_card_request_marks_dangerous_commands
        PASS [   0.022s] ( 49/394) kiana-session agent_session::tests::output_language_prefers_settings_over_env_default
        PASS [   0.017s] ( 50/394) kiana-session agent_session::tests::precheck_counts_only_undeclared_tool_deltas
        PASS [   0.357s] ( 51/394) kiana-session agent_session::request::tests::request_without_a_model_keeps_queued_hook_context
        PASS [   0.015s] ( 52/394) kiana-session agent_session::tests::request_policy_rejects_vision_for_a_text_model
        PASS [   0.016s] ( 53/394) kiana-session agent_session::tests::request_policy_writes_budget_and_cache_breakpoints
        PASS [   0.433s] ( 54/394) kiana-session agent_session::session_queue::tests::drains_tracked_queue_content_with_attachments
        PASS [   0.015s] ( 55/394) kiana-session agent_session::tests::stage_deadline_never_overrides_completed_or_work_cancellation
        PASS [   0.015s] ( 56/394) kiana-session agent_session::tests::staged_stage_budget_shares_the_work_level_limit
        PASS [   0.016s] ( 57/394) kiana-session agent_session::tests::sweep_keep_set_includes_resumable_interrupted_records
        PASS [   0.016s] ( 58/394) kiana-session agent_session::tests::sweep_keep_set_is_bounded_after_a_successor_exists
        PASS [   0.019s] ( 59/394) kiana-session agent_session::tests::sweep_keep_set_keeps_the_current_workspace_owner_pid
        PASS [   0.247s] ( 60/394) kiana-session agent_session::tests::provider_status_participates_in_retry_decisions
        PASS [   0.020s] ( 61/394) kiana-session agent_session::tests::sweep_keep_set_scopes_anchors_to_the_parent_session
        PASS [   0.016s] ( 62/394) kiana-session agent_session::tests::sweep_state_dirs_include_a_declared_custom_state_dir_without_a_header
        PASS [   0.016s] ( 63/394) kiana-session agent_session::tests::sweep_state_dirs_include_the_default_state_dir_of_a_declared_workdir
        PASS [   0.013s] ( 64/394) kiana-session agent_session::tests::work_store_errors_are_not_dropped_from_failures
        PASS [   0.014s] ( 65/394) kiana-session agent_session::tests::timeout_does_not_override_parent_cancellation
        PASS [   0.016s] ( 66/394) kiana-session approval_broker::tests::fold_keeps_the_first_request_and_first_decision
        PASS [   0.017s] ( 67/394) kiana-session approval_broker::tests::args_digest_is_canonical_and_sensitive
        PASS [   0.018s] ( 68/394) kiana-session background::durable::tests::all_sessions_skips_a_store_held_by_a_flock_holder
        PASS [   0.021s] ( 69/394) kiana-session background::durable::tests::all_sessions_claims_unowned_directories_for_this_process
        PASS [   0.047s] ( 70/394) kiana-session background::durable::tests::load_after_a_restart_scan_reuses_the_records_parent_session
        PASS [   0.062s] ( 71/394) kiana-session background::durable::tests::notification_delivery_is_idempotent_by_task_and_terminal_seq
        PASS [   0.398s] ( 72/394) kiana-session agent_session::tests::provider_registration_error_throws_like_ts
        PASS [   0.014s] ( 73/394) kiana-session background::durable::tests::take_notifications_for_drains_only_the_requested_parent_session
        PASS [   0.068s] ( 74/394) kiana-session background::durable::tests::records_survive_a_new_journal_instance_and_finish_is_a_cas
        PASS [   0.038s] ( 75/394) kiana-session background::tool::execution_tests::cancellation_reaches_the_underlying_tool
        PASS [   0.017s] ( 76/394) kiana-session background::tool::execution_tests::nonzero_exit_uses_a_short_reason_and_keeps_output_in_the_file
        PASS [   0.015s] ( 77/394) kiana-session background::tool::tests::appends_only_the_new_tail_of_a_growing_snapshot
        PASS [   0.103s] ( 78/394) kiana-session background::durable::tests::unconsumed_deliveries_are_replayed_after_restart
        PASS [   0.017s] ( 79/394) kiana-session background::tool::tests::longest_overlap_is_exact
        PASS [   0.016s] ( 80/394) kiana-session background::tool::tests::overlapping_snapshots_respect_utf8_boundaries
        PASS [   0.143s] ( 81/394) kiana-session background::durable::tests::replay_is_scoped_to_the_requested_parent_session
        PASS [   0.015s] ( 82/394) kiana-session background::tool::tests::rewritten_snapshots_do_not_lose_output
        PASS [   0.015s] ( 83/394) kiana-session background::tool::tests::rolling_truncated_snapshots_append_only_new_output
        PASS [   0.020s] ( 84/394) kiana-session context_shadow::tests::duplicate_labels_pair_by_occurrence_order
        PASS [   0.016s] ( 85/394) kiana-session context_shadow::tests::encoding_uses_kiana_json
        PASS [   0.016s] ( 86/394) kiana-session context_shadow::tests::shadow_is_read_only_and_reports_differences
        PASS [   0.017s] ( 87/394) kiana-session continuity::tests::acceptance_records_are_runtime_stamped_and_evaluable
        PASS [   0.021s] ( 88/394) kiana-session continuity::tests::apply_patch_headers_are_all_extracted_for_the_agent_write_ledger
        PASS [   0.017s] ( 89/394) kiana-session continuity::tests::continuity_settings_enable_the_runtime_without_environment_variables
        PASS [   0.016s] ( 90/394) kiana-session continuity::tests::enabling_one_feature_does_not_create_other_components
        PASS [   0.015s] ( 91/394) kiana-session continuity::tests::env_lookup_allows_a_single_feature_without_the_master_switch
        PASS [   0.021s] ( 92/394) kiana-session continuity::tests::env_lookup_matrix_matches_the_feature_resolution_rules
        PASS [   0.017s] ( 93/394) kiana-session continuity::tests::every_feature_can_be_enabled_alone
        PASS [   0.015s] ( 94/394) kiana-session continuity::tests::explicit_settings_disable_is_distinguishable_from_absence
        PASS [   0.021s] ( 95/394) kiana-session continuity::tests::execution_claim_is_released_as_clean_shutdown_and_blocks_a_second_live_owner
        PASS [   0.085s] ( 96/394) kiana-session continuity::tests::background_manager_persists_records_in_the_durable_journal
        PASS [   0.016s] ( 97/394) kiana-session continuity::tests::feature_resolution_matrix_treats_the_master_switch_as_a_default
        PASS [   0.016s] ( 98/394) kiana-session continuity::tests::from_env_enables_one_feature_without_the_master_switch
        PASS [   0.017s] ( 99/394) kiana-session continuity::tests::options_are_all_on_by_default_and_directories_are_lazy
        PASS [   0.016s] (100/394) kiana-session continuity::tests::settings_allow_one_feature_without_the_master_switch
        PASS [   0.016s] (101/394) kiana-session continuity::tests::settings_disable_signal_matches_from_settings_for_all_shapes
        PASS [   0.016s] (102/394) kiana-session continuity::tests::settings_options_still_honor_environment_kill_switches
        PASS [   0.014s] (103/394) kiana-session continuity::tests::settings_without_enabled_still_default_to_all_features_on
        PASS [   0.593s] (104/394) kiana-session agent_session::tests::session_exposes_profile_metadata
        PASS [   0.014s] (105/394) kiana-session continuity::tests::work_store_is_created_only_when_work_is_enabled
        PASS [   0.014s] (106/394) kiana-session continuity::tests::written_paths_are_only_extracted_for_file_tools
        PASS [   0.018s] (107/394) kiana-session durable_store::tests::a_released_store_rejects_new_opens
        PASS [   0.033s] (108/394) kiana-session continuity::tests::shutdown_releases_durable_directory_leases
        PASS [   0.018s] (109/394) kiana-session durable_store::tests::all_sessions_metered_stops_after_release
        PASS [   0.020s] (110/394) kiana-session durable_store::tests::concurrent_slot_for_is_single_flight
        PASS [   0.016s] (111/394) kiana-session durable_store::tests::invalid_pids_are_not_interpreted_as_process_groups
        PASS [   0.018s] (112/394) kiana-session durable_store::tests::non_utf8_state_dirs_are_rejected_instead_of_lossily_opened
        PASS [   0.019s] (113/394) kiana-session durable_store::tests::same_process_stores_share_one_session_impl
        PASS [   0.016s] (114/394) kiana-session durable_store::tests::scan_session_directories_counts_unrepresentable_entries
        PASS [   0.021s] (115/394) kiana-session durable_store::tests::owner_marker_lives_as_long_as_any_slot_reference
        PASS [   0.024s] (116/394) kiana-session durable_store::tests::scan_skips_a_directory_that_cannot_be_opened
        PASS [   0.019s] (117/394) kiana-session durable_store::tests::scanning_does_not_pin_directories_for_the_process_lifetime
        PASS [   0.019s] (118/394) kiana-session durable_store::tests::slot_for_rejects_a_directory_held_by_a_flock_holder
        PASS [   0.021s] (119/394) kiana-session durable_store::tests::slot_for_reclaims_an_invalid_owner_pid
        PASS [   0.016s] (120/394) kiana-session integrations::git::status::porcelain_tests::retains_unstaged_status_column
        PASS [   0.017s] (121/394) kiana-session memory_config::tests::memory_explicit_options_win_over_settings
        PASS [   0.015s] (122/394) kiana-session memory_config::tests::memory_settings_precedence_and_mapping
        PASS [   0.015s] (123/394) kiana-session memory_config::tests::memory_settings_validation_fails_closed
        PASS [   0.110s] (124/394) kiana-session memory_wiring::tests::default_mode_ask_requires_an_approval_token_before_writing
        PASS [   0.163s] (125/394) kiana-session memory_wiring::tests::crashed_extraction_retries_without_duplicates
        PASS [   0.017s] (126/394) kiana-session memory_wiring::tests::disabled_options_do_not_create_a_store
        PASS [   0.071s] (127/394) kiana-session memory_wiring::tests::deny_rule_wins_over_auto_approve
        PASS [   0.196s] (128/394) kiana-session memory_wiring::tests::concurrent_extractions_claim_exactly_one_lease
        PASS [   0.068s] (129/394) kiana-session memory_wiring::tests::empty_index_is_not_injected_and_mid_session_writes_stay_frozen
        PASS [   0.092s] (130/394) kiana-session memory_wiring::tests::extraction_denied_when_auto_approve_disabled
        PASS [   0.136s] (131/394) kiana-session memory_wiring::tests::extraction_auto_approves_protected_project_paths
        PASS [   0.050s] (132/394) kiana-session memory_wiring::tests::extraction_skips_current_and_subagent_sessions
        PASS [   0.384s] (133/394) kiana-session memory_config::tests::memory_settings_diagnostics_are_exposed_by_the_session
        PASS [   0.156s] (134/394) kiana-session memory_wiring::tests::extraction_runs_from_persisted_sessions_and_is_idempotent
        PASS [   0.048s] (135/394) kiana-session memory_wiring::tests::missing_permission_engine_fails_closed
        PASS [   0.089s] (136/394) kiana-session memory_wiring::tests::memory_writes_fail_closed_without_engine
        PASS [   0.120s] (137/394) kiana-session memory_wiring::tests::memory_trust_gates_project_index_and_recall_but_preserves_user_scope
        PASS [   0.018s] (138/394) kiana-session memory_wiring::tests::permission_gate_can_be_enabled_after_construction
        PASS [   0.149s] (139/394) kiana-session memory_wiring::tests::invalid_memory_id_is_denied_before_engine
        PASS [   0.050s] (140/394) kiana-session memory_wiring::tests::read_only_permissions_deny_memory_writes
        PASS [   0.081s] (141/394) kiana-session memory_wiring::tests::recall_uses_the_provider_selector_and_falls_back_on_failure
        PASS [   0.083s] (142/394) kiana-session memory_wiring::tests::summary_changes_refresh_the_prompt_after_compaction
        PASS [   0.080s] (143/394) kiana-session memory_wiring::tests::trusted_writes_when_permissions_disabled_are_audited_and_redacted
        PASS [   0.020s] (144/394) kiana-session memory_wiring::tests::user_scope_denied_when_not_configured
        PASS [   0.015s] (145/394) kiana-session panel_commands::tests::panel_commands_do_not_include_mcp_or_builtins
        PASS [   0.016s] (146/394) kiana-session panel_commands::tests::sanitize_strips_ansi_and_controls
        PASS [   0.016s] (147/394) kiana-session panel_commands::tests::task_kind_mapping_matches_panel
        PASS [   0.016s] (148/394) kiana-session sdk::tests::cache_context_is_current_accepts_shallow_copies_and_extensions
        PASS [   0.015s] (149/394) kiana-session sdk::tests::cache_context_is_current_rejects_prefix_removal_and_model_changes
        PASS [   0.021s] (150/394) kiana-session sdk::tests::request_text_verbosity_overrides_settings
        PASS [   0.020s] (151/394) kiana-session sdk::tests::request_timeout_overrides_http_idle_timeout
        PASS [   0.019s] (152/394) kiana-session sdk::tests::request_websocket_connect_timeout_overrides_settings
        PASS [   0.014s] (153/394) kiana-session subagent::canonical_tool::tests::display_is_namespaced_and_stable
        PASS [   0.015s] (154/394) kiana-session subagent::canonical_tool::tests::intersection_never_widens_either_side
        PASS [   0.016s] (155/394) kiana-session subagent::canonical_tool::tests::parses_builtin_mcp_plugin_and_extension_names
        PASS [   0.118s] (156/394) kiana-session memory_wiring::tests::user_and_project_scopes_stay_isolated_and_project_wins_dedup
        PASS [   0.014s] (157/394) kiana-session subagent::canonical_tool::tests::patterns_match_both_namespaced_and_raw_forms
        PASS [   0.015s] (158/394) kiana-session subagent::canonical_tool::tests::real_server_named_resources_cannot_shadow_a_builtin_resource_tool
        PASS [   0.014s] (159/394) kiana-session subagent::canonical_tool::tests::resolve_accepts_raw_mcp_patterns
        PASS [   0.015s] (160/394) kiana-session subagent::canonical_tool::tests::resolve_does_not_treat_a_real_server_named_resources_as_bare_names
        PASS [   0.014s] (161/394) kiana-session subagent::canonical_tool::tests::resolve_matches_mcp_resource_tools_by_their_bare_names
        PASS [   0.016s] (162/394) kiana-session subagent::canonical_tool::tests::resolve_star_against_parent_pool_yields_parent_subset
        PASS [   0.015s] (163/394) kiana-session subagent::canonical_tool::tests::wildcard_matcher_handles_multiple_stars
        PASS [   0.017s] (164/394) kiana-session subagent::canonical_tool::tests::tool_selection_parses_star_and_lists
        PASS [   0.017s] (165/394) kiana-session subagent::isolation::overlay_path_tests::rejects_option_delimiters_in_each_mount_path
        PASS [   0.019s] (166/394) kiana-session subagent::isolation::tests::adopt_workspace_loads_a_valid_record_for_a_nested_workspace
        PASS [   0.020s] (167/394) kiana-session subagent::isolation::tests::adopt_workspace_refuses_a_record_owned_by_another_live_process
        PASS [   0.057s] (168/394) kiana-session subagent::isolation::tests::baseline_captures_staged_unstaged_and_untracked
        PASS [   0.084s] (169/394) kiana-session subagent::isolation::tests::baseline_and_delta_ignore_repository_diff_configuration
        PASS [   0.088s] (170/394) kiana-session subagent::isolation::tests::apply_delta_rejects_a_subdirectory_root
        PASS [   0.020s] (171/394) kiana-session subagent::isolation::tests::claim_workspace_ownership_refreshes_the_record_pid
        PASS [   0.081s] (172/394) kiana-session subagent::isolation::tests::baseline_skipped_untracked_paths_cannot_be_deltaed
        PASS [   0.018s] (173/394) kiana-session subagent::isolation::tests::cleanup_rejects_an_ownership_record_pointing_at_the_state_dir_itself
        PASS [   0.017s] (174/394) kiana-session subagent::isolation::tests::copy_tree_excludes_only_a_state_dir_inside_the_source
        PASS [   0.016s] (175/394) kiana-session subagent::isolation::tests::cow_clone_refuses_a_nested_linked_worktree_git_pointer
        PASS [   0.019s] (176/394) kiana-session subagent::isolation::tests::cow_clone_rejects_a_state_dir_equal_to_the_workspace
        PASS [   0.050s] (177/394) kiana-session subagent::isolation::tests::cow_clone_of_a_git_subdirectory_is_refused
        PASS [   0.053s] (178/394) kiana-session subagent::isolation::tests::cow_clone_refuses_a_linked_worktree_git_pointer
        PASS [   0.045s] (179/394) kiana-session subagent::isolation::tests::cow_clone_reports_explicit_refusal_on_unsupported_fs
        PASS [   0.041s] (180/394) kiana-session subagent::isolation::tests::create_workspace_rejects_a_symlinked_state_path
        PASS [   0.146s] (181/394) kiana-session subagent::isolation::tests::committed_and_gitignored_deliverables_count_as_workspace_changes
        PASS [   0.086s] (182/394) kiana-session subagent::isolation::tests::deleted_baseline_untracked_file_appears_as_deletion_patch
        PASS [   0.111s] (183/394) kiana-session subagent::isolation::tests::deleted_nested_repository_is_reported_instead_of_silently_dropped
        PASS [   0.083s] (184/394) kiana-session subagent::isolation::tests::delta_rejects_a_different_repository
        PASS [   0.114s] (185/394) kiana-session subagent::isolation::tests::delta_is_relative_to_a_dirty_baseline
        PASS [   0.093s] (186/394) kiana-session subagent::isolation::tests::delta_round_trips_byte_identically_through_git_apply
        PASS [   0.081s] (187/394) kiana-session subagent::isolation::tests::modified_baseline_untracked_file_appears_as_modification_patch
        PASS [   0.108s] (188/394) kiana-session subagent::isolation::tests::mode_only_untracked_change_is_captured_and_applied
        PASS [   0.062s] (189/394) kiana-session subagent::isolation::tests::nested_repo_scan_does_not_follow_symlinks
        PASS [   0.307s] (190/394) kiana-session subagent::isolation::tests::delta_includes_untracked_symlinks_and_large_files
        PASS [   0.018s] (191/394) kiana-session subagent::isolation::tests::overlay_creation_leaves_no_layout_when_it_is_refused
        PASS [   0.095s] (192/394) kiana-session subagent::isolation::tests::new_nested_repository_is_reported_instead_of_being_dropped
        PASS [   0.142s] (193/394) kiana-session subagent::isolation::tests::nested_repo_is_captured_and_delta_is_separate
        PASS [   0.025s] (194/394) kiana-session subagent::isolation::tests::ownership_record_id_must_match_its_file_name
        PASS [   0.019s] (195/394) kiana-session subagent::isolation::tests::ownership_records_reject_a_sibling_worktree_target
        PASS [   0.016s] (196/394) kiana-session subagent::isolation::tests::ownership_records_round_trip_and_reject_outside_paths
        PASS [   0.015s] (197/394) kiana-session subagent::isolation::tests::ownership_writes_reject_symlinked_directories_and_temp_files
        PASS [   0.017s] (198/394) kiana-session subagent::isolation::tests::path_traversal_isolation_id_is_rejected
        PASS [   0.015s] (199/394) kiana-session subagent::isolation::tests::reflink_copy_preserves_nested_layout_and_read_only_directories
        PASS [   0.078s] (200/394) kiana-session subagent::isolation::tests::non_utf8_untracked_paths_fail_closed_instead_of_being_dropped
        PASS [   0.017s] (201/394) kiana-session subagent::isolation::tests::retain_keeps_the_pid_claimed_by_the_current_process
        PASS [   0.018s] (202/394) kiana-session subagent::isolation::tests::shared_mode_does_not_create_a_record
        PASS [   0.020s] (203/394) kiana-session subagent::isolation::tests::shared_backend_ownership_records_are_never_trusted
        PASS [   0.017s] (204/394) kiana-session subagent::isolation::tests::sweep_cleans_reflink_workspace_and_removes_record
        PASS [   0.015s] (205/394) kiana-session subagent::isolation::tests::sweep_does_not_follow_a_symlinked_ownership_directory
        PASS [   0.017s] (206/394) kiana-session subagent::isolation::tests::sweep_does_not_follow_symlinked_state_ancestors
        PASS [   0.017s] (207/394) kiana-session subagent::isolation::tests::sweep_quarantines_corrupt_records
        PASS [   0.019s] (208/394) kiana-session subagent::isolation::tests::sweep_keeps_workspaces_referenced_by_recoverable_work
        PASS [   0.020s] (209/394) kiana-session subagent::isolation::tests::sweep_keeps_the_record_when_cleanup_fails
        PASS [   0.019s] (210/394) kiana-session subagent::isolation::tests::sweep_quarantines_records_with_tampered_cleanup_targets
        PASS [   0.017s] (211/394) kiana-session subagent::isolation::tests::sweep_quarantines_symlinked_and_oversized_ownership_records
        PASS [   0.017s] (212/394) kiana-session subagent::isolation::tests::sweep_rejects_overlay_records_that_are_not_the_expected_layout
        PASS [   0.017s] (213/394) kiana-session subagent::isolation::tests::sweep_skips_records_owned_by_a_live_process
        PASS [   0.015s] (214/394) kiana-session subagent::isolation::tests::workspace_ownership_candidates_recognize_every_isolation_layout
        PASS [   0.015s] (215/394) kiana-session subagent::isolation::tests::workspace_cleanup_failure_keeps_the_ownership_record
        PASS [   0.017s] (216/394) kiana-session subagent::isolation::tests::sweep_skips_records_owned_by_this_process
        PASS [   0.068s] (217/394) kiana-session subagent::isolation::tests::worktree_is_created_and_cleaned_up
        PASS [   0.092s] (218/394) kiana-session subagent::isolation::tests::workspace_changes_are_detected_and_retained_records_survive_sweep
        PASS [   0.088s] (219/394) kiana-session subagent::isolation::tests::worktree_from_subdirectory_keeps_relative_cwd
        PASS [   0.092s] (220/394) kiana-session subagent::isolation::tests::worktree_creation_rolls_back_when_the_mapped_subdirectory_cannot_be_created
        PASS [   0.025s] (221/394) kiana-session subagent::isolation::tests::worktree_outside_git_is_rejected_explicitly
        PASS [   0.017s] (222/394) kiana-session subagent::nested_scope::tests::disallowed_tools_never_reach_their_executor
        PASS [   0.019s] (223/394) kiana-session subagent::nested_scope::tests::an_inactive_run_rejects_captured_delayed_calls
        PASS [   0.023s] (224/394) kiana-session subagent::nested_scope::tests::allowed_tools_run_in_the_scope_cwd
        PASS [   0.017s] (225/394) kiana-session subagent::nested_scope::tests::nested_apply_patch_checks_the_target_even_with_forged_permission_paths
        PASS [   0.018s] (226/394) kiana-session subagent::permissions::tests::child_cannot_gain_workspace_from_a_non_workspace_parent
        PASS [   0.019s] (227/394) kiana-session subagent::permissions::tests::child_can_narrow_permission_mode
        PASS [   0.016s] (228/394) kiana-session subagent::permissions::tests::child_cannot_widen_permission_mode
        PASS [   0.015s] (229/394) kiana-session subagent::permissions::tests::deny_list_is_checked_before_engine_rules
        PASS [   0.015s] (230/394) kiana-session subagent::permissions::tests::headless_ask_becomes_deny
        PASS [   0.075s] (231/394) kiana-session subagent::isolation::tests::worktree_registration_is_rolled_back_when_git_worktree_add_fails
        PASS [   0.018s] (232/394) kiana-session subagent::permissions::tests::mcp_annotations_still_force_confirmation_inside_a_subagent
        PASS [   0.019s] (233/394) kiana-session subagent::permissions::tests::interactive_ask_is_returned_to_caller
        PASS [   0.018s] (234/394) kiana-session subagent::permissions::tests::missing_parent_permission_layer_still_enforces_tool_set
        PASS [   0.021s] (235/394) kiana-session subagent::permissions::tests::tool_set_is_enforced_before_engine_rules
        PASS [   0.016s] (236/394) kiana-session subagent::permissions::tests::workspace_parent_only_narrows_to_read_only
        PASS [   0.016s] (237/394) kiana-session subagent::result::tests::receipts_are_ordered_and_hash_arguments_and_output
        PASS [   0.018s] (238/394) kiana-session subagent::result::tests::oversized_tool_outputs_keep_only_the_digest
        PASS [   0.016s] (239/394) kiana-session subagent::result::tests::sha256_matches_known_vectors
        PASS [   0.015s] (240/394) kiana-session subagent::result::tests::unfinished_receipts_are_finalized_once
        PASS [   0.017s] (241/394) kiana-session subagent::result::tests::terminal_serializes_with_snake_case_contract
        PASS [   0.018s] (242/394) kiana-session subagent::result::tests::terminal_race_has_exactly_one_winner
        PASS [   0.015s] (243/394) kiana-session subagent::result::tests::usage_accumulates_from_incremental_chunks
        PASS [   0.013s] (244/394) kiana-session subagent::result::tests::usage_snapshot_merge_preserves_provider_extra
        PASS [   0.014s] (245/394) kiana-session subagent::result::tests::usage_preserves_provider_totals_across_turns
        PASS [   0.017s] (246/394) kiana-session subagent::runtime::tests::a_custom_tool_shadowing_bash_is_not_shell_evidence
        PASS [   0.019s] (247/394) kiana-session subagent::runtime::tests::allowed_tool_executes_and_records_receipt
        PASS [   0.016s] (248/394) kiana-session subagent::runtime::tests::budget_exhaustion_sets_token_capped_terminal_once
        PASS [   0.019s] (249/394) kiana-session subagent::runtime::tests::direct_dispatch_of_denied_tool_fails
        PASS [   0.017s] (250/394) kiana-session subagent::runtime::tests::effective_pool_is_parent_intersect_requested
        PASS [   0.015s] (251/394) kiana-session subagent::runtime::tests::finalize_pending_receipts_records_an_in_flight_call_once
        PASS [   0.017s] (252/394) kiana-session subagent::runtime::tests::headless_ask_becomes_deny
        PASS [   0.019s] (253/394) kiana-session subagent::runtime::tests::prompt_cache_sharing_is_off_by_default_and_requires_capability
        PASS [   0.019s] (254/394) kiana-session subagent::runtime::tests::max_turns_sets_turn_capped_terminal_once
        PASS [   0.072s] (255/394) kiana-session subagent::runtime::tests::dropping_an_isolated_runtime_cleans_the_worktree
        PASS [   0.042s] (256/394) kiana-session subagent::runtime::tests::resume_ignores_a_recorded_cwd_outside_the_parent_workspace
        PASS [   0.085s] (257/394) kiana-session subagent::runtime::tests::resume_adopts_the_recorded_isolated_workspace
        PASS [   0.039s] (258/394) kiana-session subagent::runtime::tests::resume_rejects_a_different_agent
        PASS [   0.083s] (259/394) kiana-session subagent::runtime::tests::resume_maps_permission_roots_to_the_recorded_isolated_workspace
        PASS [   0.076s] (260/394) kiana-session subagent::runtime::tests::resume_refuses_a_workspace_owned_by_another_live_process
        PASS [   0.036s] (261/394) kiana-session subagent::runtime::tests::resume_restores_the_recorded_working_directory
        PASS [   0.039s] (262/394) kiana-session subagent::runtime::tests::resume_reuses_transcript_without_duplicating_messages
        PASS [   0.024s] (263/394) kiana-session subagent::runtime::tests::shared_mode_preserves_parent_workspace_roots
        PASS [   0.021s] (264/394) kiana-session subagent::runtime::tests::shell_command_prefix_is_checked_but_applied_once
        PASS [   0.017s] (265/394) kiana-session subagent::runtime::tests::staged_definitions_are_rejected_by_the_exported_runtime_api
        PASS [   0.021s] (266/394) kiana-session subagent::runtime::tests::subagent_apply_patch_uses_real_targets_instead_of_supplied_permission_paths
        PASS [   0.066s] (267/394) kiana-session subagent::runtime::tests::retain_isolation_reports_a_record_write_failure_but_keeps_the_workspace
        PASS [   0.018s] (268/394) kiana-session subagent::runtime::tests::yield_tool_is_built_only_when_contract_is_present
        PASS [   0.016s] (269/394) kiana-session subagent::stages::tests::artifact_schemas_accept_and_reject_the_expected_shapes
        PASS [   0.018s] (270/394) kiana-session subagent::stages::tests::collect_reports_missing_and_invalid_artifacts
        PASS [   0.014s] (271/394) kiana-session subagent::stages::tests::persist_review_rejects_symlinked_state_directories
        PASS [   0.015s] (272/394) kiana-session subagent::stages::tests::only_implicit_review_stages_default_to_the_read_only_reviewer
        PASS [   0.014s] (273/394) kiana-session subagent::stages::tests::review_gate_accumulates_severities_and_blocks_only_on_errors
        PASS [   0.018s] (274/394) kiana-session subagent::stages::tests::review_round_trip_rejects_missing_invalid_and_stale_files
        PASS [   0.018s] (275/394) kiana-session subagent::stages::tests::reviews_from_two_stages_do_not_overwrite_each_other
        PASS [   0.015s] (276/394) kiana-session subagent::stages::tests::session_keys_are_hashed_and_bounded
        PASS [   0.082s] (277/394) kiana-session subagent::runtime::tests::shell_execution_record_supports_tests_passed_acceptance
        PASS [   0.016s] (278/394) kiana-session subagent::stages::tests::stage_prompt_renders_the_produced_artifact_schemas
        PASS [   0.016s] (279/394) kiana-session subagent::stages::tests::stage_prompt_lists_inputs_deterministically
        PASS [   0.017s] (280/394) kiana-session subagent::stages::tests::write_temporary_does_not_follow_a_symlink
        PASS [   0.020s] (281/394) kiana-session subagent::stages::tests::yield_contract_requires_every_produced_artifact
        PASS [   0.018s] (282/394) kiana-session subagent::tool_pool::tests::dispatch_rechecks_denylist_even_if_pool_contains_the_tool
        PASS [   0.019s] (283/394) kiana-session subagent::tool_pool::tests::dispatch_rechecks_allow_set
        PASS [   0.018s] (284/394) kiana-session subagent::tool_pool::tests::schemas_only_contain_allowed_tools
        PASS [   0.019s] (285/394) kiana-session subagent::transcript::tests::duplicate_tail_messages_are_skipped
        PASS [   0.015s] (286/394) kiana-session subagent::transcript::tests::parent_spawn_record_is_readable
        PASS [   0.017s] (287/394) kiana-session subagent::transcript::tests::in_memory_transcript_records_parent_and_sidechain_link
        PASS [   0.022s] (288/394) kiana-session subagent::transcript::tests::incremental_count_matches_the_projection_over_many_appends
        PASS [   0.016s] (289/394) kiana-session subagent::transcript::tests::seed_initial_prompt_only_fires_once
        PASS [   0.015s] (290/394) kiana-session subagent::work::tests::event_wire_has_stable_envelope
        PASS [   0.025s] (291/394) kiana-session subagent::transcript::tests::resume_without_link_entry_fails
        PASS [   0.014s] (292/394) kiana-session subagent::work::tests::interrupted_result_is_failed_with_stop_reason
        PASS [   0.041s] (293/394) kiana-session subagent::transcript::tests::resume_reuses_transcript_without_duplicating_messages
        PASS [   0.015s] (294/394) kiana-session subagent::work::tests::legacy_work_evidence_without_raw_references_still_decodes
        PASS [   0.017s] (295/394) kiana-session subagent::work::tests::legacy_work_result_without_review_gate_still_decodes
        PASS [   0.025s] (296/394) kiana-session subagent::work::tests::memory_store_advances_updated_at_on_transitions
        PASS [   0.021s] (297/394) kiana-session subagent::work::tests::memory_store_allocation_skips_explicit_work_ids
        PASS [   0.020s] (298/394) kiana-session subagent::work::tests::memory_store_anchor_is_scoped_to_its_session_and_can_be_released
        PASS [   0.025s] (299/394) kiana-session subagent::work::tests::memory_store_lists_records_in_durable_order
        PASS [   0.016s] (300/394) kiana-session subagent::work::tests::memory_store_rejects_the_unrepresentable_next_id
        PASS [   0.018s] (301/394) kiana-session subagent::work::tests::memory_store_persists_request_and_result
        PASS [   0.025s] (302/394) kiana-session subagent::work::tests::memory_store_rejects_invalid_begin_records
        PASS [   0.020s] (303/394) kiana-session subagent::work::tests::memory_store_release_is_refused_while_a_successor_claims_the_record
        PASS [   0.019s] (304/394) kiana-session subagent::work::tests::memory_store_scopes_records_and_counters_by_session
        PASS [   0.020s] (305/394) kiana-session subagent::work::tests::memory_store_uses_the_injected_clock
        PASS [   0.017s] (306/394) kiana-session subagent::work::tests::profile_hash_tracks_behavior_but_not_source_paths
        PASS [   0.018s] (307/394) kiana-session subagent::work::tests::request_wire_uses_camel_case_and_omits_none
        PASS [   0.019s] (308/394) kiana-session subagent::work::tests::require_passed_failure_turns_the_work_terminal_into_failure
        PASS [   0.018s] (309/394) kiana-session subagent::work::tests::require_passed_leaves_non_success_terminals_untouched
        PASS [   0.021s] (310/394) kiana-session subagent::work::tests::skipped_result_has_no_run_id
        PASS [   0.017s] (311/394) kiana-session subagent::work::tests::terminal_failure_fields_use_camel_case
        PASS [   0.015s] (312/394) kiana-session subagent::work::tests::terminal_mapping_covers_all_subagent_states
        PASS [   0.016s] (313/394) kiana-session subagent::work::tests::terminal_is_a_tagged_union
        PASS [   0.015s] (314/394) kiana-session subagent::work::tests::validation_accepts_interactive_and_rejects_empty_require_passed
        PASS [   0.014s] (315/394) kiana-session subagent::work::tests::work_id_is_a_bare_number
        PASS [   0.015s] (316/394) kiana-session subagent::work_graph::tests::encoding_writes_identity_as_decimal_strings
        PASS [   0.017s] (317/394) kiana-session subagent::work::tests::work_isolation_keeps_the_retain_error
        PASS [   0.016s] (318/394) kiana-session subagent::work_graph::tests::lineage_edges_and_roots_follow_resumed_from
        PASS [   0.025s] (319/394) kiana-session subagent::work_graph::tests::only_a_resumable_interrupted_tip_is_runnable_after_terminal
        PASS [   0.047s] (320/394) kiana-session subagent::work_store::tests::a_resume_anchor_can_only_have_one_successor
        PASS [   0.072s] (321/394) kiana-session subagent::work_graph::tests::store_view_rebuilds_from_the_authoritative_ledger
        PASS [   0.057s] (322/394) kiana-session subagent::work_store::tests::attach_session_is_durable_and_recoverable
        PASS [   0.037s] (323/394) kiana-session subagent::work_store::tests::begin_fails_closed_when_the_records_map_is_missing
        PASS [   0.022s] (324/394) kiana-session subagent::work_store::tests::duplicate_live_guards_share_one_registration
        PASS [   0.128s] (325/394) kiana-session subagent::work_store::tests::a_resume_claim_cannot_be_released_while_a_successor_claims_the_record
        PASS [   0.076s] (326/394) kiana-session subagent::work_store::tests::begin_is_idempotent_and_finish_is_a_cas
        PASS [   0.105s] (327/394) kiana-session subagent::work_store::tests::create_work_supports_multiple_runs_with_a_stable_work_id
        PASS [   0.053s] (328/394) kiana-session subagent::work_store::tests::finish_accepts_a_result_without_a_run_id
        PASS [   0.059s] (329/394) kiana-session subagent::work_store::tests::finish_without_a_running_record_reports_missing_or_not_applied
        PASS [   0.019s] (330/394) kiana-session subagent::work_store::tests::invalid_resumed_from_fails_closed
        PASS [   0.103s] (331/394) kiana-session subagent::work_store::tests::explicit_work_ids_advance_the_allocation_counter
        PASS [   0.073s] (332/394) kiana-session subagent::work_store::tests::large_u64_fields_survive_the_durable_round_trip
        PASS [   0.073s] (333/394) kiana-session subagent::work_store::tests::large_work_ids_survive_the_durable_round_trip
        PASS [   0.074s] (334/394) kiana-session subagent::work_store::tests::list_all_sessions_sees_every_ledger
        PASS [   0.122s] (335/394) kiana-session subagent::work_store::tests::fork_copy_allocates_a_new_uid_and_keeps_runs
        PASS [   0.016s] (336/394) kiana-session subagent::work_store::tests::live_guard_marks_work_as_live
        PASS [   0.019s] (337/394) kiana-session subagent::work_store::tests::next_work_id_accepts_numeric_and_string_forms
        PASS [   0.067s] (338/394) kiana-session subagent::work_store::tests::list_fails_closed_on_a_corrupt_record
        PASS [   0.068s] (339/394) kiana-session subagent::work_store::tests::list_and_load_fail_closed_on_a_missing_records_field
        PASS [   0.016s] (340/394) kiana-session subagent::work_store::tests::next_work_id_fails_closed_instead_of_reusing_record_ids
        PASS [   0.019s] (341/394) kiana-session subagent::work_store::tests::non_owner_cannot_append_runs
        PASS [   0.016s] (342/394) kiana-session subagent::work_store::tests::records_mut_rejects_a_missing_records_field
        PASS [   0.015s] (343/394) kiana-session subagent::work_store::tests::records_mut_rejects_a_non_object_records_field
        PASS [   0.098s] (344/394) kiana-session subagent::work_store::tests::list_for_session_returns_all_records_sorted_and_scoped
        PASS [   0.065s] (345/394) kiana-session subagent::work_store::tests::non_finite_cost_cannot_corrupt_the_ledger
        PASS [   0.050s] (346/394) kiana-session subagent::work_store::tests::v1_records_are_readable_and_migrate_on_the_next_write
        PASS [   0.045s] (347/394) kiana-session subagent::work_store::tests::work_commits_emit_orchestration_spans
        PASS [   0.089s] (348/394) kiana-session subagent::work_store::tests::releasing_a_resume_claim_allows_a_retry
        PASS [   0.075s] (349/394) kiana-session subagent::work_store::tests::v2_work_id_uid_and_runs_survive_reopen
        PASS [   0.037s] (350/394) kiana-session subagent::work_store::tests::work_id_counter_is_stored_as_a_string
        PASS [   0.015s] (351/394) kiana-session subagent::work_store::tests::work_state_fields_use_camel_case
        PASS [   0.016s] (352/394) kiana-session subagent::yield_tool::tests::additional_properties_false_rejects_undeclared_labels
        PASS [   0.016s] (353/394) kiana-session subagent::yield_tool::tests::all_of_required_properties_make_incremental_submissions_incomplete
        PASS [   0.018s] (354/394) kiana-session subagent::yield_tool::tests::arrays_append_and_scalars_replace
        PASS [   0.017s] (355/394) kiana-session subagent::yield_tool::tests::attempts_exhausted_tracks_strict_validation_failures
        PASS [   0.064s] (356/394) kiana-session subagent::work_store::tests::work_ids_are_allocated_durably_and_survive_reopen
        PASS [   0.017s] (357/394) kiana-session subagent::yield_tool::tests::combinator_root_schemas_keep_a_single_label_wrapped
        PASS [   0.016s] (358/394) kiana-session subagent::yield_tool::tests::combinator_roots_skip_whole_schema_validation_until_finish
        PASS [   0.017s] (359/394) kiana-session subagent::yield_tool::tests::finish_rejects_an_incomplete_assembly
        PASS [   0.017s] (360/394) kiana-session subagent::yield_tool::tests::failed_submission_does_not_mutate_assembler_state
        PASS [   0.017s] (361/394) kiana-session subagent::yield_tool::tests::invalid_incremental_values_are_not_committed_before_the_contract_is_complete
        PASS [   0.089s] (362/394) kiana-session subagent::work_store::tests::work_state_transitions_are_owner_checked_and_close_rejects_running
        PASS [   0.016s] (363/394) kiana-session subagent::yield_tool::tests::label_schema_named_like_the_envelope_still_accepts_envelopes
        PASS [   0.017s] (364/394) kiana-session subagent::yield_tool::tests::label_form_is_supported
        PASS [   0.017s] (365/394) kiana-session subagent::yield_tool::tests::malformed_and_unknown_label_submissions_consume_retries
        PASS [   0.020s] (366/394) kiana-session subagent::yield_tool::tests::malformed_payloads_error
        PASS [   0.017s] (367/394) kiana-session subagent::yield_tool::tests::object_contract_keeps_a_single_result_label_wrapped
        PASS [   0.016s] (368/394) kiana-session subagent::yield_tool::tests::permissive_mode_accepts_schema_errors_with_warnings
        PASS [   0.020s] (369/394) kiana-session subagent::yield_tool::tests::output_projection_matches_finish_for_a_single_result_label
        PASS [   0.018s] (370/394) kiana-session subagent::yield_tool::tests::properties_keep_a_single_result_label_wrapped_without_type_object
        PASS [   0.019s] (371/394) kiana-session subagent::yield_tool::tests::property_schemas_validate_without_an_explicit_object_type
        PASS [   0.018s] (372/394) kiana-session subagent::yield_tool::tests::schema_declared_label_field_is_output_not_envelope
        PASS [   0.021s] (373/394) kiana-session subagent::yield_tool::tests::property_schemas_resolve_refs_against_the_output_root
        PASS [   0.018s] (374/394) kiana-session subagent::yield_tool::tests::schema_declared_labels_field_is_output_not_envelope
        PASS [   0.017s] (375/394) kiana-session subagent::yield_tool::tests::single_result_label_is_unwrapped
        PASS [   0.021s] (376/394) kiana-session subagent::yield_tool::tests::strict_mode_rejects_label_type_changes
        PASS [   0.021s] (377/394) kiana-session subagent::yield_tool::tests::strict_mode_rejects_missing_required_fields_at_finish
        PASS [   0.020s] (378/394) kiana-session subagent::yield_tool::tests::strict_retries_are_finite_and_then_exhaust
        PASS [   0.019s] (379/394) kiana-session subagent::yield_tool::tests::trivial_object_contract_does_not_unwrap_a_single_result_label
        PASS [   0.018s] (380/394) kiana-session subagent::yield_tool::tests::unknown_label_is_rejected_when_label_schemas_are_declared
        PASS [   0.021s] (381/394) kiana-session subagent::yield_tool::tests::yield_tool_executes_incrementally_and_reports_errors
        PASS [   0.024s] (382/394) kiana-session subagent::yield_tool::tests::yield_tool_text_uses_js_json_formatting
        PASS [   0.021s] (383/394) kiana-session work_context::tests::clearing_the_focus_marker_and_corrupt_data_fail_closed
        PASS [   0.027s] (384/394) kiana-session work_context::tests::delegate_created_works_do_not_require_focus
        PASS [   0.031s] (385/394) kiana-session work_context::tests::focus_marker_round_trips_through_the_session_file
        PASS [   0.023s] (386/394) kiana-session work_context::tests::project_request_digest_is_stable_and_sensitive
        PASS [   0.032s] (387/394) kiana-session work_context::tests::legacy_opt_in_bypasses_focus_required
        PASS [   0.024s] (388/394) kiana-session work_context::tests::unavailable_scope_fails_closed_unless_explicitly_degraded
        PASS [   0.015s] (389/394) kiana-session work_context::tests::wire_digest_matches_the_dispatch_shape_and_is_sensitive
        PASS [   0.017s] (390/394) kiana-session work_d0::observation::tests::work_d0_observation_archive_detects_tampered_blob
        PASS [   0.054s] (391/394) kiana-session work_context::tests::resolve_scope_survives_a_marker_that_is_pruned_from_the_projection
        PASS [   0.026s] (392/394) kiana-session work_context::tests::work_focus_required_when_a_user_work_exists_without_focus
        PASS [   0.070s] (393/394) kiana-session work_context::tests::resolve_scope_applies_focus_and_excludes_other_work
        PASS [   0.110s] (394/394) kiana-session work_ops::audit_private_key_tests::removes_multiline_pem_body_and_preserves_adjacent_text
────────────
     Summary [   4.445s] 394 tests run: 394 passed, 0 skipped
````

</details>
