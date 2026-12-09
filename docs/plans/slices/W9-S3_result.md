# W9-S3 实施与验收结果

实施日期为 2026-12-02。生产改动集中在 `crates/kiana-tui`。依赖清单和锁文件沿用磁盘原件，Git 仅用于只读核对。

## Clippy 修复

- `components/editor/paste_store.rs` 的三处 `chunks_exact` 改用 `as_chunks`。SHA-256 原文与填充仍分成 64 字节块，各字仍按 4 字节大端读取。用 Python `hashlib.sha256` 的前 16 个十六进制字符对照验证了 16 组输入，覆盖空输入、填充边界、整块边界和 UTF-8。
- `tui/interface.rs` 用私有 `TuiChildren` 和 `PendingTuiUpdate` 别名简化 `Tui::with_children` 与 `ExtensionTui` 的队列类型。两个别名分别保留各自原有的底层类型。
- `terminal.rs` 用私有 `StdinChunk` 别名描述带到达时间戳的字节块，并拆出发送前的局部变量。发送顺序和错误处理沿用原逻辑。仓库棘轮测得 2,072 个生产行、64 行的最长函数、304 个内联测试行，三项均符合基线。

## 模块拆分与兼容性

原 `src/tui.rs` 共 4,736 行，已由 `src/tui/mod.rs` 和职责模块接替。对照拆分前的磁盘快照，`kiana_tui::tui` 下 66 个顶层公开或 `pub(crate)` 名称、112 个显式公开或 `pub(crate)` 函数及方法签名逐项一致。Crate 根级重导出继续由原 `index.rs` 提供。

对照原逻辑复核了 diff 所涉及的渲染与事件路径。Overlay 合成把单项双遍布局与渲染提为私有函数，保留了排序、裁剪、合成及命中几何更新的次序。键盘输入把最终焦点投递提为私有函数，保留了配色、监听器、单元格尺寸、调试键、焦点修复和立即渲染请求的原有顺序。主屏和备用屏的差量渲染器继续调用原有 `TuiBase` 入口。

原工作区已有的扩展渲染器共享访问、更新队列、组件类型身份、overlay 可见性回调约束，以及终端输入 drain、取消和 UTF-8 分块处理均来自拆分前的磁盘版本。词法比较覆盖了原 `tui.rs` 的 1,051 项注释，其中一处标题改为“本模块”，十处文档内链补齐模块路径。原内联测试移至 `tui/tests.rs`，去掉外层缩进并补一条导入之后，测试内容逐字节一致。

| 文件 | 职责 | 文件行数 | 最长生产函数 |
| --- | --- | ---: | ---: |
| `mod.rs` | 模块门面、公开重导出、共享状态和构造 | 519 | 68 |
| `color_query.rs` | 终端配色查询、超时和明暗上报 | 303 | 59 |
| `component.rs` | 组件与容器协议实现 | 322 | 48 |
| `focus_tree.rs` | 组件挂载、身份与焦点路径 | 522 | 45 |
| `input.rs` | 键盘输入队列、监听器与焦点投递 | 354 | 82 |
| `interface.rs` | TUI 协议与扩展渲染器访问 | 211 | 14 |
| `lifecycle.rs` | 启动、停止、退出恢复和光标设置 | 168 | 24 |
| `mouse.rs` | 鼠标事件、分发记录和焦点 | 315 | 47 |
| `overlay.rs` | Overlay 选项、句柄与宿主入口 | 430 | 53 |
| `overlay_focus.rs` | Overlay 焦点恢复状态机 | 409 | 89 |
| `overlay_layout.rs` | Overlay 几何与布局解析 | 187 | 75 |
| `overlay_stack.rs` | Overlay 栈与可见性 | 198 | 23 |
| `render.rs` | Overlay 合成、视口命中与光标处理 | 397 | 86 |
| `render_schedule.rs` | 渲染请求、计时器和节流 | 134 | 16 |
| `tests.rs` | 迁出的原有单元测试 | 406 | — |

文件大小按物理行数统计，最长函数采用仓库架构脚本的计算方式。14 个生产文件均符合 600 行上限，最长生产函数为 89 行，符合 120 行上限。

## 指定验收

使用任务书指定的环境。执行时的 Rust 与 Cargo 版本均为 1.99.1，cargo-nextest 为 0.9.151。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-tui -- --check` | 0 | 格式检查通过，命令无输出 |
| `cargo check -p kiana-tui --all-targets` | 0 | 全部 crate 目标编译检查通过 |
| `cargo clippy -p kiana-tui --lib --no-deps -- -D warnings` | 0 | 零告警 |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-tui --no-deps` | 0 | 文档生成通过，零告警 |
| `cargo nextest run -p kiana-tui --test-threads 4` | 0 | 1,439 项通过，6 项跳过，0 项失败 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 全仓棘轮和序列化检查 2/2 通过 |

首轮全仓架构扫描曾报告 `kiana-env` 三处超出既有棘轮基线。最终在共享工作树复跑时，全仓扫描通过。本切片的源码修改范围为 `kiana-tui`。

### 最终验收的实际输出

`cargo fmt -p kiana-tui -- --check` 的标准输出与标准错误均为空。

<details>
<summary><code>cargo check -p kiana-tui --all-targets</code></summary>

```text
    Blocking waiting for file lock on build directory
    Checking kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 54.25s
```

</details>

<details>
<summary><code>cargo clippy -p kiana-tui --lib --no-deps -- -D warnings</code></summary>

```text
    Blocking waiting for file lock on build directory
    Checking kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 30.55s
```

</details>

<details>
<summary><code>RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-tui --no-deps</code></summary>

```text
    Blocking waiting for file lock on build directory
 Documenting kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 8.72s
   Generated /data/cargo-target/doc/kiana_tui/index.html
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-tui --test-threads 4</code></summary>

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
    Finished `test` profile [unoptimized] target(s) in 28.33s
────────────
 Nextest run ID 2ef8bcb3-b8df-4e1b-8a21-444957988c7d with nextest profile: default
    Starting 1439 tests across 63 binaries (6 tests skipped)
        PASS [   0.012s] (   1/1439) kiana-tui autocomplete::tests::escape_regex_escapes_js_metacharacters
        PASS [   0.012s] (   2/1439) kiana-tui autocomplete::tests::empty_home_expands_tilde_like_node
        PASS [   0.013s] (   3/1439) kiana-tui autocomplete::tests::build_fd_path_query_matches_ts
        PASS [   0.013s] (   4/1439) kiana-tui autocomplete::tests::chinese_locale_reorders_cjk_before_latin
        PASS [   0.013s] (   5/1439) kiana-tui autocomplete::tests::fd_args_match_ts_order
        PASS [   0.013s] (   6/1439) kiana-tui autocomplete::tests::grandfathered_locale_aliases_match_node
        PASS [   0.013s] (   7/1439) kiana-tui autocomplete::tests::japanese_and_root_locales_sort_kana_differently
        PASS [   0.016s] (   8/1439) kiana-tui autocomplete::tests::homedir_matches_node_os_homedir
        PASS [   0.013s] (   9/1439) kiana-tui autocomplete::tests::locale_compare_matches_icu_expectations
        PASS [   0.013s] (  10/1439) kiana-tui autocomplete::tests::locale_is_node_valid_matches_node
        PASS [   0.013s] (  11/1439) kiana-tui autocomplete::tests::modifiers_do_not_change_collation
        PASS [   0.012s] (  12/1439) kiana-tui autocomplete::tests::normalize_locale_matches_node
        PASS [   0.011s] (  13/1439) kiana-tui autocomplete::tests::parse_fd_stdout_filters_git_and_marks_directories
        PASS [   0.012s] (  14/1439) kiana-tui autocomplete::tests::posix_dirname_basename_normalize_match_node
        PASS [   0.011s] (  15/1439) kiana-tui autocomplete::tests::posix_join_matches_node
        PASS [   0.014s] (  16/1439) kiana-tui autocomplete::tests::resolve_process_locale_env_priority_matches_node
        PASS [   0.012s] (  17/1439) kiana-tui autocomplete::tests::strip_leading_wrappers_keeps_closed_pairs
        PASS [   0.013s] (  18/1439) kiana-tui autocomplete::tests::sh_locale_uses_sr_latn_collation
        PASS [   0.014s] (  19/1439) kiana-tui autocomplete::tests::script_qualified_locales_fall_back_to_language_data_like_node
        PASS [   0.014s] (  20/1439) kiana-tui autocomplete::tests::thai_locale_ignores_punctuation_variants_like_node
        PASS [   0.010s] (  21/1439) kiana-tui autocomplete::tests::token_start_matches_checks_last_character
        PASS [   0.010s] (  22/1439) kiana-tui autocomplete::tests::utf16_slice_follows_js_semantics
        PASS [   0.010s] (  23/1439) kiana-tui autocomplete::tests::walk_directory_returns_empty_when_already_cancelled
        PASS [   0.014s] (  24/1439) kiana-tui autocomplete::tests::walk_directory_returns_empty_when_fd_is_missing
        PASS [   0.013s] (  25/1439) kiana-tui components::box_component::tests::stale_mouse_layout_entries_are_skipped_not_repaired_with_live_children
        PASS [   0.014s] (  26/1439) kiana-tui colors::tests::constructors_tag_their_kind
        PASS [   0.013s] (  27/1439) kiana-tui components::cancellable_loader::tests::aborts_on_the_cancel_keybinding
        PASS [   0.013s] (  28/1439) kiana-tui components::cancellable_loader::tests::ignores_other_keys
        PASS [   0.011s] (  29/1439) kiana-tui components::cancellable_loader::tests::renders_through_the_underlying_loader
        PASS [   0.012s] (  30/1439) kiana-tui components::editor::tests::autocomplete_pattern_matches_ts_golden_table
        PASS [   0.010s] (  31/1439) kiana-tui components::image::tests::caps_image_component_height_to_a_square_pixel_box_by_default
        PASS [   0.015s] (  32/1439) kiana-tui components::editor::tests::renumber_paste_markers_appends_undefined_suffix_like_ts
        PASS [   0.011s] (  33/1439) kiana-tui components::image::tests::converts_each_image_once
        PASS [   0.011s] (  34/1439) kiana-tui components::image::tests::does_not_convert_png_data_or_iterm2_output
        PASS [   0.010s] (  35/1439) kiana-tui components::image::tests::keeps_iterm2_ceiling_based_reserved_lines_and_cursor_offset
        PASS [   0.011s] (  36/1439) kiana-tui components::image::tests::keeps_height_limited_kitty_columns_reservations_and_crop_metadata_consistent
        PASS [   0.012s] (  37/1439) kiana-tui components::image::tests::places_image_sequence_on_first_line_with_empty_padding_rows
        PASS [   0.012s] (  38/1439) kiana-tui components::image::tests::renders_a_text_fallback_until_a_working_transcoder_is_registered
        PASS [   0.013s] (  39/1439) kiana-tui components::image::tests::keeps_kitty_placement_reserved_lines_and_cropping_metadata_consistent
        PASS [   0.055s] (  40/1439) kiana-tui components::editor::tests::autocomplete_pattern_matches_ts_engine_differential
        PASS [   0.011s] (  41/1439) kiana-tui components::image::tests::renders_the_text_fallback_when_the_transcoder_returns_empty_data
        PASS [   0.012s] (  42/1439) kiana-tui components::image::tests::renders_the_text_fallback_for_empty_image_data
        PASS [   0.014s] (  43/1439) kiana-tui components::image::tests::sends_converted_png_data_sized_from_the_png
        PASS [   0.011s] (  44/1439) kiana-tui components::image::tests::truncates_long_image_fallback_lines_to_render_width
        PASS [   0.010s] (  45/1439) kiana-tui components::loader::tests::hides_the_indicator_when_frames_are_empty
        PASS [   0.012s] (  46/1439) kiana-tui components::loader::tests::a_single_frame_does_not_schedule_a_timer
        PASS [   0.011s] (  47/1439) kiana-tui components::loader::tests::prepends_a_blank_line_and_renders_the_default_message
        PASS [   0.011s] (  48/1439) kiana-tui components::loader::tests::renders_custom_frames_verbatim_without_colorizing
        PASS [   0.011s] (  49/1439) kiana-tui components::loader::tests::tick_reports_when_the_frame_has_advanced
        PASS [   0.012s] (  50/1439) kiana-tui components::loader::tests::timer_ticks_request_a_render_and_rearm
        PASS [   0.015s] (  51/1439) kiana-tui components::loader::tests::updates_the_message_and_notifies_request_render
        PASS [   0.014s] (  52/1439) kiana-tui components::stack::tests::entries_share_component_with_container_children
        PASS [   0.013s] (  53/1439) kiana-tui components::stack::tests::normalize_size_matches_ts
        PASS [   0.012s] (  54/1439) kiana-tui components::stack::tests::remove_child_at_removes_entry
        PASS [   0.012s] (  55/1439) kiana-tui components::stack::tests::visible_stack_entries_filters
        PASS [   0.012s] (  56/1439) kiana-tui flash::tests::flash_container_does_not_handle_input
        PASS [   0.011s] (  57/1439) kiana-tui keybindings::tests::binds_ctrl_j_as_a_default_newline_alias
        PASS [   0.014s] (  58/1439) kiana-tui keybindings::tests::binds_modified_and_unmodified_editor_viewport_navigation
        PASS [   0.012s] (  59/1439) kiana-tui keybindings::tests::binds_unmodified_terminal_viewport_shortcuts_to_alternate_screen_navigation
        PASS [   0.011s] (  60/1439) kiana-tui keybindings::tests::default_table_matches_the_interface_id_set
        PASS [   0.012s] (  61/1439) kiana-tui keybindings::tests::does_not_evict_cursor_bindings_when_another_action_reuses_the_same_key
        PASS [   0.010s] (  62/1439) kiana-tui keybindings::tests::does_not_evict_selector_confirm_when_input_submit_is_rebound
        PASS [   0.010s] (  63/1439) kiana-tui keybindings::tests::ignores_unknown_ids_and_unbinds_with_an_explicit_empty_list
        PASS [   0.011s] (  64/1439) kiana-tui keybindings::tests::resolves_single_keys_to_single_values_in_definition_order
        PASS [   0.013s] (  65/1439) kiana-tui keybindings::tests::leaves_dedicated_prompt_history_navigation_unbound_by_default
        PASS [   0.010s] (  66/1439) kiana-tui keys::tests::decodes_kitty_keypad_functional_keys_to_printable_characters
        PASS [   0.011s] (  67/1439) kiana-tui keybindings::tests::still_reports_direct_user_binding_conflicts_without_evicting_defaults
        PASS [   0.010s] (  68/1439) kiana-tui keys::tests::does_not_match_wrong_key_or_modifiers_even_with_base_layout
        PASS [   0.011s] (  69/1439) kiana-tui keys::tests::decodes_printable_xterm_modify_other_keys_sequences
        PASS [   0.010s] (  70/1439) kiana-tui keys::tests::handles_full_format_with_shifted_base_and_event
        PASS [   0.011s] (  71/1439) kiana-tui keys::tests::handles_event_type_in_format
        PASS [   0.010s] (  72/1439) kiana-tui keys::tests::is_key_release_and_repeat_ignore_bracketed_paste
        PASS [   0.010s] (  73/1439) kiana-tui keys::tests::handles_shifted_key_in_format
        PASS [   0.010s] (  74/1439) kiana-tui keys::tests::matches_arrows_ss3_and_modifier_variants
        PASS [   0.012s] (  75/1439) kiana-tui keys::tests::matches_ctrl_alt_letter_via_csi_u_and_modify_other_keys_when_kitty_inactive
        PASS [   0.011s] (  76/1439) kiana-tui keys::tests::matches_ctrl_c_with_cyrillic_base_layout_key
        PASS [   0.013s] (  77/1439) kiana-tui keys::tests::matches_ctrl_d_and_ctrl_z_with_cyrillic_base_layout_key
        PASS [   0.012s] (  78/1439) kiana-tui keys::tests::matches_ctrl_shift_p_with_base_layout_key
        PASS [   0.013s] (  79/1439) kiana-tui keys::tests::matches_digit_bindings_via_kitty_csi_u
        PASS [   0.012s] (  80/1439) kiana-tui keys::tests::matches_direct_codepoint_when_no_base_layout_key
        PASS [   0.011s] (  81/1439) kiana-tui keys::tests::matches_escape_key
        PASS [   0.011s] (  82/1439) kiana-tui keys::tests::matches_legacy_ctrl_alt_symbol
        PASS [   0.011s] (  83/1439) kiana-tui keys::tests::matches_legacy_ctrl_letters
        PASS [   0.012s] (  84/1439) kiana-tui keys::tests::matches_legacy_ctrl_symbol
        PASS [   0.013s] (  85/1439) kiana-tui keys::tests::matches_legacy_function_keys_clear_and_alt_arrows
        PASS [   0.011s] (  86/1439) kiana-tui keys::tests::matches_legacy_linefeed_as_enter_and_as_shift_enter_with_kitty
        PASS [   0.010s] (  87/1439) kiana-tui keys::tests::matches_rxvt_modifier_sequences
        PASS [   0.014s] (  88/1439) kiana-tui keys::tests::matches_shifted_symbols_by_their_produced_character
        PASS [   0.013s] (  89/1439) kiana-tui keys::tests::matches_super_modified_kitty_bindings_including_combined_modifiers
        PASS [   0.265s] (  90/1439) kiana-tui components::loader::tests::render_shows_the_frame_for_the_current_time
        PASS [   0.015s] (  91/1439) kiana-tui keys::tests::matches_xterm_ctrl_modified_viewport_navigation
        PASS [   0.017s] (  92/1439) kiana-tui keys::tests::matches_xterm_modify_other_keys_backspace_variants
        PASS [   0.013s] (  93/1439) kiana-tui keys::tests::matches_xterm_modify_other_keys_ctrl_letters
        PASS [   0.012s] (  94/1439) kiana-tui keys::tests::matches_xterm_modify_other_keys_enter_variants
        PASS [   0.012s] (  95/1439) kiana-tui keys::tests::matches_xterm_modify_other_keys_escape_and_space
        PASS [   0.010s] (  96/1439) kiana-tui keys::tests::matches_xterm_modify_other_keys_symbol_and_digit_combos
        PASS [   0.013s] (  97/1439) kiana-tui keys::tests::matches_xterm_modify_other_keys_shifted_uppercase_letters
        PASS [   0.010s] (  98/1439) kiana-tui keys::tests::matches_xterm_modify_other_keys_tab_variants
        PASS [   0.011s] (  99/1439) kiana-tui keys::tests::normalizes_kitty_keypad_functional_keys
        PASS [   0.011s] ( 100/1439) kiana-tui keys::tests::parse_key_handles_legacy_sequences
        PASS [   0.010s] ( 101/1439) kiana-tui keys::tests::parse_key_prefers_latin_codepoint_and_rejects_unsupported_modifiers
        PASS [   0.013s] ( 102/1439) kiana-tui keys::tests::parses_ctrl_space
        PASS [   0.010s] ( 103/1439) kiana-tui keys::tests::parses_legacy_alt_prefixed_sequences_when_kitty_inactive
        PASS [   0.013s] ( 104/1439) kiana-tui keys::tests::prefers_codepoint_for_latin_letters_even_when_base_layout_differs
        PASS [   0.011s] ( 105/1439) kiana-tui keys::tests::treats_raw_0x08_as_plain_backspace_outside_windows_terminal
        PASS [   0.012s] ( 106/1439) kiana-tui keys::tests::prefers_codepoint_for_symbol_keys_even_when_base_layout_differs
        PASS [   0.012s] ( 107/1439) kiana-tui latex::symbol_table_tests::pi_uses_the_typescript_symbol_name
        PASS [   0.013s] ( 108/1439) kiana-tui layout::tests::always_scrollbar_reserves_one_column
        PASS [   0.017s] ( 109/1439) kiana-tui layout::tests::allocates_vertical_grow_space_deterministically
        PASS [   0.016s] ( 110/1439) kiana-tui layout::tests::composes_horizontal_children_at_allocated_widths
        PASS [   0.014s] ( 111/1439) kiana-tui layout::tests::crops_kitty_images_at_a_scroll_view_lower_boundary
        PASS [   0.015s] ( 112/1439) kiana-tui layout::tests::does_not_paint_zero_width_horizontal_children
        PASS [   0.014s] ( 113/1439) kiana-tui layout::tests::does_not_render_scroll_content_twice_during_stack_measurement
        PASS [   0.013s] ( 114/1439) kiana-tui layout::tests::hit_testing_returns_deepest_first
        PASS [   0.011s] ( 115/1439) kiana-tui layout::tests::omits_gaps_around_invisible_entries
        PASS [   0.014s] ( 116/1439) kiana-tui layout::tests::measures_nested_scroll_content_from_constrained_child_geometry
        PASS [   0.019s] ( 117/1439) kiana-tui layout::tests::includes_nested_minimum_sizes_in_intrinsic_measurement
        PASS [   0.025s] ( 118/1439) kiana-tui layout::tests::rebuilds_geometry_after_content_changes
        PASS [   0.025s] ( 119/1439) kiana-tui layout::tests::paints_only_clipped_rows_from_content
        PASS [   0.028s] ( 120/1439) kiana-tui layout::tests::preserves_only_the_underlying_background_beneath_overlay_scrollbar_glyphs
        PASS [   0.009s] ( 121/1439) kiana-tui layout::tests::strips_osc133_zone_prefixes
        PASS [   0.012s] ( 122/1439) kiana-tui layout::tests::shrinks_entries_to_their_minimum_sizes
        PASS [   0.012s] ( 123/1439) kiana-tui layout::tests::scrollbar_geometry_matches_thumb_formula
        PASS [   0.010s] ( 124/1439) kiana-tui layout_node::tests::entries_are_shared
        PASS [   0.010s] ( 125/1439) kiana-tui layout::tests::updates_reserved_scrollbar_layout_at_runtime
        PASS [   0.011s] ( 126/1439) kiana-tui layout::tests::updates_scroll_layout_and_respects_viewport_height
        PASS [   0.010s] ( 127/1439) kiana-tui layout_node::tests::get_layout_node_defaults_to_none
        PASS [   0.010s] ( 128/1439) kiana-tui main_screen::tests::bounded_writer_flushes_full_chunks_and_reports_length
        PASS [   0.012s] ( 129/1439) kiana-tui layout_node::tests::layout_node_type_names_match_ts
        PASS [   0.009s] ( 130/1439) kiana-tui main_screen::tests::iso_timestamp_matches_javascript_format
        PASS [   0.011s] ( 131/1439) kiana-tui main_screen::tests::kitty_header_parsing_matches_js_number_semantics
        PASS [   0.011s] ( 132/1439) kiana-tui main_screen::tests::kitty_header_uses_js_split_limit_semantics
        PASS [   0.010s] ( 133/1439) kiana-tui main_screen::tests::node_path_join_matches_node_posix
        PASS [   0.010s] ( 134/1439) kiana-tui main_screen::tests::os_tmpdir_falls_back_in_node_order
        PASS [   0.011s] ( 135/1439) kiana-tui main_screen::tests::snapshot_round_trips_and_nulls_image_lines
        PASS [   0.010s] ( 136/1439) kiana-tui stdin::tests::utf16_slice_matches_js_semantics
        PASS [   0.013s] ( 137/1439) kiana-tui stdin::tests::complete_sequence_checks
        PASS [   0.017s] ( 138/1439) kiana-tui terminal::drain_and_decoder_tests::cancelling_an_unpolled_drain_releases_the_input_channel
        PASS [   0.011s] ( 139/1439) kiana-tui terminal::drain_and_decoder_tests::stop_keeps_pending_utf8_bytes
        PASS [   0.512s] ( 140/1439) kiana-tui components::loader::tests::set_indicator_restarts_the_animation_at_frame_zero
        PASS [   0.017s] ( 141/1439) kiana-tui terminal::paused_reader_tests::stdin_eof_is_reported_when_the_stream_closes
        PASS [   0.013s] ( 142/1439) kiana-tui terminal::stdin_stream_tests::start_discards_a_pending_partial_utf8_sequence
        PASS [   0.011s] ( 143/1439) kiana-tui terminal::stdin_stream_tests::stop_pauses_and_start_resumes_stdin
        PASS [   0.010s] ( 144/1439) kiana-tui terminal::tests::env_dimension_matches_js_truthiness
        PASS [   0.142s] ( 145/1439) kiana-tui main_screen::tests::bounded_writer_never_splits_surrogate_pairs
        PASS [   0.009s] ( 146/1439) kiana-tui terminal::tests::terminal_notification_strips_control_characters
        PASS [   0.009s] ( 147/1439) kiana-tui terminal::tests::utc_time_parts_matches_known_values
        PASS [   0.009s] ( 148/1439) kiana-tui terminal::tests::terminal_notification_uses_osc9_with_title_and_body
        PASS [   0.009s] ( 149/1439) kiana-tui terminal_colors::tests::color_mode_matches_ts_spelling
        PASS [   0.009s] ( 150/1439) kiana-tui terminal_colors::tests::color_serializes_with_kind_tag
        PASS [   0.009s] ( 151/1439) kiana-tui text::word_dict::tests::lao_khmer_burmese_cut_points_match_icu78
        PASS [   0.013s] ( 152/1439) kiana-tui text::word_dict::tests::cjk_cut_points_match_icu78
        PASS [   0.010s] ( 153/1439) kiana-tui text::word_dict::tests::thai_cut_points_match_icu78
        PASS [   0.013s] ( 154/1439) kiana-tui tui::tests::container_mouse_focus_goes_to_the_hit_child_not_the_container
        PASS [   0.013s] ( 155/1439) kiana-tui tui::tests::container_stacks_children_and_routes_mouse_by_height
        PASS [   0.013s] ( 156/1439) kiana-tui tui::tests::focus_reaches_components_inside_the_layout_root_through_wrappers
        PASS [   0.014s] ( 157/1439) kiana-tui tui::tests::overlay_percent_position_divides_before_multiplying_like_js
        PASS [   0.071s] ( 158/1439) kiana-tui tui::tests::color_query_timeout_counts_from_the_call_not_from_the_await
        PASS [   0.012s] ( 159/1439) kiana-tui tui::tests::render_and_input_entries_flush_focus_flags_from_overlay_handles
        PASS [   0.010s] ( 160/1439) kiana-tui tui::tests::size_value_percent_floors
        PASS [   0.212s] ( 161/1439) kiana-tui terminal::drain_and_decoder_tests::drain_input_uses_data_arrival_times
        PASS [   0.012s] ( 162/1439) kiana-tui tui::tests::zero_sized_component_types_have_distinct_keys
        PASS [   0.015s] ( 163/1439) kiana-tui::autocomplete applies_quoted_at_completion_without_duplicating_closing_quote
        PASS [   0.010s] ( 164/1439) kiana-tui::autocomplete applies_quoted_completion_without_duplicating_closing_quote
        PASS [   0.009s] ( 165/1439) kiana-tui::autocomplete apply_completion_of_slash_prefix_without_leading_space_falls_through
        PASS [   0.010s] ( 166/1439) kiana-tui::autocomplete apply_completion_preserves_character_split_inside_surrogate_pair
        PASS [   0.010s] ( 167/1439) kiana-tui::autocomplete apply_completion_quote_handling_matches_ts
        PASS [   0.225s] ( 168/1439) kiana-tui terminal::paused_reader_tests::paused_stdin_reader_leaves_input_for_the_foreground_process
        PASS [   0.012s] ( 169/1439) kiana-tui::autocomplete argument_completion_receives_text_after_the_first_space
        PASS [   0.009s] ( 170/1439) kiana-tui::autocomplete argument_hint_only_becomes_description_when_there_is_no_description
        PASS [   0.013s] ( 171/1439) kiana-tui::autocomplete completes_quoted_cjk_attachments_after_prose_without_losing_path_segments_or_quotes
        PASS [   0.013s] ( 172/1439) kiana-tui::autocomplete completes_paths_after_opening_wrappers_like_brackets_and_backticks
        PASS [   0.017s] ( 173/1439) kiana-tui::autocomplete completes_chinese_path_prefixes_after_whitespace_or_cjk_punctuation_on_tab
        PASS [   0.073s] ( 174/1439) kiana-tui tui::tests::timed_out_color_query_keeps_its_deadline_snapshot_after_da1_removes_it
        PASS [   0.012s] ( 175/1439) kiana-tui::autocomplete completes_quoted_paths_after_opening_wrappers
        PASS [   0.013s] ( 176/1439) kiana-tui::autocomplete continues_autocomplete_inside_quoted_at_paths
        PASS [   0.012s] ( 177/1439) kiana-tui::autocomplete continues_completion_inside_quoted_paths
        PASS [   0.014s] ( 178/1439) kiana-tui::autocomplete does_not_interpret_email_addresses_or_at_after_ascii_or_cjk_letters
        PASS [   0.010s] ( 179/1439) kiana-tui::autocomplete does_not_trigger_for_slash_commands
        PASS [   0.009s] ( 180/1439) kiana-tui::autocomplete empty_argument_hint_and_description_are_both_absent
        PASS [   0.009s] ( 181/1439) kiana-tui::autocomplete extracts_slash_a_from_slash_a_when_forced
        PASS [   0.010s] ( 182/1439) kiana-tui::autocomplete file_completion_order_follows_locale_collation
        PASS [   0.011s] ( 183/1439) kiana-tui::autocomplete extracts_slash_from_hey_slash_when_forced
        PASS [   0.013s] ( 184/1439) kiana-tui::autocomplete follows_symlinked_directories_for_fuzzy_at_search
        PASS [   0.013s] ( 185/1439) kiana-tui::autocomplete filters_are_case_insensitive
        PASS [   0.009s] ( 186/1439) kiana-tui::autocomplete force_skips_the_slash_command_branch
        PASS [   0.010s] ( 187/1439) kiana-tui::autocomplete handles_an_empty_prefix_after_whitespace_or_cjk_punctuation_consistently
        PASS [   0.011s] ( 188/1439) kiana-tui::autocomplete includes_hidden_paths_but_excludes_git
        PASS [   0.011s] ( 189/1439) kiana-tui::autocomplete includes_scoped_direct_children_when_recursive_at_matches_are_flooded
        PASS [   0.009s] ( 190/1439) kiana-tui::autocomplete keeps_quoted_directories_before_files
        PASS [   0.013s] ( 191/1439) kiana-tui::autocomplete invalid_process_locale_yields_no_file_suggestions
        PASS [   0.009s] ( 192/1439) kiana-tui::autocomplete keeps_wrappers_that_are_closed_inside_the_path
        PASS [   0.011s] ( 193/1439) kiana-tui::autocomplete locale_env_priority_matches_node
        PASS [   0.011s] ( 194/1439) kiana-tui::autocomplete matches_deeply_nested_paths
        PASS [   0.014s] ( 195/1439) kiana-tui::autocomplete matches_file_with_extension_in_query
        PASS [   0.016s] ( 196/1439) kiana-tui::autocomplete matches_directory_in_middle_of_path_with_full_path
        PASS [   0.012s] ( 197/1439) kiana-tui::autocomplete matches_regex_metacharacters_in_queries_literally
        PASS [   0.011s] ( 198/1439) kiana-tui::autocomplete preserves_cjk_characters_and_embedded_at_in_attachment_paths
        PASS [   0.010s] ( 199/1439) kiana-tui::autocomplete preserves_cjk_characters_in_unprefixed_tab_completions
        PASS [   0.011s] ( 200/1439) kiana-tui::autocomplete preserves_dot_slash_prefix_when_completing_paths
        PASS [   0.011s] ( 201/1439) kiana-tui::autocomplete preserves_dot_slash_prefix_for_directory_completions
        PASS [   0.018s] ( 202/1439) kiana-tui::autocomplete quotes_paths_containing_whitespace_or_cjk_punctuation_for_at_suggestions
        PASS [   0.015s] ( 203/1439) kiana-tui::autocomplete ranks_shallower_same_score_at_matches_before_deeper_matches
        PASS [   0.015s] ( 204/1439) kiana-tui::autocomplete ranks_directories_before_files
        PASS [   0.017s] ( 205/1439) kiana-tui::autocomplete quotes_paths_containing_whitespace_or_cjk_punctuation_for_direct_completion
        PASS [   0.016s] ( 206/1439) kiana-tui::autocomplete recognizes_at_after_cjk_punctuation_without_consuming_preceding_text
        PASS [   0.016s] ( 207/1439) kiana-tui::autocomplete recognizes_at_after_opening_wrappers_like_paren_and_backticks
        PASS [   0.015s] ( 208/1439) kiana-tui::autocomplete returns_nested_file_paths
        PASS [   0.019s] ( 209/1439) kiana-tui::autocomplete returns_all_files_and_folders_for_empty_at_query
        PASS [   0.015s] ( 210/1439) kiana-tui::autocomplete returns_symlinked_directories_when_matching_their_name
        PASS [   0.012s] ( 211/1439) kiana-tui::autocomplete returns_the_same_at_suggestions_when_the_cwd_path_contains_the_query
        PASS [   0.012s] ( 212/1439) kiana-tui::autocomplete returns_symlinked_files_without_requiring_type_l
        PASS [   0.009s] ( 213/1439) kiana-tui::autocomplete should_trigger_file_completion_matches_ts
        PASS [   0.013s] ( 214/1439) kiana-tui::autocomplete scopes_fuzzy_search_to_relative_directories_and_searches_recursively
        PASS [   0.012s] ( 215/1439) kiana-tui::autocomplete slash_command_argument_without_completions_returns_null
        PASS [   0.010s] ( 216/1439) kiana-tui::autocomplete slash_command_matching_is_case_insensitive
        PASS [   0.010s] ( 217/1439) kiana-tui::autocomplete slash_command_suggestions_match_ts_shape
        PASS [   0.010s] ( 218/1439) kiana-tui::autocomplete triggers_for_absolute_paths_after_slash_command_argument
        PASS [   0.020s] ( 219/1439) kiana-tui::autocomplete treats_unquoted_separators_as_boundaries_even_when_a_matching_literal_path_exists
        PASS [   0.013s] ( 220/1439) kiana-tui::autocomplete_skill_slash completes_command_arguments_after_leading_whitespace
        PASS [   0.013s] ( 221/1439) kiana-tui::autocomplete_skill_slash completes_commands_after_leading_whitespace_and_preserves_it
        PASS [   0.011s] ( 222/1439) kiana-tui::autocomplete_skill_slash keeps_explicit_skill_queries_working
        PASS [   0.078s] ( 223/1439) kiana-tui::autocomplete scoped_fuzzy_query_survives_astral_directory_names
        PASS [   0.013s] ( 224/1439) kiana-tui::autocomplete_skill_slash keeps_fuzzy_skill_prefix_shorthand_working
        PASS [   0.010s] ( 225/1439) kiana-tui::autocomplete_skill_slash lists_skills_while_typing_the_skill_prefix
        PASS [   0.009s] ( 226/1439) kiana-tui::autocomplete_skill_slash ranks_skill_research_idea_first_for_query_idea
        PASS [   0.017s] ( 227/1439) kiana-tui::autocomplete_skill_slash keeps_ordinary_slash_commands_matching
        PASS [   0.009s] ( 228/1439) kiana-tui::bug_regression_isimageline_startswith_bug detects_image_sequences_in_read_tool_output
        PASS [   0.012s] ( 229/1439) kiana-tui::bug_regression_isimageline_startswith_bug detects_kitty_sequences_from_image_component
        PASS [   0.012s] ( 230/1439) kiana-tui::bug_regression_isimageline_startswith_bug does_not_crash_on_very_long_lines_with_image_sequences
        PASS [   0.011s] ( 231/1439) kiana-tui::bug_regression_isimageline_startswith_bug does_not_detect_images_in_lines_with_file_paths
        PASS [   0.010s] ( 232/1439) kiana-tui::bug_regression_isimageline_startswith_bug does_not_detect_images_in_regular_long_text
        PASS [   0.013s] ( 233/1439) kiana-tui::bug_regression_isimageline_startswith_bug handles_ansi_codes_before_image_sequences
        PASS [   0.012s] ( 234/1439) kiana-tui::bug_regression_isimageline_startswith_bug handles_lines_exactly_matching_crash_log_dimensions
        PASS [   0.011s] ( 235/1439) kiana-tui::bug_regression_isimageline_startswith_bug new_implementation_detects_iterm2_sequences_in_any_position
        PASS [   0.011s] ( 236/1439) kiana-tui::bug_regression_isimageline_startswith_bug new_implementation_detects_kitty_sequences_in_any_position
        PASS [   0.009s] ( 237/1439) kiana-tui::bug_regression_isimageline_startswith_bug new_implementation_returns_true_correctly
        PASS [   0.014s] ( 238/1439) kiana-tui::bug_regression_isimageline_startswith_bug old_implementation_would_return_false_causing_crash
        PASS [   0.011s] ( 239/1439) kiana-tui::cell_size_input forwards_bare_escape_even_when_a_cell_size_query_was_sent_at_startup
        PASS [   0.012s] ( 240/1439) kiana-tui::cell_size_input consumes_cell_size_responses_and_still_forwards_later_user_input
        PASS [   0.009s] ( 241/1439) kiana-tui::colors gamut_maps_oklch_to_srgb_including_the_lightness_limits
        PASS [   0.012s] ( 242/1439) kiana-tui::colors rounds_fractional_channels_instead_of_truncating
        PASS [   0.016s] ( 243/1439) kiana-tui::colors parses_okhsl_colors_and_round_trips_them
        PASS [   0.018s] ( 244/1439) kiana-tui::colors parses_hex_and_oklch_colors_and_rejects_everything_else
        PASS [   0.011s] ( 245/1439) kiana-tui::editor accessors_return_lines_as_a_defensive_copy
        PASS [   0.014s] ( 246/1439) kiana-tui::colors styles_text_and_closes_sequences_in_reverse_order
        PASS [   0.016s] ( 247/1439) kiana-tui::editor accessors_return_cursor_position
        PASS [   0.012s] ( 248/1439) kiana-tui::editor autocomplete_aborts_active_at_autocomplete_when_typing_continues
        PASS [   0.012s] ( 249/1439) kiana-tui::editor autocomplete_auto_applies_single_force_file_suggestion_without_showing_menu
        PASS [   0.183s] ( 250/1439) kiana-tui::autocomplete scoped_fuzzy_query_uses_utf16_last_slash_index
        PASS [   0.020s] ( 251/1439) kiana-tui::editor autocomplete_applies_exact_typed_slash_argument_value_on_enter_even_when_first_item_highlighted
        PASS [   0.015s] ( 252/1439) kiana-tui::editor autocomplete_awaits_async_slash_command_argument_completions
        PASS [   0.013s] ( 253/1439) kiana-tui::editor autocomplete_coalesces_typing_burst_into_single_request
        PASS [   0.014s] ( 254/1439) kiana-tui::editor autocomplete_coalesces_tab_presses_within_one_synchronous_batch
        PASS [   0.011s] ( 255/1439) kiana-tui::editor autocomplete_debounces_at_autocomplete_while_typing
        PASS [   0.010s] ( 256/1439) kiana-tui::editor autocomplete_debounces_custom_trigger_characters_while_typing
        PASS [   0.011s] ( 257/1439) kiana-tui::editor autocomplete_debounces_hash_autocomplete_while_typing
        PASS [   0.027s] ( 258/1439) kiana-tui::editor autocomplete_completes_chinese_path_prefixes_after_whitespace_or_cjk_punctuation_with_tab
        PASS [   0.010s] ( 259/1439) kiana-tui::editor autocomplete_does_not_show_argument_completions_when_command_has_no_argument_completer
        PASS [   0.015s] ( 260/1439) kiana-tui::editor autocomplete_ends_unquoted_trigger_and_debounce_contexts_at_whitespace_or_cjk_punctuation
        PASS [   0.013s] ( 261/1439) kiana-tui::editor autocomplete_hides_when_backspacing_slash_command_to_empty
        PASS [   0.014s] ( 262/1439) kiana-tui::editor autocomplete_highlights_unique_prefix_match_as_user_types
        PASS [   0.009s] ( 263/1439) kiana-tui::editor autocomplete_ignores_invalid_slash_command_argument_completion_results
        PASS [   0.033s] ( 264/1439) kiana-tui::editor autocomplete_does_not_auto_trigger_after_cjk_letters_or_for_unprefixed_paths
        PASS [   0.012s] ( 265/1439) kiana-tui::editor autocomplete_keeps_suggestions_open_when_typing_in_force_mode
        PASS [   0.011s] ( 266/1439) kiana-tui::editor autocomplete_matches_bracket_trigger_character_at_start_of_line
        PASS [   0.013s] ( 267/1439) kiana-tui::editor autocomplete_matches_bracket_trigger_characters_after_a_separator
        PASS [   0.010s] ( 268/1439) kiana-tui::editor autocomplete_matches_cjk_punctuation_trigger_characters
        PASS [   0.010s] ( 269/1439) kiana-tui::editor autocomplete_max_visible_is_clamped_and_triggers_render
        PASS [   0.010s] ( 270/1439) kiana-tui::editor autocomplete_re_queries_the_picker_when_the_cursor_moves_back_into_the_command_name
        PASS [   0.014s] ( 271/1439) kiana-tui::editor autocomplete_requests_path_completion_after_cjk_punctuation_only_on_tab
        PASS [   0.013s] ( 272/1439) kiana-tui::editor autocomplete_resets_custom_trigger_characters_when_provider_changes
        PASS [   0.014s] ( 273/1439) kiana-tui::editor autocomplete_selects_first_prefix_match_on_enter_when_typed_arg_is_not_exact_match
        PASS [   0.010s] ( 274/1439) kiana-tui::editor autocomplete_shows_menu_when_force_file_has_multiple_suggestions
        PASS [   0.014s] ( 275/1439) kiana-tui::editor autocomplete_selects_first_prefix_match_when_multiple_items_match
        PASS [   0.025s] ( 276/1439) kiana-tui::editor autocomplete_triggers_and_debounces_symbol_completion_after_cjk_punctuation
        PASS [   0.018s] ( 277/1439) kiana-tui::editor autocomplete_works_for_built_in_style_command_argument_completion_model_like
        PASS [   0.020s] ( 278/1439) kiana-tui::editor backslash_converts_standalone_backslash_to_newline_on_enter
        PASS [   0.016s] ( 279/1439) kiana-tui::editor backslash_does_not_trigger_newline_when_backslash_is_not_immediately_before_cursor
        PASS [   0.014s] ( 280/1439) kiana-tui::editor backslash_inserts_backslash_normally_when_followed_by_other_characters
        PASS [   0.016s] ( 281/1439) kiana-tui::editor backslash_inserts_immediately_no_buffering
        PASS [   0.011s] ( 282/1439) kiana-tui::editor border_render_hooks_override_top_and_bottom_borders
        PASS [   0.015s] ( 283/1439) kiana-tui::editor backslash_only_removes_one_backslash_when_multiple_are_present
        PASS [   0.014s] ( 284/1439) kiana-tui::editor debounce_timer_requests_render_when_it_fires
        PASS [   0.010s] ( 285/1439) kiana-tui::editor declined_force_completion_keeps_in_flight_request_alive
        PASS [   0.011s] ( 286/1439) kiana-tui::editor default_render_has_three_lines_for_single_line_text
        PASS [   0.010s] ( 287/1439) kiana-tui::editor editor_can_be_used_as_editor_component_interface
        PASS [   0.013s] ( 288/1439) kiana-tui::editor disable_submit_prevents_submission_but_allows_newlines
        PASS [   0.010s] ( 289/1439) kiana-tui::editor editor_render_at_content_width_one_with_wide_char_does_not_crash
        PASS [   0.011s] ( 290/1439) kiana-tui::editor enter_while_autocomplete_refresh_is_in_flight_applies_completion_instead_of_submitting
        PASS [   0.012s] ( 291/1439) kiana-tui::editor escape_cancels_autocomplete
        PASS [   0.010s] ( 292/1439) kiana-tui::editor focused_render_emits_hardware_cursor_marker
        PASS [   0.013s] ( 293/1439) kiana-tui::editor force_completion_during_in_flight_request_supersedes_its_result
        PASS [   0.011s] ( 294/1439) kiana-tui::editor grapheme_handles_mixed_ascii_and_wide_characters_in_wrapping
        PASS [   0.014s] ( 295/1439) kiana-tui::editor grapheme_does_not_exceed_terminal_width_with_emoji_at_wrap_boundary
        PASS [   0.012s] ( 296/1439) kiana-tui::editor grapheme_renders_cursor_correctly_on_wide_characters
        PASS [   0.010s] ( 297/1439) kiana-tui::editor grapheme_renders_isolated_thai_and_lao_am_clusters_without_width_drift
        PASS [   0.015s] ( 298/1439) kiana-tui::editor grapheme_shows_cursor_at_end_of_line_before_wrap_and_wraps_on_next_char
        PASS [   0.011s] ( 299/1439) kiana-tui::editor grapheme_wraps_lines_correctly_when_text_contains_wide_emojis
        PASS [   0.013s] ( 300/1439) kiana-tui::editor grapheme_wraps_cjk_characters_correctly
        PASS [   0.015s] ( 301/1439) kiana-tui::editor grapheme_wraps_long_text_with_emojis_at_correct_positions
        PASS [   0.013s] ( 302/1439) kiana-tui::editor history_allows_non_consecutive_duplicates_in_history
        PASS [   0.011s] ( 303/1439) kiana-tui::editor history_allows_opposite_direction_cursor_movement_within_multi_line_entry
        PASS [   0.012s] ( 304/1439) kiana-tui::editor history_cycles_through_entries_on_repeated_up_arrow
        PASS [   0.010s] ( 305/1439) kiana-tui::editor history_does_not_add_empty_strings_to_history
        PASS [   0.014s] ( 306/1439) kiana-tui::editor history_does_not_add_consecutive_duplicates_to_history
        PASS [   0.010s] ( 307/1439) kiana-tui::editor history_does_nothing_on_up_arrow_when_history_is_empty
        PASS [   0.009s] ( 308/1439) kiana-tui::editor history_exits_history_mode_on_set_text
        PASS [   0.008s] ( 309/1439) kiana-tui::editor history_exits_history_mode_when_typing_a_character
        PASS [   0.009s] ( 310/1439) kiana-tui::editor history_jumps_to_start_before_entering_history_from_a_non_empty_draft
        PASS [   0.009s] ( 311/1439) kiana-tui::editor history_navigates_forward_through_history_with_down_arrow
        PASS [   0.016s] ( 312/1439) kiana-tui::editor history_limits_history_to_100_entries
        PASS [   0.014s] ( 313/1439) kiana-tui::editor history_places_cursor_at_end_after_browsing_history_downward
        PASS [   0.011s] ( 314/1439) kiana-tui::editor history_places_cursor_at_start_after_browsing_history_upward
        PASS [   0.013s] ( 315/1439) kiana-tui::editor history_shows_most_recent_entry_on_up_arrow_when_editor_is_empty
        PASS [   0.008s] ( 316/1439) kiana-tui::editor insert_text_at_cursor_expands_tabs_to_four_spaces
        PASS [   0.010s] ( 317/1439) kiana-tui::editor history_uses_cursor_movement_instead_of_history_when_editor_has_content
        PASS [   0.011s] ( 318/1439) kiana-tui::editor jump_backward_across_multiple_lines
        PASS [   0.014s] ( 319/1439) kiana-tui::editor is_showing_autocomplete_is_a_pure_query
        PASS [   0.013s] ( 320/1439) kiana-tui::editor jump_backward_to_first_occurrence_before_cursor_on_same_line
        PASS [   0.011s] ( 321/1439) kiana-tui::editor jump_cancels_jump_mode_on_escape_and_processes_the_escape
        PASS [   0.013s] ( 322/1439) kiana-tui::editor jump_cancels_backward_jump_mode_when_ctrl_alt_bracket_is_pressed_again
        PASS [   0.011s] ( 323/1439) kiana-tui::editor jump_cancels_jump_mode_when_ctrl_bracket_is_pressed_again
        PASS [   0.012s] ( 324/1439) kiana-tui::editor jump_forward_across_multiple_lines
        PASS [   0.012s] ( 325/1439) kiana-tui::editor jump_does_nothing_when_character_is_not_found_backward
        PASS [   0.013s] ( 326/1439) kiana-tui::editor jump_does_nothing_when_character_is_not_found_forward
        PASS [   0.010s] ( 327/1439) kiana-tui::editor jump_handles_empty_text_gracefully
        PASS [   0.011s] ( 328/1439) kiana-tui::editor jump_forward_to_next_occurrence_after_cursor
        PASS [   0.011s] ( 329/1439) kiana-tui::editor jump_forward_to_first_occurrence_of_character_on_same_line
        PASS [   0.010s] ( 330/1439) kiana-tui::editor jump_resets_last_action_when_jumping
        PASS [   0.011s] ( 331/1439) kiana-tui::editor jump_is_case_sensitive
        PASS [   0.010s] ( 332/1439) kiana-tui::editor jump_searches_for_special_characters
        PASS [   0.010s] ( 333/1439) kiana-tui::editor kill_ring_alt_d_at_end_of_line_deletes_newline
        PASS [   0.011s] ( 334/1439) kiana-tui::editor kill_ring_alt_y_cycles_through_ring_after_ctrl_y
        PASS [   0.013s] ( 335/1439) kiana-tui::editor kill_ring_alt_d_deletes_word_forward_and_saves_to_ring
        PASS [   0.012s] ( 336/1439) kiana-tui::editor kill_ring_alt_y_does_nothing_if_ring_has_at_most_one_entry
        PASS [   0.010s] ( 337/1439) kiana-tui::editor kill_ring_backward_deletions_prepend_forward_deletions_append_during_accumulation
        PASS [   0.014s] ( 338/1439) kiana-tui::editor kill_ring_alt_y_does_nothing_if_not_preceded_by_yank
        PASS [   0.012s] ( 339/1439) kiana-tui::editor kill_ring_ctrl_k_at_line_end_deletes_newline_and_coalesces
        PASS [   0.013s] ( 340/1439) kiana-tui::editor kill_ring_consecutive_deletions_across_lines_coalesce_into_one_entry
        PASS [   0.014s] ( 341/1439) kiana-tui::editor kill_ring_consecutive_ctrl_w_accumulates_into_one_entry
        PASS [   0.010s] ( 342/1439) kiana-tui::editor kill_ring_ctrl_u_accumulates_multiline_deletes_including_newlines
        PASS [   0.011s] ( 343/1439) kiana-tui::editor kill_ring_ctrl_k_saves_deleted_text
        PASS [   0.010s] ( 344/1439) kiana-tui::editor kill_ring_ctrl_u_saves_deleted_text
        PASS [   0.010s] ( 345/1439) kiana-tui::editor kill_ring_ctrl_y_does_nothing_when_ring_is_empty
        PASS [   0.012s] ( 346/1439) kiana-tui::editor kill_ring_ctrl_w_saves_deleted_text_and_ctrl_y_yanks_it
        PASS [   0.012s] ( 347/1439) kiana-tui::editor kill_ring_handles_yank_in_middle_of_text
        PASS [   0.327s] ( 348/1439) kiana-tui::editor autocomplete_re_triggers_cjk_path_completion_after_accepting_directories_and_deleting
        PASS [   0.014s] ( 349/1439) kiana-tui::editor kill_ring_handles_yank_pop_in_middle_of_text
        PASS [   0.013s] ( 350/1439) kiana-tui::editor kill_ring_non_delete_actions_break_kill_accumulation
        PASS [   0.014s] ( 351/1439) kiana-tui::editor kill_ring_multiline_yank_and_yank_pop_in_middle_of_text
        PASS [   0.013s] ( 352/1439) kiana-tui::editor kill_ring_non_yank_actions_break_alt_y_chain
        PASS [   0.009s] ( 353/1439) kiana-tui::editor kitty_inserts_shifted_csi_u_letters_as_text
        PASS [   0.010s] ( 354/1439) kiana-tui::editor kitty_ignores_printable_csi_u_sequences_with_unsupported_modifiers
        PASS [   0.013s] ( 355/1439) kiana-tui::editor kill_ring_rotation_persists_after_cycling
        PASS [   0.011s] ( 356/1439) kiana-tui::editor kitty_inserts_shifted_xterm_modify_other_keys_letters_as_text
        PASS [   0.012s] ( 357/1439) kiana-tui::editor mouse_click_on_autocomplete_row_uses_rendered_count_plus_two_and_applies_selection
        PASS [   0.009s] ( 358/1439) kiana-tui::editor mouse_click_on_border_only_focuses
        PASS [   0.013s] ( 359/1439) kiana-tui::editor mouse_click_on_autocomplete_row_while_refresh_is_in_flight_applies_completion
        PASS [   0.010s] ( 360/1439) kiana-tui::editor mouse_click_positions_cursor_on_clicked_grapheme
        PASS [   0.010s] ( 361/1439) kiana-tui::editor mouse_non_click_events_are_not_handled
        PASS [   0.010s] ( 362/1439) kiana-tui::editor new_request_cancels_pending_debounce_timer
        PASS [   0.009s] ( 363/1439) kiana-tui::editor padding_x_adds_left_and_right_padding_and_keeps_total_width
        PASS [   0.010s] ( 364/1439) kiana-tui::editor padding_x_is_normalized_and_triggers_render
        PASS [   0.017s] ( 365/1439) kiana-tui::editor paste_creates_a_marker_for_large_pastes
        PASS [   0.019s] ( 366/1439) kiana-tui::editor paste_does_not_crash_when_marker_is_wider_than_terminal_width
        PASS [   0.019s] ( 367/1439) kiana-tui::editor paste_does_not_crash_when_text_and_marker_exceed_width_with_cursor_on_marker
        PASS [   0.010s] ( 368/1439) kiana-tui::editor paste_expands_tabs_to_four_spaces
        PASS [   0.023s] ( 369/1439) kiana-tui::editor paste_does_not_get_stuck_moving_down_from_a_multi_visual_line_marker
        PASS [   0.013s] ( 370/1439) kiana-tui::editor paste_does_not_treat_manually_typed_marker_like_text_as_atomic
        PASS [   0.016s] ( 371/1439) kiana-tui::editor paste_expands_large_pasted_content_literally_in_get_expanded_text
        PASS [   0.015s] ( 372/1439) kiana-tui::editor paste_renumbering_appends_undefined_for_marker_without_suffix
        PASS [   0.016s] ( 373/1439) kiana-tui::editor paste_preserves_sticky_column_when_navigating_through_marker_line
        PASS [   0.015s] ( 374/1439) kiana-tui::editor paste_renumbers_the_registry_in_ascending_id_order_when_markers_are_out_of_order_in_text
        PASS [   0.021s] ( 375/1439) kiana-tui::editor paste_handles_multiple_markers_in_same_line
        PASS [   0.015s] ( 376/1439) kiana-tui::editor paste_snaps_to_the_marker_start_when_navigating_down_into_it
        PASS [   0.012s] ( 377/1439) kiana-tui::editor paste_submits_large_pasted_content_literally
        PASS [   0.022s] ( 378/1439) kiana-tui::editor paste_skips_marker_continuation_visual_lines_when_preferred_col_falls_in_marker_tail
        PASS [   0.021s] ( 379/1439) kiana-tui::editor paste_treats_marker_as_single_unit_for_backspace
        PASS [   0.013s] ( 380/1439) kiana-tui::editor paste_treats_marker_as_single_unit_for_forward_delete
        PASS [   0.017s] ( 381/1439) kiana-tui::editor paste_treats_marker_as_single_unit_for_left_arrow
        PASS [   0.017s] ( 382/1439) kiana-tui::editor paste_treats_marker_as_single_unit_for_right_arrow
        PASS [   0.015s] ( 383/1439) kiana-tui::editor paste_undo_after_deleting_the_first_of_two_markers_restores_both_registry_entries
        PASS [   0.013s] ( 384/1439) kiana-tui::editor paste_undo_after_marker_deletion_restores_the_paste_registry
        PASS [   0.023s] ( 385/1439) kiana-tui::editor paste_treats_marker_as_single_unit_for_word_movement
        PASS [   0.012s] ( 386/1439) kiana-tui::editor paste_undo_after_set_text_restores_markers_and_registry
        PASS [   0.015s] ( 387/1439) kiana-tui::editor paste_undo_restores_marker_after_backspace_deletion
        PASS [   0.008s] ( 388/1439) kiana-tui::editor render_scrolls_to_keep_cursor_visible
        PASS [   0.012s] ( 389/1439) kiana-tui::editor render_clamps_padding_to_half_the_width
        PASS [   0.017s] ( 390/1439) kiana-tui::editor paste_word_wrap_re_checks_overflow_after_backtracking_to_wrap_opportunity
        PASS [   0.010s] ( 391/1439) kiana-tui::editor scroll_indicators_center_on_wide_borders
        PASS [   0.009s] ( 392/1439) kiana-tui::editor scroll_indicators_keep_truncated_indicators_within_width_and_preserve_color_issue_6962
        PASS [   0.011s] ( 393/1439) kiana-tui::editor render_wide_text_at_tiny_widths_does_not_crash
        PASS [   0.009s] ( 394/1439) kiana-tui::editor set_text_expands_tabs_to_four_spaces
        PASS [   0.010s] ( 395/1439) kiana-tui::editor sticky_handles_multiple_consecutive_up_down_movements
        PASS [   0.012s] ( 396/1439) kiana-tui::editor sticky_handles_editor_resizes_when_preferred_visual_col_is_on_the_same_line
        PASS [   0.013s] ( 397/1439) kiana-tui::editor sticky_handles_editor_resizes_when_preferred_visual_col_is_on_a_different_line
        PASS [   0.010s] ( 398/1439) kiana-tui::editor sticky_handles_set_text_resetting_sticky_column
        PASS [   0.009s] ( 399/1439) kiana-tui::editor sticky_preserves_target_column_when_moving_up_through_a_shorter_line
        PASS [   0.010s] ( 400/1439) kiana-tui::editor sticky_preserves_target_column_when_moving_down_through_a_shorter_line
        PASS [   0.012s] ( 401/1439) kiana-tui::editor sticky_moves_correctly_through_wrapped_visual_lines_without_getting_stuck
        PASS [   0.011s] ( 402/1439) kiana-tui::editor sticky_resets_on_backspace
        PASS [   0.011s] ( 403/1439) kiana-tui::editor sticky_resets_on_ctrl_e_move_to_line_end
        PASS [   0.010s] ( 404/1439) kiana-tui::editor sticky_resets_on_horizontal_movement_left_arrow
        PASS [   0.013s] ( 405/1439) kiana-tui::editor sticky_resets_on_ctrl_a_move_to_line_start
        PASS [   0.011s] ( 406/1439) kiana-tui::editor sticky_resets_on_horizontal_movement_right_arrow
        PASS [   0.012s] ( 407/1439) kiana-tui::editor sticky_resets_on_typing
        PASS [   0.013s] ( 408/1439) kiana-tui::editor sticky_resets_on_undo
        PASS [   0.012s] ( 409/1439) kiana-tui::editor sticky_resets_on_word_movement_ctrl_left
        PASS [   0.013s] ( 410/1439) kiana-tui::editor sticky_resets_on_word_movement_ctrl_right
        PASS [   0.010s] ( 411/1439) kiana-tui::editor sticky_sets_preferred_visual_col_when_pressing_right_at_end_of_prompt_last_line
        PASS [   0.012s] ( 412/1439) kiana-tui::editor tab_while_autocomplete_refresh_is_in_flight_applies_completion
        PASS [   0.023s] ( 413/1439) kiana-tui::editor sticky_rewrapped_lines_target_shorter_than_current_visual_column
        PASS [   0.013s] ( 414/1439) kiana-tui::editor undo_clears_undo_stack_on_submit
        PASS [   0.025s] ( 415/1439) kiana-tui::editor sticky_rewrapped_lines_target_fits_current_visual_column
        PASS [   0.014s] ( 416/1439) kiana-tui::editor undo_coalesces_consecutive_word_characters_into_one_undo_unit
        PASS [   0.011s] ( 417/1439) kiana-tui::editor undo_does_not_trigger_autocomplete_during_single_line_paste
        PASS [   0.012s] ( 418/1439) kiana-tui::editor undo_decodes_csi_u_ctrl_letter_sequences_inside_bracketed_paste
        PASS [   0.009s] ( 419/1439) kiana-tui::editor undo_does_nothing_when_undo_stack_is_empty
        PASS [   0.014s] ( 420/1439) kiana-tui::editor undo_cursor_movement_starts_new_undo_unit
        PASS [   0.009s] ( 421/1439) kiana-tui::editor undo_insert_text_at_cursor_handles_multiline_text
        PASS [   0.008s] ( 422/1439) kiana-tui::editor undo_insert_text_at_cursor_normalizes_crlf_and_cr_line_endings
        PASS [   0.012s] ( 423/1439) kiana-tui::editor undo_exits_history_browsing_mode_on_undo
        PASS [   0.010s] ( 424/1439) kiana-tui::editor undo_no_op_delete_operations_do_not_push_undo_snapshots
        PASS [   0.009s] ( 425/1439) kiana-tui::editor undo_undoes_autocomplete
        PASS [   0.011s] ( 426/1439) kiana-tui::editor undo_restores_to_pre_history_state_even_after_multiple_history_navigations
        PASS [   0.010s] ( 427/1439) kiana-tui::editor undo_undoes_backspace
        PASS [   0.012s] ( 428/1439) kiana-tui::editor undo_undoes_ctrl_k_delete_to_line_end
        PASS [   0.011s] ( 429/1439) kiana-tui::editor undo_undoes_forward_delete
        PASS [   0.014s] ( 430/1439) kiana-tui::editor undo_undoes_ctrl_u_delete_to_line_start
        PASS [   0.014s] ( 431/1439) kiana-tui::editor undo_undoes_ctrl_w_delete_word_backward
        PASS [   0.013s] ( 432/1439) kiana-tui::editor undo_undoes_insert_text_at_cursor_atomically
        PASS [   0.011s] ( 433/1439) kiana-tui::editor undo_undoes_newlines_and_signals_next_word_to_capture_state
        PASS [   0.012s] ( 434/1439) kiana-tui::editor undo_undoes_set_text_to_empty_string
        PASS [   0.015s] ( 435/1439) kiana-tui::editor undo_undoes_multi_line_paste_atomically
        PASS [   0.013s] ( 436/1439) kiana-tui::editor undo_undoes_single_line_paste_atomically
        PASS [   0.015s] ( 437/1439) kiana-tui::editor undo_undoes_spaces_one_at_a_time
        PASS [   0.012s] ( 438/1439) kiana-tui::editor unicode_ctrl_right_uses_node_hiragana_segments
        PASS [   0.016s] ( 439/1439) kiana-tui::editor unicode_ctrl_right_uses_node_chinese_segments
        PASS [   0.019s] ( 440/1439) kiana-tui::editor undo_undoes_yank
        PASS [   0.015s] ( 441/1439) kiana-tui::editor unicode_deletes_multi_code_unit_emojis_with_single_backspace
        PASS [   0.017s] ( 442/1439) kiana-tui::editor unicode_deletes_single_code_unit_umlauts_with_backspace
        PASS [   0.016s] ( 443/1439) kiana-tui::editor unicode_deletes_words_correctly_with_ctrl_w_and_alt_backspace
        PASS [   0.020s] ( 444/1439) kiana-tui::editor unicode_handles_mixed_cjk_and_ascii_word_movement
        PASS [   0.016s] ( 445/1439) kiana-tui::editor unicode_inserts_characters_at_correct_position_after_cursor_movement_over_umlauts
        PASS [   0.013s] ( 446/1439) kiana-tui::editor unicode_moves_cursor_across_multi_code_unit_emojis_with_single_arrow_key
        PASS [   0.014s] ( 447/1439) kiana-tui::editor unicode_inserts_mixed_ascii_umlauts_and_emojis_as_literal_text
        PASS [   0.010s] ( 448/1439) kiana-tui::editor unicode_moves_cursor_to_document_start_on_ctrl_a_and_inserts_at_beginning
        PASS [   0.008s] ( 449/1439) kiana-tui::editor unicode_replaces_entire_document_with_unicode_text_via_set_text
        PASS [   0.013s] ( 450/1439) kiana-tui::editor unicode_navigates_words_correctly_with_ctrl_left_right
        PASS [   0.012s] ( 451/1439) kiana-tui::editor unicode_preserves_umlauts_across_line_breaks
        PASS [   0.013s] ( 452/1439) kiana-tui::editor unicode_stops_at_fullwidth_chinese_punctuation_issue_4972
        PASS [   0.011s] ( 453/1439) kiana-tui::editor word_wrap_breaks_long_whitespace_at_line_boundary_2
        PASS [   0.013s] ( 454/1439) kiana-tui::editor word_wrap_breaks_long_whitespace_at_line_boundary
        PASS [   0.012s] ( 455/1439) kiana-tui::editor word_wrap_breaks_long_words_urls_at_character_level
        PASS [   0.011s] ( 456/1439) kiana-tui::editor word_wrap_breaks_whitespace_spanning_full_lines
        PASS [   0.008s] ( 457/1439) kiana-tui::editor word_wrap_handles_empty_string
        PASS [   0.011s] ( 458/1439) kiana-tui::editor word_wrap_does_not_start_lines_with_leading_whitespace_after_word_wrap
        PASS [   0.011s] ( 459/1439) kiana-tui::editor word_wrap_force_breaks_when_wide_char_after_word_boundary_wrap_still_overflows
        PASS [   0.010s] ( 460/1439) kiana-tui::editor word_wrap_handles_single_word_that_fits_exactly
        PASS [   0.010s] ( 461/1439) kiana-tui::editor word_wrap_keeps_whitespace_at_terminal_width_boundary_on_same_line
        PASS [   0.011s] ( 462/1439) kiana-tui::editor word_wrap_handles_unbreakable_word_filling_width_exactly_followed_by_space
        PASS [   0.010s] ( 463/1439) kiana-tui::editor word_wrap_keeps_word_with_multi_space_and_following_word_together_when_they_fit
        PASS [   0.010s] ( 464/1439) kiana-tui::editor word_wrap_keeps_word_with_multi_space_when_they_fill_width_exactly
        PASS [   0.009s] ( 465/1439) kiana-tui::editor word_wrap_preserves_multiple_spaces_within_words_on_same_line
        PASS [   0.011s] ( 466/1439) kiana-tui::editor word_wrap_line_preserves_single_grapheme_wider_than_max_width
        PASS [   0.011s] ( 467/1439) kiana-tui::editor word_wrap_single_wide_grapheme_wider_than_max_width_is_preserved
        PASS [   0.014s] ( 468/1439) kiana-tui::editor word_wrap_splits_consecutive_oversized_atomic_segments
        PASS [   0.012s] ( 469/1439) kiana-tui::editor word_wrap_splits_oversized_atomic_segment_across_multiple_chunks
        PASS [   0.013s] ( 470/1439) kiana-tui::editor word_wrap_splits_oversized_atomic_segment_at_start_of_line
        PASS [   0.014s] ( 471/1439) kiana-tui::editor word_wrap_splits_oversized_atomic_segment_at_end_of_line
        PASS [   0.011s] ( 472/1439) kiana-tui::editor word_wrap_splits_when_word_plus_multi_space_plus_word_exceeds_width
        PASS [   0.011s] ( 473/1439) kiana-tui::editor word_wrap_wraps_at_word_boundaries_instead_of_mid_word
        PASS [   0.010s] ( 474/1439) kiana-tui::editor word_wrap_wraps_word_to_next_line_when_it_ends_exactly_at_terminal_width
        PASS [   0.012s] ( 475/1439) kiana-tui::editor word_wrap_wraps_normally_after_oversized_atomic_segment
        PASS [   0.011s] ( 476/1439) kiana-tui::editor word_wrap_wraps_word_to_next_line_when_it_fits_width_but_not_remaining_space
        PASS [   0.010s] ( 477/1439) kiana-tui::editor_history_keybindings browses_history_directly_without_first_moving_the_cursor
        PASS [   0.010s] ( 478/1439) kiana-tui::editor_paste collapse_disabled
        PASS [   0.014s] ( 479/1439) kiana-tui::editor_paste attachment_markers_support_deletion_undo_and_submission
        PASS [   0.011s] ( 480/1439) kiana-tui::editor_paste invalid_threshold_clamped
        PASS [   0.012s] ( 481/1439) kiana-tui::editor_paste paste_collapse_thresholds
        PASS [   0.010s] ( 482/1439) kiana-tui::exit_restore alt_screen_exit_restore_sequences_match_the_ts_contract
        PASS [   0.009s] ( 483/1439) kiana-tui::exit_restore exit_restore_prefix_includes_color_scheme_notification_reset
        PASS [   0.014s] ( 484/1439) kiana-tui::exit_restore does_not_restore_twice_after_a_normal_stop
        PASS [   0.008s] ( 485/1439) kiana-tui::exit_restore exit_without_stop::exit_fixture_child
        PASS [   0.008s] ( 486/1439) kiana-tui::exit_restore tui_base_does_not_restore_twice_after_a_normal_stop
        PASS [   0.011s] ( 487/1439) kiana-tui::exit_restore restores_terminal_modes_when_the_process_exits_without_stop
        PASS [   0.008s] ( 488/1439) kiana-tui::fuzzy case_insensitive_matching
        PASS [   0.013s] ( 489/1439) kiana-tui::exit_restore tui_base_restores_terminal_modes_when_the_process_exits_without_stop
        PASS [   0.007s] ( 490/1439) kiana-tui::fuzzy characters_must_appear_in_order
        PASS [   0.041s] ( 491/1439) kiana-tui::editor_paste stored_paste_survives_a_new_editor_and_retains_missing_marker
        PASS [   0.008s] ( 492/1439) kiana-tui::fuzzy consecutive_matches_score_better_than_scattered_matches
        PASS [   0.007s] ( 493/1439) kiana-tui::fuzzy empty_query_matches_everything_with_score_0
        PASS [   0.008s] ( 494/1439) kiana-tui::fuzzy empty_query_returns_all_items_unchanged
        PASS [   0.007s] ( 495/1439) kiana-tui::fuzzy exact_match_has_good_score
        PASS [   0.007s] ( 496/1439) kiana-tui::fuzzy first_match_at_index_zero_still_earns_the_consecutive_bonus
        PASS [   0.009s] ( 497/1439) kiana-tui::fuzzy filters_out_non_matching_items
        PASS [   0.008s] ( 498/1439) kiana-tui::fuzzy matches_slash_separated_provider_model_queries_against_reordered_text
        PASS [   0.008s] ( 499/1439) kiana-tui::fuzzy prioritizes_exact_matches_over_longer_prefix_matches
        PASS [   0.008s] ( 500/1439) kiana-tui::fuzzy matches_swapped_alpha_numeric_tokens
        PASS [   0.008s] ( 501/1439) kiana-tui::fuzzy query_longer_than_text_does_not_match
        PASS [   0.007s] ( 502/1439) kiana-tui::fuzzy ranks_a_model_containing_the_query_above_models_matching_a_shared_provider_prefix
        PASS [   0.008s] ( 503/1439) kiana-tui::fuzzy scores_a_contiguous_occurrence_instead_of_an_earlier_scattered_alignment
        PASS [   0.008s] ( 504/1439) kiana-tui::fuzzy sorts_results_by_match_quality
        PASS [   0.008s] ( 505/1439) kiana-tui::fuzzy uses_utf16_code_unit_indices_for_supplementary_characters
        PASS [   0.012s] ( 506/1439) kiana-tui::fuzzy uses_the_best_contiguous_occurrence_not_the_first
        PASS [   0.007s] ( 507/1439) kiana-tui::fuzzy works_with_custom_get_text_function
        PASS [   0.008s] ( 508/1439) kiana-tui::fuzzy word_boundary_matches_score_better
        PASS [   0.012s] ( 509/1439) kiana-tui::input alt_d_deletes_word_forward_and_saves_to_kill_ring
        PASS [   0.011s] ( 510/1439) kiana-tui::input alt_d_handles_unicode_word_boundaries
        PASS [   0.012s] ( 511/1439) kiana-tui::input alt_d_preserves_ascii_punctuation_boundaries
        PASS [   0.012s] ( 512/1439) kiana-tui::input alt_y_cycles_through_kill_ring_after_ctrl_y
        PASS [   0.011s] ( 513/1439) kiana-tui::input alt_y_does_nothing_if_kill_ring_has_one_entry
        PASS [   0.011s] ( 514/1439) kiana-tui::input alt_y_does_nothing_if_not_preceded_by_yank
        PASS [   0.009s] ( 515/1439) kiana-tui::input backward_deletions_prepend_forward_deletions_append_during_accumulation
        PASS [   0.009s] ( 516/1439) kiana-tui::input coalesces_consecutive_word_characters_into_one_undo_unit
        PASS [   0.008s] ( 517/1439) kiana-tui::input ctrl_k_saves_deleted_text_to_kill_ring
        PASS [   0.011s] ( 518/1439) kiana-tui::input consecutive_ctrl_w_accumulates_into_one_kill_ring_entry
        PASS [   0.009s] ( 519/1439) kiana-tui::input ctrl_u_saves_deleted_text_to_kill_ring
        PASS [   0.010s] ( 520/1439) kiana-tui::input ctrl_w_handles_unicode_word_boundaries
        PASS [   0.008s] ( 521/1439) kiana-tui::input ctrl_y_does_nothing_when_kill_ring_is_empty
        PASS [   0.010s] ( 522/1439) kiana-tui::input ctrl_w_preserves_ascii_punctuation_boundaries
        PASS [   0.010s] ( 523/1439) kiana-tui::input ctrl_w_saves_deleted_text_to_kill_ring_and_ctrl_y_yanks_it
        PASS [   0.008s] ( 524/1439) kiana-tui::input cursor_movement_starts_new_undo_unit
        PASS [   0.008s] ( 525/1439) kiana-tui::input does_nothing_when_undo_stack_is_empty
        PASS [   0.010s] ( 526/1439) kiana-tui::input handles_yank_pop_in_middle_of_text
        PASS [   0.011s] ( 527/1439) kiana-tui::input handles_yank_in_middle_of_text
        PASS [   0.013s] ( 528/1439) kiana-tui::input does_not_overflow_with_wide_cjk_and_fullwidth_text
        PASS [   0.010s] ( 529/1439) kiana-tui::input inserts_backslash_as_regular_character
        PASS [   0.009s] ( 530/1439) kiana-tui::input keeps_the_cursor_visible_when_horizontally_scrolling_wide_text
        PASS [   0.009s] ( 531/1439) kiana-tui::input non_delete_actions_break_kill_accumulation
        PASS [   0.010s] ( 532/1439) kiana-tui::input kill_ring_rotation_persists_after_cycling
        PASS [   0.010s] ( 533/1439) kiana-tui::input non_yank_actions_break_alt_y_chain
        PASS [   0.008s] ( 534/1439) kiana-tui::input positions_a_single_line_input_cursor_on_press
        PASS [   0.008s] ( 535/1439) kiana-tui::input submits_value_including_backslash_on_enter
        PASS [   0.010s] ( 536/1439) kiana-tui::input supports_a_custom_prompt_and_styled_placeholder
        PASS [   0.008s] ( 537/1439) kiana-tui::input undoes_backspace
        PASS [   0.010s] ( 538/1439) kiana-tui::input undoes_alt_d_delete_word_forward
        PASS [   0.009s] ( 539/1439) kiana-tui::input undoes_ctrl_k_delete_to_line_end
        PASS [   0.011s] ( 540/1439) kiana-tui::input undoes_ctrl_u_delete_to_line_start
        PASS [   0.010s] ( 541/1439) kiana-tui::input undoes_forward_delete
        PASS [   0.010s] ( 542/1439) kiana-tui::input undoes_paste_atomically
        PASS [   0.014s] ( 543/1439) kiana-tui::input undoes_ctrl_w_delete_word_backward
        PASS [   0.011s] ( 544/1439) kiana-tui::input undoes_spaces_one_at_a_time
        PASS [   0.014s] ( 545/1439) kiana-tui::input undoes_yank
        PASS [   0.014s] ( 546/1439) kiana-tui::input yank_pop_counts_a_negative_slice_end_from_the_end_of_the_value
        PASS [   0.009s] ( 547/1439) kiana-tui::key_tester key_logger_formats_codes_and_lines_like_the_ts_script
        PASS [   0.013s] ( 548/1439) kiana-tui::input yank_pop_handles_a_negative_index_after_set_value_shortens_the_value
        PASS [   0.011s] ( 549/1439) kiana-tui::keybindings binds_ctrl_j_as_a_default_newline_alias
        PASS [   0.009s] ( 550/1439) kiana-tui::keybindings binds_unmodified_terminal_viewport_shortcuts_to_alternate_screen_navigation
        PASS [   0.009s] ( 551/1439) kiana-tui::keybindings does_not_evict_cursor_bindings_when_another_action_reuses_the_same_key
        PASS [   0.010s] ( 552/1439) kiana-tui::keybindings binds_modified_and_unmodified_editor_viewport_navigation
        PASS [   0.009s] ( 553/1439) kiana-tui::keybindings does_not_evict_selector_confirm_when_input_submit_is_rebound
        PASS [   0.010s] ( 554/1439) kiana-tui::keybindings still_reports_direct_user_binding_conflicts_without_evicting_defaults
        PASS [   0.012s] ( 555/1439) kiana-tui::keys decodes_kitty_keypad_functional_keys_to_printable_characters
        PASS [   0.015s] ( 556/1439) kiana-tui::keybindings leaves_dedicated_prompt_history_navigation_unbound_by_default
        PASS [   0.008s] ( 557/1439) kiana-tui::keys does_not_match_wrong_key_even_with_base_layout
        PASS [   0.011s] ( 558/1439) kiana-tui::keys decodes_lone_surrogate_code_points_as_replacement_characters
        PASS [   0.011s] ( 559/1439) kiana-tui::keys decodes_printable_xterm_modify_other_keys_sequences
        PASS [   0.009s] ( 560/1439) kiana-tui::keys does_not_match_wrong_modifiers_even_with_base_layout
        PASS [   0.008s] ( 561/1439) kiana-tui::keys handles_event_type_in_format
        PASS [   0.008s] ( 562/1439) kiana-tui::keys handles_full_format_with_shifted_base_and_event_type
        PASS [   0.008s] ( 563/1439) kiana-tui::keys handles_shifted_key_in_format
        PASS [   0.007s] ( 564/1439) kiana-tui::keys matches_alt_arrows
        PASS [   0.007s] ( 565/1439) kiana-tui::keys matches_arrow_keys
        PASS [   0.007s] ( 566/1439) kiana-tui::keys matches_ctrl_alt_letter_via_xterm_modify_other_keys
        PASS [   0.008s] ( 567/1439) kiana-tui::keys matches_ctrl_alt_letter_via_csi_u_when_kitty_inactive
        PASS [   0.009s] ( 568/1439) kiana-tui::keys matches_ctrl_c_with_cyrillic_base_layout_key
        PASS [   0.008s] ( 569/1439) kiana-tui::keys matches_ctrl_shift_p_with_base_layout_key
        PASS [   0.008s] ( 570/1439) kiana-tui::keys matches_ctrl_d_with_cyrillic_base_layout_key
        PASS [   0.007s] ( 571/1439) kiana-tui::keys matches_ctrl_z_with_cyrillic_base_layout_key
        PASS [   0.007s] ( 572/1439) kiana-tui::keys matches_digit_bindings_via_kitty_csi_u
        PASS [   0.007s] ( 573/1439) kiana-tui::keys matches_direct_codepoint_without_base_layout_key
        PASS [   0.007s] ( 574/1439) kiana-tui::keys matches_legacy_ctrl_alt_symbol
        PASS [   0.008s] ( 575/1439) kiana-tui::keys matches_escape_key
        PASS [   0.008s] ( 576/1439) kiana-tui::keys matches_legacy_ctrl_c
        PASS [   0.007s] ( 577/1439) kiana-tui::keys matches_legacy_ctrl_d
        PASS [   0.007s] ( 578/1439) kiana-tui::keys matches_legacy_function_keys_and_clear
        PASS [   0.007s] ( 579/1439) kiana-tui::keys matches_legacy_ctrl_symbol
        PASS [   0.007s] ( 580/1439) kiana-tui::keys matches_legacy_linefeed_as_enter
        PASS [   0.007s] ( 581/1439) kiana-tui::keys matches_rxvt_modifier_sequences
        PASS [   0.007s] ( 582/1439) kiana-tui::keys matches_shifted_symbols_by_their_produced_character
        PASS [   0.008s] ( 583/1439) kiana-tui::keys matches_ss3_arrows_and_home_end
        PASS [   0.007s] ( 584/1439) kiana-tui::keys matches_super_modified_kitty_bindings_including_combined_modifiers
        PASS [   0.009s] ( 585/1439) kiana-tui::keys matches_xterm_ctrl_modified_viewport_navigation
        PASS [   0.008s] ( 586/1439) kiana-tui::keys matches_xterm_modify_other_keys_ctrl_c
        PASS [   0.009s] ( 587/1439) kiana-tui::keys matches_xterm_modify_other_keys_backspace_variants
        PASS [   0.008s] ( 588/1439) kiana-tui::keys matches_xterm_modify_other_keys_ctrl_d
        PASS [   0.008s] ( 589/1439) kiana-tui::keys matches_xterm_modify_other_keys_digit_combos
        PASS [   0.008s] ( 590/1439) kiana-tui::keys matches_xterm_modify_other_keys_enter_variants
        PASS [   0.012s] ( 591/1439) kiana-tui::keys matches_xterm_modify_other_keys_ctrl_z
        PASS [   0.010s] ( 592/1439) kiana-tui::keys matches_xterm_modify_other_keys_escape
        PASS [   0.007s] ( 593/1439) kiana-tui::keys matches_xterm_modify_other_keys_space_variants
        PASS [   0.009s] ( 594/1439) kiana-tui::keys matches_xterm_modify_other_keys_shifted_uppercase_letters
        PASS [   0.008s] ( 595/1439) kiana-tui::keys matches_xterm_modify_other_keys_symbol_combos
        PASS [   0.008s] ( 596/1439) kiana-tui::keys matches_xterm_modify_other_keys_tab_variants
        PASS [   0.007s] ( 597/1439) kiana-tui::keys normalizes_kitty_keypad_functional_keys
        PASS [   0.009s] ( 598/1439) kiana-tui::keys parse_key_ignores_kitty_csi_u_with_unsupported_modifiers
        PASS [   0.008s] ( 599/1439) kiana-tui::keys parse_key_parses_arrow_keys
        PASS [   0.007s] ( 600/1439) kiana-tui::keys parse_key_parses_legacy_ctrl_letter
        PASS [   0.008s] ( 601/1439) kiana-tui::keys parse_key_parses_double_bracket_page_up
        PASS [   0.007s] ( 602/1439) kiana-tui::keys parse_key_parses_legacy_function_and_modifier_sequences
        PASS [   0.007s] ( 603/1439) kiana-tui::keys parse_key_parses_shifted_uppercase_csi_u_letters
        PASS [   0.009s] ( 604/1439) kiana-tui::keys parse_key_parses_special_keys
        PASS [   0.010s] ( 605/1439) kiana-tui::keys parse_key_parses_ss3_arrows_and_home_end
        PASS [   0.009s] ( 606/1439) kiana-tui::keys parse_key_prefers_codepoint_for_latin_letters
        PASS [   0.008s] ( 607/1439) kiana-tui::keys parse_key_prefers_codepoint_for_symbol_keys
        PASS [   0.008s] ( 608/1439) kiana-tui::keys parses_ctrl_space
        PASS [   0.011s] ( 609/1439) kiana-tui::keys parse_key_returns_latin_name_when_base_layout_present
        PASS [   0.011s] ( 610/1439) kiana-tui::keys parse_key_returns_name_from_codepoint_without_base_layout
        PASS [   0.008s] ( 611/1439) kiana-tui::keys parses_functional_key_event_type_without_modifier
        PASS [   0.008s] ( 612/1439) kiana-tui::keys parses_legacy_alt_prefixed_sequences
        PASS [   0.008s] ( 613/1439) kiana-tui::keys prefers_codepoint_for_latin_letters_when_base_layout_differs
        PASS [   0.008s] ( 614/1439) kiana-tui::keys treats_linefeed_as_shift_enter_when_kitty_active
        PASS [   0.008s] ( 615/1439) kiana-tui::keys prefers_codepoint_for_symbol_keys_when_base_layout_differs
        PASS [   0.008s] ( 616/1439) kiana-tui::keys treats_raw_0x08_as_plain_backspace_in_windows_terminal_over_ssh
        PASS [   0.009s] ( 617/1439) kiana-tui::keys treats_raw_0x08_as_ctrl_backspace_in_local_windows_terminal
        PASS [   0.009s] ( 618/1439) kiana-tui::keys treats_raw_0x08_as_plain_backspace_outside_windows_terminal
        PASS [   0.014s] ( 619/1439) kiana-tui::latex appendix_measurements_match
        PASS [   0.010s] ( 620/1439) kiana-tui::latex centers_even_case_rows_around_a_middle_brace
        PASS [   0.011s] ( 621/1439) kiana-tui::latex define_case_titles_are_preserved
        PASS [   0.011s] ( 622/1439) kiana-tui::latex display_mode_activates_two_dimensional_layout
        PASS [   0.020s] ( 623/1439) kiana-tui::latex define_cases_render_as_expected
        PASS [   0.014s] ( 624/1439) kiana-tui::latex every_symbol_renders_to_its_literal
        PASS [   0.012s] ( 625/1439) kiana-tui::latex fixture_covers_111_ts_cases
        PASS [   0.011s] ( 626/1439) kiana-tui::latex keeps_nested_display_fractions_linear
        PASS [   0.015s] ( 627/1439) kiana-tui::latex layout_marker_cycles_return_none_without_aborting
        PASS [   0.013s] ( 628/1439) kiana-tui::latex lays_out_unsupported_and_nested_scripts_while_keeping_script_fractions_linear
        PASS [   0.014s] ( 629/1439) kiana-tui::latex mathbb_of_prototype_values_matches_ts
        PASS [   0.015s] ( 630/1439) kiana-tui::latex never_panics_on_unclosed_braces
        PASS [   0.013s] ( 631/1439) kiana-tui::latex non_bmp_bare_arguments_recombine_and_keep_ts_layout_geometry
        PASS [   0.013s] ( 632/1439) kiana-tui::latex non_bmp_bare_arguments_split_at_utf16_boundaries
        PASS [   0.012s] ( 633/1439) kiana-tui::latex non_bmp_text_outside_bare_arguments_is_unchanged
        PASS [   0.013s] ( 634/1439) kiana-tui::latex normalizes_relation_multiplication_and_named_operator_spacing
        PASS [   0.010s] ( 635/1439) kiana-tui::latex protected_space_alignment_is_replaced_by_plain_spaces
        PASS [   0.010s] ( 636/1439) kiana-tui::latex prototype_values_propagate_through_arguments_like_ts
        PASS [   0.104s] ( 637/1439) kiana-tui::latex deep_layout_expansion_is_safe_on_a_small_caller_stack
        PASS [   0.011s] ( 638/1439) kiana-tui::latex renders_additional_display_environments
        PASS [   0.009s] ( 639/1439) kiana-tui::latex renders_common_symbols_roots_sums_and_integrals
        PASS [   0.011s] ( 640/1439) kiana-tui::latex renders_common_accents_and_binomial_notation
        PASS [   0.010s] ( 641/1439) kiana-tui::latex renders_delimiter_commands_and_invisible_delimiters
        PASS [   0.014s] ( 642/1439) kiana-tui::latex renders_composes_matrices_with_fractions_and_adjacent_matrices
        PASS [   0.012s] ( 643/1439) kiana-tui::latex renders_extended_symbols_and_negated_relations
        PASS [   0.012s] ( 644/1439) kiana-tui::latex renders_indexed_roots_and_additional_accents_and_wrappers
        PASS [   0.010s] ( 645/1439) kiana-tui::latex renders_relational_algebra_join_operators
        PASS [   0.013s] ( 646/1439) kiana-tui::latex renders_named_modular_overlaid_and_underlaid_operators
        PASS [   0.011s] ( 647/1439) kiana-tui::latex returns_undefined_for_unsupported_commands
        PASS [   0.011s] ( 648/1439) kiana-tui::latex stacks_fractions_in_display_mode
        PASS [   0.013s] ( 649/1439) kiana-tui::latex returns_undefined_for_malformed_groups_and_environments
        PASS [   0.009s] ( 650/1439) kiana-tui::latex symbol_table_has_224_unique_entries
        PASS [   0.013s] ( 651/1439) kiana-tui::latex stacks_operator_limits_in_display_mode
        PASS [   0.012s] ( 652/1439) kiana-tui::latex treats_a_backslash_followed_by_a_line_ending_as_control_space
        PASS [   0.011s] ( 653/1439) kiana-tui::latex unsupported_sources_return_none
        PASS [   0.010s] ( 654/1439) kiana-tui::latex uses_natural_case_conditions_and_aligns_matrix_columns
        PASS [   0.014s] ( 655/1439) kiana-tui::latex_review_regression deep_input_is_safe_on_a_small_caller_stack
        PASS [   0.012s] ( 656/1439) kiana-tui::latex_review_regression empty_environment_name_is_falsy_and_parsing_continues
        PASS [   0.026s] ( 657/1439) kiana-tui::latex_review_regression deep_nesting_terminates_and_never_hangs
        PASS [   0.010s] ( 658/1439) kiana-tui::latex_review_regression named_operator_spacing_after_closing_paren
        PASS [   0.180s] ( 659/1439) kiana-tui::latex layout_expansion_beyond_the_depth_limit_returns_none
        PASS [   0.037s] ( 660/1439) kiana-tui::latex_review_regression depth_limit_is_far_beyond_what_ts_renders_and_fails_softly
        PASS [   0.010s] ( 661/1439) kiana-tui::latex_review_regression normalize_script_value_uses_the_js_whitespace_set
        PASS [   0.011s] ( 662/1439) kiana-tui::latex_review_regression object_literal_lookup_falls_back_to_object_prototype
        PASS [   0.010s] ( 663/1439) kiana-tui::latex_review_regression prototype_argument_that_would_throw_a_type_error_returns_none
        PASS [   0.011s] ( 664/1439) kiana-tui::latex_review_regression review_regression_goldens_match_ts
        PASS [   0.008s] ( 665/1439) kiana-tui::layout allocates_vertical_grow_space_deterministically
        PASS [   0.009s] ( 666/1439) kiana-tui::latex_review_regression unicode_17_letters_and_numbers_are_letters_and_numbers
        PASS [   0.010s] ( 667/1439) kiana-tui::layout crops_kitty_images_at_a_scroll_views_lower_boundary
        PASS [   0.010s] ( 668/1439) kiana-tui::layout composes_horizontal_children_at_allocated_widths
        PASS [   0.010s] ( 669/1439) kiana-tui::layout does_not_paint_zero_width_horizontal_children
        PASS [   0.009s] ( 670/1439) kiana-tui::layout focus_paths_traverse_a_scroll_view_nested_in_a_stack
        PASS [   0.009s] ( 671/1439) kiana-tui::layout extreme_scrollbar_hide_delays_do_not_panic
        PASS [   0.012s] ( 672/1439) kiana-tui::layout does_not_render_fixed_basis_scroll_content_during_stack_measurement
        PASS [   0.009s] ( 673/1439) kiana-tui::layout focus_paths_traverse_containers_nested_two_stack_levels_deep
        PASS [   0.010s] ( 674/1439) kiana-tui::layout includes_nested_minimum_sizes_in_intrinsic_stack_measurement
        PASS [   0.008s] ( 675/1439) kiana-tui::layout measures_nested_scroll_content_from_constrained_child_geometry
        PASS [   0.010s] ( 676/1439) kiana-tui::layout omits_gaps_around_invisible_entries
        PASS [   0.010s] ( 677/1439) kiana-tui::layout preserves_only_the_underlying_background_beneath_overlay_scrollbar_glyphs
        PASS [   0.009s] ( 678/1439) kiana-tui::layout rebuilds_geometry_after_content_changes
        PASS [   0.028s] ( 679/1439) kiana-tui::layout paints_only_clipped_rows_from_very_large_scroll_content
        PASS [   0.009s] ( 680/1439) kiana-tui::layout scroll_by_handles_very_large_finite_deltas_without_overflow
        PASS [   0.010s] ( 681/1439) kiana-tui::layout shrinks_entries_to_their_minimum_sizes
        PASS [   0.044s] ( 682/1439) kiana-tui::layout renders_a_proportional_glyph_scrollbar_with_an_expanded_active_thumb
        PASS [   0.039s] ( 683/1439) kiana-tui::layout requests_a_repaint_when_the_transient_scrollbar_hide_deadline_expires
        PASS [   0.011s] ( 684/1439) kiana-tui::layout tracks_follow_end_state_and_returns_unused_scroll_delta
        PASS [   0.012s] ( 685/1439) kiana-tui::layout updates_reserved_scrollbar_layout_at_runtime
        PASS [   0.227s] ( 686/1439) kiana-tui::latex_review_regression large_stack_dispatch_has_no_cost_for_ordinary_formulas
        PASS [   0.646s] ( 687/1439) kiana-tui::markdown aligns_matrix_rows_with_the_opening_delimiter
        PASS [   0.652s] ( 688/1439) kiana-tui::markdown allows_latex_rendering_to_be_disabled
        PASS [   0.663s] ( 689/1439) kiana-tui::markdown apply_consistent_styling_to_all_lines_in_lazy_continuation_blockquote
        PASS [   0.628s] ( 690/1439) kiana-tui::markdown apply_consistent_styling_to_explicit_multiline_blockquote
        PASS [   0.634s] ( 691/1439) kiana-tui::markdown bare_email_is_lexed_as_mailto_link
        PASS [   0.621s] ( 692/1439) kiana-tui::markdown blockquote_reconstructed_raw_may_exceed_source
        PASS [   0.660s] ( 693/1439) kiana-tui::markdown blockquote_lazy_continuation_does_not_panic
        PASS [   0.637s] ( 694/1439) kiana-tui::markdown caches_transformed_markdown_by_source_and_available_width
        PASS [   0.654s] ( 695/1439) kiana-tui::markdown does_not_pair_unclosed_bracket_opener_with_later_opener_across_table
        PASS [   0.689s] ( 696/1439) kiana-tui::markdown does_not_pair_unclosed_dollar_with_later_dollar_across_table
        PASS [   0.701s] ( 697/1439) kiana-tui::markdown does_not_render_latex_inside_escaped_delimiters_or_code_fences
        PASS [   0.705s] ( 698/1439) kiana-tui::markdown does_not_treat_currency_shell_variables_or_code_spans_as_math
        PASS [   0.665s] ( 699/1439) kiana-tui::markdown emit_osc8_hyperlink_sequence_when_terminal_supports_hyperlinks
        PASS [   0.670s] ( 700/1439) kiana-tui::markdown handle_extremely_narrow_width_gracefully
        PASS [   0.743s] ( 701/1439) kiana-tui::markdown expand_tabs_counts_code_points
        PASS [   0.743s] ( 702/1439) kiana-tui::markdown handle_tables_with_varying_column_widths
        PASS [   0.635s] ( 703/1439) kiana-tui::markdown indent_wrapped_nested_list_lines
        PASS [   0.633s] ( 704/1439) kiana-tui::markdown indent_wrapped_ordered_list_lines
        PASS [   0.700s] ( 705/1439) kiana-tui::markdown indent_wrapped_nested_list_lines_under_ordered_parents
        PASS [   0.673s] ( 706/1439) kiana-tui::markdown indent_wrapped_ordered_list_lines_with_multi_digit_markers
        PASS [   0.680s] ( 707/1439) kiana-tui::markdown indent_wrapped_unordered_list_lines
        PASS [   0.688s] ( 708/1439) kiana-tui::markdown keep_column_width_at_least_the_longest_word
        PASS [   0.687s] ( 709/1439) kiana-tui::markdown keep_single_tilde_as_plain_text
        PASS [   0.674s] ( 710/1439) kiana-tui::markdown keeps_commonmark_flanking_rules_for_non_cjk_text
        PASS [   0.685s] ( 711/1439) kiana-tui::markdown keeps_text_after_astral_char_before_latex_delimiter
        PASS [   0.009s] ( 712/1439) kiana-tui::markdown markdown_component_does_not_handle_input
        PASS [   0.632s] ( 713/1439) kiana-tui::markdown loose_task_item_keeps_checkbox_token_in_paragraph
        PASS [   0.671s] ( 714/1439) kiana-tui::markdown loose_task_item_checkbox_survives_inline_queue_repro
        PASS [   0.658s] ( 715/1439) kiana-tui::markdown maintain_numbering_when_code_blocks_are_not_indented
        PASS [   0.673s] ( 716/1439) kiana-tui::markdown merges_single_unit_space_token_into_previous_token
        PASS [   0.636s] ( 717/1439) kiana-tui::markdown normalize_escaped_punctuation_by_default
        PASS [   0.682s] ( 718/1439) kiana-tui::markdown normalize_ordered_list_markers_by_default
        PASS [   0.662s] ( 719/1439) kiana-tui::markdown normalize_paragraph_and_code_block_spacing_to_one_blank_line
        PASS [   0.666s] ( 720/1439) kiana-tui::markdown not_add_trailing_blank_line_when_code_block_is_last_block
        PASS [   0.786s] ( 721/1439) kiana-tui::markdown not_add_trailing_blank_line_when_blockquote_is_last_block
        PASS [   0.672s] ( 722/1439) kiana-tui::markdown not_add_trailing_blank_line_when_divider_is_last_block
        PASS [   0.630s] ( 723/1439) kiana-tui::markdown not_add_trailing_blank_line_when_heading_is_last_block
        PASS [   0.682s] ( 724/1439) kiana-tui::markdown not_add_trailing_blank_line_when_table_is_last_block
        PASS [   0.638s] ( 725/1439) kiana-tui::markdown not_duplicate_url_for_autolinked_emails
        PASS [   0.635s] ( 726/1439) kiana-tui::markdown not_duplicate_url_for_bare_urls
        PASS [   0.650s] ( 727/1439) kiana-tui::markdown not_leak_h1_underline_into_padding_when_inline_code_is_last_token
        PASS [   0.644s] ( 728/1439) kiana-tui::markdown not_leak_styles_into_following_lines_when_rendered_in_tui
        PASS [   0.638s] ( 729/1439) kiana-tui::markdown not_leak_wrapped_link_styles_into_table_borders_or_plain_cells
        PASS [   0.655s] ( 730/1439) kiana-tui::markdown only_one_blank_line_between_blockquote_and_following_paragraph
        PASS [   0.668s] ( 731/1439) kiana-tui::markdown only_one_blank_line_between_code_block_and_following_paragraph
        PASS [   0.628s] ( 732/1439) kiana-tui::markdown only_one_blank_line_between_divider_and_following_paragraph
        PASS [   0.648s] ( 733/1439) kiana-tui::markdown only_one_blank_line_between_heading_and_following_paragraph
        PASS [   0.661s] ( 734/1439) kiana-tui::markdown preserve_gray_italic_styling_after_bold_text
        PASS [   0.620s] ( 735/1439) kiana-tui::markdown preserve_gray_italic_styling_after_inline_code
        PASS [   0.682s] ( 736/1439) kiana-tui::markdown preserve_heading_styling_after_bold_text
        PASS [   0.662s] ( 737/1439) kiana-tui::markdown preserve_heading_styling_after_inline_code
        PASS [   0.653s] ( 738/1439) kiana-tui::markdown preserve_heading_styling_after_inline_code_for_h1
        PASS [   0.665s] ( 739/1439) kiana-tui::markdown preserve_source_backslash_escapes_when_configured
        PASS [   0.637s] ( 740/1439) kiana-tui::markdown preserves_incomplete_backslash_delimiters_while_streaming
        PASS [   0.650s] ( 741/1439) kiana-tui::markdown preserve_source_list_markers_when_configured
        PASS [   0.639s] ( 742/1439) kiana-tui::markdown preserves_unsupported_and_incomplete_latex_exactly
        PASS [   0.709s] ( 743/1439) kiana-tui::markdown properly_indent_wrapped_blockquote_lines_with_styling
        PASS [   0.690s] ( 744/1439) kiana-tui::markdown render_and_wrap_code_blocks_inside_list_items
        PASS [   0.680s] ( 745/1439) kiana-tui::markdown render_bare_email_as_link
        PASS [   0.710s] ( 746/1439) kiana-tui::markdown render_and_wrap_blockquotes_inside_list_items
        PASS [   0.729s] ( 747/1439) kiana-tui::markdown render_blank_lines_between_loose_list_items
        PASS [   0.706s] ( 748/1439) kiana-tui::markdown render_deeply_nested_list
        PASS [   0.722s] ( 749/1439) kiana-tui::markdown render_content_with_html_like_tags_as_text
        PASS [   0.711s] ( 750/1439) kiana-tui::markdown render_html_tags_in_code_blocks_correctly
        PASS [   0.714s] ( 751/1439) kiana-tui::markdown render_inline_formatting_inside_blockquotes_and_reapply_quote_styling_after
        PASS [   0.640s] ( 752/1439) kiana-tui::markdown render_lists_and_tables_together
        PASS [   0.647s] ( 753/1439) kiana-tui::markdown render_list_content_inside_blockquotes
        PASS [   0.751s] ( 754/1439) kiana-tui::markdown render_mixed_ordered_and_unordered_nested_lists
        PASS [   0.620s] ( 755/1439) kiana-tui::markdown render_ordered_nested_list
        PASS [   0.646s] ( 756/1439) kiana-tui::markdown render_row_dividers_between_data_rows
        PASS [   0.758s] ( 757/1439) kiana-tui::markdown render_quotes_nested_deeper_than_width_allows_without_exploding
        PASS [   0.692s] ( 758/1439) kiana-tui::markdown render_simple_nested_list
        PASS [   0.716s] ( 759/1439) kiana-tui::markdown render_simple_table
        PASS [   0.673s] ( 760/1439) kiana-tui::markdown render_strikethrough_text
        PASS [   0.636s] ( 761/1439) kiana-tui::markdown render_table_correctly_when_it_fits_naturally
        PASS [   0.638s] ( 762/1439) kiana-tui::markdown render_table_with_alignment
        PASS [   0.694s] ( 763/1439) kiana-tui::markdown render_task_list_markers
        PASS [   0.662s] ( 764/1439) kiana-tui::markdown renders_display_bracket_delimiters
        PASS [   0.617s] ( 765/1439) kiana-tui::markdown renders_display_dollar_delimiters_without_markdown_escape_corruption
        PASS [   0.672s] ( 766/1439) kiana-tui::markdown renders_emphasis_delimited_next_to_cjk_punctuation
        PASS [   0.621s] ( 767/1439) kiana-tui::markdown renders_inline_dollar_and_parenthesis_delimiters
        PASS [   0.672s] ( 768/1439) kiana-tui::markdown renders_lower_limits_beneath_display_operators
        PASS [   0.678s] ( 769/1439) kiana-tui::markdown renders_math_inside_lists_and_tables
        PASS [   0.658s] ( 770/1439) kiana-tui::markdown renders_pending_bracket_without_content_as_paragraph
        PASS [   0.680s] ( 771/1439) kiana-tui::markdown renders_single_column_table_with_pipe_free_aligned_delimiter_after_orphan_dollar
        PASS [   0.652s] ( 772/1439) kiana-tui::markdown renders_table_after_orphan_dollar_opener
        PASS [   0.727s] ( 773/1439) kiana-tui::markdown renders_table_after_orphan_bracket_opener
        PASS [   0.660s] ( 774/1439) kiana-tui::markdown renders_table_after_orphan_dollar_opener_with_math_like_content
        PASS [   0.665s] ( 775/1439) kiana-tui::markdown renders_table_with_pipe_free_header_after_orphan_dollar
        PASS [   0.635s] ( 776/1439) kiana-tui::markdown respect_padding_x_when_calculating_table_width
        PASS [   0.657s] ( 777/1439) kiana-tui::markdown restore_enclosing_style_after_wrapped_table_link
        PASS [   0.616s] ( 778/1439) kiana-tui::markdown show_mailto_url_in_parentheses_when_hyperlinks_are_not_supported
        PASS [   0.645s] ( 779/1439) kiana-tui::markdown show_url_in_parentheses_when_hyperlinks_are_not_supported
        PASS [   0.634s] ( 780/1439) kiana-tui::markdown stabilizes_partial_closing_fence_rendering
        PASS [   0.659s] ( 781/1439) kiana-tui::markdown switches_from_raw_to_rendered_math_when_streamed_delimiter_closes
        PASS [   0.758s] ( 782/1439) kiana-tui::markdown still_renders_closed_multiline_display_math_followed_by_table
        PASS [   0.696s] ( 783/1439) kiana-tui::markdown use_osc8_for_bare_emails_when_terminal_supports_hyperlinks
        PASS [   0.663s] ( 784/1439) kiana-tui::markdown use_osc8_for_bare_urls_when_terminal_supports_hyperlinks
        PASS [   0.711s] ( 785/1439) kiana-tui::markdown use_osc8_for_mailto_links_when_terminal_supports_hyperlinks
        PASS [   0.684s] ( 786/1439) kiana-tui::markdown wrap_long_blockquote_lines_and_add_border_to_each_wrapped_line
        PASS [   0.723s] ( 787/1439) kiana-tui::markdown wrap_long_cell_content_to_multiple_lines
        PASS [   0.013s] ( 788/1439) kiana-tui::mouse_components activates_settings_rows
        PASS [   0.011s] ( 789/1439) kiana-tui::mouse_components ignores_hover_and_clicks_visible_select_list_rows_after_scrolling
        PASS [   0.013s] ( 790/1439) kiana-tui::mouse_components ignores_hover_and_clicks_visible_settings_rows_after_scrolling
        PASS [   0.012s] ( 791/1439) kiana-tui::mouse_components keeps_a_delegating_overlay_focused_when_its_nested_input_is_clicked
        PASS [   0.012s] ( 792/1439) kiana-tui::mouse_components keeps_a_settings_list_focused_when_a_click_in_its_submenu_closes_the_submenu
        PASS [   0.010s] ( 793/1439) kiana-tui::mouse_components positions_a_single_line_input_cursor_on_press
        PASS [   0.012s] ( 794/1439) kiana-tui::mouse_components positions_and_focuses_the_multiline_editor_through_alternate_screen_dispatch
        PASS [   0.009s] ( 795/1439) kiana-tui::mouse_components selects_and_activates_list_rows
        PASS [   0.011s] ( 796/1439) kiana-tui::mouse_components selects_and_copies_editor_text_on_drag_instead_of_moving_the_cursor
        PASS [   0.010s] ( 797/1439) kiana-tui::native_clipboard cancelled_error_keeps_the_verbatim_message
        PASS [   0.009s] ( 798/1439) kiana-tui::native_clipboard clipboard_is_unavailable_without_a_platform_backend
        PASS [   0.010s] ( 799/1439) kiana-tui::native_clipboard clipboard_value_folds_to_option
        PASS [   0.008s] ( 800/1439) kiana-tui::native_clipboard default_clipboard_value_is_unavailable
        PASS [   0.010s] ( 801/1439) kiana-tui::native_module_path candidates_are_normalized_like_node_path_join
        PASS [   0.010s] ( 802/1439) kiana-tui::native_module_path deduplicates_candidates_preserving_first_occurrence
        PASS [   0.011s] ( 803/1439) kiana-tui::native_module_path default_module_dir_is_the_executable_directory
        PASS [   0.011s] ( 804/1439) kiana-tui::native_module_path keeps_standalone_binary_fallbacks_when_the_tui_package_is_unavailable
        PASS [   0.010s] ( 805/1439) kiana-tui::native_module_path resolve_package_none_skips_the_package_candidate
        PASS [   0.015s] ( 806/1439) kiana-tui::native_module_path resolves_native_helpers_from_the_installed_tui_package_when_the_module_is_bundled_elsewhere
        PASS [   0.010s] ( 807/1439) kiana-tui::native_platform linux_arm64_prebuild_supports_64_kb_system_pages
        PASS [   0.010s] ( 808/1439) kiana-tui::native_platform linux_loads_x11_lazily_and_rechecks_display
        PASS [   0.013s] ( 809/1439) kiana-tui::native_platform native_backend_compiled_matches_the_helper_availability
        PASS [   0.010s] ( 810/1439) kiana-tui::native_platform native_module_candidates_still_derive_from_the_module_directory
        PASS [   0.011s] ( 811/1439) kiana-tui::native_platform uses_the_native_platform_helper_directly_as_the_clipboard_api
        PASS [   0.012s] ( 812/1439) kiana-tui::native_platform writes_windows_clipboard_text_through_the_native_helper_without_command_fallbacks
        PASS [   0.011s] ( 813/1439) kiana-tui::oklab_parity oklab_to_linear_srgb_matches_node_bit_for_bit
        PASS [   0.014s] ( 814/1439) kiana-tui::overlay_non_capturing active_base_focus_replacement_receives_close_input_before_overlay_restore
        PASS [   0.011s] ( 815/1439) kiana-tui::overlay_non_capturing active_replacement_still_receives_input_when_it_is_another_overlay_pre_focus
        PASS [   0.010s] ( 816/1439) kiana-tui::overlay_non_capturing blocked_replacement_can_move_focus_internally_before_overlay_restore
        PASS [   0.009s] ( 817/1439) kiana-tui::overlay_non_capturing blocked_replacement_set_focus_null_resumes_the_visible_overlay
        PASS [   0.009s] ( 818/1439) kiana-tui::overlay_non_capturing capturing_overlay_hidden_and_shown_again_renders_on_top
        PASS [   0.009s] ( 819/1439) kiana-tui::overlay_non_capturing capturing_overlay_removed_with_non_capturing_below_restores_focus_to_editor
        PASS [   0.671s] ( 820/1439) kiana-tui::markdown wrap_long_unbroken_tokens_inside_table_cells
        PASS [   0.010s] ( 821/1439) kiana-tui::overlay_non_capturing capturing_overlay_unfocus_falls_back_to_pre_focus
        PASS [   0.008s] ( 822/1439) kiana-tui::overlay_non_capturing cyclic_overlay_pre_focus_ancestry_does_not_hang_focus_changes
        PASS [   0.008s] ( 823/1439) kiana-tui::overlay_non_capturing default_rendering_order_follows_creation_order
        PASS [   0.013s] ( 824/1439) kiana-tui::overlay_non_capturing explicit_null_unfocus_target_clears_focus_without_restoring_overlays
        PASS [   0.010s] ( 825/1439) kiana-tui::overlay_non_capturing explicit_unfocus_target_supports_cycling_between_three_overlays_and_editor
        PASS [   0.011s] ( 826/1439) kiana-tui::overlay_non_capturing explicitly_focused_non_capturing_overlay_regains_input_after_base_focus_steal
        PASS [   0.010s] ( 827/1439) kiana-tui::overlay_non_capturing extension_tui_applies_nested_updates_after_render_access
        PASS [   0.009s] ( 828/1439) kiana-tui::overlay_non_capturing focus_after_hide_is_a_no_op
        PASS [   0.010s] ( 829/1439) kiana-tui::overlay_non_capturing focus_on_already_focused_overlay_bumps_visual_order
        PASS [   0.010s] ( 830/1439) kiana-tui::overlay_non_capturing focus_on_hidden_overlay_is_a_no_op
        PASS [   0.011s] ( 831/1439) kiana-tui::overlay_non_capturing focus_on_lower_overlay_renders_it_on_top
        PASS [   0.012s] ( 832/1439) kiana-tui::overlay_non_capturing focus_transfers_focus_to_the_overlay
        PASS [   0.012s] ( 833/1439) kiana-tui::overlay_non_capturing focusing_middle_overlay_places_it_on_top
        PASS [   0.011s] ( 834/1439) kiana-tui::overlay_non_capturing handle_input_redirection_skips_non_capturing_when_focused_overlay_invisible
        PASS [   0.010s] ( 835/1439) kiana-tui::overlay_non_capturing handle_input_restores_focus_to_explicitly_focused_sub_overlay
        PASS [   0.009s] ( 836/1439) kiana-tui::overlay_non_capturing handle_input_restores_focus_to_visible_focused_overlay_after_base_focus_steal
        PASS [   0.009s] ( 837/1439) kiana-tui::overlay_non_capturing handle_input_restores_the_focus_order_top_overlay_after_base_focus_steal
        PASS [   0.008s] ( 838/1439) kiana-tui::overlay_non_capturing hide_overlay_does_not_reassign_focus_when_topmost_is_non_capturing
        PASS [   0.008s] ( 839/1439) kiana-tui::overlay_non_capturing hide_when_focused_restores_focus_correctly
        PASS [   0.009s] ( 840/1439) kiana-tui::overlay_non_capturing hide_when_overlay_is_not_focused_does_not_change_focus
        PASS [   0.007s] ( 841/1439) kiana-tui::overlay_non_capturing hiding_focused_overlay_falls_back_to_next_visual_frontmost_overlay
        PASS [   0.008s] ( 842/1439) kiana-tui::overlay_non_capturing multiple_capturing_and_non_capturing_overlays_restore_focus_through_removals
        PASS [   0.009s] ( 843/1439) kiana-tui::overlay_non_capturing microtask_deferred_sub_overlay_pattern_restores_focus
        PASS [   0.010s] ( 844/1439) kiana-tui::overlay_non_capturing non_capturing_overlay_preserves_focus_on_creation
        PASS [   0.010s] ( 845/1439) kiana-tui::overlay_non_capturing passive_non_capturing_overlay_does_not_regain_input_after_base_focus
        PASS [   0.009s] ( 846/1439) kiana-tui::overlay_non_capturing removed_replacement_restores_overlay_even_when_pre_focus_differs
        PASS [   0.010s] ( 847/1439) kiana-tui::overlay_non_capturing removed_focused_child_overlay_does_not_become_parent_overlay_fallback
        PASS [   0.009s] ( 848/1439) kiana-tui::overlay_non_capturing set_focus_null_explicitly_clears_visible_overlay_restore
        PASS [   0.012s] ( 849/1439) kiana-tui::overlay_non_capturing set_hidden_false_on_non_capturing_overlay_does_not_auto_focus
        PASS [   0.009s] ( 850/1439) kiana-tui::overlay_non_capturing sub_overlay_cleanup_then_hide_overlay_restores_focus_and_input_to_editor
        PASS [   0.009s] ( 851/1439) kiana-tui::overlay_non_capturing temporarily_invisible_focused_overlay_falls_back_without_losing_eligibility
        PASS [   0.009s] ( 852/1439) kiana-tui::overlay_non_capturing temporarily_invisible_focused_overlay_with_null_pre_focus_restores
        PASS [   0.009s] ( 853/1439) kiana-tui::overlay_non_capturing toggle_focus_between_non_capturing_overlays_then_unfocus_returns_to_editor
        PASS [   0.011s] ( 854/1439) kiana-tui::overlay_non_capturing unfocus_does_not_change_visual_order_until_another_overlay_is_focused
        PASS [   0.008s] ( 855/1439) kiana-tui::overlay_non_capturing unfocus_prevents_visible_overlay_from_regaining_input
        PASS [   0.009s] ( 856/1439) kiana-tui::overlay_non_capturing unfocus_restores_previous_focus
        PASS [   0.011s] ( 857/1439) kiana-tui::overlay_non_capturing unfocus_target_releases_a_blocked_overlay_while_replacement_remains_focused
        PASS [   0.008s] ( 858/1439) kiana-tui::overlay_non_capturing unfocus_when_overlay_does_not_have_focus_is_a_no_op
        PASS [   0.010s] ( 859/1439) kiana-tui::overlay_non_capturing unfocus_with_null_pre_focus_clears_focus
        PASS [   0.008s] ( 860/1439) kiana-tui::overlay_options column_of_counts_visible_columns
        PASS [   0.008s] ( 861/1439) kiana-tui::overlay_options hide_overlay_leaves_the_cursor_visible
        PASS [   0.007s] ( 862/1439) kiana-tui::overlay_options overlay_handle_hide_leaves_the_cursor_visible
        PASS [   0.663s] ( 863/1439) kiana-tui::markdown wrap_table_cells_when_table_exceeds_available_width
        PASS [   0.008s] ( 864/1439) kiana-tui::overlay_options row_and_col_should_override_anchor
        PASS [   0.008s] ( 865/1439) kiana-tui::overlay_options row_percent_100_should_position_at_bottom
        PASS [   0.009s] ( 866/1439) kiana-tui::overlay_options row_percent_0_should_position_at_top
        PASS [   0.010s] ( 867/1439) kiana-tui::overlay_options should_apply_offset_x_and_offset_y_from_anchor_position
        PASS [   0.009s] ( 868/1439) kiana-tui::overlay_options should_handle_overlay_composited_on_styled_base_content
        PASS [   0.010s] ( 869/1439) kiana-tui::overlay_options should_clamp_negative_margins_to_zero
        PASS [   0.008s] ( 870/1439) kiana-tui::overlay_options should_handle_overlay_on_base_content_with_osc_sequences
        PASS [   0.008s] ( 871/1439) kiana-tui::overlay_options should_handle_overlay_positioned_at_terminal_edge
        PASS [   0.009s] ( 872/1439) kiana-tui::overlay_options should_handle_overlay_with_complex_ansi_sequences_without_crashing
        PASS [   0.750s] ( 873/1439) kiana-tui::markdown wrap_styled_inline_code_inside_table_cells_without_breaking_borders
        PASS [   0.009s] ( 874/1439) kiana-tui::overlay_options should_handle_overlays_at_different_positions_without_interference
        PASS [   0.009s] ( 875/1439) kiana-tui::overlay_options should_handle_wide_characters_at_overlay_boundary
        PASS [   0.008s] ( 876/1439) kiana-tui::overlay_options should_position_overlay_at_bottom_right
        PASS [   0.010s] ( 877/1439) kiana-tui::overlay_options should_position_overlay_at_top_center
        PASS [   0.009s] ( 878/1439) kiana-tui::overlay_options should_position_overlay_at_top_left
        PASS [   0.008s] ( 879/1439) kiana-tui::overlay_options should_properly_hide_overlays_in_stack_order
        PASS [   0.010s] ( 880/1439) kiana-tui::overlay_options should_position_with_row_percent_and_col_percent
        PASS [   0.010s] ( 881/1439) kiana-tui::overlay_options should_render_multiple_overlays_with_later_ones_on_top
        PASS [   0.008s] ( 882/1439) kiana-tui::overlay_options should_render_overlay_at_percentage_of_terminal_width
        PASS [   0.009s] ( 883/1439) kiana-tui::overlay_options should_respect_margin_as_number
        PASS [   0.011s] ( 884/1439) kiana-tui::overlay_options should_respect_margin_object
        PASS [   0.009s] ( 885/1439) kiana-tui::overlay_options should_respect_min_width_when_width_percent_results_in_smaller_width
        PASS [   0.010s] ( 886/1439) kiana-tui::overlay_options should_truncate_overlay_lines_that_exceed_declared_width
        PASS [   0.014s] ( 887/1439) kiana-tui::overlay_options should_truncate_overlay_to_max_height
        PASS [   0.009s] ( 888/1439) kiana-tui::overlay_short_content should_render_overlay_when_content_is_shorter_than_terminal_height
        PASS [   0.010s] ( 889/1439) kiana-tui::overlay_options should_truncate_overlay_to_max_height_percent
        PASS [   0.009s] ( 890/1439) kiana-tui::overlay_short_content tui_main_screen_renders_overlay_when_content_is_shorter_than_terminal_height
        PASS [   0.010s] ( 891/1439) kiana-tui::overlay_style_leak does_not_leak_styles_when_overlay_slicing_drops_trailing_resets
        PASS [   0.010s] ( 892/1439) kiana-tui::overlay_style_leak does_not_leak_styles_with_trailing_reset_beyond_last_column
        PASS [   0.035s] ( 893/1439) kiana-tui::paste_store cleanup_skips_a_symlinked_root
        PASS [   0.034s] ( 894/1439) kiana-tui::paste_store concurrent_identical_writes_deduplicate
        PASS [   0.050s] ( 895/1439) kiana-tui::paste_store cleanup_respects_cutoff
        PASS [   0.043s] ( 896/1439) kiana-tui::paste_store file_mode_0600
        PASS [   0.010s] ( 897/1439) kiana-tui::paste_store stray_tmp_never_read_and_startup_only_cleans_stale_temp_files
        PASS [   0.019s] ( 898/1439) kiana-tui::paste_store missing_file_degrades
        PASS [   0.019s] ( 899/1439) kiana-tui::paste_store persist_across_instances
        PASS [   0.009s] ( 900/1439) kiana-tui::paste_store unwritable_directory_falls_back_once
        PASS [   0.038s] ( 901/1439) kiana-tui::paste_store matches_sha256_vectors
        PASS [   0.008s] ( 902/1439) kiana-tui::program_status accepts_the_query_echo_with_either_terminator_and_future_pairs
        PASS [   0.017s] ( 903/1439) kiana-tui::paste_store write_is_atomic_rename
        PASS [   0.008s] ( 904/1439) kiana-tui::program_status cuts_long_messages_at_a_utf8_boundary_within_the_spec_limits
        PASS [   0.009s] ( 905/1439) kiana-tui::program_status encodes_state_app_kind_and_a_base64_message
        PASS [   0.011s] ( 906/1439) kiana-tui::program_status omits_kind_outside_blocked_invalid_app_names_and_empty_messages
        PASS [   0.009s] ( 907/1439) kiana-tui::program_status replaces_control_characters_which_make_terminals_discard_the_report
        PASS [   0.008s] ( 908/1439) kiana-tui::regression_overlay_cjk_boundary composites_an_overlay_at_the_requested_column_when_it_starts_inside_a_wide_grapheme
        PASS [   0.008s] ( 909/1439) kiana-tui::regression_overlay_cjk_boundary composites_an_overlay_when_it_starts_at_a_wide_grapheme_boundary
        PASS [   0.008s] ( 910/1439) kiana-tui::regression_overlay_cjk_boundary excludes_a_wide_grapheme_from_before_when_overlay_starts_inside_it
        PASS [   0.008s] ( 911/1439) kiana-tui::regression_overlay_cjk_boundary keeps_ascii_before_segment_behavior_at_the_same_boundary
        PASS [   0.009s] ( 912/1439) kiana-tui::regression_overlay_cjk_boundary grapheme_cell_range_reports_wide_grapheme_span
        PASS [   0.008s] ( 913/1439) kiana-tui::regression_regional_indicator_width keeps_common_streaming_emoji_intermediates_at_stable_width
        PASS [   0.009s] ( 914/1439) kiana-tui::regression_regional_indicator_width keeps_full_flag_pairs_at_width_2
        PASS [   0.008s] ( 915/1439) kiana-tui::regression_regional_indicator_width treats_partial_flag_grapheme_as_full_width_to_avoid_streaming_render_drift
        PASS [   0.009s] ( 916/1439) kiana-tui::regression_regional_indicator_width treats_all_regional_indicator_singleton_graphemes_as_width_2
        PASS [   0.010s] ( 917/1439) kiana-tui::regression_regional_indicator_width wraps_intermediate_partial_flag_list_line_before_overflow
        PASS [   0.008s] ( 918/1439) kiana-tui::regression_review_fixes color_to_rgb_matches_ts_for_fractional_channels
        PASS [   0.008s] ( 919/1439) kiana-tui::regression_review_fixes fuzzy_exact_matches_are_unaffected_by_swapping
        PASS [   0.016s] ( 920/1439) kiana-tui::regression_review_fixes ascii_hex_still_parses
        PASS [   0.009s] ( 921/1439) kiana-tui::regression_review_fixes fuzzy_swaps_digits_then_letters
        PASS [   0.017s] ( 922/1439) kiana-tui::regression_review_fixes cjk_punctuation_regex_agrees_with_the_range_table
        PASS [   0.008s] ( 923/1439) kiana-tui::regression_review_fixes long_osc_hex_channels_saturate_instead_of_wrapping
        PASS [   0.009s] ( 924/1439) kiana-tui::regression_review_fixes malformed_osc8_with_esc_in_url_does_not_clobber_the_active_link
        PASS [   0.008s] ( 925/1439) kiana-tui::regression_review_fixes okhsl_to_rgb_matches_ts_across_the_grid
        PASS [   0.016s] ( 926/1439) kiana-tui::regression_review_fixes non_finite_oklch_and_okhsl_channels_are_rejected
        PASS [   0.010s] ( 927/1439) kiana-tui::regression_review_fixes oklch_and_okhsl_are_bit_exact
        PASS [   0.017s] ( 928/1439) kiana-tui::regression_review_fixes non_ascii_hex_digits_are_rejected_without_panicking
        PASS [   0.010s] ( 929/1439) kiana-tui::regression_review_fixes osc_color_values_trim_like_js
        PASS [   0.010s] ( 930/1439) kiana-tui::regression_review_fixes osc_color_values_with_multibyte_characters_do_not_panic
        PASS [   0.016s] ( 931/1439) kiana-tui::regression_review_fixes oklch_whitespace_and_digits_follow_js_regex_semantics
        PASS [   0.011s] ( 932/1439) kiana-tui::regression_review_fixes osc_hex_channels_round_once_like_js
        PASS [   0.016s] ( 933/1439) kiana-tui::regression_review_fixes well_formed_osc8_sequences_are_still_recognized
        PASS [   0.016s] ( 934/1439) kiana-tui::regression_review_fixes short_osc_hex_channels_normalize_by_bit_width
        PASS [   0.018s] ( 935/1439) kiana-tui::regression_review_fixes unicode_17_cjk_code_points_break_like_the_rest
        PASS [   0.017s] ( 936/1439) kiana-tui::regression_review_fixes wrap_counts_unicode_17_cjk_code_points_as_full_width
        PASS [   0.010s] ( 937/1439) kiana-tui::regression_sigwinch_kill_eacces preserves_other_error_codes
        PASS [   0.009s] ( 938/1439) kiana-tui::regression_slice_by_column_ansi_order does_not_leak_color_into_text_after_a_highlighted_token
        PASS [   0.012s] ( 939/1439) kiana-tui::regression_sigwinch_kill_eacces does_not_call_kill_on_win32
        PASS [   0.013s] ( 940/1439) kiana-tui::regression_sigwinch_kill_eacces does_not_throw_when_kill_returns_eacces_for_self_signal
        PASS [   0.008s] ( 941/1439) kiana-tui::regression_word_segmentation double_underscore_is_word_like_and_single_is_not
        PASS [   0.010s] ( 942/1439) kiana-tui::regression_word_segmentation cjk_and_latin_break_apart
        PASS [   0.010s] ( 943/1439) kiana-tui::regression_slice_by_column_ansi_order keeps_a_reset_at_the_slice_start_after_earlier_style_codes
        PASS [   0.010s] ( 944/1439) kiana-tui::regression_word_segmentation cjk_words_come_from_the_dictionary
        PASS [   0.008s] ( 945/1439) kiana-tui::regression_word_segmentation hangul_syllable_with_combining_mark_is_not_word_like
        PASS [   0.008s] ( 946/1439) kiana-tui::regression_word_segmentation hangul_syllable_plus_mark_splits_from_a_following_syllable
        PASS [   0.009s] ( 947/1439) kiana-tui::regression_word_segmentation flag_emoji_segments_are_not_word_like
        PASS [   0.009s] ( 948/1439) kiana-tui::regression_word_segmentation katakana_words_with_prolonged_sound_mark_stay_whole
        PASS [   0.008s] ( 949/1439) kiana-tui::regression_word_segmentation lao_runs_follow_the_lao_min_word_span
        PASS [   0.009s] ( 950/1439) kiana-tui::regression_word_segmentation mid_letters_break_around_cjk_and_mixed_word_classes
        PASS [   0.009s] ( 951/1439) kiana-tui::regression_word_segmentation marks_take_the_following_prolonged_sound_mark_with_them
        PASS [   0.009s] ( 952/1439) kiana-tui::regression_word_segmentation prolonged_sound_mark_starts_a_cjk_run_when_no_unhandled_engine_intervenes
        PASS [   0.008s] ( 953/1439) kiana-tui::regression_word_segmentation short_thai_runs_are_not_subdivided
        PASS [   0.009s] ( 954/1439) kiana-tui::regression_word_segmentation punctuation_and_whitespace_are_not_word_like
        PASS [   0.008s] ( 955/1439) kiana-tui::regression_word_segmentation sa_scripts_merge_with_latin_and_digits
        PASS [   0.008s] ( 956/1439) kiana-tui::regression_word_segmentation thai_dictionary_words_are_segmented
        PASS [   0.008s] ( 957/1439) kiana-tui::regression_word_segmentation thai_with_combining_mark_and_latin_is_one_word_like_segment
        PASS [   0.008s] ( 958/1439) kiana-tui::regression_word_segmentation unhandled_state_is_per_segment_call_and_skips_tiny_rule_segments
        PASS [   0.009s] ( 959/1439) kiana-tui::regression_word_segmentation underscore_and_mid_letters_join_word_runs
        PASS [   0.008s] ( 960/1439) kiana-tui::regression_word_segmentation thai_words_split_where_the_rule_and_dictionary_engines_agree
        PASS [   0.008s] ( 961/1439) kiana-tui::sanitizer only_allows_valid_hyperlinks
        PASS [   0.009s] ( 962/1439) kiana-tui::render_safety terminal_title_and_notification_contain_only_their_own_control_sequences
        PASS [   0.012s] ( 963/1439) kiana-tui::render_safety generated_control_sequences_cannot_escape_the_allowlist
        PASS [   0.008s] ( 964/1439) kiana-tui::sanitizer truncates_each_line_on_a_utf8_boundary_and_closes_style
        PASS [   0.008s] ( 965/1439) kiana-tui::sanitizer strips_terminal_controls_and_bidi
        PASS [   0.008s] ( 966/1439) kiana-tui::sanitizer only_allows_valid_sgr_and_balances_styles
        PASS [   0.008s] ( 967/1439) kiana-tui::select_list description_of_only_next_line_is_kept
        PASS [   0.008s] ( 968/1439) kiana-tui::select_list description_of_only_bom_is_dropped
        PASS [   0.008s] ( 969/1439) kiana-tui::select_list allows_overriding_primary_truncation_while_preserving_description_alignment
        PASS [   0.009s] ( 970/1439) kiana-tui::select_list keeps_descriptions_aligned_when_the_primary_text_is_truncated
        PASS [   0.009s] ( 971/1439) kiana-tui::select_list ignores_hover_and_clicks_visible_rows_after_scrolling
        PASS [   0.012s] ( 972/1439) kiana-tui::select_list keeps_descriptions_that_become_non_empty_after_normalization
        PASS [   0.008s] ( 973/1439) kiana-tui::select_list selects_and_activates_list_rows
        PASS [   0.009s] ( 974/1439) kiana-tui::select_list normalizes_multiline_descriptions_to_single_line
        PASS [   0.011s] ( 975/1439) kiana-tui::select_list treats_whitespace_only_descriptions_as_absent
        PASS [   0.009s] ( 976/1439) kiana-tui::select_list uses_the_configured_minimum_primary_column_width
        PASS [   0.010s] ( 977/1439) kiana-tui::select_list uses_the_configured_maximum_primary_column_width
        PASS [   0.009s] ( 978/1439) kiana-tui::settings_list activates_settings_rows
        PASS [   0.010s] ( 979/1439) kiana-tui::settings_list includes_spaces_in_an_active_search_instead_of_changing_the_selected_setting
        PASS [   0.012s] ( 980/1439) kiana-tui::settings_list ignores_hover_and_clicks_visible_settings_rows_after_scrolling
        PASS [   0.012s] ( 981/1439) kiana-tui::settings_list keeps_space_as_a_change_shortcut_before_a_search_query_is_entered
        PASS [   0.011s] ( 982/1439) kiana-tui::settings_list keeps_the_settings_list_usable_when_a_click_in_its_submenu_closes_it
        PASS [   0.011s] ( 983/1439) kiana-tui::settings_list submenu_done_runs_on_change_synchronously_inside_handle_input
        PASS [   0.010s] ( 984/1439) kiana-tui::settings_list truncates_long_rows_with_the_default_ellipsis
        PASS [   0.008s] ( 985/1439) kiana-tui::settings_list truncates_rows_and_hints_with_the_default_ellipsis
        PASS [   0.009s] ( 986/1439) kiana-tui::settings_list truncates_the_no_matching_settings_message_with_the_default_ellipsis
        PASS [   0.010s] ( 987/1439) kiana-tui::stdin_buffer buffers_incomplete_csi_sequence
        PASS [   0.011s] ( 988/1439) kiana-tui::stdin_buffer buffers_incomplete_mouse_sgr_sequence
        PASS [   0.013s] ( 989/1439) kiana-tui::stdin_buffer buffers_incomplete_old_style_mouse_sequence
        PASS [   0.012s] ( 990/1439) kiana-tui::stdin_buffer buffers_split_across_many_chunks
        PASS [   0.010s] ( 991/1439) kiana-tui::stdin_buffer clears_buffer_on_destroy
        PASS [   0.016s] ( 992/1439) kiana-tui::stdin_buffer clears_buffered_content_without_emitting
        PASS [   0.013s] ( 993/1439) kiana-tui::stdin_buffer clears_pending_timeouts_on_destroy
        PASS [   0.011s] ( 994/1439) kiana-tui::stdin_buffer discards_a_canceled_reply_without_swallowing_subsequent_input
        PASS [   0.010s] ( 995/1439) kiana-tui::stdin_buffer drops_raw_duplicate_character_after_matching_kitty_printable_sequence
        PASS [   0.011s] ( 996/1439) kiana-tui::stdin_buffer does_not_apply_the_sequence_timeout_to_a_lone_esc
        PASS [   0.014s] ( 997/1439) kiana-tui::stdin_buffer drops_raw_duplicate_character_after_matching_kitty_printable_sequence_across_chunks
        PASS [   0.010s] ( 998/1439) kiana-tui::stdin_buffer emits_a_non_bmp_character_as_one_scalar_event
        PASS [   0.011s] ( 999/1439) kiana-tui::stdin_buffer emits_flushed_data_via_timeout
        PASS [   0.010s] (1000/1439) kiana-tui::stdin_buffer emits_paste_event_for_complete_bracketed_paste
        PASS [   0.011s] (1001/1439) kiana-tui::stdin_buffer flushes_a_lone_esc_as_escape_when_cr_arrives_after_the_timeout
        PASS [   0.011s] (1002/1439) kiana-tui::stdin_buffer flushes_a_lone_escape_promptly_with_the_longer_default_sequence_timeout
        PASS [   0.012s] (1003/1439) kiana-tui::stdin_buffer flushes_incomplete_sequence_after_timeout
        PASS [   0.009s] (1004/1439) kiana-tui::stdin_buffer flushes_incomplete_sequences
        PASS [   0.010s] (1005/1439) kiana-tui::stdin_buffer handles_batched_kitty_press_and_release
        PASS [   0.012s] (1006/1439) kiana-tui::stdin_buffer handles_buffer_input
        PASS [   0.011s] (1007/1439) kiana-tui::stdin_buffer handles_characters_followed_by_escape_sequence
        PASS [   0.009s] (1008/1439) kiana-tui::stdin_buffer handles_empty_input
        PASS [   0.010s] (1009/1439) kiana-tui::stdin_buffer handles_kitty_csi_u_press_events
        PASS [   0.011s] (1010/1439) kiana-tui::stdin_buffer handles_escape_sequence_followed_by_characters
        PASS [   0.015s] (1011/1439) kiana-tui::stdin_buffer handles_kitty_arrow_keys_with_event_type
        PASS [   0.011s] (1012/1439) kiana-tui::stdin_buffer handles_kitty_functional_keys_with_event_type
        PASS [   0.011s] (1013/1439) kiana-tui::stdin_buffer handles_kitty_csi_u_release_events
        PASS [   0.011s] (1014/1439) kiana-tui::stdin_buffer handles_lone_escape_character_with_explicit_flush
        PASS [   0.010s] (1015/1439) kiana-tui::stdin_buffer handles_lone_escape_character_with_timeout
        PASS [   0.013s] (1016/1439) kiana-tui::stdin_buffer handles_mouse_press_event
        PASS [   0.018s] (1017/1439) kiana-tui::stdin_buffer handles_mouse_move_event
        PASS [   0.011s] (1018/1439) kiana-tui::stdin_buffer handles_mouse_release_event
        PASS [   0.011s] (1019/1439) kiana-tui::stdin_buffer handles_multiple_batched_kitty_events
        PASS [   0.012s] (1020/1439) kiana-tui::stdin_buffer handles_multiple_complete_sequences
        PASS [   0.013s] (1021/1439) kiana-tui::stdin_buffer handles_multiple_mouse_events
        PASS [   0.010s] (1022/1439) kiana-tui::stdin_buffer handles_old_style_mouse_sequence
        PASS [   0.008s] (1023/1439) kiana-tui::stdin_buffer handles_paste_arriving_in_chunks
        PASS [   0.015s] (1024/1439) kiana-tui::stdin_buffer handles_partial_sequence_with_preceding_characters
        PASS [   0.011s] (1025/1439) kiana-tui::stdin_buffer handles_paste_with_input_before_and_after
        PASS [   0.010s] (1026/1439) kiana-tui::stdin_buffer handles_paste_with_newlines
        PASS [   0.011s] (1027/1439) kiana-tui::stdin_buffer handles_paste_with_unicode
        PASS [   0.015s] (1028/1439) kiana-tui::stdin_buffer handles_plain_characters_mixed_with_kitty_sequences
        PASS [   0.013s] (1029/1439) kiana-tui::stdin_buffer handles_rapid_typing_simulation_with_kitty_protocol
        PASS [   0.016s] (1030/1439) kiana-tui::stdin_buffer handles_split_mouse_events
        PASS [   0.015s] (1031/1439) kiana-tui::stdin_buffer handles_unicode_characters
        PASS [   0.011s] (1032/1439) kiana-tui::stdin_buffer handles_very_long_sequences
        PASS [   0.014s] (1033/1439) kiana-tui::stdin_buffer keeps_an_osc_reply_buffered_across_multiple_expired_sequence_timeouts
        PASS [   0.014s] (1034/1439) kiana-tui::stdin_buffer keeps_fragmented_mouse_sequences_buffered_across_delayed_chunks_by_default
        PASS [   0.017s] (1035/1439) kiana-tui::stdin_buffer keeps_delayed_replies_intact_at_every_split_after_their_header
        PASS [   0.011s] (1036/1439) kiana-tui::stdin_buffer keeps_non_matching_plain_character_after_kitty_printable_sequence
        PASS [   0.013s] (1037/1439) kiana-tui::stdin_buffer keeps_raw_character_after_modified_kitty_printable_sequence
        PASS [   0.012s] (1038/1439) kiana-tui::stdin_buffer merges_esc_and_cr_split_across_chunks_within_a_larger_timeout
        PASS [   0.011s] (1039/1439) kiana-tui::stdin_buffer passes_through_complete_arrow_key_sequences
        PASS [   0.014s] (1040/1439) kiana-tui::stdin_buffer passes_through_complete_function_key_sequences
        PASS [   0.011s] (1041/1439) kiana-tui::stdin_buffer passes_through_meta_key_sequences
        PASS [   0.013s] (1042/1439) kiana-tui::stdin_buffer passes_through_complete_mouse_sgr_sequences
        PASS [   0.010s] (1043/1439) kiana-tui::stdin_buffer passes_through_regular_characters_immediately
        PASS [   0.014s] (1044/1439) kiana-tui::stdin_buffer passes_through_ss3_sequences
        PASS [   0.015s] (1045/1439) kiana-tui::stdin_buffer passes_through_multiple_regular_characters
        PASS [   0.013s] (1046/1439) kiana-tui::stdin_buffer recognizes_a_reply_header_assembled_within_the_ambiguous_input_timeout
        PASS [   0.013s] (1047/1439) kiana-tui::stdin_buffer recovers_batched_legacy_alt_input_within_the_sequence_timeout
        PASS [   0.015s] (1048/1439) kiana-tui::stdin_buffer recovers_from_an_unterminated_reply_when_a_new_escape_sequence_arrives
        PASS [   0.013s] (1049/1439) kiana-tui::stdin_buffer returns_empty_array_if_nothing_to_flush
        PASS [   0.011s] (1050/1439) kiana-tui::stdin_buffer splits_esc_esc_csi_with_no_modifier
        PASS [   0.013s] (1051/1439) kiana-tui::stdin_buffer splits_esc_esc_csi_into_standalone_esc_and_the_csi_sequence
        PASS [   0.013s] (1052/1439) kiana-tui::stdin_buffer still_emits_esc_esc_as_a_single_sequence_when_not_followed_by_a_new_escape
        PASS [   0.011s] (1053/1439) kiana-tui::tab_width keeps_overlay_segment_widths_consistent_with_visible_width
        PASS [   0.013s] (1054/1439) kiana-tui::stdin_buffer still_times_out_bare_string_introducers_as_alt_keys
        PASS [   0.012s] (1055/1439) kiana-tui::tab_width keeps_slice_helper_widths_consistent_with_visible_width
        PASS [   0.008s] (1056/1439) kiana-tui::tab_width keeps_tabs_inside_terminal_control_sequences_byte_identical
        PASS [   0.011s] (1057/1439) kiana-tui::tab_width keeps_tab_containing_overlays_on_one_physical_terminal_row
        PASS [   0.010s] (1058/1439) kiana-tui::terminal defaults_to_100ms_over_ssh
        PASS [   0.012s] (1059/1439) kiana-tui::terminal activates_kitty_mode_for_non_zero_negotiated_flags
        PASS [   0.015s] (1060/1439) kiana-tui::terminal defaults_to_10ms_otherwise
        PASS [   0.021s] (1061/1439) kiana-tui::terminal drain_input_disables_kitty_and_restores_the_input_handler
        PASS [   0.012s] (1062/1439) kiana-tui::terminal env_dimensions_map_js_numbers_onto_usize
        PASS [   0.009s] (1063/1439) kiana-tui::terminal falls_back_to_columns_and_lines_before_default_dimensions
        PASS [   0.039s] (1064/1439) kiana-tui::terminal drain_input_stops_after_the_idle_window
        PASS [   0.049s] (1065/1439) kiana-tui::terminal drain_input_honors_the_maximum_duration
        PASS [   0.012s] (1066/1439) kiana-tui::terminal falls_back_to_modify_other_keys_for_device_attributes_without_kitty_flags
        PASS [   0.012s] (1067/1439) kiana-tui::terminal falls_back_to_modify_other_keys_for_zero_kitty_flags
        PASS [   0.012s] (1068/1439) kiana-tui::terminal forwards_device_attributes_replies_that_answer_other_queries
        PASS [   0.009s] (1069/1439) kiana-tui::terminal ignores_invalid_kiana_tui_esc_timeout_values
        PASS [   0.011s] (1070/1439) kiana-tui::terminal forwards_normal_input_while_waiting_for_kitty_response
        PASS [   0.009s] (1071/1439) kiana-tui::terminal leaves_apple_terminal_return_unchanged_when_shift_is_not_pressed
        PASS [   0.009s] (1072/1439) kiana-tui::terminal leaves_non_return_input_unchanged
        PASS [   0.011s] (1073/1439) kiana-tui::terminal leaves_non_apple_terminal_return_unchanged_when_shift_is_pressed
        PASS [   0.009s] (1074/1439) kiana-tui::terminal leaves_return_unchanged_when_native_shift_detection_is_disabled
        PASS [   0.011s] (1075/1439) kiana-tui::terminal leaves_non_return_input_unchanged_in_apple_terminal_normalization
        PASS [   0.011s] (1076/1439) kiana-tui::terminal leaves_return_unchanged_when_shift_is_not_pressed
        PASS [   0.011s] (1077/1439) kiana-tui::terminal parses_keyboard_protocol_negotiation_sequences
        PASS [   0.012s] (1078/1439) kiana-tui::terminal program_status::clears_the_status_on_stop_and_reports_it_again_after_restart
        PASS [   0.012s] (1079/1439) kiana-tui::terminal program_status::does_not_let_a_da_reply_from_before_a_restart_end_the_new_query
        PASS [   0.018s] (1080/1439) kiana-tui::terminal program_status::skips_the_query_when_kiana_program_status_is_set
        PASS [   0.022s] (1081/1439) kiana-tui::terminal program_status::reports_nothing_when_da_arrives_first_and_swallows_late_replies
        PASS [   0.024s] (1082/1439) kiana-tui::terminal program_status::reports_the_latest_status_once_the_terminal_answers_the_query_before_da
        PASS [   0.009s] (1083/1439) kiana-tui::terminal queries_kitty_mode_before_enabling_modify_other_keys_fallback
        PASS [   0.010s] (1084/1439) kiana-tui::terminal resolve_escape_timeout_reads_the_process_environment
        PASS [   0.013s] (1085/1439) kiana-tui::terminal restore_on_exit_writes_the_mode_resets_between_before_and_after
        PASS [   0.009s] (1086/1439) kiana-tui::terminal returns_the_configured_number_without_truncating_or_clamping
        PASS [   0.009s] (1087/1439) kiana-tui::terminal rewrites_apple_terminal_return_to_csi_u_shift_enter_when_shift_is_pressed
        PASS [   0.014s] (1088/1439) kiana-tui::terminal rewrites_return_to_csi_u_shift_enter_when_native_shift_detection_is_enabled_and_shift_is_pressed
        PASS [   0.014s] (1089/1439) kiana-tui::terminal tracks_split_kitty_confirmation
        PASS [   0.015s] (1090/1439) kiana-tui::terminal treats_an_empty_ssh_environment_variable_as_unset
        PASS [   0.009s] (1091/1439) kiana-tui::terminal uses_kiana_tui_esc_timeout_when_configured
        PASS [   0.009s] (1092/1439) kiana-tui::terminal writes_a_valid_osc_9_4_clear_sequence
        PASS [   0.016s] (1093/1439) kiana-tui::terminal write_log_records_only_the_public_write
        PASS [   0.011s] (1094/1439) kiana-tui::terminal_colors consumes_delayed_ghostty_color_fragments_without_typing_their_tail_or_opening_the_editor
        PASS [   0.009s] (1095/1439) kiana-tui::terminal_colors parses_color_scheme_reports
        PASS [   0.010s] (1096/1439) kiana-tui::terminal_colors parses_osc_4_replies_that_carry_two_separators
        PASS [   0.012s] (1097/1439) kiana-tui::terminal_colors parses_osc_10_11_and_4_replies
        PASS [   0.010s] (1098/1439) kiana-tui::terminal_colors queries_all_colors_in_one_write_and_consumes_the_replies
        PASS [   0.013s] (1099/1439) kiana-tui::terminal_colors reports_late_replies_after_a_timeout_and_consumes_them_until_da1
        PASS [   0.012s] (1100/1439) kiana-tui::terminal_colors resolves_on_da1_with_the_replies_that_arrived_in_query_order
        PASS [   0.010s] (1101/1439) kiana-tui::terminal_image detect_capabilities::applies_and_clears_programmatic_overrides
        PASS [   0.010s] (1102/1439) kiana-tui::terminal_image detect_capabilities::bypasses_the_tmux_probe_when_hyperlinks_are_overridden
        PASS [   0.015s] (1103/1439) kiana-tui::terminal_image detect_capabilities::applies_environment_overrides
        PASS [   0.010s] (1104/1439) kiana-tui::terminal_image detect_capabilities::checks_tmux_capability_when_term_starts_with_tmux
        PASS [   0.011s] (1105/1439) kiana-tui::terminal_image detect_capabilities::defaults_to_hyperlinks_false_for_unknown_terminals
        PASS [   0.010s] (1106/1439) kiana-tui::terminal_image detect_capabilities::detects_truecolor_from_direct_color_term_values
        PASS [   0.009s] (1107/1439) kiana-tui::terminal_image detect_capabilities::disables_hyperlinks_under_tmux_when_the_client_does_not_forward_them
        PASS [   0.009s] (1108/1439) kiana-tui::terminal_image detect_capabilities::disables_images_for_warp_inside_tmux
        PASS [   0.654s] (1109/1439) kiana-tui::render_safety plain_and_markdown_components_remove_unsafe_sequences
        PASS [   0.009s] (1110/1439) kiana-tui::terminal_image detect_capabilities::does_not_disable_ghostty_images_solely_because_cmux_is_present
        PASS [   0.009s] (1111/1439) kiana-tui::terminal_image detect_capabilities::does_not_inherit_windows_terminal_truecolor_through_tmux
        PASS [   0.009s] (1112/1439) kiana-tui::terminal_image detect_capabilities::enables_hyperlinks_and_kitty_images_for_herdr
        PASS [   0.010s] (1113/1439) kiana-tui::terminal_image detect_capabilities::enables_alacritty_capabilities_for_zed
        PASS [   0.011s] (1114/1439) kiana-tui::terminal_image detect_capabilities::enables_hyperlinks_for_ghostty
        PASS [   0.009s] (1115/1439) kiana-tui::terminal_image detect_capabilities::enables_hyperlinks_for_kitty
        PASS [   0.010s] (1116/1439) kiana-tui::terminal_image detect_capabilities::enables_hyperlinks_for_iterm2
        PASS [   0.014s] (1117/1439) kiana-tui::terminal_image detect_capabilities::enables_hyperlinks_for_vscode
        PASS [   0.011s] (1118/1439) kiana-tui::terminal_image detect_capabilities::enables_hyperlinks_for_wezterm
        PASS [   0.012s] (1119/1439) kiana-tui::terminal_image detect_capabilities::enables_hyperlinks_under_tmux_when_the_client_forwards_them
        PASS [   0.009s] (1120/1439) kiana-tui::terminal_image detect_capabilities::enables_hyperlinks_without_images_for_rex
        PASS [   0.008s] (1121/1439) kiana-tui::terminal_image detect_capabilities::enables_images_and_hyperlinks_for_warp_via_warp_session_id
        PASS [   0.012s] (1122/1439) kiana-tui::terminal_image detect_capabilities::enables_images_and_hyperlinks_for_warp_via_term_program
        PASS [   0.011s] (1123/1439) kiana-tui::terminal_image detect_capabilities::enables_images_and_hyperlinks_for_warp_via_warp_terminal_session_uuid
        PASS [   0.010s] (1124/1439) kiana-tui::terminal_image detect_capabilities::enables_truecolor_and_hyperlinks_for_windows_terminal_outside_multiplexers
        PASS [   0.009s] (1125/1439) kiana-tui::terminal_image detect_capabilities::enables_truecolor_without_hyperlinks_for_jetbrains_terminal
        PASS [   0.008s] (1126/1439) kiana-tui::terminal_image detect_capabilities::forces_hyperlinks_false_when_term_starts_with_screen
        PASS [   0.008s] (1127/1439) kiana-tui::terminal_image detect_capabilities::get_capabilities_caches_and_resets
        PASS [   0.010s] (1128/1439) kiana-tui::terminal_image detect_capabilities::get_capabilities_honors_hyperlinks_override_without_probing
        PASS [   0.008s] (1129/1439) kiana-tui::terminal_image detect_capabilities::preserves_auto_detection_for_auto_environment_overrides
        PASS [   0.008s] (1130/1439) kiana-tui::terminal_image detect_capabilities::trusts_explicit_truecolor_hints_through_tmux
        PASS [   0.012s] (1131/1439) kiana-tui::terminal_image golden::base64_lenient_decode_matches_node
        PASS [   0.232s] (1132/1439) kiana-tui::terminal replays_buffered_csi_prefix_input_when_it_is_not_a_kitty_response
        PASS [   0.012s] (1133/1439) kiana-tui::terminal_image golden::dimension_headers_match_ts
        PASS [   0.015s] (1134/1439) kiana-tui::terminal_image golden::encode_iterm2_matches_ts
        PASS [   0.016s] (1135/1439) kiana-tui::terminal_image golden::encode_kitty_chunk_boundaries_match_ts_bytes
        PASS [   0.013s] (1136/1439) kiana-tui::terminal_image golden::encode_kitty_matches_ts
        PASS [   0.045s] (1137/1439) kiana-tui::terminal_image golden::calculate_image_cell_size_matches_ts
        PASS [   0.011s] (1138/1439) kiana-tui::terminal_image golden::hyperlink_and_is_image_line_match_ts
        PASS [   0.047s] (1139/1439) kiana-tui::terminal_image golden::calculate_image_rows_matches_ts
        PASS [   0.011s] (1140/1439) kiana-tui::terminal_image golden::image_dimension_dispatch_matches_ts
        PASS [   0.010s] (1141/1439) kiana-tui::terminal_image golden::image_fallback_home_independent_cases_match_ts
        PASS [   0.009s] (1142/1439) kiana-tui::terminal_image golden::max_kitty_image_rows_is_monotonic
        PASS [   0.013s] (1143/1439) kiana-tui::terminal_image golden::kitty_placement_and_crop_match_ts
        PASS [   0.009s] (1144/1439) kiana-tui::terminal_image image_cell_sizing::chooses_thin_kitty_widths_by_proportions_while_keeping_at_least_one_column
        PASS [   0.011s] (1145/1439) kiana-tui::terminal_image golden::unregistered_kitty_lines_match_ts
        PASS [   0.009s] (1146/1439) kiana-tui::terminal_image image_cell_sizing::keeps_height_limited_kitty_columns_reservations_and_crop_metadata_consistent
        PASS [   0.007s] (1147/1439) kiana-tui::terminal_image image_cell_sizing::keeps_iterm2s_ceiling_width_when_height_limited
        PASS [   0.008s] (1148/1439) kiana-tui::terminal_image image_cell_sizing::keeps_iterm2s_ceiling_based_reserved_lines_and_cursor_offset
        PASS [   0.021s] (1149/1439) kiana-tui::terminal_image golden::path_to_file_url_windows_matches_node_golden
        PASS [   0.009s] (1150/1439) kiana-tui::terminal_image image_cell_sizing::keeps_kitty_placement_reserved_lines_and_cropping_metadata_consistent_across_width_changes
        PASS [   0.009s] (1151/1439) kiana-tui::terminal_image image_fallback::empty_home_does_not_shorten_paths
        PASS [   0.009s] (1152/1439) kiana-tui::terminal_image image_cell_sizing::keeps_the_ceiling_placement_when_rounding_down_would_increase_distortion
        PASS [   0.009s] (1153/1439) kiana-tui::terminal_image image_cell_sizing::reserves_at_least_one_kitty_row_for_thin_images
        PASS [   0.009s] (1154/1439) kiana-tui::terminal_image image_fallback::leaves_bare_basenames_unchanged_and_does_not_hyperlink_them
        PASS [   0.008s] (1155/1439) kiana-tui::terminal_image image_fallback::omits_filename_segment_when_not_provided
        PASS [   0.008s] (1156/1439) kiana-tui::terminal_image image_fallback::shortens_home_prefixed_absolute_paths_without_hyperlinks
        PASS [   0.010s] (1157/1439) kiana-tui::terminal_image image_fallback::wraps_shortened_absolute_paths_in_osc_8_file_links_when_hyperlinks_are_enabled
        PASS [   0.009s] (1158/1439) kiana-tui::terminal_image includes_the_decoded_payload_size_in_osc_1337_metadata
        PASS [   0.008s] (1159/1439) kiana-tui::terminal_image is_image_line::should_detect_image_in_line_with_multiple_text_and_image_segments
        PASS [   0.010s] (1160/1439) kiana-tui::terminal_image is_image_line::should_detect_image_sequences_when_terminal_doesnt_support_images
        PASS [   0.012s] (1161/1439) kiana-tui::terminal_image is_image_line::should_detect_image_sequences_in_very_long_lines_304k_chars
        PASS [   0.008s] (1162/1439) kiana-tui::terminal_image is_image_line::should_detect_image_sequences_with_ansi_codes_after_them
        PASS [   0.009s] (1163/1439) kiana-tui::terminal_image is_image_line::should_detect_image_sequences_with_ansi_codes_before_them
        PASS [   0.007s] (1164/1439) kiana-tui::terminal_image is_image_line::should_detect_images_when_line_has_both_kitty_and_iterm2_sequences
        PASS [   0.009s] (1165/1439) kiana-tui::terminal_image is_image_line::should_detect_iterm2_image_escape_sequence_at_end_of_line
        PASS [   0.010s] (1166/1439) kiana-tui::terminal_image is_image_line::should_detect_iterm2_image_escape_sequence_at_start_of_line
        PASS [   0.011s] (1167/1439) kiana-tui::terminal_image is_image_line::should_detect_iterm2_image_escape_sequence_in_middle_of_long_line
        PASS [   0.009s] (1168/1439) kiana-tui::terminal_image is_image_line::should_detect_iterm2_image_escape_sequence_with_text_before_it
        PASS [   0.007s] (1169/1439) kiana-tui::terminal_image is_image_line::should_detect_kitty_image_escape_sequence_at_start_of_line
        PASS [   0.008s] (1170/1439) kiana-tui::terminal_image is_image_line::should_detect_kitty_image_escape_sequence_with_padding
        PASS [   0.009s] (1171/1439) kiana-tui::terminal_image is_image_line::should_detect_kitty_image_escape_sequence_with_text_before_it
        PASS [   0.009s] (1172/1439) kiana-tui::terminal_image is_image_line::should_not_detect_images_in_empty_lines
        PASS [   0.010s] (1173/1439) kiana-tui::terminal_image is_image_line::should_detect_minimal_iterm2_image_escape_sequence
        PASS [   0.010s] (1174/1439) kiana-tui::terminal_image is_image_line::should_not_detect_images_in_lines_with_cursor_movement_codes
        PASS [   0.008s] (1175/1439) kiana-tui::terminal_image is_image_line::should_not_detect_images_in_lines_with_newlines_only
        PASS [   0.008s] (1176/1439) kiana-tui::terminal_image is_image_line::should_not_detect_images_in_lines_with_partial_iterm2_sequences
        PASS [   0.011s] (1177/1439) kiana-tui::terminal_image is_image_line::should_not_detect_images_in_lines_with_only_ansi_codes
        PASS [   0.008s] (1178/1439) kiana-tui::terminal_image is_image_line::should_not_detect_images_in_lines_with_partial_kitty_sequences
        PASS [   0.010s] (1179/1439) kiana-tui::terminal_image is_image_line::should_not_detect_images_in_plain_text_lines
        PASS [   0.010s] (1180/1439) kiana-tui::terminal_image is_image_line::should_not_falsely_detect_image_in_line_with_file_path_containing_keywords
        PASS [   0.008s] (1181/1439) kiana-tui::terminal_image kitty_image_cursor_movement::can_request_no_terminal_side_cursor_movement
        PASS [   0.012s] (1182/1439) kiana-tui::terminal_image kitty_image_cursor_movement::can_opt_render_image_into_no_terminal_side_cursor_movement
        PASS [   0.009s] (1183/1439) kiana-tui::terminal_image kitty_image_cursor_movement::creates_placement_only_commands_for_uploaded_and_cropped_images
        PASS [   0.008s] (1184/1439) kiana-tui::terminal_image kitty_image_cursor_movement::honors_max_height_cells_by_reducing_rendered_width
        PASS [   0.010s] (1185/1439) kiana-tui::terminal_image kitty_image_cursor_movement::kitty_control_parsing_edge_cases_match_ts
        PASS [   0.008s] (1186/1439) kiana-tui::terminal_image kitty_image_cursor_movement::preserves_render_images_default_terminal_side_cursor_movement
        PASS [   0.009s] (1187/1439) kiana-tui::terminal_image kitty_image_cursor_movement::reads_explicit_placement_rows_without_registered_metadata
        PASS [   0.008s] (1188/1439) kiana-tui::terminal_image kitty_image_cursor_movement::registers_metadata_and_crops_a_partially_visible_placement
        PASS [   0.011s] (1189/1439) kiana-tui::terminal_image kitty_image_cursor_movement::suppresses_kitty_replies_for_delete_commands
        PASS [   0.010s] (1190/1439) kiana-tui::terminal_image module_surface::base64_decode_matches_node
        PASS [   0.012s] (1191/1439) kiana-tui::terminal_image module_surface::allocate_image_id_stays_in_js_range
        PASS [   0.010s] (1192/1439) kiana-tui::terminal_image module_surface::cell_dimensions_default_to_9x18
        PASS [   0.012s] (1193/1439) kiana-tui::terminal_image module_surface::dimension_header_and_iterm2_edge_cases_match_ts
        PASS [   0.008s] (1194/1439) kiana-tui::terminal_image module_surface::image_protocol_literals
        PASS [   0.009s] (1195/1439) kiana-tui::terminal_image module_surface::empty_filename_is_treated_as_absent
        PASS [   0.008s] (1196/1439) kiana-tui::terminal_image module_surface::image_sizing_default_argument_forms_match_ts
        PASS [   0.007s] (1197/1439) kiana-tui::terminal_image module_surface::kitty_placement_rows_use_js_parse_int_semantics
        PASS [   0.008s] (1198/1439) kiana-tui::terminal_image module_surface::malformed_windows_unc_paths_degrade_to_readable_fallback
        PASS [   0.007s] (1199/1439) kiana-tui::terminal_image module_surface::render_image_defaults_match_ts
        PASS [   0.008s] (1200/1439) kiana-tui::terminal_image module_surface::path_to_file_url_windows_matches_node
        PASS [   0.010s] (1201/1439) kiana-tui::terminal_image module_surface::path_to_file_url_matches_node
        PASS [   0.008s] (1202/1439) kiana-tui::terminal_image module_surface::render_image_returns_none_without_image_support
        PASS [   0.008s] (1203/1439) kiana-tui::terminal_image module_surface::terminal_color_mode_default_derives_from_cached_capabilities
        PASS [   0.010s] (1204/1439) kiana-tui::terminal_image module_surface::set_capability_overrides_is_idempotent
        PASS [   0.010s] (1205/1439) kiana-tui::terminal_image module_surface::terminal_color_mode_follows_true_color
        PASS [   0.009s] (1206/1439) kiana-tui::terminal_image module_surface::tmux_probe_never_panics
        PASS [   0.008s] (1207/1439) kiana-tui::terminal_image works_with_empty_text
        PASS [   0.019s] (1208/1439) kiana-tui::terminal_image preserves_ansi_styling_inside_the_hyperlink
        PASS [   0.010s] (1209/1439) kiana-tui::terminal_image works_with_file_uris
        PASS [   0.010s] (1210/1439) kiana-tui::terminal_image wraps_text_in_osc_8_open_and_close_sequences
        PASS [   0.010s] (1211/1439) kiana-tui::terminal_restore guard_restores_terminal_on_panic
        PASS [   0.009s] (1212/1439) kiana-tui::terminal_restore pty::panic_child
        PASS [   0.011s] (1213/1439) kiana-tui::terminal_restore pty::panic_restores_original_termios_on_a_pty
        PASS [   0.010s] (1214/1439) kiana-tui::terminal_restore restores_display_and_handles_broken_pipe
        PASS [   0.010s] (1215/1439) kiana-tui::text_component_trim bom_is_js_whitespace
        PASS [   0.009s] (1216/1439) kiana-tui::text_component_trim next_line_character_is_not_js_whitespace
        PASS [   0.009s] (1217/1439) kiana-tui::truncate_to_width adds_a_trailing_reset_when_truncating_without_an_ellipsis
        PASS [   0.009s] (1218/1439) kiana-tui::truncate_to_width clips_wide_ellipsis_safely_and_brackets_it_with_resets
        PASS [   0.007s] (1219/1439) kiana-tui::truncate_to_width closes_a_bel_terminated_osc_8_link_when_truncating_its_label
        PASS [   0.008s] (1220/1439) kiana-tui::truncate_to_width counts_myanmar_marks_that_terminals_allocate_cells_for
        PASS [   0.008s] (1221/1439) kiana-tui::truncate_to_width counts_indic_conjunct_spacing_code_points_within_grapheme_clusters
        PASS [   0.008s] (1222/1439) kiana-tui::truncate_to_width counts_tabs_inline_and_skips_ansi_inline
        PASS [   0.009s] (1223/1439) kiana-tui::truncate_to_width handles_malformed_ansi_escape_prefixes_without_hanging
        PASS [   0.008s] (1224/1439) kiana-tui::truncate_to_width keeps_a_contiguous_prefix_instead_of_skipping_a_wide_grapheme_and_resuming_later
        PASS [   0.008s] (1225/1439) kiana-tui::truncate_to_width keeps_cjk_and_japanese_width_accounting_unchanged
        PASS [   0.010s] (1226/1439) kiana-tui::truncate_to_width keeps_output_within_width_for_very_large_unicode_input
        PASS [   0.011s] (1227/1439) kiana-tui::truncate_to_width keeps_ordinary_combining_marks_zero_width
        PASS [   0.010s] (1228/1439) kiana-tui::truncate_to_width keeps_thai_and_lao_am_clusters_at_their_normal_cell_width
        PASS [   0.010s] (1229/1439) kiana-tui::truncate_to_width normalizes_thai_and_lao_am_vowels_only_for_terminal_output
        PASS [   0.009s] (1230/1439) kiana-tui::truncate_to_width pads_truncated_output_to_requested_width
        PASS [   0.010s] (1231/1439) kiana-tui::truncate_to_width preserves_ansi_styling_for_kept_text_and_resets_before_and_after_ellipsis
        PASS [   0.010s] (1232/1439) kiana-tui::truncate_to_width returns_the_original_text_when_it_already_fits_even_if_ellipsis_is_too_wide
        PASS [   0.015s] (1233/1439) kiana-tui::truncated_text handles_empty_text
        PASS [   0.009s] (1234/1439) kiana-tui::truncated_text handles_text_that_fits_exactly
        PASS [   0.010s] (1235/1439) kiana-tui::truncated_text pads_output_lines_to_exactly_match_width
        PASS [   0.008s] (1236/1439) kiana-tui::truncated_text pads_output_with_vertical_padding_lines_to_width
        PASS [   0.010s] (1237/1439) kiana-tui::truncated_text preserves_ansi_codes_in_output_and_pads_correctly
        PASS [   0.204s] (1238/1439) kiana-tui::terminal_image module_surface::encode_kitty_large_payload_is_linear_and_byte_identical
        PASS [   0.011s] (1239/1439) kiana-tui::truncated_text stops_at_newline_and_only_shows_first_line
        PASS [   0.008s] (1240/1439) kiana-tui::truncated_text truncates_first_line_even_with_newlines_in_text
        PASS [   0.007s] (1241/1439) kiana-tui::truncated_text truncates_long_text_and_pads_to_width
        PASS [   0.010s] (1242/1439) kiana-tui::truncated_text truncates_styled_text_and_adds_reset_code_before_ellipsis
        PASS [   0.009s] (1243/1439) kiana-tui::tui_alt_screen alt_screen_exit_restore_prefix_and_suffix
        PASS [   0.010s] (1244/1439) kiana-tui::tui_alt_screen applies_runtime_wheel_line_count_updates
        PASS [   0.009s] (1245/1439) kiana-tui::tui_alt_screen best_effort_callbacks_swallow_panics
        PASS [   0.010s] (1246/1439) kiana-tui::tui_alt_screen chains_unused_wheel_delta_to_an_outer_scroll_view
        PASS [   0.011s] (1247/1439) kiana-tui::tui_alt_screen children_is_the_mounted_child_list_and_components_can_move_between_tuis
        PASS [   0.011s] (1248/1439) kiana-tui::tui_alt_screen clears_an_active_visible_selection_on_focus_loss_and_ignores_orphan_events
        PASS [   0.012s] (1249/1439) kiana-tui::tui_alt_screen clears_stale_iterm2_image_placements_when_they_leave_the_viewport
        PASS [   0.064s] (1250/1439) kiana-tui::tui_alt_screen auto_scrollbar_hide_timer_wakes_the_host
        PASS [   0.010s] (1251/1439) kiana-tui::tui_alt_screen copies_an_active_selection_programmatically
        PASS [   0.022s] (1252/1439) kiana-tui::tui_alt_screen coalesces_slash_and_hyphen_separated_segments_for_double_click_word_selection
        PASS [   0.010s] (1253/1439) kiana-tui::tui_alt_screen copy_on_select_accessors_and_reset_text_selection
        PASS [   0.265s] (1254/1439) kiana-tui::terminal_image module_surface::tmux_probe_honours_the_deadline_with_a_lingering_grandchild
        PASS [   0.010s] (1255/1439) kiana-tui::tui_alt_screen counts_rapid_clicks_on_the_innermost_nested_mouse_region
        PASS [   0.009s] (1256/1439) kiana-tui::tui_alt_screen crops_a_kitty_image_in_a_padded_colored_box_whose_first_line_is_above_the_viewport
        PASS [   0.008s] (1257/1439) kiana-tui::tui_alt_screen crops_a_kitty_image_whose_first_line_is_above_the_viewport
        PASS [   0.009s] (1258/1439) kiana-tui::tui_alt_screen crops_a_kitty_image_whose_placeholder_rows_contain_text_when_its_first_line_is_above_the_viewport
        PASS [   0.010s] (1259/1439) kiana-tui::tui_alt_screen dispatches_clicks_to_nested_mouse_regions_without_breaking_drag_selection
        PASS [   0.010s] (1260/1439) kiana-tui::tui_alt_screen does_not_append_whitespace_to_double_click_word_highlighting
        PASS [   0.009s] (1261/1439) kiana-tui::tui_alt_screen does_not_emit_kitty_graphics_commands_or_osc_133_zones_in_iterm2
        PASS [   0.010s] (1262/1439) kiana-tui::tui_alt_screen does_not_rerender_for_handled_no_op_pointer_motion
        PASS [   0.030s] (1263/1439) kiana-tui::tui_alt_screen defers_copy_flash_until_the_async_completion_arrives
        PASS [   0.011s] (1264/1439) kiana-tui::tui_alt_screen does_not_repaint_idle_or_zero_width_selections_on_focus_loss
        PASS [   0.009s] (1265/1439) kiana-tui::tui_alt_screen empty_wezterm_pane_is_not_treated_as_wezterm
        PASS [   0.012s] (1266/1439) kiana-tui::tui_alt_screen does_not_vertically_redispatch_misses_through_horizontal_layout_containers
        PASS [   0.016s] (1267/1439) kiana-tui::tui_alt_screen does_not_treat_transcript_box_drawing_as_search_navigation_buttons
        PASS [   0.013s] (1268/1439) kiana-tui::tui_alt_screen evicts_offscreen_kitty_images_when_decoded_raster_memory_exceeds_the_cache_quota
        PASS [   0.011s] (1269/1439) kiana-tui::tui_alt_screen evicts_the_least_recently_visible_kitty_image_when_the_cache_is_full
        PASS [   0.143s] (1270/1439) kiana-tui::tui_alt_screen auto_scrolls_and_extends_a_drag_selection_held_at_the_viewport_edge
        PASS [   0.011s] (1271/1439) kiana-tui::tui_alt_screen flashes_a_specific_error_returned_by_the_injected_copy_selection_handler
        PASS [   0.010s] (1272/1439) kiana-tui::tui_alt_screen flashes_an_error_when_the_injected_copy_selection_handler_fails
        PASS [   0.010s] (1273/1439) kiana-tui::tui_alt_screen focuses_and_captures_drag_gestures_for_mouse_aware_components
        PASS [   0.014s] (1274/1439) kiana-tui::tui_alt_screen gives_viewport_keys_to_a_focused_overlay
        PASS [   0.010s] (1275/1439) kiana-tui::tui_alt_screen highlights_a_complete_whitespace_segment_during_a_word_drag
        PASS [   0.010s] (1276/1439) kiana-tui::tui_alt_screen ignores_horizontal_trackpad_wheel_events
        PASS [   0.010s] (1277/1439) kiana-tui::tui_alt_screen invalidates_overlays_with_an_explicit_layout_root
        PASS [   0.008s] (1278/1439) kiana-tui::tui_alt_screen invokes_the_right_click_paste_handler_only_on_windows_outside_vs_code
        PASS [   0.010s] (1279/1439) kiana-tui::tui_alt_screen jumps_between_osc_133_semantic_prompt_markers
        PASS [   0.011s] (1280/1439) kiana-tui::tui_alt_screen jumps_to_a_scrollbar_track_position_and_continues_dragging_from_there
        PASS [   0.010s] (1281/1439) kiana-tui::tui_alt_screen keeps_an_explicit_dock_fixed_while_the_transcript_scrolls
        PASS [   0.070s] (1282/1439) kiana-tui::tui_alt_screen flash_expiry_renders_exactly_one_frame
        PASS [   0.013s] (1283/1439) kiana-tui::tui_alt_screen keeps_the_selection_highlight_after_a_fake_cursor_cell
        PASS [   0.011s] (1284/1439) kiana-tui::tui_alt_screen keeps_viewport_scrolling_when_an_overlay_is_not_focused
        PASS [   0.022s] (1285/1439) kiana-tui::tui_alt_screen keeps_the_jump_to_end_indicator_centered_as_the_auto_scrollbar_hides_and_reappears
        PASS [   0.086s] (1286/1439) kiana-tui::tui_alt_screen flash_expiry_requests_a_frame
        PASS [   0.013s] (1287/1439) kiana-tui::tui_alt_screen leaves_the_scrollbar_visible_and_clickable_when_the_jump_to_end_indicator_spans_the_transcript
        PASS [   0.017s] (1288/1439) kiana-tui::tui_alt_screen leaves_selections_visible_without_copying_when_copy_on_select_is_disabled
        PASS [   0.021s] (1289/1439) kiana-tui::tui_alt_screen keeps_viewport_scrolling_while_transcript_search_is_focused
        PASS [   0.011s] (1290/1439) kiana-tui::tui_alt_screen lets_mouse_aware_components_consume_wheel_events_before_viewport_scrolling
        PASS [   0.013s] (1291/1439) kiana-tui::tui_alt_screen mode_viewport_marker_and_render_contract
        PASS [   0.015s] (1292/1439) kiana-tui::tui_alt_screen maps_normalized_ascii_and_unicode_search_matches_back_to_rendered_columns
        PASS [   0.012s] (1293/1439) kiana-tui::tui_alt_screen never_shows_the_jump_to_end_indicator_for_a_primary_scroll_view_without_follow_end
        PASS [   0.010s] (1294/1439) kiana-tui::tui_alt_screen overlay_render_false_suppresses_frames_and_capture_routes_drags
        PASS [   0.011s] (1295/1439) kiana-tui::tui_alt_screen opens_an_osc8_hyperlink_with_specific_or_generic_release_codes_but_not_on_drag
        PASS [   0.010s] (1296/1439) kiana-tui::tui_alt_screen pump_pending_input_dispatches_queued_terminal_input
        PASS [   0.029s] (1297/1439) kiana-tui::tui_alt_screen navigates_transcript_search_with_hoverable_arrow_buttons_and_toggles_it_with_its_shortcut
        PASS [   0.011s] (1298/1439) kiana-tui::tui_alt_screen redraws_wezterm_kitty_images_after_writes_to_covered_rows
        PASS [   0.010s] (1299/1439) kiana-tui::tui_alt_screen removing_a_focused_child_keeps_input_on_the_removed_component
        PASS [   0.013s] (1300/1439) kiana-tui::tui_alt_screen removing_an_earlier_sibling_keeps_focus_on_the_same_component
        PASS [   0.011s] (1301/1439) kiana-tui::tui_alt_screen renders_a_terminal_height_viewport_and_preserves_manual_scroll_position
        PASS [   0.010s] (1302/1439) kiana-tui::tui_alt_screen renders_transcript_search_with_a_muted_placeholder_and_right_aligned_controls
        PASS [   0.015s] (1303/1439) kiana-tui::tui_alt_screen replays_drag_and_release_to_the_innermost_nested_mouse_region
        PASS [   0.009s] (1304/1439) kiana-tui::tui_alt_screen replays_mouse_gestures_to_a_mouse_region_nested_in_an_overlay_container
        PASS [   0.009s] (1305/1439) kiana-tui::tui_alt_screen reports_consecutive_click_counts_to_component_owned_controls
        PASS [   0.014s] (1306/1439) kiana-tui::tui_alt_screen restores_keyboard_state_before_leaving_alt_mode_and_prints_the_full_document
        PASS [   0.009s] (1307/1439) kiana-tui::tui_alt_screen retains_recently_offscreen_kitty_images_for_placement_only_reuse
        PASS [   0.011s] (1308/1439) kiana-tui::tui_alt_screen retains_a_completed_visible_selection_across_focus_changes
        PASS [   0.014s] (1309/1439) kiana-tui::tui_alt_screen reuses_indexed_transcript_matches_until_the_query_or_rendered_lines_change
        PASS [   0.012s] (1310/1439) kiana-tui::tui_alt_screen reuses_moved_kitty_images_without_dropping_hstack_siblings
        PASS [   0.013s] (1311/1439) kiana-tui::tui_alt_screen routes_home_and_end_to_the_focused_component_and_ctrl_home_end_to_the_transcript
        PASS [   0.010s] (1312/1439) kiana-tui::tui_alt_screen routes_wheel_input_to_the_scroll_view_under_the_pointer
        PASS [   0.008s] (1313/1439) kiana-tui::tui_alt_screen routes_x10_encoded_wheel_events
        PASS [   0.010s] (1314/1439) kiana-tui::tui_alt_screen scrolls_faster_while_alt_is_held_during_wheel_input
        PASS [   0.011s] (1315/1439) kiana-tui::tui_alt_screen scrolls_the_transcript_by_half_a_page_with_custom_bindings
        PASS [   0.050s] (1316/1439) kiana-tui::tui_alt_screen reveals_an_auto_scrollbar_when_the_pointer_enters_its_hidden_track
        PASS [   0.011s] (1317/1439) kiana-tui::tui_alt_screen scrolls_the_transcript_by_one_line_with_custom_bindings
        PASS [   0.043s] (1318/1439) kiana-tui::tui_alt_screen scrollbar_track_click_requests_a_frame
        PASS [   0.012s] (1319/1439) kiana-tui::tui_alt_screen scrolls_the_transcript_on_wheel_input_a_focused_overlay_does_not_handle
        PASS [   0.013s] (1320/1439) kiana-tui::tui_alt_screen search_empty_or_whitespace_query_matches_nothing
        PASS [   0.015s] (1321/1439) kiana-tui::tui_alt_screen search_highlight_wraps_only_plain_runs
        PASS [   0.015s] (1322/1439) kiana-tui::tui_alt_screen searches_normalized_rendered_transcript_text_across_rows
        PASS [   0.014s] (1323/1439) kiana-tui::tui_alt_screen searches_the_transcript_with_ctrl_shift_f_and_restores_editor_focus_on_close
        PASS [   0.069s] (1324/1439) kiana-tui::tui_alt_screen scrollbar_hide_expiry_renders_exactly_one_frame
        PASS [   0.010s] (1325/1439) kiana-tui::tui_alt_screen selection_above_the_viewport_does_not_paint_the_first_visible_row
        PASS [   0.009s] (1326/1439) kiana-tui::tui_alt_screen selection_crossing_into_the_viewport_highlights_from_column_zero
        PASS [   0.009s] (1327/1439) kiana-tui::tui_alt_screen selects_visible_text_with_the_mouse_and_copies_it_with_osc_52_after_a_generic_release
        PASS [   0.009s] (1328/1439) kiana-tui::tui_alt_screen shows_a_clickable_jump_to_end_indicator_on_the_transcripts_last_row_while_scrolled_up
        PASS [   0.012s] (1329/1439) kiana-tui::tui_alt_screen selects_whole_words_on_double_click_extends_word_drags_and_selects_lines_on_triple_click
        PASS [   0.010s] (1330/1439) kiana-tui::tui_alt_screen snaps_mouse_selection_to_cjk_emoji_and_combining_grapheme_boundaries
        PASS [   0.009s] (1331/1439) kiana-tui::tui_alt_screen supports_configurable_keyboard_viewport_navigation_with_four_rows_of_page_overlap
        PASS [   0.008s] (1332/1439) kiana-tui::tui_alt_screen uses_an_injected_copy_selection_handler_instead_of_osc_52_and_reports_success
        PASS [   0.008s] (1333/1439) kiana-tui::tui_alt_screen uses_button_motion_tracking_inside_terminal_multiplexers
        PASS [   0.012s] (1334/1439) kiana-tui::tui_alt_screen uses_configured_styles_for_current_and_non_current_search_matches
        PASS [   0.045s] (1335/1439) kiana-tui::tui_render clears_empty_rows_when_content_shrinks_significantly
        PASS [   0.063s] (1336/1439) kiana-tui::tui_render appends_after_a_shrink_without_another_full_redraw_once_the_viewport_is_reset
        PASS [   0.110s] (1337/1439) kiana-tui::tui_alt_screen stacks_flash_messages_and_collapses_them_as_they_expire
        PASS [   0.045s] (1338/1439) kiana-tui::tui_render clears_reserved_kitty_image_rows_before_drawing_appended_image_placements
        PASS [   0.027s] (1339/1439) kiana-tui::tui_render crash_log_path_joins_log_directory_like_node
        PASS [   0.080s] (1340/1439) kiana-tui::tui_render clears_stale_content_when_max_lines_rendered_was_inflated_by_a_transient_component
        PASS [   0.046s] (1341/1439) kiana-tui::tui_render deletes_changed_image_ids_before_drawing_moved_placements
        PASS [   0.182s] (1342/1439) kiana-tui::tui_alt_screen selection_auto_scroll_tick_renders_exactly_one_frame
        PASS [   0.029s] (1343/1439) kiana-tui::tui_render deletes_previously_rendered_image_ids_during_full_redraws
        PASS [   0.028s] (1344/1439) kiana-tui::tui_render does_not_use_cursor_up_placement_for_kitty_images_taller_than_the_viewport
        PASS [   0.048s] (1345/1439) kiana-tui::tui_render draws_the_focused_fake_cursor_in_reverse_video_and_omits_it_when_hardware_cursor_shown
        PASS [   0.044s] (1346/1439) kiana-tui::tui_render full_re_renders_when_deleted_lines_move_the_viewport_upward
        PASS [   0.047s] (1347/1439) kiana-tui::tui_render falls_back_to_full_redraw_when_kitty_image_pre_clear_would_scroll
        PASS [   0.044s] (1348/1439) kiana-tui::tui_render handles_shrink_to_empty
        PASS [   0.028s] (1349/1439) kiana-tui::tui_render keeps_the_cursor_when_an_overlay_ends_directly_left_of_it
        PASS [   0.010s] (1350/1439) kiana-tui::tui_render main_screen_mouse_distinguishes_zero_sized_children_by_type
        PASS [   0.044s] (1351/1439) kiana-tui::tui_render handles_shrink_to_single_line
        PASS [   0.011s] (1352/1439) kiana-tui::tui_render main_screen_mouse_focus_target_stays_on_the_clicked_child
        PASS [   0.029s] (1353/1439) kiana-tui::tui_render keeps_the_fake_cursor_of_an_unfocused_input_when_the_hardware_cursor_is_shown
        PASS [   0.011s] (1354/1439) kiana-tui::tui_render main_screen_mouse_layout_keeps_component_identity_across_child_changes
        PASS [   0.011s] (1355/1439) kiana-tui::tui_render main_screen_mouse_reaches_a_removed_child_before_the_next_render
        PASS [   0.062s] (1356/1439) kiana-tui::tui_render handles_transition_from_content_to_empty_and_back_to_content
        PASS [   0.010s] (1357/1439) kiana-tui::tui_render redraw_log_filesystem_errors_abort_the_frame
        PASS [   0.027s] (1358/1439) kiana-tui::tui_render omits_the_focused_fake_cursor_when_truncation_dropped_its_end_marker
        PASS [   0.047s] (1359/1439) kiana-tui::tui_render redraws_image_lines_when_an_earlier_reserved_image_row_changes
        PASS [   0.044s] (1360/1439) kiana-tui::tui_render renders_correctly_when_first_line_changes_but_rest_stays_same
        PASS [   0.063s] (1361/1439) kiana-tui::tui_render overlay_handle_focus_changes_apply_before_the_next_frame
        PASS [   0.046s] (1362/1439) kiana-tui::tui_render renders_correctly_when_last_line_changes_but_rest_stays_same
        PASS [   0.010s] (1363/1439) kiana-tui::tui_render renders_keyboard_input_without_waiting_for_a_throttled_frame
        PASS [   0.029s] (1364/1439) kiana-tui::tui_render resets_styles_after_each_rendered_line
        PASS [   0.049s] (1365/1439) kiana-tui::tui_render renders_correctly_when_multiple_non_adjacent_lines_change
        PASS [   0.053s] (1366/1439) kiana-tui::tui_render reserves_kitty_image_rows_before_drawing_during_full_redraw_fallbacks
        PASS [   0.101s] (1367/1439) kiana-tui::tui_render renders_correctly_when_only_a_middle_line_changes
        PASS [   0.099s] (1368/1439) kiana-tui::tui_render skips_full_re_render_on_height_changes_in_termux
        PASS [   0.070s] (1369/1439) kiana-tui::tui_render tracks_cursor_correctly_when_content_shrinks_with_unchanged_remaining_lines
        PASS [   0.045s] (1370/1439) kiana-tui::tui_render triggers_full_re_render_when_terminal_height_changes
        PASS [   0.027s] (1371/1439) kiana-tui::tui_render writes_redraw_logs_to_the_provided_directory
        PASS [   0.044s] (1372/1439) kiana-tui::tui_render triggers_full_re_render_when_terminal_width_changes
        PASS [   0.011s] (1373/1439) kiana-tui::tui_shrink clears_all_rendered_lines_when_content_shrinks_to_zero
        PASS [   0.011s] (1374/1439) kiana-tui::visible_width appendix_b1_matches_measured_widths
        PASS [   0.030s] (1375/1439) kiana-tui::tui_render writes_the_crash_dump_to_the_os_temp_directory
        PASS [   0.011s] (1376/1439) kiana-tui::visible_width appendix_b3_grapheme_width_examples
        PASS [   0.009s] (1377/1439) kiana-tui::visible_width counts_tabs_as_three_columns_in_styled_text
        PASS [   0.009s] (1378/1439) kiana-tui::visible_width measures_styled_ascii_without_counting_escape_sequences
        PASS [   0.008s] (1379/1439) kiana-tui::visible_width measures_styled_non_ascii_text
        PASS [   0.009s] (1380/1439) kiana-tui::visible_width spec_2_1_3_matches_measured_widths
        PASS [   0.008s] (1381/1439) kiana-tui::visible_width treats_unterminated_escape_sequences_as_zero_width_control_characters
        PASS [   0.008s] (1382/1439) kiana-tui::wheel_scroll carries_fractional_lines_between_events
        PASS [   0.009s] (1383/1439) kiana-tui::wheel_scroll does_not_accelerate_bursts_of_events_for_a_single_notch
        PASS [   0.008s] (1384/1439) kiana-tui::wheel_scroll keeps_one_line_per_event_in_auto_mode_when_the_terminal_already_accelerates
        PASS [   0.007s] (1385/1439) kiana-tui::wheel_scroll non_finite_fixed_lines_fall_back_to_one
        PASS [   0.008s] (1386/1439) kiana-tui::wheel_scroll resets_acceleration_on_direction_changes_and_pauses
        PASS [   0.010s] (1387/1439) kiana-tui::wheel_scroll scales_auto_mode_with_wheel_velocity
        PASS [   0.010s] (1388/1439) kiana-tui::wheel_scroll uses_fixed_line_counts_regardless_of_timing
        PASS [   0.013s] (1389/1439) kiana-tui::word_navigation backward_basic_words_hello_world
        PASS [   0.268s] (1390/1439) kiana-tui::tui_render splits_a_large_full_render_without_changing_its_output
        PASS [   0.011s] (1391/1439) kiana-tui::word_navigation backward_cjk_mixed
        PASS [   0.009s] (1392/1439) kiana-tui::word_navigation backward_cursor_at_0_returns_0
        PASS [   0.011s] (1393/1439) kiana-tui::word_navigation backward_colon_foo_bar
        PASS [   0.012s] (1394/1439) kiana-tui::word_navigation backward_dotted_foo_bar
        PASS [   0.011s] (1395/1439) kiana-tui::word_navigation backward_path_path_to_file
        PASS [   0.010s] (1396/1439) kiana-tui::word_navigation backward_punctuation_run_foo_bar
        PASS [   0.009s] (1397/1439) kiana-tui::word_navigation backward_skips_whitespace_then_atomic_marker_as_one_unit
        PASS [   0.011s] (1398/1439) kiana-tui::word_navigation backward_whitespace_at_boundaries
        PASS [   0.013s] (1399/1439) kiana-tui::word_navigation backward_skips_word_then_stops_before_atomic_marker
        PASS [   0.017s] (1400/1439) kiana-tui::word_navigation backward_thai_uses_the_icu78_dictionary_boundary
        PASS [   0.010s] (1401/1439) kiana-tui::word_navigation cursor_inside_a_surrogate_pair_rounds_like_ts
        PASS [   0.013s] (1402/1439) kiana-tui::word_navigation forward_basic_words_hello_world
        PASS [   0.010s] (1403/1439) kiana-tui::word_navigation forward_chinese_uses_the_icu78_dictionary_boundary
        PASS [   0.300s] (1404/1439) kiana-tui::tui_render splits_large_differential_updates_without_a_full_redraw
        PASS [   0.010s] (1405/1439) kiana-tui::word_navigation forward_cjk_mixed
        PASS [   0.008s] (1406/1439) kiana-tui::word_navigation forward_cursor_at_end_returns_end
        PASS [   0.011s] (1407/1439) kiana-tui::word_navigation forward_colon_foo_bar
        PASS [   0.011s] (1408/1439) kiana-tui::word_navigation forward_dotted_foo_bar
        PASS [   0.011s] (1409/1439) kiana-tui::word_navigation forward_japanese_hiragana_follows_node_segments
        PASS [   0.012s] (1410/1439) kiana-tui::word_navigation forward_path_path_to_file
        PASS [   0.013s] (1411/1439) kiana-tui::word_navigation forward_punctuation_run_foo_bar
        PASS [   0.008s] (1412/1439) kiana-tui::word_navigation forward_skips_atomic_marker_as_one_unit
        PASS [   0.010s] (1413/1439) kiana-tui::word_navigation forward_thai_uses_the_icu78_dictionary_boundary
        PASS [   0.014s] (1414/1439) kiana-tui::word_navigation forward_whitespace_at_boundaries
        PASS [   0.009s] (1415/1439) kiana-tui::word_navigation non_word_like_hangul_segment_is_skipped_whole
        PASS [   0.013s] (1416/1439) kiana-tui::word_navigation katakana_word_with_prolonged_mark_moves_as_one_unit
        PASS [   0.013s] (1417/1439) kiana-tui::word_navigation thai_words_move_by_dictionary_segments
        PASS [   0.009s] (1418/1439) kiana-tui::wrap_ansi closes_osc_8_before_each_line_break
        PASS [   0.011s] (1419/1439) kiana-tui::word_navigation underscore_runs_stop_at_the_segment_not_past_it
        PASS [   0.011s] (1420/1439) kiana-tui::wrap_ansi preserves_bel_terminators_when_wrapping_oauth_style_hyperlinks
        PASS [   0.020s] (1421/1439) kiana-tui::wrap_ansi does_not_emit_osc_8_sequences_on_lines_that_are_outside_the_hyperlink
        PASS [   0.016s] (1422/1439) kiana-tui::wrap_ansi re_emits_osc_8_open_at_the_start_of_continuation_lines
        PASS [   0.009s] (1423/1439) kiana-tui::wrap_ansi should_handle_lf_crlf_and_cr_line_endings
        PASS [   0.008s] (1424/1439) kiana-tui::wrap_ansi should_ignore_osc_133_semantic_markers_in_visible_width
        PASS [   0.014s] (1425/1439) kiana-tui::wrap_ansi should_break_cjk_runs_at_grapheme_boundaries_after_latin_text
        PASS [   0.009s] (1426/1439) kiana-tui::wrap_ansi should_ignore_osc_sequences_terminated_with_st_in_visible_width
        PASS [   0.008s] (1427/1439) kiana-tui::wrap_ansi should_not_bleed_underline_to_padding_each_line_should_end_with_reset_for_underline_only
        PASS [   0.009s] (1428/1439) kiana-tui::wrap_ansi should_not_apply_underline_style_before_the_styled_text
        PASS [   0.009s] (1429/1439) kiana-tui::wrap_ansi should_preserve_ansi_state_across_crlf_and_cr_line_endings
        PASS [   0.009s] (1430/1439) kiana-tui::wrap_ansi should_not_have_whitespace_before_underline_reset_code
        PASS [   0.010s] (1431/1439) kiana-tui::wrap_ansi should_preserve_background_color_across_wrapped_lines_without_full_reset
        PASS [   0.008s] (1432/1439) kiana-tui::wrap_ansi should_preserve_color_codes_across_wraps
        PASS [   0.008s] (1433/1439) kiana-tui::wrap_ansi should_reset_underline_but_preserve_background_when_wrapping_underlined_text_inside_background
        PASS [   0.011s] (1434/1439) kiana-tui::wrap_ansi should_preserve_color_codes_when_wrapping_cjk_runs
        PASS [   0.008s] (1435/1439) kiana-tui::wrap_ansi should_truncate_trailing_whitespace_that_exceeds_width
        PASS [   0.010s] (1436/1439) kiana-tui::wrap_ansi should_treat_isolated_regional_indicators_as_width_2
        PASS [   0.008s] (1437/1439) kiana-tui::wrap_ansi should_wrap_plain_text_correctly
        PASS [   0.011s] (1438/1439) kiana-tui::wrap_ansi tracker_finds_sgr_inside_a_span_that_swallowed_following_text
        PASS [   2.324s] (1439/1439) kiana-tui::word_segmentation_node_parity node_intl_segmenter_parity
────────────
     Summary [  24.998s] 1439 tests run: 1439 passed, 6 skipped
```

</details>

<details>
<summary><code>python3 scripts/check_architecture.py --check-ratchet --check-serde</code></summary>

```text
[PASS] ratchet (scanned_files=1777, baseline_entries=518, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1777)
Architecture checks: PASS (2/2)
```

</details>
