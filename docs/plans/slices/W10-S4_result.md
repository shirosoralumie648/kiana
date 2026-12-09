# W10-S4 实施与验收结果

已将 `kiana-durable` 的存储一致性套件从单文件迁移到目录模块，并修复 7 处库级 Clippy 文档格式告警。六条指定验收命令均退出 0，严格 Clippy 零警告。

## 结构拆分与兼容性

以工作区当时的 4,187 行磁盘原稿为基准，删除 `src/testing/storage_conformance.rs`，由 `src/testing/storage_conformance/mod.rs` 接管模块入口。唯一公开函数 `kiana_durable::testing::storage_conformance::create_storage_conformance` 的路径和签名保持原样，`testing` 父模块的既有重导出也继续可用。

逐段比对了迁移后的用例体、包装器和公共辅助逻辑，并核对了全部 26 个用例标题及注册顺序。跨 120 行的用例按准备数据、提交和断言阶段提取出私有函数。比对覆盖测试数据、存储操作及断言顺序、错误消息和原有注释，仅对格式、参数传递和阶段间数据交接做了归一化。两处既有本地注释修改 `types/document_records.rs` 和 `types::StorageWrite` 均保留在 `support.rs` 中。原稿 SHA-256 为 `8c9f634b0459b0d89ca78378bcac08089c5fdede449bbf38f589eed2cb527a86`。

| 模块文件 | 职责 | 生产行数 | 最长生产函数行数 |
| --- | --- | ---: | ---: |
| `mod.rs` | 公开入口与 26 个用例的注册顺序 | 115 | 18 |
| `adoption.rs` | 用例包装、adopt 契约检查与其余存储 API 转发 | 288 | 41 |
| `transactions.rs` | 根会话、提交原子性、adopt 可见性与深拷贝 | 514 | 115 |
| `entries.rs` | 条目和会话的排序、筛选与分页 | 286 | 112 |
| `fork_history.rs` | 深层 fork 的场景、历史分页与 head marker | 458 | 106 |
| `fork_history/visibility.rs` | 深层 fork 的条目可见性与未知会话 | 218 | 97 |
| `table_scans.rs` | 会话、任务和提交的通用游标顺序 | 271 | 92 |
| `tasks.rs` | 任务记录替换、状态转换与过滤 | 402 | 86 |
| `submissions.rs` | 请求 ID、提交记录更新及过滤 | 333 | 105 |
| `document_history.rs` | 可回退文档历史、化身边界与长 delta 序列 | 393 | 108 |
| `document_copy.rs` | 文档复制、版本迁移与仅保留当前值的语义 | 366 | 119 |
| `document_lifecycle.rs` | 文档地址索引、作用域扫描及失败回滚 | 524 | 102 |
| `identity.rs` | 索引字符串、全局 ID 空间及关闭后的操作 | 405 | 114 |
| `support.rs` | 存储、断言及 JSON 测试数据辅助函数 | 363 | 15 |

仓库架构检查器统计了全部 14 个新建 Rust 文件。最长文件 524 行，最长生产函数 119 行。

## Clippy 修复与修改范围

初始严格 Clippy 将 7 处文档 lint 提升为错误，退出码为 101。

- `src/harness/telemetry.rs` 在列表后增加文档段落分隔，清除 2 处 `doc_lazy_continuation`。
- `src/tools/edit.rs` 调整列表续行缩进，清除 5 处 `doc_overindented_list_items`。
- 库目标未出现 `disallowed_methods` 诊断。crate 源码中原有 3 处 `serde_json::to_string` 调用均位于 `#[cfg(test)]` 模块，生产代码及拆分后的模块通过 serde 检查。

本次实施只变更 `crates/kiana-durable` 的上述源码及本报告。根 `Cargo.toml`、`Cargo.lock` 与该 crate 的 `Cargo.toml` 前后 SHA-256 一致。没有引入依赖，Git 命令仅用于读取状态与差异。

## 指定验收命令

所有命令使用任务指定的增量编译配置。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-durable -- --check` | 0 | 格式通过，无输出 |
| `cargo check -p kiana-durable --all-targets` | 0 | 默认配置下全部目标通过编译检查 |
| `cargo clippy -p kiana-durable --lib --no-deps -- -D warnings` | 0 | 库目标零警告 |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-durable --no-deps` | 0 | 文档生成通过，零警告 |
| `cargo nextest run -p kiana-durable --lib --test-threads 4` | 0 | 181 项运行，181 项通过，0 项跳过 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 全仓 ratchet 和 serde 通过 |

合并后的首次 `cargo check` 通过编译，报告了一处迁移时带入的未使用导入。移除该导入后重新运行了格式检查和全目标检查。下方收录最终检查的输出。

### 指定命令实际输出

以下为各命令的标准输出与标准错误。

`cargo fmt -p kiana-durable -- --check` 无标准输出或标准错误。

<details>
<summary><code>cargo check -p kiana-durable --all-targets</code></summary>

```text
    Blocking waiting for file lock on build directory
    Checking kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 05s
```

</details>

<details>
<summary><code>cargo clippy -p kiana-durable --lib --no-deps -- -D warnings</code></summary>

```text
    Blocking waiting for file lock on build directory
    Checking kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 58.37s
```

</details>

<details>
<summary><code>RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-durable --no-deps</code></summary>

```text
 Documenting kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 12.11s
   Generated /data/cargo-target/doc/kiana_durable/index.html
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-durable --lib --test-threads 4</code></summary>

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
   Compiling kiana-chord v0.1.0 (/home/ctyun/code/kiana/crates/kiana-chord)
   Compiling kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
    Finished `test` profile [unoptimized] target(s) in 1m 24s
────────────
 Nextest run ID e0c3bd47-f930-4df6-b43e-c302b545ba83 with nextest profile: default
    Starting 181 tests across 1 binary
        PASS [   0.009s] (  1/181) kiana-durable env::line_scan::tests::empty_selection_past_the_end
        PASS [   0.010s] (  2/181) kiana-durable env::decode::tests::starts_with_bom_checks_three_bytes
        PASS [   0.010s] (  3/181) kiana-durable env::decode::tests::drops_a_leading_bom_once
        PASS [   0.013s] (  4/181) kiana-durable env::decode::tests::stream_decoder_keeps_non_leading_bom
        PASS [   0.010s] (  5/181) kiana-durable env::line_scan::tests::rejects_invalid_ranges
        PASS [   0.010s] (  6/181) kiana-durable env::line_scan::tests::scans_simple_file
        PASS [   0.009s] (  7/181) kiana-durable env::line_scan::tests::skips_a_leading_bom
        PASS [   0.015s] (  8/181) kiana-durable env::node::node_tests::fails_rather_than_silently_losing_a_requested_spill
        PASS [   0.010s] (  9/181) kiana-durable env::node::node_tests::formats_spawn_errors_like_node
        PASS [   0.011s] ( 10/181) kiana-durable env::node::node_tests::keeps_file_urls_that_node_rejects_as_relative_paths
        PASS [   0.011s] ( 11/181) kiana-durable env::node::node_tests::formats_io_errors_like_node
        PASS [   0.011s] ( 12/181) kiana-durable env::node::node_tests::legacy_wsl_bash_paths_run_commands_over_stdin
        PASS [   0.010s] ( 13/181) kiana-durable env::node::node_tests::maps_a_flush_failure_like_node
        PASS [   0.011s] ( 14/181) kiana-durable env::node::node_tests::mkdtemp_errors_report_the_candidate_path
        PASS [   0.013s] ( 15/181) kiana-durable env::node::node_tests::mkdtemp_appends_random_characters_to_the_joined_prefix
        PASS [   0.010s] ( 16/181) kiana-durable env::node::node_tests::plain_bash_paths_use_the_argv_transport
        PASS [   0.009s] ( 17/181) kiana-durable env::node::node_tests::resolves_a_relative_cwd_against_the_process_cwd
        PASS [   0.013s] ( 18/181) kiana-durable env::node::node_tests::tmpdir_follows_libuvs_environment_order
        PASS [   0.014s] ( 19/181) kiana-durable env::node::node_tests::selects_command_transport_for_legacy_wsl_bash_paths
        PASS [   0.012s] ( 20/181) kiana-durable env::node_watch::tests::flush_errors_use_node_messages_without_a_path_field
        PASS [   0.013s] ( 21/181) kiana-durable env::node_watch::tests::a_missing_native_watcher_switches_to_polling
        PASS [   0.010s] ( 22/181) kiana-durable env::node_watch::tests::only_create_modify_and_remove_events_match_fs_watch
        PASS [   0.010s] ( 23/181) kiana-durable env::node_watch::tests::sorts_reported_paths_in_utf16_code_unit_order
        PASS [   0.016s] ( 24/181) kiana-durable env::node_watch::tests::scan_errors_keep_the_failing_target_path
        PASS [   0.012s] ( 25/181) kiana-durable env::path::posix::tests::basename_examples
        PASS [   0.011s] ( 26/181) kiana-durable env::path::posix::tests::dirname_examples
        PASS [   0.010s] ( 27/181) kiana-durable env::path::posix::tests::join_examples
        PASS [   0.011s] ( 28/181) kiana-durable env::path::posix::tests::is_absolute_examples
        PASS [   0.039s] ( 29/181) kiana-durable env::node_watch::tests::the_driver_keeps_polling_after_the_native_watcher_is_dropped
        PASS [   0.010s] ( 30/181) kiana-durable env::path::posix::tests::normalize_examples
        PASS [   0.009s] ( 31/181) kiana-durable env::path::win32::tests::basename_examples
        PASS [   0.009s] ( 32/181) kiana-durable env::path::win32::tests::dirname_examples
        PASS [   0.011s] ( 33/181) kiana-durable env::path::win32::tests::is_absolute_examples
        PASS [   0.011s] ( 34/181) kiana-durable env::path::win32::tests::join_examples
        PASS [   0.011s] ( 35/181) kiana-durable env::path::win32::tests::normalize_examples
        PASS [   0.011s] ( 36/181) kiana-durable env::path::win32::tests::relative_examples
        PASS [   0.012s] ( 37/181) kiana-durable harness::agent::tests::a_renaming_wrapper_is_reported_and_dropped
        PASS [   0.013s] ( 38/181) kiana-durable harness::agent::tests::a_throwing_wrapper_drops_its_target_and_reports_the_extension
        PASS [   0.011s] ( 39/181) kiana-durable harness::agent::tests::agent_hooks_follow_extension_order
        PASS [   0.015s] ( 40/181) kiana-durable harness::agent::tests::a_wrapper_without_a_target_does_nothing
        PASS [   0.013s] ( 41/181) kiana-durable harness::agent::tests::apply_change_sets_clears_and_ignores
        PASS [   0.081s] ( 42/181) kiana-durable env::path::golden::node_path_corpus
        PASS [   0.011s] ( 43/181) kiana-durable harness::agent::tests::defaults_match_the_ts_constants
        PASS [   0.013s] ( 44/181) kiana-durable harness::agent::tests::extension_edits_keep_only_present_keys
        PASS [   0.010s] ( 45/181) kiana-durable harness::agent::tests::partial_retry_and_progress_merge_with_defaults
        PASS [   0.012s] ( 46/181) kiana-durable harness::agent::tests::model_tools_edit_loads_deferred_tools_in_add_order
        PASS [   0.018s] ( 47/181) kiana-durable harness::agent::tests::instructions_are_appended_as_the_last_section
        PASS [   0.012s] ( 48/181) kiana-durable harness::agent::tests::resolve_agent_defaults_to_every_installed_extension
        PASS [   0.010s] ( 49/181) kiana-durable harness::agent::tests::restart_limit_rounds_down_and_ignores_values_below_one
        PASS [   0.015s] ( 50/181) kiana-durable harness::agent::tests::section_and_tool_extensions_name_the_last_provider_or_wrapper
        PASS [   0.013s] ( 51/181) kiana-durable harness::agent::tests::settings_merge_field_by_field
        PASS [   0.012s] ( 52/181) kiana-durable harness::agent::tests::tools_list_selects_exactly_in_stored_order
        PASS [   0.029s] ( 53/181) kiana-durable harness::agent::tests::the_agent_doc_is_rewindable_and_forked_as_of
        PASS [   0.027s] ( 54/181) kiana-durable harness::compaction::tests::select_cut_picks_the_first_candidate_after_the_budget
        PASS [   0.011s] ( 55/181) kiana-durable harness::compaction::tests::serialize_conversation_omits_system_and_thinking
        PASS [   0.011s] ( 56/181) kiana-durable harness::compaction::tests::select_cut_rejects_a_user_entry_whose_result_follows
        PASS [   0.012s] ( 57/181) kiana-durable harness::compaction::tests::serialize_conversation_prints_tool_calls_with_json_arguments
        PASS [   0.010s] ( 58/181) kiana-durable harness::compaction::tests::slice_end_matches_js_negative_slicing
        PASS [   0.012s] ( 59/181) kiana-durable harness::compaction::tests::simple_stream_options_carries_deferred_and_cache_settings
        PASS [   0.010s] ( 60/181) kiana-durable harness::compaction::tests::summary_failure_names_each_kind
        PASS [   0.012s] ( 61/181) kiana-durable harness::compaction::tests::summary_max_tokens_follows_the_js_math_min
        PASS [   0.013s] ( 62/181) kiana-durable harness::compaction::tests::truncate_keeps_the_js_character_count
        PASS [   0.013s] ( 63/181) kiana-durable harness::compaction::tests::summary_prompt_wraps_the_conversation_and_focus
        PASS [   0.013s] ( 64/181) kiana-durable harness::compaction::tests::summary_text_requires_a_clean_stop_with_text
        PASS [   0.014s] ( 65/181) kiana-durable harness::context::tests::a_leading_system_message_is_never_moved
        PASS [   0.012s] ( 66/181) kiana-durable harness::context::tests::a_missing_result_is_synthesized_with_the_call_identity
        PASS [   0.014s] ( 67/181) kiana-durable harness::context::tests::a_system_message_after_an_assistant_stays_in_place
        PASS [   0.014s] ( 68/181) kiana-durable harness::context::tests::a_missing_result_serializes_is_error_before_details
        PASS [   0.014s] ( 69/181) kiana-durable harness::context::tests::entries_are_typed_by_their_kind_tokens
        PASS [   0.013s] ( 70/181) kiana-durable harness::context::tests::results_belong_to_the_nearest_assistant
        PASS [   0.011s] ( 71/181) kiana-durable harness::context::tests::settle_keeps_open_when_the_last_assistant_is_first
        PASS [   0.014s] ( 72/181) kiana-durable harness::context::tests::settle_moves_everything_before_the_last_assistant
        PASS [   0.011s] ( 73/181) kiana-durable harness::context::tests::the_baseline_system_message_leads_when_only_users_precede_it
        PASS [   0.013s] ( 74/181) kiana-durable harness::generation::tests::a_completed_outcome_needs_an_entry_id
        PASS [   0.014s] ( 75/181) kiana-durable harness::context::tests::tool_results_follow_calls_in_call_order
        PASS [   0.012s] ( 76/181) kiana-durable harness::generation::tests::assistant_messages_serialize_without_undefined_members
        PASS [   0.014s] ( 77/181) kiana-durable harness::generation::tests::compaction_failures_read_like_the_ts_ones
        PASS [   0.009s] ( 78/181) kiana-durable harness::generation::tests::stop_reason_names_match_the_ts_literals
        PASS [   0.012s] ( 79/181) kiana-durable harness::generation::tests::every_checkpoint_keeps_its_phase_tag_and_camel_case_fields
        PASS [   0.013s] ( 80/181) kiana-durable harness::generation::tests::hand_over_moves_run_control_only_when_the_task_matches
        PASS [   0.011s] ( 81/181) kiana-durable harness::generation::tests::threshold_compaction_blocks_above_the_context_window
        PASS [   0.014s] ( 82/181) kiana-durable harness::generation::tests::the_task_registers_every_phase_it_commits_to
        PASS [   0.011s] ( 83/181) kiana-durable harness::generation::tests::threshold_compaction_is_off_without_a_policy_or_a_window
        PASS [   0.013s] ( 84/181) kiana-durable harness::generation::tests::threshold_compaction_counts_planned_entries
        PASS [   0.011s] ( 85/181) kiana-durable harness::generation::tests::threshold_compaction_needs_a_cut
        PASS [   0.010s] ( 86/181) kiana-durable harness::inbox::tests::a_head_before_the_active_range_is_stale
        PASS [   0.014s] ( 87/181) kiana-durable harness::generation::tests::threshold_compaction_runs_in_the_background_below_the_blocking_threshold
        PASS [   0.013s] ( 88/181) kiana-durable harness::inbox::tests::a_queued_reset_is_only_a_self_head_write
        PASS [   0.011s] ( 89/181) kiana-durable harness::inbox::tests::items_round_trip
        PASS [   0.013s] ( 90/181) kiana-durable harness::inbox::tests::display_only_needs_absent_model_head_and_edits
        PASS [   0.010s] ( 91/181) kiana-durable harness::inbox::tests::items_serialize_in_ts_key_order
        PASS [   0.010s] ( 92/181) kiana-durable harness::inbox::tests::pick_input_entry_drops_outer_fields
        PASS [   0.011s] ( 93/181) kiana-durable harness::inbox::tests::the_doc_starts_with_an_empty_queue_and_checkpoints_when_empty
        PASS [   0.012s] ( 94/181) kiana-durable harness::inbox::tests::unknown_modes_are_rejected
        PASS [   0.011s] ( 95/181) kiana-durable harness::json::tests::append_falls_back_to_the_value_when_lengths_disagree
        PASS [   0.016s] ( 96/181) kiana-durable harness::inbox::tests::writes_serialize_with_the_entry
        PASS [   0.014s] ( 97/181) kiana-durable harness::json::tests::array_strings_are_reassigned_not_appended
        PASS [   0.013s] ( 98/181) kiana-durable harness::json::tests::arrays_grow_item_by_item_and_shrink_whole
        PASS [   0.012s] ( 99/181) kiana-durable harness::json::tests::equal_values_are_not_rewritten
        PASS [   0.019s] (100/181) kiana-durable harness::json::tests::appends_text_when_lengths_agree
        PASS [   0.012s] (101/181) kiana-durable harness::json::tests::keep_writes_nothing
        PASS [   0.012s] (102/181) kiana-durable harness::json::tests::missing_members_are_created
        PASS [   0.014s] (103/181) kiana-durable harness::json::tests::js_equality_compares_numbers_by_value
        PASS [   0.012s] (104/181) kiana-durable harness::json::tests::records_merge_leaf_by_leaf_and_drop_removed_keys
        PASS [   0.011s] (105/181) kiana-durable harness::json::tests::utf16_lengths_guard_the_append
        PASS [   0.014s] (106/181) kiana-durable harness::live::tests::finish_slot_keeps_the_status_and_drops_progress
        PASS [   0.015s] (107/181) kiana-durable harness::live::tests::compaction_statuses_stay_in_order_and_leave_a_failure
        PASS [   0.013s] (108/181) kiana-durable harness::live::tests::live_doc_checkpoints_exactly_while_nothing_runs
        PASS [   0.013s] (109/181) kiana-durable harness::live::tests::live_state_round_trips_its_document_shape
        PASS [   0.011s] (110/181) kiana-durable harness::live::tests::nested_tool_slot_serializes_in_ts_construction_order
        PASS [   0.013s] (111/181) kiana-durable harness::live::tests::nested_slots_are_binary_searched_in_task_order
        PASS [   0.014s] (112/181) kiana-durable harness::live::tests::nested_slot_summary_serializes_its_fields
        PASS [   0.011s] (113/181) kiana-durable harness::live::tests::remove_nested_slots_removes_children_transitively
        PASS [   0.012s] (114/181) kiana-durable harness::live::tests::tool_slot_finds_model_and_nested_slots
        PASS [   0.011s] (115/181) kiana-durable harness::partial_changes::tests::a_text_block_is_not_tracked_as_a_tool_call
        PASS [   0.014s] (116/181) kiana-durable harness::partial_changes::tests::a_non_object_argument_root_stops_tracking
        PASS [   0.010s] (117/181) kiana-durable harness::partial_changes::tests::collects_text_deltas_and_plans_an_append
        PASS [   0.010s] (118/181) kiana-durable harness::partial_changes::tests::restore_puts_taken_changes_back_in_front
        PASS [   0.013s] (119/181) kiana-durable harness::partial_changes::tests::text_content_block_type_is_stable
        PASS [   0.011s] (120/181) kiana-durable harness::partial_changes::tests::text_end_drops_pending_text
        PASS [   0.012s] (121/181) kiana-durable harness::partial_changes::tests::tool_call_arguments_follow_the_parser_changes
        PASS [   0.011s] (122/181) kiana-durable harness::prompt::tests::a_deleted_then_readded_section_appends
        PASS [   0.010s] (123/181) kiana-durable harness::prompt::tests::a_minimal_patch_never_touches_a_proto_section
        PASS [   0.012s] (124/181) kiana-durable harness::prompt::tests::a_different_order_rewrites_every_section
        PASS [   0.013s] (125/181) kiana-durable harness::prompt::tests::an_order_change_rewrites_every_tool
        PASS [   0.012s] (126/181) kiana-durable harness::prompt::tests::an_unchanged_plan_is_empty
        PASS [   0.012s] (127/181) kiana-durable harness::prompt::tests::from_entries_patches_keep_an_own_proto_key
        PASS [   0.012s] (128/181) kiana-durable harness::prompt::tests::replay_sets_deletes_and_reappends
        PASS [   0.014s] (129/181) kiana-durable harness::prompt::tests::sections_replay_and_plan_in_js_object_key_order
        PASS [   0.013s] (130/181) kiana-durable harness::prompt::tests::the_first_plan_is_a_baseline_that_omits_retained_system_entries
        PASS [   0.013s] (131/181) kiana-durable harness::prompt::tests::tool_changes_serialize_removed_before_added
        PASS [   0.016s] (132/181) kiana-durable harness::prompt::tests::tool_changes_ride_on_the_last_planned_entry
        PASS [   0.013s] (133/181) kiana-durable harness::prompt::tests::without_a_head_a_patch_only_lists_changes
        PASS [   0.018s] (134/181) kiana-durable harness::provider::tests::a_snapshot_without_a_string_session_id_yields_none
        PASS [   0.012s] (135/181) kiana-durable harness::provider::tests::provider_state_serializes_as_camel_case
        PASS [   0.016s] (136/181) kiana-durable harness::provider::tests::every_initial_value_is_a_fresh_identity
        PASS [   0.014s] (137/181) kiana-durable harness::provider::tests::the_doc_is_latest_initial_and_always_checkpoints
        PASS [   0.012s] (138/181) kiana-durable harness::telemetry::tests::report_event_carries_the_shared_report_attributes
        PASS [   0.010s] (139/181) kiana-durable harness::telemetry::tests::schema_matches_the_ts_vocabulary
        PASS [   0.035s] (140/181) kiana-durable harness::record_store::serialization_tests::stored_record_uses_javascript_property_order
        PASS [   0.035s] (141/181) kiana-durable harness::record_store::tests::records_survive_a_new_store_instance
        PASS [   0.010s] (142/181) kiana-durable harness::tool::tests::fallback_result_names_every_terminal_status
        PASS [   0.010s] (143/181) kiana-durable harness::tool::tests::json_equal_matches_js_number_semantics
        PASS [   0.010s] (144/181) kiana-durable harness::tool::tests::nested_call_keys_follow_the_ts_rules
        PASS [   0.010s] (145/181) kiana-durable harness::tool::tests::structured_output_errors_match_the_ts_text
        PASS [   0.051s] (146/181) kiana-durable harness::record_store::tests::compare_and_swap_is_versioned_and_update_is_atomic
        PASS [   0.009s] (147/181) kiana-durable harness::tool::tests::utf16_suffix_slices_by_code_units
        PASS [   0.009s] (148/181) kiana-durable harness::usage::tests::add_usage_adds_every_counter_and_only_reported_optionals
        PASS [   0.009s] (149/181) kiana-durable harness::usage::tests::add_usage_saturates_counter_overflow
        PASS [   0.009s] (150/181) kiana-durable harness::usage::tests::add_usage_state_inserts_then_adds_per_bucket
        PASS [   0.009s] (151/181) kiana-durable harness::usage::tests::counter_keys_are_ordinary_keys
        PASS [   0.010s] (152/181) kiana-durable harness::usage::tests::json_form_adds_to_a_negative_stored_counter
        PASS [   0.009s] (153/181) kiana-durable harness::usage::tests::json_form_matches_the_typed_form
        PASS [   0.010s] (154/181) kiana-durable harness::usage::tests::the_doc_starts_with_two_empty_buckets
        PASS [   0.014s] (155/181) kiana-durable harness::usage::tests::json_form_keeps_unknown_keys
        PASS [   0.011s] (156/181) kiana-durable harness::util::tests::an_abort_racing_the_subscription_still_settles_the_waiter
        PASS [   0.011s] (157/181) kiana-durable harness::util::tests::an_already_aborted_context_rejects_at_once
        PASS [   0.011s] (158/181) kiana-durable harness::util::tests::rejects_all_with_the_same_message
        PASS [   0.011s] (159/181) kiana-durable harness::util::tests::cancellation_settles_a_pending_waiter_and_removes_it
        PASS [   0.013s] (160/181) kiana-durable harness::util::tests::resolves_every_waiter_of_a_key_once
        PASS [   0.011s] (161/181) kiana-durable harness::util::tests::scan_all_collects_every_page_in_order
        PASS [   0.009s] (162/181) kiana-durable search::tests::tokenizer_splits_camel_case_and_stems
        PASS [   0.012s] (163/181) kiana-durable search::tests::ranks_matching_documents
        PASS [   0.011s] (164/181) kiana-durable session::session::watch::tests::a_replaced_watch_value_is_released
        PASS [   0.010s] (165/181) kiana-durable storage::memory::tests::address_keys_match_typescript_json_stringify
        PASS [   0.013s] (166/181) kiana-durable storage::memory::tests::prepare_commit_applies_an_explicit_sequence
        PASS [   0.012s] (167/181) kiana-durable storage::memory::tests::prepare_commit_rejects_sequences_beyond_the_safe_integer_range
        PASS [   0.010s] (168/181) kiana-durable storage::sqlite::migrations::tests::current_version_matches_the_last_migration
        PASS [   0.011s] (169/181) kiana-durable storage::sqlite::migrations::tests::prefix_changes_every_rendered_identifier
        PASS [   0.011s] (170/181) kiana-durable storage::sqlite::migrations::tests::versions_are_contiguous_and_statement_counts_are_stable
        PASS [   0.010s] (171/181) kiana-durable storage::sqlite::schema::tests::an_empty_prefix_is_rejected_like_the_reference
        PASS [   0.009s] (172/181) kiana-durable storage::sqlite::schema::tests::default_schema_uses_the_unprefixed_names
        PASS [   0.012s] (173/181) kiana-durable storage::sqlite::schema::tests::prefix_is_concatenated_to_every_identifier
        PASS [   0.010s] (174/181) kiana-durable testing::env_conformance::tests::list_files_guard_keeps_other_errors_verbatim
        PASS [   0.012s] (175/181) kiana-durable storage::sqlite::schema::tests::rejects_invalid_and_reserved_prefixes_with_the_chord_messages
        PASS [   0.010s] (176/181) kiana-durable testing::env_conformance::tests::list_files_guard_uses_the_typescript_message_for_unimplemented_environments
        PASS [   0.009s] (177/181) kiana-durable tools::image::tests::base64_length_matches_ceil_rule
        PASS [   0.014s] (178/181) kiana-durable tools::image::tests::base64_matches_reference_for_every_remainder
        PASS [   0.013s] (179/181) kiana-durable truncate::tests::format_size_matches_js_to_fixed
        PASS [   0.010s] (180/181) kiana-durable truncate::tests::utf8_byte_length_counts_bytes
        PASS [   0.009s] (181/181) kiana-durable types::tests::shared_draft_edits_leave_existing_snapshots_owned
────────────
     Summary [   0.604s] 181 tests run: 181 passed, 0 skipped
```

</details>

<details>
<summary><code>python3 scripts/check_architecture.py --check-ratchet --check-serde</code></summary>

```text
[PASS] ratchet (scanned_files=1806, baseline_entries=512, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1806)
Architecture checks: PASS (2/2)
```

</details>

## 补充集成验证

带 SQLite 的四个集成目标首次运行退出 101。原仓库的 `crates/kiana-durable/tests/sqlite_storage.rs:137` 初始化 `EntryRecord` 时缺少 `key_order` 字段，触发 `E0063`。已用只读 Git 检查确认，当前提交中的夹具同样缺字段，且当时的类型已要求该字段。

<details>
<summary><code>cargo nextest run -p kiana-durable --features sqlite --test storage_conformance --test memory_storage --test jsonl_storage --test sqlite_storage --test-threads 4</code></summary>

```text
    Blocking waiting for file lock on build directory
   Compiling hashlink v0.12.2
   Compiling rusqlite v0.41.0
   Compiling kiana-chord v0.1.0 (/home/ctyun/code/kiana/crates/kiana-chord)
   Compiling kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
error[E0063]: missing field `key_order` in initializer of `EntryRecord`
   --> crates/kiana-durable/tests/sqlite_storage.rs:137:5
    |
137 |     EntryRecord {
    |     ^^^^^^^^^^^ missing `key_order`

For more information about this error, try `rustc --explain E0063`.
error: could not compile `kiana-durable` (test "sqlite_storage") due to 1 previous error
warning: build failed, waiting for other jobs to finish...
error: command `/home/ctyun/.rustup/toolchains/stable-x86_64-unknown-linux-gnu/bin/cargo '--color=auto' test --no-run '--message-format=json-render-diagnostics' '--package=kiana-durable' '--test=storage_conformance' '--test=memory_storage' '--test=jsonl_storage' '--test=sqlite_storage' '--features=sqlite'` exited with code 101
```

</details>

单独执行其余三个集成目标退出 0，77 项运行，77 项通过，0 项跳过。覆盖 26 个标题与顺序、runner 注册、adopt 可见性断言、内存存储测试，以及 JSONL 的普通与跨重开一致性套件。

<details>
<summary><code>cargo nextest run -p kiana-durable --features sqlite --test storage_conformance --test memory_storage --test jsonl_storage --test-threads 4</code></summary>

```text
    Finished `test` profile [unoptimized] target(s) in 0.40s
────────────
 Nextest run ID 14837a05-3198-46f1-a16b-3ac0b7ba5b75 with nextest profile: default
    Starting 77 tests across 3 binaries
        PASS [   0.014s] ( 1/77) kiana-durable::jsonl_storage fails_open_when_confirmed_sidecar_data_is_missing
        PASS [   0.017s] ( 2/77) kiana-durable::jsonl_storage appends_later_deltas_to_the_replacement_sidecar_after_a_current_only_base
        PASS [   0.016s] ( 3/77) kiana-durable::jsonl_storage never_reclaims_rewindable_document_history_including_after_a_base_and_retirement
        PASS [   0.013s] ( 4/77) kiana-durable::jsonl_storage opens_through_the_node_adapter
        PASS [   0.018s] ( 5/77) kiana-durable::jsonl_storage orders_multiple_live_task_replacements_in_one_sidecar_by_commit_ordinal
        PASS [   0.132s] ( 6/77) kiana-durable::jsonl_storage defers_reclamation_after_authorizing_main_flush_failure
        PASS [   0.165s] ( 7/77) kiana-durable::jsonl_storage keeps_a_committed_base_usable_after_reclaim_temp_flush_failure
        PASS [   0.038s] ( 8/77) kiana-durable::jsonl_storage poisons_after_append_failure_and_recovers_only_confirmed_state
        PASS [   0.015s] ( 9/77) kiana-durable::jsonl_storage publishes_every_commit_before_reclaiming_current_only_document_and_terminal_task_sidecars
        PASS [   0.015s] (10/77) kiana-durable::jsonl_storage reclaims_retired_task_session_and_latest_conversation_document_sidecars
        PASS [   0.176s] (11/77) kiana-durable::jsonl_storage passes_the_shared_storage_conformance_suite
        PASS [   0.019s] (12/77) kiana-durable::jsonl_storage recovers_document_retirement_reclamation_across_remove_failures
        PASS [   0.036s] (13/77) kiana-durable::jsonl_storage recovers_a_committed_base_across_reclaim_write_and_rename_failures
        PASS [   0.073s] (14/77) kiana-durable::jsonl_storage poisons_after_flush_failure_and_never_writes_a_marker
        PASS [   0.021s] (15/77) kiana-durable::jsonl_storage recovers_terminal_task_reclamation_across_remove_failures
        PASS [   0.014s] (16/77) kiana-durable::jsonl_storage rejects_malformed_complete_main_and_sidecar_lines
        PASS [   0.017s] (17/77) kiana-durable::jsonl_storage rejects_a_confirmed_record_after_an_unconfirmed_sidecar_record
        PASS [   0.017s] (18/77) kiana-durable::jsonl_storage rejects_non_increasing_main_commit_sequences
        PASS [   0.015s] (19/77) kiana-durable::jsonl_storage rejects_structurally_invalid_confirmed_document_content
        PASS [   0.015s] (20/77) kiana-durable::jsonl_storage removes_a_complete_plus_torn_unconfirmed_multi_record_sidecar_append
        PASS [   0.019s] (21/77) kiana-durable::jsonl_storage removes_complete_unconfirmed_sidecar_tails_without_resurrecting_terminal_tasks
        PASS [   0.014s] (22/77) kiana-durable::jsonl_storage serializes_the_complete_candidate_before_io_and_leaves_preparation_failures_usable
        PASS [   0.016s] (23/77) kiana-durable::jsonl_storage truncates_torn_utf8_tails_at_exact_byte_offsets_and_reuses_the_unconfirmed_sequence
        PASS [   0.017s] (24/77) kiana-durable::jsonl_storage writes_fork_copied_document_content_in_the_ts_copy_literal_key_order
        PASS [   0.009s] (25/77) kiana-durable::memory_storage adopts_a_durable_commit_once_before_resolving_and_never_a_failed_one
        PASS [   0.018s] (26/77) kiana-durable::jsonl_storage writes_the_documented_main_and_sidecar_line_format
        PASS [   0.009s] (27/77) kiana-durable::memory_storage commits_mixed_table_writes_atomically_and_rolls_all_of_them_back_on_failure
        PASS [   0.009s] (28/77) kiana-durable::memory_storage continues_an_entry_cursor_below_its_last_item_after_a_newer_commit
        PASS [   0.009s] (29/77) kiana-durable::memory_storage copies_stored_document_bases_independently_and_rejects_ambiguous_sources
        PASS [   0.013s] (30/77) kiana-durable::memory_storage detaches_prototype_like_json_keys_without_changing_object_prototypes
        PASS [   0.012s] (31/77) kiana-durable::memory_storage detaches_retained_writes_and_every_returned_record
        PASS [   0.079s] (32/77) kiana-durable::jsonl_storage syncs_the_marker_before_acknowledging_each_durable_commit
        PASS [   0.013s] (33/77) kiana-durable::memory_storage does_not_expose_retained_state_through_a_prepared_commit
        PASS [   0.013s] (34/77) kiana-durable::memory_storage document_materializing_a_non_object_root_reports_the_type_boundary
        PASS [   0.012s] (35/77) kiana-durable::memory_storage filters_and_pages_conversations_by_durable_owner_edges
        PASS [   0.011s] (36/77) kiana-durable::memory_storage indexes_entries_committed_out_of_id_order
        PASS [   0.012s] (37/77) kiana-durable::memory_storage indexes_logical_addresses_and_exact_scope_scans_independently
        PASS [   0.011s] (38/77) kiana-durable::memory_storage keeps_document_lifecycle_failures_atomic_and_gives_create_plus_retire_an_empty_lifetime
        PASS [   0.012s] (39/77) kiana-durable::memory_storage keeps_an_explicit_json_null_document_key_distinct_from_an_absent_one
        PASS [   0.015s] (40/77) kiana-durable::memory_storage indexes_request_ids_per_conversation_and_replaces_complete_submission_records
        PASS [   0.010s] (41/77) kiana-durable::memory_storage keeps_one_global_record_id_namespace_and_rejects_exhausted_id_minting
        PASS [   0.015s] (42/77) kiana-durable::memory_storage keeps_indexed_string_identities_lossless
        PASS [   0.014s] (43/77) kiana-durable::memory_storage paginates_conversations_by_opaque_cursor_in_ascending_id_order
        PASS [   0.013s] (44/77) kiana-durable::memory_storage reads_a_fork_chain_whose_parent_was_never_committed_like_typescript
        PASS [   0.010s] (45/77) kiana-durable::memory_storage rejects_a_document_delta_without_ops_like_typescript
        PASS [   0.013s] (46/77) kiana-durable::memory_storage reconstructs_rewindable_documents_and_preserves_half_open_incarnations
        PASS [   0.013s] (47/77) kiana-durable::memory_storage rejects_every_operation_after_close
        PASS [   0.010s] (48/77) kiana-durable::memory_storage replaces_complete_task_records_and_pages_filtered_task_scans
        PASS [   0.011s] (49/77) kiana-durable::memory_storage reserves_id_1_for_the_immutable_root_conversation
        PASS [   0.011s] (50/77) kiana-durable::memory_storage rolls_back_record_tables_and_secondary_indexes_when_a_document_command_fails
        PASS [   0.012s] (51/77) kiana-durable::memory_storage scans_deep_fork_history_newest_first_through_every_ancestor_cap
        PASS [   0.011s] (52/77) kiana-durable::memory_storage scans_tables_in_either_id_order_and_continues_a_cursor_in_its_order
        PASS [   0.010s] (53/77) kiana-durable::memory_storage scans_with_limit_zero_and_matching_rows_fail_like_typescript
        PASS [   0.010s] (54/77) kiana-durable::memory_storage stores_and_scans_sleeping_tasks_by_status
        PASS [   0.010s] (55/77) kiana-durable::memory_storage stores_owners_and_scans_waiting_and_completing_tasks_by_status
        PASS [   0.010s] (56/77) kiana-durable::memory_storage uses_bases_for_version_transitions_and_rejects_historical_reads_of_current_only_documents
        PASS [   0.012s] (57/77) kiana-durable::memory_storage stores_passive_write_submissions_without_input_only_lifecycle_states
        PASS [   0.012s] (58/77) kiana-durable::storage_conformance adopt_case_passes_when_the_batch_is_visible_at_adopt
        PASS [   0.013s] (59/77) kiana-durable::storage_conformance adopt_case_rejects_a_batch_published_only_after_resolving
        PASS [   0.010s] (60/77) kiana-durable::storage_conformance benchmark_tables_match_typescript
        PASS [   0.011s] (61/77) kiana-durable::storage_conformance benchmark_scales_and_record_counts_match_typescript
        PASS [   0.012s] (62/77) kiana-durable::storage_conformance env_case_rejects_a_reader_that_reports_invalid_for_an_aborted_context
        PASS [   0.012s] (63/77) kiana-durable::storage_conformance env_cases_assert_aborted_reads_and_file_kinds_like_typescript
        PASS [   0.047s] (64/77) kiana-durable::memory_storage streams_long_document_tails_across_root_replacement_deltas
        PASS [   0.009s] (65/77) kiana-durable::storage_conformance expect_adapter_forwards_to_expect_like
        PASS [   0.010s] (66/77) kiana-durable::storage_conformance env_conformance_exposes_typescript_titles_and_watch_timeouts
        PASS [   0.012s] (67/77) kiana-durable::storage_conformance env_conformance_gates_list_files_and_symlink_cases
        PASS [   0.009s] (68/77) kiana-durable::storage_conformance panic_assertions_accept_matching_values_and_panic_on_mismatch
        PASS [   0.011s] (69/77) kiana-durable::storage_conformance panic_expect_rejects_checks_the_error_message
        PASS [   0.009s] (70/77) kiana-durable::storage_conformance read_benchmarks_keep_the_absent_record_sentinels
        PASS [   0.009s] (71/77) kiana-durable::storage_conformance runner_registration_forwards_titles_and_timeouts
        PASS [   0.011s] (72/77) kiana-durable::storage_conformance read_benchmarks_propagate_storage_errors_instead_of_sentinel_results
        PASS [   0.012s] (73/77) kiana-durable::storage_conformance seeding_write_benchmark_writes_baseline_entries
        PASS [   0.010s] (74/77) kiana-durable::storage_conformance storage_conformance_exposes_typescript_titles_in_order
        PASS [   0.070s] (75/77) kiana-durable::storage_conformance seeding_storage_benchmark_writes_the_documented_dataset
        PASS [   0.120s] (76/77) kiana-durable::storage_conformance seeding_storage_benchmark_without_a_scale_uses_the_timing_scale
        PASS [   1.555s] (77/77) kiana-durable::jsonl_storage passes_the_shared_storage_conformance_suite_across_reopen
────────────
     Summary [   1.604s] 77 tests run: 77 passed, 0 skipped
```

</details>

SQLite 补充验证使用 `/tmp` 中的夹具副本，只按已有内存和 JSONL 夹具的做法补上 `key_order: None`。通过 Cargo 的详细编译输出取得同一套 Rust 编译参数和依赖，由 `rustc` 编译该副本，再用 4 个线程运行测试二进制。临时验证退出 0，18 项通过，包括 SQLite 的普通与跨重开一致性套件。仓库夹具仍可复现原生构建错误。

<details>
<summary><code>临时 SQLite 夹具的编译与测试输出</code></summary>

```text
Compile temporary sqlite_storage.rs with key_order: None against the Cargo-built artifacts.
rustc exit code: 0

running 18 tests
test fails_the_commit_like_the_driver_when_revision_content_is_missing ... ok
test keeps_representative_row_and_document_storage_bounded ... ok
test namespaces_tables_and_indexes_with_a_prefix_across_reopen ... ok
test applies_revision_content_like_the_reference_and_reports_its_errors ... ok
test persists_records_sequence_allocation_and_global_id_allocation_across_reopen ... ok
test auto_checkpoints_wal_frames_and_truncates_the_wal_on_close ... ok
test reconstructs_recent_and_ancient_rewindable_points_after_reopen ... ok
test reclaims_current_only_revisions_only_after_a_base_or_retirement ... ok
test rejects_an_invalid_prefix_before_creating_the_database ... ok
test rejects_a_document_whose_required_base_is_missing ... ok
test rejects_persisted_metadata_corruption_on_reopen ... ok
test replays_detached_root_replacements_and_follow_up_edits_while_rejecting_corrupt_operations ... ok
test rolls_sql_rows_and_sequence_allocation_back_as_one_transaction ... ok
test reuses_pages_released_by_current_only_checkpoints ... ok
test stores_decoded_operations_like_the_reference ... ok
test uses_indexes_for_exact_addresses_exact_scopes_entry_history_and_document_revision_tails ... ok
test passes_the_shared_storage_conformance_suite ... ok
test passes_the_shared_storage_conformance_suite_across_reopen ... ok

test result: ok. 18 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.34s
```

</details>
