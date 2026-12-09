# W16-S7 执行结果

2026 年 12 月 3 日（北京时间）完成。THEME-001、THEME-002 及本切片规定的 THEME-003/005 修复均已实现。五条验收命令全部退出 0，Nextest 在 11 个测试二进制中运行 119 项，全部通过。架构和序列化检查均通过。

## 实现与回归覆盖

| 审计项 | 实现 | 回归覆盖 |
| --- | --- | --- |
| THEME-001 · 按名加载和热重载 | `load_theme_json`、`set_theme` 和 `start_theme_watcher` 统一校验名称，仅接受一个普通路径组件，拒绝分隔符、NUL、`..` 和跨平台路径前缀。打开前检查规范路径及常规文件类型，打开后复核目录、路径和文件句柄，通过后才读入内容。违规路径和缺失文件均返回 `Theme not found: {name}`。热重载复用启动时固定的规范目录并再次校验。已登记主题使用加载时的文档快照导出。 | 非法名称与缺失文件错误一致，目录外有效 JSON、无效文本和悬空链接均被拒绝，目录内链接可读，替换监视目录后拒绝重载，已登记主题的来源文件被替换后仍只使用原快照。 |
| THEME-002 · OSC 启动与 DEC 2031 | 非 TTY 和 `TERM=dumb` 跳过 OSC。TTY 启动时若输入尚不能独立分发，异步入口只做一次非阻塞轮询，把后续处理交给 `pump()`。独立分发输入的宿主可选择等待 OSC，查询期限为 100 ms。DEC 2031 先应用新外观，再由下一次 `pump()` 发起复查并补做重绘。旧外观的 OSC 回复失效，控制器最多保留 8 个未完成查询。 | 首次轮询即返回、假宿主注入的 DEC 2031 报文经 TUI 解析后完成明暗切换、旧回复被忽略、迟到回复只触发一次延迟重绘、查询上限和取消等待后可续接。 |
| THEME-003 · CLI 语法高亮 | `build_cli_highlight_theme(&Arc<Theme>)` 的 formatter 捕获同一主题快照，逐 token 排版不再读取全局主题锁。`default` scope 使用 `MdCodeBlock`。扫描前检查 512 KiB 总长度、10,000 行和 4 KiB 单行长度，超限时保留原文分行和普通代码块样式。 | Rust 关键字、默认基础着色，以及三种独立的超限输入。 |
| THEME-005 · 色彩能力及主题求解 | `kiana-theme::TerminalColorMode` 提供禁色、ANSI 16 色、256 色和真彩四档。非空 `NO_COLOR`（含 `0`）或 `TERM=dumb` 停止发出前景、背景色 SGR，保留文本属性。16 色使用标准明暗 SGR，RGB 和扩展索引映射到最近的基础色。系统主题把 NaN 饱和度视为默认值 1.0，松弛后复用终端前景前逐个表面检查 WCAG 4.5:1。未知背景或禁色时，以成对的反显和复位序列标出选区和搜索命中。 | 禁色、16 色 SGR、NaN 和无穷值、中灰背景的正文与面板对比度、无背景及禁色时的反显和复位。 |

四档色彩模式通过 `Theme::terminal_color_mode()` 和 `THEME.terminal_color_mode()` 读取。原有的 `get_color_mode()` 继续返回供 TUI 旧接口使用的两档能力值。

Wave 18 的宿主在分发终端输入后、渲染前调用 `InteractiveThemeController::pump(&mut host)`，并在空闲时同样调用，使无回复的查询也能在期限到达后收尾。调用需处于启用时间驱动的 Tokio 运行时。DEC 与重绘在本切片由解析协议报文的测试宿主验证。真终端贯通和 Wave 18 调用方接线未验证，macOS 与 Windows 文件句柄分支仅通过独立目标类型检查。

## 范围与架构门槛

仅编辑 `crates/kiana-theme` 及本结果报告。`Cargo.toml` 与 `Cargo.lock` 的 SHA-256 在执行前后均一致。未使用 Git 写命令。新增代码未引入 `serde_json::to_string`。

| 生产源文件 | 生产行数 | 最长函数行数 | 适用上限（生产行数 / 函数行数） |
| --- | ---: | ---: | ---: |
| `color_mode.rs` | 116 | 24 | 600 / 120 |
| `theme/cli_highlight.rs` | 129 | 47 | 600 / 120 |
| `theme/custom_theme_files.rs` | 183 | 29 | 600 / 120 |
| `theme.rs` | 1,574 | 86 | 1,588 / 90 |
| `theme_controller.rs` | 853 | 31 | 972 / 31 |
| `system_theme.rs` | 1,636 | 251 | 1,675 / 251 |

`system_theme.rs` 的 251 行最长函数为既有求解入口。本次所有新增函数均在 120 行内。

## 验收命令与原始输出

环境为 Linux x86_64、Rust 1.99.1、cargo-nextest 0.9.151。验收进程继承 `TERM=dumb` 和 `NO_COLOR=1`。断言色彩字节的用例单独固定所需终端环境。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

首次编译检查发现高亮回归测试的闭包借用问题，首次 Clippy 检查发现多余的同类型转换。两处修正后，按任务顺序重新执行全部五条命令。以下为最后一轮输出。

### `cargo fmt -p kiana-theme -- --check`

退出码 0。

标准输出和标准错误均为空。

### `cargo check -p kiana-theme --all-targets`

退出码 0。

```text
    Checking kiana-theme v0.1.0 (/home/ctyun/code/kiana/crates/kiana-theme)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.85s
```

### `cargo clippy -p kiana-theme --lib --bins --no-deps -- -D warnings`

退出码 0。

```text
    Checking kiana-theme v0.1.0 (/home/ctyun/code/kiana/crates/kiana-theme)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.53s
```

### `cargo nextest run -p kiana-theme --test-threads 4`

退出码 0。

<details>
<summary>展开 Nextest 原始输出</summary>

```text
   Compiling kiana-theme v0.1.0 (/home/ctyun/code/kiana/crates/kiana-theme)
    Finished `test` profile [unoptimized] target(s) in 5.41s
────────────
 Nextest run ID 0ebfb999-67f9-482a-941a-e6f14153640a with nextest profile: default
    Starting 119 tests across 11 binaries
        PASS [   0.011s] (  1/119) kiana-theme system_theme::tests::terminal_appearance_prefers_the_reported_foreground_direction
        PASS [   0.011s] (  2/119) kiana-theme system_theme::tests::solve_order_is_a_depth_first_post_order
        PASS [   0.012s] (  3/119) kiana-theme assets::tests::assets_are_the_published_theme_documents
        PASS [   0.015s] (  4/119) kiana-theme system_theme::tests::indexed_colors_cover_every_token
        PASS [   0.010s] (  5/119) kiana-theme theme::custom_theme_files::tests::reads_local_links_and_rejects_replacement_of_the_canonical_directory
        PASS [   0.010s] (  6/119) kiana-theme theme::tests::accepts_documents_that_json_parse_accepts
        PASS [   0.016s] (  7/119) kiana-theme system_theme::tests::wcag_contrast_matches_the_reference_values
        PASS [   0.018s] (  8/119) kiana-theme theme::tests::border_color_helpers_map_thinking_levels_and_delegate_to_the_proxy
        PASS [   0.011s] (  9/119) kiana-theme theme::tests::get_language_from_path_maps_extensions_like_the_reference_table
        PASS [   0.019s] ( 10/119) kiana-theme theme::tests::built_in_names_that_live_on_object_prototype_fail_like_javascript
        PASS [   0.020s] ( 11/119) kiana-theme theme::tests::current_theme_tracks_the_global_theme_and_notifies_the_callback
        PASS [   0.020s] ( 12/119) kiana-theme theme::tests::init_theme_falls_back_to_system_for_a_missing_theme
        PASS [   0.019s] ( 13/119) kiana-theme theme::tests::invalid_names_return_theme_not_found_before_loading
        PASS [   0.020s] ( 14/119) kiana-theme theme::tests::is_light_theme_uses_the_theme_appearance
        PASS [   0.009s] ( 15/119) kiana-theme theme::tests::js_trim_semantics_apply_to_auto_settings_and_colorfgbg
        PASS [   0.009s] ( 16/119) kiana-theme theme::tests::okhsl_literal_detection_is_ascii_case_insensitive_only
        PASS [   0.021s] ( 17/119) kiana-theme theme::tests::load_theme_json_reports_unknown_and_source_less_themes
        PASS [   0.019s] ( 18/119) kiana-theme theme::tests::markdown_and_list_themes_read_the_global_theme_lazily
        PASS [   0.012s] ( 19/119) kiana-theme theme::tests::parse_theme_json_content_reports_syntax_errors_and_strips_the_bom
        PASS [   0.021s] ( 20/119) kiana-theme theme::tests::reads_invalid_utf8_like_nodes_utf8_decoder
        PASS [   0.009s] ( 21/119) kiana-theme theme::tests::reports_v8_json_syntax_errors_like_the_reference
        PASS [   0.036s] ( 22/119) kiana-theme theme::tests::raw_name_and_appearance_follow_the_unvalidated_document
        PASS [   0.030s] ( 23/119) kiana-theme theme::tests::registered_theme_export_uses_the_loaded_document
        PASS [   0.021s] ( 24/119) kiana-theme theme::tests::source_info_is_settable_and_background_ansi_is_exposed
        PASS [   0.022s] ( 25/119) kiana-theme theme::tests::theme_proxy_reports_missing_initialization_and_delegates_to_the_current_theme
        PASS [   0.010s] ( 26/119) kiana-theme theme_controller::tests::request_terminal_colors_applies_the_result_and_late_replies
        PASS [   0.011s] ( 27/119) kiana-theme theme_schema::tests::accepts_the_builtin_document_and_optional_tokens
        PASS [   0.009s] ( 28/119) kiana-theme theme_schema::tests::aggregates_missing_tokens_in_alphabetical_order
        PASS [   0.010s] ( 29/119) kiana-theme theme_schema::tests::caps_errors_at_typeboxes_max_errors_like_the_reference
        PASS [   0.010s] ( 30/119) kiana-theme theme_schema::tests::converts_documents_into_typed_theme_json
        PASS [   0.010s] ( 31/119) kiana-theme theme_schema::tests::create_theme_error_order_matches_the_reference
        PASS [   0.009s] ( 32/119) kiana-theme theme_schema::tests::ok_lch_or_hsl_is_ascii_case_insensitive_only
        PASS [   0.012s] ( 33/119) kiana-theme theme_schema::tests::rejects_names_with_slashes_before_schema_validation
        PASS [   0.012s] ( 34/119) kiana-theme theme_schema::tests::reports_literal_union_type_errors_for_non_string_appearance
        PASS [   0.009s] ( 35/119) kiana-theme theme_schema::tests::reports_missing_colors_and_other_errors_together
        PASS [   0.011s] ( 36/119) kiana-theme theme_schema::tests::reports_root_and_export_errors
        PASS [   0.011s] ( 37/119) kiana-theme theme_schema::tests::reports_union_and_range_errors_in_typebox_order
        PASS [   0.011s] ( 38/119) kiana-theme theme_schema::tests::resolves_variable_references
        PASS [   0.009s] ( 39/119) kiana-theme theme_schema::tests::typed_var_resolution_uses_object_prototype_members
        PASS [   0.010s] ( 40/119) kiana-theme theme_schema::tests::unvalidated_colors_accept_prototype_named_keys
        PASS [   0.012s] ( 41/119) kiana-theme theme_schema::tests::validator_reports_keys_in_javascript_object_order
        PASS [   0.011s] ( 42/119) kiana-theme theme_schema::tests::variable_lookup_uses_javascript_in_semantics
        PASS [   0.012s] ( 43/119) kiana-theme theme_schema::tests::vars_keys_with_line_terminators_are_not_validated
        PASS [   0.008s] ( 44/119) kiana-theme theme_tokens::tests::descriptors_follow_the_token_declaration_order
        PASS [   0.008s] ( 45/119) kiana-theme theme_tokens::tests::theme_color_and_bg_partition_every_token
        PASS [   0.009s] ( 46/119) kiana-theme theme_tokens::tests::fallbacks_are_known_and_in_the_same_slot
        PASS [   0.147s] ( 47/119) kiana-theme theme::tests::watcher_hot_reloads_a_custom_theme_file
        PASS [   0.022s] ( 48/119) kiana-theme::scrollbar_theme falls_back_to_scrollbarThumb_when_omitted
        PASS [   0.024s] ( 49/119) kiana-theme::scrollbar_theme falls_back_to_existing_selection_and_text_colors_for_search_highlights
        PASS [   0.022s] ( 50/119) kiana-theme::scrollbar_theme falls_back_to_scrollbarTrack_when_omitted
        PASS [   0.020s] ( 51/119) kiana-theme::scrollbar_theme uses_explicitly_configured_search_highlight_colors
        PASS [   0.024s] ( 52/119) kiana-theme::scrollbar_theme uses_explicitly_configured_scrollbar_colors
        PASS [   0.019s] ( 53/119) kiana-theme::system_theme defaults_nan_saturation_and_clamps_infinity_with_or_without_a_background
        PASS [   0.018s] ( 54/119) kiana-theme::system_theme falls_back_to_palette_indices_and_faint_text_without_a_background
        PASS [   0.031s] ( 55/119) kiana-theme::system_theme is_listed_first_has_no_export_colors_and_is_generated_from_the_terminal_colors
        PASS [   0.022s] ( 56/119) kiana-theme::system_theme keeps_pastel_palette_colors_pastel_at_other_lightnesses
        PASS [   0.020s] ( 57/119) kiana-theme::system_theme keeps_reverse_selection_visible_under_no_color
        PASS [   0.075s] ( 58/119) kiana-theme::system_theme keeps_body_text_readable_wcag_4_5_1_on_the_background_and_its_panels
        PASS [   0.036s] ( 59/119) kiana-theme::system_theme matches_the_reference_implementation
        PASS [   0.019s] ( 60/119) kiana-theme::system_theme renders_faint_tokens_with_sgr_2_and_closes_it
        PASS [   0.019s] ( 61/119) kiana-theme::system_theme renders_grayscale_at_zero_saturation
        PASS [   0.174s] ( 62/119) kiana-theme::system_theme checks_each_body_surface_before_reusing_terminal_foreground_after_relaxation
        PASS [   0.020s] ( 63/119) kiana-theme::system_theme reverses_only_the_selection_and_search_backgrounds_without_terminal_background
        PASS [   0.023s] ( 64/119) kiana-theme::system_theme uses_the_terminal_foreground_and_palette_hues
        PASS [   0.023s] ( 65/119) kiana-theme::theme_command invalid_and_unreadable_theme_paths_report_diagnostics
        PASS [   0.033s] ( 66/119) kiana-theme::theme_command resolve_and_apply
        PASS [   0.029s] ( 67/119) kiana-theme::theme_controller applies_ready_color_queries_even_when_the_returned_future_is_dropped
        PASS [   0.027s] ( 68/119) kiana-theme::theme_controller applies_startup_colors_from_apply_from_settings_alone
        PASS [   0.021s] ( 69/119) kiana-theme::theme_controller applies_superseded_query_results_when_they_are_later_driven
        PASS [   0.022s] ( 70/119) kiana-theme::theme_controller callback_color_updates_request_render_immediately
        PASS [   0.030s] ( 71/119) kiana-theme::theme_controller applies_the_theme_immediately_and_lets_startup_wait_for_the_colors
        PASS [   0.195s] ( 72/119) kiana-theme::system_theme orders_foreground_roles_by_contrast_and_keeps_panels_close_to_the_background
        PASS [   0.020s] ( 73/119) kiana-theme::theme_controller disables_terminal_appearance_updates_when_disposed
        PASS [   0.027s] ( 74/119) kiana-theme::theme_controller caps_outstanding_queries_and_keeps_the_latest_after_wait_is_canceled
        PASS [   0.025s] ( 75/119) kiana-theme::theme_controller falls_back_to_palette_indices_then_applies_colors_that_arrive_after_the_timeout
        PASS [   0.024s] ( 76/119) kiana-theme::theme_controller flushes_repaints_deferred_from_host_callbacks
        PASS [   0.022s] ( 77/119) kiana-theme::theme_controller lets_an_explicit_selection_replace_the_initial_theme
        PASS [   0.024s] ( 78/119) kiana-theme::theme_controller preview_and_in_memory_instances_keep_the_controller_in_sync
        PASS [   0.024s] ( 79/119) kiana-theme::theme_controller re_renders_only_when_the_reported_colors_change
        PASS [   0.025s] ( 80/119) kiana-theme::theme_controller re_queries_the_colors_on_appearance_changes_and_lets_them_decide
        PASS [   0.028s] ( 81/119) kiana-theme::theme_controller rebind_tui_rebinds_the_scheme_listener_and_notifications
        PASS [   0.030s] ( 82/119) kiana-theme::theme_controller reports_failed_explicit_themes_with_the_fallback_message
        PASS [   0.034s] ( 83/119) kiana-theme::theme_controller reloads_theme_settings_when_no_initial_theme_was_supplied
        PASS [   0.028s] ( 84/119) kiana-theme::theme_controller scheme_changes_start_their_color_query_synchronously_on_the_next_drive
        PASS [   0.024s] ( 85/119) kiana-theme::theme_controller set_theme_setting_stores_the_setting_and_applies_it
        PASS [   0.024s] ( 86/119) kiana-theme::theme_controller skips_osc_and_waiting_when_the_host_has_no_terminal
        PASS [   0.020s] ( 87/119) kiana-theme::theme_controller startup_without_a_running_input_dispatcher_hands_queries_off_to_pump
        PASS [   0.023s] ( 88/119) kiana-theme::theme_controller theme_style_builders_compose_attributes
        PASS [   0.023s] ( 89/119) kiana-theme::theme_controller uses_the_reported_scheme_for_the_system_theme_when_the_terminal_reports_no_colors
        PASS [   0.018s] ( 90/119) kiana-theme::theme_detection classifies_the_last_field_by_palette_index_like_vim
        PASS [   0.041s] ( 91/119) kiana-theme::theme_controller uses_the_initial_theme_without_persisting_it
        PASS [   0.014s] ( 92/119) kiana-theme::theme_detection follows_the_foreground_when_text_is_readable_that_way
        PASS [   0.021s] ( 93/119) kiana-theme::theme_detection honors_no_color_dumb_term_and_basic_ansi_palette
        PASS [   0.021s] ( 94/119) kiana-theme::theme_detection parses_and_resolves_automatic_theme_settings
        PASS [   0.011s] ( 95/119) kiana-theme::theme_detection prefers_the_background_then_the_reported_scheme_then_colorfgbg_then_dark
        PASS [   0.022s] ( 96/119) kiana-theme::theme_export converts_okhsl_export_colors_to_hex_because_css_does_not_support_them
        PASS [   0.029s] ( 97/119) kiana-theme::theme_detection uses_terminal_capabilities
        PASS [   0.024s] ( 98/119) kiana-theme::theme_export resolves_recursive_vars_and_converts_256_color_export_values_to_hex
        PASS [   0.030s] ( 99/119) kiana-theme::theme_export resolves_export_variable_references_using_the_same_syntax_as_colors
        PASS [   0.023s] (100/119) kiana-theme::theme_export returns_no_export_colors_when_any_field_cannot_be_resolved
        PASS [   0.024s] (101/119) kiana-theme::theme_picker readdir_errors_surface_like_node
        PASS [   0.027s] (102/119) kiana-theme::theme_picker sorts_names_with_locale_compare
        PASS [   0.029s] (103/119) kiana-theme::theme_picker uses_custom_theme_content_names_instead_of_file_names
        PASS [   0.010s] (104/119) kiana-theme::theme_schema accepts_schema_in_themes_and_rejects_malformed_themes
        PASS [   0.028s] (105/119) kiana-theme::theme_style detects_the_appearance_unless_it_is_declared
        PASS [   0.028s] (106/119) kiana-theme::theme_style loads_okhsl_theme_values_including_through_variables
        PASS [   0.023s] (107/119) kiana-theme::theme_style loads_unvalidated_prototype_color_keys_and_array_vars
        PASS [   0.027s] (108/119) kiana-theme::theme_style loads_oklch_theme_values
        PASS [   0.021s] (109/119) kiana-theme::theme_style public_surface_helpers_are_callable
        PASS [   0.023s] (110/119) kiana-theme::theme_style rejects_unknown_tokens_and_tokens_in_the_wrong_slot
        PASS [   0.022s] (111/119) kiana-theme::theme_style renders_theme_tokens_the_same_as_the_generic_text_styler
        PASS [   0.025s] (112/119) kiana-theme::theme_style renders_empty_tokens_as_terminal_defaults_and_reports_concrete_colors_for_them
        PASS [   0.017s] (113/119) kiana-theme::theme_style try_fg_reports_missing_tokens_where_fg_falls_back
        PASS [   0.043s] (114/119) kiana-theme::theme_style reports_specific_oklch_and_okhsl_failure_reasons_like_the_reference
        PASS [   0.028s] (115/119) kiana-theme::theme_style unvalidated_theme_documents_follow_the_reference_cast_semantics
        PASS [   0.026s] (116/119) kiana-theme::theme_style wraps_chalk_styles_like_chalk_on_line_breaks_and_embedded_closes
        PASS [   1.432s] (117/119) kiana-theme theme::tests::highlight_code_without_a_valid_language_colorizes_every_line
        PASS [   0.851s] (118/119) kiana-theme::theme_watcher hot_reload_does_not_re_trigger_itself_after_a_write
        PASS [   1.508s] (119/119) kiana-theme::theme_detection highlights_recognized_syntax_and_falls_back_at_each_input_limit
────────────
     Summary [   2.253s] 119 tests run: 119 passed, 0 skipped
```

</details>

### `python3 scripts/check_architecture.py --check-ratchet --check-serde`

退出码 0。

```text
[PASS] ratchet (scanned_files=1956, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1956)
Architecture checks: PASS (2/2)
```
