# W7-S4 交互模式拆分与验收结果

2026-12-02，北京时间。规定的八条验收命令全部执行完毕，最终均返回 0。

## 实施结果

- 将 `LocalTimer` 及原有构造和 `Timer` 实现移入 49 行的 `components/local_timer.rs`。Armin 动画、扩展 UI 和状态指示器使用独立模块。原 `components::easter_egg_3d::LocalTimer` 路径在两种构建中均重导出同一类型。
- `easter-egg` 是默认关闭的空依赖特性。开启时在原路径编译完整引擎，保留原有播放行为和三参数 `play_kiana_logo_3d(renderer, column, row)`。默认构建按任务提供单参数 `play_kiana_logo_3d(renderer) -> bool`。默认的两条同步播放入口均返回 `false`，异步入口直接完成。新增的一项默认特性回归测试使用虚拟全屏终端，验证同步返回值、异步入口不创建覆盖层、独立计时器可触发回调，以及 `/arminsayshi` 分发后渲染 `ARMIN SAYS HI`。引擎专测文件整体受特性门控。
- 导出、导入和分享命令的字符串引用改用 `kiana_json::js_string::js_quote`。审批参数摘要先脱敏，再用 `kiana_json::js_object::stringify`，沿用原 500 字符截断和省略号逻辑。
- 从磁盘上的 4,917 行入口开始拆分，保留现有模块入口、公开路径及 crate 内访问路径。构造阶段、启动和事件循环、补全、TUI 挂载和切换均沿用原执行顺序。27 项原有内联测试移入 `interactive_mode/tests.rs`，同一文件也承载测试专用的空终端。
- 本切片写入限于 `crates/kiana-interactive` 和本报告。原有未提交修改纳入逐文件对照，Git 操作均为只读。清单增量只有 `[features]` 段，新增外部依赖为 0。

## 模块与函数规模

物理行数和函数跨度采用仓库架构检查器的 Rust 词法扫描。入口及 11 个新生产模块均满足 600 行文件上限和 120 行函数上限。

| 文件 | 物理行数 | 最长生产函数行数 |
| --- | ---: | ---: |
| `interactive_mode.rs` | 561 | 34 |
| `interactive_mode/initialization.rs` | 580 | 118 |
| `interactive_mode/startup.rs` | 534 | 66 |
| `interactive_mode/main_loop.rs` | 310 | 89 |
| `interactive_mode/terminal_runtime.rs` | 435 | 119 |
| `interactive_mode/theme_runtime.rs` | 143 | 17 |
| `interactive_mode/autocomplete.rs` | 539 | 103 |
| `interactive_mode/autocomplete_items.rs` | 139 | 30 |
| `interactive_mode/editor.rs` | 318 | 15 |
| `interactive_mode/presentation.rs` | 399 | 99 |
| `interactive_mode/display_paths.rs` | 272 | 39 |
| `interactive_mode/diagnostics.rs` | 262 | 34 |

## 验收环境

Linux x86_64，Rust 和 Cargo 1.99.1，cargo-nextest 0.9.151。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

## 规定验收命令

| 命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-interactive -- --check` | 0 | 标准输出和标准错误均为空 |
| `cargo check -p kiana-interactive --all-targets` | 0 | 所有目标编译检查通过 |
| `cargo check -p kiana-interactive --features easter-egg --all-targets` | 0 | 所有目标编译检查通过 |
| `cargo nextest run -p kiana-interactive --test public_api --test interactive_mode_workbench --test interactive_mode_extension_ui --test-threads 4` | 0 | 41 项通过，0 项失败，0 项跳过 |
| `cargo nextest run -p kiana-interactive --features easter-egg --test easter_egg_3d --test public_api --test-threads 4` | 0 | 38 项通过，0 项失败，0 项跳过 |
| `cargo nextest run -p kiana-interactive --lib --test-threads 4` | 0 | 152 项通过，0 项失败，0 项跳过 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | ratchet 与 serde 同时通过，serde 违规为 0 |
| `git diff Cargo.lock` | 0 | 对 HEAD 的既有差异为 +16 行，字节内容及 diff 输出与任务前一致 |

## 补充验证

- 默认集成命令首次退出 100。41 项中 37 项通过，4 项 Workbench 测试在创建持久化会话目录时收到 `Read-only file system (os error 30)`。仅为重跑进程设置 `KIANA_CODING_AGENT_DIR=/tmp/kiana-w7-s4.uDD203/agent-default-tests`，沿用四个规定的增量编译变量，并执行同一条 Nextest 命令。重跑后 31 项扩展 UI、4 项 Workbench 和 6 项公开 API 测试全部通过。启用特性的集成组有 33 项 3D 测试和 5 项公开 API 测试。
- 默认和启用特性分别执行了 `cargo clippy -p kiana-interactive --all-targets -- --no-deps` 和 `cargo clippy -p kiana-interactive --features easter-egg --all-targets -- --no-deps`，均退出 0。每轮记录的 27 条带源码位置的诊断全部落在与任务开始时逐字节一致的文件中，新增诊断为 0。
- `git diff --check -- crates/kiana-interactive` 退出 0。`Cargo.lock` 及其 `git diff Cargo.lock` 输出分别通过起始快照的字节比对。锁文件的 SHA-256 为 `823de8e46dd4f5709c0932c936f72a78a644432e396019def96236b6ca609305`。
- `interactive_mode/tests.rs` 为纯测试模块，共 757 行。新生产模块中最长的文件为 `initialization.rs`，最长的函数为 `terminal_runtime.rs` 中的 `switch_tui_mode`。
- 严格 Rustdoc 分别执行了 `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-interactive --no-deps` 和 `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-interactive --features easter-egg --no-deps`，均退出 101。两轮的 9 处诊断相同，均为任务开始前已有的未解析链接或公开文档指向私有项，分布在 `approval_mode_indicator.rs:23`、`bash_execution.rs:21`、`tasks_dialog.rs:86,478,1606`、`external_editor.rs:26` 和 `interactive_mode/commands/diff.rs:21,43,44`。已将这五个文件与起始快照逐字节比对，变更范围内的 Rustdoc 诊断为 0。

## 规定命令的实际输出

格式检查的标准输出和标准错误均为空。以下各段保留对应命令的合并输出。

<details>
<summary>默认全目标编译检查</summary>

```text
    Blocking waiting for file lock on build directory
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 3m 54s
```

</details>

<details>
<summary>启用特性的全目标编译检查</summary>

```text
    Blocking waiting for file lock on build directory
    Checking kiana-interactive v0.1.0 (/home/ctyun/code/kiana/crates/kiana-interactive)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 44.40s
```

</details>

<details>
<summary>默认集成测试</summary>

```text
    Finished `test` profile [unoptimized] target(s) in 0.59s
────────────
 Nextest run ID 68912c9e-620f-4cbe-90f1-ed3253de0306 with nextest profile: default
    Starting 41 tests across 3 binaries
        PASS [   0.761s] ( 1/41) kiana-interactive::interactive_mode_extension_ui clear_status_indicator_reserves_height_only_for_standalone_rows
        PASS [   0.778s] ( 2/41) kiana-interactive::interactive_mode_extension_ui clear_status_indicator_reserves_no_row_in_fullscreen_for_a_custom_editor
        PASS [   0.779s] ( 3/41) kiana-interactive::interactive_mode_extension_ui clipboard_paths_from_a_custom_editor_have_no_cursor_spacing
        PASS [   1.274s] ( 4/41) kiana-interactive::interactive_mode_extension_ui closing_a_lower_overlay_keeps_the_topmost_overlay
        PASS [   0.706s] ( 5/41) kiana-interactive::interactive_mode_extension_ui compaction_queue_writes_history_to_the_active_editor
        PASS [   0.759s] ( 6/41) kiana-interactive::interactive_mode_extension_ui custom_overlay_uses_component_width_and_disposes_on_close
        PASS [   0.813s] ( 7/41) kiana-interactive::interactive_mode_extension_ui composer_hints_follow_the_active_extension_editor
        PASS [   0.607s] ( 8/41) kiana-interactive::interactive_mode_extension_ui dialog_from_another_thread_receives_its_answer
        PASS [   0.684s] ( 9/41) kiana-interactive::interactive_mode_extension_ui every_status_indicator_respects_the_editor_embed_opt_in
        PASS [   0.695s] (10/41) kiana-interactive::interactive_mode_extension_ui follow_up_keeps_editor_text_when_no_submit_handler_exists
        PASS [   0.683s] (11/41) kiana-interactive::interactive_mode_extension_ui overlay_custom_ui_reclaims_input_after_inline_custom_ui_closes
        PASS [   0.591s] (12/41) kiana-interactive::interactive_mode_extension_ui removes_a_hidden_dialog_when_its_signal_aborts
        PASS [   0.743s] (13/41) kiana-interactive::interactive_mode_extension_ui reset_extension_ui_leaves_pending_dialogs_unresolved
        PASS [   0.705s] (14/41) kiana-interactive::interactive_mode_extension_ui right_click_paste_feeds_the_focused_editor_a_bracketed_paste
        PASS [   0.709s] (15/41) kiana-interactive::interactive_mode_extension_ui right_click_paste_targets_the_focused_extension_dialog
        PASS [   0.709s] (16/41) kiana-interactive::interactive_mode_extension_ui right_click_paste_targets_the_focused_overlay_component
        PASS [   0.747s] (17/41) kiana-interactive::interactive_mode_extension_ui set_custom_editor_component_keeps_existing_handlers
        PASS [   0.808s] (18/41) kiana-interactive::interactive_mode_extension_ui set_custom_editor_component_copies_default_editor_handlers
        PASS [   0.763s] (19/41) kiana-interactive::interactive_mode_extension_ui set_theme_goes_through_the_theme_controller
        PASS [   0.616s] (20/41) kiana-interactive::interactive_mode_extension_ui set_theme_persists_valid_names_and_ignores_invalid_ones
        PASS [   0.692s] (21/41) kiana-interactive::interactive_mode_extension_ui set_tools_expanded_expands_rendered_tool_rows
        PASS [   0.664s] (22/41) kiana-interactive::interactive_mode_extension_ui shows_a_confirm_opened_from_an_inline_custom_component_and_then_restores_the_component
        PASS [   0.659s] (23/41) kiana-interactive::interactive_mode_extension_ui shows_the_earlier_confirm_again_after_the_later_one_is_answered
        PASS [   0.841s] (24/41) kiana-interactive::interactive_mode_extension_ui set_tools_expanded_applies_to_the_active_header_and_loaded_resources
        PASS [   0.576s] (25/41) kiana-interactive::interactive_mode_extension_ui stacks_wrapper_factories_and_merges_their_trigger_characters
        PASS [   0.600s] (26/41) kiana-interactive::interactive_mode_extension_ui stacks_concurrent_inline_custom_components
        PASS [   0.714s] (27/41) kiana-interactive::interactive_mode_extension_ui swapping_editors_keeps_the_active_status_indicator_visible
        PASS [   0.700s] (28/41) kiana-interactive::interactive_mode_extension_ui sync_getters_read_live_state_not_a_stale_snapshot
        PASS [   0.572s] (29/41) kiana-interactive::interactive_mode_extension_ui sync_getters_read_the_published_snapshot_and_notify_renders
        PASS [   0.803s] (30/41) kiana-interactive::interactive_mode_extension_ui sync_setters_are_visible_to_getters_before_the_ui_loop_processes_them
        PASS [   0.819s] (31/41) kiana-interactive::interactive_mode_extension_ui widget_footer_and_header_components_are_disposed_on_replace
        PASS [   0.714s] (32/41) kiana-interactive::interactive_mode_workbench readonly_workbench_blocks_focus_shortcut_mutation
        PASS [   0.019s] (33/41) kiana-interactive::public_api component_barrel_types_resolve_from_crate_root
        PASS [   0.017s] (34/41) kiana-interactive::public_api crate_root_reexports_are_the_same_items_as_the_submodules
        PASS [   0.021s] (35/41) kiana-interactive::public_api create_login_menu_selector_signature_is_public
        PASS [   1.131s] (36/41) kiana-interactive::interactive_mode_workbench inline_four_layer_strip_mounts_when_workbench_enabled_and_stays_hidden_when_disabled
        PASS [   0.019s] (37/41) kiana-interactive::public_api exported_functions_resolve_from_crate_root
        PASS [   0.017s] (38/41) kiana-interactive::public_api mode_entry_points_resolve_from_crate_root
        PASS [   0.783s] (39/41) kiana-interactive::interactive_mode_workbench slash_work_board_and_hotkeys_open_focus_and_close_workbench_overlay
        PASS [   0.711s] (40/41) kiana-interactive::interactive_mode_workbench strip_replays_latest_finished_run_from_the_ledger
        PASS [   0.612s] (41/41) kiana-interactive::public_api default_features_skip_3d_playback_but_keep_local_timer
────────────
     Summary [   6.943s] 41 tests run: 41 passed, 0 skipped
```

</details>

<details>
<summary>启用特性的集成测试</summary>

```text
   Compiling kiana-interactive v0.1.0 (/home/ctyun/code/kiana/crates/kiana-interactive)
    Finished `test` profile [unoptimized] target(s) in 40.04s
────────────
 Nextest run ID 77d04ab0-f308-4402-b10a-0fa604e2c9ea with nextest profile: default
    Starting 38 tests across 2 binaries
        PASS [   0.018s] ( 1/38) kiana-interactive::easter_egg_3d colors_fallback_follows_the_theme
        PASS [   0.031s] ( 2/38) kiana-interactive::easter_egg_3d block_raster_matches_ts_bit_for_bit
        PASS [   0.043s] ( 3/38) kiana-interactive::easter_egg_3d eager_entry_pumps_terminal_replies_while_awaiting_colors
        PASS [   0.022s] ( 4/38) kiana-interactive::easter_egg_3d external_overlay_removal_resets_the_module_playing_flag
        PASS [   0.035s] ( 5/38) kiana-interactive::easter_egg_3d every_frame_is_exactly_as_wide_as_the_viewport
        PASS [   0.010s] ( 6/38) kiana-interactive::easter_egg_3d glyph_ink_matches_ts
        PASS [   0.009s] ( 7/38) kiana-interactive::easter_egg_3d hash_matches_ts_imul_chain
        PASS [   0.008s] ( 8/38) kiana-interactive::easter_egg_3d hypot_and_round_follow_javascript
        PASS [   0.018s] ( 9/38) kiana-interactive::easter_egg_3d input_and_mouse_trigger_close_without_hiding_during_dispatch
        PASS [   0.020s] (10/38) kiana-interactive::easter_egg_3d invalidate_rebuilds_the_cell_cache
        PASS [   0.022s] (11/38) kiana-interactive::easter_egg_3d lazy_entries_play_in_fullscreen_and_skip_when_an_overlay_exists
        PASS [   0.039s] (12/38) kiana-interactive::easter_egg_3d js_sin_cos_match_v8_fdlibm_bit_for_bit
        PASS [   0.123s] (13/38) kiana-interactive::easter_egg_3d eager_entry_queries_terminal_colors_then_plays
        PASS [   0.021s] (14/38) kiana-interactive::easter_egg_3d lazy_entry_captures_the_screen_before_playing
        PASS [   0.022s] (15/38) kiana-interactive::easter_egg_3d lazy_entries_require_the_alternate_screen
        PASS [   0.028s] (16/38) kiana-interactive::easter_egg_3d lazy_entry_queries_and_applies_terminal_colors
        PASS [   0.010s] (17/38) kiana-interactive::easter_egg_3d lighting_constants_match_ts
        PASS [   0.215s] (18/38) kiana-interactive::easter_egg_3d armin_frames_match_ts
        PASS [   0.022s] (19/38) kiana-interactive::easter_egg_3d logo_frames_match_ts
        PASS [   0.011s] (20/38) kiana-interactive::easter_egg_3d parse_screen_edge_cases_match_ts
        PASS [   0.011s] (21/38) kiana-interactive::easter_egg_3d parse_screen_matches_ts
        PASS [   0.010s] (22/38) kiana-interactive::easter_egg_3d parse_screen_throws_on_invalid_indexed_colors_like_ts
        PASS [   0.012s] (23/38) kiana-interactive::easter_egg_3d parse_screen_skips_esc_before_multibyte_characters
        PASS [   0.107s] (24/38) kiana-interactive::easter_egg_3d lazy_entry_defers_the_timeline_until_the_color_reply
        PASS [   0.021s] (25/38) kiana-interactive::easter_egg_3d prepare_cells_matches_ts
        PASS [   0.020s] (26/38) kiana-interactive::easter_egg_3d render_without_a_timer_finishes_after_a_second_without_renders
        PASS [   0.012s] (27/38) kiana-interactive::easter_egg_3d rotation_smooth_spin_and_mix_match_ts
        PASS [   0.024s] (28/38) kiana-interactive::easter_egg_3d render_without_a_timer_finishes_itself_at_exit_end
        PASS [   0.023s] (29/38) kiana-interactive::easter_egg_3d second_close_in_input_hides_the_frame_and_finishes_after_dispatch
        PASS [   0.020s] (30/38) kiana-interactive::easter_egg_3d timer_drives_frames_and_finishes_after_exit
        PASS [   0.018s] (31/38) kiana-interactive::easter_egg_3d timer_finishes_when_nothing_rendered_for_a_second
        PASS [   0.009s] (32/38) kiana-interactive::public_api component_barrel_types_resolve_from_crate_root
        PASS [   0.011s] (33/38) kiana-interactive::public_api crate_root_reexports_are_the_same_items_as_the_submodules
        PASS [   0.011s] (34/38) kiana-interactive::public_api create_login_menu_selector_signature_is_public
        PASS [   0.009s] (35/38) kiana-interactive::public_api mode_entry_points_resolve_from_crate_root
        PASS [   0.009s] (36/38) kiana-interactive::public_api exported_functions_resolve_from_crate_root
        PASS [   0.190s] (37/38) kiana-interactive::easter_egg_3d lazy_entry_ignores_late_color_replies_after_the_query_timeout
        PASS [   0.607s] (38/38) kiana-interactive::easter_egg_3d shuffle_steps_match_ts
────────────
     Summary [   0.879s] 38 tests run: 38 passed, 0 skipped
```

</details>

<details>
<summary>库单元测试</summary>

```text
   Compiling kiana-interactive v0.1.0 (/home/ctyun/code/kiana/crates/kiana-interactive)
    Finished `test` profile [unoptimized] target(s) in 37.45s
────────────
 Nextest run ID 43c242b2-b380-45de-ac3d-e65981ee988c with nextest profile: default
    Starting 152 tests across 1 binary
        PASS [   0.018s] (  1/152) kiana-interactive bug_report::tests::formats_the_radius_gateway_host_like_the_js_url_api
        PASS [   0.021s] (  2/152) kiana-interactive assets::tests::base64_matches_rfc4648_vectors
        PASS [   0.033s] (  3/152) kiana-interactive assets::tests::bundled_png_is_byte_identical
        PASS [   0.036s] (  4/152) kiana-interactive components::bash_execution::tests::executor_error_sanitizes_multiline_reason_and_wraps_at_render_width
        PASS [   0.030s] (  5/152) kiana-interactive components::custom_editor::composer_tests::composer_keeps_drafts_and_cursor_when_resized
        PASS [   0.028s] (  6/152) kiana-interactive components::custom_editor::composer_tests::composer_shows_status_and_scroll_position_above_a_long_draft
        PASS [   0.026s] (  7/152) kiana-interactive components::custom_editor::composer_tests::composer_uses_rebound_submission_and_follow_up_keys
        PASS [   0.017s] (  8/152) kiana-interactive components::login_dialog::tests::cancelled_error_message_is_exact
        PASS [   0.038s] (  9/152) kiana-interactive components::footer::tests::narrow_status_rows_keep_permission_and_fit_the_terminal
        PASS [   0.029s] ( 10/152) kiana-interactive components::footer::tests::narrow_workspace_row_keeps_current_directory_and_branch
        PASS [   0.022s] ( 11/152) kiana-interactive components::markdown_transform::tests::chains_transformers_in_registration_order
        PASS [   0.019s] ( 12/152) kiana-interactive components::markdown_transform::tests::keeps_going_after_a_panicking_transformer
        PASS [   0.024s] ( 13/152) kiana-interactive components::markdown_transform::tests::passes_the_full_context
        PASS [   0.022s] ( 14/152) kiana-interactive components::permissions_dialog::tests::workspace_paths_use_the_engine_resolution
        PASS [   0.021s] ( 15/152) kiana-interactive components::radius_login_selector::tests::utf16_slice_matches_js_slice_semantics
        PASS [   0.034s] ( 16/152) kiana-interactive components::panel_opening::tests::opening_settles_after_two_repaints_and_preserves_width
        PASS [   0.019s] ( 17/152) kiana-interactive components::scoped_models_selector::tests::enable_all_and_clear_all_match_ts
        PASS [   0.020s] ( 18/152) kiana-interactive components::scoped_models_selector::tests::is_enabled_treats_none_as_all
        PASS [   0.025s] ( 19/152) kiana-interactive components::scoped_models_selector::tests::get_sorted_ids_keeps_enabled_order_then_the_rest
        PASS [   0.018s] ( 20/152) kiana-interactive components::scoped_models_selector::tests::move_does_not_wrap
        PASS [   0.022s] ( 21/152) kiana-interactive components::scoped_models_selector::tests::normalize_enabled_collapses_to_none_only_when_it_covers_everything
        PASS [   0.018s] ( 22/152) kiana-interactive components::scoped_models_selector::tests::toggle_matches_ts
        PASS [   0.016s] ( 23/152) kiana-interactive components::session_selector::tests::formats_node_unlink_errors_like_node
        PASS [   0.017s] ( 24/152) kiana-interactive components::session_selector::tests::extracts_only_user_assistant_and_tool_result_messages
        PASS [   0.019s] ( 25/152) kiana-interactive components::session_selector::tests::formats_non_finite_dates_like_js
        PASS [   0.031s] ( 26/152) kiana-interactive components::session_selector::tests::joins_text_blocks_and_summarizes_tool_calls
        PASS [   0.033s] ( 27/152) kiana-interactive components::session_selector::tests::formats_relative_dates
        PASS [   0.044s] ( 28/152) kiana-interactive components::session_selector::tests::grows_tail_window_for_large_single_message_file
        PASS [   0.034s] ( 29/152) kiana-interactive components::session_selector::tests::keeps_only_the_last_messages_in_file_order
        PASS [   0.018s] ( 30/152) kiana-interactive components::session_selector::tests::normalizes_control_characters_and_truncates_with_ellipsis
        PASS [   0.019s] ( 31/152) kiana-interactive components::session_selector::tests::loads_preview_from_file_with_fallback_to_all_messages_text
        PASS [   0.017s] ( 32/152) kiana-interactive components::session_selector::tests::shortens_home_prefix
        PASS [   0.022s] ( 33/152) kiana-interactive components::session_selector::tests::reads_tail_and_drops_partial_first_line
        PASS [   0.018s] ( 34/152) kiana-interactive components::session_selector_search::tests::empty_query_returns_name_filtered_input_order
        PASS [   0.024s] ( 35/152) kiana-interactive components::session_selector::tests::slow_preview_coalesces_selection_and_discards_closed_generation_without_runtime
        PASS [   0.021s] ( 36/152) kiana-interactive components::session_selector_search::tests::parses_quotes_and_unclosed_quotes
        PASS [   0.018s] ( 37/152) kiana-interactive components::session_selector_search::tests::quoted_phrase_normalizes_whitespace
        PASS [   0.017s] ( 38/152) kiana-interactive components::session_selector_search::tests::recent_filter_preserves_order
        PASS [   0.029s] ( 39/152) kiana-interactive components::session_selector_search::tests::parses_regex_mode
        PASS [   0.026s] ( 40/152) kiana-interactive components::settings_submenu::tests::select_submenu_preselects_but_filter_resets_to_first
        PASS [   0.029s] ( 41/152) kiana-interactive components::settings_submenu::tests::select_submenu_retains_translated_empty_message_after_filtering
        PASS [   0.028s] ( 42/152) kiana-interactive components::settings_submenu::tests::select_submenu_searchable_filter_resets_selection_and_reports_value
        PASS [   0.028s] ( 43/152) kiana-interactive components::settings_submenu::tests::stepped_submenu_completes_and_cancels_without_loop
        PASS [   0.033s] ( 44/152) kiana-interactive components::settings_submenu::tests::stepped_submenu_escape_goes_back_one_step
        PASS [   0.030s] ( 45/152) kiana-interactive components::settings_submenu::tests::stepped_submenu_loop_clears_context_and_returns_to_first_step
        PASS [   0.026s] ( 46/152) kiana-interactive components::status_indicator::tests::reduced_motion_keeps_the_first_custom_frame_and_respects_empty_frames
        PASS [   0.029s] ( 47/152) kiana-interactive components::settings_submenu::tests::stepped_submenu_prepends_step_label_to_description
        PASS [   0.020s] ( 48/152) kiana-interactive components::tree_selector::tests::compacts_raw_keys_with_shared_prefix
        PASS [   0.029s] ( 49/152) kiana-interactive components::status_indicator::tests::screen_reader_keeps_working_text_stable_without_timed_redraws
        PASS [   0.028s] ( 50/152) kiana-interactive components::status_indicator::tests::session_indicator_repaints_during_silent_work_and_stops_when_hidden
        PASS [   0.036s] ( 51/152) kiana-interactive components::status_indicator::tests::reduced_motion_updates_elapsed_time_and_cancels_repaints
        PASS [   0.018s] ( 52/152) kiana-interactive components::tree_selector::tests::normalizes_display_text
        PASS [   0.017s] ( 53/152) kiana-interactive external_editor::tests::complete_result_carries_the_edited_content
        PASS [   0.016s] ( 54/152) kiana-interactive external_editor::tests::supplies_wait_flags_only_when_missing
        PASS [   0.020s] ( 55/152) kiana-interactive external_editor::tests::reports_editor_exit_and_launch_failures
        PASS [   0.017s] ( 56/152) kiana-interactive interactive_mode::commands::copy_code::tests::handles_nested_fences_and_ignores_indented_code_and_html
        PASS [   0.019s] ( 57/152) kiana-interactive interactive_mode::commands::copy_code::tests::preserves_body_indentation_blank_lines_and_line_endings
        PASS [   0.018s] ( 58/152) kiana-interactive interactive_mode::commands::copy_code::tests::preserves_controls_in_text_sent_to_clipboard
        PASS [   0.099s] ( 59/152) kiana-interactive interactive_mode::commands::diff::tests::compares_against_the_empty_tree_when_head_does_not_exist
        PASS [   0.103s] ( 60/152) kiana-interactive interactive_mode::commands::diff::tests::collects_staged_files_in_an_unborn_sha256_repository
        PASS [   0.016s] ( 61/152) kiana-interactive interactive_mode::commands::diff::tests::hunk_headers_default_the_omitted_count_to_one
        PASS [   0.143s] ( 62/152) kiana-interactive interactive_mode::commands::diff::tests::clean_repository_has_no_files
        PASS [   0.144s] ( 63/152) kiana-interactive interactive_mode::commands::diff::tests::collects_modified_and_untracked_files_with_line_counts
        PASS [   0.088s] ( 64/152) kiana-interactive interactive_mode::commands::diff::tests::long_patches_are_truncated_with_a_note
        PASS [   0.099s] ( 65/152) kiana-interactive interactive_mode::commands::diff::tests::includes_staged_changes_and_reports_deleted_and_renamed_files
        PASS [   0.087s] ( 66/152) kiana-interactive interactive_mode::commands::diff::tests::marks_binary_files_without_patch_text
        PASS [   0.029s] ( 67/152) kiana-interactive interactive_mode::commands::diff::tests::reports_non_git_directories
        PASS [   0.164s] ( 68/152) kiana-interactive interactive_mode::commands::diff::tests::explicit_baseline_changes_the_comparison_point
        PASS [   0.020s] ( 69/152) kiana-interactive interactive_mode::commands::diff::tests::summary_reports_totals_and_renamed_display_path
        PASS [   0.088s] ( 70/152) kiana-interactive interactive_mode::commands::diff::tests::preserves_paths_with_spaces
        PASS [   0.023s] ( 71/152) kiana-interactive interactive_mode::commands::doctor::tests::report_includes_live_config_layers
        PASS [   0.133s] ( 72/152) kiana-interactive interactive_mode::commands::diff::tests::path_filter_limits_the_report
        PASS [   0.084s] ( 73/152) kiana-interactive interactive_mode::commands::diff::tests::untracked_binary_files_are_flagged
        PASS [   0.022s] ( 74/152) kiana-interactive interactive_mode::commands::doctor::tests::report_renders_every_check_and_summary
        PASS [   0.085s] ( 75/152) kiana-interactive interactive_mode::commands::diff::tests::untracked_symlinks_are_not_read_outside_the_repository
        PASS [   0.018s] ( 76/152) kiana-interactive interactive_mode::commands::permissions::tests::directory_grants_reject_invalid_add_dirs_without_overwriting_settings
        PASS [   0.018s] ( 77/152) kiana-interactive interactive_mode::commands::permissions::tests::directory_grants_treat_null_arrays_as_absent
        PASS [   0.022s] ( 78/152) kiana-interactive interactive_mode::commands::permissions::tests::shorthand_path_rules_are_deleted_with_engine_normalization
        PASS [   0.017s] ( 79/152) kiana-interactive interactive_mode::events::tests::background_task_id_reads_task_id_from_details
        PASS [   0.019s] ( 80/152) kiana-interactive interactive_mode::composer::tests::compaction_hints_show_distinct_queues_without_expanding_each_hint
        PASS [   0.017s] ( 81/152) kiana-interactive interactive_mode::events::tests::background_task_id_requires_non_empty_string
        PASS [   0.017s] ( 82/152) kiana-interactive interactive_mode::events::tests::streaming_batch_keeps_latest_snapshots_and_flushes_before_message_end
        PASS [   0.016s] ( 83/152) kiana-interactive interactive_mode::events::tests::turn_end_notification_requires_enabled_setting
        PASS [   0.016s] ( 84/152) kiana-interactive interactive_mode::events::tests::turn_end_notification_skips_retry_ends
        PASS [   0.016s] ( 85/152) kiana-interactive interactive_mode::events::tests::turn_end_notification_skips_user_abortion
        PASS [   0.016s] ( 86/152) kiana-interactive interactive_mode::events::tests::turn_end_notification_uses_last_assistant_message
        PASS [   0.021s] ( 87/152) kiana-interactive interactive_mode::events::tests::turn_end_notification_without_assistant_message
        PASS [   0.016s] ( 88/152) kiana-interactive interactive_mode::input::tests::clipboard_path_separator_uses_the_ecmascript_whitespace_set
        PASS [   0.021s] ( 89/152) kiana-interactive interactive_mode::input::tests::image_paste_reports_the_node_fs_error_shape
        PASS [   0.020s] ( 90/152) kiana-interactive interactive_mode::lifecycle::tests::node_fs_panic_payload_renders_the_node_message
        PASS [   0.016s] ( 91/152) kiana-interactive interactive_mode::render::tests::formats_untrusted_project_banner_verbatim
        PASS [   0.018s] ( 92/152) kiana-interactive interactive_mode::render_core_host::tests::disabled_host_is_a_noop
        PASS [   0.020s] ( 93/152) kiana-interactive interactive_mode::render_core_host::tests::block_user_content_is_reconstructed_for_matching
        PASS [   0.019s] ( 94/152) kiana-interactive interactive_mode::render_core_host::tests::lines_are_scoped_to_the_conversation
        PASS [   0.019s] ( 95/152) kiana-interactive interactive_mode::render_core_host::tests::echo_consumes_the_matching_pending_message
        PASS [   0.074s] ( 96/152) kiana-interactive interactive_mode::lifecycle::pipe_lifetime_tests::registrations_keep_the_signal_fd_and_preserve_errno_on_a_full_pipe
        PASS [   0.019s] ( 97/152) kiana-interactive interactive_mode::render_core_host::tests::prompt_error_marks_the_last_submission_retryable
        PASS [   0.023s] ( 98/152) kiana-interactive interactive_mode::render_core_host::tests::locale_changes_pending_wording
        PASS [   0.018s] ( 99/152) kiana-interactive interactive_mode::render_core_host::tests::tick_turns_a_stale_submission_into_a_retryable_error
        PASS [   0.017s] (100/152) kiana-interactive interactive_mode::tests::agent_session_event_is_clone_and_send
        PASS [   0.028s] (101/152) kiana-interactive interactive_mode::render_core_host::tests::set_locale_rebuilds_the_translator_in_place
        PASS [   0.017s] (102/152) kiana-interactive interactive_mode::tests::custom_editor_receives_the_autocomplete_provider
        PASS [   0.170s] (103/152) kiana-interactive interactive_mode::tests::does_not_suggest_reports_for_cancellations
        PASS [   0.164s] (104/152) kiana-interactive interactive_mode::tests::does_not_suggest_reports_for_retryable_provider_failures
        PASS [   0.018s] (105/152) kiana-interactive interactive_mode::tests::encodes_uri_components_like_javascript
        PASS [   0.032s] (106/152) kiana-interactive interactive_mode::tests::editor_proxy_address_resolves_to_the_mounted_component
        PASS [   0.018s] (107/152) kiana-interactive interactive_mode::tests::expandable_text_can_be_downcast_from_a_component_reference
        PASS [   0.017s] (108/152) kiana-interactive interactive_mode::tests::formats_crash_timestamp_in_the_local_timezone
        PASS [   0.018s] (109/152) kiana-interactive interactive_mode::tests::formats_invalid_crash_timestamps_as_invalid_date
        PASS [   0.018s] (110/152) kiana-interactive interactive_mode::tests::formats_multiple_extension_matches
        PASS [   0.017s] (111/152) kiana-interactive interactive_mode::tests::login_provider_options_use_locale_compare_order
        PASS [   0.044s] (112/152) kiana-interactive interactive_mode::tests::install_reporting_retries_failure_and_stamps_success_per_version
        PASS [   0.021s] (113/152) kiana-interactive interactive_mode::tests::node_path_options_do_not_expand_tilde
        PASS [   0.020s] (114/152) kiana-interactive interactive_mode::tests::path_basename_matches_node_posix
        PASS [   0.018s] (115/152) kiana-interactive interactive_mode::tests::posix_relative_returns_empty_for_equal_paths
        PASS [   0.018s] (116/152) kiana-interactive interactive_mode::tests::prefixes_autocomplete_descriptions_with_js_truthiness
        PASS [   0.840s] (117/152) kiana-interactive interactive_mode::commands::model::tests::interactive_default_paths_honor_always_thinking_setting
        PASS [   0.019s] (118/152) kiana-interactive interactive_mode::tests::prompt_errors_use_the_ts_unknown_error_fallback
        PASS [   0.020s] (119/152) kiana-interactive interactive_mode::tests::quotes_only_when_needed
        PASS [   0.751s] (120/152) kiana-interactive interactive_mode::tests::changing_locale_updates_the_main_tui_in_place
        PASS [   0.019s] (121/152) kiana-interactive interactive_mode::tests::render_core_flag_is_read_once_at_construction
        PASS [   0.558s] (122/152) kiana-interactive interactive_mode::tests::program_status_reports_the_session_name_while_inner_is_borrowed
        PASS [   0.170s] (123/152) kiana-interactive interactive_mode::tests::suggests_reports_for_unexpected_errors
        PASS [   0.556s] (124/152) kiana-interactive interactive_mode::tests::reload_keybindings_updates_the_manager_the_global_and_the_editor
        PASS [   0.171s] (125/152) kiana-interactive interactive_mode::tests::unexpected_module_errors_are_candidates_for_the_bug_hint
        PASS [   0.019s] (126/152) kiana-interactive interactive_mode::workbench_runtime::refresh_tests::footer_uses_rebound_and_unbound_work_shortcuts
        PASS [   0.016s] (127/152) kiana-interactive interactive_mode::workbench_runtime::refresh_tests::malformed_digest_preview_respects_character_boundaries
        PASS [   0.017s] (128/152) kiana-interactive interactive_mode::workbench_runtime::refresh_tests::only_latest_request_for_current_session_can_install
        PASS [   0.024s] (129/152) kiana-interactive model_search::tests::hides_names_that_restate_the_id
        PASS [   0.023s] (130/152) kiana-interactive model_search::tests::requires_single_character_words_to_match_a_whole_token
        PASS [   0.018s] (131/152) kiana-interactive model_search::tests::search_text_matches_ts_formula
        PASS [   0.027s] (132/152) kiana-interactive model_search::tests::shows_names_with_words_the_id_lacks
        PASS [   0.026s] (133/152) kiana-interactive model_search::tests::splits_on_non_letters_and_numbers
        PASS [   0.017s] (134/152) kiana-interactive program_status_reporter::tests::first_line_splits_on_r_optional_n_and_trims
        PASS [   0.018s] (135/152) kiana-interactive program_status_reporter::tests::status_json_uses_ts_key_order
        PASS [   0.019s] (136/152) kiana-interactive render_core::approval::reader_tests::approval_escapes_display_controls_and_keeps_request_and_line_structure
        PASS [   0.017s] (137/152) kiana-interactive render_core::approval::reader_tests::linear_approval_wraps_the_request_and_only_changes_the_final_selection_line
        PASS [   0.017s] (138/152) kiana-interactive render_core::i18n::tests::empty_builtin_dir_does_not_probe_the_working_directory
        PASS [   0.021s] (139/152) kiana-interactive render_core::i18n::tests::empty_builtin_dir_falls_back_to_the_compiled_pack
        PASS [   0.017s] (140/152) kiana-interactive session_share::tests::accepts_any_truthy_radius_artifact_like_the_ts_flow
        PASS [   0.021s] (141/152) kiana-interactive session_share::tests::cancellation_is_the_default_share_confirmation_choice
        PASS [   0.018s] (142/152) kiana-interactive session_share::tests::confirmation_message_describes_the_actual_destination_payload
        PASS [   0.017s] (143/152) kiana-interactive session_share::tests::describes_each_share_destination_from_settings
        PASS [   0.016s] (144/152) kiana-interactive session_share::tests::formats_node_fs_write_errors_with_open_or_write_syscalls
        PASS [   0.017s] (145/152) kiana-interactive session_share::tests::formats_the_radius_upload_error_like_a_js_template_literal
        PASS [   0.017s] (146/152) kiana-interactive session_share::tests::parses_bearer_headers_with_ecmascript_semantics
        PASS [   0.017s] (147/152) kiana-interactive session_share::tests::summarizes_uploaded_jsonl_by_record_count_and_byte_length
        PASS [   0.020s] (148/152) kiana-interactive session_share::tests::share_entry_ids_are_eight_random_lowercase_hex_characters
        PASS [   0.710s] (149/152) kiana-interactive interactive_mode::tests::render_core_pending_user_message_is_rendered_and_consumed_by_the_echo
        PASS [   0.018s] (150/152) kiana-interactive session_share::tests::write_errors_use_the_node_fs_message_shape
        PASS [   0.018s] (151/152) kiana-interactive session_share::tests::treats_an_empty_api_key_as_absent_and_falls_back_to_the_bearer_header
        PASS [   1.641s] (152/152) kiana-interactive interactive_mode::tests::mermaid_transformer_follows_the_current_sessions_settings_manager
────────────
     Summary [   2.795s] 152 tests run: 152 passed, 0 skipped
```

</details>

<details>
<summary>全仓架构和 serde 检查</summary>

```text
[PASS] ratchet (scanned_files=1699, baseline_entries=521, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1699)
Architecture checks: PASS (2/2)
```

</details>

<details>
<summary>锁文件差异</summary>

```text
diff --git a/Cargo.lock b/Cargo.lock
index 998212c..d312064 100644
--- a/Cargo.lock
+++ b/Cargo.lock
@@ -2546,6 +2546,7 @@ dependencies = [
  "dirs",
  "futures",
  "globset",
+ "hex",
  "indexmap",
  "insta",
  "kiana-agent-core",
@@ -2628,6 +2629,7 @@ dependencies = [
  "async-trait",
  "encoding_rs",
  "filetime",
+ "getrandom 0.4.3",
  "indexmap",
  "insta",
  "kiana-agent-core",
@@ -2730,6 +2732,7 @@ dependencies = [
  "getrandom 0.4.3",
  "glob",
  "globset",
+ "hex",
  "ignore",
  "image 0.25.10",
  "indexmap",
@@ -2750,6 +2753,7 @@ dependencies = [
  "semver",
  "serde",
  "serde_json",
+ "sha2 0.11.1",
  "tempfile",
  "thiserror 2.0.21",
  "tokio",
@@ -2841,6 +2845,7 @@ dependencies = [
  "kiana-ai",
  "kiana-chord",
  "kiana-durable",
+ "kiana-json",
  "libc",
  "ryu",
  "serde",
@@ -2877,6 +2882,7 @@ dependencies = [
  "libc",
  "num-bigint 0.4.6",
  "reqwest",
+ "rustix",
  "ryu",
  "serde",
  "serde_json",
@@ -3051,6 +3057,7 @@ dependencies = [
  "async-trait",
  "chrono",
  "dirs",
+ "errno",
  "futures",
  "indexmap",
  "insta",
@@ -3109,9 +3116,11 @@ dependencies = [
  "ignore",
  "indexmap",
  "kiana-json",
+ "libc",
  "regex",
  "serde",
  "serde_json",
+ "sha2 0.11.1",
  "tempfile",
  "thiserror 2.0.21",
  "tokio",
@@ -3154,6 +3163,7 @@ dependencies = [
  "async-trait",
  "dirs",
  "filetime",
+ "kiana-json",
  "libc",
  "regex",
  "serde",
@@ -3170,6 +3180,7 @@ version = "0.1.0"
 dependencies = [
  "ignore",
  "kiana-core",
+ "kiana-json",
  "kiana-sandbox",
  "serde",
  "serde_json",
@@ -3219,6 +3230,7 @@ name = "kiana-rpc-print"
 version = "0.1.0"
 dependencies = [
  "async-trait",
+ "errno",
  "futures",
  "http-body-util",
  "hyper",
@@ -3342,9 +3354,11 @@ name = "kiana-telemetry"
 version = "0.1.0"
 dependencies = [
  "async-trait",
+ "http-body-util",
  "indexmap",
  "insta",
  "kiana-json",
+ "regex",
  "reqwest",
  "serde",
  "serde_json",
@@ -3404,6 +3418,7 @@ dependencies = [
  "tokio",
  "tokio-util",
  "unicode-normalization",
+ "windows-sys 0.61.2",
 ]
 
 [[package]]
@@ -6135,6 +6150,7 @@ dependencies = [
  "bytes",
  "futures-core",
  "futures-sink",
+ "futures-util",
  "libc",
  "pin-project-lite",
  "tokio",
```

</details>
