# W7-S3 扩展 UI 结构拆分与验收结果

2026-12-02，北京时间。拆分已完成。规定的六条验收命令均已执行，格式检查、全目标编译、严格 Rustdoc 和指定测试通过。严格 Clippy 与全仓 Serde 检查仍受本切片范围外的既有问题影响。

## 实施结果

- 以任务开始时磁盘上的 `crates/kiana-extensions/src/ui/mod.rs` 为基线，纳入文件中的全部既有未提交改动。基线为 **8,589 行**，拆分后入口为 **193 行**，实现迁入 **27 个私有同级模块**，包括原生组件、主题和 JS 值转换、终端与覆盖层、UI 上下文和工厂、异步对话框和自动补全，以及运行时安装。入口保留原有公开和 crate 内路径。
- 入口与全部新建生产模块均满足 600 行上限。最长文件是 `editor.rs`，共 **572 行**。最长生产函数是 `custom.rs` 的 `custom_factory_from_ref`，共 **117 行**。行数与函数跨度采用仓库架构脚本的 Rust 词法扫描。
- 原有 **429 个生产函数**均保留，**427 个**函数体经词法归一后完全匹配。原 154 行的 `JsAutocompleteProviderWrapper::get_suggestions` 与原 142 行的 `ui_host_kind` 分别提取了 Promise 回调订阅和 custom 对话框任务的私有辅助函数，保留原调用顺序、回退、取消和 Promise 完成语义。可见声明、再导出和 trait 实现逐项核对，**371 个 QuickJS 属性**、**620 个字符串及字符字面量**均匹配基线。原有注释全部保留，调整了模块说明和文档链接目标。
- 基线 `ui/mod.rs` 中可提取的内联测试块为 **0**。原路径 `ui/adapter.rs` 与 `ui/print_json.rs` 保留。adapter 仅将四处指向私有项的文档链接改为代码标记，104 个函数体与其内联单测均保留。终端类型文档中的 `Tui` 链接已补全。
- 本次源码写入范围为 `crates/kiana-extensions/src/ui/`。Git 操作为只读。新增依赖和任务禁止的四类 Serde 调用均为 **0**。结构核对与 `git diff --check` 通过。

## 验收环境

Linux x86_64，Rust 和 Cargo `1.99.1`，cargo-nextest `0.9.151`。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

## 规定命令的实际结果

| 命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-extensions -- --check` | 0 | 标准输出和标准错误均为空 |
| `cargo check -p kiana-extensions --all-targets` | 0 | 所有目标编译检查通过 |
| `cargo clippy -p kiana-extensions --lib -- -D warnings` | 101 | `kiana-ai` 的构建脚本有 3 条禁用方法诊断，`kiana-sandbox` 有 1 条 `collapsible_if` |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-extensions --no-deps` | 0 | 文档生成成功，警告为 0 |
| `cargo nextest run -p kiana-extensions --test extension_ui_context --test render --lib --test-threads 4` | 0 | 121 项通过，0 项跳过。库单测 68 项，UI 上下文 27 项，渲染 26 项 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 1 | 重试后规模项通过，Serde 项报告 `kiana-interactive` 两处基线已有违规 |

全仓检查拆分前扫描 1,610 个文件，规模项通过，Serde 项报告同样两处违规。实施后一次检查遇到扫描期间 `kiana-memory/src/extract/phases.rs` 路径消失，随后重跑并成功扫描 1,651 个文件。最终两条 Serde 诊断位于 `commands/export_import_share.rs:495` 和 `render_core/approval.rs:1249`，本切片文件诊断为 0。

补跑 `cargo clippy -p kiana-extensions --lib -- --no-deps -D warnings`，退出 101，目标 crate 内的 3 条诊断均位于 UI 目录之外，分别是 `src/lib.rs:790` 与 `src/virtual_modules.rs:2262–2263`。本切片文件 Clippy 诊断为 0。补跑 `cargo nextest run -p kiana-extensions --test public_surface --test-threads 4`，退出 0，14 项全部通过。

## 原始验收输出

格式检查输出为空。其余命令的合并标准输出与标准错误如下。

<details>
<summary>全目标编译检查</summary>

```text
    Blocking waiting for file lock on build directory
    Checking kiana-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-extensions)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 16.08s
```

</details>

<details>
<summary>严格 Clippy</summary>

```text
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-sandbox v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sandbox)
   Compiling kiana-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-extensions)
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
error: this `if` statement can be collapsed
   --> crates/kiana-sandbox/src/spawn.rs:146:21
    |
146 | /                     if let Some(fd) = status_fd {
147 | |                         if libc::dup2(fd, 3) == -1 || libc::fcntl(3, libc::F_SETFD, 0) == -1 {
148 | |                             return Err(std::io::Error::last_os_error());
149 | |                         }
150 | |                     }
    | |_____________________^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#collapsible_if
    = note: `-D clippy::collapsible-if` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(clippy::collapsible_if)]`
help: collapse nested if block
    |
146 ~                     if let Some(fd) = status_fd
147 ~                         && (libc::dup2(fd, 3) == -1 || libc::fcntl(3, libc::F_SETFD, 0) == -1) {
148 |                             return Err(std::io::Error::last_os_error());
149 ~                         }
    |

error: could not compile `kiana-sandbox` (lib) due to 1 previous error
```

</details>

<details>
<summary>严格 Rustdoc</summary>

```text
 Documenting kiana-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-extensions)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 7.07s
   Generated /data/cargo-target/doc/kiana_extensions/index.html
```

</details>

<details>
<summary>指定 nextest 测试</summary>

```text
   Compiling kiana-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-extensions)
    Finished `test` profile [unoptimized] target(s) in 29.58s
────────────
 Nextest run ID b7489b25-786b-40bb-88b2-f4ca5b03fb01 with nextest profile: default
    Starting 121 tests across 3 binaries
        PASS [   0.021s] (  1/121) kiana-extensions loader::cjs::tests::cache_buster_marks_the_module_as_fresh_and_is_not_part_of_paths
        PASS [   0.024s] (  2/121) kiana-extensions loader::cjs::tests::detects_named_exports_like_cjs_module_lexer
        PASS [   0.025s] (  3/121) kiana-extensions loader::cjs::tests::detects_cjs_files_like_jiti
        PASS [   0.020s] (  4/121) kiana-extensions loader::cjs::tests::detects_object_exports_and_esbuild_helper
        PASS [   0.018s] (  5/121) kiana-extensions loader::cjs::tests::heuristic_esm_window_does_not_split_multibyte_characters
        PASS [   0.019s] (  6/121) kiana-extensions loader::cjs::tests::ignores_mentions_in_comments_and_strings
        PASS [   0.015s] (  7/121) kiana-extensions loader::cjs::tests::module_dir_ignores_cache_buster
        PASS [   0.016s] (  8/121) kiana-extensions loader::cjs::tests::js_string_literal_matches_json_stringify
        PASS [   0.018s] (  9/121) kiana-extensions loader::cjs::tests::quotes_name_and_dir_as_js_literals
        PASS [   0.016s] ( 10/121) kiana-extensions loader::cjs::tests::reads_the_nearest_package_type
        PASS [   0.019s] ( 11/121) kiana-extensions loader::cjs::tests::selects_the_interop_rule_by_jiti_loading_path
        PASS [   0.017s] ( 12/121) kiana-extensions loader::cjs::tests::type_module_js_files_use_the_transformed_interop_rule
        PASS [   0.017s] ( 13/121) kiana-extensions loader::cjs::tests::wraps_with_exact_template
        PASS [   0.015s] ( 14/121) kiana-extensions loader::discovery::tests::discovery_returns_empty_for_missing_directory
        PASS [   0.015s] ( 15/121) kiana-extensions loader::discovery::tests::extension_file_names_are_ts_or_js_only
        PASS [   0.016s] ( 16/121) kiana-extensions loader::discovery::tests::index_prefers_ts_and_falls_back_to_js
        PASS [   0.016s] ( 17/121) kiana-extensions loader::discovery::tests::resolve_entries_does_not_expand_tilde
        PASS [   0.019s] ( 18/121) kiana-extensions loader::factory_cache::tests::changing_cwd_clears_cached_entries
        PASS [   0.017s] ( 19/121) kiana-extensions loader::factory_cache::tests::clear_increments_generation_and_drops_tokens
        PASS [   0.017s] ( 20/121) kiana-extensions loader::factory_cache::tests::get_roundtrips_the_written_value
        PASS [   0.016s] ( 21/121) kiana-extensions loader::factory_cache::tests::put_and_get_are_noops_without_a_current_token
        PASS [   0.019s] ( 22/121) kiana-extensions loader::js_host::child::only_positive_individual_process_ids_are_accepted
        PASS [   0.019s] ( 23/121) kiana-extensions loader::live_event_owner_tests::live_event_value_is_private_to_its_originating_context
        PASS [   0.017s] ( 24/121) kiana-extensions loader::loader_impl::tests::cjs_parse_errors_carry_the_file_and_position
        PASS [   0.016s] ( 25/121) kiana-extensions loader::loader_impl::tests::data_urls_follow_node_format_and_attribute_rules
        PASS [   0.019s] ( 26/121) kiana-extensions loader::loader_impl::tests::data_urls_decode_base64_and_percent_payloads
        PASS [   0.015s] ( 27/121) kiana-extensions loader::loader_impl::tests::file_url_percent_encodes_like_node
        PASS [   0.016s] ( 28/121) kiana-extensions loader::loader_impl::tests::file_urls_match_node_path_to_file_url
        PASS [   0.016s] ( 29/121) kiana-extensions loader::loader_impl::tests::json_sources_are_parsed_not_embedded
        PASS [   0.025s] ( 30/121) kiana-extensions loader::loader_impl::tests::node_global_paths_match_the_node_rule
        PASS [   0.016s] ( 31/121) kiana-extensions loader::loader_impl::tests::version_query_only_matches_the_cache_buster
        PASS [   0.018s] ( 32/121) kiana-extensions loader::loader_impl::tests::strict_nocache_env_value_is_exactly_one
        PASS [   0.016s] ( 33/121) kiana-extensions loader::regression_tests::extension_errors_use_the_installed_reporter
        PASS [   0.026s] ( 34/121) kiana-extensions loader::regression_tests::context_handler_in_place_mutation_is_read_back
        PASS [   0.023s] ( 35/121) kiana-extensions loader::regression_tests::route_request_keeps_signal_and_undefined_optionals
        PASS [   0.023s] ( 36/121) kiana-extensions loader::regression_tests::stream_simple_errors_emit_a_terminal_event_and_resolve_result
        PASS [   0.025s] ( 37/121) kiana-extensions loader::regression_tests::stream_simple_pumps_js_events_into_the_rust_stream
        PASS [   0.026s] ( 38/121) kiana-extensions loader::regression_tests::tool_signal_and_on_update_are_bridged
        PASS [   0.017s] ( 39/121) kiana-extensions loader::resolver::tests::builtins_map_to_shim_keys
        PASS [   0.018s] ( 40/121) kiana-extensions loader::resolver::tests::resolve_error_display_matches_loader_wording
        PASS [   0.022s] ( 41/121) kiana-extensions loader::resolver::tests::virtual_keys_are_exact
        PASS [   0.022s] ( 42/121) kiana-extensions loader::resolver::tests::virtual_module_relative_import_fails_outside_table
        PASS [   0.018s] ( 43/121) kiana-extensions loader::resolver::tests::virtual_resolution_needs_no_filesystem
        PASS [   0.023s] ( 44/121) kiana-extensions loader::resolver::tests::virtual_table_lookups
        PASS [   0.021s] ( 45/121) kiana-extensions loader::transpile::tests::ambient_declarations_do_not_suppress_binding_injection
        PASS [   0.024s] ( 46/121) kiana-extensions loader::transpile::tests::cjs_shaped_ts_output_gets_no_prelude
        PASS [   0.018s] ( 47/121) kiana-extensions loader::transpile::tests::detects_typescript_names
        PASS [   0.023s] ( 48/121) kiana-extensions loader::transpile::tests::declaration_exports_are_esm_syntax
        PASS [   0.024s] ( 49/121) kiana-extensions loader::transpile::tests::injects_each_esm_binding_independently
        PASS [   0.024s] ( 50/121) kiana-extensions loader::transpile::tests::keeps_a_hashbang_on_the_first_line
        PASS [   0.025s] ( 51/121) kiana-extensions loader::transpile::tests::injects_module_and_exports_for_esm_output
        PASS [   0.017s] ( 52/121) kiana-extensions loader::transpile::tests::module_path_strips_query
        PASS [   0.020s] ( 53/121) kiana-extensions loader::transpile::tests::strips_bom_once
        PASS [   0.022s] ( 54/121) kiana-extensions loader::transpile::tests::parse_error_keeps_diagnostics
        PASS [   0.019s] ( 55/121) kiana-extensions runner::context::tests::parse_stream_options_forwards_known_fields_and_extra
        PASS [   0.019s] ( 56/121) kiana-extensions runner::permission_hook_tests::tool_permission_hook_denies_before_execution
        PASS [   0.024s] ( 57/121) kiana-extensions runner::cwd_override_tests::cwd_override_is_scoped_to_the_future
        PASS [   0.018s] ( 58/121) kiana-extensions runner::renderers::lifetime_tests::unwind_invalidates_saved_continuation
        PASS [   0.018s] ( 59/121) kiana-extensions virtual_modules::tests::alias_table_matches_the_22_keys_in_order
        PASS [   0.022s] ( 60/121) kiana-extensions ui::adapter::active_runtime_tests::nested_engines_reenter_their_own_context
        PASS [   0.018s] ( 61/121) kiana-extensions virtual_modules::tests::every_alias_target_is_an_embedded_file
        PASS [   0.016s] ( 62/121) kiana-extensions virtual_modules::tests::every_public_key_is_a_registered_source_or_aliased
        PASS [   0.018s] ( 63/121) kiana-extensions virtual_modules::tests::namespace_exports_are_unique_and_bridge_sources_exist
        PASS [   0.019s] ( 64/121) kiana-extensions virtual_modules::tests::install_helpers_are_embedded_virtual_files
        PASS [   0.018s] ( 65/121) kiana-extensions virtual_modules::tests::typebox_barrels_are_vendored
        PASS [   0.020s] ( 66/121) kiana-extensions virtual_modules::tests::namespace_table_covers_exactly_the_22_keys
        PASS [   0.018s] ( 67/121) kiana-extensions virtual_modules::tests::virtual_fs_resolves_typebox_and_kiana_keys
        PASS [   0.042s] ( 68/121) kiana-extensions::extension_ui_context custom_close_disposes_but_overlay_hide_does_not
        PASS [   0.047s] ( 69/121) kiana-extensions::extension_ui_context autocomplete_suggestions_receive_an_abort_signal
        PASS [   0.052s] ( 70/121) kiana-extensions::extension_ui_context autocomplete_provider_bridge_calls_js_methods
        PASS [   0.037s] ( 71/121) kiana-extensions::extension_ui_context custom_dynamic_overlay_options_are_evaluated_per_call
        PASS [   0.036s] ( 72/121) kiana-extensions::extension_ui_context custom_factory_done_result_and_overlay_options
        PASS [   0.045s] ( 73/121) kiana-extensions::extension_ui_context custom_done_preserves_null_and_undefined
        PASS [   0.039s] ( 74/121) kiana-extensions::extension_ui_context custom_factory_failure_rejects_the_js_promise
        PASS [   0.036s] ( 75/121) kiana-extensions::extension_ui_context dialogs_round_trip_with_signal_and_timeout
        PASS [   0.038s] ( 76/121) kiana-extensions::extension_ui_context editor_factory_builds_a_js_editor_component
        PASS [   0.587s] ( 77/121) kiana-extensions assembly::reload_tests::failed_replacement_leaves_the_current_engine_usable
        PASS [   0.033s] ( 78/121) kiana-extensions::extension_ui_context footer_git_branch_is_null_outside_a_repo
        PASS [   0.038s] ( 79/121) kiana-extensions::extension_ui_context focus_flags_reach_js_components_and_unfocus_restores
        PASS [   0.041s] ( 80/121) kiana-extensions::extension_ui_context footer_and_header_factories_receive_the_native_arguments
        PASS [   0.037s] ( 81/121) kiana-extensions::extension_ui_context footer_statuses_are_a_live_map
        PASS [   0.032s] ( 82/121) kiana-extensions::extension_ui_context keybindings_get_definition_returns_the_raw_entry
        PASS [   0.034s] ( 83/121) kiana-extensions::extension_ui_context get_editor_component_reflects_host_reset
        PASS [   0.035s] ( 84/121) kiana-extensions::extension_ui_context loaders_animate_without_a_host_driver
        PASS [   0.036s] ( 85/121) kiana-extensions::extension_ui_context no_op_and_unknown_handles_return_undefined
        PASS [   0.034s] ( 86/121) kiana-extensions::extension_ui_context replaced_callbacks_release_their_references
        PASS [   0.037s] ( 87/121) kiana-extensions::extension_ui_context pre_aborted_signal_still_reaches_the_host_bridge
        PASS [   0.036s] ( 88/121) kiana-extensions::extension_ui_context set_theme_failure_result_is_forwarded
        PASS [   0.032s] ( 89/121) kiana-extensions::extension_ui_context sync_members_are_forwarded
        PASS [   0.031s] ( 90/121) kiana-extensions::extension_ui_context the_bridge_exposes_exactly_the_28_ts_members
        PASS [   0.036s] ( 91/121) kiana-extensions::extension_ui_context terminal_input_handler_round_trips_and_unsubscribes
        PASS [   0.040s] ( 92/121) kiana-extensions::extension_ui_context theme_members_use_the_same_native_instance
        PASS [   0.032s] ( 93/121) kiana-extensions::extension_ui_context ui_object_identity_is_stable_and_editor_factory_survives_reads
        PASS [   0.038s] ( 94/121) kiana-extensions::extension_ui_context tui_proxy_terminal_children_and_focus
        PASS [   0.032s] ( 95/121) kiana-extensions::extension_ui_context widget_lines_are_forwarded_verbatim_and_cleared
        PASS [   0.032s] ( 96/121) kiana-extensions::render bordered_loader_and_dynamic_border_compose
        PASS [   0.031s] ( 97/121) kiana-extensions::render box_clear_does_not_dispose_children
        PASS [   0.031s] ( 98/121) kiana-extensions::render box_remove_child_removes_the_rendered_child
        PASS [   0.036s] ( 99/121) kiana-extensions::render bordered_loader_inherits_container_members
        PASS [   0.038s] (100/121) kiana-extensions::render cached_theme_references_follow_theme_switches
        PASS [   0.032s] (101/121) kiana-extensions::render component_callbacks_run_with_the_component_as_this
        PASS [   0.033s] (102/121) kiana-extensions::render cancellable_loader_on_abort_fires
        PASS [   0.031s] (103/121) kiana-extensions::render container_renders_children_in_order
        PASS [   0.033s] (104/121) kiana-extensions::render cursor_markers_and_key_constants_match_the_ts_source
        PASS [   0.035s] (105/121) kiana-extensions::render custom_editor_handle_input_order
        PASS [   0.036s] (106/121) kiana-extensions::render custom_editor_working_status_border
        PASS [   0.035s] (107/121) kiana-extensions::render dynamic_border_default_color_follows_theme_switches
        PASS [   0.033s] (108/121) kiana-extensions::render editor_subclass_super_render_and_border_color
        PASS [   0.036s] (109/121) kiana-extensions::render editor_wrapper_exposes_the_tui
        PASS [   0.038s] (110/121) kiana-extensions::render loader_subclasses_expose_inherited_text_members
        PASS [   0.041s] (111/121) kiana-extensions::render image_wrapper_exposes_the_image_id_and_renders
        PASS [   0.042s] (112/121) kiana-extensions::render renderer_callback_does_not_keep_the_engine_alive
        PASS [   0.041s] (113/121) kiana-extensions::render scroll_view_defaults_and_update_layout_request_render
        PASS [   0.042s] (114/121) kiana-extensions::render scroll_view_exposes_the_full_ts_surface
        PASS [   0.030s] (115/121) kiana-extensions::render text_box_container_bytes_match_the_fixture
        PASS [   0.041s] (116/121) kiana-extensions::render select_list_preserves_item_identity_and_extra_fields
        PASS [   0.040s] (117/121) kiana-extensions::render stacks_match_the_ts_fixture
        PASS [   0.034s] (118/121) kiana-extensions::render theme_symbol_aliases_share_the_native_instance
        PASS [   0.036s] (119/121) kiana-extensions::render theme_tokens_match_the_dark_fixture_and_the_rust_theme
        PASS [   0.044s] (120/121) kiana-extensions::render text_samples_match_the_ts_reference
        PASS [   0.655s] (121/121) kiana-extensions::render markdown_transform_and_highlight_code_are_bridged
────────────
     Summary [   1.509s] 121 tests run: 121 passed, 0 skipped
```

</details>

<details>
<summary>全仓架构检查遇到工作区文件变动</summary>

```text
[FAIL] ratchet
  [Errno 2] No such file or directory: '/home/ctyun/code/kiana/crates/kiana-memory/src/extract/phases.rs'
[FAIL] serde
  [Errno 2] No such file or directory: '/home/ctyun/code/kiana/crates/kiana-memory/src/extract/phases.rs'
Architecture checks: FAIL (0/2)
```

</details>

<details>
<summary>全仓架构检查重试</summary>

```text
[PASS] ratchet (scanned_files=1651, baseline_entries=526, data_table_exempt_files=0, data_table_prod_lines=0)
[FAIL] serde (scanned_files=1651)
  crates/kiana-interactive/src/interactive_mode/commands/export_import_share.rs:495: use kiana-json instead of serde_json::to_string
  crates/kiana-interactive/src/render_core/approval.rs:1249: use kiana-json instead of serde_json::to_string
Architecture checks: FAIL (1/2)
```

</details>

<details>
<summary>补充 Clippy 检查</summary>

```text
    Blocking waiting for file lock on build directory
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-sandbox v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sandbox)
   Compiling kiana-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-extensions)
    Checking kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
    Checking kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
    Checking kiana-lsp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-lsp)
    Checking kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
    Checking kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
    Checking kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
    Checking kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
    Checking kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
    Checking kiana-compaction v0.1.0 (/home/ctyun/code/kiana/crates/kiana-compaction)
    Checking kiana-theme v0.1.0 (/home/ctyun/code/kiana/crates/kiana-theme)
    Checking kiana-ext-api v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ext-api)
    Checking kiana-ui-kit v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ui-kit)
    Checking kiana-tools v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tools)
error: empty line after doc comment
   --> crates/kiana-extensions/src/lib.rs:790:9
    |
790 | /         /// 当前代。
791 | |
    | |_^
792 |           pub fn generation(&self) -> &Generation {
    |           ----------------- the comment documents this function
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#empty_line_after_doc_comments
    = note: `-D clippy::empty-line-after-doc-comments` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(clippy::empty_line_after_doc_comments)]`
    = help: if the empty line is unintentional, remove it

error: unnecessary closure used to substitute value for `Option::None`
    --> crates/kiana-extensions/src/virtual_modules.rs:2262:24
     |
2262 |     let nested_scope = crate::runner::current_nested_tool_scope().or_else(|| entry.nested_scope);
     |                        ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#unnecessary_lazy_evaluations
     = note: `-D clippy::unnecessary-lazy-evaluations` implied by `-D warnings`
     = help: to override `-D warnings` add `#[allow(clippy::unnecessary_lazy_evaluations)]`
help: use `or` instead
     |
2262 -     let nested_scope = crate::runner::current_nested_tool_scope().or_else(|| entry.nested_scope);
2262 +     let nested_scope = crate::runner::current_nested_tool_scope().or(entry.nested_scope);
     |

error: unnecessary closure used to substitute value for `Option::None`
    --> crates/kiana-extensions/src/virtual_modules.rs:2263:24
     |
2263 |     let cwd_override = crate::runner::current_cwd_override().or_else(|| entry.cwd_override);
     |                        ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#unnecessary_lazy_evaluations
help: use `or` instead
     |
2263 -     let cwd_override = crate::runner::current_cwd_override().or_else(|| entry.cwd_override);
2263 +     let cwd_override = crate::runner::current_cwd_override().or(entry.cwd_override);
     |

error: could not compile `kiana-extensions` (lib) due to 3 previous errors
```

</details>

<details>
<summary>补充 public_surface 测试</summary>

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-extensions)
    Finished `test` profile [unoptimized] target(s) in 26.71s
────────────
 Nextest run ID f4e375eb-66a3-406d-bba7-3f7e049e3ed5 with nextest profile: default
    Starting 14 tests across 1 binary
        PASS [   0.817s] ( 1/14) kiana-extensions::public_surface a_failed_generation_leaves_no_engine_or_loader_bound
        PASS [   1.133s] ( 2/14) kiana-extensions::public_surface dropping_the_first_host_keeps_the_second_host_usable
        PASS [   0.019s] ( 3/14) kiana-extensions::public_surface every_ts_index_name_is_exported_from_the_crate_root
        PASS [   1.162s] ( 4/14) kiana-extensions::public_surface dropping_a_second_host_restores_the_first_host_engine
        PASS [   0.597s] ( 5/14) kiana-extensions::public_surface dropping_the_host_releases_the_engine_and_thread_local_slots
        PASS [   1.646s] ( 6/14) kiana-extensions::public_surface a_new_generation_invalidates_cached_extension_factories
        PASS [   0.541s] ( 7/14) kiana-extensions::public_surface extension_host_with_config_applies_engine_limits
        PASS [   0.569s] ( 8/14) kiana-extensions::public_surface generation_assembles_every_layer_in_order
        PASS [   0.541s] ( 9/14) kiana-extensions::public_surface generation_can_hand_over_the_engine
        PASS [   1.065s] (10/14) kiana-extensions::public_surface extension_host_new_is_the_single_entry_and_reloads_generation
        PASS [   0.018s] (11/14) kiana-extensions::public_surface the_barrel_module_path_matches_the_crate_root
        PASS [   0.562s] (12/14) kiana-extensions::public_surface kiana_tui_virtual_namespace_is_backed_by_the_native_bridge
        PASS [   1.098s] (13/14) kiana-extensions::public_surface kiana_tui_markdown_theme_highlight_code_matches_ts
        PASS [   1.688s] (14/14) kiana-extensions::public_surface reload_of_one_host_does_not_clobber_another_host
────────────
     Summary [   3.877s] 14 tests run: 14 passed, 0 skipped
```

</details>
