# W4-S4 结果报告

## 结果

已将 `kiana-codemode` 原 1,975 行的 `runtime/execution.rs` 拆成目录模块。最长生产文件为 `mod.rs`（596 行），两个原有单元测试移入 `tests.rs`。任务书七条验收命令均已执行并返回 0。两组编译检查与严格 Clippy 通过，构建日志无警告。Nextest 的 157 项测试全部通过，0 项跳过。Rustfmt 输出 0 处差异。

| 文件 | 行数 | 职责 |
| --- | ---: | --- |
| `mod.rs` | 596 | 原路径导出、共享执行状态、启动、取消与结算 |
| `bridge.rs` | 363 | VM 消息分派、桥接载荷解码与错误映射 |
| `calls.rs` | 321 | 调用登记、宿主执行与转发、结果投递 |
| `launcher.rs` | 130 | VM 启动器、事件与通道契约、宿主事件循环闸门 |
| `sandbox.rs` | 487 | 沙箱执行入口、工具注册、参数校验与关闭管理 |
| `tests.rs` | 53 | 原有两项单元测试 |

## 保留范围

- 先对 `runtime/execution.rs` 执行任务书要求的 `git diff`，再按磁盘原稿拆分。原有的 32 个在途调用上限、1,024 个累计调用上限、调用 ID 重复检查及其登记时机、确定性运行的默认 300,000 毫秒超时，以及新增的调用预算单测均已保留。
- 逐段比对覆盖了原文件中 1,748 行非空项级源码。除模块声明与导入导出、最小 `pub(super)`、其引起的签名换行和单测去除外层缩进之外，所移动的实现、项级文档与代码注释一致。原模块导言按要求压缩为简体中文，各文件顶部的模块文档为 2 至 4 行。
- 原有 9 个公开名称从 `runtime::execution` 重导出，4 个 crate 内部类型留在同一路径。公开 API 和可移植入口对应的测试均通过。
- 本次仓库改动仅涉及任务书列出的原文件、目录模块与本报告。验收状态中的 `vm.rs` 删除和 `vm/` 新目录在本切片开始前已存在。Git 操作均为只读，构建按指定环境仅针对 `kiana-codemode`，格式检查只读。

## 补充核对

用仓库现有架构检查器单独核对本切片的 6 个新文件。原 `execution.rs` 路径有历史基线，新路径适用每函数 120 行上限。两处原样迁移的函数触发该检查，`mod.rs` 的 `Execution::start` 为 130 行，`calls.rs` 的 `handle_call` 为 140 行。该检查在任务书七条验收命令之外。调整两处函数或架构基线超出切片授权。

`DEFAULT_TIMEOUT_MS` 与 `start()` 的项级文档仍写着确定性运行默认无超时，这是拆分前已有的文档与实现差异。按原样迁移约束保留项级文档，默认值继续采用已有工作树修复的 300,000 毫秒。

## 验收原始输出

命令按下列顺序执行。每条命令下方保留其标准输出和标准错误的合并原文。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

### 1. `wc -l crates/kiana-codemode/src/runtime/execution/*.rs`

退出码 `0`。

```text
  363 crates/kiana-codemode/src/runtime/execution/bridge.rs
  321 crates/kiana-codemode/src/runtime/execution/calls.rs
  130 crates/kiana-codemode/src/runtime/execution/launcher.rs
  596 crates/kiana-codemode/src/runtime/execution/mod.rs
  487 crates/kiana-codemode/src/runtime/execution/sandbox.rs
   53 crates/kiana-codemode/src/runtime/execution/tests.rs
 1950 总计
```

### 2. `cargo check -p kiana-codemode --all-targets`

退出码 `0`。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-codemode v0.1.0 (/home/ctyun/code/kiana/crates/kiana-codemode)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 6.31s
```

### 3. `cargo check -p kiana-codemode --all-features --all-targets`

退出码 `0`。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-codemode v0.1.0 (/home/ctyun/code/kiana/crates/kiana-codemode)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 15.80s
```

### 4. `cargo clippy -p kiana-codemode --no-deps -- -D warnings`

退出码 `0`。

```text
    Checking kiana-codemode v0.1.0 (/home/ctyun/code/kiana/crates/kiana-codemode)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.39s
```

### 5. `cargo nextest run -p kiana-codemode --lib --test execution --test api_surface --test deterministic --test portable --test protocol --test-threads 4`

退出码 `0`。

```text
   Compiling kiana-codemode v0.1.0 (/home/ctyun/code/kiana/crates/kiana-codemode)
    Finished `test` profile [unoptimized] target(s) in 3.77s
────────────
 Nextest run ID 7172a072-e15d-45a0-aff7-90b88448da63 with nextest profile: default
    Starting 157 tests across 6 binaries
        PASS [   0.010s] (  1/157) kiana-codemode identifier::tests::counts_code_points_not_utf16_units
        PASS [   0.010s] (  2/157) kiana-codemode identifier::tests::first_character_is_treated_separately
        PASS [   0.010s] (  3/157) kiana-codemode identifier::tests::empty_name_becomes_underscore
        PASS [   0.010s] (  4/157) kiana-codemode identifier::tests::keeps_valid_identifiers
        PASS [   0.010s] (  5/157) kiana-codemode runtime::execution::tests::node_timeout_delay_matches_the_timeout_constructor
        PASS [   0.010s] (  6/157) kiana-codemode identifier::tests::replaces_invalid_characters_with_underscores
        PASS [   0.012s] (  7/157) kiana-codemode runtime::prelude_source::tests::constants_match_typescript
        PASS [   0.012s] (  8/157) kiana-codemode runtime::execution::tests::call_budget_limits_inflight_and_total_separately
        PASS [   0.011s] (  9/157) kiana-codemode runtime::prelude_source::tests::prelude_has_the_documented_boundaries
        PASS [   0.011s] ( 10/157) kiana-codemode runtime::protocol::tests::call_message_shape
        PASS [   0.013s] ( 11/157) kiana-codemode runtime::prelude_source::tests::fnv1a_matches_javascript_for_non_ascii
        PASS [   0.013s] ( 12/157) kiana-codemode runtime::prelude_source::tests::prelude_is_byte_identical
        PASS [   0.011s] ( 13/157) kiana-codemode runtime::protocol::tests::done_messages_round_trip
        PASS [   0.011s] ( 14/157) kiana-codemode runtime::protocol::tests::host_result_shape_and_key_order
        PASS [   0.012s] ( 15/157) kiana-codemode runtime::protocol::tests::guards_check_only_the_type_tag
        PASS [   0.011s] ( 16/157) kiana-codemode runtime::protocol::tests::output_crash_started_idle_shapes
        PASS [   0.010s] ( 17/157) kiana-codemode runtime::vm::wasm_impl::tests::js_math_max_matches_math_max
        PASS [   0.012s] ( 18/157) kiana-codemode runtime::protocol::tests::vm_start_data_shape
        PASS [   0.010s] ( 19/157) kiana-codemode runtime::vm::wasm_impl::tests::js_math_round_matches_quickjs
        PASS [   0.012s] ( 20/157) kiana-codemode runtime::vm::wasm_impl::tests::nanos_from_millis_matches_the_bigint_expression
        PASS [   0.010s] ( 21/157) kiana-codemode runtime::vm::wasm_impl::tests::nanos_from_millis_rejects_non_finite_values
        PASS [   0.010s] ( 22/157) kiana-codemode source::tests::accepts_integral_json_numbers
        PASS [   0.010s] ( 23/157) kiana-codemode source::tests::grammar_text_is_verbatim
        PASS [   0.013s] ( 24/157) kiana-codemode source::tests::empty_input_message_is_verbatim
        PASS [   0.010s] ( 25/157) kiana-codemode source::tests::json_parse_message_is_verbatim_v8_text
        PASS [   0.010s] ( 26/157) kiana-codemode source::tests::null_values_are_treated_as_absent
        PASS [   0.009s] ( 27/157) kiana-codemode source::tests::only_treats_the_first_line_as_an_options_line
        PASS [   0.012s] ( 28/157) kiana-codemode source::tests::only_the_first_unknown_key_is_reported
        PASS [   0.010s] ( 29/157) kiana-codemode source::tests::options_line_may_be_indented_and_use_crlf
        PASS [   0.010s] ( 30/157) kiana-codemode source::tests::parses_the_options_line_and_keeps_line_numbers
        PASS [   0.011s] ( 31/157) kiana-codemode source::tests::rejects_an_options_line_that_is_not_the_first_line
        PASS [   0.010s] ( 32/157) kiana-codemode source::tests::rejects_empty_input_and_invalid_options
        PASS [   0.010s] ( 33/157) kiana-codemode source::tests::returns_plain_code_unchanged
        PASS [   0.010s] ( 34/157) kiana-codemode source::tests::timeout_upper_bound_message_is_verbatim
        PASS [   0.010s] ( 35/157) kiana-codemode source::tests::trims_js_whitespace_including_bom_and_nbsp
        PASS [   0.010s] ( 36/157) kiana-codemode source::tests::unknown_key_check_precedes_field_checks
        PASS [   0.009s] ( 37/157) kiana-codemode types::tests::outcome_round_trips
        PASS [   0.010s] ( 38/157) kiana-codemode types::tests::output_item_json_shape_matches_typescript
        PASS [   0.010s] ( 39/157) kiana-codemode types::tests::result_key_order_matches_typescript
        PASS [   0.010s] ( 40/157) kiana-codemode types::tests::result_round_trips_through_untagged
        PASS [   0.039s] ( 41/157) kiana-codemode wasm::tests::embedded_bytes_match_the_pinned_fingerprint
        PASS [   0.016s] ( 42/157) kiana-codemode wasm::tests::invalid_bytes_report_a_parse_error_with_the_cause
        PASS [   0.010s] ( 43/157) kiana-codemode wasm::tests::missing_path_reports_an_error_and_is_not_cached
        PASS [   0.921s] ( 44/157) kiana-codemode wasm::tests::cache_is_promise_equivalent_for_success_and_failure
        PASS [   0.014s] ( 45/157) kiana-codemode wasm::tests::nul_paths_report_the_node_validation_error
        PASS [   0.011s] ( 46/157) kiana-codemode wasm::tests::read_errors_match_node_text
        PASS [   0.011s] ( 47/157) kiana-codemode::api_surface load_quickjs_wasm_reports_the_node_error_text
        PASS [   0.010s] ( 48/157) kiana-codemode::api_surface main_entry_exports_the_frozen_surface
        PASS [   0.009s] ( 49/157) kiana-codemode::api_surface portable_entry_exports_the_frozen_surface
        PASS [  17.935s] ( 50/157) kiana-codemode wasm::tests::a_failed_cell_never_evicts_a_stored_success
        PASS [  18.106s] ( 51/157) kiana-codemode wasm::tests::non_utf8_paths_get_distinct_cache_slots
        PASS [  18.253s] ( 52/157) kiana-codemode wasm::tests::embedded_module_compiles
        PASS [  20.492s] ( 53/157) kiana-codemode::deterministic applies_results_in_seq_order_whatever_order_they_are_delivered_in
        PASS [  18.318s] ( 54/157) kiana-codemode::deterministic ends_with_an_error_the_script_cannot_catch_when_the_caller_aborts
        PASS [  18.691s] ( 55/157) kiana-codemode::deterministic applies_results_in_seq_order_when_the_transport_reorders_replies_sent_in_order
        PASS [  19.106s] ( 56/157) kiana-codemode::deterministic is_finished_once_it_has_its_outcome
        PASS [  19.563s] ( 57/157) kiana-codemode::deterministic keeps_the_clock_monotonic_and_rejects_a_clock_value_that_is_not_finite
        PASS [  17.615s] ( 58/157) kiana-codemode::deterministic leaves_a_call_waiting_when_its_answer_cannot_be_serialized
        PASS [  18.085s] ( 59/157) kiana-codemode::deterministic makes_the_same_calls_and_output_for_the_same_start_seed_and_results
        PASS [  17.730s] ( 60/157) kiana-codemode::deterministic numbers_calls_to_globals_with_tools_and_answers_errors_as_rejections
        PASS [  18.230s] ( 61/157) kiana-codemode::deterministic reads_the_real_clock_and_real_randomness
        PASS [  18.290s] ( 62/157) kiana-codemode::deterministic rejects_a_call_that_is_not_waiting_and_a_result_number_used_twice
        PASS [  18.260s] ( 63/157) kiana-codemode::deterministic rejects_with_an_error_carrying_the_answers_properties
        PASS [  19.054s] ( 64/157) kiana-codemode::deterministic rejects_rejection_properties_that_are_not_an_object_and_tools_sharing_a_script_name
        PASS [  18.940s] ( 65/157) kiana-codemode::deterministic reports_the_fingerprint_before_any_call_and_the_calls_issued_after_each_result
        PASS [   0.011s] ( 66/157) kiana-codemode::execution a_bridge_error_keeps_the_output_produced_so_far
        PASS [   0.013s] ( 67/157) kiana-codemode::execution a_channel_installed_after_the_execution_finished_is_stopped_not_used
        PASS [   0.010s] ( 68/157) kiana-codemode::execution a_launcher_failure_carries_the_output_so_far
        PASS [   0.011s] ( 69/157) kiana-codemode::execution a_launcher_that_panics_while_being_created_finishes_with_a_sandbox_error
        PASS [   0.010s] ( 70/157) kiana-codemode::execution a_panicking_launcher_finishes_with_a_sandbox_error
        PASS [   0.010s] ( 71/157) kiana-codemode::execution a_run_abort_reason_becomes_the_error_message
        PASS [   0.012s] ( 72/157) kiana-codemode::execution a_tool_that_panics_while_being_created_becomes_an_error_result
        PASS [   0.013s] ( 73/157) kiana-codemode::execution a_tool_that_panics_while_polling_becomes_an_error_result
        PASS [   0.010s] ( 74/157) kiana-codemode::execution aborting_the_signal_ends_the_execution
        PASS [   0.010s] ( 75/157) kiana-codemode::execution an_abort_reason_becomes_the_error_message
        PASS [   0.010s] ( 76/157) kiana-codemode::execution an_already_cancelled_signal_finishes_before_launching
        PASS [   0.023s] ( 77/157) kiana-codemode::execution call_arguments_of_any_json_type_are_parsed_like_typescript
        PASS [   0.012s] ( 78/157) kiana-codemode::execution call_targets_other_than_tool_route_to_globals
        PASS [   0.012s] ( 79/157) kiana-codemode::execution close_aborts_every_execution_before_awaiting_any_of_them
        PASS [   0.010s] ( 80/157) kiana-codemode::execution close_aborts_running_executions_with_sandbox_closed
        PASS [   0.224s] ( 81/157) kiana-codemode::execution close_never_leaves_a_concurrent_execution_running
        PASS [   0.012s] ( 82/157) kiana-codemode::execution crashes_are_sandbox_errors
        PASS [   0.010s] ( 83/157) kiana-codemode::execution deliver_formats_the_result_number_with_number_to_string
        PASS [   0.011s] ( 84/157) kiana-codemode::execution deliver_posts_a_result_message_with_seq_now_and_properties
        PASS [   0.010s] ( 85/157) kiana-codemode::execution deliver_records_the_call_and_is_silent_once_finished
        PASS [   0.012s] ( 86/157) kiana-codemode::execution deliver_rejects_a_non_finite_clock
        PASS [   0.011s] ( 87/157) kiana-codemode::execution deliver_validates_the_result_number_and_the_waiting_call
        PASS [   0.011s] ( 88/157) kiana-codemode::execution done_without_a_value_is_undefined
        PASS [   0.010s] ( 89/157) kiana-codemode::execution dropping_the_sandbox_does_not_break_an_in_flight_execution
        PASS [   0.009s] ( 90/157) kiana-codemode::execution duplicate_call_ids_are_bridge_errors
        PASS [   0.009s] ( 91/157) kiana-codemode::execution duplicate_tools_in_the_options_are_rejected
        PASS [   0.012s] ( 92/157) kiana-codemode::execution execute_rejects_after_close
        PASS [   0.012s] ( 93/157) kiana-codemode::execution global_names_are_validated_before_the_sandbox_exists
        PASS [   0.010s] ( 94/157) kiana-codemode::execution global_names_must_be_unique_and_may_not_shadow_a_namespace
        PASS [   0.010s] ( 95/157) kiana-codemode::execution infinite_timeout_disables_the_deadline
        PASS [   0.010s] ( 96/157) kiana-codemode::execution launcher_failures_become_sandbox_errors_with_their_message
        PASS [   0.013s] ( 97/157) kiana-codemode::execution malformed_call_arguments_become_tool_errors_not_bridge_errors
        PASS [   0.011s] ( 98/157) kiana-codemode::execution output_items_the_frozen_type_cannot_represent_are_skipped
        PASS [   0.009s] ( 99/157) kiana-codemode::execution output_messages_are_collected_in_order
        PASS [   0.009s] (100/157) kiana-codemode::execution register_and_unregister_tools
        PASS [   2.157s] (101/157) kiana-codemode::execution replies_produced_before_the_channel_exists_are_queued
        PASS [   0.012s] (102/157) kiana-codemode::execution return_value_must_be_json
        PASS [   0.012s] (103/157) kiana-codemode::execution script_errors_are_decoded
        PASS [   0.014s] (104/157) kiana-codemode::execution script_failures_carry_name_message_and_stack
        PASS [   0.014s] (105/157) kiana-codemode::execution start_runs_announce_the_vm_and_its_idle_points
        PASS [   0.012s] (106/157) kiana-codemode::execution start_throws_after_close
        PASS [   0.012s] (107/157) kiana-codemode::execution start_validates_global_names
        PASS [   0.011s] (108/157) kiana-codemode::execution start_validates_started_at
        PASS [   0.010s] (109/157) kiana-codemode::execution start_validates_the_seed
        PASS [   0.011s] (110/157) kiana-codemode::execution start_validates_tool_names_and_script_names
        PASS [   0.014s] (111/157) kiana-codemode::execution start_without_on_call_fails_the_host
        PASS [   0.011s] (112/157) kiana-codemode::execution started_and_idle_without_fields_report_empty_values
        PASS [   0.012s] (113/157) kiana-codemode::execution store_values_must_be_json
        PASS [   0.016s] (114/157) kiana-codemode::execution store_write_entries_must_be_well_formed
        PASS [   0.013s] (115/157) kiana-codemode::execution store_writes_must_be_an_array
        PASS [   0.014s] (116/157) kiana-codemode::execution structurally_valid_messages_are_decoded_like_typescript
        PASS [   0.012s] (117/157) kiana-codemode::execution successful_done_decodes_value_and_store_writes
        PASS [   0.046s] (118/157) kiana-codemode::execution the_deadline_reports_the_configured_timeout
        PASS [   0.011s] (119/157) kiana-codemode::execution the_default_timeout_is_five_minutes
        PASS [   0.011s] (120/157) kiana-codemode::execution the_first_conflicting_namespace_is_reported_deterministically
        PASS [   0.017s] (121/157) kiana-codemode::execution tool_calls_run_on_the_host_and_answer_the_vm
        PASS [   0.014s] (122/157) kiana-codemode::execution unknown_globals_become_global_errors
        PASS [   0.010s] (123/157) kiana-codemode::execution unknown_messages_are_bridge_errors
        PASS [   0.012s] (124/157) kiana-codemode::execution unknown_tools_become_tool_errors
        PASS [   0.011s] (125/157) kiana-codemode::execution vm_start_data_carries_js_names_descriptions_and_the_store_snapshot
        PASS [  18.521s] (126/157) kiana-codemode::deterministic reports_the_result_the_vm_was_processing_when_the_script_ended
        PASS [  20.450s] (127/157) kiana-codemode::deterministic runs_in_utc_whatever_the_hosts_timezone_and_without_weak_ref_or_finalization_registry
        PASS [  21.937s] (128/157) kiana-codemode::deterministic uses_the_script_names_the_run_passes
        PASS [  18.546s] (129/157) kiana-codemode::portable batches_output_instead_of_making_one_exchange_per_line
        PASS [  18.178s] (130/157) kiana-codemode::portable caps_the_interrupt_budget_and_memory_at_the_remote_limits
        PASS [   0.014s] (131/157) kiana-codemode::portable reports_a_failing_or_vanishing_remote_as_a_sandbox_error
        PASS [  19.236s] (132/157) kiana-codemode::portable counts_the_budget_across_waits_on_tools
        PASS [  20.343s] (133/157) kiana-codemode::portable defers_remote_exchanges_until_the_script_yields
        PASS [   0.011s] (134/157) kiana-codemode::protocol call_message_carries_json_text_arguments
        PASS [   0.009s] (135/157) kiana-codemode::protocol crash_started_idle_shapes
        PASS [   0.008s] (136/157) kiana-codemode::protocol done_discriminates_on_ok_for_deserialization
        PASS [   0.011s] (137/157) kiana-codemode::protocol done_success_and_failure_share_the_done_tag
        PASS [   0.011s] (138/157) kiana-codemode::protocol host_result_fields_and_optional_keys
        PASS [   0.010s] (139/157) kiana-codemode::protocol host_to_worker_guard_accepts_only_result
        PASS [   0.011s] (140/157) kiana-codemode::protocol json_text_golden::call_duration_uses_javascript_number_text
        PASS [   0.009s] (141/157) kiana-codemode::protocol json_text_golden::deserialized_records_use_javascript_enumeration_order
        PASS [   0.009s] (142/157) kiana-codemode::protocol json_text_golden::differential_corpus::numbers_match_the_javascript_text
        PASS [   0.010s] (143/157) kiana-codemode::protocol json_text_golden::differential_corpus::record_keys_match_the_javascript_order
        PASS [   0.012s] (144/157) kiana-codemode::protocol json_text_golden::explicit_null_is_not_undefined
        PASS [   0.009s] (145/157) kiana-codemode::protocol json_text_golden::host_call_null_args_differ_from_absent_args
        PASS [   0.011s] (146/157) kiana-codemode::protocol json_text_golden::host_result_now_uses_javascript_number_text
        PASS [   0.009s] (147/157) kiana-codemode::protocol json_text_golden::outcome_properties_and_vm_store_follow_javascript_order
        PASS [   0.008s] (148/157) kiana-codemode::protocol json_text_golden::source_options_numbers_use_javascript_text
        PASS [   0.008s] (149/157) kiana-codemode::protocol json_text_golden::store_writes_keys_follow_javascript_enumeration_order
        PASS [   0.009s] (150/157) kiana-codemode::protocol json_text_golden::vm_start_data_numbers_use_javascript_text
        PASS [   0.010s] (151/157) kiana-codemode::protocol output_items_use_the_types_output_shape
        PASS [   0.009s] (152/157) kiana-codemode::protocol vm_start_data_serializes_with_camel_case_and_omits_undefined
        PASS [   0.009s] (153/157) kiana-codemode::protocol worker_data_wraps_start_data
        PASS [   0.008s] (154/157) kiana-codemode::protocol worker_to_host_guard_accepts_only_the_six_types
        PASS [  18.023s] (155/157) kiana-codemode::portable fails_a_script_that_computes_past_its_interrupt_budget_as_a_timeout
        PASS [  17.726s] (156/157) kiana-codemode::portable runs_tools_in_the_caller_and_the_script_on_the_remote
        PASS [  18.918s] (157/157) kiana-codemode::portable tells_the_remote_to_stop_when_the_caller_aborts
────────────
     Summary [ 132.066s] 157 tests run: 157 passed, 0 skipped
```

### 6. `rustfmt --edition 2024 --check crates/kiana-codemode/src/runtime/execution/mod.rs 2>&1 | grep -c '^Diff in' || true`

退出码 `0`。

```text
0
```

### 7. `git status --short -- crates/kiana-codemode/src/runtime/`

退出码 `0`。

```text
 D crates/kiana-codemode/src/runtime/execution.rs
 D crates/kiana-codemode/src/runtime/vm.rs
?? crates/kiana-codemode/src/runtime/execution/
?? crates/kiana-codemode/src/runtime/vm/
```
