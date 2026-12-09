# W12-S2 验收报告

九条规定验收命令均通过。默认配置与 `easter-egg` 配置的严格 Clippy 和 Rustdoc 均零警告。Wave 7 记录的 9 处 Rustdoc 诊断已修复。Nextest 158 项通过，0 项失败，0 项跳过，全仓架构检查两项均通过。

## 实施内容

- 保留审批模式指示器和会话 diff 的公开文档跳转，将断链改指向真实公开项 `ApprovalModeIndicator::segment` 和 `collect_session_diff_with_runner`。在生成的 HTML 中核对了两处跳转目标。
- 将指向私有项的七处 Rustdoc 引用改为行内代码。涉及 `bash_execution.rs` 的 `set_executor_error`、`tasks_dialog.rs` 的三处 `sanitize_task_text`、`external_editor.rs` 的 `edit_in_external_editor_with_reason`，以及 `interactive_mode/commands/diff.rs` 的 `MAX_PATCH_LINES` 和 `MAX_UNTRACKED_BYTES`。五个文件的生产行数都与修改前一致。
- 处理组件中的 `int_plus_one`、`while_let_loop`、`needless_borrow` 和 `doc_lazy_continuation`。页脚仍预留一个分隔单元，会话预览仍在相同的读取上限内重试并沿用读取错误时的回退。
- 工作区权限编辑直接传播编辑和验证的错误，保持原有执行顺序。移除 Workbench 刷新分支末尾的多余 `return`。渲染器复用私有的 `TuiChildren` 类型别名，两个公开方法的参数类型保持等价。
- Workbench 回放用 `VecDeque::drain(..=index).next_back()` 获取同一帧，释放迭代器时仍移除整个前缀。保留命令解析的 `UiError` 返回类型，在 `parse` 和 `resolve` 上分别设置带原因的函数级 `result_large_err` 豁免。`async_trait` 自动生成的三处 `double_must_use` 诊断由 `ForegroundSource` 上带原因的局部豁免处理。

任务开始时工作区已有其他修改。本切片写入限于 `crates/kiana-interactive` 的 15 个源文件和本报告。执行了只读的仓库差异检查。42 个仓库 Cargo 清单及锁文件的 SHA-256 与起始快照逐一匹配。依赖范围与架构基线保持原值，源码增量中未使用 `serde_json::to_string`。

## 生产行数核对

下表使用 `scripts/check_architecture.py` 的计数口径和 `.config/arch-ratchet.json`。无单文件条目的文件按检查器的通用上限 600 行核对。15 个文件的最长函数和内联测试行数也在各自上限内。

| 源文件（相对于 `crates/kiana-interactive`） | 生产行数 | 上限 |
| --- | ---: | ---: |
| `src/components/approval_mode_indicator.rs` | 208 | 600 |
| `src/components/bash_execution.rs` | 497 | 497 |
| `src/components/footer.rs` | 1049 | 1049 |
| `src/components/session_selector.rs` | 2933 | 2937 |
| `src/components/settings_selector.rs` | 3053 | 3053 |
| `src/components/tasks_dialog.rs` | 2012 | 2012 |
| `src/components/tool_execution.rs` | 1254 | 1254 |
| `src/external_editor.rs` | 183 | 600 |
| `src/interactive_mode/commands/diff.rs` | 1039 | 1039 |
| `src/interactive_mode/commands/permissions.rs` | 696 | 702 |
| `src/interactive_mode/workbench_runtime.rs` | 1154 | 1155 |
| `src/tui_renderer.rs` | 1767 | 1767 |
| `src/workbench/core/commands.rs` | 559 | 560 |
| `src/workbench/core/local_source.rs` | 311 | 600 |
| `src/workbench/core/source.rs` | 74 | 600 |

## 验收命令和实际输出

所有命令均使用以下增量编译环境。工具链为 Rust 1.99.1、Cargo 1.99.1、cargo-nextest 0.9.151 和 Python 3.10.12。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-interactive -- --check` | 0 | 无输出 |
| `cargo check -p kiana-interactive --all-targets` | 0 | 编译通过 |
| `cargo check -p kiana-interactive --features easter-egg --all-targets` | 0 | 编译通过 |
| `cargo clippy -p kiana-interactive --lib --no-deps -- -D warnings` | 0 | 零警告 |
| `cargo clippy -p kiana-interactive --features easter-egg --lib --no-deps -- -D warnings` | 0 | 零警告 |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-interactive --no-deps` | 0 | 零警告，生成文档 |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-interactive --features easter-egg --no-deps` | 0 | 零警告，生成文档 |
| `cargo nextest run -p kiana-interactive --lib --test public_api --test-threads 4` | 0 | 158 项通过，0 项失败，0 项跳过 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | ratchet 和 serde 均通过 |

下列输出合并了标准输出和标准错误。

<details>
<summary>格式检查</summary>

`cargo fmt -p kiana-interactive -- --check` 退出 `0`。

标准输出与标准错误均为空。

</details>

<details>
<summary>默认配置全目标编译</summary>

`cargo check -p kiana-interactive --all-targets` 退出 `0`。

```text
    Checking kiana-compaction v0.1.0 (/home/ctyun/code/kiana/crates/kiana-compaction)
    Checking kiana-mcp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-mcp)
    Checking kiana-ext-api v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ext-api)
    Checking kiana-tools v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tools)
    Checking kiana-export v0.1.0 (/home/ctyun/code/kiana/crates/kiana-export)
    Checking kiana-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-extensions)
    Checking kiana-resources v0.1.0 (/home/ctyun/code/kiana/crates/kiana-resources)
    Checking kiana-builtin-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-builtin-extensions)
    Checking kiana-session v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session)
    Checking kiana-interactive v0.1.0 (/home/ctyun/code/kiana/crates/kiana-interactive)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 59.73s
```

</details>

<details>
<summary>easter-egg 全目标编译</summary>

`cargo check -p kiana-interactive --features easter-egg --all-targets` 退出 `0`。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-interactive v0.1.0 (/home/ctyun/code/kiana/crates/kiana-interactive)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2m 44s
```

</details>

<details>
<summary>默认配置严格 Clippy</summary>

`cargo clippy -p kiana-interactive --lib --no-deps -- -D warnings` 退出 `0`。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-interactive v0.1.0 (/home/ctyun/code/kiana/crates/kiana-interactive)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 24.40s
```

</details>

<details>
<summary>easter-egg 严格 Clippy</summary>

`cargo clippy -p kiana-interactive --features easter-egg --lib --no-deps -- -D warnings` 退出 `0`。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-interactive v0.1.0 (/home/ctyun/code/kiana/crates/kiana-interactive)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 24.37s
```

</details>

<details>
<summary>默认配置严格 Rustdoc</summary>

`RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-interactive --no-deps` 退出 `0`。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
    Checking kiana-chord v0.1.0 (/home/ctyun/code/kiana/crates/kiana-chord)
    Checking kiana-mcp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-mcp)
    Checking kiana-memory v0.1.0 (/home/ctyun/code/kiana/crates/kiana-memory)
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
    Checking kiana-builtin-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-builtin-extensions)
    Checking kiana-session v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session)
 Documenting kiana-interactive v0.1.0 (/home/ctyun/code/kiana/crates/kiana-interactive)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2m 17s
   Generated /data/cargo-target/doc/kiana_interactive/index.html
```

</details>

<details>
<summary>easter-egg 严格 Rustdoc</summary>

`RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-interactive --features easter-egg --no-deps` 退出 `0`。

```text
    Blocking waiting for file lock on build directory
 Documenting kiana-interactive v0.1.0 (/home/ctyun/code/kiana/crates/kiana-interactive)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 3m 20s
   Generated /data/cargo-target/doc/kiana_interactive/index.html
```

</details>

<details>
<summary>库与公开 API 测试</summary>

`cargo nextest run -p kiana-interactive --lib --test public_api --test-threads 4` 退出 `0`。

```text
   Compiling kiana-compaction v0.1.0 (/home/ctyun/code/kiana/crates/kiana-compaction)
   Compiling kiana-mcp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-mcp)
   Compiling kiana-ext-api v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ext-api)
   Compiling kiana-tools v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tools)
   Compiling kiana-export v0.1.0 (/home/ctyun/code/kiana/crates/kiana-export)
   Compiling kiana-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-extensions)
   Compiling kiana-resources v0.1.0 (/home/ctyun/code/kiana/crates/kiana-resources)
   Compiling kiana-builtin-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-builtin-extensions)
   Compiling kiana-session v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session)
   Compiling kiana-interactive v0.1.0 (/home/ctyun/code/kiana/crates/kiana-interactive)
    Finished `test` profile [unoptimized] target(s) in 1m 23s
────────────
 Nextest run ID 011a62a7-b826-4458-a984-13eef539094a with nextest profile: default
    Starting 158 tests across 2 binaries
        PASS [   0.018s] (  1/158) kiana-interactive assets::tests::base64_matches_rfc4648_vectors
        PASS [   0.022s] (  2/158) kiana-interactive bug_report::tests::formats_the_radius_gateway_host_like_the_js_url_api
        PASS [   0.031s] (  3/158) kiana-interactive assets::tests::bundled_png_is_byte_identical
        PASS [   0.033s] (  4/158) kiana-interactive components::bash_execution::tests::executor_error_sanitizes_multiline_reason_and_wraps_at_render_width
        PASS [   0.033s] (  5/158) kiana-interactive components::custom_editor::composer_tests::composer_keeps_drafts_and_cursor_when_resized
        PASS [   0.031s] (  6/158) kiana-interactive components::custom_editor::composer_tests::composer_shows_status_and_scroll_position_above_a_long_draft
        PASS [   0.028s] (  7/158) kiana-interactive components::custom_editor::composer_tests::composer_uses_rebound_submission_and_follow_up_keys
        PASS [   0.037s] (  8/158) kiana-interactive components::footer::tests::narrow_status_rows_keep_permission_and_fit_the_terminal
        PASS [   0.018s] (  9/158) kiana-interactive components::login_dialog::tests::cancelled_error_message_is_exact
        PASS [   0.017s] ( 10/158) kiana-interactive components::markdown_transform::tests::chains_transformers_in_registration_order
        PASS [   0.031s] ( 11/158) kiana-interactive components::footer::tests::narrow_workspace_row_keeps_current_directory_and_branch
        PASS [   0.018s] ( 12/158) kiana-interactive components::markdown_transform::tests::keeps_going_after_a_panicking_transformer
        PASS [   0.018s] ( 13/158) kiana-interactive components::markdown_transform::tests::passes_the_full_context
        PASS [   0.017s] ( 14/158) kiana-interactive components::permissions_dialog::tests::workspace_paths_use_the_engine_resolution
        PASS [   0.017s] ( 15/158) kiana-interactive components::radius_login_selector::tests::utf16_slice_matches_js_slice_semantics
        PASS [   0.017s] ( 16/158) kiana-interactive components::scoped_models_selector::tests::enable_all_and_clear_all_match_ts
        PASS [   0.030s] ( 17/158) kiana-interactive components::panel_opening::tests::opening_settles_after_two_repaints_and_preserves_width
        PASS [   0.021s] ( 18/158) kiana-interactive components::scoped_models_selector::tests::get_sorted_ids_keeps_enabled_order_then_the_rest
        PASS [   0.018s] ( 19/158) kiana-interactive components::scoped_models_selector::tests::move_does_not_wrap
        PASS [   0.019s] ( 20/158) kiana-interactive components::scoped_models_selector::tests::is_enabled_treats_none_as_all
        PASS [   0.020s] ( 21/158) kiana-interactive components::scoped_models_selector::tests::normalize_enabled_collapses_to_none_only_when_it_covers_everything
        PASS [   0.017s] ( 22/158) kiana-interactive components::session_selector::tests::extracts_only_user_assistant_and_tool_result_messages
        PASS [   0.020s] ( 23/158) kiana-interactive components::scoped_models_selector::tests::toggle_matches_ts
        PASS [   0.017s] ( 24/158) kiana-interactive components::session_selector::tests::formats_non_finite_dates_like_js
        PASS [   0.025s] ( 25/158) kiana-interactive components::session_selector::tests::formats_node_unlink_errors_like_node
        PASS [   0.019s] ( 26/158) kiana-interactive components::session_selector::tests::formats_relative_dates
        PASS [   0.021s] ( 27/158) kiana-interactive components::session_selector::tests::joins_text_blocks_and_summarizes_tool_calls
        PASS [   0.024s] ( 28/158) kiana-interactive components::session_selector::tests::keeps_only_the_last_messages_in_file_order
        PASS [   0.033s] ( 29/158) kiana-interactive components::session_selector::tests::grows_tail_window_for_large_single_message_file
        PASS [   0.023s] ( 30/158) kiana-interactive components::session_selector::tests::loads_preview_from_file_with_fallback_to_all_messages_text
        PASS [   0.020s] ( 31/158) kiana-interactive components::session_selector::tests::normalizes_control_characters_and_truncates_with_ellipsis
        PASS [   0.017s] ( 32/158) kiana-interactive components::session_selector::tests::reads_tail_and_drops_partial_first_line
        PASS [   0.017s] ( 33/158) kiana-interactive components::session_selector::tests::shortens_home_prefix
        PASS [   0.015s] ( 34/158) kiana-interactive components::session_selector_search::tests::empty_query_returns_name_filtered_input_order
        PASS [   0.023s] ( 35/158) kiana-interactive components::session_selector::tests::slow_preview_coalesces_selection_and_discards_closed_generation_without_runtime
        PASS [   0.018s] ( 36/158) kiana-interactive components::session_selector_search::tests::parses_quotes_and_unclosed_quotes
        PASS [   0.018s] ( 37/158) kiana-interactive components::session_selector_search::tests::quoted_phrase_normalizes_whitespace
        PASS [   0.028s] ( 38/158) kiana-interactive components::session_selector_search::tests::parses_regex_mode
        PASS [   0.024s] ( 39/158) kiana-interactive components::session_selector_search::tests::recent_filter_preserves_order
        PASS [   0.033s] ( 40/158) kiana-interactive components::settings_submenu::tests::select_submenu_preselects_but_filter_resets_to_first
        PASS [   0.030s] ( 41/158) kiana-interactive components::settings_submenu::tests::select_submenu_searchable_filter_resets_selection_and_reports_value
        PASS [   0.040s] ( 42/158) kiana-interactive components::settings_submenu::tests::select_submenu_retains_translated_empty_message_after_filtering
        PASS [   0.031s] ( 43/158) kiana-interactive components::settings_submenu::tests::stepped_submenu_completes_and_cancels_without_loop
        PASS [   0.034s] ( 44/158) kiana-interactive components::settings_submenu::tests::stepped_submenu_escape_goes_back_one_step
        PASS [   0.029s] ( 45/158) kiana-interactive components::settings_submenu::tests::stepped_submenu_loop_clears_context_and_returns_to_first_step
        PASS [   0.032s] ( 46/158) kiana-interactive components::status_indicator::tests::reduced_motion_keeps_the_first_custom_frame_and_respects_empty_frames
        PASS [   0.036s] ( 47/158) kiana-interactive components::settings_submenu::tests::stepped_submenu_prepends_step_label_to_description
        PASS [   0.031s] ( 48/158) kiana-interactive components::status_indicator::tests::reduced_motion_updates_elapsed_time_and_cancels_repaints
        PASS [   0.032s] ( 49/158) kiana-interactive components::status_indicator::tests::screen_reader_keeps_working_text_stable_without_timed_redraws
        PASS [   0.018s] ( 50/158) kiana-interactive components::tree_selector::tests::compacts_raw_keys_with_shared_prefix
        PASS [   0.017s] ( 51/158) kiana-interactive components::tree_selector::tests::normalizes_display_text
        PASS [   0.017s] ( 52/158) kiana-interactive external_editor::tests::complete_result_carries_the_edited_content
        PASS [   0.035s] ( 53/158) kiana-interactive components::status_indicator::tests::session_indicator_repaints_during_silent_work_and_stops_when_hidden
        PASS [   0.023s] ( 54/158) kiana-interactive external_editor::tests::reports_editor_exit_and_launch_failures
        PASS [   0.018s] ( 55/158) kiana-interactive external_editor::tests::supplies_wait_flags_only_when_missing
        PASS [   0.019s] ( 56/158) kiana-interactive interactive_mode::commands::copy_code::tests::handles_nested_fences_and_ignores_indented_code_and_html
        PASS [   0.020s] ( 57/158) kiana-interactive interactive_mode::commands::copy_code::tests::preserves_body_indentation_blank_lines_and_line_endings
        PASS [   0.022s] ( 58/158) kiana-interactive interactive_mode::commands::copy_code::tests::preserves_controls_in_text_sent_to_clipboard
        PASS [   0.096s] ( 59/158) kiana-interactive interactive_mode::commands::diff::tests::collects_staged_files_in_an_unborn_sha256_repository
        PASS [   0.101s] ( 60/158) kiana-interactive interactive_mode::commands::diff::tests::collects_modified_and_untracked_files_with_line_counts
        PASS [   0.107s] ( 61/158) kiana-interactive interactive_mode::commands::diff::tests::clean_repository_has_no_files
        PASS [   0.095s] ( 62/158) kiana-interactive interactive_mode::commands::diff::tests::compares_against_the_empty_tree_when_head_does_not_exist
        PASS [   0.017s] ( 63/158) kiana-interactive interactive_mode::commands::diff::tests::hunk_headers_default_the_omitted_count_to_one
        PASS [   0.089s] ( 64/158) kiana-interactive interactive_mode::commands::diff::tests::long_patches_are_truncated_with_a_note
        PASS [   0.094s] ( 65/158) kiana-interactive interactive_mode::commands::diff::tests::includes_staged_changes_and_reports_deleted_and_renamed_files
        PASS [   0.090s] ( 66/158) kiana-interactive interactive_mode::commands::diff::tests::marks_binary_files_without_patch_text
        PASS [   0.032s] ( 67/158) kiana-interactive interactive_mode::commands::diff::tests::reports_non_git_directories
        PASS [   0.017s] ( 68/158) kiana-interactive interactive_mode::commands::diff::tests::summary_reports_totals_and_renamed_display_path
        PASS [   0.167s] ( 69/158) kiana-interactive interactive_mode::commands::diff::tests::explicit_baseline_changes_the_comparison_point
        PASS [   0.089s] ( 70/158) kiana-interactive interactive_mode::commands::diff::tests::preserves_paths_with_spaces
        PASS [   0.024s] ( 71/158) kiana-interactive interactive_mode::commands::doctor::tests::report_includes_live_config_layers
        PASS [   0.018s] ( 72/158) kiana-interactive interactive_mode::commands::doctor::tests::report_renders_every_check_and_summary
        PASS [   0.133s] ( 73/158) kiana-interactive interactive_mode::commands::diff::tests::path_filter_limits_the_report
        PASS [   0.016s] ( 74/158) kiana-interactive interactive_mode::commands::permissions::tests::directory_grants_reject_invalid_add_dirs_without_overwriting_settings
        PASS [   0.087s] ( 75/158) kiana-interactive interactive_mode::commands::diff::tests::untracked_symlinks_are_not_read_outside_the_repository
        PASS [   0.095s] ( 76/158) kiana-interactive interactive_mode::commands::diff::tests::untracked_binary_files_are_flagged
        PASS [   0.018s] ( 77/158) kiana-interactive interactive_mode::commands::permissions::tests::directory_grants_treat_null_arrays_as_absent
        PASS [   0.018s] ( 78/158) kiana-interactive interactive_mode::commands::permissions::tests::shorthand_path_rules_are_deleted_with_engine_normalization
        PASS [   0.020s] ( 79/158) kiana-interactive interactive_mode::composer::tests::compaction_hints_show_distinct_queues_without_expanding_each_hint
        PASS [   0.019s] ( 80/158) kiana-interactive interactive_mode::events::tests::background_task_id_reads_task_id_from_details
        PASS [   0.018s] ( 81/158) kiana-interactive interactive_mode::events::tests::background_task_id_requires_non_empty_string
        PASS [   0.021s] ( 82/158) kiana-interactive interactive_mode::events::tests::streaming_batch_keeps_latest_snapshots_and_flushes_before_message_end
        PASS [   0.018s] ( 83/158) kiana-interactive interactive_mode::events::tests::turn_end_notification_requires_enabled_setting
        PASS [   0.018s] ( 84/158) kiana-interactive interactive_mode::events::tests::turn_end_notification_skips_retry_ends
        PASS [   0.025s] ( 85/158) kiana-interactive interactive_mode::events::tests::turn_end_notification_skips_user_abortion
        PASS [   0.021s] ( 86/158) kiana-interactive interactive_mode::events::tests::turn_end_notification_uses_last_assistant_message
        PASS [   0.019s] ( 87/158) kiana-interactive interactive_mode::events::tests::turn_end_notification_without_assistant_message
        PASS [   0.018s] ( 88/158) kiana-interactive interactive_mode::input::tests::clipboard_path_separator_uses_the_ecmascript_whitespace_set
        PASS [   0.017s] ( 89/158) kiana-interactive interactive_mode::input::tests::image_paste_reports_the_node_fs_error_shape
        PASS [   0.017s] ( 90/158) kiana-interactive interactive_mode::render::tests::formats_untrusted_project_banner_verbatim
        PASS [   0.020s] ( 91/158) kiana-interactive interactive_mode::lifecycle::tests::node_fs_panic_payload_renders_the_node_message
        PASS [   0.019s] ( 92/158) kiana-interactive interactive_mode::render_core_host::tests::block_user_content_is_reconstructed_for_matching
        PASS [   0.022s] ( 93/158) kiana-interactive interactive_mode::render_core_host::tests::disabled_host_is_a_noop
        PASS [   0.020s] ( 94/158) kiana-interactive interactive_mode::render_core_host::tests::echo_consumes_the_matching_pending_message
        PASS [   0.076s] ( 95/158) kiana-interactive interactive_mode::lifecycle::pipe_lifetime_tests::registrations_keep_the_signal_fd_and_preserve_errno_on_a_full_pipe
        PASS [   0.022s] ( 96/158) kiana-interactive interactive_mode::render_core_host::tests::lines_are_scoped_to_the_conversation
        PASS [   0.024s] ( 97/158) kiana-interactive interactive_mode::render_core_host::tests::locale_changes_pending_wording
        PASS [   0.018s] ( 98/158) kiana-interactive interactive_mode::render_core_host::tests::prompt_error_marks_the_last_submission_retryable
        PASS [   0.025s] ( 99/158) kiana-interactive interactive_mode::render_core_host::tests::set_locale_rebuilds_the_translator_in_place
        PASS [   0.017s] (100/158) kiana-interactive interactive_mode::tests::agent_session_event_is_clone_and_send
        PASS [   0.021s] (101/158) kiana-interactive interactive_mode::render_core_host::tests::tick_turns_a_stale_submission_into_a_retryable_error
        PASS [   0.017s] (102/158) kiana-interactive interactive_mode::tests::custom_editor_receives_the_autocomplete_provider
        PASS [   0.178s] (103/158) kiana-interactive interactive_mode::tests::does_not_suggest_reports_for_cancellations
        PASS [   0.166s] (104/158) kiana-interactive interactive_mode::tests::does_not_suggest_reports_for_retryable_provider_failures
        PASS [   0.015s] (105/158) kiana-interactive interactive_mode::tests::encodes_uri_components_like_javascript
        PASS [   0.029s] (106/158) kiana-interactive interactive_mode::tests::editor_proxy_address_resolves_to_the_mounted_component
        PASS [   0.018s] (107/158) kiana-interactive interactive_mode::tests::expandable_text_can_be_downcast_from_a_component_reference
        PASS [   0.017s] (108/158) kiana-interactive interactive_mode::tests::formats_crash_timestamp_in_the_local_timezone
        PASS [   0.019s] (109/158) kiana-interactive interactive_mode::tests::formats_invalid_crash_timestamps_as_invalid_date
        PASS [   0.018s] (110/158) kiana-interactive interactive_mode::tests::formats_multiple_extension_matches
        PASS [   0.019s] (111/158) kiana-interactive interactive_mode::tests::login_provider_options_use_locale_compare_order
        PASS [   0.035s] (112/158) kiana-interactive interactive_mode::tests::install_reporting_retries_failure_and_stamps_success_per_version
        PASS [   0.017s] (113/158) kiana-interactive interactive_mode::tests::node_path_options_do_not_expand_tilde
        PASS [   0.016s] (114/158) kiana-interactive interactive_mode::tests::path_basename_matches_node_posix
        PASS [   0.017s] (115/158) kiana-interactive interactive_mode::tests::posix_relative_returns_empty_for_equal_paths
        PASS [   0.024s] (116/158) kiana-interactive interactive_mode::tests::prefixes_autocomplete_descriptions_with_js_truthiness
        PASS [   0.857s] (117/158) kiana-interactive interactive_mode::commands::model::tests::interactive_default_paths_honor_always_thinking_setting
        PASS [   0.020s] (118/158) kiana-interactive interactive_mode::tests::prompt_errors_use_the_ts_unknown_error_fallback
        PASS [   0.017s] (119/158) kiana-interactive interactive_mode::tests::quotes_only_when_needed
        PASS [   0.788s] (120/158) kiana-interactive interactive_mode::tests::changing_locale_updates_the_main_tui_in_place
        PASS [   0.018s] (121/158) kiana-interactive interactive_mode::tests::render_core_flag_is_read_once_at_construction
        PASS [   0.545s] (122/158) kiana-interactive interactive_mode::tests::program_status_reports_the_session_name_while_inner_is_borrowed
        PASS [   0.210s] (123/158) kiana-interactive interactive_mode::tests::suggests_reports_for_unexpected_errors
        PASS [   0.570s] (124/158) kiana-interactive interactive_mode::tests::reload_keybindings_updates_the_manager_the_global_and_the_editor
        PASS [   0.026s] (125/158) kiana-interactive interactive_mode::workbench_runtime::refresh_tests::footer_uses_rebound_and_unbound_work_shortcuts
        PASS [   0.201s] (126/158) kiana-interactive interactive_mode::tests::unexpected_module_errors_are_candidates_for_the_bug_hint
        PASS [   0.024s] (127/158) kiana-interactive interactive_mode::workbench_runtime::refresh_tests::malformed_digest_preview_respects_character_boundaries
        PASS [   0.023s] (128/158) kiana-interactive interactive_mode::workbench_runtime::refresh_tests::only_latest_request_for_current_session_can_install
        PASS [   0.028s] (129/158) kiana-interactive model_search::tests::hides_names_that_restate_the_id
        PASS [   0.029s] (130/158) kiana-interactive model_search::tests::requires_single_character_words_to_match_a_whole_token
        PASS [   0.024s] (131/158) kiana-interactive model_search::tests::search_text_matches_ts_formula
        PASS [   0.028s] (132/158) kiana-interactive model_search::tests::splits_on_non_letters_and_numbers
        PASS [   0.033s] (133/158) kiana-interactive model_search::tests::shows_names_with_words_the_id_lacks
        PASS [   0.018s] (134/158) kiana-interactive program_status_reporter::tests::first_line_splits_on_r_optional_n_and_trims
        PASS [   0.018s] (135/158) kiana-interactive program_status_reporter::tests::status_json_uses_ts_key_order
        PASS [   0.020s] (136/158) kiana-interactive render_core::approval::reader_tests::approval_escapes_display_controls_and_keeps_request_and_line_structure
        PASS [   0.023s] (137/158) kiana-interactive render_core::approval::reader_tests::linear_approval_wraps_the_request_and_only_changes_the_final_selection_line
        PASS [   0.019s] (138/158) kiana-interactive render_core::i18n::tests::empty_builtin_dir_does_not_probe_the_working_directory
        PASS [   0.022s] (139/158) kiana-interactive render_core::i18n::tests::empty_builtin_dir_falls_back_to_the_compiled_pack
        PASS [   0.018s] (140/158) kiana-interactive session_share::tests::accepts_any_truthy_radius_artifact_like_the_ts_flow
        PASS [   0.017s] (141/158) kiana-interactive session_share::tests::cancellation_is_the_default_share_confirmation_choice
        PASS [   0.016s] (142/158) kiana-interactive session_share::tests::confirmation_message_describes_the_actual_destination_payload
        PASS [   0.018s] (143/158) kiana-interactive session_share::tests::describes_each_share_destination_from_settings
        PASS [   0.015s] (144/158) kiana-interactive session_share::tests::formats_node_fs_write_errors_with_open_or_write_syscalls
        PASS [   0.017s] (145/158) kiana-interactive session_share::tests::formats_the_radius_upload_error_like_a_js_template_literal
        PASS [   0.016s] (146/158) kiana-interactive session_share::tests::parses_bearer_headers_with_ecmascript_semantics
        PASS [   0.017s] (147/158) kiana-interactive session_share::tests::share_entry_ids_are_eight_random_lowercase_hex_characters
        PASS [   0.018s] (148/158) kiana-interactive session_share::tests::summarizes_uploaded_jsonl_by_record_count_and_byte_length
        PASS [   0.734s] (149/158) kiana-interactive interactive_mode::tests::render_core_pending_user_message_is_rendered_and_consumed_by_the_echo
        PASS [   0.029s] (150/158) kiana-interactive session_share::tests::write_errors_use_the_node_fs_message_shape
        PASS [   0.034s] (151/158) kiana-interactive session_share::tests::treats_an_empty_api_key_as_absent_and_falls_back_to_the_bearer_header
        PASS [   0.036s] (152/158) kiana-interactive::public_api component_barrel_types_resolve_from_crate_root
        PASS [   0.017s] (153/158) kiana-interactive::public_api create_login_menu_selector_signature_is_public
        PASS [   0.018s] (154/158) kiana-interactive::public_api crate_root_reexports_are_the_same_items_as_the_submodules
        PASS [   0.016s] (155/158) kiana-interactive::public_api mode_entry_points_resolve_from_crate_root
        PASS [   0.017s] (156/158) kiana-interactive::public_api exported_functions_resolve_from_crate_root
        PASS [   1.639s] (157/158) kiana-interactive interactive_mode::tests::mermaid_transformer_follows_the_current_sessions_settings_manager
        PASS [   0.555s] (158/158) kiana-interactive::public_api default_features_skip_3d_playback_but_keep_local_timer
────────────
     Summary [   3.009s] 158 tests run: 158 passed, 0 skipped
```

</details>

<details>
<summary>全仓架构检查</summary>

`python3 scripts/check_architecture.py --check-ratchet --check-serde` 退出 `0`。

```text
[PASS] ratchet (scanned_files=1826, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1826)
Architecture checks: PASS (2/2)
```

</details>
