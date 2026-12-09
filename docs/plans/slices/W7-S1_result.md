# W7-S1 结果报告

已将 `kiana-compaction` 的 `src/pruning.rs` 拆分为目录模块，保留原实现的行为和导入路径。任务书的 7 条验收命令均已执行，4 条退出码为 0，3 条命令在拆分范围外报告问题。Nextest 通过 180 项，跳过 2 项。

## 拆分与兼容性

| 文件（相对于 `crates/kiana-compaction/src/pruning/`） | 职责 | 文件总行数 | 最长生产函数行数 |
| --- | --- | ---: | ---: |
| `mod.rs` | 模块文档、公开类型、常量、占位符和显式再导出 | 241 | 17 |
| `aggregate_budget.rs` | 聚合预算计划、滞回、水位下的清除流程和 artifact 回退 | 256 | 109 |
| `history.rs` | 历史裁剪、无用结果分类、扫描被较新读取覆盖的历史结果 | 213 | 95 |
| `messages.rs` | 会话消息读写与工具调用配对校验 | 190 | 38 |
| `protection.rs` | 受保护结果匹配、读取范围键与完整性检查 | 155 | 51 |
| `tests.rs` | 从原内联模块迁移的 9 项单元测试 | 298 | 测试文件豁免 |

- 以拆分前磁盘上的 1,280 行文件为基线，保留原来的 190 行注释、35 个公开顶层定义及 3 个公开固有方法。公开类型继续在 `pruning` 声明，子模块保持私有。原文件没有 `pub(crate)` 定义，共用的两个私有辅助函数用 `pub(super)` 将可见范围限定在 `pruning` 内。
- 逐字节核对了滞回函数及原有聚合预算函数。`DEFAULT_TOOL_RESULT_HIGH_WATER_TOKENS = 120_000`、`DEFAULT_TOOL_RESULT_LOW_WATER_TOKENS = 40_000` 和 `plan_aggregate_tool_result_budget_hysteresis` 仍可通过 `kiana_compaction::pruning` 与 crate 根导入。现有滞回集成测试使用 crate 根导入，6 项均通过。
- 将 `prune_tool_outputs` 的第一轮逆序扫描提取为私有函数 `collect_superseded_ids`，保留扫描次序、保护条件、失败读取判定和回收计算。把两处嵌套条件改为等价的 let 链和 match 守卫，并在迁移的一项测试中改用单元素借用切片。配对错误文本、占位符、artifact 回退和测试断言的预期结果均保留。
- 新目录的 6 个 Rust 文件通过禁用接口扫描，`serde_json::to_string`、`to_string_pretty`、`to_vec` 和 `to_writer` 均为零处。变更范围为移除原 `src/pruning.rs`、新增 `src/pruning/` 和本报告。核对了根清单、锁文件及 crate 清单的开工前后哈希。Git 仅用于只读状态与差异检查。

## 验收结果

以下环境变量用于全部指定命令。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 验收命令 | 退出码 | 实际结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-compaction -- --check` | 0 | 通过，输出为空 |
| `cargo check -p kiana-compaction --all-targets` | 0 | 通过，全目标完成编译检查 |
| `cargo clippy -p kiana-compaction --all-targets -- -D warnings` | 101 | `kiana-ai/build.rs` 的 3 处 `clippy::disallowed_methods` 阻断严格检查 |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-compaction --no-deps` | 101 | `compaction/preparation.rs:205` 链到私有项，`pipeline.rs:97` 和 `pipeline.rs:277` 的 `compact` 链接无法解析 |
| `cargo nextest run -p kiana-compaction --test-threads 4` | 0 | 11 个测试二进制，180 项通过，2 项跳过 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 1 | Ratchet 通过，Serde 因 `kiana-interactive` 的 2 处既有调用失败。拆分前复现了相同的错误 |
| `python3 scripts/check_wasm_portability.py --strict-all` | 0 | 7 个被检查的 crate 全部通过，阻断项为 0 |

为覆盖严格命令未能完成的检查，补充运行了仅对本 crate 的目标启用 Clippy 检查并将诊断降为警告的命令。该命令退出 0，仅在 `src/recovery.rs` 和 `tests/compaction_summary_reasoning.rs` 报告警告，拆分后的 Rust 文件零诊断。补充 Rustdoc 命令成功生成文档，全部 3 条警告均指向上表所列文件。生成的 `pruning` 与 `compaction` 模块文档中的滞回函数及高低水位常量链接均指向存在的页面。

## 命令原始输出

各命令的标准输出和标准错误合并记录。`cargo fmt` 退出 0，两个输出流均为空。

<details>
<summary><code>cargo check -p kiana-compaction --all-targets</code>（退出码 0）</summary>

```text
    Checking kiana-compaction v0.1.0 (/home/ctyun/code/kiana/crates/kiana-compaction)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2.60s
```

</details>

<details>
<summary><code>cargo clippy -p kiana-compaction --all-targets -- -D warnings</code>（退出码 101）</summary>

```text
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
error: use of a disallowed method `serde_json::to_string`
   --> crates/kiana-ai/build.rs:279:9
    |
279 |         serde_json::to_string(&Value::Object(document)).expect("catalog document is serializable");
    |         ^^^^^^^^^^^^^^^^^^^^^
    |
    = note: Use kiana-json for stable JSON serialization (CLAUDE.md, hard constraint #3).
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#disallowed_methods
    = note: `-D clippy::disallowed-methods` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(clippy::disallowed_methods)]`

error: use of a disallowed method `serde_json::to_string`
   --> crates/kiana-ai/build.rs:344:5
    |
344 |     serde_json::to_string(&value).expect("structure is serializable")
    |     ^^^^^^^^^^^^^^^^^^^^^
    |
    = note: Use kiana-json for stable JSON serialization (CLAUDE.md, hard constraint #3).
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#disallowed_methods

error: use of a disallowed method `serde_json::to_string`
   --> crates/kiana-ai/build.rs:568:5
    |
568 |     serde_json::to_string(value).expect("strings are serializable")
    |     ^^^^^^^^^^^^^^^^^^^^^
    |
    = note: Use kiana-json for stable JSON serialization (CLAUDE.md, hard constraint #3).
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#disallowed_methods

error: could not compile `kiana-ai` (build script) due to 3 previous errors
warning: build failed, waiting for other jobs to finish...
```

</details>

<details>
<summary><code>RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-compaction --no-deps</code>（退出码 101）</summary>

```text
 Documenting kiana-compaction v0.1.0 (/home/ctyun/code/kiana/crates/kiana-compaction)
error: public documentation for `prepare_compaction_scoped` links to private item `prepare_from_projected`
   --> crates/kiana-compaction/src/compaction/preparation.rs:205:37
    |
205 | /// 逻辑与 [`prepare_compaction`] 共用 [`prepare_from_projected`]。
    |                                          ^^^^^^^^^^^^^^^^^^^^^^ this item is private
    |
    = note: this link will resolve properly if you pass `--document-private-items`
    = note: `-D rustdoc::private-intra-doc-links` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(rustdoc::private_intra_doc_links)]`

error: unresolved link to `compact`
  --> crates/kiana-compaction/src/pipeline.rs:97:21
   |
97 | /// 单次压缩的模型调用参数（与 [`compact`] 的位置参数一一对应，但可整体传递）。
   |                                  ^^^^^^^ no item named `compact` in scope
   |
   = help: to escape `[` and `]` characters, add '\' before them like `\[` or `\]`
   = note: `-D rustdoc::broken-intra-doc-links` implied by `-D warnings`
   = help: to override `-D warnings` add `#[allow(rustdoc::broken_intra_doc_links)]`

error: unresolved link to `compact`
   --> crates/kiana-compaction/src/pipeline.rs:277:9
    |
277 | /// 与 [`compact`] 的差别只有摘要 prompt 与 prior summary 合并；split-turn 的拼接格式、
    |          ^^^^^^^ no item named `compact` in scope
    |
    = help: to escape `[` and `]` characters, add '\' before them like `\[` or `\]`

error: could not document `kiana-compaction`
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-compaction --test-threads 4</code>（退出码 0）</summary>

```text
   Compiling kiana-compaction v0.1.0 (/home/ctyun/code/kiana/crates/kiana-compaction)
    Finished `test` profile [unoptimized] target(s) in 7.88s
────────────
 Nextest run ID 83c1c979-36bc-45bb-a335-9bd3bae2c79c with nextest profile: default
    Starting 180 tests across 11 binaries (2 tests skipped)
        PASS [   0.008s] (  1/180) kiana-compaction compaction::tests::error_messages_are_verbatim
        PASS [   0.008s] (  2/180) kiana-compaction branch_summarization::tests::branch_summary_prompt_is_byte_exact
        PASS [   0.008s] (  3/180) kiana-compaction branch_summarization::tests::branch_summary_preamble_is_byte_exact
        PASS [   0.009s] (  4/180) kiana-compaction compaction::tests::should_compact_uses_u128_to_avoid_underflow
        PASS [   0.009s] (  5/180) kiana-compaction compaction::tests::turn_prefix_prompt_is_byte_exact
        PASS [   0.009s] (  6/180) kiana-compaction compaction::tests::summarization_prompt_is_byte_exact
        PASS [   0.010s] (  7/180) kiana-compaction compaction::tests::update_prompts_are_byte_exact
        PASS [   0.010s] (  8/180) kiana-compaction fallback::tests::fallback_is_deterministic_and_strictly_smaller
        PASS [   0.020s] (  9/180) kiana-compaction fallback::tests::fallback_enforces_target_after_appending_a_large_file_list
        PASS [   0.012s] ( 10/180) kiana-compaction fallback::tests::fallback_rejects_a_file_list_that_cannot_be_made_smaller
        PASS [   0.013s] ( 11/180) kiana-compaction fallback::tests::fallback_respects_tight_target
        PASS [   0.009s] ( 12/180) kiana-compaction fallback::tests::fallback_returns_none_for_tiny_input
        PASS [   0.008s] ( 13/180) kiana-compaction fallback::tests::helper_entry_is_unused_but_compiles
        PASS [   0.007s] ( 14/180) kiana-compaction gate::tests::cooldown_is_five_minutes_and_expires
        PASS [   0.009s] ( 15/180) kiana-compaction gate::tests::history_hash_is_stable
        PASS [   0.009s] ( 16/180) kiana-compaction gate::tests::noop_cache_survives_cooldown_expiry
        PASS [   0.009s] ( 17/180) kiana-compaction gate::tests::success_resets_and_disabled_blocks
        PASS [   0.009s] ( 18/180) kiana-compaction gate::tests::noop_is_cached_for_same_history
        PASS [   0.010s] ( 19/180) kiana-compaction pipeline::tests::history_snapshot_detects_byte_changes
        PASS [   0.009s] ( 20/180) kiana-compaction pipeline::tests::pairing_violations_detect_orphan_results
        PASS [   0.009s] ( 21/180) kiana-compaction pruning::tests::edited_results_are_not_cleared_again
        PASS [   0.010s] ( 22/180) kiana-compaction pruning::tests::notice_is_precise
        PASS [   0.016s] ( 23/180) kiana-compaction pruning::tests::aggregate_budget_keeps_the_newest_result_when_clearing_it_cannot_help
        PASS [   0.011s] ( 24/180) kiana-compaction pruning::tests::small_superseded_and_useless_results_are_not_blanked
        PASS [   0.013s] ( 25/180) kiana-compaction pruning::tests::skill_tool_results_are_protected_from_age_pruning
        PASS [   0.008s] ( 26/180) kiana-compaction pruning::tests::spilled_and_pruned_results_are_not_complete_reads
        PASS [   0.008s] ( 27/180) kiana-compaction pruning::tests::supersede_key_accepts_string_encoded_numbers
        PASS [   0.008s] ( 28/180) kiana-compaction pruning::tests::supersede_key_distinguishes_ranges
        PASS [   0.008s] ( 29/180) kiana-compaction pruning::tests::useless_classification
        PASS [   0.007s] ( 30/180) kiana-compaction ptl::tests::groups_start_at_user_and_keep_tool_pairs
        PASS [   0.008s] ( 31/180) kiana-compaction ptl::tests::drop_keeps_at_least_one_group_and_pairs
        PASS [   0.008s] ( 32/180) kiana-compaction ptl::tests::overflow_recovers_only_once
        PASS [   0.008s] ( 33/180) kiana-compaction ptl::tests::plans_are_capped_at_three
        PASS [   0.007s] ( 34/180) kiana-compaction recovery::tests::compaction_plan_block_filters_completed_steps
        PASS [   0.008s] ( 35/180) kiana-compaction recovery::tests::collects_called_skills_from_entries
        PASS [   0.008s] ( 36/180) kiana-compaction recovery::tests::compaction_plan_block_includes_completed_when_configured
        PASS [   0.008s] ( 37/180) kiana-compaction recovery::tests::compaction_plan_block_limits_steps_after_filtering
        PASS [   0.007s] ( 38/180) kiana-compaction recovery::tests::compaction_plan_block_restores_standalone_steps_outside_plan_mode
        PASS [   0.008s] ( 39/180) kiana-compaction recovery::tests::compaction_plan_block_warns_for_missing_file_and_keeps_steps
        PASS [   0.008s] ( 40/180) kiana-compaction recovery::tests::missing_content_only_warns
        PASS [   0.007s] ( 41/180) kiana-compaction recovery::tests::non_text_reads_are_skipped_with_warning
        PASS [   0.007s] ( 42/180) kiana-compaction recovery::tests::plan_and_deltas_are_included
        PASS [   0.009s] ( 43/180) kiana-compaction recovery::tests::restores_only_five_most_recent_files_within_budget
        PASS [   0.009s] ( 44/180) kiana-compaction recovery::tests::skills_have_total_and_per_skill_budgets
        PASS [   0.008s] ( 45/180) kiana-compaction structured_summary::tests::merge_carries_forward_unfinished_and_moves_completed
        PASS [   0.007s] ( 46/180) kiana-compaction structured_summary::tests::new_conversation_wins_on_conflicts
        PASS [   0.010s] ( 47/180) kiana-compaction structured_summary::tests::parse_and_render_roundtrip
        PASS [   0.009s] ( 48/180) kiana-compaction structured_summary::tests::prompt_contains_all_sections_and_previous_summary
        PASS [   0.009s] ( 49/180) kiana-compaction structured_summary::tests::unstructured_new_summary_is_not_dropped
        PASS [   0.009s] ( 50/180) kiana-compaction utils::tests::file_values_keep_raw_json_and_render_like_js
        PASS [   0.009s] ( 51/180) kiana-compaction utils::tests::formats_file_operations_with_leading_blank_line
        PASS [   0.011s] ( 52/180) kiana-compaction utils::tests::js_value_to_string_matches_js_tostring
        PASS [   0.009s] ( 53/180) kiana-compaction utils::tests::summarization_system_prompt_is_byte_exact
        PASS [   0.011s] ( 54/180) kiana-compaction utils::tests::sorts_paths_in_utf16_code_unit_order
        PASS [   0.009s] ( 55/180) kiana-compaction utils::tests::truncates_tool_results_by_utf16_units
        PASS [   0.009s] ( 56/180) kiana-compaction utils::tests::truncation_keeps_whole_surrogate_pairs
        PASS [   0.011s] ( 57/180) kiana-compaction::branch_summarization aborted_branch_summaries_report_aborted
        PASS [   0.011s] ( 58/180) kiana-compaction::branch_summarization appends_the_preamble_and_file_lists_in_order
        PASS [   0.012s] ( 59/180) kiana-compaction::branch_summarization branch_summaries_report_error_stop_reason
        PASS [   0.011s] ( 60/180) kiana-compaction::branch_summarization collect_entries_does_not_stop_at_compaction_boundaries
        PASS [   0.010s] ( 61/180) kiana-compaction::branch_summarization collect_entries_returns_empty_without_an_old_leaf
        PASS [   0.010s] ( 62/180) kiana-compaction::branch_summarization collect_entries_walks_back_to_the_deepest_common_ancestor
        PASS [   0.012s] ( 63/180) kiana-compaction::branch_summarization custom_instructions_are_appended_unless_replaced
        PASS [   0.011s] ( 64/180) kiana-compaction::branch_summarization empty_entries_return_no_content_to_summarize
        PASS [   0.011s] ( 65/180) kiana-compaction::branch_summarization does_not_override_tool_choice_for_branch_summaries
        PASS [   0.011s] ( 66/180) kiana-compaction::branch_summarization hard_stream_errors_reject_branch_summaries
        PASS [   0.012s] ( 67/180) kiana-compaction::branch_summarization includes_empty_summary_for_unknown_branch_summary_in_prompt
        PASS [   0.010s] ( 68/180) kiana-compaction::branch_summarization prepare_branch_entries_drops_summary_entries_at_the_ninety_percent_boundary
        PASS [   0.010s] ( 69/180) kiana-compaction::branch_summarization prepare_branch_entries_collects_file_ops_from_branch_summary_details
        PASS [   0.013s] ( 70/180) kiana-compaction::branch_summarization prepare_branch_entries_extracts_tool_calls_even_from_the_message_that_exceeds_the_budget
        PASS [   0.010s] ( 71/180) kiana-compaction::branch_summarization prepare_branch_entries_keeps_empty_summary_for_unknown_branch_summary
        PASS [   0.010s] ( 72/180) kiana-compaction::branch_summarization prepare_branch_entries_keeps_non_string_file_details
        PASS [   0.011s] ( 73/180) kiana-compaction::branch_summarization prepare_branch_entries_includes_entries_kiana_session_core_cannot_type
        PASS [   0.009s] ( 74/180) kiana-compaction::branch_summarization prepare_branch_entries_keeps_summary_entries_when_below_ninety_percent
        PASS [   0.009s] ( 75/180) kiana-compaction::branch_summarization prepare_branch_entries_keeps_the_newest_messages_in_chronological_order
        PASS [   0.009s] ( 76/180) kiana-compaction::branch_summarization prepare_branch_entries_skips_hook_generated_summary_details
        PASS [   0.010s] ( 77/180) kiana-compaction::branch_summarization prepare_branch_entries_only_reads_details_from_branch_summary_entries
        PASS [   0.009s] ( 78/180) kiana-compaction::branch_summarization prepare_branch_entries_skips_tool_results
        PASS [   0.009s] ( 79/180) kiana-compaction::branch_summarization prepare_branch_entries_treats_zero_and_negative_budgets_as_unlimited
        PASS [   0.010s] ( 80/180) kiana-compaction::branch_summarization rejects_length_limited_branch_summaries
        PASS [   0.012s] ( 81/180) kiana-compaction::branch_summarization prepare_branch_entries_treats_truthy_non_boolean_from_hook_as_hook_generated
        PASS [   0.010s] ( 82/180) kiana-compaction::branch_summarization rejects_tool_calls_from_branch_summaries
        PASS [   0.011s] ( 83/180) kiana-compaction::branch_summarization sends_the_ts_prompt_format_and_system_prompt
        PASS [   0.011s] ( 84/180) kiana-compaction::branch_summarization token_budget_uses_context_window_and_reserve_tokens
        PASS [   0.011s] ( 85/180) kiana-compaction::compaction does_not_treat_system_messages_as_conversation_history
        PASS [   0.011s] ( 86/180) kiana-compaction::compaction estimate_projected_context_tokens_applies_edits_to_recovered_entries
        PASS [   0.012s] ( 87/180) kiana-compaction::compaction estimate_projected_context_tokens_recovers_entries_kiana_session_core_cannot_type
        PASS [   0.012s] ( 88/180) kiana-compaction::compaction estimate_projected_context_tokens_skips_pre_compaction_system_unknown_messages
        PASS [   0.011s] ( 89/180) kiana-compaction::compaction find_cut_point_counts_messages_from_entries_kiana_session_core_cannot_type
        PASS [   0.011s] ( 90/180) kiana-compaction::compaction get_last_assistant_usage_preserves_replayed_usage_metadata
        PASS [   0.015s] ( 91/180) kiana-compaction::compaction get_last_assistant_usage_reads_entries_kiana_session_core_cannot_type
        PASS [   0.012s] ( 92/180) kiana-compaction::compaction prepare_compaction_includes_messages_from_entries_kiana_session_core_cannot_type
        PASS [   0.013s] ( 93/180) kiana-compaction::compaction prepare_compaction_keeps_non_string_file_details_raw_like_js
        PASS [   0.012s] ( 94/180) kiana-compaction::compaction prepare_compaction_returns_none_when_path_ends_with_compaction
        PASS [   0.018s] ( 95/180) kiana-compaction::compaction prepare_compaction_treats_truthy_non_boolean_from_hook_as_hook_generated
        PASS [   0.012s] ( 96/180) kiana-compaction::compaction projected_cut_point_scenarios_match_ts_reference_golden
        PASS [   0.011s] ( 97/180) kiana-compaction::compaction should_budget_context_visible_custom_message_entries
        PASS [   0.012s] ( 98/180) kiana-compaction::compaction should_calculate_total_context_tokens_from_usage
        PASS [   0.011s] ( 99/180) kiana-compaction::compaction should_fall_back_to_the_latest_valid_cut_point_before_oversized_trailing_tool_results
        PASS [   0.010s] (100/180) kiana-compaction::compaction should_find_cut_point_based_on_actual_token_differences
        PASS [   0.009s] (101/180) kiana-compaction::compaction should_find_the_last_non_aborted_assistant_message_usage
        PASS [   0.011s] (102/180) kiana-compaction::compaction should_handle_multiple_compactions_only_latest_matters
        PASS [   0.014s] (103/180) kiana-compaction::compaction should_handle_single_compaction
        PASS [   0.014s] (104/180) kiana-compaction::compaction should_handle_zero_values
        PASS [   0.013s] (105/180) kiana-compaction::compaction should_indicate_split_turn_when_cutting_at_assistant_message
        PASS [   0.011s] (106/180) kiana-compaction::compaction should_keep_all_messages_when_first_kept_entry_id_is_first_entry
        PASS [   0.010s] (107/180) kiana-compaction::compaction should_keep_everything_if_all_messages_fit_within_budget
        PASS [   0.011s] (108/180) kiana-compaction::compaction should_load_all_messages_when_no_compaction
        PASS [   0.259s] (109/180) kiana-compaction::compaction get_last_assistant_usage_on_large_session_preserves_cost
        PASS [   0.260s] (110/180) kiana-compaction::compaction should_find_cut_point_in_large_session
        PASS [   0.012s] (111/180) kiana-compaction::compaction should_re_summarize_previously_kept_messages_when_the_recent_window_moves_past_them
        PASS [   0.010s] (112/180) kiana-compaction::compaction should_return_false_when_disabled
        PASS [   0.010s] (113/180) kiana-compaction::compaction should_return_start_index_if_no_valid_cut_points_in_range
        PASS [   0.009s] (114/180) kiana-compaction::compaction should_return_true_when_context_exceeds_threshold
        PASS [   0.011s] (115/180) kiana-compaction::compaction should_return_undefined_if_no_assistant_messages
        PASS [   0.012s] (116/180) kiana-compaction::compaction should_skip_aborted_messages
        PASS [   0.012s] (117/180) kiana-compaction::compaction should_skip_all_zero_assistant_usage
        PASS [   0.011s] (118/180) kiana-compaction::compaction should_skip_repeated_compactions_when_kept_messages_still_fit
        PASS [   0.014s] (119/180) kiana-compaction::compaction should_track_model_and_thinking_level_changes
        PASS [   0.010s] (120/180) kiana-compaction::compaction uses_the_last_non_zero_assistant_usage_as_the_context_anchor
        PASS [   0.008s] (121/180) kiana-compaction::compaction_nested_calls file_operations_follow_the_ts_extraction_rules
        PASS [   0.008s] (122/180) kiana-compaction::compaction_nested_calls include_files_touched_by_nested_calls_recorded_on_tool_results
        PASS [   0.008s] (123/180) kiana-compaction::compaction_serialization estimate_tokens_matches_ts_reference_golden
        PASS [   0.008s] (124/180) kiana-compaction::compaction_serialization joins_multiple_text_blocks_with_ts_separators
        PASS [   0.008s] (125/180) kiana-compaction::compaction_serialization serialize_conversation_matches_ts_reference_golden
        PASS [   0.010s] (126/180) kiana-compaction::compaction_serialization should_not_truncate_assistant_or_user_messages
        PASS [   0.009s] (127/180) kiana-compaction::compaction_serialization should_not_truncate_short_tool_results
        PASS [   0.257s] (128/180) kiana-compaction::compaction should_parse_the_large_session
        PASS [   0.009s] (129/180) kiana-compaction::compaction_serialization should_omit_thinking
        PASS [   0.009s] (130/180) kiana-compaction::compaction_serialization should_truncate_long_tool_results
        PASS [   0.012s] (131/180) kiana-compaction::compaction_summary_reasoning applies_custom_instructions_to_the_turn_prefix_summary_of_a_split_turn
        PASS [   0.013s] (132/180) kiana-compaction::compaction_summary_reasoning combines_usage_from_split_turn_summaries
        PASS [   0.012s] (133/180) kiana-compaction::compaction_summary_reasoning compact_writes_file_lists_for_non_string_details
        PASS [   0.012s] (134/180) kiana-compaction::compaction_summary_reasoning does_not_set_anthropic_refusal_fallback_for_models_without_allowed_fallback_targets
        PASS [   0.400s] (135/180) kiana-compaction::compaction should_load_session_correctly
        PASS [   0.572s] (136/180) kiana-compaction::compaction matches_ts_reference_golden_values_for_the_large_session
        PASS [   0.011s] (137/180) kiana-compaction::compaction_summary_reasoning does_not_set_reasoning_when_thinking_is_off
        PASS [   0.011s] (138/180) kiana-compaction::compaction_summary_reasoning does_not_set_reasoning_for_non_reasoning_models
        PASS [   0.011s] (139/180) kiana-compaction::compaction_summary_reasoning honors_caller_supplied_routing_session_and_tool_choice_without_prompt_caching
        PASS [   0.011s] (140/180) kiana-compaction::compaction_summary_reasoning leaves_anthropic_refusal_fallback_handling_to_kiana_ai_model_metadata
        PASS [   0.011s] (141/180) kiana-compaction::compaction_summary_reasoning preserves_the_previous_summary_without_an_empty_history_request_for_a_split_turn
        PASS [   0.013s] (142/180) kiana-compaction::compaction_summary_reasoning propagates_hard_stream_errors_without_retry_or_callbacks
        PASS [   0.018s] (143/180) kiana-compaction::compaction_summary_reasoning preserves_the_string_result_from_generate_summary
        PASS [   0.015s] (144/180) kiana-compaction::compaction_summary_reasoning rejects_a_length_limited_history_summary
        PASS [   0.014s] (145/180) kiana-compaction::compaction_summary_reasoning rejects_a_length_limited_split_turn_summary
        PASS [   0.012s] (146/180) kiana-compaction::compaction_summary_reasoning rejects_tool_calls_from_split_turn_summaries
        PASS [   0.018s] (147/180) kiana-compaction::compaction_summary_reasoning rejects_tool_calls_from_conversation_summaries
        PASS [   0.011s] (148/180) kiana-compaction::compaction_summary_reasoning uses_fresh_routing_sessions_without_prompt_caching
        PASS [   0.012s] (149/180) kiana-compaction::compaction_summary_reasoning split_turn_without_previous_summary_uses_no_prior_history
        PASS [   0.011s] (150/180) kiana-compaction::compaction_summary_reasoning uses_the_provided_thinking_level_for_reasoning_capable_models
        PASS [   0.011s] (151/180) kiana-compaction::malformed_sessions assistant_usage_with_all_components_still_anchors
        PASS [   0.010s] (152/180) kiana-compaction::malformed_sessions assistant_usage_with_missing_or_invalid_total_is_ignored
        PASS [   0.012s] (153/180) kiana-compaction::malformed_sessions branch_summary_with_non_string_summary_disables_token_budget
        PASS [   0.011s] (154/180) kiana-compaction::malformed_sessions branch_summary_with_string_summary_still_applies_token_budget
        PASS [   0.011s] (155/180) kiana-compaction::malformed_sessions compaction_entry_with_empty_summary_keeps_empty_previous_summary
        PASS [   0.011s] (156/180) kiana-compaction::malformed_sessions compaction_entry_with_missing_summary_has_no_previous_summary
        PASS [   0.011s] (157/180) kiana-compaction::malformed_sessions compaction_entry_with_null_summary_has_no_previous_summary
        PASS [   0.010s] (158/180) kiana-compaction::malformed_sessions null_previous_summary_uses_initial_summarization_prompt
        PASS [   0.012s] (159/180) kiana-compaction::pipeline history_snapshot_orders_numeric_object_keys_like_the_model
        PASS [   0.015s] (160/180) kiana-compaction::malformed_sessions split_turn_with_null_summary_uses_no_prior_history
        PASS [   0.179s] (161/180) kiana-compaction::compaction_summary_reasoning a_throwing_retry_attempt_is_not_retried_and_skips_retry_finished
        PASS [   0.010s] (162/180) kiana-compaction::pipeline pairing_violation_is_rejected_before_model_call
        PASS [   0.012s] (163/180) kiana-compaction::pipeline ptl_plans_drop_at_most_three_groups_and_keep_one
        PASS [   0.011s] (164/180) kiana-compaction::pipeline split_turn_preserves_tool_pair_and_emits_turn_prefix
        PASS [   0.043s] (165/180) kiana-compaction::pruning aggregate_budget_clears_oldest_but_artifact_survives_compaction
        PASS [   0.009s] (166/180) kiana-compaction::pruning large_flagged_useless_result_uses_the_exact_placeholder
        PASS [   0.008s] (167/180) kiana-compaction::pruning minimum_savings_gate_returns_untouched_history
        PASS [   0.022s] (168/180) kiana-compaction::pruning pruning_reclaims_at_least_20k_and_keeps_latest_40k
        PASS [   0.091s] (169/180) kiana-compaction::pipeline without_fallback_failure_returns_original_history
        PASS [   0.016s] (170/180) kiana-compaction::pruning skill_and_active_plan_reads_are_protected
        PASS [   0.011s] (171/180) kiana-compaction::pruning superseded_read_is_elided_and_newer_read_kept
        PASS [   0.107s] (172/180) kiana-compaction::pipeline summarizer_failure_leaves_history_byte_identical_and_falls_back
        PASS [   0.013s] (173/180) kiana-compaction::pruning zero_result_grep_and_wait_use_exact_placeholders
        PASS [   0.013s] (174/180) kiana-compaction::pruning_hysteresis crossing_high_water_clears_oldest_results_down_to_low_water
        PASS [   0.010s] (175/180) kiana-compaction::pruning_hysteresis inverted_watermarks_match_the_legacy_single_threshold
        PASS [   0.009s] (176/180) kiana-compaction::pruning_hysteresis keeps_results_that_are_shorter_than_the_clear_notice
        PASS [   0.012s] (177/180) kiana-compaction::pruning_hysteresis tight_low_water_can_be_met_by_clearing_the_only_result
        PASS [   0.018s] (178/180) kiana-compaction::pruning_hysteresis persisted_replacements_leave_room_for_more_rounds_without_edits
        PASS [   0.084s] (179/180) kiana-compaction::pruning_hysteresis increasing_rounds_through_high_water_leave_prefix_untouched
        PASS [   0.534s] (180/180) kiana-compaction::differential_ts_reference matches_ts_reference_for_random_sessions
────────────
     Summary [   1.383s] 180 tests run: 180 passed, 2 skipped
```

</details>

<details>
<summary><code>python3 scripts/check_architecture.py --check-ratchet --check-serde</code>（退出码 1）</summary>

```text
[PASS] ratchet (scanned_files=1523, baseline_entries=534, data_table_exempt_files=0, data_table_prod_lines=0)
[FAIL] serde (scanned_files=1523)
  crates/kiana-interactive/src/interactive_mode/commands/export_import_share.rs:495: use kiana-json instead of serde_json::to_string
  crates/kiana-interactive/src/render_core/approval.rs:1249: use kiana-json instead of serde_json::to_string
Architecture checks: FAIL (1/2)
```

</details>

<details>
<summary><code>python3 scripts/check_wasm_portability.py --strict-all</code>（退出码 0）</summary>

```text
[PASS] kiana-json (enforced, blockers=0)
[PASS] kiana-telemetry (enforced, blockers=0)
[PASS] kiana-ai (enforced, blockers=0)
[PASS] kiana-agent-core (enforced, blockers=0)
[PASS] kiana-compaction (enforced, blockers=0)
[PASS] kiana-session-core (enforced, blockers=0)
[PASS] kiana-sdk (enforced, blockers=0)
WASM portability checks: PASS (strict-all)
```

</details>

<details>
<summary><code>拆分前的架构与 Serde 检查</code>（退出码 1）</summary>

```text
[PASS] ratchet (scanned_files=1518, baseline_entries=534, data_table_exempt_files=0, data_table_prod_lines=0)
[FAIL] serde (scanned_files=1518)
  crates/kiana-interactive/src/interactive_mode/commands/export_import_share.rs:495: use kiana-json instead of serde_json::to_string
  crates/kiana-interactive/src/render_core/approval.rs:1249: use kiana-json instead of serde_json::to_string
Architecture checks: FAIL (1/2)
```

</details>

<details>
<summary><code>cargo clippy -p kiana-compaction --all-targets --no-deps -- -D warnings --cap-lints warn</code>（退出码 0）</summary>

```text
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
    Checking kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
    Checking kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
    Checking kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
    Checking kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
    Checking kiana-compaction v0.1.0 (/home/ctyun/code/kiana/crates/kiana-compaction)
warning: consider using `sort_by_key`
   --> crates/kiana-compaction/src/recovery.rs:269:5
    |
269 |     skills.sort_by(|left, right| right.called_at_ms.cmp(&left.called_at_ms));
    |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#unnecessary_sort_by
    = note: `-D clippy::unnecessary-sort-by` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(clippy::unnecessary_sort_by)]`
    = note: the `clippy::unnecessary_sort_by` lint ignores `-D warnings`
help: try
    |
269 -     skills.sort_by(|left, right| right.called_at_ms.cmp(&left.called_at_ms));
269 +     skills.sort_by_key(|left| std::cmp::Reverse(left.called_at_ms));
    |

warning: consider using `sort_by_key`
   --> crates/kiana-compaction/src/recovery.rs:500:5
    |
500 |     deduped.sort_by(|left, right| right.captured_at_ms.cmp(&left.captured_at_ms));
    |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#unnecessary_sort_by
help: try
    |
500 -     deduped.sort_by(|left, right| right.captured_at_ms.cmp(&left.captured_at_ms));
500 +     deduped.sort_by_key(|left| std::cmp::Reverse(left.captured_at_ms));
    |

warning: consider using `sort_by_key`
   --> crates/kiana-compaction/src/recovery.rs:570:5
    |
570 |     deduped.sort_by(|left, right| right.called_at_ms.cmp(&left.called_at_ms));
    |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#unnecessary_sort_by
help: try
    |
570 -     deduped.sort_by(|left, right| right.called_at_ms.cmp(&left.called_at_ms));
570 +     deduped.sort_by_key(|left| std::cmp::Reverse(left.called_at_ms));
    |

warning: `kiana-compaction` (lib) generated 3 warnings
warning: equality checks against false can be replaced by a negation
   --> crates/kiana-compaction/src/recovery.rs:679:17
    |
679 |         assert!(attachment.restored_files[0].excerpt_included == false);
    |                 ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^ help: try: `!attachment.restored_files[0].excerpt_included`
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#bool_comparison
    = note: `-D clippy::bool-comparison` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(clippy::bool_comparison)]`
    = note: the `clippy::bool_comparison` lint ignores `-D warnings`

warning: `kiana-compaction` (lib test) generated 4 warnings (3 duplicates) (run `cargo clippy --fix --lib -p kiana-compaction --tests -- --no-deps -D warnings --cap-lints warn` to apply 1 suggestion)
warning: use of a disallowed method `serde_json::to_string`
   --> crates/kiana-compaction/tests/compaction_summary_reasoning.rs:164:5
    |
164 |     serde_json::to_string(&context.as_context().messages).expect("serialize messages")
    |     ^^^^^^^^^^^^^^^^^^^^^
    |
    = note: Use kiana-json for stable JSON serialization (CLAUDE.md, hard constraint #3).
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#disallowed_methods
    = note: `-D clippy::disallowed-methods` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(clippy::disallowed_methods)]`
    = note: the `clippy::disallowed_methods` lint ignores `-D warnings`

warning: `kiana-compaction` (test "compaction_summary_reasoning") generated 1 warning
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 22.87s
```

</details>

<details>
<summary><code>RUSTDOCFLAGS="-D warnings --cap-lints warn" cargo doc -p kiana-compaction --no-deps</code>（退出码 0）</summary>

```text
 Documenting kiana-compaction v0.1.0 (/home/ctyun/code/kiana/crates/kiana-compaction)
warning: public documentation for `prepare_compaction_scoped` links to private item `prepare_from_projected`
   --> crates/kiana-compaction/src/compaction/preparation.rs:205:37
    |
205 | /// 逻辑与 [`prepare_compaction`] 共用 [`prepare_from_projected`]。
    |                                          ^^^^^^^^^^^^^^^^^^^^^^ this item is private
    |
    = note: this link will resolve properly if you pass `--document-private-items`
    = note: `-D rustdoc::private-intra-doc-links` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(rustdoc::private_intra_doc_links)]`
    = note: the `rustdoc::private_intra_doc_links` lint ignores `-D warnings`

warning: unresolved link to `compact`
  --> crates/kiana-compaction/src/pipeline.rs:97:21
   |
97 | /// 单次压缩的模型调用参数（与 [`compact`] 的位置参数一一对应，但可整体传递）。
   |                                  ^^^^^^^ no item named `compact` in scope
   |
   = help: to escape `[` and `]` characters, add '\' before them like `\[` or `\]`
   = note: `-D rustdoc::broken-intra-doc-links` implied by `-D warnings`
   = help: to override `-D warnings` add `#[allow(rustdoc::broken_intra_doc_links)]`
   = note: the `rustdoc::broken_intra_doc_links` lint ignores `-D warnings`

warning: unresolved link to `compact`
   --> crates/kiana-compaction/src/pipeline.rs:277:9
    |
277 | /// 与 [`compact`] 的差别只有摘要 prompt 与 prior summary 合并；split-turn 的拼接格式、
    |          ^^^^^^^ no item named `compact` in scope
    |
    = help: to escape `[` and `]` characters, add '\' before them like `\[` or `\]`

warning: `kiana-compaction` (lib doc) generated 3 warnings
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2.54s
   Generated /data/cargo-target/doc/kiana_compaction/index.html
```

</details>
