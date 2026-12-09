# W16-S9 执行结果

2026 年 12 月 3 日（北京时间）完成。`UIKIT-001`、`UIKIT-002` 以及本切片要求的 `UIKIT-003`、`UIKIT-005` 修复均已实现。最终五条验收命令全部退出 0。Nextest 在 14 个测试二进制中执行 102 项，全部通过。

## 实现与回归验证

| 审计项 | 实现与验证 |
| --- | --- |
| `UIKIT-001` · 授权 URL | 构造和提示刷新使用同一校验路径。原始目标必须为带有效主机的 HTTP(S) URL，长度上限为 8 KiB，拒绝 C0、C1、DEL、BiDi 控制符和原始空白。显示内容先经 `sanitize_single_line`。非法地址只显示清洗后的纯文本，超长预览在 UTF-8 字符边界截断。复制继续使用原始 URL，复制错误先清洗再渲染。测试覆盖控制符、有效和无效地址、长度边界以及复制时 URL 已变化的情况。 |
| `UIKIT-001` · Diff 输入 | `render_diff` 和 `render_diff_page` 在解析及添加样式前执行终端清洗，`render_diff_with_options` 经过分页入口。保留换行和制表符，丢弃输入提供的终端样式、超链接、其他控制序列及 BiDi 控制符。逐行清洗使未闭合序列的影响局限在本行。回归测试覆盖编号 Diff 和 Unified Diff 的入口输出、控制序列与未闭合序列。 |
| `UIKIT-002` · 词级熔断 | 两种词级算法共享每行 8 KiB、每对合计 512 token、最大编辑距离 256 的上限。原始 Diff 超过 512 KiB 或 4,096 行时跳过词级和语法高亮。每次渲染另有 262,144 单位的共享预算，对词级输入字节、Myers 前沿与 token 比较或 LCS 表格单元计费。超限或词级空白归并失败时保留整行着色。编号行解析只用正则捕获前缀，正文单独检查换行字符。测试分别触发了单行字节、token、编辑距离、总字节和总行数上限。 |
| `UIKIT-003` · 主题回退 | 移除 7 处依赖全局 `THEME` 已初始化的 `expect`。新辅助函数读取可用主题，未初始化或禁色时使用纯文本样式。`BorderedLoader` 的取消提示与边框使用同一主题来源，显式传入的快照继续生效。全局主题切换后，组件失效会刷新取消提示及授权组件样式。独立进程测试验证了未初始化和设置 `NO_COLOR` 的渲染路径。 |
| `UIKIT-005` · Unified Diff | 默认分页保留已解析的 Unified Diff 行，根据增删类型着色并按配置显示行号及裁剪上下文。直接调用 `render_diff` 也能识别标准 hunk 并着色，保留原始增删前缀。测试断言标准 patch 与主题预览所用的裸 hunk 都发出增删主题色。编号格式保留原有输出规则，其黄金样例继续通过。 |

## 100 KiB 压缩 JS 回归

用例替换两条各 100 KiB 的压缩 JS 行，断言两个入口均保留完整行内容和增删颜色，每个入口的回归上限为 500 ms。最终未优化测试构建的实测结果为 `render_diff` **30.168320 ms**，`render_diff_with_options` **24.002973 ms**。该时间包含清洗、解析和整行输出。整行渲染成本仍随实际输入和输出文本规模增长。

## 范围与架构门槛

写入范围为 `crates/kiana-ui-kit` 和本报告。Git 操作仅用于读工作区和基线。根 `Cargo.toml`、`Cargo.lock` 的执行前后 SHA-256 一致。生产源码中没有新增 `serde_json::to_string` 调用。

| 文件 | 生产行数 | 最长生产函数行数 | 内联测试行数 |
| --- | ---: | ---: | ---: |
| `src/diff.rs` | 1,520（上限 1,614） | 94（上限 99） | 251（上限 252） |
| `src/diff_word.rs` | 150 | 55 | 0 |
| `src/theme.rs`（新增） | 18（上限 600） | 4（上限 120） | 0 |

## 验收命令与原始输出

环境为 Linux x86_64、Rust 1.99.1、cargo-nextest 0.9.151。为运行现有 ANSI 着色断言，验收进程设为 `TERM=xterm-256color` 且清除继承的 `NO_COLOR`。禁色行为由独立测试显式设置 `NO_COLOR=1` 验证。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

首轮 Nextest 退出 100，101 项通过，唯一失败是 `syntax_highlight` 样张。当前主题依赖已为操作符和默认代码片段分别输出样式。核对 `=` 的主题 token 后，更新样张及操作符断言。随后把大行正则捕获限制在行首，并重跑全部五条命令。以下为最终一轮输出。

### `cargo fmt -p kiana-ui-kit -- --check`

退出码 `0`。

标准输出和标准错误均为空。

### `cargo check -p kiana-ui-kit --all-targets`

退出码 `0`。

```text
    Checking kiana-ui-kit v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ui-kit)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.55s
```

### `cargo clippy -p kiana-ui-kit --lib --bins --no-deps -- -D warnings`

退出码 `0`。

```text
    Checking kiana-ui-kit v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ui-kit)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.93s
```

### `cargo nextest run -p kiana-ui-kit --test-threads 4`

退出码 `0`。

<details>
<summary>展开 Nextest 原始输出</summary>

```text
   Compiling kiana-ui-kit v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ui-kit)
    Finished `test` profile [unoptimized] target(s) in 5.36s
────────────
 Nextest run ID 9c2edab4-f86d-4d3a-b166-3d26837a478b with nextest profile: default
    Starting 102 tests across 14 binaries
        PASS [   0.011s] (  1/102) kiana-ui-kit auth_url::tests::click_hint_depends_on_platform
        PASS [   0.012s] (  2/102) kiana-ui-kit diff::tests::diff_words_absorbs_pure_whitespace_differences
        PASS [   0.012s] (  3/102) kiana-ui-kit diff::tests::diff_words_deletes_a_word_and_keeps_whitespace
        PASS [   0.012s] (  4/102) kiana-ui-kit diff::tests::diff_words_handles_identity_and_empty_inputs
        PASS [   0.011s] (  5/102) kiana-ui-kit diff::tests::diff_words_replaces_a_word
        PASS [   0.014s] (  6/102) kiana-ui-kit diff::tests::diff_words_multi_word_change
        PASS [   0.011s] (  7/102) kiana-ui-kit diff::tests::diff_words_splits_cjk_per_character
        PASS [   0.013s] (  8/102) kiana-ui-kit diff::tests::parse_diff_line_preserves_captures_verbatim
        PASS [   0.022s] (  9/102) kiana-ui-kit diff::tests::render_diff_empty_input_renders_one_empty_context_line
        PASS [   0.024s] ( 10/102) kiana-ui-kit diff::tests::render_diff_multi_line_block_shows_removed_before_added
        PASS [   0.029s] ( 11/102) kiana-ui-kit diff::tests::render_diff_trailing_newline_keeps_an_empty_context_line
        PASS [   0.038s] ( 12/102) kiana-ui-kit diff::tests::render_diff_single_line_change_uses_intra_line_diff
        PASS [   0.012s] ( 13/102) kiana-ui-kit diff::tests::replace_tabs_uses_three_spaces
        PASS [   0.018s] ( 14/102) kiana-ui-kit diff::tests::render_intra_line_diff_strips_only_the_first_leading_whitespace
        PASS [   0.009s] ( 15/102) kiana-ui-kit keybinding_hints::tests::capitalizes_only_the_first_character
        PASS [   0.010s] ( 16/102) kiana-ui-kit keybinding_hints::tests::capitalizes_with_js_utf16_expansion_semantics
        PASS [   0.008s] ( 17/102) kiana-ui-kit keybinding_hints::tests::empty_key_list_formats_to_empty_string
        PASS [   0.013s] ( 18/102) kiana-ui-kit keybinding_hints::tests::formats_key_parts_with_plus_and_slash
        PASS [   0.011s] ( 19/102) kiana-ui-kit keybinding_hints::tests::maps_alt_to_option_only_on_macos
        PASS [   0.014s] ( 20/102) kiana-ui-kit keybinding_hints::tests::non_capitalized_formatting_preserves_the_original_text
        PASS [   0.020s] ( 21/102) kiana-ui-kit::auth_url copy_failure_shows_error_message_verbatim
        PASS [   0.026s] ( 22/102) kiana-ui-kit::auth_url copy_feedback_revalidates_mutated_url_and_sanitizes_error_text
        PASS [   0.152s] ( 23/102) kiana-ui-kit diff::tests::numbered_diff_golden_fixtures_match_marked_text
        PASS [   0.025s] ( 24/102) kiana-ui-kit::auth_url copy_success_shows_copied_hint
        PASS [   0.023s] ( 25/102) kiana-ui-kit::auth_url invalidate_and_mouse_delegate_without_panicking
        PASS [   0.024s] ( 26/102) kiana-ui-kit::auth_url hint_with_unbound_copy_key_keeps_the_leading_space
        PASS [   0.021s] ( 27/102) kiana-ui-kit::auth_url only_well_formed_http_and_https_targets_receive_links
        PASS [   0.023s] ( 28/102) kiana-ui-kit::auth_url renders_url_hyperlink_and_key_hint
        PASS [   0.025s] ( 29/102) kiana-ui-kit::auth_url raw_controls_and_bidi_characters_disable_links_and_are_removed_from_display
        PASS [   0.032s] ( 30/102) kiana-ui-kit::auth_url renders_within_every_width
        PASS [   0.021s] ( 31/102) kiana-ui-kit::bordered_loader border_uses_the_theme_border_token
        PASS [   0.032s] ( 32/102) kiana-ui-kit::auth_url url_length_is_bounded_in_bytes_and_preview_keeps_utf8_intact
        PASS [   0.021s] ( 33/102) kiana-ui-kit::bordered_loader cancellable_forwards_input_and_cancels_signal
        PASS [   0.022s] ( 34/102) kiana-ui-kit::bordered_loader cancellable_layout_and_hint
        PASS [   0.024s] ( 35/102) kiana-ui-kit::bordered_loader dispose_is_idempotent_and_stops_the_timer
        PASS [   0.024s] ( 36/102) kiana-ui-kit::bordered_loader empty_message_renders_safely_at_every_width
        PASS [   0.027s] ( 37/102) kiana-ui-kit::bordered_loader follows_theme_switches_when_constructed_with_the_global_theme
        PASS [   0.019s] ( 38/102) kiana-ui-kit::bordered_loader non_cancellable_ignores_input_and_has_no_hint
        PASS [   0.027s] ( 39/102) kiana-ui-kit::bordered_loader keeps_an_explicit_theme_instance_as_a_snapshot
        PASS [   0.020s] ( 40/102) kiana-ui-kit::bordered_loader timer_ticks_request_render_through_the_proxy
        PASS [   0.022s] ( 41/102) kiana-ui-kit::bordered_loader renders_within_every_width
        PASS [   0.022s] ( 42/102) kiana-ui-kit::countdown_timer ceil_rounds_up_fractions
        PASS [   0.329s] ( 43/102) kiana-ui-kit diff::tests::diff_words_golden_fixtures
        PASS [   0.018s] ( 44/102) kiana-ui-kit::countdown_timer replacing_the_timer_cancels_the_old_one
        PASS [   0.021s] ( 45/102) kiana-ui-kit::countdown_timer dispose_cancels_and_is_idempotent
        PASS [   0.018s] ( 46/102) kiana-ui-kit::countdown_timer works_without_any_timer
        PASS [   0.021s] ( 47/102) kiana-ui-kit::countdown_timer ticks_each_second_and_expires_at_zero
        PASS [   0.021s] ( 48/102) kiana-ui-kit::countdown_timer zero_timeout_ticks_zero_then_expires
        PASS [   0.020s] ( 49/102) kiana-ui-kit::diff crlf_lines_are_sanitized_before_coloring
        PASS [   0.022s] ( 50/102) kiana-ui-kit::diff intra_line_diff_strips_leading_whitespace_of_first_part
        PASS [   0.025s] ( 51/102) kiana-ui-kit::diff line_numbers_are_preserved_verbatim
        PASS [   0.024s] ( 52/102) kiana-ui-kit::diff matching_lines_replace_tabs
        PASS [   0.026s] ( 53/102) kiana-ui-kit::diff multi_line_blocks_show_all_removed_then_all_added
        PASS [   0.019s] ( 54/102) kiana-ui-kit::diff multiple_alternating_blocks_keep_their_order
        PASS [   0.018s] ( 55/102) kiana-ui-kit::diff non_matching_lines_are_not_tab_replaced
        PASS [   0.018s] ( 56/102) kiana-ui-kit::diff options_are_accepted_but_unused
        PASS [   0.018s] ( 57/102) kiana-ui-kit::diff standalone_added_line_and_context_lines
        PASS [   0.023s] ( 58/102) kiana-ui-kit::diff removed_block_without_added_lines
        PASS [   0.024s] ( 59/102) kiana-ui-kit::diff single_removed_added_pair_uses_intra_line_diff
        PASS [   0.018s] ( 60/102) kiana-ui-kit::diff trailing_newline_produces_an_empty_context_line
        PASS [   0.018s] ( 61/102) kiana-ui-kit::diff_golden context_lines
        PASS [   0.019s] ( 62/102) kiana-ui-kit::diff_golden binary_malformed_unterminated_and_unknown_language
        PASS [   0.015s] ( 63/102) kiana-ui-kit::diff_golden page_budget_preserves_symbols_and_counts
        PASS [   0.022s] ( 64/102) kiana-ui-kit::diff_golden default_matches_legacy
        PASS [   0.028s] ( 65/102) kiana-ui-kit::diff_golden word_level
        PASS [   0.036s] ( 66/102) kiana-ui-kit::diff_guardrails default_unified_diff_uses_added_and_removed_colors
        PASS [   0.018s] ( 67/102) kiana-ui-kit::diff_guardrails diff_entries_strip_external_terminal_sequences
        PASS [   0.048s] ( 68/102) kiana-ui-kit::diff_guardrails excessive_tokens_and_edit_distance_keep_whole_line_colors
        PASS [   0.073s] ( 69/102) kiana-ui-kit::diff_guardrails minified_javascript_lines_fall_back_within_milliseconds
        PASS [   0.014s] ( 70/102) kiana-ui-kit::diff_guardrails unterminated_control_string_does_not_consume_the_next_patch_line
        PASS [   0.217s] ( 71/102) kiana-ui-kit::diff_guardrails aggregate_diff_limits_disable_word_highlight_on_small_changes
        PASS [   0.023s] ( 72/102) kiana-ui-kit::index barrel_reexports_every_public_item
        PASS [   0.027s] ( 73/102) kiana-ui-kit::dynamic_border dynamic_border_renders_and_follows_theme
        PASS [   0.009s] ( 74/102) kiana-ui-kit::keybinding_hints formats_keys_with_slash_and_plus
        PASS [   0.014s] ( 75/102) kiana-ui-kit::keybinding_hints capitalize_only_affects_the_first_character_of_each_part
        PASS [   0.013s] ( 76/102) kiana-ui-kit::keybinding_hints matches_js_format_key_text_golden_cases
        PASS [   0.023s] ( 77/102) kiana-ui-kit::keybinding_hints key_hint_uses_dim_keys_and_muted_description
        PASS [   0.018s] ( 78/102) kiana-ui-kit::keybinding_hints raw_key_hint_formats_the_raw_key
        PASS [   0.019s] ( 79/102) kiana-ui-kit::keybinding_hints reads_the_global_keybindings_manager
        PASS [   0.019s] ( 80/102) kiana-ui-kit::kiana_logo logo_lines_match_the_ts_template
        PASS [   0.020s] ( 81/102) kiana-ui-kit::kiana_logo supports_logo_on_non_apple_terminals
        PASS [   0.022s] ( 82/102) kiana-ui-kit::kiana_logo wordmark_uses_coral_and_yellow
        PASS [   0.023s] ( 83/102) kiana-ui-kit::themed_text build_runs_once_per_invalidate_even_across_widths
        PASS [   0.026s] ( 84/102) kiana-ui-kit::themed_text builds_lazily_and_rebuilds_with_the_current_theme_after_invalidation
        PASS [   0.021s] ( 85/102) kiana-ui-kit::themed_text defaults_to_padding_one_and_renders_within_width
        PASS [   0.021s] ( 86/102) kiana-ui-kit::uninitialized_theme components_render_before_global_theme_initialization
        PASS [   0.028s] ( 87/102) kiana-ui-kit::uninitialized_theme initialized_theme_respects_no_color
        PASS [   0.019s] ( 88/102) kiana-ui-kit::visual_truncate empty_text_returns_empty_result
        PASS [   0.024s] ( 89/102) kiana-ui-kit::visual_truncate keeps_start_or_end_lines
        PASS [   0.024s] ( 90/102) kiana-ui-kit::visual_truncate long_lines_wrap_before_truncation
        PASS [   0.019s] ( 91/102) kiana-ui-kit::visual_truncate max_zero_matches_js_slice_negative_zero
        PASS [   0.023s] ( 92/102) kiana-ui-kit::visual_truncate no_truncation_when_within_limit
        PASS [   0.019s] ( 93/102) kiana-ui-kit::visual_truncate padding_x_is_applied_by_the_temporary_text
        PASS [   0.024s] ( 94/102) kiana-ui-kit::visual_truncate preview_edge_cases
        PASS [   0.020s] ( 95/102) kiana-ui-kit::visual_truncate preview_handles_blank_and_whitespace_only_text
        PASS [   0.024s] ( 96/102) kiana-ui-kit::visual_truncate preview_hint_is_truncated_to_width
        PASS [   0.020s] ( 97/102) kiana-ui-kit::visual_truncate preview_inserts_hint_and_caches_per_width
        PASS [   0.028s] ( 98/102) kiana-ui-kit::visual_truncate preview_renders_within_every_width
        PASS [   0.028s] ( 99/102) kiana-ui-kit::visual_truncate preview_puts_the_hint_last_for_keep_start
        PASS [   0.023s] (100/102) kiana-ui-kit::visual_truncate preview_without_skipped_lines_returns_the_lines_verbatim
        PASS [   1.594s] (101/102) kiana-ui-kit::diff_golden syntax_and_word_highlighting_can_be_combined
        PASS [   1.612s] (102/102) kiana-ui-kit::diff_golden syntax_highlight
────────────
     Summary [   2.044s] 102 tests run: 102 passed, 0 skipped
```

</details>

### `python3 scripts/check_architecture.py --check-ratchet --check-serde`

退出码 `0`。

```text
[PASS] ratchet (scanned_files=1962, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1962)
Architecture checks: PASS (2/2)
```

### 100 KiB 定向计时

```bash
cargo nextest run -p kiana-ui-kit --test-threads 4 -E 'test(=minified_javascript_lines_fall_back_within_milliseconds)' --success-output immediate
```

退出码 `0`。

```text
    Finished `test` profile [unoptimized] target(s) in 0.52s
────────────
 Nextest run ID ee08f92c-ca6a-43c0-97fa-75b3bd6f69e2 with nextest profile: default
    Starting 1 test across 14 binaries (101 tests skipped)
        PASS [   0.075s] (1/1) kiana-ui-kit::diff_guardrails minified_javascript_lines_fall_back_within_milliseconds
  stdout ───

    running 1 test
    test minified_javascript_lines_fall_back_within_milliseconds ... ok

    test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 5 filtered out; finished in 0.07s

  stderr ───
    render_diff, two 100 KiB lines: 30.16832ms
    render_diff_with_options, two 100 KiB lines: 24.002973ms

────────────
     Summary [   0.077s] 1 test run: 1 passed, 101 skipped
```
