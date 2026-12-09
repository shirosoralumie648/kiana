# W3-S2 执行结果

任务书列出的六条验收命令均执行成功。全目标编译和严格 Clippy 通过，134 项库单测全部通过，格式差异为 0。全仓补充检查还有一个切片范围外的空骨架。

## 变更

- 删除 `codemode/worker.rs`，同步移除 `codemode/mod.rs` 中的模块声明和过时说明。
- 将原 5,574 行的 `mcp/index.rs` 拆成 16 个生产模块文件与独立的 `tests.rs`。连接与 OAuth 凭据刷新、会话生命周期、工具与提示注册、命令与管理器各有对应模块。最长的生产文件 `lifecycle.rs` 为 546 行，`tests.rs` 为 994 行。
- `mcp/index/mod.rs` 通过原有定义和重导出保留全部 17 个公开项，以及供 MCP CLI 使用的 3 个内部入口。原本定义在模块根的公开结构体仍定义于模块根。
- 拆分以磁盘上的现有文件为基线，完整保留 `stored_tokens` 的 SHA-256 摘要逻辑、`token_digest` 和对应回归测试。独立比对确认 176 个 Rust 条目完整，函数体一致。拆分涉及模块说明、导入与重导出、必要的 `pub(super)`、测试支持相对路径及格式调整。
- 对 `Cargo.lock`、crate 的 `Cargo.toml` 及 `codemode/execute.rs`、`llama/ui.rs`、`mcp/oauth.rs`、`mcp/ui.rs` 进行拆分前后的 SHA-256 比对，结果全部一致。

## 验收命令与原始输出

按任务书顺序运行，编译使用以下环境。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

### 1. 生产模块与测试行数

```bash
wc -l crates/kiana-builtin-extensions/src/mcp/index/*.rs
```

```text
   207 crates/kiana-builtin-extensions/src/mcp/index/command.rs
   358 crates/kiana-builtin-extensions/src/mcp/index/connection.rs
   125 crates/kiana-builtin-extensions/src/mcp/index/connection_auth.rs
   277 crates/kiana-builtin-extensions/src/mcp/index/install.rs
   546 crates/kiana-builtin-extensions/src/mcp/index/lifecycle.rs
   311 crates/kiana-builtin-extensions/src/mcp/index/login_ui.rs
   345 crates/kiana-builtin-extensions/src/mcp/index/manager.rs
   381 crates/kiana-builtin-extensions/src/mcp/index/manager_menu.rs
   408 crates/kiana-builtin-extensions/src/mcp/index/mod.rs
   324 crates/kiana-builtin-extensions/src/mcp/index/prompts.rs
   421 crates/kiana-builtin-extensions/src/mcp/index/server_actions.rs
   188 crates/kiana-builtin-extensions/src/mcp/index/server_section.rs
   283 crates/kiana-builtin-extensions/src/mcp/index/server_status.rs
   205 crates/kiana-builtin-extensions/src/mcp/index/state_helpers.rs
   994 crates/kiana-builtin-extensions/src/mcp/index/tests.rs
    97 crates/kiana-builtin-extensions/src/mcp/index/text.rs
   406 crates/kiana-builtin-extensions/src/mcp/index/tool_registration.rs
  5876 总计
```

### 2. 全目标编译检查

```bash
cargo check -p kiana-builtin-extensions --all-targets
```

```text
    Blocking waiting for file lock on build directory
    Checking kiana-builtin-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-builtin-extensions)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 24.88s
```

### 3. 严格 Clippy

严格检查通过，回退命令未触发。

```bash
cargo clippy -p kiana-builtin-extensions --no-deps -- -D warnings || cargo clippy -p kiana-builtin-extensions --no-deps
```

```text
    Blocking waiting for file lock on build directory
    Checking kiana-builtin-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-builtin-extensions)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2m 50s
```

### 4. 库单测

134 项通过，跳过 0 项，包含令牌摘要回归测试。

```bash
cargo nextest run -p kiana-builtin-extensions --lib --test-threads 4
```

```text
    Blocking waiting for file lock on build directory
   Compiling hyper v1.12.0
   Compiling kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
   Compiling kiana-lsp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-lsp)
   Compiling kiana-codemode v0.1.0 (/home/ctyun/code/kiana/crates/kiana-codemode)
   Compiling hyper-util v0.1.21
   Compiling hyper-rustls v0.27.10
   Compiling reqwest v0.13.5
   Compiling wiremock v0.6.5
   Compiling kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
   Compiling kiana-mcp v0.1.0 (/home/ctyun/code/kiana/crates/kiana-mcp)
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
   Compiling kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
   Compiling kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
   Compiling kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
   Compiling kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
   Compiling kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
   Compiling kiana-compaction v0.1.0 (/home/ctyun/code/kiana/crates/kiana-compaction)
   Compiling kiana-theme v0.1.0 (/home/ctyun/code/kiana/crates/kiana-theme)
   Compiling kiana-ui-kit v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ui-kit)
   Compiling kiana-ext-api v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ext-api)
   Compiling kiana-tools v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tools)
   Compiling kiana-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-extensions)
   Compiling kiana-builtin-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-builtin-extensions)
    Finished `test` profile [unoptimized] target(s) in 7m 28s
────────────
 Nextest run ID 72412a19-dbb5-4710-aa5b-456d45f3aec6 with nextest profile: default
    Starting 134 tests across 1 binary
        PASS [   0.020s] (  1/134) kiana-builtin-extensions codemode::execute::tests::base64_decoding_matches_node_buffer
        PASS [   0.027s] (  2/134) kiana-builtin-extensions codemode::execute::tests::a_settled_script_keeps_its_slot_until_the_worker_exits
        PASS [   0.032s] (  3/134) kiana-builtin-extensions codemode::execute::tests::cancelling_a_running_call_returns_its_slot
        PASS [   0.017s] (  4/134) kiana-builtin-extensions codemode::execute::tests::classifier_context_errors_use_the_exact_shape_message
        PASS [   0.014s] (  5/134) kiana-builtin-extensions codemode::execute::tests::describes_script_values_in_error_messages
        PASS [   0.017s] (  6/134) kiana-builtin-extensions codemode::execute::tests::formats_multiple_text_items_and_console_output
        PASS [   0.024s] (  7/134) kiana-builtin-extensions codemode::execute::tests::formats_script_failures_with_call_summaries
        PASS [   0.066s] (  8/134) kiana-builtin-extensions codemode::execute::tests::cancelled_acquire_returns_its_slot
        PASS [   0.018s] (  9/134) kiana-builtin-extensions codemode::execute::tests::joins_adjacent_text_with_a_single_newline_boundary
        PASS [   0.028s] ( 10/134) kiana-builtin-extensions codemode::execute::tests::images_context_errors_use_the_exact_shape_message
        PASS [   0.019s] ( 11/134) kiana-builtin-extensions codemode::execute::tests::missing_or_non_string_code_raises_the_typescript_type_error
        PASS [   0.018s] ( 12/134) kiana-builtin-extensions codemode::execute::tests::previews_arguments_and_values_like_javascript
        PASS [   0.020s] ( 13/134) kiana-builtin-extensions codemode::execute::tests::output_write_errors_use_node_messages
        PASS [   0.019s] ( 14/134) kiana-builtin-extensions codemode::execute::tests::truncates_the_combined_text_and_keeps_images_after_it
        PASS [   0.022s] ( 15/134) kiana-builtin-extensions codemode::renderer::tests::to_precision_matches_javascript_golden_values
        PASS [   0.022s] ( 16/134) kiana-builtin-extensions codemode::tool::tests::output_fields_accept_array_properties_like_javascript
        PASS [   0.022s] ( 17/134) kiana-builtin-extensions codemode::tool::tests::declaration_defaults_to_the_string_output_schema
        PASS [   0.021s] ( 18/134) kiana-builtin-extensions codemode::tool::tests::schemas_match_the_typebox_output_order
        PASS [   0.021s] ( 19/134) kiana-builtin-extensions codemode::tool::tests::script_reach_uses_discovery_globals_or_words
        PASS [   0.017s] ( 20/134) kiana-builtin-extensions llama::client::tests::aborted_http_errors_keep_the_signal_reason
        PASS [   0.016s] ( 21/134) kiana-builtin-extensions llama::client::tests::encodes_query_strings_like_url_search_params
        PASS [   0.020s] ( 22/134) kiana-builtin-extensions llama::client::tests::extracts_model_info_leniently
        PASS [   0.017s] ( 23/134) kiana-builtin-extensions llama::client::tests::formats_bytes_like_javascript
        PASS [   0.016s] ( 24/134) kiana-builtin-extensions llama::client::tests::normalizes_urls_like_whatwg
        PASS [   0.020s] ( 25/134) kiana-builtin-extensions llama::client::tests::inference_url_appends_v1_once
        PASS [   0.019s] ( 26/134) kiana-builtin-extensions llama::client::tests::parses_download_progress_with_js_byte_formatting
        PASS [   0.016s] ( 27/134) kiana-builtin-extensions llama::client::tests::trims_start_like_javascript
        PASS [   0.023s] ( 28/134) kiana-builtin-extensions llama::client::tests::parses_load_progress_like_typescript
        PASS [   0.027s] ( 29/134) kiana-builtin-extensions llama::client::tests::request_timeout_becomes_a_timeout_error
        PASS [   0.019s] ( 30/134) kiana-builtin-extensions llama::huggingface::tests::encodes_uri_components_like_javascript
        PASS [   0.025s] ( 31/134) kiana-builtin-extensions llama::huggingface::tests::extracts_quantization_names_like_the_ts_regex
        PASS [   0.026s] ( 32/134) kiana-builtin-extensions llama::huggingface::tests::finds_token_files_in_configured_order
        PASS [   0.023s] ( 33/134) kiana-builtin-extensions llama::huggingface::tests::missing_sizes_sort_last_and_stay_unknown
        PASS [   0.026s] ( 34/134) kiana-builtin-extensions llama::huggingface::tests::parses_quantizations_and_gated_flag
        PASS [   0.021s] ( 35/134) kiana-builtin-extensions llama::huggingface::tests::parses_rate_limit_delay
        PASS [   0.019s] ( 36/134) kiana-builtin-extensions llama::huggingface::tests::rate_limit_message_uses_generic_text_for_a_zero_delay
        PASS [   0.014s] ( 37/134) kiana-builtin-extensions llama::index::tests::connection_errors_match_typescript
        PASS [   0.019s] ( 38/134) kiana-builtin-extensions llama::index::tests::parses_hugging_face_model_quantization
        PASS [   0.016s] ( 39/134) kiana-builtin-extensions llama::provider::tests::context_window_priority
        PASS [   0.020s] ( 40/134) kiana-builtin-extensions llama::provider::tests::chat_and_decision_model_classification
        PASS [   0.047s] ( 41/134) kiana-builtin-extensions llama::index::tests::close_action_exits_the_manager_without_reloading_the_catalog
        PASS [   0.016s] ( 42/134) kiana-builtin-extensions llama::provider::tests::selectable_uses_js_truthiness_for_failed
        PASS [   0.021s] ( 43/134) kiana-builtin-extensions llama::provider::tests::reasoning_only_when_template_mentions_enable_thinking
        PASS [   0.020s] ( 44/134) kiana-builtin-extensions llama::provider::tests::refresh_models_propagates_the_first_props_failure_like_promise_all
        PASS [   0.016s] ( 45/134) kiana-builtin-extensions llama::ui::tests::compact_counts_match_javascript
        PASS [   0.016s] ( 46/134) kiana-builtin-extensions llama::ui::tests::context_labels_match_typescript
        PASS [   0.021s] ( 47/134) kiana-builtin-extensions llama::ui::tests::descriptions_match_typescript
        PASS [   0.021s] ( 48/134) kiana-builtin-extensions llama::ui::tests::exact_model_pattern_uses_the_javascript_whitespace_set
        PASS [   0.016s] ( 49/134) kiana-builtin-extensions llama::ui::tests::partial_progress_updates_preserve_ratio_and_detail
        PASS [   0.033s] ( 50/134) kiana-builtin-extensions llama::ui::tests::progress_bar_has_forty_cells
        PASS [   0.028s] ( 51/134) kiana-builtin-extensions llama::ui::tests::progress_view_formats_non_finite_ratios_like_javascript
        PASS [   0.209s] ( 52/134) kiana-builtin-extensions llama::ui::tests::models_view_snapshot_width_80
        PASS [   0.222s] ( 53/134) kiana-builtin-extensions llama::ui::tests::initial_view_snapshot_width_80
        PASS [   0.016s] ( 54/134) kiana-builtin-extensions llama::ui::tests::rounds_like_javascript_math_round
        PASS [   0.240s] ( 55/134) kiana-builtin-extensions llama::ui::tests::initial_view_snapshot_width_120
        PASS [   0.015s] ( 56/134) kiana-builtin-extensions llama::ui::tests::run_with_progress_returns_completed_value
        PASS [   0.028s] ( 57/134) kiana-builtin-extensions llama::ui::tests::run_with_progress_confirms_cancel_then_aborts
        PASS [   0.028s] ( 58/134) kiana-builtin-extensions llama::ui::tests::view_uses_the_theme_passed_to_the_factory
        PASS [   0.019s] ( 59/134) kiana-builtin-extensions mcp::cli::tests::abort_signal_timeout_matches_node_validation
        PASS [   0.217s] ( 60/134) kiana-builtin-extensions llama::ui::tests::progress_view_snapshot_width_80
        PASS [   0.018s] ( 61/134) kiana-builtin-extensions mcp::cli::tests::js_number_matches_the_ecmascript_grammar
        PASS [   0.018s] ( 62/134) kiana-builtin-extensions mcp::cli::tests::parse_options_reports_unknown_options_and_missing_values
        PASS [   0.015s] ( 63/134) kiana-builtin-extensions mcp::cli::tests::parse_options_stops_at_the_positional_limit
        PASS [   0.129s] ( 64/134) kiana-builtin-extensions llama::ui::tests::run_with_progress_waits_for_an_open_confirm_after_the_run_settles
        PASS [   0.015s] ( 65/134) kiana-builtin-extensions mcp::cli::tests::the_help_banner_matches_the_ts_text
        PASS [   0.017s] ( 66/134) kiana-builtin-extensions mcp::cli::tests::tool_exposure_uses_javascript_object_key_order
        PASS [   0.017s] ( 67/134) kiana-builtin-extensions mcp::filter::tests::empty_enabled_list_allows_everything_not_disabled
        PASS [   0.027s] ( 68/134) kiana-builtin-extensions mcp::filter::tests::disabled_patterns_take_precedence_over_enabled
        PASS [   0.015s] ( 69/134) kiana-builtin-extensions mcp::filter::tests::invalid_glob_falls_back_to_literal_match
        PASS [   0.017s] ( 70/134) kiana-builtin-extensions mcp::filter::tests::snake_case_aliases_are_accepted
        PASS [   0.018s] ( 71/134) kiana-builtin-extensions mcp::filter::tests::typed_rejection_names_the_error_and_tool
        PASS [   0.015s] ( 72/134) kiana-builtin-extensions mcp::filter::tests::wildcard_question_and_class_patterns_match
        PASS [   0.016s] ( 73/134) kiana-builtin-extensions mcp::index::tests::describe_state_matches_the_ts_strings
        PASS [   0.022s] ( 74/134) kiana-builtin-extensions mcp::index::tests::attention_rank_tiers_match_the_menu_contract
        PASS [   0.016s] ( 75/134) kiana-builtin-extensions mcp::index::tests::describe_transport_reads_a_stray_url_like_typescript
        PASS [   0.018s] ( 76/134) kiana-builtin-extensions mcp::index::tests::disable_starts_close_without_waiting_for_ready
        PASS [   0.229s] ( 77/134) kiana-builtin-extensions llama::ui::tests::search_view_snapshot_width_120
        PASS [   0.016s] ( 78/134) kiana-builtin-extensions mcp::index::tests::enable_applies_the_sync_prefix_before_returning_the_future
        PASS [   0.017s] ( 79/134) kiana-builtin-extensions mcp::index::tests::format_status_matches_the_ts_sample
        PASS [   0.016s] ( 80/134) kiana-builtin-extensions mcp::index::tests::js_split_whitespace_matches_regex_split
        PASS [   0.016s] ( 81/134) kiana-builtin-extensions mcp::index::tests::keeps_the_injected_credentials_and_log_path
        PASS [   0.019s] ( 82/134) kiana-builtin-extensions mcp::index::tests::project_approval_controls_mcp_menu_actions
        PASS [   0.016s] ( 83/134) kiana-builtin-extensions mcp::index::tests::prompt_arguments_support_named_and_positional_forms
        PASS [   0.014s] ( 84/134) kiana-builtin-extensions mcp::index::tests::prompt_content_escapes_tags_and_omits_images
        PASS [   0.017s] ( 85/134) kiana-builtin-extensions mcp::index::tests::resource_tools_follow_the_live_server_exposure
        PASS [   0.018s] ( 86/134) kiana-builtin-extensions mcp::index::tests::server_menu_for_a_disabled_global_server_offers_project_overrides
        PASS [   0.022s] ( 87/134) kiana-builtin-extensions mcp::index::tests::registers_prompt_commands_after_handshake
        PASS [   0.016s] ( 88/134) kiana-builtin-extensions mcp::index::tests::shares_one_server_log_instance
        PASS [   0.018s] ( 89/134) kiana-builtin-extensions mcp::index::tests::servers_menu_sorts_by_attention_then_name_and_reports_notices
        PASS [   0.021s] ( 90/134) kiana-builtin-extensions mcp::index::tests::server_menu_lists_actions_and_details_like_the_ts
        PASS [   0.015s] ( 91/134) kiana-builtin-extensions mcp::index::tests::token_digest_changes_without_retaining_token_text
        PASS [   0.018s] ( 92/134) kiana-builtin-extensions mcp::index::tests::sign_out_propagates_credential_store_errors
        PASS [   0.017s] ( 93/134) kiana-builtin-extensions mcp::index::tests::truncate_uses_utf16_units_and_js_trim_end
        PASS [   0.015s] ( 94/134) kiana-builtin-extensions mcp::log::tests::defaults_level_and_wraps_non_records
        PASS [   0.055s] ( 95/134) kiana-builtin-extensions mcp::log::tests::does_not_rotate_at_exactly_five_mib
        PASS [   0.015s] ( 96/134) kiana-builtin-extensions mcp::log::tests::expands_years_outside_four_digits_like_js
        PASS [   0.065s] ( 97/134) kiana-builtin-extensions mcp::log::tests::drops_the_line_when_rotation_fails
        PASS [   0.014s] ( 98/134) kiana-builtin-extensions mcp::log::tests::formats_the_documented_example
        PASS [   0.014s] ( 99/134) kiana-builtin-extensions mcp::log::tests::normalizes_crlf_and_keeps_lone_carriage_returns
        PASS [   0.017s] (100/134) kiana-builtin-extensions mcp::oauth::callback_override_tests::refuses_wildcard_callback_hosts
        PASS [   0.016s] (101/134) kiana-builtin-extensions mcp::resources::tests::definitions_match_the_three_codex_tools
        PASS [   0.018s] (102/134) kiana-builtin-extensions mcp::resources::tests::filters_app_profiles_with_the_javascript_whitespace_set
        PASS [   0.063s] (103/134) kiana-builtin-extensions mcp::log::tests::rotates_past_five_mib_before_appending
        PASS [   0.017s] (104/134) kiana-builtin-extensions mcp::resources::tests::lists_every_page_of_every_server_sorted_and_reports_failures
        PASS [   0.019s] (105/134) kiana-builtin-extensions mcp::resources::tests::lists_one_page_for_one_server_and_filters_mcp_apps_and_icons
        PASS [   0.017s] (106/134) kiana-builtin-extensions mcp::resources::tests::lists_resource_templates
        PASS [   0.014s] (107/134) kiana-builtin-extensions mcp::resources::tests::reads_an_empty_resource_and_reports_missing_arguments
        PASS [   0.014s] (108/134) kiana-builtin-extensions mcp::resources::tests::rejects_cursors_without_a_server_and_unknown_servers
        PASS [   0.015s] (109/134) kiana-builtin-extensions mcp::resources::tests::reads_multiple_contents_and_labels_each_with_its_uri
        PASS [   0.015s] (110/134) kiana-builtin-extensions mcp::resources::tests::rejects_non_string_template_uris_like_the_ts_type_error
        PASS [   0.016s] (111/134) kiana-builtin-extensions mcp::resources::tests::template_uri_takes_precedence_over_uri_template
        PASS [   0.015s] (112/134) kiana-builtin-extensions mcp::runtime::tests::basename_matches_node_path_basename
        PASS [   0.013s] (113/134) kiana-builtin-extensions mcp::runtime::tests::env_is_the_last_fallback
        PASS [   0.014s] (114/134) kiana-builtin-extensions mcp::runtime::tests::explicit_sandbox_beats_process_default_and_env
        PASS [   0.014s] (115/134) kiana-builtin-extensions mcp::runtime::tests::expand_home_matches_node_path_join
        PASS [   0.016s] (116/134) kiana-builtin-extensions mcp::runtime::tests::explicit_sandbox_is_wired_into_the_stdio_transport
        PASS [   0.019s] (117/134) kiana-builtin-extensions mcp::runtime::tests::file_url_matches_node_path_to_file_url
        PASS [   0.014s] (118/134) kiana-builtin-extensions mcp::runtime::tests::process_default_beats_env_and_skips_from_env
        PASS [   0.017s] (119/134) kiana-builtin-extensions mcp::runtime::tests::null_url_uses_the_http_transport_and_fails_with_invalid_url
        PASS [   0.015s] (120/134) kiana-builtin-extensions mcp::runtime::tests::url_key_presence_controls_oauth_and_sign_in
        PASS [   0.015s] (121/134) kiana-builtin-extensions mcp::tools::tests::emits_schema_objects_in_javascript_key_order
        PASS [   0.036s] (122/134) kiana-builtin-extensions mcp::runtime::tests::stdio_config_with_a_string_url_uses_the_http_transport
        PASS [   0.017s] (123/134) kiana-builtin-extensions mcp::tools::tests::formats_failed_output_file_writes_like_node
        PASS [   0.017s] (124/134) kiana-builtin-extensions mcp::tools::tests::keeps_raw_non_object_output_schemas
        PASS [   0.016s] (125/134) kiana-builtin-extensions mcp::tools::tests::treats_truthy_non_boolean_is_error_as_an_error
        PASS [   0.031s] (126/134) kiana-builtin-extensions mcp::ui::tests::manager_view_uses_the_theme_passed_to_the_factory
        PASS [   0.025s] (127/134) kiana-builtin-extensions mcp::ui::tests::theme_snapshot_matches_theme_fg_and_bold
        PASS [   0.017s] (128/134) kiana-builtin-extensions tool_search::tool::tests::document_includes_name_variants_description_and_schema
        PASS [   0.015s] (129/134) kiana-builtin-extensions tool_search::tool::tests::schema_matches_the_typebox_output_order
        PASS [   0.014s] (130/134) kiana-builtin-extensions tool_search::tool::tests::stems_by_utf16_code_units
        PASS [   0.013s] (131/134) kiana-builtin-extensions tool_search::tool::tests::stems_naively
        PASS [   0.017s] (132/134) kiana-builtin-extensions tool_search::tool::tests::tokenizes_camel_and_snake_case
        PASS [   0.793s] (133/134) kiana-builtin-extensions mcp::log::tests::clones_share_the_cached_size
        PASS [   5.070s] (134/134) kiana-builtin-extensions mcp::cli::tests::cancelling_the_paste_prompt_does_not_wait_for_stdin
────────────
     Summary [   5.632s] 134 tests run: 134 passed, 0 skipped
```

### 5. 格式差异计数

差异数为 0。额外直接运行相同的 `rustfmt --check` 并确认其退出码为 0。

```bash
rustfmt --edition 2024 --check crates/kiana-builtin-extensions/src/codemode/mod.rs crates/kiana-builtin-extensions/src/mcp/index/mod.rs 2>&1 | grep -c '^Diff in' || true
```

```text
0
```

### 6. 切片 crate 的 Git 状态

其中 `Cargo.toml`、`codemode/execute.rs`、`llama/ui.rs`、`mcp/oauth.rs` 和 `mcp/ui.rs` 的修改来自切片开始前的工作树。

```bash
git status --short -- crates/kiana-builtin-extensions/
```

```text
 M crates/kiana-builtin-extensions/Cargo.toml
 M crates/kiana-builtin-extensions/src/codemode/execute.rs
 M crates/kiana-builtin-extensions/src/codemode/mod.rs
 D crates/kiana-builtin-extensions/src/codemode/worker.rs
 M crates/kiana-builtin-extensions/src/llama/ui.rs
 D crates/kiana-builtin-extensions/src/mcp/index.rs
 M crates/kiana-builtin-extensions/src/mcp/oauth.rs
 M crates/kiana-builtin-extensions/src/mcp/ui.rs
?? crates/kiana-builtin-extensions/src/mcp/index/
```

## 全仓 hygiene 补充检查

本切片的 `codemode/worker.rs` 已从检查结果中消失。全仓命令退出码为 1，其唯一报告项是切片范围外的 `kiana-coding-agent/src/source_resolver.rs`。

```bash
python3 scripts/check_architecture.py --check-hygiene
```

```text
[FAIL] hygiene (scanned_files=1403)
  crates/kiana-coding-agent/src/source_resolver.rs: empty Rust skeleton with only //! documentation
Architecture checks: FAIL (0/1)
```
