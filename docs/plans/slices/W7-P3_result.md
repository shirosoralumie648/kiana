# W7-P3 结果报告

## 拆分结果

将 `crates/kiana-export/src/index.rs`（1,428 行）迁移到 `crates/kiana-export/src/index/`，原文件已删除。公开类型仍定义于 `index`，三个公开函数由 `index` 重新导出，crate 根的再导出保持原路径。工具渲染器的两个再导出和 `pub(crate) fn js_replace_first` 仍可从原路径访问。原有 8 个单元测试迁移到 `index/tests.rs`，测试全名与断言保留。

| 新文件 | 职责 | 文件行数 | 最长生产函数行数 |
|---|---|---:|---:|
| `index/mod.rs` | 模块入口、公开类型与错误、JS 单次替换 | 304 | 38 |
| `index/html.rs` | 资产读取、Base64 编码和 HTML 模板装配 | 113 | 71 |
| `index/node_fs.rs` | Node 文件系统读写错误文案与写入行为 | 125 | 26 |
| `index/payload.rs` | 按 JS 键序、转义及数字语义序列化会话载荷 | 99 | 46 |
| `index/session_export.rs` | 实时会话和磁盘会话的导出流程、叶子 ID 与路径处理 | 208 | 50 |
| `index/theme.rs` | CSS 主题变量与导出背景色 | 217 | 36 |
| `index/tool_prerender.rs` | 自定义工具预渲染与 JS 对象合并语义 | 279 | 109 |
| `index/tests.rs` | 从原文件移出的单元测试 | 130 | — |

行数按物理文件计，函数跨度按架构检查器统计。另核对了 ANSI 文件中测试辅助函数后的生产代码，最长生产函数为 64 行。全 crate 最长生产文件按物理行数为 `ansi_to_html.rs`（500 行，含内联测试），按生产行数为 `tool_renderer.rs`（495 行）。最长生产函数是 `pre_render_custom_tools`（109 行）。

源代码逐段比对确认原有生产函数体和测试断言均保留。HTML 资产读取顺序、主题解析顺序、占位符替换顺序、JS 序列化和文件写入行为沿用原实现。拆分范围外的 crate 文件、仓库及桌面工作区的 manifest、根锁文件通过了 SHA-256 比对。未引入依赖，未发现四个禁用的 `serde_json` 序列化调用。未执行 Git 写操作。

## 验收结果

所有 Cargo 验收统一使用以下环境变量，架构检查也在同一环境下运行。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 命令 | 退出码 | 结果 |
|---|---:|---|
| `cargo fmt -p kiana-export -- --check` | 0 | 无输出，无格式差异 |
| `cargo check -p kiana-export --all-targets` | 0 | 所有目标通过，无编译警告 |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-export --no-deps` | 0 | 文档生成成功，无警告和断链。核对了两个入口页面指向的 9 项公开文档 |
| `cargo nextest run -p kiana-export --test-threads 4` | 0 | 90 项通过，0 项跳过。包含 HTML 黄金哈希、原始 JSON 载荷及深层会话树测试 |
| `python3 scripts/check_architecture.py --check-ratchet` | 0 | 全局架构检查通过 |
| `cargo clippy -p kiana-export --all-targets --no-deps -- -D warnings` | 0 | 补充检查，所有目标通过，零诊断 |

## 命令原始输出

<details>
<summary><code>cargo fmt -p kiana-export -- --check</code></summary>

标准输出和标准错误均为空。

</details>

<details>
<summary><code>cargo check -p kiana-export --all-targets</code></summary>

````text
    Blocking waiting for file lock on build directory
    Checking kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
    Checking kiana-theme v0.1.0 (/home/ctyun/code/kiana/crates/kiana-theme)
    Checking kiana-ext-api v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ext-api)
    Checking kiana-export v0.1.0 (/home/ctyun/code/kiana/crates/kiana-export)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2m 03s
````

</details>

<details>
<summary><code>RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-export --no-deps</code></summary>

````text
    Blocking waiting for file lock on build directory
 Documenting kiana-export v0.1.0 (/home/ctyun/code/kiana/crates/kiana-export)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 06s
   Generated /data/cargo-target/doc/kiana_export/index.html
````

</details>

<details>
<summary><code>cargo nextest run -p kiana-export --test-threads 4</code></summary>

````text
    Blocking waiting for file lock on build directory
   Compiling kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
   Compiling kiana-theme v0.1.0 (/home/ctyun/code/kiana/crates/kiana-theme)
   Compiling kiana-ext-api v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ext-api)
   Compiling kiana-export v0.1.0 (/home/ctyun/code/kiana/crates/kiana-export)
    Finished `test` profile [unoptimized] target(s) in 57.82s
────────────
 Nextest run ID 079ad730-926d-4f12-8cbd-43d6265be1c2 with nextest profile: default
    Starting 90 tests across 15 binaries
        PASS [   0.009s] ( 1/90) kiana-export ansi_to_html::tests::color256_matches_verified_vectors
        PASS [   0.011s] ( 2/90) kiana-export ansi_to_html::tests::parses_js_parse_int_semantics
        PASS [   0.011s] ( 3/90) kiana-export ansi_to_html::tests::escape_html_uses_ts_entities
        PASS [   0.013s] ( 4/90) kiana-export index::tests::adjust_brightness_formats_like_ts
        PASS [   0.008s] ( 5/90) kiana-export index::tests::js_replace_first_matches_node_vectors
        PASS [   0.012s] ( 6/90) kiana-export index::tests::derive_export_colors_matches_verified_vectors
        PASS [   0.009s] ( 7/90) kiana-export index::tests::node_basename_matches_node_vectors
        PASS [   0.009s] ( 8/90) kiana-export index::tests::output_path_uses_normalize_path_without_resolving
        PASS [   0.008s] ( 9/90) kiana-export index::tests::parse_color_accepts_hex_and_rgb_only
        PASS [   0.021s] (10/90) kiana-export index::tests::generate_theme_vars_dark_is_56_plus_3_lines
        PASS [   0.009s] (11/90) kiana-export index::tests::unknown_theme_propagates_theme_message
        PASS [   0.009s] (12/90) kiana-export::ansi_to_html ansi_lines_to_html_matches_ts_vectors
        PASS [   0.008s] (13/90) kiana-export::ansi_to_html ansi_to_html_matches_ts_vectors
        PASS [   0.009s] (14/90) kiana-export::assets assets_contain_the_markers_the_ported_tests_assert
        PASS [   0.009s] (15/90) kiana-export::ansi_to_html verified_individual_vectors
        PASS [   0.007s] (16/90) kiana-export::assets vendor_version_headers_are_pinned
        PASS [   0.011s] (17/90) kiana-export::assets js_string_replacement_hazards_are_known
        PASS [   0.009s] (18/90) kiana-export::assets template_placeholders_occur_exactly_once
        PASS [   0.009s] (19/90) kiana-export::export_html_cjk keeps_commonmark_flanking_rules_for_non_cjk_text
        PASS [   0.020s] (20/90) kiana-export::assets assets_match_reference_sizes_and_hashes
        PASS [   0.030s] (21/90) kiana-export::export_html_cost uses_recorded_totals_while_falling_back_to_component_sums_for_old_sessions
        PASS [   0.036s] (22/90) kiana-export::export_html_cjk renders_emphasis_delimited_next_to_cjk_punctuation
        PASS [   0.038s] (23/90) kiana-export::export_html_golden agent_state_adds_system_prompt_and_tools_in_key_order
        PASS [   0.030s] (24/90) kiana-export::export_html_golden export_options_from_output_path_matches_legacy_overload
        PASS [   0.041s] (25/90) kiana-export::export_html_golden default_output_name_uses_session_basename_in_cwd
        PASS [   0.011s] (26/90) kiana-export::export_html_golden in_memory_session_and_empty_session_errors_are_verbatim
        PASS [   0.012s] (27/90) kiana-export::export_html_golden missing_file_reports_verbatim_message
        PASS [   0.040s] (28/90) kiana-export::export_html_golden golden_usage_and_model_change_survive_with_js_number_formatting
        PASS [   0.066s] (29/90) kiana-export::export_html_golden golden_session_html_matches_ts_byte_for_byte
        PASS [   0.014s] (30/90) kiana-export::export_html_golden unknown_theme_propagates_theme_error
        PASS [   0.031s] (31/90) kiana-export::export_html_golden output_path_is_normalized_but_not_resolved
        PASS [   0.044s] (32/90) kiana-export::export_html_golden missing_output_directory_is_not_created
        PASS [   0.036s] (33/90) kiana-export::export_html_golden writing_to_a_directory_reports_node_eisdir
        PASS [   0.035s] (34/90) kiana-export::export_html_package_override package_override_controls_assets_and_missing_asset_errors
        PASS [   0.034s] (35/90) kiana-export::export_html_review_regressions generate_html_serializes_deeply_nested_entries_without_recursion
        PASS [   0.027s] (36/90) kiana-export::export_html_review_regressions malformed_messages_without_renderer_are_ignored_like_ts
        PASS [   0.031s] (37/90) kiana-export::export_html_review_regressions lone_surrogate_escape_keeps_the_entry
        PASS [   0.040s] (38/90) kiana-export::export_html_review_regressions out_of_range_number_parses_as_null_like_json_parse
        PASS [   0.040s] (39/90) kiana-export::export_html_review_regressions prerender_custom_tools_passes_raw_inputs
        PASS [   0.098s] (40/90) kiana-export::export_html_review_regressions leaf_id_keeps_raw_non_string_ids_like_ts
        PASS [   0.014s] (41/90) kiana-export::export_html_review_regressions prerender_throws_like_ts_on_null_content_block
        PASS [   0.036s] (42/90) kiana-export::export_html_review_regressions prerender_custom_tools_payload_matches_ts
        PASS [   0.042s] (43/90) kiana-export::export_html_review_regressions prerender_skips_non_null_primitives_like_ts
        PASS [   0.011s] (44/90) kiana-export::export_html_review_regressions read_directory_matches_node_eisdir
        PASS [   0.013s] (45/90) kiana-export::export_html_review_regressions prerender_throws_like_ts_when_message_is_missing_or_null
        PASS [   0.012s] (46/90) kiana-export::export_html_review_regressions read_unreadable_file_matches_node_eacces
        PASS [   0.029s] (47/90) kiana-export::export_html_review_regressions write_directory_matches_node_eisdir_open
        PASS [   0.031s] (48/90) kiana-export::export_html_review_regressions write_full_device_matches_node_enospc_write
        PASS [   0.013s] (49/90) kiana-export::export_html_skill_block renders_skill_content_as_markdown_not_raw_text
        PASS [   0.011s] (50/90) kiana-export::export_html_skill_block renders_skill_invocation_and_user_message_as_separate_sibling_blocks
        PASS [   0.037s] (51/90) kiana-export::export_html_review_regressions write_missing_directory_matches_node_enoent_open
        PASS [   0.011s] (52/90) kiana-export::export_html_skill_block shows_skill_name_and_user_message_in_the_sidebar_tree
        PASS [   0.011s] (53/90) kiana-export::export_html_skill_block strips_skill_wrapper_xml_from_user_message_rendering
        PASS [   0.016s] (54/90) kiana-export::export_html_system_messages renders_system_entries_in_the_transcript
        PASS [   0.031s] (55/90) kiana-export::export_html_system_messages renders_the_first_system_entry_on_a_branch_as_the_prompt_and_later_ones_as_updates
        PASS [   0.037s] (56/90) kiana-export::export_html_system_messages renders_system_message_text_the_same_way_the_model_receives_it
        PASS [   0.034s] (57/90) kiana-export::export_html_system_messages treats_a_compaction_snapshot_as_earlier_system_state
        PASS [   0.009s] (58/90) kiana-export::export_html_whitespace does_not_insert_source_whitespace_between_ansi_rendered_lines
        PASS [   0.014s] (59/90) kiana-export::export_html_whitespace preserves_whitespace_for_plain_text_tool_output_lines_without_preserving_template_whitespace
        PASS [   0.042s] (60/90) kiana-export::export_html_unknown_fields non_object_entries_and_undefined_leaf_id_match_ts
        PASS [   0.010s] (61/90) kiana-export::export_html_xss escapes_display_values_even_when_numeric_fields_contain_text
        PASS [   0.023s] (62/90) kiana-export::export_html_whitespace trims_tui_spacing_lines_from_custom_tool_result_html
        PASS [   0.057s] (63/90) kiana-export::export_html_unknown_fields unknown_fields_and_key_order_survive_the_export_payload
        PASS [   0.010s] (64/90) kiana-export::export_html_xss escapes_href_attributes_in_the_custom_link_renderer
        PASS [   0.013s] (65/90) kiana-export::export_html_xss escapes_entry_ids_before_inserting_them_into_attributes
        PASS [   0.011s] (66/90) kiana-export::export_html_xss escapes_image_data_attributes
        PASS [   0.011s] (67/90) kiana-export::export_html_xss escapes_image_mime_type_attributes
        PASS [   0.011s] (68/90) kiana-export::export_html_xss escapes_model_names_in_the_exported_header
        PASS [   0.013s] (69/90) kiana-export::export_html_xss escapes_tree_metadata_rendered_from_session_fields
        PASS [   0.011s] (70/90) kiana-export::export_html_xss overrides_the_marked_image_renderer_to_use_scheme_allow_list_sanitization
        PASS [   0.011s] (71/90) kiana-export::export_html_xss overrides_the_marked_link_renderer_to_use_scheme_allow_list_sanitization
        PASS [   0.014s] (72/90) kiana-export::export_html_xss strips_c0_controls_before_checking_and_emitting_markdown_urls
        PASS [   0.017s] (73/90) kiana-export::tool_renderer args_are_null_before_render_call
        PASS [   0.021s] (74/90) kiana-export::tool_renderer blank_line_trimming_uses_js_trim_whitespace_set
        PASS [   0.018s] (75/90) kiana-export::tool_renderer empty_expanded_yields_empty_string
        PASS [   0.031s] (76/90) kiana-export::tool_renderer empty_call_html_is_not_recorded
        PASS [   0.022s] (77/90) kiana-export::tool_renderer missing_renderer_returns_none
        PASS [   0.039s] (78/90) kiana-export::tool_renderer empty_rendered_tools_key_is_omitted
        PASS [   0.023s] (79/90) kiana-export::tool_renderer panicking_component_render_returns_none
        PASS [   0.026s] (80/90) kiana-export::tool_renderer panicking_renderer_does_not_poison_shared_state
        PASS [   0.025s] (81/90) kiana-export::tool_renderer panicking_renderer_returns_none
        PASS [   0.033s] (82/90) kiana-export::tool_renderer panicking_renderer_produces_no_stderr
        PASS [   0.024s] (83/90) kiana-export::tool_renderer render_context_fields_match_ts
        PASS [   0.022s] (84/90) kiana-export::tool_renderer render_width_defaults_to_100_and_honors_explicit_width
        PASS [   0.038s] (85/90) kiana-export::tool_renderer pre_render_skips_template_rendered_tools_and_merges_results
        PASS [   0.027s] (86/90) kiana-export::tool_renderer renders_calls_with_width_100_and_ansi_html
        PASS [   0.021s] (87/90) kiana-export::tool_renderer returns_collapsed_only_when_non_empty_and_different
        PASS [   0.035s] (88/90) kiana-export::tool_renderer rendered_tools_follow_js_object_prototype_semantics
        PASS [   0.030s] (89/90) kiana-export::tool_renderer trims_blank_lines_at_both_ends_only
        PASS [   2.732s] (90/90) kiana-export::export_html_deep_tree builds_and_flattens_a_single_child_chain_deeper_than_the_call_stack
────────────
     Summary [   2.791s] 90 tests run: 90 passed, 0 skipped
````

</details>

<details>
<summary><code>python3 scripts/check_architecture.py --check-ratchet</code></summary>

````text
[PASS] ratchet (scanned_files=1585, baseline_entries=533, data_table_exempt_files=0, data_table_prod_lines=0)
Architecture checks: PASS (1/1)
````

</details>

<details>
<summary><code>cargo clippy -p kiana-export --all-targets --no-deps -- -D warnings</code></summary>

````text
    Blocking waiting for file lock on build directory
    Checking kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
    Checking kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
    Checking kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
    Checking kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
    Checking kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
    Checking kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
    Checking kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
    Checking kiana-compaction v0.1.0 (/home/ctyun/code/kiana/crates/kiana-compaction)
    Checking kiana-theme v0.1.0 (/home/ctyun/code/kiana/crates/kiana-theme)
    Checking kiana-ext-api v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ext-api)
    Checking kiana-export v0.1.0 (/home/ctyun/code/kiana/crates/kiana-export)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2m 26s
````

</details>
