# W7-P11 会话模块拆分结果

2026 年 12 月 2 日完成。指定的五条验收命令全部通过。原 `session.rs` 的 3,685 行拆为 13 个生产文件和 1 个纯测试文件。最长生产文件为 488 行，最长生产函数为 116 行。

## 拆分与等价性

- `session/mod.rs` 保存会话共享状态和原模块导出。`line.rs` 负责 FIFO 票据与派发，`commit.rs` 负责立即提交和事务宿主，`deferred.rs` 负责延迟写入，`publication.rs` 负责遥测和提交发布。其余模块分别处理会话生命周期、受保护的 Storage、文档缓存、watch 订阅与投递、上下文、构造和 trait 适配。
- 保留 `kiana_durable::session::session::*`、`kiana_durable::session::*` 及 crate 根原有导出。对比拆分前磁盘副本，原 66 项公开声明均可对应。用独立 Rust 编译验证了 29 个原模块公开名称可从两个原路径导入，并验证了 crate 根的会话相关 trait 导入。跨文件调用所需的新增可见性限定在原会话子模块内。
- 两个超长函数分别提取采纳结果校验和表变更收集。立即提交仍在同一个票据内完成存储、校验采纳、释放 hold、触碰文档缓存和同步发布。表变更仍按写入顺序收集，内部观察者仍在宿主提交监听器之前执行。FIFO 取票时机、延迟写入、失败闩锁、关闭和恢复流程均按原逻辑迁移。
- 拆分使用修改前的磁盘文件作为基准。保留已有的 `Watch::value` 按值返回、旧快照释放行为、相关注释和回归测试。`tests.rs` 由 `watch.rs` 加载，可直接核验私有 watch 状态。会话文档中的文件描述已随目录结构更新，三个跨文件文档链接由文档构建所需的导入解析。
- 修改范围为 `crates/kiana-durable/src/session/` 下旧会话文件、拆分目录、父模块文档和本报告。根 `Cargo.toml`、`Cargo.lock` 及 crate 的 `Cargo.toml` 哈希与任务开始时相同。未执行 Git 写操作，未添加依赖。本次新文件的禁用 `serde_json` 序列化调用检查为 0。

## 行数核验

文件按物理行计数，函数跨度由仓库架构脚本测量。拆分目录的架构核验覆盖 14 个文件，纯测试文件豁免生产限制。

| 文件 | 物理行数 | 最长生产函数 |
| --- | ---: | ---: |
| `api.rs` | 116 | 11 |
| `commit.rs` | 407 | 116 |
| `context.rs` | 95 | 14 |
| `deferred.rs` | 295 | 102 |
| `document_watch.rs` | 213 | 109 |
| `documents.rs` | 488 | 56 |
| `lifecycle.rs` | 341 | 48 |
| `line.rs` | 217 | 37 |
| `mod.rs` | 332 | 11 |
| `options.rs` | 292 | 88 |
| `publication.rs` | 275 | 93 |
| `storage.rs` | 362 | 46 |
| `tests.rs` | 58 | 纯测试 |
| `watch.rs` | 408 | 74 |

## 指定验收命令与输出

运行环境使用 rustc 1.99.1、Cargo 1.99.1 和 cargo-nextest 0.9.151。五条命令均在仓库根目录按以下环境执行。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

### 1. 格式

```bash
cargo fmt -p kiana-durable -- --check
```

退出码 0。标准输出与标准错误均为空。

### 2. 全目标编译

```bash
cargo check -p kiana-durable --all-targets
```

退出码 0。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 27.20s
```

### 3. 严格 rustdoc

```bash
RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-durable --no-deps
```

退出码 0。

```text
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.44s
   Generated /data/cargo-target/doc/kiana_durable/index.html
```

### 4. 库单元测试

```bash
cargo nextest run -p kiana-durable --lib --test-threads 4
```

退出码 0。回归测试及测试汇总如下。

```text
PASS [   0.010s] (163/181) kiana-durable session::session::watch::tests::a_replaced_watch_value_is_released
Summary [   0.537s] 181 tests run: 181 passed, 0 skipped
```

<details>
<summary>完整 Nextest 输出</summary>

```text
   Compiling kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
    Finished `test` profile [unoptimized] target(s) in 10.60s
────────────
 Nextest run ID 5852b0c3-9a59-4fb8-9b60-9a5e4838fd53 with nextest profile: default
    Starting 181 tests across 1 binary
        PASS [   0.010s] (  1/181) kiana-durable env::decode::tests::starts_with_bom_checks_three_bytes
        PASS [   0.011s] (  2/181) kiana-durable env::line_scan::tests::empty_selection_past_the_end
        PASS [   0.011s] (  3/181) kiana-durable env::decode::tests::stream_decoder_keeps_non_leading_bom
        PASS [   0.015s] (  4/181) kiana-durable env::decode::tests::drops_a_leading_bom_once
        PASS [   0.009s] (  5/181) kiana-durable env::line_scan::tests::rejects_invalid_ranges
        PASS [   0.009s] (  6/181) kiana-durable env::line_scan::tests::skips_a_leading_bom
        PASS [   0.010s] (  7/181) kiana-durable env::line_scan::tests::scans_simple_file
        PASS [   0.010s] (  8/181) kiana-durable env::node::node_tests::formats_spawn_errors_like_node
        PASS [   0.012s] (  9/181) kiana-durable env::node::node_tests::formats_io_errors_like_node
        PASS [   0.013s] ( 10/181) kiana-durable env::node::node_tests::keeps_file_urls_that_node_rejects_as_relative_paths
        PASS [   0.021s] ( 11/181) kiana-durable env::node::node_tests::fails_rather_than_silently_losing_a_requested_spill
        PASS [   0.011s] ( 12/181) kiana-durable env::node::node_tests::legacy_wsl_bash_paths_run_commands_over_stdin
        PASS [   0.011s] ( 13/181) kiana-durable env::node::node_tests::maps_a_flush_failure_like_node
        PASS [   0.015s] ( 14/181) kiana-durable env::node::node_tests::mkdtemp_appends_random_characters_to_the_joined_prefix
        PASS [   0.014s] ( 15/181) kiana-durable env::node::node_tests::mkdtemp_errors_report_the_candidate_path
        PASS [   0.011s] ( 16/181) kiana-durable env::node::node_tests::plain_bash_paths_use_the_argv_transport
        PASS [   0.011s] ( 17/181) kiana-durable env::node::node_tests::resolves_a_relative_cwd_against_the_process_cwd
        PASS [   0.010s] ( 18/181) kiana-durable env::node::node_tests::tmpdir_follows_libuvs_environment_order
        PASS [   0.014s] ( 19/181) kiana-durable env::node::node_tests::selects_command_transport_for_legacy_wsl_bash_paths
        PASS [   0.010s] ( 20/181) kiana-durable env::node_watch::tests::flush_errors_use_node_messages_without_a_path_field
        PASS [   0.012s] ( 21/181) kiana-durable env::node_watch::tests::a_missing_native_watcher_switches_to_polling
        PASS [   0.012s] ( 22/181) kiana-durable env::node_watch::tests::only_create_modify_and_remove_events_match_fs_watch
        PASS [   0.014s] ( 23/181) kiana-durable env::node_watch::tests::sorts_reported_paths_in_utf16_code_unit_order
        PASS [   0.015s] ( 24/181) kiana-durable env::node_watch::tests::scan_errors_keep_the_failing_target_path
        PASS [   0.013s] ( 25/181) kiana-durable env::path::posix::tests::basename_examples
        PASS [   0.012s] ( 26/181) kiana-durable env::path::posix::tests::dirname_examples
        PASS [   0.034s] ( 27/181) kiana-durable env::node_watch::tests::the_driver_keeps_polling_after_the_native_watcher_is_dropped
        PASS [   0.010s] ( 28/181) kiana-durable env::path::posix::tests::join_examples
        PASS [   0.012s] ( 29/181) kiana-durable env::path::posix::tests::is_absolute_examples
        PASS [   0.010s] ( 30/181) kiana-durable env::path::posix::tests::normalize_examples
        PASS [   0.009s] ( 31/181) kiana-durable env::path::win32::tests::basename_examples
        PASS [   0.008s] ( 32/181) kiana-durable env::path::win32::tests::dirname_examples
        PASS [   0.009s] ( 33/181) kiana-durable env::path::win32::tests::is_absolute_examples
        PASS [   0.009s] ( 34/181) kiana-durable env::path::win32::tests::normalize_examples
        PASS [   0.010s] ( 35/181) kiana-durable env::path::win32::tests::join_examples
        PASS [   0.011s] ( 36/181) kiana-durable env::path::win32::tests::relative_examples
        PASS [   0.011s] ( 37/181) kiana-durable harness::agent::tests::a_renaming_wrapper_is_reported_and_dropped
        PASS [   0.011s] ( 38/181) kiana-durable harness::agent::tests::a_throwing_wrapper_drops_its_target_and_reports_the_extension
        PASS [   0.012s] ( 39/181) kiana-durable harness::agent::tests::a_wrapper_without_a_target_does_nothing
        PASS [   0.011s] ( 40/181) kiana-durable harness::agent::tests::apply_change_sets_clears_and_ignores
        PASS [   0.012s] ( 41/181) kiana-durable harness::agent::tests::agent_hooks_follow_extension_order
        PASS [   0.011s] ( 42/181) kiana-durable harness::agent::tests::extension_edits_keep_only_present_keys
        PASS [   0.011s] ( 43/181) kiana-durable harness::agent::tests::instructions_are_appended_as_the_last_section
        PASS [   0.011s] ( 44/181) kiana-durable harness::agent::tests::defaults_match_the_ts_constants
        PASS [   0.087s] ( 45/181) kiana-durable env::path::golden::node_path_corpus
        PASS [   0.012s] ( 46/181) kiana-durable harness::agent::tests::model_tools_edit_loads_deferred_tools_in_add_order
        PASS [   0.011s] ( 47/181) kiana-durable harness::agent::tests::resolve_agent_defaults_to_every_installed_extension
        PASS [   0.013s] ( 48/181) kiana-durable harness::agent::tests::partial_retry_and_progress_merge_with_defaults
        PASS [   0.010s] ( 49/181) kiana-durable harness::agent::tests::restart_limit_rounds_down_and_ignores_values_below_one
        PASS [   0.010s] ( 50/181) kiana-durable harness::agent::tests::settings_merge_field_by_field
        PASS [   0.011s] ( 51/181) kiana-durable harness::agent::tests::section_and_tool_extensions_name_the_last_provider_or_wrapper
        PASS [   0.011s] ( 52/181) kiana-durable harness::agent::tests::the_agent_doc_is_rewindable_and_forked_as_of
        PASS [   0.011s] ( 53/181) kiana-durable harness::agent::tests::tools_list_selects_exactly_in_stored_order
        PASS [   0.010s] ( 54/181) kiana-durable harness::compaction::tests::select_cut_picks_the_first_candidate_after_the_budget
        PASS [   0.009s] ( 55/181) kiana-durable harness::compaction::tests::select_cut_rejects_a_user_entry_whose_result_follows
        PASS [   0.009s] ( 56/181) kiana-durable harness::compaction::tests::serialize_conversation_omits_system_and_thinking
        PASS [   0.011s] ( 57/181) kiana-durable harness::compaction::tests::serialize_conversation_prints_tool_calls_with_json_arguments
        PASS [   0.009s] ( 58/181) kiana-durable harness::compaction::tests::slice_end_matches_js_negative_slicing
        PASS [   0.010s] ( 59/181) kiana-durable harness::compaction::tests::simple_stream_options_carries_deferred_and_cache_settings
        PASS [   0.009s] ( 60/181) kiana-durable harness::compaction::tests::summary_failure_names_each_kind
        PASS [   0.010s] ( 61/181) kiana-durable harness::compaction::tests::summary_text_requires_a_clean_stop_with_text
        PASS [   0.011s] ( 62/181) kiana-durable harness::compaction::tests::summary_max_tokens_follows_the_js_math_min
        PASS [   0.009s] ( 63/181) kiana-durable harness::compaction::tests::truncate_keeps_the_js_character_count
        PASS [   0.011s] ( 64/181) kiana-durable harness::compaction::tests::summary_prompt_wraps_the_conversation_and_focus
        PASS [   0.009s] ( 65/181) kiana-durable harness::context::tests::a_system_message_after_an_assistant_stays_in_place
        PASS [   0.010s] ( 66/181) kiana-durable harness::context::tests::a_missing_result_serializes_is_error_before_details
        PASS [   0.010s] ( 67/181) kiana-durable harness::context::tests::a_leading_system_message_is_never_moved
        PASS [   0.011s] ( 68/181) kiana-durable harness::context::tests::a_missing_result_is_synthesized_with_the_call_identity
        PASS [   0.011s] ( 69/181) kiana-durable harness::context::tests::entries_are_typed_by_their_kind_tokens
        PASS [   0.010s] ( 70/181) kiana-durable harness::context::tests::settle_keeps_open_when_the_last_assistant_is_first
        PASS [   0.010s] ( 71/181) kiana-durable harness::context::tests::results_belong_to_the_nearest_assistant
        PASS [   0.010s] ( 72/181) kiana-durable harness::context::tests::settle_moves_everything_before_the_last_assistant
        PASS [   0.010s] ( 73/181) kiana-durable harness::context::tests::the_baseline_system_message_leads_when_only_users_precede_it
        PASS [   0.011s] ( 74/181) kiana-durable harness::context::tests::tool_results_follow_calls_in_call_order
        PASS [   0.011s] ( 75/181) kiana-durable harness::generation::tests::assistant_messages_serialize_without_undefined_members
        PASS [   0.011s] ( 76/181) kiana-durable harness::generation::tests::a_completed_outcome_needs_an_entry_id
        PASS [   0.010s] ( 77/181) kiana-durable harness::generation::tests::stop_reason_names_match_the_ts_literals
        PASS [   0.010s] ( 78/181) kiana-durable harness::generation::tests::hand_over_moves_run_control_only_when_the_task_matches
        PASS [   0.011s] ( 79/181) kiana-durable harness::generation::tests::every_checkpoint_keeps_its_phase_tag_and_camel_case_fields
        PASS [   0.013s] ( 80/181) kiana-durable harness::generation::tests::compaction_failures_read_like_the_ts_ones
        PASS [   0.011s] ( 81/181) kiana-durable harness::generation::tests::the_task_registers_every_phase_it_commits_to
        PASS [   0.011s] ( 82/181) kiana-durable harness::generation::tests::threshold_compaction_blocks_above_the_context_window
        PASS [   0.009s] ( 83/181) kiana-durable harness::generation::tests::threshold_compaction_is_off_without_a_policy_or_a_window
        PASS [   0.012s] ( 84/181) kiana-durable harness::generation::tests::threshold_compaction_counts_planned_entries
        PASS [   0.010s] ( 85/181) kiana-durable harness::generation::tests::threshold_compaction_needs_a_cut
        PASS [   0.012s] ( 86/181) kiana-durable harness::generation::tests::threshold_compaction_runs_in_the_background_below_the_blocking_threshold
        PASS [   0.012s] ( 87/181) kiana-durable harness::inbox::tests::a_head_before_the_active_range_is_stale
        PASS [   0.010s] ( 88/181) kiana-durable harness::inbox::tests::a_queued_reset_is_only_a_self_head_write
        PASS [   0.010s] ( 89/181) kiana-durable harness::inbox::tests::display_only_needs_absent_model_head_and_edits
        PASS [   0.009s] ( 90/181) kiana-durable harness::inbox::tests::pick_input_entry_drops_outer_fields
        PASS [   0.010s] ( 91/181) kiana-durable harness::inbox::tests::items_round_trip
        PASS [   0.010s] ( 92/181) kiana-durable harness::inbox::tests::items_serialize_in_ts_key_order
        PASS [   0.010s] ( 93/181) kiana-durable harness::inbox::tests::the_doc_starts_with_an_empty_queue_and_checkpoints_when_empty
        PASS [   0.009s] ( 94/181) kiana-durable harness::inbox::tests::unknown_modes_are_rejected
        PASS [   0.009s] ( 95/181) kiana-durable harness::inbox::tests::writes_serialize_with_the_entry
        PASS [   0.009s] ( 96/181) kiana-durable harness::json::tests::append_falls_back_to_the_value_when_lengths_disagree
        PASS [   0.010s] ( 97/181) kiana-durable harness::json::tests::appends_text_when_lengths_agree
        PASS [   0.010s] ( 98/181) kiana-durable harness::json::tests::array_strings_are_reassigned_not_appended
        PASS [   0.010s] ( 99/181) kiana-durable harness::json::tests::arrays_grow_item_by_item_and_shrink_whole
        PASS [   0.010s] (100/181) kiana-durable harness::json::tests::equal_values_are_not_rewritten
        PASS [   0.009s] (101/181) kiana-durable harness::json::tests::keep_writes_nothing
        PASS [   0.009s] (102/181) kiana-durable harness::json::tests::missing_members_are_created
        PASS [   0.010s] (103/181) kiana-durable harness::json::tests::js_equality_compares_numbers_by_value
        PASS [   0.010s] (104/181) kiana-durable harness::json::tests::records_merge_leaf_by_leaf_and_drop_removed_keys
        PASS [   0.010s] (105/181) kiana-durable harness::live::tests::finish_slot_keeps_the_status_and_drops_progress
        PASS [   0.010s] (106/181) kiana-durable harness::live::tests::live_doc_checkpoints_exactly_while_nothing_runs
        PASS [   0.010s] (107/181) kiana-durable harness::live::tests::compaction_statuses_stay_in_order_and_leave_a_failure
        PASS [   0.010s] (108/181) kiana-durable harness::json::tests::utf16_lengths_guard_the_append
        PASS [   0.010s] (109/181) kiana-durable harness::live::tests::nested_slot_summary_serializes_its_fields
        PASS [   0.011s] (110/181) kiana-durable harness::live::tests::nested_slots_are_binary_searched_in_task_order
        PASS [   0.011s] (111/181) kiana-durable harness::live::tests::nested_tool_slot_serializes_in_ts_construction_order
        PASS [   0.012s] (112/181) kiana-durable harness::live::tests::live_state_round_trips_its_document_shape
        PASS [   0.010s] (113/181) kiana-durable harness::live::tests::remove_nested_slots_removes_children_transitively
        PASS [   0.010s] (114/181) kiana-durable harness::live::tests::tool_slot_finds_model_and_nested_slots
        PASS [   0.010s] (115/181) kiana-durable harness::partial_changes::tests::a_text_block_is_not_tracked_as_a_tool_call
        PASS [   0.014s] (116/181) kiana-durable harness::partial_changes::tests::a_non_object_argument_root_stops_tracking
        PASS [   0.011s] (117/181) kiana-durable harness::partial_changes::tests::restore_puts_taken_changes_back_in_front
        PASS [   0.011s] (118/181) kiana-durable harness::partial_changes::tests::collects_text_deltas_and_plans_an_append
        PASS [   0.013s] (119/181) kiana-durable harness::partial_changes::tests::text_content_block_type_is_stable
        PASS [   0.010s] (120/181) kiana-durable harness::partial_changes::tests::text_end_drops_pending_text
        PASS [   0.010s] (121/181) kiana-durable harness::prompt::tests::a_deleted_then_readded_section_appends
        PASS [   0.011s] (122/181) kiana-durable harness::partial_changes::tests::tool_call_arguments_follow_the_parser_changes
        PASS [   0.011s] (123/181) kiana-durable harness::prompt::tests::a_different_order_rewrites_every_section
        PASS [   0.011s] (124/181) kiana-durable harness::prompt::tests::a_minimal_patch_never_touches_a_proto_section
        PASS [   0.011s] (125/181) kiana-durable harness::prompt::tests::an_order_change_rewrites_every_tool
        PASS [   0.011s] (126/181) kiana-durable harness::prompt::tests::an_unchanged_plan_is_empty
        PASS [   0.011s] (127/181) kiana-durable harness::prompt::tests::from_entries_patches_keep_an_own_proto_key
        PASS [   0.011s] (128/181) kiana-durable harness::prompt::tests::replay_sets_deletes_and_reappends
        PASS [   0.010s] (129/181) kiana-durable harness::prompt::tests::sections_replay_and_plan_in_js_object_key_order
        PASS [   0.010s] (130/181) kiana-durable harness::prompt::tests::the_first_plan_is_a_baseline_that_omits_retained_system_entries
        PASS [   0.010s] (131/181) kiana-durable harness::prompt::tests::tool_changes_ride_on_the_last_planned_entry
        PASS [   0.010s] (132/181) kiana-durable harness::prompt::tests::tool_changes_serialize_removed_before_added
        PASS [   0.009s] (133/181) kiana-durable harness::provider::tests::a_snapshot_without_a_string_session_id_yields_none
        PASS [   0.010s] (134/181) kiana-durable harness::prompt::tests::without_a_head_a_patch_only_lists_changes
        PASS [   0.009s] (135/181) kiana-durable harness::provider::tests::every_initial_value_is_a_fresh_identity
        PASS [   0.010s] (136/181) kiana-durable harness::provider::tests::provider_state_serializes_as_camel_case
        PASS [   0.012s] (137/181) kiana-durable harness::provider::tests::the_doc_is_latest_initial_and_always_checkpoints
        PASS [   0.011s] (138/181) kiana-durable harness::telemetry::tests::report_event_carries_the_shared_report_attributes
        PASS [   0.032s] (139/181) kiana-durable harness::record_store::serialization_tests::stored_record_uses_javascript_property_order
        PASS [   0.011s] (140/181) kiana-durable harness::telemetry::tests::schema_matches_the_ts_vocabulary
        PASS [   0.033s] (141/181) kiana-durable harness::record_store::tests::records_survive_a_new_store_instance
        PASS [   0.013s] (142/181) kiana-durable harness::tool::tests::fallback_result_names_every_terminal_status
        PASS [   0.011s] (143/181) kiana-durable harness::tool::tests::json_equal_matches_js_number_semantics
        PASS [   0.010s] (144/181) kiana-durable harness::tool::tests::nested_call_keys_follow_the_ts_rules
        PASS [   0.047s] (145/181) kiana-durable harness::record_store::tests::compare_and_swap_is_versioned_and_update_is_atomic
        PASS [   0.009s] (146/181) kiana-durable harness::tool::tests::utf16_suffix_slices_by_code_units
        PASS [   0.011s] (147/181) kiana-durable harness::tool::tests::structured_output_errors_match_the_ts_text
        PASS [   0.009s] (148/181) kiana-durable harness::usage::tests::add_usage_adds_every_counter_and_only_reported_optionals
        PASS [   0.009s] (149/181) kiana-durable harness::usage::tests::add_usage_saturates_counter_overflow
        PASS [   0.010s] (150/181) kiana-durable harness::usage::tests::counter_keys_are_ordinary_keys
        PASS [   0.010s] (151/181) kiana-durable harness::usage::tests::json_form_adds_to_a_negative_stored_counter
        PASS [   0.010s] (152/181) kiana-durable harness::usage::tests::json_form_keeps_unknown_keys
        PASS [   0.013s] (153/181) kiana-durable harness::usage::tests::add_usage_state_inserts_then_adds_per_bucket
        PASS [   0.011s] (154/181) kiana-durable harness::usage::tests::the_doc_starts_with_two_empty_buckets
        PASS [   0.011s] (155/181) kiana-durable harness::usage::tests::json_form_matches_the_typed_form
        PASS [   0.011s] (156/181) kiana-durable harness::util::tests::an_already_aborted_context_rejects_at_once
        PASS [   0.012s] (157/181) kiana-durable harness::util::tests::an_abort_racing_the_subscription_still_settles_the_waiter
        PASS [   0.011s] (158/181) kiana-durable harness::util::tests::cancellation_settles_a_pending_waiter_and_removes_it
        PASS [   0.010s] (159/181) kiana-durable harness::util::tests::resolves_every_waiter_of_a_key_once
        PASS [   0.009s] (160/181) kiana-durable harness::util::tests::scan_all_collects_every_page_in_order
        PASS [   0.011s] (161/181) kiana-durable harness::util::tests::rejects_all_with_the_same_message
        PASS [   0.010s] (162/181) kiana-durable search::tests::tokenizer_splits_camel_case_and_stems
        PASS [   0.010s] (163/181) kiana-durable session::session::watch::tests::a_replaced_watch_value_is_released
        PASS [   0.011s] (164/181) kiana-durable search::tests::ranks_matching_documents
        PASS [   0.011s] (165/181) kiana-durable storage::memory::tests::address_keys_match_typescript_json_stringify
        PASS [   0.009s] (166/181) kiana-durable storage::sqlite::migrations::tests::current_version_matches_the_last_migration
        PASS [   0.011s] (167/181) kiana-durable storage::memory::tests::prepare_commit_rejects_sequences_beyond_the_safe_integer_range
        PASS [   0.010s] (168/181) kiana-durable storage::sqlite::migrations::tests::prefix_changes_every_rendered_identifier
        PASS [   0.011s] (169/181) kiana-durable storage::memory::tests::prepare_commit_applies_an_explicit_sequence
        PASS [   0.009s] (170/181) kiana-durable storage::sqlite::schema::tests::an_empty_prefix_is_rejected_like_the_reference
        PASS [   0.009s] (171/181) kiana-durable storage::sqlite::schema::tests::default_schema_uses_the_unprefixed_names
        PASS [   0.010s] (172/181) kiana-durable storage::sqlite::migrations::tests::versions_are_contiguous_and_statement_counts_are_stable
        PASS [   0.009s] (173/181) kiana-durable storage::sqlite::schema::tests::prefix_is_concatenated_to_every_identifier
        PASS [   0.009s] (174/181) kiana-durable tools::image::tests::base64_length_matches_ceil_rule
        PASS [   0.010s] (175/181) kiana-durable testing::env_conformance::tests::list_files_guard_keeps_other_errors_verbatim
        PASS [   0.011s] (176/181) kiana-durable storage::sqlite::schema::tests::rejects_invalid_and_reserved_prefixes_with_the_chord_messages
        PASS [   0.012s] (177/181) kiana-durable testing::env_conformance::tests::list_files_guard_uses_the_typescript_message_for_unimplemented_environments
        PASS [   0.010s] (178/181) kiana-durable truncate::tests::utf8_byte_length_counts_bytes
        PASS [   0.012s] (179/181) kiana-durable truncate::tests::format_size_matches_js_to_fixed
        PASS [   0.010s] (180/181) kiana-durable types::tests::shared_draft_edits_leave_existing_snapshots_owned
        PASS [   0.013s] (181/181) kiana-durable tools::image::tests::base64_matches_reference_for_every_remainder
────────────
     Summary [   0.537s] 181 tests run: 181 passed, 0 skipped
```

</details>

### 5. 全仓架构 ratchet

```bash
python3 scripts/check_architecture.py --check-ratchet
```

退出码 0。

```text
[PASS] ratchet (scanned_files=1664, baseline_entries=521, data_table_exempt_files=0, data_table_prod_lines=0)
Architecture checks: PASS (1/1)
```

## 补充核验

```bash
cargo clippy -p kiana-durable --all-targets --no-deps --message-format=json
```

退出码 0。按 JSON 诊断的源文件定位去重统计，拆分目录与更新过的父模块合计 0 条警告或错误，其余位置有 71 条去重诊断（`clippy::disallowed_methods` 64 条，`clippy::doc_lazy_continuation` 2 条，`clippy::doc_overindented_list_items` 5 条）。

```bash
cargo nextest run -p kiana-durable \
  --test session_adoption --test session_checkpoints_migrations \
  --test session_deferred_commits --test session_document_retention \
  --test session_record_order --test session_watches \
  --test storage_runtime_boundary --test-threads 4
```

退出码 0。这组集成目标覆盖事务采纳、检查点与迁移、延迟提交、文档保留、记录顺序、watch 和 Storage 运行时边界。

```text
Summary [   0.292s] 70 tests run: 70 passed, 0 skipped
```
