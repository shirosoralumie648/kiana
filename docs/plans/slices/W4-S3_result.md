# W4-S3 结果报告

`kiana-tui` 多行编辑器已完成纯结构拆分。`mod.rs` 由 5,442 行缩至 534 行。新增 13 个生产子模块，最长的 `autocomplete_request.rs` 为 573 行，全部满足 600 行上限。原有 3 个编辑器单测及测试数据迁入 713 行的 `tests.rs`。

## 模块职责

| 文件 | 职责 |
| --- | --- |
| `mod.rs` | 编辑器状态、公开类型、查询方法和重导出 |
| `component.rs` | 编辑器构造和宿主组件接口 |
| `input.rs` | 按键分派、续行和提交 |
| `editing.rs`、`undo.rs`、`history.rs` | 基础文本编辑、撤销与删除环、提示词历史 |
| `utf16.rs`、`segments.rs`、`wrapping.rs` | UTF-16 偏移、粘贴标记与文本分段、词边界换行 |
| `navigation.rs`、`render.rs` | 视觉行和光标导航、终端布局和鼠标命中 |
| `paste.rs` | 粘贴折叠、存储和展开，以及图片附件跟踪 |
| `autocomplete_menu.rs`、`autocomplete_request.rs` | 补全菜单与候选处理、请求防抖与轮询 |
| `tests.rs` | 自动补全触发与防抖、粘贴标记重编号的原有单测 |

原有详细编辑器契约移至 `Editor` 类型文档。公开类型保留在原定义模块，`word_wrap_line` 通过原编辑器模块重导出，crate 根的既有重导出继续可用。结构比对逐项核验了 116 个 `Editor` 固有方法、69 个生产顶层语法项和 4 个单测语法项（3 个测试函数及 1 个测试常量）。比对忽略模块声明、导入、注释、空白、内部 `pub(super)` 与一处参数表的可选末尾逗号，结果一致。`paste_store.rs` 的字节校验通过。

## 验收结论

- `cargo check -p kiana-tui --all-targets` 通过，输出无警告。
- 严格 Clippy 因 6 条既有诊断失败，已按任务书执行回退，退出码为 0。拆分前后的诊断按消息和位置逐条一致。`paste_store.rs:247/256/258` 的 3 条诊断是 `chunks_exact_to_as_chunks`，`terminal.rs:741` 和 `tui.rs:967/1052` 的 3 条诊断是 `type_complexity`。新增警告为 0。
- Nextest 运行 6 个测试二进制，438 项全部通过，0 项跳过。3 个迁出的编辑器单测都在本次运行中通过。
- Rustfmt 的指定差异计数为 0，另行执行的 Rustfmt 直接检查也通过。补充执行的 `cargo doc -p kiana-tui --no-deps` 成功生成公开文档，输出无警告。

## 指定验收命令及原始输出

所有 Cargo 验收使用以下环境。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

### 1. 行数

```bash
wc -l crates/kiana-tui/src/components/editor/*.rs
```

```text
   399 crates/kiana-tui/src/components/editor/autocomplete_menu.rs
   573 crates/kiana-tui/src/components/editor/autocomplete_request.rs
   209 crates/kiana-tui/src/components/editor/component.rs
   447 crates/kiana-tui/src/components/editor/editing.rs
   106 crates/kiana-tui/src/components/editor/history.rs
   413 crates/kiana-tui/src/components/editor/input.rs
   534 crates/kiana-tui/src/components/editor/mod.rs
   423 crates/kiana-tui/src/components/editor/navigation.rs
   253 crates/kiana-tui/src/components/editor/paste.rs
   288 crates/kiana-tui/src/components/editor/paste_store.rs
   502 crates/kiana-tui/src/components/editor/render.rs
   556 crates/kiana-tui/src/components/editor/segments.rs
   713 crates/kiana-tui/src/components/editor/tests.rs
   197 crates/kiana-tui/src/components/editor/undo.rs
   105 crates/kiana-tui/src/components/editor/utf16.rs
   157 crates/kiana-tui/src/components/editor/wrapping.rs
  5875 总计
```

### 2. 全目标编译检查

```bash
cargo check -p kiana-tui --all-targets
```

```text
    Checking kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 4.84s
```

### 3. Clippy

```bash
cargo clippy -p kiana-tui --no-deps -- -D warnings || cargo clippy -p kiana-tui --no-deps
```

```text
    Checking kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
error: using `chunks_exact` with a constant chunk size
   --> crates/kiana-tui/src/components/editor/paste_store.rs:247:37
    |
247 |     let blocks = content.as_bytes().chunks_exact(64);
    |                                     ^^^^^^^^^^^^^^^^
    |
help: consider using `as_chunks::<64>()` instead
   --> crates/kiana-tui/src/components/editor/paste_store.rs:247:37
    |
247 |     let blocks = content.as_bytes().chunks_exact(64);
    |                                     ^^^^^^^^^^^^^^^^
    = note: you can access the chunks using `blocks.0.iter()`, and the remainder using `blocks.1`
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#chunks_exact_to_as_chunks
    = note: `-D clippy::chunks-exact-to-as-chunks` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(clippy::chunks_exact_to_as_chunks)]`

error: using `chunks_exact` with a constant chunk size
   --> crates/kiana-tui/src/components/editor/paste_store.rs:256:48
    |
256 |     for block in blocks.chain(tail[..tail_len].chunks_exact(64)) {
    |                                                ^^^^^^^^^^^^^^^^
    |
help: consider using `as_chunks::<64>()` instead
   --> crates/kiana-tui/src/components/editor/paste_store.rs:256:48
    |
256 |     for block in blocks.chain(tail[..tail_len].chunks_exact(64)) {
    |                                                ^^^^^^^^^^^^^^^^
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#chunks_exact_to_as_chunks

error: using `chunks_exact` with a constant chunk size
   --> crates/kiana-tui/src/components/editor/paste_store.rs:258:57
    |
258 |         for (word, bytes) in words.iter_mut().zip(block.chunks_exact(4)) {
    |                                                         ^^^^^^^^^^^^^^^
    |
help: consider using `as_chunks::<4>()` instead
   --> crates/kiana-tui/src/components/editor/paste_store.rs:258:57
    |
258 |         for (word, bytes) in words.iter_mut().zip(block.chunks_exact(4)) {
    |                                                         ^^^^^^^^^^^^^^^
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#chunks_exact_to_as_chunks

error: very complex type used. Consider factoring parts into `type` definitions
   --> crates/kiana-tui/src/terminal.rs:741:15
    |
741 |     stdin_rx: Option<std::rc::Rc<std::sync::mpsc::Receiver<(Instant, Vec<u8>)>>>,
    |               ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#type_complexity
    = note: `-D clippy::type-complexity` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(clippy::type_complexity)]`

error: very complex type used. Consider factoring parts into `type` definitions
   --> crates/kiana-tui/src/tui.rs:967:36
    |
967 |     fn with_children(&mut self, f: &mut dyn FnMut(&mut Vec<Box<dyn Component>>)) {
    |                                    ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#type_complexity

error: very complex type used. Consider factoring parts into `type` definitions
    --> crates/kiana-tui/src/tui.rs:1052:14
     |
1052 |     pending: RefCell<std::collections::VecDeque<Box<dyn FnOnce(&mut dyn Tui)>>>,
     |              ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#type_complexity

error: could not compile `kiana-tui` (lib) due to 6 previous errors
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
    Checking kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
warning: using `chunks_exact` with a constant chunk size
   --> crates/kiana-tui/src/components/editor/paste_store.rs:247:37
    |
247 |     let blocks = content.as_bytes().chunks_exact(64);
    |                                     ^^^^^^^^^^^^^^^^
    |
help: consider using `as_chunks::<64>()` instead
   --> crates/kiana-tui/src/components/editor/paste_store.rs:247:37
    |
247 |     let blocks = content.as_bytes().chunks_exact(64);
    |                                     ^^^^^^^^^^^^^^^^
    = note: you can access the chunks using `blocks.0.iter()`, and the remainder using `blocks.1`
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#chunks_exact_to_as_chunks
    = note: `#[warn(clippy::chunks_exact_to_as_chunks)]` on by default

warning: using `chunks_exact` with a constant chunk size
   --> crates/kiana-tui/src/components/editor/paste_store.rs:256:48
    |
256 |     for block in blocks.chain(tail[..tail_len].chunks_exact(64)) {
    |                                                ^^^^^^^^^^^^^^^^
    |
help: consider using `as_chunks::<64>()` instead
   --> crates/kiana-tui/src/components/editor/paste_store.rs:256:48
    |
256 |     for block in blocks.chain(tail[..tail_len].chunks_exact(64)) {
    |                                                ^^^^^^^^^^^^^^^^
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#chunks_exact_to_as_chunks

warning: using `chunks_exact` with a constant chunk size
   --> crates/kiana-tui/src/components/editor/paste_store.rs:258:57
    |
258 |         for (word, bytes) in words.iter_mut().zip(block.chunks_exact(4)) {
    |                                                         ^^^^^^^^^^^^^^^
    |
help: consider using `as_chunks::<4>()` instead
   --> crates/kiana-tui/src/components/editor/paste_store.rs:258:57
    |
258 |         for (word, bytes) in words.iter_mut().zip(block.chunks_exact(4)) {
    |                                                         ^^^^^^^^^^^^^^^
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#chunks_exact_to_as_chunks

warning: very complex type used. Consider factoring parts into `type` definitions
   --> crates/kiana-tui/src/terminal.rs:741:15
    |
741 |     stdin_rx: Option<std::rc::Rc<std::sync::mpsc::Receiver<(Instant, Vec<u8>)>>>,
    |               ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#type_complexity
    = note: `#[warn(clippy::type_complexity)]` on by default

warning: very complex type used. Consider factoring parts into `type` definitions
   --> crates/kiana-tui/src/tui.rs:967:36
    |
967 |     fn with_children(&mut self, f: &mut dyn FnMut(&mut Vec<Box<dyn Component>>)) {
    |                                    ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#type_complexity

warning: very complex type used. Consider factoring parts into `type` definitions
    --> crates/kiana-tui/src/tui.rs:1052:14
     |
1052 |     pending: RefCell<std::collections::VecDeque<Box<dyn FnOnce(&mut dyn Tui)>>>,
     |              ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#type_complexity

warning: `kiana-tui` (lib) generated 6 warnings
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 8.31s
```

### 4. 库单测与指定集成测试

```bash
cargo nextest run -p kiana-tui --test editor --test editor_history_keybindings --test editor_paste --test paste_store --test word_navigation --lib --test-threads 4
```

```text
   Compiling kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
   Compiling kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
    Finished `test` profile [unoptimized] target(s) in 16.45s
────────────
 Nextest run ID d7f1ccca-74a2-45f8-9172-96f4dcbc6d29 with nextest profile: default
    Starting 438 tests across 6 binaries
        PASS [   0.010s] (  1/438) kiana-tui autocomplete::tests::escape_regex_escapes_js_metacharacters
        PASS [   0.011s] (  2/438) kiana-tui autocomplete::tests::empty_home_expands_tilde_like_node
        PASS [   0.010s] (  3/438) kiana-tui autocomplete::tests::chinese_locale_reorders_cjk_before_latin
        PASS [   0.011s] (  4/438) kiana-tui autocomplete::tests::build_fd_path_query_matches_ts
        PASS [   0.010s] (  5/438) kiana-tui autocomplete::tests::japanese_and_root_locales_sort_kana_differently
        PASS [   0.010s] (  6/438) kiana-tui autocomplete::tests::homedir_matches_node_os_homedir
        PASS [   0.011s] (  7/438) kiana-tui autocomplete::tests::fd_args_match_ts_order
        PASS [   0.012s] (  8/438) kiana-tui autocomplete::tests::grandfathered_locale_aliases_match_node
        PASS [   0.010s] (  9/438) kiana-tui autocomplete::tests::modifiers_do_not_change_collation
        PASS [   0.010s] ( 10/438) kiana-tui autocomplete::tests::locale_is_node_valid_matches_node
        PASS [   0.011s] ( 11/438) kiana-tui autocomplete::tests::locale_compare_matches_icu_expectations
        PASS [   0.013s] ( 12/438) kiana-tui autocomplete::tests::normalize_locale_matches_node
        PASS [   0.012s] ( 13/438) kiana-tui autocomplete::tests::posix_dirname_basename_normalize_match_node
        PASS [   0.012s] ( 14/438) kiana-tui autocomplete::tests::parse_fd_stdout_filters_git_and_marks_directories
        PASS [   0.013s] ( 15/438) kiana-tui autocomplete::tests::posix_join_matches_node
        PASS [   0.012s] ( 16/438) kiana-tui autocomplete::tests::resolve_process_locale_env_priority_matches_node
        PASS [   0.012s] ( 17/438) kiana-tui autocomplete::tests::sh_locale_uses_sr_latn_collation
        PASS [   0.013s] ( 18/438) kiana-tui autocomplete::tests::script_qualified_locales_fall_back_to_language_data_like_node
        PASS [   0.011s] ( 19/438) kiana-tui autocomplete::tests::strip_leading_wrappers_keeps_closed_pairs
        PASS [   0.012s] ( 20/438) kiana-tui autocomplete::tests::thai_locale_ignores_punctuation_variants_like_node
        PASS [   0.010s] ( 21/438) kiana-tui autocomplete::tests::token_start_matches_checks_last_character
        PASS [   0.011s] ( 22/438) kiana-tui autocomplete::tests::utf16_slice_follows_js_semantics
        PASS [   0.012s] ( 23/438) kiana-tui autocomplete::tests::walk_directory_returns_empty_when_already_cancelled
        PASS [   0.013s] ( 24/438) kiana-tui autocomplete::tests::walk_directory_returns_empty_when_fd_is_missing
        PASS [   0.010s] ( 25/438) kiana-tui colors::tests::constructors_tag_their_kind
        PASS [   0.010s] ( 26/438) kiana-tui components::cancellable_loader::tests::aborts_on_the_cancel_keybinding
        PASS [   0.014s] ( 27/438) kiana-tui components::box_component::tests::stale_mouse_layout_entries_are_skipped_not_repaired_with_live_children
        PASS [   0.012s] ( 28/438) kiana-tui components::cancellable_loader::tests::ignores_other_keys
        PASS [   0.011s] ( 29/438) kiana-tui components::cancellable_loader::tests::renders_through_the_underlying_loader
        PASS [   0.011s] ( 30/438) kiana-tui components::editor::tests::autocomplete_pattern_matches_ts_golden_table
        PASS [   0.012s] ( 31/438) kiana-tui components::image::tests::caps_image_component_height_to_a_square_pixel_box_by_default
        PASS [   0.014s] ( 32/438) kiana-tui components::editor::tests::renumber_paste_markers_appends_undefined_suffix_like_ts
        PASS [   0.012s] ( 33/438) kiana-tui components::image::tests::converts_each_image_once
        PASS [   0.013s] ( 34/438) kiana-tui components::image::tests::does_not_convert_png_data_or_iterm2_output
        PASS [   0.012s] ( 35/438) kiana-tui components::image::tests::keeps_height_limited_kitty_columns_reservations_and_crop_metadata_consistent
        PASS [   0.010s] ( 36/438) kiana-tui components::image::tests::keeps_iterm2_ceiling_based_reserved_lines_and_cursor_offset
        PASS [   0.010s] ( 37/438) kiana-tui components::image::tests::renders_a_text_fallback_until_a_working_transcoder_is_registered
        PASS [   0.011s] ( 38/438) kiana-tui components::image::tests::keeps_kitty_placement_reserved_lines_and_cropping_metadata_consistent
        PASS [   0.011s] ( 39/438) kiana-tui components::image::tests::places_image_sequence_on_first_line_with_empty_padding_rows
        PASS [   0.010s] ( 40/438) kiana-tui components::image::tests::sends_converted_png_data_sized_from_the_png
        PASS [   0.057s] ( 41/438) kiana-tui components::editor::tests::autocomplete_pattern_matches_ts_engine_differential
        PASS [   0.011s] ( 42/438) kiana-tui components::image::tests::renders_the_text_fallback_when_the_transcoder_returns_empty_data
        PASS [   0.016s] ( 43/438) kiana-tui components::image::tests::renders_the_text_fallback_for_empty_image_data
        PASS [   0.013s] ( 44/438) kiana-tui components::loader::tests::hides_the_indicator_when_frames_are_empty
        PASS [   0.014s] ( 45/438) kiana-tui components::image::tests::truncates_long_image_fallback_lines_to_render_width
        PASS [   0.015s] ( 46/438) kiana-tui components::loader::tests::a_single_frame_does_not_schedule_a_timer
        PASS [   0.018s] ( 47/438) kiana-tui components::loader::tests::prepends_a_blank_line_and_renders_the_default_message
        PASS [   0.012s] ( 48/438) kiana-tui components::loader::tests::renders_custom_frames_verbatim_without_colorizing
        PASS [   0.013s] ( 49/438) kiana-tui components::loader::tests::tick_reports_when_the_frame_has_advanced
        PASS [   0.013s] ( 50/438) kiana-tui components::loader::tests::timer_ticks_request_a_render_and_rearm
        PASS [   0.011s] ( 51/438) kiana-tui components::stack::tests::entries_share_component_with_container_children
        PASS [   0.015s] ( 52/438) kiana-tui components::loader::tests::updates_the_message_and_notifies_request_render
        PASS [   0.009s] ( 53/438) kiana-tui components::stack::tests::remove_child_at_removes_entry
        PASS [   0.009s] ( 54/438) kiana-tui components::stack::tests::normalize_size_matches_ts
        PASS [   0.009s] ( 55/438) kiana-tui components::stack::tests::visible_stack_entries_filters
        PASS [   0.009s] ( 56/438) kiana-tui flash::tests::flash_container_does_not_handle_input
        PASS [   0.010s] ( 57/438) kiana-tui keybindings::tests::binds_ctrl_j_as_a_default_newline_alias
        PASS [   0.012s] ( 58/438) kiana-tui keybindings::tests::binds_modified_and_unmodified_editor_viewport_navigation
        PASS [   0.010s] ( 59/438) kiana-tui keybindings::tests::binds_unmodified_terminal_viewport_shortcuts_to_alternate_screen_navigation
        PASS [   0.009s] ( 60/438) kiana-tui keybindings::tests::default_table_matches_the_interface_id_set
        PASS [   0.009s] ( 61/438) kiana-tui keybindings::tests::does_not_evict_cursor_bindings_when_another_action_reuses_the_same_key
        PASS [   0.010s] ( 62/438) kiana-tui keybindings::tests::does_not_evict_selector_confirm_when_input_submit_is_rebound
        PASS [   0.010s] ( 63/438) kiana-tui keybindings::tests::ignores_unknown_ids_and_unbinds_with_an_explicit_empty_list
        PASS [   0.013s] ( 64/438) kiana-tui keybindings::tests::leaves_dedicated_prompt_history_navigation_unbound_by_default
        PASS [   0.012s] ( 65/438) kiana-tui keybindings::tests::resolves_single_keys_to_single_values_in_definition_order
        PASS [   0.010s] ( 66/438) kiana-tui keybindings::tests::still_reports_direct_user_binding_conflicts_without_evicting_defaults
        PASS [   0.010s] ( 67/438) kiana-tui keys::tests::decodes_kitty_keypad_functional_keys_to_printable_characters
        PASS [   0.009s] ( 68/438) kiana-tui keys::tests::decodes_printable_xterm_modify_other_keys_sequences
        PASS [   0.009s] ( 69/438) kiana-tui keys::tests::handles_event_type_in_format
        PASS [   0.011s] ( 70/438) kiana-tui keys::tests::does_not_match_wrong_key_or_modifiers_even_with_base_layout
        PASS [   0.009s] ( 71/438) kiana-tui keys::tests::handles_full_format_with_shifted_base_and_event
        PASS [   0.010s] ( 72/438) kiana-tui keys::tests::handles_shifted_key_in_format
        PASS [   0.008s] ( 73/438) kiana-tui keys::tests::is_key_release_and_repeat_ignore_bracketed_paste
        PASS [   0.008s] ( 74/438) kiana-tui keys::tests::matches_arrows_ss3_and_modifier_variants
        PASS [   0.009s] ( 75/438) kiana-tui keys::tests::matches_ctrl_alt_letter_via_csi_u_and_modify_other_keys_when_kitty_inactive
        PASS [   0.008s] ( 76/438) kiana-tui keys::tests::matches_ctrl_c_with_cyrillic_base_layout_key
        PASS [   0.009s] ( 77/438) kiana-tui keys::tests::matches_ctrl_shift_p_with_base_layout_key
        PASS [   0.009s] ( 78/438) kiana-tui keys::tests::matches_ctrl_d_and_ctrl_z_with_cyrillic_base_layout_key
        PASS [   0.008s] ( 79/438) kiana-tui keys::tests::matches_direct_codepoint_when_no_base_layout_key
        PASS [   0.009s] ( 80/438) kiana-tui keys::tests::matches_digit_bindings_via_kitty_csi_u
        PASS [   0.009s] ( 81/438) kiana-tui keys::tests::matches_escape_key
        PASS [   0.009s] ( 82/438) kiana-tui keys::tests::matches_legacy_ctrl_alt_symbol
        PASS [   0.010s] ( 83/438) kiana-tui keys::tests::matches_legacy_ctrl_symbol
        PASS [   0.011s] ( 84/438) kiana-tui keys::tests::matches_legacy_ctrl_letters
        PASS [   0.010s] ( 85/438) kiana-tui keys::tests::matches_legacy_function_keys_clear_and_alt_arrows
        PASS [   0.011s] ( 86/438) kiana-tui keys::tests::matches_legacy_linefeed_as_enter_and_as_shift_enter_with_kitty
        PASS [   0.010s] ( 87/438) kiana-tui keys::tests::matches_shifted_symbols_by_their_produced_character
        PASS [   0.011s] ( 88/438) kiana-tui keys::tests::matches_rxvt_modifier_sequences
        PASS [   0.012s] ( 89/438) kiana-tui keys::tests::matches_super_modified_kitty_bindings_including_combined_modifiers
        PASS [   0.012s] ( 90/438) kiana-tui keys::tests::matches_xterm_ctrl_modified_viewport_navigation
        PASS [   0.010s] ( 91/438) kiana-tui keys::tests::matches_xterm_modify_other_keys_backspace_variants
        PASS [   0.011s] ( 92/438) kiana-tui keys::tests::matches_xterm_modify_other_keys_ctrl_letters
        PASS [   0.009s] ( 93/438) kiana-tui keys::tests::matches_xterm_modify_other_keys_enter_variants
        PASS [   0.009s] ( 94/438) kiana-tui keys::tests::matches_xterm_modify_other_keys_escape_and_space
        PASS [   0.008s] ( 95/438) kiana-tui keys::tests::matches_xterm_modify_other_keys_symbol_and_digit_combos
        PASS [   0.009s] ( 96/438) kiana-tui keys::tests::matches_xterm_modify_other_keys_shifted_uppercase_letters
        PASS [   0.009s] ( 97/438) kiana-tui keys::tests::matches_xterm_modify_other_keys_tab_variants
        PASS [   0.009s] ( 98/438) kiana-tui keys::tests::normalizes_kitty_keypad_functional_keys
        PASS [   0.264s] ( 99/438) kiana-tui components::loader::tests::render_shows_the_frame_for_the_current_time
        PASS [   0.009s] (100/438) kiana-tui keys::tests::parse_key_prefers_latin_codepoint_and_rejects_unsupported_modifiers
        PASS [   0.010s] (101/438) kiana-tui keys::tests::parses_ctrl_space
        PASS [   0.011s] (102/438) kiana-tui keys::tests::parse_key_handles_legacy_sequences
        PASS [   0.010s] (103/438) kiana-tui keys::tests::parses_legacy_alt_prefixed_sequences_when_kitty_inactive
        PASS [   0.008s] (104/438) kiana-tui keys::tests::prefers_codepoint_for_latin_letters_even_when_base_layout_differs
        PASS [   0.010s] (105/438) kiana-tui keys::tests::prefers_codepoint_for_symbol_keys_even_when_base_layout_differs
        PASS [   0.010s] (106/438) kiana-tui keys::tests::treats_raw_0x08_as_plain_backspace_outside_windows_terminal
        PASS [   0.010s] (107/438) kiana-tui latex::symbol_table_tests::pi_uses_the_typescript_symbol_name
        PASS [   0.011s] (108/438) kiana-tui layout::tests::allocates_vertical_grow_space_deterministically
        PASS [   0.009s] (109/438) kiana-tui layout::tests::composes_horizontal_children_at_allocated_widths
        PASS [   0.009s] (110/438) kiana-tui layout::tests::crops_kitty_images_at_a_scroll_view_lower_boundary
        PASS [   0.014s] (111/438) kiana-tui layout::tests::always_scrollbar_reserves_one_column
        PASS [   0.011s] (112/438) kiana-tui layout::tests::does_not_paint_zero_width_horizontal_children
        PASS [   0.011s] (113/438) kiana-tui layout::tests::does_not_render_scroll_content_twice_during_stack_measurement
        PASS [   0.012s] (114/438) kiana-tui layout::tests::hit_testing_returns_deepest_first
        PASS [   0.010s] (115/438) kiana-tui layout::tests::includes_nested_minimum_sizes_in_intrinsic_measurement
        PASS [   0.012s] (116/438) kiana-tui layout::tests::measures_nested_scroll_content_from_constrained_child_geometry
        PASS [   0.010s] (117/438) kiana-tui layout::tests::omits_gaps_around_invisible_entries
        PASS [   0.010s] (118/438) kiana-tui layout::tests::paints_only_clipped_rows_from_content
        PASS [   0.010s] (119/438) kiana-tui layout::tests::preserves_only_the_underlying_background_beneath_overlay_scrollbar_glyphs
        PASS [   0.011s] (120/438) kiana-tui layout::tests::rebuilds_geometry_after_content_changes
        PASS [   0.015s] (121/438) kiana-tui layout::tests::scrollbar_geometry_matches_thumb_formula
        PASS [   0.009s] (122/438) kiana-tui layout::tests::strips_osc133_zone_prefixes
        PASS [   0.010s] (123/438) kiana-tui layout::tests::shrinks_entries_to_their_minimum_sizes
        PASS [   0.009s] (124/438) kiana-tui layout::tests::updates_scroll_layout_and_respects_viewport_height
        PASS [   0.010s] (125/438) kiana-tui layout::tests::updates_reserved_scrollbar_layout_at_runtime
        PASS [   0.013s] (126/438) kiana-tui layout_node::tests::entries_are_shared
        PASS [   0.008s] (127/438) kiana-tui layout_node::tests::get_layout_node_defaults_to_none
        PASS [   0.009s] (128/438) kiana-tui main_screen::tests::bounded_writer_flushes_full_chunks_and_reports_length
        PASS [   0.012s] (129/438) kiana-tui layout_node::tests::layout_node_type_names_match_ts
        PASS [   0.011s] (130/438) kiana-tui main_screen::tests::iso_timestamp_matches_javascript_format
        PASS [   0.016s] (131/438) kiana-tui main_screen::tests::kitty_header_parsing_matches_js_number_semantics
        PASS [   0.015s] (132/438) kiana-tui main_screen::tests::kitty_header_uses_js_split_limit_semantics
        PASS [   0.012s] (133/438) kiana-tui main_screen::tests::os_tmpdir_falls_back_in_node_order
        PASS [   0.023s] (134/438) kiana-tui main_screen::tests::node_path_join_matches_node_posix
        PASS [   0.011s] (135/438) kiana-tui main_screen::tests::snapshot_round_trips_and_nulls_image_lines
        PASS [   0.013s] (136/438) kiana-tui stdin::tests::complete_sequence_checks
        PASS [   0.011s] (137/438) kiana-tui stdin::tests::utf16_slice_matches_js_semantics
        PASS [   0.010s] (138/438) kiana-tui terminal::drain_and_decoder_tests::cancelling_an_unpolled_drain_releases_the_input_channel
        PASS [   0.010s] (139/438) kiana-tui terminal::drain_and_decoder_tests::stop_keeps_pending_utf8_bytes
        PASS [   0.147s] (140/438) kiana-tui main_screen::tests::bounded_writer_never_splits_surrogate_pairs
        PASS [   0.515s] (141/438) kiana-tui components::loader::tests::set_indicator_restarts_the_animation_at_frame_zero
        PASS [   0.013s] (142/438) kiana-tui terminal::stdin_stream_tests::start_discards_a_pending_partial_utf8_sequence
        PASS [   0.017s] (143/438) kiana-tui terminal::paused_reader_tests::stdin_eof_is_reported_when_the_stream_closes
        PASS [   0.013s] (144/438) kiana-tui terminal::tests::env_dimension_matches_js_truthiness
        PASS [   0.014s] (145/438) kiana-tui terminal::stdin_stream_tests::stop_pauses_and_start_resumes_stdin
        PASS [   0.010s] (146/438) kiana-tui terminal::tests::terminal_notification_strips_control_characters
        PASS [   0.010s] (147/438) kiana-tui terminal::tests::terminal_notification_uses_osc9_with_title_and_body
        PASS [   0.012s] (148/438) kiana-tui terminal::tests::utc_time_parts_matches_known_values
        PASS [   0.012s] (149/438) kiana-tui terminal_colors::tests::color_mode_matches_ts_spelling
        PASS [   0.011s] (150/438) kiana-tui terminal_colors::tests::color_serializes_with_kind_tag
        PASS [   0.011s] (151/438) kiana-tui text::word_dict::tests::cjk_cut_points_match_icu78
        PASS [   0.010s] (152/438) kiana-tui text::word_dict::tests::thai_cut_points_match_icu78
        PASS [   0.011s] (153/438) kiana-tui text::word_dict::tests::lao_khmer_burmese_cut_points_match_icu78
        PASS [   0.022s] (154/438) kiana-tui tui::tests::container_mouse_focus_goes_to_the_hit_child_not_the_container
        PASS [   0.014s] (155/438) kiana-tui tui::tests::container_stacks_children_and_routes_mouse_by_height
        PASS [   0.012s] (156/438) kiana-tui tui::tests::focus_reaches_components_inside_the_layout_root_through_wrappers
        PASS [   0.211s] (157/438) kiana-tui terminal::drain_and_decoder_tests::drain_input_uses_data_arrival_times
        PASS [   0.010s] (158/438) kiana-tui tui::tests::overlay_percent_position_divides_before_multiplying_like_js
        PASS [   0.010s] (159/438) kiana-tui tui::tests::render_and_input_entries_flush_focus_flags_from_overlay_handles
        PASS [   0.010s] (160/438) kiana-tui tui::tests::size_value_percent_floors
        PASS [   0.222s] (161/438) kiana-tui terminal::paused_reader_tests::paused_stdin_reader_leaves_input_for_the_foreground_process
        PASS [   0.010s] (162/438) kiana-tui tui::tests::zero_sized_component_types_have_distinct_keys
        PASS [   0.079s] (163/438) kiana-tui tui::tests::color_query_timeout_counts_from_the_call_not_from_the_await
        PASS [   0.010s] (164/438) kiana-tui::editor accessors_return_lines_as_a_defensive_copy
        PASS [   0.011s] (165/438) kiana-tui::editor accessors_return_cursor_position
        PASS [   0.011s] (166/438) kiana-tui::editor autocomplete_aborts_active_at_autocomplete_when_typing_continues
        PASS [   0.012s] (167/438) kiana-tui::editor autocomplete_auto_applies_single_force_file_suggestion_without_showing_menu
        PASS [   0.014s] (168/438) kiana-tui::editor autocomplete_awaits_async_slash_command_argument_completions
        PASS [   0.020s] (169/438) kiana-tui::editor autocomplete_applies_exact_typed_slash_argument_value_on_enter_even_when_first_item_highlighted
        PASS [   0.012s] (170/438) kiana-tui::editor autocomplete_coalesces_tab_presses_within_one_synchronous_batch
        PASS [   0.012s] (171/438) kiana-tui::editor autocomplete_coalesces_typing_burst_into_single_request
        PASS [   0.012s] (172/438) kiana-tui::editor autocomplete_debounces_at_autocomplete_while_typing
        PASS [   0.018s] (173/438) kiana-tui::editor autocomplete_completes_chinese_path_prefixes_after_whitespace_or_cjk_punctuation_with_tab
        PASS [   0.012s] (174/438) kiana-tui::editor autocomplete_debounces_custom_trigger_characters_while_typing
        PASS [   0.072s] (175/438) kiana-tui tui::tests::timed_out_color_query_keeps_its_deadline_snapshot_after_da1_removes_it
        PASS [   0.010s] (176/438) kiana-tui::editor autocomplete_does_not_show_argument_completions_when_command_has_no_argument_completer
        PASS [   0.013s] (177/438) kiana-tui::editor autocomplete_debounces_hash_autocomplete_while_typing
        PASS [   0.014s] (178/438) kiana-tui::editor autocomplete_hides_when_backspacing_slash_command_to_empty
        PASS [   0.014s] (179/438) kiana-tui::editor autocomplete_highlights_unique_prefix_match_as_user_types
        PASS [   0.017s] (180/438) kiana-tui::editor autocomplete_ends_unquoted_trigger_and_debounce_contexts_at_whitespace_or_cjk_punctuation
        PASS [   0.031s] (181/438) kiana-tui::editor autocomplete_does_not_auto_trigger_after_cjk_letters_or_for_unprefixed_paths
        PASS [   0.010s] (182/438) kiana-tui::editor autocomplete_keeps_suggestions_open_when_typing_in_force_mode
        PASS [   0.010s] (183/438) kiana-tui::editor autocomplete_matches_bracket_trigger_character_at_start_of_line
        PASS [   0.012s] (184/438) kiana-tui::editor autocomplete_ignores_invalid_slash_command_argument_completion_results
        PASS [   0.010s] (185/438) kiana-tui::editor autocomplete_max_visible_is_clamped_and_triggers_render
        PASS [   0.010s] (186/438) kiana-tui::editor autocomplete_re_queries_the_picker_when_the_cursor_moves_back_into_the_command_name
        PASS [   0.016s] (187/438) kiana-tui::editor autocomplete_matches_bracket_trigger_characters_after_a_separator
        PASS [   0.012s] (188/438) kiana-tui::editor autocomplete_matches_cjk_punctuation_trigger_characters
        PASS [   0.015s] (189/438) kiana-tui::editor autocomplete_resets_custom_trigger_characters_when_provider_changes
        PASS [   0.017s] (190/438) kiana-tui::editor autocomplete_selects_first_prefix_match_on_enter_when_typed_arg_is_not_exact_match
        PASS [   0.018s] (191/438) kiana-tui::editor autocomplete_requests_path_completion_after_cjk_punctuation_only_on_tab
        PASS [   0.011s] (192/438) kiana-tui::editor autocomplete_shows_menu_when_force_file_has_multiple_suggestions
        PASS [   0.016s] (193/438) kiana-tui::editor autocomplete_selects_first_prefix_match_when_multiple_items_match
        PASS [   0.019s] (194/438) kiana-tui::editor autocomplete_triggers_and_debounces_symbol_completion_after_cjk_punctuation
        PASS [   0.015s] (195/438) kiana-tui::editor autocomplete_works_for_built_in_style_command_argument_completion_model_like
        PASS [   0.015s] (196/438) kiana-tui::editor backslash_converts_standalone_backslash_to_newline_on_enter
        PASS [   0.013s] (197/438) kiana-tui::editor backslash_does_not_trigger_newline_when_backslash_is_not_immediately_before_cursor
        PASS [   0.020s] (198/438) kiana-tui::editor backslash_inserts_backslash_normally_when_followed_by_other_characters
        PASS [   0.016s] (199/438) kiana-tui::editor backslash_inserts_immediately_no_buffering
        PASS [   0.018s] (200/438) kiana-tui::editor backslash_only_removes_one_backslash_when_multiple_are_present
        PASS [   0.011s] (201/438) kiana-tui::editor border_render_hooks_override_top_and_bottom_borders
        PASS [   0.010s] (202/438) kiana-tui::editor debounce_timer_requests_render_when_it_fires
        PASS [   0.011s] (203/438) kiana-tui::editor declined_force_completion_keeps_in_flight_request_alive
        PASS [   0.012s] (204/438) kiana-tui::editor default_render_has_three_lines_for_single_line_text
        PASS [   0.014s] (205/438) kiana-tui::editor disable_submit_prevents_submission_but_allows_newlines
        PASS [   0.010s] (206/438) kiana-tui::editor editor_can_be_used_as_editor_component_interface
        PASS [   0.009s] (207/438) kiana-tui::editor editor_render_at_content_width_one_with_wide_char_does_not_crash
        PASS [   0.009s] (208/438) kiana-tui::editor enter_while_autocomplete_refresh_is_in_flight_applies_completion_instead_of_submitting
        PASS [   0.011s] (209/438) kiana-tui::editor escape_cancels_autocomplete
        PASS [   0.011s] (210/438) kiana-tui::editor focused_render_emits_hardware_cursor_marker
        PASS [   0.009s] (211/438) kiana-tui::editor force_completion_during_in_flight_request_supersedes_its_result
        PASS [   0.014s] (212/438) kiana-tui::editor grapheme_does_not_exceed_terminal_width_with_emoji_at_wrap_boundary
        PASS [   0.011s] (213/438) kiana-tui::editor grapheme_handles_mixed_ascii_and_wide_characters_in_wrapping
        PASS [   0.012s] (214/438) kiana-tui::editor grapheme_renders_cursor_correctly_on_wide_characters
        PASS [   0.012s] (215/438) kiana-tui::editor grapheme_renders_isolated_thai_and_lao_am_clusters_without_width_drift
        PASS [   0.015s] (216/438) kiana-tui::editor grapheme_shows_cursor_at_end_of_line_before_wrap_and_wraps_on_next_char
        PASS [   0.015s] (217/438) kiana-tui::editor grapheme_wraps_cjk_characters_correctly
        PASS [   0.011s] (218/438) kiana-tui::editor grapheme_wraps_lines_correctly_when_text_contains_wide_emojis
        PASS [   0.012s] (219/438) kiana-tui::editor history_allows_non_consecutive_duplicates_in_history
        PASS [   0.010s] (220/438) kiana-tui::editor history_allows_opposite_direction_cursor_movement_within_multi_line_entry
        PASS [   0.014s] (221/438) kiana-tui::editor grapheme_wraps_long_text_with_emojis_at_correct_positions
        PASS [   0.012s] (222/438) kiana-tui::editor history_cycles_through_entries_on_repeated_up_arrow
        PASS [   0.011s] (223/438) kiana-tui::editor history_does_not_add_consecutive_duplicates_to_history
        PASS [   0.011s] (224/438) kiana-tui::editor history_does_not_add_empty_strings_to_history
        PASS [   0.011s] (225/438) kiana-tui::editor history_exits_history_mode_on_set_text
        PASS [   0.011s] (226/438) kiana-tui::editor history_exits_history_mode_when_typing_a_character
        PASS [   0.012s] (227/438) kiana-tui::editor history_does_nothing_on_up_arrow_when_history_is_empty
        PASS [   0.010s] (228/438) kiana-tui::editor history_navigates_forward_through_history_with_down_arrow
        PASS [   0.010s] (229/438) kiana-tui::editor history_jumps_to_start_before_entering_history_from_a_non_empty_draft
        PASS [   0.016s] (230/438) kiana-tui::editor history_limits_history_to_100_entries
        PASS [   0.010s] (231/438) kiana-tui::editor history_places_cursor_at_start_after_browsing_history_upward
        PASS [   0.011s] (232/438) kiana-tui::editor history_places_cursor_at_end_after_browsing_history_downward
        PASS [   0.012s] (233/438) kiana-tui::editor history_shows_most_recent_entry_on_up_arrow_when_editor_is_empty
        PASS [   0.008s] (234/438) kiana-tui::editor insert_text_at_cursor_expands_tabs_to_four_spaces
        PASS [   0.010s] (235/438) kiana-tui::editor history_uses_cursor_movement_instead_of_history_when_editor_has_content
        PASS [   0.009s] (236/438) kiana-tui::editor jump_backward_to_first_occurrence_before_cursor_on_same_line
        PASS [   0.010s] (237/438) kiana-tui::editor is_showing_autocomplete_is_a_pure_query
        PASS [   0.010s] (238/438) kiana-tui::editor jump_backward_across_multiple_lines
        PASS [   0.009s] (239/438) kiana-tui::editor jump_cancels_jump_mode_when_ctrl_bracket_is_pressed_again
        PASS [   0.010s] (240/438) kiana-tui::editor jump_cancels_jump_mode_on_escape_and_processes_the_escape
        PASS [   0.010s] (241/438) kiana-tui::editor jump_cancels_backward_jump_mode_when_ctrl_alt_bracket_is_pressed_again
        PASS [   0.010s] (242/438) kiana-tui::editor jump_does_nothing_when_character_is_not_found_backward
        PASS [   0.010s] (243/438) kiana-tui::editor jump_does_nothing_when_character_is_not_found_forward
        PASS [   0.011s] (244/438) kiana-tui::editor jump_forward_across_multiple_lines
        PASS [   0.009s] (245/438) kiana-tui::editor jump_handles_empty_text_gracefully
        PASS [   0.011s] (246/438) kiana-tui::editor jump_forward_to_first_occurrence_of_character_on_same_line
        PASS [   0.011s] (247/438) kiana-tui::editor jump_forward_to_next_occurrence_after_cursor
        PASS [   0.009s] (248/438) kiana-tui::editor jump_resets_last_action_when_jumping
        PASS [   0.010s] (249/438) kiana-tui::editor jump_is_case_sensitive
        PASS [   0.013s] (250/438) kiana-tui::editor jump_searches_for_special_characters
        PASS [   0.013s] (251/438) kiana-tui::editor kill_ring_alt_d_at_end_of_line_deletes_newline
        PASS [   0.013s] (252/438) kiana-tui::editor kill_ring_alt_d_deletes_word_forward_and_saves_to_ring
        PASS [   0.013s] (253/438) kiana-tui::editor kill_ring_alt_y_cycles_through_ring_after_ctrl_y
        PASS [   0.011s] (254/438) kiana-tui::editor kill_ring_alt_y_does_nothing_if_not_preceded_by_yank
        PASS [   0.011s] (255/438) kiana-tui::editor kill_ring_alt_y_does_nothing_if_ring_has_at_most_one_entry
        PASS [   0.011s] (256/438) kiana-tui::editor kill_ring_backward_deletions_prepend_forward_deletions_append_during_accumulation
        PASS [   0.010s] (257/438) kiana-tui::editor kill_ring_consecutive_deletions_across_lines_coalesce_into_one_entry
        PASS [   0.012s] (258/438) kiana-tui::editor kill_ring_consecutive_ctrl_w_accumulates_into_one_entry
        PASS [   0.009s] (259/438) kiana-tui::editor kill_ring_ctrl_k_at_line_end_deletes_newline_and_coalesces
        PASS [   0.009s] (260/438) kiana-tui::editor kill_ring_ctrl_u_accumulates_multiline_deletes_including_newlines
        PASS [   0.010s] (261/438) kiana-tui::editor kill_ring_ctrl_k_saves_deleted_text
        PASS [   0.009s] (262/438) kiana-tui::editor kill_ring_ctrl_u_saves_deleted_text
        PASS [   0.011s] (263/438) kiana-tui::editor kill_ring_ctrl_w_saves_deleted_text_and_ctrl_y_yanks_it
        PASS [   0.011s] (264/438) kiana-tui::editor kill_ring_ctrl_y_does_nothing_when_ring_is_empty
        PASS [   0.011s] (265/438) kiana-tui::editor kill_ring_handles_yank_in_middle_of_text
        PASS [   0.013s] (266/438) kiana-tui::editor kill_ring_handles_yank_pop_in_middle_of_text
        PASS [   0.012s] (267/438) kiana-tui::editor kill_ring_non_delete_actions_break_kill_accumulation
        PASS [   0.014s] (268/438) kiana-tui::editor kill_ring_multiline_yank_and_yank_pop_in_middle_of_text
        PASS [   0.323s] (269/438) kiana-tui::editor autocomplete_re_triggers_cjk_path_completion_after_accepting_directories_and_deleting
        PASS [   0.009s] (270/438) kiana-tui::editor kitty_ignores_printable_csi_u_sequences_with_unsupported_modifiers
        PASS [   0.009s] (271/438) kiana-tui::editor kitty_inserts_shifted_csi_u_letters_as_text
        PASS [   0.012s] (272/438) kiana-tui::editor kill_ring_non_yank_actions_break_alt_y_chain
        PASS [   0.012s] (273/438) kiana-tui::editor kill_ring_rotation_persists_after_cycling
        PASS [   0.011s] (274/438) kiana-tui::editor kitty_inserts_shifted_xterm_modify_other_keys_letters_as_text
        PASS [   0.010s] (275/438) kiana-tui::editor mouse_click_on_border_only_focuses
        PASS [   0.012s] (276/438) kiana-tui::editor mouse_click_on_autocomplete_row_uses_rendered_count_plus_two_and_applies_selection
        PASS [   0.012s] (277/438) kiana-tui::editor mouse_click_on_autocomplete_row_while_refresh_is_in_flight_applies_completion
        PASS [   0.011s] (278/438) kiana-tui::editor mouse_click_positions_cursor_on_clicked_grapheme
        PASS [   0.019s] (279/438) kiana-tui::editor padding_x_adds_left_and_right_padding_and_keeps_total_width
        PASS [   0.021s] (280/438) kiana-tui::editor mouse_non_click_events_are_not_handled
        PASS [   0.011s] (281/438) kiana-tui::editor padding_x_is_normalized_and_triggers_render
        PASS [   0.022s] (282/438) kiana-tui::editor new_request_cancels_pending_debounce_timer
        PASS [   0.016s] (283/438) kiana-tui::editor paste_creates_a_marker_for_large_pastes
        PASS [   0.020s] (284/438) kiana-tui::editor paste_does_not_crash_when_marker_is_wider_than_terminal_width
        PASS [   0.027s] (285/438) kiana-tui::editor paste_does_not_crash_when_text_and_marker_exceed_width_with_cursor_on_marker
        PASS [   0.015s] (286/438) kiana-tui::editor paste_does_not_treat_manually_typed_marker_like_text_as_atomic
        PASS [   0.033s] (287/438) kiana-tui::editor paste_does_not_get_stuck_moving_down_from_a_multi_visual_line_marker
        PASS [   0.017s] (288/438) kiana-tui::editor paste_expands_large_pasted_content_literally_in_get_expanded_text
        PASS [   0.011s] (289/438) kiana-tui::editor paste_expands_tabs_to_four_spaces
        PASS [   0.019s] (290/438) kiana-tui::editor paste_handles_multiple_markers_in_same_line
        PASS [   0.013s] (291/438) kiana-tui::editor paste_renumbering_appends_undefined_for_marker_without_suffix
        PASS [   0.014s] (292/438) kiana-tui::editor paste_renumbers_the_registry_in_ascending_id_order_when_markers_are_out_of_order_in_text
        PASS [   0.020s] (293/438) kiana-tui::editor paste_preserves_sticky_column_when_navigating_through_marker_line
        PASS [   0.017s] (294/438) kiana-tui::editor paste_snaps_to_the_marker_start_when_navigating_down_into_it
        PASS [   0.016s] (295/438) kiana-tui::editor paste_submits_large_pasted_content_literally
        PASS [   0.023s] (296/438) kiana-tui::editor paste_skips_marker_continuation_visual_lines_when_preferred_col_falls_in_marker_tail
        PASS [   0.020s] (297/438) kiana-tui::editor paste_treats_marker_as_single_unit_for_backspace
        PASS [   0.020s] (298/438) kiana-tui::editor paste_treats_marker_as_single_unit_for_forward_delete
        PASS [   0.020s] (299/438) kiana-tui::editor paste_treats_marker_as_single_unit_for_left_arrow
        PASS [   0.017s] (300/438) kiana-tui::editor paste_treats_marker_as_single_unit_for_right_arrow
        PASS [   0.020s] (301/438) kiana-tui::editor paste_treats_marker_as_single_unit_for_word_movement
        PASS [   0.012s] (302/438) kiana-tui::editor paste_undo_after_set_text_restores_markers_and_registry
        PASS [   0.018s] (303/438) kiana-tui::editor paste_undo_after_marker_deletion_restores_the_paste_registry
        PASS [   0.019s] (304/438) kiana-tui::editor paste_undo_after_deleting_the_first_of_two_markers_restores_both_registry_entries
        PASS [   0.014s] (305/438) kiana-tui::editor paste_undo_restores_marker_after_backspace_deletion
        PASS [   0.009s] (306/438) kiana-tui::editor render_scrolls_to_keep_cursor_visible
        PASS [   0.011s] (307/438) kiana-tui::editor render_clamps_padding_to_half_the_width
        PASS [   0.013s] (308/438) kiana-tui::editor render_wide_text_at_tiny_widths_does_not_crash
        PASS [   0.023s] (309/438) kiana-tui::editor paste_word_wrap_re_checks_overflow_after_backtracking_to_wrap_opportunity
        PASS [   0.011s] (310/438) kiana-tui::editor scroll_indicators_center_on_wide_borders
        PASS [   0.011s] (311/438) kiana-tui::editor scroll_indicators_keep_truncated_indicators_within_width_and_preserve_color_issue_6962
        PASS [   0.010s] (312/438) kiana-tui::editor set_text_expands_tabs_to_four_spaces
        PASS [   0.015s] (313/438) kiana-tui::editor sticky_handles_editor_resizes_when_preferred_visual_col_is_on_a_different_line
        PASS [   0.014s] (314/438) kiana-tui::editor sticky_handles_editor_resizes_when_preferred_visual_col_is_on_the_same_line
        PASS [   0.015s] (315/438) kiana-tui::editor sticky_handles_multiple_consecutive_up_down_movements
        PASS [   0.014s] (316/438) kiana-tui::editor sticky_handles_set_text_resetting_sticky_column
        PASS [   0.011s] (317/438) kiana-tui::editor sticky_preserves_target_column_when_moving_down_through_a_shorter_line
        PASS [   0.012s] (318/438) kiana-tui::editor sticky_moves_correctly_through_wrapped_visual_lines_without_getting_stuck
        PASS [   0.012s] (319/438) kiana-tui::editor sticky_preserves_target_column_when_moving_up_through_a_shorter_line
        PASS [   0.014s] (320/438) kiana-tui::editor sticky_resets_on_backspace
        PASS [   0.011s] (321/438) kiana-tui::editor sticky_resets_on_ctrl_a_move_to_line_start
        PASS [   0.012s] (322/438) kiana-tui::editor sticky_resets_on_ctrl_e_move_to_line_end
        PASS [   0.012s] (323/438) kiana-tui::editor sticky_resets_on_horizontal_movement_left_arrow
        PASS [   0.013s] (324/438) kiana-tui::editor sticky_resets_on_horizontal_movement_right_arrow
        PASS [   0.012s] (325/438) kiana-tui::editor sticky_resets_on_typing
        PASS [   0.013s] (326/438) kiana-tui::editor sticky_resets_on_undo
        PASS [   0.012s] (327/438) kiana-tui::editor sticky_resets_on_word_movement_ctrl_left
        PASS [   0.015s] (328/438) kiana-tui::editor sticky_resets_on_word_movement_ctrl_right
        PASS [   0.013s] (329/438) kiana-tui::editor sticky_sets_preferred_visual_col_when_pressing_right_at_end_of_prompt_last_line
        PASS [   0.023s] (330/438) kiana-tui::editor sticky_rewrapped_lines_target_fits_current_visual_column
        PASS [   0.019s] (331/438) kiana-tui::editor sticky_rewrapped_lines_target_shorter_than_current_visual_column
        PASS [   0.012s] (332/438) kiana-tui::editor tab_while_autocomplete_refresh_is_in_flight_applies_completion
        PASS [   0.011s] (333/438) kiana-tui::editor undo_clears_undo_stack_on_submit
        PASS [   0.015s] (334/438) kiana-tui::editor undo_coalesces_consecutive_word_characters_into_one_undo_unit
        PASS [   0.015s] (335/438) kiana-tui::editor undo_cursor_movement_starts_new_undo_unit
        PASS [   0.014s] (336/438) kiana-tui::editor undo_decodes_csi_u_ctrl_letter_sequences_inside_bracketed_paste
        PASS [   0.011s] (337/438) kiana-tui::editor undo_does_not_trigger_autocomplete_during_single_line_paste
        PASS [   0.010s] (338/438) kiana-tui::editor undo_does_nothing_when_undo_stack_is_empty
        PASS [   0.010s] (339/438) kiana-tui::editor undo_insert_text_at_cursor_handles_multiline_text
        PASS [   0.013s] (340/438) kiana-tui::editor undo_exits_history_browsing_mode_on_undo
        PASS [   0.010s] (341/438) kiana-tui::editor undo_insert_text_at_cursor_normalizes_crlf_and_cr_line_endings
        PASS [   0.008s] (342/438) kiana-tui::editor undo_undoes_autocomplete
        PASS [   0.013s] (343/438) kiana-tui::editor undo_no_op_delete_operations_do_not_push_undo_snapshots
        PASS [   0.012s] (344/438) kiana-tui::editor undo_restores_to_pre_history_state_even_after_multiple_history_navigations
        PASS [   0.011s] (345/438) kiana-tui::editor undo_undoes_backspace
        PASS [   0.013s] (346/438) kiana-tui::editor undo_undoes_ctrl_k_delete_to_line_end
        PASS [   0.011s] (347/438) kiana-tui::editor undo_undoes_forward_delete
        PASS [   0.015s] (348/438) kiana-tui::editor undo_undoes_ctrl_w_delete_word_backward
        PASS [   0.017s] (349/438) kiana-tui::editor undo_undoes_ctrl_u_delete_to_line_start
        PASS [   0.015s] (350/438) kiana-tui::editor undo_undoes_insert_text_at_cursor_atomically
        PASS [   0.017s] (351/438) kiana-tui::editor undo_undoes_multi_line_paste_atomically
        PASS [   0.015s] (352/438) kiana-tui::editor undo_undoes_newlines_and_signals_next_word_to_capture_state
        PASS [   0.018s] (353/438) kiana-tui::editor undo_undoes_set_text_to_empty_string
        PASS [   0.016s] (354/438) kiana-tui::editor undo_undoes_single_line_paste_atomically
        PASS [   0.013s] (355/438) kiana-tui::editor undo_undoes_spaces_one_at_a_time
        PASS [   0.014s] (356/438) kiana-tui::editor undo_undoes_yank
        PASS [   0.011s] (357/438) kiana-tui::editor unicode_ctrl_right_uses_node_chinese_segments
        PASS [   0.011s] (358/438) kiana-tui::editor unicode_ctrl_right_uses_node_hiragana_segments
        PASS [   0.011s] (359/438) kiana-tui::editor unicode_deletes_words_correctly_with_ctrl_w_and_alt_backspace
        PASS [   0.016s] (360/438) kiana-tui::editor unicode_deletes_multi_code_unit_emojis_with_single_backspace
        PASS [   0.015s] (361/438) kiana-tui::editor unicode_deletes_single_code_unit_umlauts_with_backspace
        PASS [   0.014s] (362/438) kiana-tui::editor unicode_inserts_characters_at_correct_position_after_cursor_movement_over_umlauts
        PASS [   0.017s] (363/438) kiana-tui::editor unicode_handles_mixed_cjk_and_ascii_word_movement
        PASS [   0.012s] (364/438) kiana-tui::editor unicode_moves_cursor_across_multi_code_unit_emojis_with_single_arrow_key
        PASS [   0.015s] (365/438) kiana-tui::editor unicode_inserts_mixed_ascii_umlauts_and_emojis_as_literal_text
        PASS [   0.012s] (366/438) kiana-tui::editor unicode_moves_cursor_to_document_start_on_ctrl_a_and_inserts_at_beginning
        PASS [   0.009s] (367/438) kiana-tui::editor unicode_replaces_entire_document_with_unicode_text_via_set_text
        PASS [   0.012s] (368/438) kiana-tui::editor unicode_preserves_umlauts_across_line_breaks
        PASS [   0.015s] (369/438) kiana-tui::editor unicode_navigates_words_correctly_with_ctrl_left_right
        PASS [   0.010s] (370/438) kiana-tui::editor word_wrap_breaks_long_whitespace_at_line_boundary_2
        PASS [   0.011s] (371/438) kiana-tui::editor word_wrap_breaks_long_whitespace_at_line_boundary
        PASS [   0.012s] (372/438) kiana-tui::editor unicode_stops_at_fullwidth_chinese_punctuation_issue_4972
        PASS [   0.011s] (373/438) kiana-tui::editor word_wrap_breaks_long_words_urls_at_character_level
        PASS [   0.011s] (374/438) kiana-tui::editor word_wrap_breaks_whitespace_spanning_full_lines
        PASS [   0.009s] (375/438) kiana-tui::editor word_wrap_handles_empty_string
        PASS [   0.011s] (376/438) kiana-tui::editor word_wrap_does_not_start_lines_with_leading_whitespace_after_word_wrap
        PASS [   0.013s] (377/438) kiana-tui::editor word_wrap_force_breaks_when_wide_char_after_word_boundary_wrap_still_overflows
        PASS [   0.009s] (378/438) kiana-tui::editor word_wrap_handles_single_word_that_fits_exactly
        PASS [   0.011s] (379/438) kiana-tui::editor word_wrap_keeps_whitespace_at_terminal_width_boundary_on_same_line
        PASS [   0.013s] (380/438) kiana-tui::editor word_wrap_handles_unbreakable_word_filling_width_exactly_followed_by_space
        PASS [   0.015s] (381/438) kiana-tui::editor word_wrap_keeps_word_with_multi_space_and_following_word_together_when_they_fit
        PASS [   0.009s] (382/438) kiana-tui::editor word_wrap_line_preserves_single_grapheme_wider_than_max_width
        PASS [   0.013s] (383/438) kiana-tui::editor word_wrap_keeps_word_with_multi_space_when_they_fill_width_exactly
        PASS [   0.014s] (384/438) kiana-tui::editor word_wrap_preserves_multiple_spaces_within_words_on_same_line
        PASS [   0.017s] (385/438) kiana-tui::editor word_wrap_single_wide_grapheme_wider_than_max_width_is_preserved
        PASS [   0.012s] (386/438) kiana-tui::editor word_wrap_splits_oversized_atomic_segment_across_multiple_chunks
        PASS [   0.016s] (387/438) kiana-tui::editor word_wrap_splits_consecutive_oversized_atomic_segments
        PASS [   0.015s] (388/438) kiana-tui::editor word_wrap_splits_oversized_atomic_segment_at_end_of_line
        PASS [   0.013s] (389/438) kiana-tui::editor word_wrap_splits_when_word_plus_multi_space_plus_word_exceeds_width
        PASS [   0.013s] (390/438) kiana-tui::editor word_wrap_splits_oversized_atomic_segment_at_start_of_line
        PASS [   0.015s] (391/438) kiana-tui::editor word_wrap_wraps_at_word_boundaries_instead_of_mid_word
        PASS [   0.011s] (392/438) kiana-tui::editor word_wrap_wraps_word_to_next_line_when_it_fits_width_but_not_remaining_space
        PASS [   0.012s] (393/438) kiana-tui::editor word_wrap_wraps_word_to_next_line_when_it_ends_exactly_at_terminal_width
        PASS [   0.020s] (394/438) kiana-tui::editor word_wrap_wraps_normally_after_oversized_atomic_segment
        PASS [   0.011s] (395/438) kiana-tui::editor_history_keybindings browses_history_directly_without_first_moving_the_cursor
        PASS [   0.012s] (396/438) kiana-tui::editor_paste collapse_disabled
        PASS [   0.010s] (397/438) kiana-tui::editor_paste invalid_threshold_clamped
        PASS [   0.016s] (398/438) kiana-tui::editor_paste attachment_markers_support_deletion_undo_and_submission
        PASS [   0.013s] (399/438) kiana-tui::editor_paste paste_collapse_thresholds
        PASS [   0.034s] (400/438) kiana-tui::paste_store cleanup_skips_a_symlinked_root
        PASS [   0.040s] (401/438) kiana-tui::editor_paste stored_paste_survives_a_new_editor_and_retains_missing_marker
        PASS [   0.035s] (402/438) kiana-tui::paste_store concurrent_identical_writes_deduplicate
        PASS [   0.044s] (403/438) kiana-tui::paste_store cleanup_respects_cutoff
        PASS [   0.019s] (404/438) kiana-tui::paste_store missing_file_degrades
        PASS [   0.019s] (405/438) kiana-tui::paste_store persist_across_instances
        PASS [   0.032s] (406/438) kiana-tui::paste_store file_mode_0600
        PASS [   0.010s] (407/438) kiana-tui::paste_store stray_tmp_never_read_and_startup_only_cleans_stale_temp_files
        PASS [   0.010s] (408/438) kiana-tui::paste_store unwritable_directory_falls_back_once
        PASS [   0.040s] (409/438) kiana-tui::paste_store matches_sha256_vectors
        PASS [   0.014s] (410/438) kiana-tui::word_navigation backward_basic_words_hello_world
        PASS [   0.013s] (411/438) kiana-tui::word_navigation backward_cjk_mixed
        PASS [   0.022s] (412/438) kiana-tui::paste_store write_is_atomic_rename
        PASS [   0.013s] (413/438) kiana-tui::word_navigation backward_colon_foo_bar
        PASS [   0.010s] (414/438) kiana-tui::word_navigation backward_cursor_at_0_returns_0
        PASS [   0.011s] (415/438) kiana-tui::word_navigation backward_dotted_foo_bar
        PASS [   0.010s] (416/438) kiana-tui::word_navigation backward_skips_whitespace_then_atomic_marker_as_one_unit
        PASS [   0.012s] (417/438) kiana-tui::word_navigation backward_path_path_to_file
        PASS [   0.011s] (418/438) kiana-tui::word_navigation backward_punctuation_run_foo_bar
        PASS [   0.012s] (419/438) kiana-tui::word_navigation backward_skips_word_then_stops_before_atomic_marker
        PASS [   0.011s] (420/438) kiana-tui::word_navigation backward_whitespace_at_boundaries
        PASS [   0.010s] (421/438) kiana-tui::word_navigation cursor_inside_a_surrogate_pair_rounds_like_ts
        PASS [   0.012s] (422/438) kiana-tui::word_navigation backward_thai_uses_the_icu78_dictionary_boundary
        PASS [   0.011s] (423/438) kiana-tui::word_navigation forward_basic_words_hello_world
        PASS [   0.012s] (424/438) kiana-tui::word_navigation forward_chinese_uses_the_icu78_dictionary_boundary
        PASS [   0.011s] (425/438) kiana-tui::word_navigation forward_colon_foo_bar
        PASS [   0.013s] (426/438) kiana-tui::word_navigation forward_cjk_mixed
        PASS [   0.010s] (427/438) kiana-tui::word_navigation forward_cursor_at_end_returns_end
        PASS [   0.010s] (428/438) kiana-tui::word_navigation forward_dotted_foo_bar
        PASS [   0.010s] (429/438) kiana-tui::word_navigation forward_path_path_to_file
        PASS [   0.012s] (430/438) kiana-tui::word_navigation forward_japanese_hiragana_follows_node_segments
        PASS [   0.010s] (431/438) kiana-tui::word_navigation forward_punctuation_run_foo_bar
        PASS [   0.009s] (432/438) kiana-tui::word_navigation forward_skips_atomic_marker_as_one_unit
        PASS [   0.012s] (433/438) kiana-tui::word_navigation forward_thai_uses_the_icu78_dictionary_boundary
        PASS [   0.012s] (434/438) kiana-tui::word_navigation forward_whitespace_at_boundaries
        PASS [   0.011s] (435/438) kiana-tui::word_navigation katakana_word_with_prolonged_mark_moves_as_one_unit
        PASS [   0.014s] (436/438) kiana-tui::word_navigation non_word_like_hangul_segment_is_skipped_whole
        PASS [   0.012s] (437/438) kiana-tui::word_navigation underscore_runs_stop_at_the_segment_not_past_it
        PASS [   0.012s] (438/438) kiana-tui::word_navigation thai_words_move_by_dictionary_segments
────────────
     Summary [   1.856s] 438 tests run: 438 passed, 0 skipped
```

### 5. 格式差异计数

```bash
rustfmt --edition 2024 --check crates/kiana-tui/src/components/editor/mod.rs 2>&1 | grep -c '^Diff in' || true
```

```text
0
```

### 6. 编辑器目录的 Git 状态

```bash
git status --short -- crates/kiana-tui/src/components/editor/
```

```text
 M crates/kiana-tui/src/components/editor/mod.rs
?? crates/kiana-tui/src/components/editor/autocomplete_menu.rs
?? crates/kiana-tui/src/components/editor/autocomplete_request.rs
?? crates/kiana-tui/src/components/editor/component.rs
?? crates/kiana-tui/src/components/editor/editing.rs
?? crates/kiana-tui/src/components/editor/history.rs
?? crates/kiana-tui/src/components/editor/input.rs
?? crates/kiana-tui/src/components/editor/navigation.rs
?? crates/kiana-tui/src/components/editor/paste.rs
?? crates/kiana-tui/src/components/editor/render.rs
?? crates/kiana-tui/src/components/editor/segments.rs
?? crates/kiana-tui/src/components/editor/tests.rs
?? crates/kiana-tui/src/components/editor/undo.rs
?? crates/kiana-tui/src/components/editor/utf16.rs
?? crates/kiana-tui/src/components/editor/wrapping.rs
```

## 补充结构核验与文档检查

```text
Editor 固有方法：原有 116，拆分后 116
生产顶层语法项：原有 69，拆分后 69
单元测试语法项：原有 4，拆分后 4
消失或移动后内容变化的语法项 []
新增或内容变化的语法项 []
editor 公开类型保留原定义模块，PasteStore 与 word_wrap_line 可通过 editor 导入。
paste_store.rs 与 HEAD 逐字节相同。
crate 根的 Editor、EditorOptions、EditorTheme 重导出语句完整。
```

```bash
cargo doc -p kiana-tui --no-deps
```

```text
 Documenting kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 3.46s
   Generated /data/cargo-target/doc/kiana_tui/index.html
```
