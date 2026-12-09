# W7-P1 结果报告

已将磁盘上的 4,046 行 `crates/kiana-durable/src/types.rs` 拆分为 `src/types/` 下的 19 个生产文件和 1 个纯测试文件。最长生产文件为 `entry_records.rs`，共 517 行。最长生产函数为 66 行。任务书的五条验收命令全部通过。

## 兼容性与变更范围

- 以拆分前的磁盘文件为基线，SHA-256 为 `84a6d7c9cc467094081d2932219c433bb38604fb19c8a5de13b30bb334a813a2`。逐段核对了生产定义、函数、trait impl 和字段顺序。原有 1,044 行注释和 112 个 serde 属性均已保留，跨模块文档链接仅调整目标路径。
- `kiana_durable::types::*` 和 `kiana_durable::*` 继续提供原有公开类型、函数和常量。`types` 保留原有的 `documents`、`entries`、`errors` 和 `tasks` 公开子模块及选择性再导出。原有两个 `pub(crate)` 顶层函数及记录的 `pub(crate)` 方法仍可在 crate 内按原路径使用。两个原私有 JSON 辅助函数使用 `pub(super)` 供 `types` 内的子模块共用。
- 保留既有未提交的 `DocDraft::value() -> JsonObject`、`DocDraft::value_mut() -> DraftWrite<'_>`、`DocDraft::insert`、`DraftWrite` 的 trait 实现，以及按所有权返回值的 `WatchHandle::value() -> T`。持久化记录的字段顺序、判别键、键序提示和显式 JSON `null` 处理均保留。
- 磁盘基线中没有内联 `#[cfg(test)] mod tests`。按要求创建了 `types/tests.rs`，其中一项新回归用例检查共享草稿的写入和已有快照的独立性，并使用两条既有导出路径验证类型兼容。更新了 `storage_runtime_boundary` 集成测试的源码扫描路径，原有断言继续覆盖所有拆分后的生产源文件。同步更新了 crate 文档的旧源码引用。
- 对新目录的 Rust 代码扫描确认，任务书列出的四种 `serde_json` 序列化接口均无调用。根目录清单、锁文件和本 crate 清单的 SHA-256 前后一致。代码变动均在 `kiana-durable` 内，Git 仅用于只读核对。

## 生产文件规模

总行数包含导入和注释。最长函数按架构检查脚本的口径统计，横线表示没有函数体。

| 文件 | 职责 | 总行数 | 最长函数行数 |
| --- | --- | ---: | ---: |
| `conversations.rs` | 会话记录、派生关系与任务所有权 | 41 | — |
| `document_records.rs` | 文档语义、作用域、地址、持久记录及内容 | 467 | 14 |
| `document_targets.rs` | 文档操作目标和类型别名 | 187 | 14 |
| `document_views.rs` | 事务草稿、写入视图及文档 watch 契约 | 220 | 10 |
| `documents.rs` | 文档定义、地址解析、创建和物化 | 366 | 39 |
| `entries.rs` | 类型化条目及内建条目定义 | 194 | 22 |
| `entry_records.rs` | 条目、草稿和上下文编辑的表示与序列化 | 517 | 62 |
| `errors.rs` | 错误类型与错误消息 | 103 | 5 |
| `ids.rs` | 品牌 ID、序号和分配种类 | 160 | 3 |
| `json.rs` | JSON 编解码、显式空值和键序工具 | 116 | 23 |
| `mod.rs` | 模块文档、公开路径与再导出 | 169 | — |
| `reports.rs` | 宿主回调与运行报告类型 | 138 | — |
| `session_contract.rs` | 会话、文档读取与观察的契约 | 117 | — |
| `storage_contract.rs` | 存储接口、批次变更、查询及分页 | 434 | 6 |
| `submissions.rs` | 提交记录、状态与序列化 | 335 | 66 |
| `task_definitions.rs` | 任务定义、阶段和迁移接口 | 120 | 11 |
| `task_records.rs` | 任务记录、状态、结果与所有权 | 321 | 10 |
| `tasks.rs` | 任务定义的公开构造入口 | 17 | 5 |
| `tests.rs` | 共享草稿和拥有型快照的回归用例 | 17 | 测试文件 |
| `transaction_contract.rs` | 事务与类型化条目扩展接口 | 168 | 11 |

## 验收结果

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

表中前五项是任务书命令。补跑三组集成测试，覆盖类型与序列化契约、持久化键序以及源文件的可移植性边界。Clippy 检查覆盖本 crate 的全部目标。

| 命令 | 退出码 | 实际结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-durable -- --check` | 0 | 零格式差异 |
| `cargo check -p kiana-durable --all-targets` | 0 | 全目标编译检查通过 |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-durable --no-deps` | 0 | 文档生成通过，零 rustdoc 警告 |
| `cargo nextest run -p kiana-durable --lib --test-threads 4` | 0 | 181 项通过，0 项跳过 |
| `python3 scripts/check_architecture.py --check-ratchet` | 0 | 通过仓库架构行数检查 |
| `cargo nextest run -p kiana-durable --test types --test session_record_order --test storage_runtime_boundary --test-threads 4` | 0 | 36 项通过，0 项跳过 |
| `cargo clippy -p kiana-durable --all-targets --no-deps` | 0 | `src/types/` 的诊断数为 0 |

Clippy 在拆分目录之外报告 71 条既有警告（按主诊断位置计）。其中 7 条涉及 `harness/telemetry.rs` 和 `tools/edit.rs` 的文档列表缩进，其余来自既有测试或示例的 `serde_json::to_string` 调用。严格 Rustdoc 构建通过，生成的 `types` 文档页面中的草稿、watch 和四个公开子模块链接均指向实际文件。

## 命令输出

以下记录标准输出与标准错误。

Clippy 部分摘录实际目标汇总。

<details>
<summary><code>cargo fmt -p kiana-durable -- --check</code>（退出码 0）</summary>

标准输出和标准错误均为空。

</details>

<details>
<summary><code>cargo check -p kiana-durable --all-targets</code>（退出码 0）</summary>

```text
    Blocking waiting for file lock on build directory
    Checking kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 57s
```

</details>

<details>
<summary><code>RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-durable --no-deps</code>（退出码 0）</summary>

```text
    Blocking waiting for file lock on build directory
 Documenting kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 40s
   Generated /data/cargo-target/doc/kiana_durable/index.html
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-durable --lib --test-threads 4</code>（退出码 0）</summary>

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
    Finished `test` profile [unoptimized] target(s) in 54.44s
────────────
 Nextest run ID dd7ab67e-d496-4107-9091-9532560c2c4c with nextest profile: default
    Starting 181 tests across 1 binary
        PASS [   0.011s] (  1/181) kiana-durable env::line_scan::tests::empty_selection_past_the_end
        PASS [   0.012s] (  2/181) kiana-durable env::decode::tests::starts_with_bom_checks_three_bytes
        PASS [   0.012s] (  3/181) kiana-durable env::decode::tests::stream_decoder_keeps_non_leading_bom
        PASS [   0.014s] (  4/181) kiana-durable env::decode::tests::drops_a_leading_bom_once
        PASS [   0.011s] (  5/181) kiana-durable env::line_scan::tests::skips_a_leading_bom
        PASS [   0.011s] (  6/181) kiana-durable env::line_scan::tests::rejects_invalid_ranges
        PASS [   0.011s] (  7/181) kiana-durable env::line_scan::tests::scans_simple_file
        PASS [   0.011s] (  8/181) kiana-durable env::node::node_tests::formats_spawn_errors_like_node
        PASS [   0.012s] (  9/181) kiana-durable env::node::node_tests::formats_io_errors_like_node
        PASS [   0.022s] ( 10/181) kiana-durable env::node::node_tests::fails_rather_than_silently_losing_a_requested_spill
        PASS [   0.013s] ( 11/181) kiana-durable env::node::node_tests::keeps_file_urls_that_node_rejects_as_relative_paths
        PASS [   0.011s] ( 12/181) kiana-durable env::node::node_tests::legacy_wsl_bash_paths_run_commands_over_stdin
        PASS [   0.013s] ( 13/181) kiana-durable env::node::node_tests::mkdtemp_errors_report_the_candidate_path
        PASS [   0.015s] ( 14/181) kiana-durable env::node::node_tests::maps_a_flush_failure_like_node
        PASS [   0.015s] ( 15/181) kiana-durable env::node::node_tests::mkdtemp_appends_random_characters_to_the_joined_prefix
        PASS [   0.011s] ( 16/181) kiana-durable env::node::node_tests::resolves_a_relative_cwd_against_the_process_cwd
        PASS [   0.016s] ( 17/181) kiana-durable env::node::node_tests::plain_bash_paths_use_the_argv_transport
        PASS [   0.014s] ( 18/181) kiana-durable env::node::node_tests::selects_command_transport_for_legacy_wsl_bash_paths
        PASS [   0.014s] ( 19/181) kiana-durable env::node::node_tests::tmpdir_follows_libuvs_environment_order
        PASS [   0.011s] ( 20/181) kiana-durable env::node_watch::tests::a_missing_native_watcher_switches_to_polling
        PASS [   0.014s] ( 21/181) kiana-durable env::node_watch::tests::flush_errors_use_node_messages_without_a_path_field
        PASS [   0.012s] ( 22/181) kiana-durable env::node_watch::tests::scan_errors_keep_the_failing_target_path
        PASS [   0.013s] ( 23/181) kiana-durable env::node_watch::tests::only_create_modify_and_remove_events_match_fs_watch
        PASS [   0.010s] ( 24/181) kiana-durable env::node_watch::tests::sorts_reported_paths_in_utf16_code_unit_order
        PASS [   0.013s] ( 25/181) kiana-durable env::path::posix::tests::basename_examples
        PASS [   0.012s] ( 26/181) kiana-durable env::path::posix::tests::dirname_examples
        PASS [   0.017s] ( 27/181) kiana-durable env::path::posix::tests::is_absolute_examples
        PASS [   0.035s] ( 28/181) kiana-durable env::node_watch::tests::the_driver_keeps_polling_after_the_native_watcher_is_dropped
        PASS [   0.018s] ( 29/181) kiana-durable env::path::posix::tests::join_examples
        PASS [   0.009s] ( 30/181) kiana-durable env::path::posix::tests::normalize_examples
        PASS [   0.010s] ( 31/181) kiana-durable env::path::win32::tests::basename_examples
        PASS [   0.010s] ( 32/181) kiana-durable env::path::win32::tests::dirname_examples
        PASS [   0.009s] ( 33/181) kiana-durable env::path::win32::tests::is_absolute_examples
        PASS [   0.025s] ( 34/181) kiana-durable env::path::win32::tests::join_examples
        PASS [   0.025s] ( 35/181) kiana-durable env::path::win32::tests::normalize_examples
        PASS [   0.012s] ( 36/181) kiana-durable env::path::win32::tests::relative_examples
        PASS [   0.011s] ( 37/181) kiana-durable harness::agent::tests::a_renaming_wrapper_is_reported_and_dropped
        PASS [   0.012s] ( 38/181) kiana-durable harness::agent::tests::a_throwing_wrapper_drops_its_target_and_reports_the_extension
        PASS [   0.012s] ( 39/181) kiana-durable harness::agent::tests::a_wrapper_without_a_target_does_nothing
        PASS [   0.012s] ( 40/181) kiana-durable harness::agent::tests::agent_hooks_follow_extension_order
        PASS [   0.015s] ( 41/181) kiana-durable harness::agent::tests::apply_change_sets_clears_and_ignores
        PASS [   0.012s] ( 42/181) kiana-durable harness::agent::tests::defaults_match_the_ts_constants
        PASS [   0.011s] ( 43/181) kiana-durable harness::agent::tests::extension_edits_keep_only_present_keys
        PASS [   0.105s] ( 44/181) kiana-durable env::path::golden::node_path_corpus
        PASS [   0.009s] ( 45/181) kiana-durable harness::agent::tests::instructions_are_appended_as_the_last_section
        PASS [   0.013s] ( 46/181) kiana-durable harness::agent::tests::model_tools_edit_loads_deferred_tools_in_add_order
        PASS [   0.010s] ( 47/181) kiana-durable harness::agent::tests::partial_retry_and_progress_merge_with_defaults
        PASS [   0.011s] ( 48/181) kiana-durable harness::agent::tests::resolve_agent_defaults_to_every_installed_extension
        PASS [   0.009s] ( 49/181) kiana-durable harness::agent::tests::restart_limit_rounds_down_and_ignores_values_below_one
        PASS [   0.010s] ( 50/181) kiana-durable harness::agent::tests::section_and_tool_extensions_name_the_last_provider_or_wrapper
        PASS [   0.014s] ( 51/181) kiana-durable harness::agent::tests::tools_list_selects_exactly_in_stored_order
        PASS [   0.014s] ( 52/181) kiana-durable harness::agent::tests::the_agent_doc_is_rewindable_and_forked_as_of
        PASS [   0.017s] ( 53/181) kiana-durable harness::agent::tests::settings_merge_field_by_field
        PASS [   0.017s] ( 54/181) kiana-durable harness::compaction::tests::select_cut_picks_the_first_candidate_after_the_budget
        PASS [   0.010s] ( 55/181) kiana-durable harness::compaction::tests::serialize_conversation_omits_system_and_thinking
        PASS [   0.012s] ( 56/181) kiana-durable harness::compaction::tests::serialize_conversation_prints_tool_calls_with_json_arguments
        PASS [   0.015s] ( 57/181) kiana-durable harness::compaction::tests::select_cut_rejects_a_user_entry_whose_result_follows
        PASS [   0.012s] ( 58/181) kiana-durable harness::compaction::tests::simple_stream_options_carries_deferred_and_cache_settings
        PASS [   0.010s] ( 59/181) kiana-durable harness::compaction::tests::slice_end_matches_js_negative_slicing
        PASS [   0.013s] ( 60/181) kiana-durable harness::compaction::tests::summary_max_tokens_follows_the_js_math_min
        PASS [   0.017s] ( 61/181) kiana-durable harness::compaction::tests::summary_failure_names_each_kind
        PASS [   0.011s] ( 62/181) kiana-durable harness::compaction::tests::summary_prompt_wraps_the_conversation_and_focus
        PASS [   0.012s] ( 63/181) kiana-durable harness::compaction::tests::summary_text_requires_a_clean_stop_with_text
        PASS [   0.010s] ( 64/181) kiana-durable harness::compaction::tests::truncate_keeps_the_js_character_count
        PASS [   0.012s] ( 65/181) kiana-durable harness::context::tests::a_leading_system_message_is_never_moved
        PASS [   0.011s] ( 66/181) kiana-durable harness::context::tests::a_missing_result_is_synthesized_with_the_call_identity
        PASS [   0.010s] ( 67/181) kiana-durable harness::context::tests::a_system_message_after_an_assistant_stays_in_place
        PASS [   0.017s] ( 68/181) kiana-durable harness::context::tests::a_missing_result_serializes_is_error_before_details
        PASS [   0.015s] ( 69/181) kiana-durable harness::context::tests::entries_are_typed_by_their_kind_tokens
        PASS [   0.016s] ( 70/181) kiana-durable harness::context::tests::results_belong_to_the_nearest_assistant
        PASS [   0.012s] ( 71/181) kiana-durable harness::context::tests::settle_keeps_open_when_the_last_assistant_is_first
        PASS [   0.016s] ( 72/181) kiana-durable harness::context::tests::settle_moves_everything_before_the_last_assistant
        PASS [   0.010s] ( 73/181) kiana-durable harness::generation::tests::a_completed_outcome_needs_an_entry_id
        PASS [   0.012s] ( 74/181) kiana-durable harness::context::tests::the_baseline_system_message_leads_when_only_users_precede_it
        PASS [   0.012s] ( 75/181) kiana-durable harness::context::tests::tool_results_follow_calls_in_call_order
        PASS [   0.013s] ( 76/181) kiana-durable harness::generation::tests::assistant_messages_serialize_without_undefined_members
        PASS [   0.010s] ( 77/181) kiana-durable harness::generation::tests::compaction_failures_read_like_the_ts_ones
        PASS [   0.010s] ( 78/181) kiana-durable harness::generation::tests::hand_over_moves_run_control_only_when_the_task_matches
        PASS [   0.012s] ( 79/181) kiana-durable harness::generation::tests::every_checkpoint_keeps_its_phase_tag_and_camel_case_fields
        PASS [   0.009s] ( 80/181) kiana-durable harness::generation::tests::stop_reason_names_match_the_ts_literals
        PASS [   0.010s] ( 81/181) kiana-durable harness::generation::tests::the_task_registers_every_phase_it_commits_to
        PASS [   0.009s] ( 82/181) kiana-durable harness::generation::tests::threshold_compaction_counts_planned_entries
        PASS [   0.014s] ( 83/181) kiana-durable harness::generation::tests::threshold_compaction_blocks_above_the_context_window
        PASS [   0.012s] ( 84/181) kiana-durable harness::generation::tests::threshold_compaction_needs_a_cut
        PASS [   0.009s] ( 85/181) kiana-durable harness::inbox::tests::a_head_before_the_active_range_is_stale
        PASS [   0.015s] ( 86/181) kiana-durable harness::generation::tests::threshold_compaction_runs_in_the_background_below_the_blocking_threshold
        PASS [   0.015s] ( 87/181) kiana-durable harness::generation::tests::threshold_compaction_is_off_without_a_policy_or_a_window
        PASS [   0.009s] ( 88/181) kiana-durable harness::inbox::tests::a_queued_reset_is_only_a_self_head_write
        PASS [   0.009s] ( 89/181) kiana-durable harness::inbox::tests::display_only_needs_absent_model_head_and_edits
        PASS [   0.009s] ( 90/181) kiana-durable harness::inbox::tests::items_serialize_in_ts_key_order
        PASS [   0.010s] ( 91/181) kiana-durable harness::inbox::tests::items_round_trip
        PASS [   0.011s] ( 92/181) kiana-durable harness::inbox::tests::pick_input_entry_drops_outer_fields
        PASS [   0.011s] ( 93/181) kiana-durable harness::inbox::tests::the_doc_starts_with_an_empty_queue_and_checkpoints_when_empty
        PASS [   0.009s] ( 94/181) kiana-durable harness::inbox::tests::writes_serialize_with_the_entry
        PASS [   0.010s] ( 95/181) kiana-durable harness::inbox::tests::unknown_modes_are_rejected
        PASS [   0.010s] ( 96/181) kiana-durable harness::json::tests::array_strings_are_reassigned_not_appended
        PASS [   0.010s] ( 97/181) kiana-durable harness::json::tests::arrays_grow_item_by_item_and_shrink_whole
        PASS [   0.012s] ( 98/181) kiana-durable harness::json::tests::append_falls_back_to_the_value_when_lengths_disagree
        PASS [   0.012s] ( 99/181) kiana-durable harness::json::tests::appends_text_when_lengths_agree
        PASS [   0.010s] (100/181) kiana-durable harness::json::tests::js_equality_compares_numbers_by_value
        PASS [   0.010s] (101/181) kiana-durable harness::json::tests::equal_values_are_not_rewritten
        PASS [   0.010s] (102/181) kiana-durable harness::json::tests::missing_members_are_created
        PASS [   0.011s] (103/181) kiana-durable harness::json::tests::keep_writes_nothing
        PASS [   0.011s] (104/181) kiana-durable harness::json::tests::utf16_lengths_guard_the_append
        PASS [   0.012s] (105/181) kiana-durable harness::json::tests::records_merge_leaf_by_leaf_and_drop_removed_keys
        PASS [   0.011s] (106/181) kiana-durable harness::live::tests::compaction_statuses_stay_in_order_and_leave_a_failure
        PASS [   0.011s] (107/181) kiana-durable harness::live::tests::finish_slot_keeps_the_status_and_drops_progress
        PASS [   0.011s] (108/181) kiana-durable harness::live::tests::live_doc_checkpoints_exactly_while_nothing_runs
        PASS [   0.009s] (109/181) kiana-durable harness::live::tests::nested_slots_are_binary_searched_in_task_order
        PASS [   0.010s] (110/181) kiana-durable harness::live::tests::nested_slot_summary_serializes_its_fields
        PASS [   0.012s] (111/181) kiana-durable harness::live::tests::live_state_round_trips_its_document_shape
        PASS [   0.010s] (112/181) kiana-durable harness::live::tests::nested_tool_slot_serializes_in_ts_construction_order
        PASS [   0.010s] (113/181) kiana-durable harness::live::tests::tool_slot_finds_model_and_nested_slots
        PASS [   0.011s] (114/181) kiana-durable harness::live::tests::remove_nested_slots_removes_children_transitively
        PASS [   0.014s] (115/181) kiana-durable harness::partial_changes::tests::a_non_object_argument_root_stops_tracking
        PASS [   0.010s] (116/181) kiana-durable harness::partial_changes::tests::collects_text_deltas_and_plans_an_append
        PASS [   0.010s] (117/181) kiana-durable harness::partial_changes::tests::restore_puts_taken_changes_back_in_front
        PASS [   0.010s] (118/181) kiana-durable harness::partial_changes::tests::a_text_block_is_not_tracked_as_a_tool_call
        PASS [   0.011s] (119/181) kiana-durable harness::partial_changes::tests::text_content_block_type_is_stable
        PASS [   0.013s] (120/181) kiana-durable harness::partial_changes::tests::text_end_drops_pending_text
        PASS [   0.014s] (121/181) kiana-durable harness::partial_changes::tests::tool_call_arguments_follow_the_parser_changes
        PASS [   0.015s] (122/181) kiana-durable harness::prompt::tests::a_deleted_then_readded_section_appends
        PASS [   0.013s] (123/181) kiana-durable harness::prompt::tests::a_different_order_rewrites_every_section
        PASS [   0.010s] (124/181) kiana-durable harness::prompt::tests::a_minimal_patch_never_touches_a_proto_section
        PASS [   0.016s] (125/181) kiana-durable harness::prompt::tests::an_order_change_rewrites_every_tool
        PASS [   0.015s] (126/181) kiana-durable harness::prompt::tests::an_unchanged_plan_is_empty
        PASS [   0.012s] (127/181) kiana-durable harness::prompt::tests::from_entries_patches_keep_an_own_proto_key
        PASS [   0.011s] (128/181) kiana-durable harness::prompt::tests::replay_sets_deletes_and_reappends
        PASS [   0.015s] (129/181) kiana-durable harness::prompt::tests::the_first_plan_is_a_baseline_that_omits_retained_system_entries
        PASS [   0.014s] (130/181) kiana-durable harness::prompt::tests::tool_changes_ride_on_the_last_planned_entry
        PASS [   0.016s] (131/181) kiana-durable harness::prompt::tests::sections_replay_and_plan_in_js_object_key_order
        PASS [   0.015s] (132/181) kiana-durable harness::prompt::tests::tool_changes_serialize_removed_before_added
        PASS [   0.010s] (133/181) kiana-durable harness::provider::tests::a_snapshot_without_a_string_session_id_yields_none
        PASS [   0.011s] (134/181) kiana-durable harness::prompt::tests::without_a_head_a_patch_only_lists_changes
        PASS [   0.010s] (135/181) kiana-durable harness::provider::tests::every_initial_value_is_a_fresh_identity
        PASS [   0.015s] (136/181) kiana-durable harness::provider::tests::provider_state_serializes_as_camel_case
        PASS [   0.012s] (137/181) kiana-durable harness::provider::tests::the_doc_is_latest_initial_and_always_checkpoints
        PASS [   0.023s] (138/181) kiana-durable harness::record_store::serialization_tests::stored_record_uses_javascript_property_order
        PASS [   0.011s] (139/181) kiana-durable harness::telemetry::tests::report_event_carries_the_shared_report_attributes
        PASS [   0.021s] (140/181) kiana-durable harness::record_store::tests::records_survive_a_new_store_instance
        PASS [   0.010s] (141/181) kiana-durable harness::tool::tests::fallback_result_names_every_terminal_status
        PASS [   0.011s] (142/181) kiana-durable harness::telemetry::tests::schema_matches_the_ts_vocabulary
        PASS [   0.010s] (143/181) kiana-durable harness::tool::tests::json_equal_matches_js_number_semantics
        PASS [   0.044s] (144/181) kiana-durable harness::record_store::tests::compare_and_swap_is_versioned_and_update_is_atomic
        PASS [   0.011s] (145/181) kiana-durable harness::tool::tests::structured_output_errors_match_the_ts_text
        PASS [   0.012s] (146/181) kiana-durable harness::tool::tests::nested_call_keys_follow_the_ts_rules
        PASS [   0.012s] (147/181) kiana-durable harness::tool::tests::utf16_suffix_slices_by_code_units
        PASS [   0.014s] (148/181) kiana-durable harness::usage::tests::add_usage_state_inserts_then_adds_per_bucket
        PASS [   0.016s] (149/181) kiana-durable harness::usage::tests::add_usage_saturates_counter_overflow
        PASS [   0.009s] (150/181) kiana-durable harness::usage::tests::counter_keys_are_ordinary_keys
        PASS [   0.020s] (151/181) kiana-durable harness::usage::tests::add_usage_adds_every_counter_and_only_reported_optionals
        PASS [   0.010s] (152/181) kiana-durable harness::usage::tests::json_form_matches_the_typed_form
        PASS [   0.011s] (153/181) kiana-durable harness::usage::tests::json_form_keeps_unknown_keys
        PASS [   0.014s] (154/181) kiana-durable harness::usage::tests::json_form_adds_to_a_negative_stored_counter
        PASS [   0.014s] (155/181) kiana-durable harness::usage::tests::the_doc_starts_with_two_empty_buckets
        PASS [   0.013s] (156/181) kiana-durable harness::util::tests::an_abort_racing_the_subscription_still_settles_the_waiter
        PASS [   0.013s] (157/181) kiana-durable harness::util::tests::an_already_aborted_context_rejects_at_once
        PASS [   0.014s] (158/181) kiana-durable harness::util::tests::cancellation_settles_a_pending_waiter_and_removes_it
        PASS [   0.015s] (159/181) kiana-durable harness::util::tests::rejects_all_with_the_same_message
        PASS [   0.012s] (160/181) kiana-durable harness::util::tests::scan_all_collects_every_page_in_order
        PASS [   0.016s] (161/181) kiana-durable harness::util::tests::resolves_every_waiter_of_a_key_once
        PASS [   0.014s] (162/181) kiana-durable search::tests::ranks_matching_documents
        PASS [   0.013s] (163/181) kiana-durable search::tests::tokenizer_splits_camel_case_and_stems
        PASS [   0.014s] (164/181) kiana-durable session::session::tests::a_replaced_watch_value_is_released
        PASS [   0.013s] (165/181) kiana-durable storage::memory::tests::address_keys_match_typescript_json_stringify
        PASS [   0.015s] (166/181) kiana-durable storage::memory::tests::prepare_commit_applies_an_explicit_sequence
        PASS [   0.011s] (167/181) kiana-durable storage::memory::tests::prepare_commit_rejects_sequences_beyond_the_safe_integer_range
        PASS [   0.012s] (168/181) kiana-durable storage::sqlite::migrations::tests::current_version_matches_the_last_migration
        PASS [   0.010s] (169/181) kiana-durable storage::sqlite::schema::tests::an_empty_prefix_is_rejected_like_the_reference
        PASS [   0.011s] (170/181) kiana-durable storage::sqlite::migrations::tests::versions_are_contiguous_and_statement_counts_are_stable
        PASS [   0.017s] (171/181) kiana-durable storage::sqlite::migrations::tests::prefix_changes_every_rendered_identifier
        PASS [   0.012s] (172/181) kiana-durable storage::sqlite::schema::tests::default_schema_uses_the_unprefixed_names
        PASS [   0.010s] (173/181) kiana-durable storage::sqlite::schema::tests::rejects_invalid_and_reserved_prefixes_with_the_chord_messages
        PASS [   0.010s] (174/181) kiana-durable storage::sqlite::schema::tests::prefix_is_concatenated_to_every_identifier
        PASS [   0.011s] (175/181) kiana-durable testing::env_conformance::tests::list_files_guard_keeps_other_errors_verbatim
        PASS [   0.011s] (176/181) kiana-durable testing::env_conformance::tests::list_files_guard_uses_the_typescript_message_for_unimplemented_environments
        PASS [   0.010s] (177/181) kiana-durable tools::image::tests::base64_length_matches_ceil_rule
        PASS [   0.012s] (178/181) kiana-durable tools::image::tests::base64_matches_reference_for_every_remainder
        PASS [   0.011s] (179/181) kiana-durable truncate::tests::format_size_matches_js_to_fixed
        PASS [   0.014s] (180/181) kiana-durable truncate::tests::utf8_byte_length_counts_bytes
        PASS [   0.017s] (181/181) kiana-durable types::tests::shared_draft_edits_leave_existing_snapshots_owned
────────────
     Summary [   0.622s] 181 tests run: 181 passed, 0 skipped
```

</details>

<details>
<summary><code>python3 scripts/check_architecture.py --check-ratchet</code>（退出码 0）</summary>

```text
[PASS] ratchet (scanned_files=1610, baseline_entries=533, data_table_exempt_files=0, data_table_prod_lines=0)
Architecture checks: PASS (1/1)
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-durable --test types --test session_record_order --test storage_runtime_boundary --test-threads 4</code>（退出码 0）</summary>

```text
   Compiling kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
    Finished `test` profile [unoptimized] target(s) in 1m 02s
────────────
 Nextest run ID 56bb9069-af39-4c7e-a9c0-76d0c2b4ee38 with nextest profile: default
    Starting 36 tests across 3 binaries
        PASS [   0.010s] ( 1/36) kiana-durable::session_record_order bare_input_entries_put_data_before_the_model_message
        PASS [   0.011s] ( 2/36) kiana-durable::session_record_order bare_draft_entries_keep_the_draft_literal_key_order
        PASS [   0.011s] ( 3/36) kiana-durable::session_record_order directly_created_placed_submissions_put_entry_before_id
        PASS [   0.018s] ( 4/36) kiana-durable::session_record_order assistant_entries_serialize_thinking_level_last
        PASS [   0.011s] ( 5/36) kiana-durable::session_record_order settled_submissions_append_their_terminal_fields
        PASS [   0.013s] ( 6/36) kiana-durable::session_record_order entry_records_round_trip_their_stored_key_order
        PASS [   0.009s] ( 7/36) kiana-durable::session_record_order typed_entries_keep_the_typed_key_order
        PASS [   0.019s] ( 8/36) kiana-durable::session_record_order queued_submissions_placed_later_append_entry_after_id
        PASS [   0.010s] ( 9/36) kiana-durable::storage_runtime_boundary keeps_the_package_root_limited_to_portable_core
        PASS [   0.009s] (10/36) kiana-durable::storage_runtime_boundary portable_scan_helpers_stay_backend_free
        PASS [   0.009s] (11/36) kiana-durable::types accepts_the_largest_safe_document_version
        PASS [   0.018s] (12/36) kiana-durable::storage_runtime_boundary portable_modules_avoid_node_apis
        PASS [   0.010s] (13/36) kiana-durable::types appends_and_reads_typed_entries_through_tokens
        PASS [   0.010s] (14/36) kiana-durable::types brands_numeric_ids_by_record_kind_and_carries_task_result_types
        PASS [   0.009s] (15/36) kiana-durable::types conversation_create_options_require_ownership
        PASS [   0.009s] (16/36) kiana-durable::types define_entry_accepts_a_runtime_kind_string
        PASS [   0.010s] (17/36) kiana-durable::types created_record_json_matches_ts_creation_order
        PASS [   0.009s] (18/36) kiana-durable::types define_entry_rejects_an_empty_runtime_kind
        PASS [   0.010s] (19/36) kiana-durable::types encodes_discriminator_dependent_fields
        PASS [   0.009s] (20/36) kiana-durable::types entry_record_json_matches_ts_object_literal_insertion_order
        PASS [   0.008s] (21/36) kiana-durable::types execution_env_cleanup_receives_the_context
        PASS [   0.009s] (22/36) kiana-durable::types persisted_tool_result_message_keeps_the_ts_object_literal_order
        PASS [   0.009s] (23/36) kiana-durable::types rejects_document_versions_beyond_the_largest_safe_integer
        PASS [   0.008s] (24/36) kiana-durable::types resolve_address_keeps_non_string_family_keys
        PASS [   0.010s] (25/36) kiana-durable::types resolved_settings_compaction_fields_are_concrete
        PASS [   0.009s] (26/36) kiana-durable::types scan_orders_serialize_to_their_ts_strings
        PASS [   0.008s] (27/36) kiana-durable::types scheduler_outcomes_are_limited_to_faulted_and_orphaned
        PASS [   0.010s] (28/36) kiana-durable::types settled_submission_rejects_a_queued_record
        PASS [   0.008s] (29/36) kiana-durable::types settled_task_and_submission_expose_their_terminal_invariants
        PASS [   0.010s] (30/36) kiana-durable::types settled_task_rejects_a_non_terminal_record
        PASS [   0.008s] (31/36) kiana-durable::types stringify_json_matches_json_stringify_number_formatting
        PASS [   0.008s] (32/36) kiana-durable::types task_lifecycle_times_serialize_as_integer_epoch_milliseconds
        PASS [   0.009s] (33/36) kiana-durable::types tool_diagnostic_json_matches_ts_object_literal_order
        PASS [   0.009s] (34/36) kiana-durable::types ts_type_only_export_aliases_are_importable_and_erase_to_canonical_types
        PASS [   0.010s] (35/36) kiana-durable::types ts_type_only_exports_are_all_importable_from_the_crate_root
        PASS [   0.009s] (36/36) kiana-durable::types typed_runtime_entry_is_available_on_task_runtime_objects
────────────
     Summary [   0.096s] 36 tests run: 36 passed, 0 skipped
```

</details>


<details>
<summary><code>cargo clippy -p kiana-durable --all-targets --no-deps</code>（退出码 0）</summary>

```text
warning: `kiana-durable` (lib) generated 7 warnings
warning: `kiana-durable` (test "harness_callers") generated 1 warning
warning: `kiana-durable` (lib test) generated 10 warnings (7 duplicates)
warning: `kiana-durable` (test "harness_partial_changes") generated 1 warning
warning: `kiana-durable` (test "memory_storage") generated 1 warning
warning: `kiana-durable` (test "harness_input_entries") generated 1 warning
warning: `kiana-durable` (test "harness_events") generated 7 warnings
warning: `kiana-durable` (test "session_record_order") generated 2 warnings
warning: `kiana-durable` (example "12_recovery") generated 2 warnings
warning: `kiana-durable` (test "fallback_models") generated 1 warning
warning: `kiana-durable` (test "types") generated 36 warnings
warning: `kiana-durable` (test "tools") generated 9 warnings
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 04s
```

</details>
