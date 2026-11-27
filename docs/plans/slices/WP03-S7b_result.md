# WP03-S7b 验收报告

## 1. 目标与结论

文件后端会话在构造返回前启动设置监听并同步记录初始快照。外部改动到达后，会话用旧 runner 执行 `ConfigChange` hooks，通过管理器的项目信任门后重载设置并重建 hook runner、工作区配置层栈与配置快照，最后发出 `config_changed`。

八项新增测试全部通过。Headless 用例在写入前设置一秒时限，验证 `dark → light` 修改后指纹与主题值更新，并在额外一个去抖窗口后确认事件只发出一次。其余用例覆盖 hook 拒绝、超时警告、未受信项目跳过和 policy 拒绝降级。

## 2. 变更清单

- `settings/mod.rs`、`settings/watch.rs`、`settings/audit.rs` 提供文件后端的 `SettingsWatchSource`、`watch_source()` 和 `agent_dir()`，以及热加载结果与信任门。Project 和 Local 共用信任门，跳过时写入 `actor: "session"` 的配置审计。
- `agent_session/config_watch.rs` 启动并消费 watcher 事件，复用现有 hook 通知通道，记录被 hook 拒绝的变更，并向会话事件流发送处理结果。watcher 由管理器自己的路径定位。
- `agent_session/mod.rs` 和 `core_init.rs` 初始化可整体替换的 `ConfigSnapshot`，由 `builtin_tools.rs`、`permissions_api.rs` 和 `recovery_api.rs` 读取。诊断顺序保留为文件层、有效配置、固定诊断、hooks。
- `session_init.rs`、`accessors.rs` 和 `hooks.rs` 接通构造、取消及现有 hook 接口。`types.rs` 增加事件，测试公共模块补全事件名。
- `kiana-config/tests/config_watch.rs` 新增三项测试。`kiana-session/tests/config_reload.rs` 新增五项无 UI 的端到端测试。

## 3. 验证结果

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
```

| 检查 | 结果 |
| --- | --- |
| 两个 crate 的 `cargo check` | 通过 |
| `kiana-config` 全套 nextest | 878 通过，21 失败，1 跳过。新增三项均通过。21 项失败均来自 wiremock 端口绑定 |
| `kiana-session` 指定 nextest | 46 通过，包括 5 项 `config_reload`、15 项 `hooks_wiring`、26 项 `permissions_integration` |
| `kiana-config` 格式检查 | 通过，零输出 |
| `kiana-session` 格式检查 | 54 处差异，涉及 18 个文件，与基线一致。已逐段核对本次涉及的文件 |
| 两个 crate 的 Clippy | 通过，输出包含警告 |
| `git diff --check` | 通过 |
| Cargo 清单与锁文件 | 与 HEAD 一致 |

以下按执行顺序收录完整输出。格式检查输出中的终端颜色控制符与空白行上的空格已移除。新文件路径见第 6 节。

<details>
<summary><code>cargo check -p kiana-config</code>（退出码 0）</summary>

```text
    Checking kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 9.16s
```

</details>

<details>
<summary><code>cargo check -p kiana-session</code>（退出码 0）</summary>

```text
    Checking kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
    Checking kiana-theme v0.1.0 (/home/ctyun/code/kiana/crates/kiana-theme)
    Checking kiana-ext-api v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ext-api)
    Checking kiana-ui-kit v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ui-kit)
    Checking kiana-tools v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tools)
    Checking kiana-export v0.1.0 (/home/ctyun/code/kiana/crates/kiana-export)
    Checking kiana-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-extensions)
    Checking kiana-resources v0.1.0 (/home/ctyun/code/kiana/crates/kiana-resources)
    Checking kiana-session v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 47.03s
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-config</code>（退出码 100）</summary>

```text
   Compiling kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
    Finished `test` profile [unoptimized] target(s) in 30.75s
────────────
 Nextest run ID ba0218f8-95aa-42cc-a3bc-b22c2cd116ea with nextest profile: default
    Starting 899 tests across 63 binaries (1 test skipped)
        PASS [   0.011s] (  1/899) kiana-config auth_guidance::tests::login_help_is_three_verbatim_lines
        PASS [   0.012s] (  2/899) kiana-config auth::storage::tests::node_io_error_format_matches_node
        PASS [   0.012s] (  3/899) kiana-config auth::models_store::tests::missing_entry_still_observes_an_aborted_signal
        PASS [   0.012s] (  4/899) kiana-config auth::models_store::tests::falsy_entry_still_observes_an_aborted_signal
        PASS [   0.012s] (  5/899) kiana-config cache::warmer::tests::cost_trimming_keeps_at_least_three_decimals
        PASS [   0.013s] (  6/899) kiana-config auth_guidance::tests::no_model_selected_message_wraps_the_help
        PASS [   0.013s] (  7/899) kiana-config auth_guidance::tests::unknown_provider_uses_the_selected_model_wording
        PASS [   0.015s] (  8/899) kiana-config auth::storage::tests::lock_and_file_errors_carry_the_node_errno_code
        PASS [   0.014s] (  9/899) kiana-config auth_guidance::tests::no_models_message_prefixes_the_help
        PASS [   0.014s] ( 10/899) kiana-config keybindings::key_id::tests::base_key_list_matches_the_ts_key_object
        PASS [   0.015s] ( 11/899) kiana-config auth::storage::tests::permission_denied_lock_error_code_is_platform_specific
        PASS [   0.015s] ( 12/899) kiana-config cache::warmer::tests::round_matches_js_half_up
        PASS [   0.016s] ( 13/899) kiana-config keybindings::key_id::tests::accepts_the_documented_valid_bindings
        PASS [   0.016s] ( 14/899) kiana-config cache::warmer::tests::delay_is_ninety_percent_with_ten_second_margin
        PASS [   0.019s] ( 15/899) kiana-config cache::warmer::tests::dollars_use_three_decimals_and_sign_before_the_dollar
        PASS [   0.020s] ( 16/899) kiana-config cache::warmer::tests::decision_time_formats_hours_minutes_seconds
        PASS [   0.011s] ( 17/899) kiana-config keybindings::key_id::tests::rejects_the_documented_invalid_bindings
        PASS [   0.013s] ( 18/899) kiana-config keybindings::tests::array_index_definition_matches_ecmascript
        PASS [   0.013s] ( 19/899) kiana-config keybindings::schema::tests::schema_has_ninety_two_properties_in_keybindings_order
        PASS [   0.011s] ( 20/899) kiana-config keybindings::tests::sort_uses_utf16_code_units
        PASS [   0.012s] ( 21/899) kiana-config keybindings::tests::platform_names_match_node
        PASS [   0.012s] ( 22/899) kiana-config keybindings::tests::migration_table_has_fifty_nine_entries
        PASS [   0.014s] ( 23/899) kiana-config keybindings::tests::default_tables_have_expected_sizes
        PASS [   0.011s] ( 24/899) kiana-config logging::tests::entry_format_and_single_line_sanitize_newlines
        PASS [   0.014s] ( 25/899) kiana-config logging::tests::level_parsing_is_case_insensitive_and_defaults_to_info
        PASS [   0.015s] ( 26/899) kiana-config logging::tests::level_filter_follows_severity_order
        PASS [   0.015s] ( 27/899) kiana-config logging::tests::failed_rotation_reopens_the_active_log_for_later_writes
        PASS [   0.018s] ( 28/899) kiana-config keybindings::schema::tests::property_descriptions_come_from_keybindings
        PASS [   0.013s] ( 29/899) kiana-config logging::tests::rolling_log_does_not_rotate_an_empty_file_even_for_a_long_line
        PASS [   0.010s] ( 30/899) kiana-config logging::tests::rotation_plan_shifts_newest_first_and_drops_oldest
        PASS [   0.015s] ( 31/899) kiana-config logging::tests::rolling_log_reopens_existing_file_with_its_current_length
        PASS [   0.010s] ( 32/899) kiana-config logging::tests::rotation_plan_treats_zero_files_as_one
        PASS [   0.014s] ( 33/899) kiana-config logging::tests::rolling_log_rotates_and_keeps_the_configured_number_of_files
        PASS [   0.009s] ( 34/899) kiana-config models::catalog_http::tests::builds_the_catalog_url
        PASS [   0.010s] ( 35/899) kiana-config logging::tests::rotation_plan_with_one_file_only_removes_active_file
        PASS [   0.011s] ( 36/899) kiana-config logging::tests::should_rotate_accounts_for_incoming_bytes
        PASS [   0.011s] ( 37/899) kiana-config models::catalog_http::tests::encodes_uri_components_like_javascript
        PASS [   0.011s] ( 38/899) kiana-config models::catalog_http::tests::parses_http_dates
        PASS [   0.010s] ( 39/899) kiana-config models::catalog_http::tests::parses_v8_absolute_date_forms
        PASS [   0.013s] ( 40/899) kiana-config models::catalog_http::tests::parses_v8_local_date_forms
        PASS [   0.011s] ( 41/899) kiana-config models::resolver::minimatch_10::tests::glob_escapes_follow_the_minimatch_fast_paths
        PASS [   0.012s] ( 42/899) kiana-config models::config_file::tests::formats_required_paths_like_typebox
        PASS [   0.011s] ( 43/899) kiana-config models::resolver::tests::argv_decoding_is_lossy_like_process_argv
        PASS [   0.011s] ( 44/899) kiana-config models::resolver::tests::force_color_parses_arbitrarily_long_numeric_levels
        PASS [   0.016s] ( 45/899) kiana-config models::resolver::minimatch_10::tests::dot_traversal_is_guarded
        PASS [   0.011s] ( 46/899) kiana-config models::resolver::tests::is_alias_prefers_plain_ids_and_latest_over_dates
        PASS [   0.016s] ( 47/899) kiana-config models::resolver::minimatch_10::tests::brace_numeric_ranges_use_js_number_formatting
        PASS [   0.012s] ( 48/899) kiana-config models::resolver::tests::split_provider_prefix_uses_the_longest_provider_id
        PASS [   0.014s] ( 49/899) kiana-config models::resolver::tests::split_thinking_suffix_uses_the_last_colon
        PASS [   0.021s] ( 50/899) kiana-config models::resolver::minimatch_10::tests::brace_expansions_match_the_reference
        PASS [   0.012s] ( 51/899) kiana-config settings::key_path::tests::dots_and_backslashes_in_keys_are_escaped
        PASS [   0.020s] ( 52/899) kiana-config models::resolver::minimatch_10::tests::nocase_uses_ecmascript_canonicalization
        PASS [   0.017s] ( 53/899) kiana-config models::resolver::tests::thinking_level_validator_matches_extended_levels_plus_off
        PASS [   0.019s] ( 54/899) kiana-config models::resolver::tests::minimatch_matches_minimatch_semantics_for_the_documented_subset
        PASS [   0.014s] ( 55/899) kiana-config settings::deprecated::tests::deprecated_paths_and_replacements_are_declared
        PASS [   0.013s] ( 56/899) kiana-config settings::key_path::tests::nested_paths_are_dot_separated
        PASS [   0.014s] ( 57/899) kiana-config settings::layers::tests::cli_overlay_preserves_metadata_and_nulls_until_resolution
        PASS [   0.012s] ( 58/899) kiana-config settings::layers::tests::higher_layer_wins_across_all_sources
        PASS [   0.014s] ( 59/899) kiana-config settings::layers::tests::arrays_use_the_key_table
        PASS [   0.014s] ( 60/899) kiana-config settings::layers::tests::fingerprint_is_key_order_insensitive_and_value_sensitive
        PASS [   0.016s] ( 61/899) kiana-config settings::layers::tests::concat_arrays_deduplicate_and_keep_order
        PASS [   0.018s] ( 62/899) kiana-config settings::layers::tests::empty_allowlist_denies_everything
        PASS [   0.014s] ( 63/899) kiana-config settings::layers::tests::hooks_deduplicate_js_equivalent_timeouts
        PASS [   0.013s] ( 64/899) kiana-config settings::layers::tests::malformed_project_deny_preserves_all_array_denies
        PASS [   0.013s] ( 65/899) kiana-config settings::layers::tests::malformed_permission_arrays_preserve_managed_allow_ask_and_restrictive_rules
        PASS [   0.013s] ( 66/899) kiana-config settings::layers::tests::mcp_allow_deny_conflicts_reject_the_server
        PASS [   0.018s] ( 67/899) kiana-config settings::layers::tests::layer_fingerprints_are_per_layer
        PASS [   0.014s] ( 68/899) kiana-config settings::layers::tests::managed_permission_rules_only_keeps_deny_from_all_layers
        PASS [   0.014s] ( 69/899) kiana-config settings::layers::tests::managed_policy_keys_are_not_overridden_by_project
        PASS [   0.013s] ( 70/899) kiana-config settings::layers::tests::non_array_mcp_allowlist_denies_every_server
        PASS [   0.014s] ( 71/899) kiana-config settings::layers::tests::nested_permission_mcp_policy_keys_are_applied
        PASS [   0.013s] ( 72/899) kiana-config settings::layers::tests::non_managed_mcp_deny_wins_over_managed_allowlist
        PASS [   0.013s] ( 73/899) kiana-config settings::layers::tests::objects_merge_recursively_and_scalars_override
        PASS [   0.025s] ( 74/899) kiana-config settings::layers::tests::managed_hooks_only_drops_user_hooks
        PASS [   0.016s] ( 75/899) kiana-config settings::layers::tests::replace_arrays_do_not_concatenate
        PASS [   0.013s] ( 76/899) kiana-config settings::layers::tests::unparsable_mcp_deny_entries_deny_every_server
        PASS [   0.019s] ( 77/899) kiana-config settings::layers::tests::null_mcp_lists_are_treated_as_absent
        PASS [   0.017s] ( 78/899) kiana-config settings::layers::tests::strict_diagnostics_only_for_managed_layers
        PASS [   0.016s] ( 79/899) kiana-config settings::layers::tests::syntax_errors_fail_the_layer_with_line_and_column
        PASS [   0.014s] ( 80/899) kiana-config settings::layers::tests::wildcard_matching_is_linear_and_anchored
        PASS [   0.015s] ( 81/899) kiana-config settings::permissions::tests::invalid_json_is_an_error_instead_of_overwriting
        PASS [   0.012s] ( 82/899) kiana-config settings::permissions::tests::local_null_values_do_not_override_base_settings
        PASS [   0.013s] ( 83/899) kiana-config settings::permissions::tests::merge_unions_rules_and_lets_local_mode_win
        PASS [   0.015s] ( 84/899) kiana-config settings::permissions::tests::symlinked_config_directory_is_not_followed
        PASS [   0.012s] ( 85/899) kiana-config settings::shell::tests::numbers_use_integer_value_and_representable_range
        PASS [   0.013s] ( 86/899) kiana-config settings::permissions::tests::symlinked_settings_files_are_not_followed
        PASS [   0.013s] ( 87/899) kiana-config settings::shell::tests::repaired_timeout_pair_stays_in_range
        PASS [   0.010s] ( 88/899) kiana-config settings::storage::tests::node_fs_errors_use_node_code_description_and_syscall
        PASS [   0.014s] ( 89/899) kiana-config settings::schema::tests::env_key_matches_snapshot
        PASS [   0.012s] ( 90/899) kiana-config settings::storage::tests::reading_a_directory_matches_the_node_message
        PASS [   0.012s] ( 91/899) kiana-config settings::strict::tests::escaped_keys_are_located_through_the_escaped_path
        PASS [   0.010s] ( 92/899) kiana-config settings::strict::tests::reports_invalid_enum_value_and_nested_unknown_rule_field
        PASS [   0.011s] ( 93/899) kiana-config settings::strict::tests::nested_policy_keys_and_extra_sections_are_not_unknown_fields
        PASS [   0.013s] ( 94/899) kiana-config settings::strict::tests::legacy_settings_fields_are_not_unknown
        PASS [   0.014s] ( 95/899) kiana-config settings::strict::tests::policy_keys_are_type_checked
        PASS [   0.017s] ( 96/899) kiana-config settings::strict::tests::locates_fields_after_deep_lenient_values
        PASS [   0.013s] ( 97/899) kiana-config settings::strict::tests::reports_type_error_at_the_value_position
        PASS [   0.045s] ( 98/899) kiana-config settings::permissions::tests::append_is_idempotent_for_identical_rules
        PASS [   0.010s] ( 99/899) kiana-config settings::strict::tests::syntax_errors_carry_one_based_line_and_column
        PASS [   0.011s] (100/899) kiana-config settings::strict::tests::reports_unknown_field_with_line_column_and_key_path
        PASS [   0.012s] (101/899) kiana-config settings::strict::tests::valid_policy_document_has_no_diagnostics
        PASS [   0.034s] (102/899) kiana-config settings::storage::tests::crash_and_cancel_rename_failure_cleans_up_temporary_file
        PASS [   0.033s] (103/899) kiana-config settings::storage::tests::persist_failure_keeps_original_bytes
        PASS [   0.014s] (104/899) kiana-config settings::tests::reload_keeps_settings_readable_while_waiting_for_storage
        PASS [   0.049s] (105/899) kiana-config settings::permissions::tests::append_preserves_other_fields_and_key_order
        PASS [   0.033s] (106/899) kiana-config settings::storage::tests::writing_to_dev_full_matches_the_node_message
        PASS [   0.047s] (107/899) kiana-config settings::permissions::tests::null_permissions_is_treated_as_absent_when_appending
        PASS [   0.009s] (108/899) kiana-config::auth_guidance no_models_available_message_is_verbatim
        PASS [   0.011s] (109/899) kiana-config::auth_guidance messages_share_the_same_help_block
        PASS [   0.018s] (110/899) kiana-config settings::tests::revoking_project_trust_discards_a_pending_grant
        PASS [   0.011s] (111/899) kiana-config::auth_guidance no_api_key_found_message_is_verbatim
        PASS [   0.016s] (112/899) kiana-config settings::tests::set_project_trusted_keeps_settings_readable_while_waiting_for_storage
        PASS [   0.012s] (113/899) kiana-config::auth_guidance login_help_is_three_verbatim_lines
        PASS [   0.008s] (114/899) kiana-config::auth_guidance unknown_provider_renders_as_the_selected_model
        PASS [   0.008s] (115/899) kiana-config::auth_guidance unknown_provider_sentinel_is_the_ts_literal
        PASS [   0.010s] (116/899) kiana-config::auth_guidance provider_name_is_interpolated_verbatim
        PASS [   0.012s] (117/899) kiana-config::auth_guidance no_model_selected_message_is_verbatim
        PASS [   0.009s] (118/899) kiana-config::auth_lock aborts_when_the_signal_is_cancelled
        PASS [   0.010s] (119/899) kiana-config::auth_lock async_lock_acquires_and_releases
        PASS [   0.052s] (120/899) kiana-config settings::storage::tests::migration_backups_use_numeric_suffixes_and_keep_the_newest_three
        PASS [   0.009s] (121/899) kiana-config::auth_lock formats_io_errors_like_node_libuv
        PASS [   0.009s] (122/899) kiana-config::auth_lock excludes_other_holders
        PASS [   0.009s] (123/899) kiana-config::auth_lock formats_permission_denied_like_node_libuv
        PASS [   0.009s] (124/899) kiana-config::auth_lock locks_the_target_with_a_custom_lockfile_path
        PASS [   0.010s] (125/899) kiana-config::auth_lock creates_and_removes_the_lock_directory
        PASS [   0.010s] (126/899) kiana-config::auth_lock clamps_stale_thresholds_like_proper_lockfile
        PASS [   0.009s] (127/899) kiana-config::auth_lock passes_through_non_elocked_errors
        PASS [   0.029s] (128/899) kiana-config settings::versioning::tests::crash_and_cancel_after_version_backup_removes_only_new_backup
        PASS [   0.010s] (129/899) kiana-config::auth_lock treats_zero_stale_as_the_proper_lockfile_minimum
        PASS [   0.012s] (130/899) kiana-config::auth_lock treats_locks_older_than_thirty_seconds_as_stale_with_injected_clock
        PASS [   0.013s] (131/899) kiana-config::auth_storage creates_new_auth_files_with_owner_only_permissions
        PASS [   0.015s] (132/899) kiana-config::auth_storage coalesces_file_reloads_across_concurrent_readers_and_storage_instances
        PASS [   0.014s] (133/899) kiana-config::auth_storage credential_scoped_env_takes_precedence_and_remains_inspectable
        PASS [   0.016s] (134/899) kiana-config::auth_storage delete_removes_one_credential_while_preserving_others
        PASS [   0.014s] (135/899) kiana-config::auth_storage does_not_overwrite_malformed_auth_files
        PASS [   0.014s] (136/899) kiana-config::auth_storage does_not_write_after_lock_acquisition_failure_and_recovers_on_retry
        PASS [   0.011s] (137/899) kiana-config::auth_storage in_memory_backend_runs_sync_locks_and_writes_next
        PASS [   0.014s] (138/899) kiana-config::auth_storage in_memory_storage_implements_the_same_credential_store_behavior
        PASS [   0.013s] (139/899) kiana-config::auth_storage modify_persists_a_credential_while_preserving_unrelated_external_edits
        PASS [   0.038s] (140/899) kiana-config::auth_storage cancels_a_queued_in_memory_mutation_without_running_it_later
        PASS [   0.013s] (141/899) kiana-config::auth_storage modify_with_undefined_leaves_the_current_credential_unchanged
        PASS [   0.018s] (142/899) kiana-config::auth_storage pre_aborted_file_operations_do_not_create_the_backing_file_or_run_the_mutation
        PASS [   0.019s] (143/899) kiana-config::auth_storage preserves_the_mode_of_an_existing_auth_file
        PASS [   0.016s] (144/899) kiana-config::auth_storage read_only_storage_never_creates_files_or_executes_commands
        PASS [   0.019s] (145/899) kiana-config::auth_storage preserves_unrepresentable_entries_when_modifying_other_providers
        PASS [   0.018s] (146/899) kiana-config::auth_storage read_only_storage_validates_auth_json_verbatim
        PASS [   0.070s] (147/899) kiana-config::auth_lock retries_elocked_ten_times_then_succeeds
        PASS [   0.017s] (148/899) kiana-config::auth_storage read_reports_the_ts_type_error_for_non_string_api_keys
        PASS [   0.057s] (149/899) kiana-config::auth_storage holds_the_file_lock_until_a_cancelled_active_callback_settles_without_committing_it
        PASS [   0.035s] (150/899) kiana-config::auth_storage preserves_the_stored_credential_after_cancelling_an_active_refresh_mutation
        PASS [   0.019s] (151/899) kiana-config::auth_storage read_stored_credential_is_lock_free_and_does_not_create_files
        PASS [   0.018s] (152/899) kiana-config::auth_storage reads_and_resolves_stored_api_key_credentials
        PASS [   0.180s] (153/899) kiana-config models::resolver::minimatch_10::tests::edge_cases_match_minimatch
        PASS [   0.016s] (154/899) kiana-config::auth_storage refresh_failure_through_models::translates_a_credential_store_refresh_failure_and_allows_a_later_retry
        PASS [   0.015s] (155/899) kiana-config::auth_storage releases_a_file_lock_acquired_concurrently_with_cancellation_before_mutation
        PASS [   0.015s] (156/899) kiana-config::auth_storage reports_node_style_auth_file_errors
        PASS [   0.092s] (157/899) kiana-config::auth_lock async_retry_gives_up_at_the_deadline_without_stealing_a_fresh_lock
        PASS [   0.014s] (158/899) kiana-config::auth_storage reports_v8_json_parse_errors_verbatim
        PASS [   0.065s] (159/899) kiana-config::auth_storage keeps_a_coalesced_reload_alive_while_another_credential_reader_is_waiting
        PASS [   0.012s] (160/899) kiana-config::auth_storage returns_oauth_credentials_unchanged
        PASS [   0.014s] (161/899) kiana-config::auth_storage resolves_command_backed_api_key_credentials
        PASS [   0.012s] (162/899) kiana-config::auth_storage serializes_concurrent_modifications
        PASS [   0.011s] (163/899) kiana-config::auth_storage unrepresentable_stored_entries_do_not_block_reads_or_repairs
        PASS [   0.015s] (164/899) kiana-config::auth_storage tolerates_non_object_top_level_auth_documents
        PASS [   0.011s] (165/899) kiana-config::cache_warmer does_not_issue_refreshes_after_their_safe_deadline
        PASS [   0.014s] (166/899) kiana-config::cache_warmer derives_eligibility_and_timing_from_retention_and_provider_behavior
        PASS [   0.010s] (167/899) kiana-config::cache_warmer formats_status_and_usage_entries
        PASS [   0.018s] (168/899) kiana-config::cache_warmer aborts_replaced_requests_and_does_not_record_failed_refreshes
        PASS [   0.020s] (169/899) kiana-config::auth_storage writes_auth_json_matching_ts_golden_fixtures
        PASS [   0.009s] (170/899) kiana-config::cache_warmer manual_timer_starts_and_clears
        PASS [   0.025s] (171/899) kiana-config::cache_warmer applies_economic_decisions_and_extension_overrides
        PASS [   0.033s] (172/899) kiana-config::auth_storage serializes_in_memory_mutations_across_providers
        PASS [   0.016s] (173/899) kiana-config::cache_warmer real_session_manager_satisfies_the_cache_warmer_session_seam
        PASS [   0.016s] (174/899) kiana-config::cache_warmer rechecks_the_deadline_after_an_extension_decision
        PASS [   0.012s] (175/899) kiana-config::cli_config array_index_is_layer_local
        PASS [   0.019s] (176/899) kiana-config::cache_warmer replays_profitable_requests_and_preserves_options_across_repeated_refreshes
        PASS [   0.017s] (177/899) kiana-config::cli_config array_index_creates_and_replaces
        PASS [   0.011s] (178/899) kiana-config::cli_config config_json_must_be_object
        PASS [   0.013s] (179/899) kiana-config::cli_config assignments_merge_in_argv_order
        PASS [   0.015s] (180/899) kiana-config::cli_config invalid_assignments_are_errors
        PASS [   0.026s] (181/899) kiana-config::cache_warmer stops_for_unsupported_requests_context_changes_and_mode_changes
        PASS [   0.014s] (182/899) kiana-config::cli_config local_permission_write_requires_trust
        PASS [   0.013s] (183/899) kiana-config::cli_config no_config_rejects_local_permission_write
        PASS [   0.016s] (184/899) kiana-config::cli_config no_config_keeps_policy_layers
        PASS [   0.018s] (185/899) kiana-config::cli_config no_config_skips_user_project_local
        PASS [   0.012s] (186/899) kiana-config::cli_config numbers_are_formatted_by_js_rules
        PASS [   0.017s] (187/899) kiana-config::cli_config no_config_write_is_refused
        PASS [   0.012s] (188/899) kiana-config::cli_config raw_string_escape_hatch
        PASS [   0.015s] (189/899) kiana-config::cli_config parse_table_matches_design
        PASS [   0.072s] (190/899) kiana-config::auth_storage retries_a_briefly_contended_file_lock
        PASS [   0.013s] (191/899) kiana-config::cli_config settings_inputs_merge_in_order
        PASS [   0.032s] (192/899) kiana-config::cli_config local_permission_write_appends
        PASS [   0.011s] (193/899) kiana-config::cli_config settings_inputs_must_be_objects
        PASS [   0.015s] (194/899) kiana-config::client_identity get_client_identity_matches_the_explicit_environment_entry_point
        PASS [   0.013s] (195/899) kiana-config::client_identity turns_attribution_off_when_telemetry_is_disabled
        PASS [   0.016s] (196/899) kiana-config::client_identity environment_value_wins_over_settings_in_both_directions
        PASS [   0.015s] (197/899) kiana-config::client_identity turns_attribution_off_with_kiana_telemetry_0
        PASS [   0.015s] (198/899) kiana-config::config_audit append_preserves_symlink_targets
        PASS [   0.022s] (199/899) kiana-config::client_identity identifies_kiana_with_a_detailed_user_agent_and_attribution_as_a_cli_agent
        PASS [   0.008s] (200/899) kiana-config::config_layers array_merge_is_table_driven
        PASS [   0.032s] (201/899) kiana-config::config_audit append_cannot_turn_the_settings_file_into_an_audit_log
        PASS [   0.022s] (202/899) kiana-config::config_audit inspection_counts_malformed_records_without_changing_the_log
        PASS [   0.011s] (203/899) kiana-config::config_layers baseline_fingerprint_matches_wp01_fixture
        PASS [   0.186s] (204/899) kiana-config::auth_storage cancels_a_signalled_credential_read_waiting_for_a_held_file_lock
        PASS [   0.008s] (205/899) kiana-config::config_layers higher_layer_wins_for_every_source
        PASS [   0.009s] (206/899) kiana-config::config_layers fingerprints_are_order_insensitive_and_value_sensitive
        PASS [   0.191s] (207/899) kiana-config::auth_storage aborts_while_waiting_for_a_held_file_lock_without_running_the_mutation_later
        PASS [   0.008s] (208/899) kiana-config::config_layers labels_change_fingerprint
        PASS [   0.008s] (209/899) kiana-config::config_layers managed_policy_cannot_be_overridden_by_project
        PASS [   0.007s] (210/899) kiana-config::config_layers managed_policy_flags_survive_cli_layer
        PASS [   0.010s] (211/899) kiana-config::config_layers managed_permission_rules_only_keeps_all_deny_rules
        PASS [   0.007s] (212/899) kiana-config::config_layers managed_policy_parses_snake_and_camel_case
        PASS [   0.008s] (213/899) kiana-config::config_layers origins_identify_the_actual_winner
        PASS [   0.040s] (214/899) kiana-config::config_audit missing_file_noop_and_conflict_have_null_fingerprints
        PASS [   0.046s] (215/899) kiana-config::config_audit migration_preserves_original_bytes_and_discards_backup_when_audit_append_fails
        PASS [   0.008s] (216/899) kiana-config::config_layers strict_diagnostics_target_managed_files_only
        PASS [   0.009s] (217/899) kiana-config::config_layers standard_paths_point_at_project_and_local_files
        PASS [   0.010s] (218/899) kiana-config::config_layers user_deny_still_applies_under_a_managed_allowlist
        PASS [   0.011s] (219/899) kiana-config::config_layers syntax_error_carries_file_line_and_column
        PASS [   0.010s] (220/899) kiana-config::config_schemas accepts_schema_in_settings_json_and_preserves_unknown_settings
        PASS [   0.013s] (221/899) kiana-config::config_schemas compaction_raw_accessors_expose_invalid_values_for_errors
        PASS [   0.010s] (222/899) kiana-config::config_schemas raw_accessor_returns_typed_or_preserved_values
        PASS [   0.011s] (223/899) kiana-config::config_schemas compaction_settings_expose_typed_overrides
        PASS [   0.015s] (224/899) kiana-config::config_schemas record_keys_with_line_terminators_bypass_value_validation
        PASS [   0.011s] (225/899) kiana-config::config_schemas rejects_settings_values_that_runtime_accessors_reject
        PASS [   0.013s] (226/899) kiana-config::config_schemas rejects_non_positive_settings_token_limits
        PASS [   0.010s] (227/899) kiana-config::config_schemas settings_accept_every_literal_and_union_branch
        PASS [   0.011s] (228/899) kiana-config::config_schemas settings_defaults_expand_to_a_settings_value
        PASS [   0.012s] (229/899) kiana-config::config_schemas settings_defaults_match_the_typescript_source
        PASS [   0.022s] (230/899) kiana-config::config_schemas rejects_malformed_known_settings_fields
        PASS [   0.010s] (231/899) kiana-config::config_schemas settings_input_mirrors_the_65_top_level_properties
        PASS [   0.010s] (232/899) kiana-config::config_schemas settings_preserve_invalid_and_unknown_values
        PASS [   0.073s] (233/899) kiana-config::config_audit rollback_reads_legacy_migration_hashes_and_ignores_rollback_rows
        PASS [   0.014s] (234/899) kiana-config::config_schemas thinking_levels_accept_all_seven_values_and_reject_unknown
        PASS [   0.013s] (235/899) kiana-config::config_schemas top_level_json_arrays_deserialize_as_empty_settings
        PASS [   0.012s] (236/899) kiana-config::config_schemas ui_settings_parse_serialize_and_validate
        PASS [   0.015s] (237/899) kiana-config::config_schemas typed_field_assignment_overrides_stale_invalid_value
        PASS [   0.013s] (238/899) kiana-config::config_schemas validator_reports_the_failing_path
        PASS [   0.013s] (239/899) kiana-config::config_schemas validates_representative_settings_json_documents
        PASS [   0.025s] (240/899) kiana-config::config_single_source builtin_layer_is_prefilled_and_fingerprint_stable
        PASS [   0.027s] (241/899) kiana-config::config_single_source cli_flag_and_session_layers_override_files
        PASS [   0.024s] (242/899) kiana-config::config_single_source local_scope_typed_keys_are_effective
        PASS [   0.029s] (243/899) kiana-config::config_single_source default_tools_modifiers_apply_across_layers
        PASS [   0.030s] (244/899) kiana-config::config_single_source metadata_keys_never_enter_effective_config
        PASS [   0.014s] (245/899) kiana-config::config_validation array_root_yields_single_type_warning
        PASS [   0.136s] (246/899) kiana-config::config_audit appends_redacted_record_for_each_config_mutation
        PASS [   0.043s] (247/899) kiana-config::config_single_source null_deletes_key_at_layer
        PASS [   0.017s] (248/899) kiana-config::config_validation boolean_validator_and_strict_agree_on_known_keys
        PASS [   0.011s] (249/899) kiana-config::config_validation deprecated_key_never_rejects_policy_layer
        PASS [   0.009s] (250/899) kiana-config::config_validation deprecated_keys_are_not_also_unknown
        PASS [   0.038s] (251/899) kiana-config::config_single_source policy_layers_feed_typed_keys_in_precedence_order
        PASS [   0.009s] (252/899) kiana-config::config_validation deprecated_keys_warn_when_replacements_already_exist
        PASS [   0.065s] (253/899) kiana-config::config_single_source explicit_overrides_replace_and_clear_one_layer_per_source
        PASS [   0.008s] (254/899) kiana-config::config_validation every_known_key_has_typed_schema
        PASS [   0.012s] (255/899) kiana-config::config_validation deprecated_migration_keys_warn_before_migration
        PASS [   0.028s] (256/899) kiana-config::config_validation current_keys_are_not_reported_deprecated
        PASS [   0.045s] (257/899) kiana-config::config_single_source untrusted_project_ignores_project_and_local_layers
        PASS [   0.011s] (258/899) kiana-config::config_validation legacy_settings_file_has_no_error_diagnostics
        PASS [   0.012s] (259/899) kiana-config::config_validation invalid_enum_lists_allowed_values
        PASS [   0.016s] (260/899) kiana-config::config_validation policy_layer_errors_reject_layer_but_user_layer_warns
        PASS [   0.056s] (261/899) kiana-config::config_single_source v0_effective_matches_baseline
        PASS [   0.015s] (262/899) kiana-config::config_validation rejected_managed_layer_keeps_permission_deny_fail_closed
        PASS [   0.016s] (263/899) kiana-config::config_validation policy_parse_error_is_not_a_layer_rejection
        PASS [   0.016s] (264/899) kiana-config::config_validation policy_type_error_uses_key_span_for_unknown_but_value_span_for_type
        PASS [   0.021s] (265/899) kiana-config::config_validation permission_mode_aliases_are_accepted
        PASS [   0.013s] (266/899) kiana-config::config_validation rejected_managed_layer_preserves_restrictions_without_grants
        PASS [   0.014s] (267/899) kiana-config::config_validation rejected_mcp_allowlist_can_only_narrow_an_applied_allowlist
        PASS [   0.014s] (268/899) kiana-config::config_validation rejected_policy_layer_is_marked_in_layer_fingerprints
        PASS [   0.015s] (269/899) kiana-config::config_validation skills_object_form_is_deprecated
        PASS [   0.012s] (270/899) kiana-config::config_validation type_error_points_to_value_span
        PASS [   0.012s] (271/899) kiana-config::config_validation strict_schema_extra_keys_are_exactly_the_17_non_runtime_keys
        PASS [   0.012s] (272/899) kiana-config::config_validation unknown_key_in_closed_object_reports_nested_path
        PASS [   0.013s] (273/899) kiana-config::config_validation unknown_key_suggests_nearest_known_key
        PASS [   0.014s] (274/899) kiana-config::config_validation unknown_key_without_close_match_has_no_suggestion
        PASS [   0.017s] (275/899) kiana-config::config_validation validation_fingerprint_includes_empty_settings_but_excludes_invalid_json
        PASS [   0.012s] (276/899) kiana-config::config_watch debounces_burst_into_single_change
        PASS [   0.016s] (277/899) kiana-config::config_value_migration leaves_uppercase_models_json_api_key_and_header_values_unchanged
        PASS [   0.017s] (278/899) kiana-config::config_watch apply_external_change_applies_user_change
        PASS [   0.018s] (279/899) kiana-config::config_value_migration leaves_uppercase_auth_json_api_key_values_unchanged
        PASS [   0.024s] (280/899) kiana-config::config_watch apply_external_change_skips_untrusted_project
        PASS [   0.012s] (281/899) kiana-config::config_watch duplicate_removals_keep_the_original_deadline
        PASS [   0.148s] (282/899) kiana-config::config_single_source all_typed_keys_come_from_merged_layers
        PASS [   0.023s] (283/899) kiana-config::config_watch heartbeat_for_exited_pid_is_stale
        PASS [   0.030s] (284/899) kiana-config::config_watch heartbeat_atomically_replaces_existing_file_with_mode_0600
        PASS [   0.010s] (285/899) kiana-config::config_watch internal_write_markers_expire_and_are_consumed_once
        PASS [   0.331s] (286/899) kiana-config::config_audit audit_failure_does_not_fail_the_write
        PASS [   0.300s] (287/899) kiana-config::config_value_migration does_not_throw_on_malformed_models_json_during_migrations
        PASS [   0.332s] (288/899) kiana-config::config_value_migration does_not_throw_on_blank_models_json_during_migrations
        PASS [   0.720s] (289/899) kiana-config::config_audit concurrent_appends_keep_lines_intact
        PASS [   0.012s] (290/899) kiana-config::config_watch watch_source_reports_file_backend_paths
        PASS [   0.058s] (291/899) kiana-config::config_write expected_fingerprint_mismatch_does_not_write
        PASS [   0.562s] (292/899) kiana-config::config_watch malformed_reload_clears_the_baseline_until_repaired
        PASS [   0.016s] (293/899) kiana-config::config_write fifo_and_non_regular_paths_are_rejected
        PASS [   0.016s] (294/899) kiana-config::config_write get_uses_merged_layers
        PASS [   0.024s] (295/899) kiana-config::config_write global_single_key_edit_writes_through_regular_symlink
        PASS [   1.011s] (296/899) kiana-config::auth_lock reports_compromised_when_the_lock_directory_disappears
        PASS [   0.067s] (297/899) kiana-config::config_write persist_uses_atomic_rename
        PASS [   0.093s] (298/899) kiana-config::config_write local_single_key_edits_obey_project_trust_and_preserve_siblings
        PASS [   0.063s] (299/899) kiana-config::config_write policy_scopes_can_be_read_but_not_written
        PASS [   0.012s] (300/899) kiana-config::default_tools_setting applies_name_and_name_tool_options_to_the_default_selection
        PASS [   0.010s] (301/899) kiana-config::default_tools_setting applies_tool_modifiers_in_order
        PASS [   0.010s] (302/899) kiana-config::default_tools_setting default_tool_names_match_typescript
        PASS [   0.010s] (303/899) kiana-config::default_tools_setting identifies_tool_modifiers
        PASS [   0.034s] (304/899) kiana-config::config_write set_value_validates_before_write
        PASS [   0.009s] (305/899) kiana-config::default_tools_setting resolves_default_tools_selection
        PASS [   0.012s] (306/899) kiana-config::default_tools_setting merges_default_tools_layers
        PASS [   0.010s] (307/899) kiana-config::default_tools_setting rejects_invalid_tool_modifier_options
        PASS [   0.011s] (308/899) kiana-config::defaults radius_constants_match_typescript
        PASS [   0.011s] (309/899) kiana-config::defaults default_thinking_level_is_medium
        PASS [   0.012s] (310/899) kiana-config::defaults radius_gateway_url_defaults_and_honors_env_override
        PASS [   0.019s] (311/899) kiana-config::defaults telemetry_env_fully_overrides_settings
        PASS [   0.019s] (312/899) kiana-config::defaults telemetry_falls_back_to_settings_when_env_is_undefined
        PASS [   0.029s] (313/899) kiana-config::defaults telemetry_accepts_truthy_env_flags_case_insensitively
        PASS [   0.009s] (314/899) kiana-config::defaults thinking_level_options_keep_ui_order
        PASS [   0.018s] (315/899) kiana-config::defaults telemetry_reads_kiana_telemetry_from_the_environment
        PASS [   0.793s] (316/899) kiana-config::config_watch emits_change_with_file_scope_keys_fingerprint
        PASS [   0.012s] (317/899) kiana-config::env_registry a_class_only_fills_absent_keys
        PASS [   0.016s] (318/899) kiana-config::env_registry alias_deprecation_warns_once
        PASS [   0.012s] (319/899) kiana-config::env_registry bounded_int_clamps_and_falls_back
        PASS [   0.015s] (320/899) kiana-config::env_registry b_class_beats_settings
        PASS [   0.013s] (321/899) kiana-config::env_registry settings_cannot_set_b_class
        PASS [   0.008s] (322/899) kiana-config::experimental returns_false_when_kiana_experimental_is_empty
        PASS [   0.014s] (323/899) kiana-config::env_registry telemetry_empty_overrides_settings
        PASS [   0.008s] (324/899) kiana-config::experimental returns_false_when_kiana_experimental_is_set_to_a_non_1_value
        PASS [   0.008s] (325/899) kiana-config::experimental returns_false_when_kiana_experimental_is_set_to_0
        PASS [   0.007s] (326/899) kiana-config::experimental returns_false_when_kiana_experimental_is_unset
        PASS [   0.008s] (327/899) kiana-config::experimental returns_true_when_kiana_experimental_is_set_to_1
        PASS [   0.008s] (328/899) kiana-config::keybindings app_keybindings_are_the_last_forty_four_entries
        PASS [   0.009s] (329/899) kiana-config::keybindings applies_the_detected_defaults_consistently
        PASS [   0.008s] (330/899) kiana-config::keybindings does_not_use_windows_keybindings_from_wt_session_alone
        PASS [   0.559s] (331/899) kiana-config::config_watch suppresses_internal_write_within_window
        PASS [   0.011s] (332/899) kiana-config::keybindings current_platform_table_matches_its_golden_variant
        PASS [   0.008s] (333/899) kiana-config::keybindings keeps_non_windows_defaults_on_other_platforms
        PASS [   0.008s] (334/899) kiana-config::keybindings keybindings_is_tui_defaults_then_overrides_then_app_keybindings
        PASS [   0.012s] (335/899) kiana-config::keybindings matches_golden_defaults_in_wsl
        PASS [   0.011s] (336/899) kiana-config::keybindings matches_golden_defaults_on_linux
        PASS [   0.013s] (337/899) kiana-config::keybindings matches_golden_defaults_on_macos
        PASS [   0.014s] (338/899) kiana-config::keybindings matches_golden_defaults_on_native_windows
        PASS [   0.009s] (339/899) kiana-config::keybindings sorting_preserves_keybindings_order_for_known_ids
        PASS [   0.011s] (340/899) kiana-config::keybindings overridden_tui_definitions_keep_their_descriptions
        PASS [   0.009s] (341/899) kiana-config::keybindings uses_windows_keybindings_in_wsl_without_relying_on_windows_terminal_detection
        PASS [   0.014s] (342/899) kiana-config::keybindings uses_windows_keybindings_on_native_windows
        PASS [   0.013s] (343/899) kiana-config::keybindings_migration coerced_prototype_key_wins_when_both_exist
        PASS [   0.014s] (344/899) kiana-config::keybindings_migration bom_prefixed_file_is_parsed
        PASS [   0.014s] (345/899) kiana-config::keybindings_migration extras_are_appended_in_js_string_order
        PASS [   0.013s] (346/899) kiana-config::keybindings_migration integer_index_keys_are_enumerated_first_in_ascending_order
        PASS [   0.013s] (347/899) kiana-config::keybindings_migration invalid_values_are_silently_dropped_and_unknown_valid_keys_kept
        PASS [   0.013s] (348/899) kiana-config::keybindings_migration keeps_the_namespaced_value_when_old_and_new_names_both_exist
        PASS [   0.014s] (349/899) kiana-config::keybindings_migration loads_old_key_names_in_memory_before_the_file_is_rewritten
        PASS [   0.011s] (350/899) kiana-config::keybindings_migration migration_does_not_touch_schema_or_unknown_keys
        PASS [   0.012s] (351/899) kiana-config::keybindings_migration manager_normalizes_integer_keys_like_a_js_object
        PASS [   0.012s] (352/899) kiana-config::keybindings_migration non_index_numeric_looking_keys_follow_insertion_order
        PASS [   0.014s] (353/899) kiana-config::keybindings_migration nonexistent_or_invalid_files_load_as_empty_bindings
        PASS [   0.011s] (354/899) kiana-config::keybindings_migration object_prototype_members_are_treated_as_legacy_names
        PASS [   0.010s] (355/899) kiana-config::keybindings_migration renames_are_detected_even_when_the_target_is_missing
        PASS [   0.011s] (356/899) kiana-config::keybindings_migration reload_rereads_the_configuration_file
        PASS [   0.013s] (357/899) kiana-config::keybindings_migration rewrites_old_key_names_to_namespaced_ids
        PASS [   0.011s] (358/899) kiana-config::keybindings_migration top_level_array_keys_enumerate_in_numeric_order
        PASS [   0.012s] (359/899) kiana-config::keybindings_migration top_level_array_is_treated_as_an_object
        PASS [   0.011s] (360/899) kiana-config::keybindings_schema accepts_schema_in_keybindings_json_without_treating_it_as_an_action
        PASS [   0.008s] (361/899) kiana-config::keybindings_schema base_keys_match_the_generated_fixture
        PASS [   0.008s] (362/899) kiana-config::keybindings_schema keybinding_value_schema_matches_the_ts_union_shape
        PASS [   0.010s] (363/899) kiana-config::keybindings_schema keybinding_value_accepts_strings_and_arrays_only
        PASS [   0.008s] (364/899) kiana-config::keybindings_schema pattern_and_description_are_verbatim
        PASS [   0.010s] (365/899) kiana-config::keybindings_schema schema_descriptions_come_from_keybindings
        PASS [   0.020s] (366/899) kiana-config::keybindings_schema matches_the_typescript_validator_on_generated_corpus
        PASS [   0.011s] (367/899) kiana-config::keybindings_schema validates_keybinding_syntax
        PASS [   0.008s] (368/899) kiana-config::keybindings_schema validates_the_documented_syntax_examples
        PASS [   1.318s] (369/899) kiana-config::auth_lock clamps_heartbeat_update_interval_to_one_second
        PASS [   0.022s] (370/899) kiana-config::keybindings_schema schema_has_ninety_two_properties_in_keybindings_order
        FAIL [   0.017s] (371/899) kiana-config::model_catalog_protocol negotiates_the_catalog_for_its_version_and_reaches_the_openrouter_api
  stdout ───

    running 1 test
    test negotiates_the_catalog_for_its_version_and_reaches_the_openrouter_api ... FAILED

    failures:

    failures:
        negotiates_the_catalog_for_its_version_and_reaches_the_openrouter_api

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

  stderr ───

    thread 'negotiates_the_catalog_for_its_version_and_reaches_the_openrouter_api' (8308) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.024s] (372/899) kiana-config::keybindings_schema whole_schema_matches_the_typescript_golden
        PASS [   1.511s] (373/899) kiana-config::auth_storage surfaces_a_compromised_file_storage_lock
        PASS [   0.434s] (374/899) kiana-config::model_catalog_refresh non_empty_models_path_selects_the_file_store
        PASS [   0.473s] (375/899) kiana-config::model_catalog_refresh empty_models_path_selects_the_in_memory_store
        PASS [   0.028s] (376/899) kiana-config::model_config accepts_integers_beyond_u64_range
        PASS [   0.029s] (377/899) kiana-config::model_config accepts_unvalidated_unknown_map_values
        PASS [   0.016s] (378/899) kiana-config::model_config block_comments_are_not_jsonc
        PASS [   0.064s] (379/899) kiana-config::model_config accepts_valid_configs_and_preserves_provider_order
        PASS [   0.020s] (380/899) kiana-config::model_config directory_read_reports_eisdir
        PASS [   0.011s] (381/899) kiana-config::model_config format_validation_path_handles_root_and_required
        PASS [   0.022s] (382/899) kiana-config::model_config jsonc_bom_and_trailing_commas
        PASS [   0.009s] (383/899) kiana-config::model_config missing_file_is_an_empty_config
        PASS [   0.562s] (384/899) kiana-config::model_catalog_refresh refresh_with_a_pre_aborted_signal_reports_aborted
        PASS [   0.021s] (385/899) kiana-config::model_config preserves_compat_and_unknown_fields
        PASS [   0.027s] (386/899) kiana-config::model_config provider_order_follows_json_insertion_order
        PASS [   0.030s] (387/899) kiana-config::model_config rejects_malformed_known_compat_fields
        PASS [   0.626s] (388/899) kiana-config::model_catalog_refresh an_abandoned_refresh_reports_aborted_and_observes_cancellation
        PASS [   0.013s] (389/899) kiana-config::model_config reports_node_errno_messages
        PASS [   0.651s] (390/899) kiana-config::model_catalog_refresh a_later_refresh_starts_after_an_abandoned_one
        PASS [   0.021s] (391/899) kiana-config::model_config schema_exports_are_validation_shaped
        PASS [   0.368s] (392/899) kiana-config::model_catalog_refresh registration_outside_a_tokio_runtime_still_reloads_models_json
        PASS [   1.605s] (393/899) kiana-config::config_watch external_change_after_suppressed_event_emits
        PASS [   0.018s] (394/899) kiana-config::model_config strip_json_comments_is_shared_with_foundation
        PASS [   0.056s] (395/899) kiana-config::model_config rejects_non_positive_model_token_limits
        PASS [   0.025s] (396/899) kiana-config::model_config validates_dollar_schema_at_runtime
        PASS [   1.321s] (397/899) kiana-config::config_watch symlinked_global_settings_matches_internal_mark
        PASS [   2.025s] (398/899) kiana-config::auth_lock heartbeat_retries_transient_errors_until_the_stale_threshold
        PASS [   0.175s] (399/899) kiana-config::model_config matches_typebox_error_messages_and_ordering
        PASS [   0.407s] (400/899) kiana-config::model_registry anthropic_model_override_replaces_allowed_fallback_metadata
        PASS [   0.383s] (401/899) kiana-config::model_registry api_key_interpolates_braced_env_references_inside_literals
        PASS [   0.414s] (402/899) kiana-config::model_registry api_key_command_can_use_shell_features_like_pipes
        PASS [   0.443s] (403/899) kiana-config::model_registry api_key_as_literal_value_is_used_directly_when_not_an_env_var
        PASS [   0.416s] (404/899) kiana-config::model_registry api_key_with_bang_prefix_handles_multiline_output
        PASS [   0.445s] (405/899) kiana-config::model_registry api_key_with_bang_prefix_executes_command_and_uses_stdout
        PASS [   0.470s] (406/899) kiana-config::model_registry api_key_command_is_executed_on_every_provider_lookup
        PASS [   0.442s] (407/899) kiana-config::model_registry api_key_with_bang_prefix_returns_none_on_command_failure
        PASS [   2.246s] (408/899) kiana-config::config_watch deletion_after_grace_emits_removal_change
        PASS [   0.639s] (409/899) kiana-config::model_registry api_key_commands_are_re_executed_across_registry_instances
        PASS [   0.407s] (410/899) kiana-config::model_registry api_key_with_bang_prefix_returns_none_on_nonexistent_command
        PASS [   0.427s] (411/899) kiana-config::model_registry api_key_with_bang_prefix_returns_none_on_empty_output
        PASS [   0.447s] (412/899) kiana-config::model_registry api_key_with_bang_prefix_trims_whitespace_from_command_output
        PASS [   0.397s] (413/899) kiana-config::model_registry api_key_with_dollar_bang_escapes_a_literal_bang_and_still_interpolates
        PASS [   0.437s] (414/899) kiana-config::model_registry api_key_with_braced_env_syntax_resolves_to_env_value
        PASS [   0.425s] (415/899) kiana-config::model_registry api_key_with_dollar_prefix_resolves_to_env_value
        PASS [   2.514s] (416/899) kiana-config::config_watch deletion_within_grace_is_coalesced_with_recreate
        PASS [   0.462s] (417/899) kiana-config::model_registry api_key_with_double_dollar_prefix_escapes_a_leading_dollar
        PASS [   0.434s] (418/899) kiana-config::model_registry base_url_only_override_does_not_affect_other_providers
        PASS [   0.580s] (419/899) kiana-config::model_registry base_url_only_override_keeps_builtin_provider_models_after_refresh
        PASS [   0.452s] (420/899) kiana-config::model_registry base_url_override_changes_url_on_all_builtin_models
        PASS [   0.475s] (421/899) kiana-config::model_registry base_url_override_keeps_all_builtin_models
        PASS [   0.658s] (422/899) kiana-config::model_registry base_url_only_override_keeps_custom_provider_models_after_refresh
        PASS [   0.451s] (423/899) kiana-config::model_registry base_url_override_resolves_headers_at_request_time
        PASS [   0.425s] (424/899) kiana-config::model_registry compat_schema_accepts_anthropic_eager_tool_input_streaming_flag
        PASS [   0.408s] (425/899) kiana-config::model_registry compat_schema_accepts_long_cache_retention_flag
        PASS [   0.480s] (426/899) kiana-config::model_registry can_mix_base_url_override_and_models_merge
        PASS [   0.506s] (427/899) kiana-config::model_registry compat_schema_accepts_chat_template_thinking_configuration
        PASS [   0.655s] (428/899) kiana-config::model_registry builtin_provider_custom_models_inherit_api_and_base_url
        PASS [   0.595s] (429/899) kiana-config::model_registry custom_model_and_model_override_carry_prompt_cache_lifetimes
        PASS [   0.487s] (430/899) kiana-config::model_registry custom_model_with_same_id_replaces_builtin_model_by_id
        PASS [   0.397s] (431/899) kiana-config::model_registry custom_provider_with_same_name_as_builtin_merges_with_builtin_models
        PASS [   0.467s] (432/899) kiana-config::model_registry empty_allowed_fallback_model_override_disables_server_side_fallback
        PASS [   0.479s] (433/899) kiana-config::model_registry different_api_key_commands_resolve_independently
        PASS [   0.488s] (434/899) kiana-config::model_registry custom_provider_with_same_name_does_not_affect_other_builtin_providers
        PASS [   0.452s] (435/899) kiana-config::model_registry environment_variables_are_not_cached
        PASS [   0.550s] (436/899) kiana-config::model_registry custom_models_and_model_overrides_carry_sampling_params
        PASS [   0.494s] (437/899) kiana-config::model_registry failed_api_key_commands_are_retried
        PASS [   0.503s] (438/899) kiana-config::model_registry failed_register_provider_does_not_persist_invalid_stream_simple_config
        PASS [   0.446s] (439/899) kiana-config::model_registry get_api_key_and_headers_omits_an_empty_auth_base_url
        PASS [   0.518s] (440/899) kiana-config::model_registry failed_register_provider_does_not_remove_existing_provider_models
        PASS [   0.422s] (441/899) kiana-config::model_registry get_api_key_and_headers_resolves_auth_header_on_every_request
        PASS [   0.433s] (442/899) kiana-config::model_registry get_api_key_and_headers_preserves_the_legacy_missing_key_auth_header_error
        PASS [   0.448s] (443/899) kiana-config::model_registry get_api_key_and_headers_resolves_configured_auth_exactly_once
        PASS [   0.473s] (444/899) kiana-config::model_registry get_api_key_and_headers_returns_an_error_for_failed_auth_header_resolution
        PASS [   0.480s] (445/899) kiana-config::model_registry get_available_does_not_execute_command_backed_api_key_resolution
        PASS [   0.476s] (446/899) kiana-config::model_registry get_provider_display_name_resolves_registered_oauth_builtin_and_fallback_names
        PASS [   0.509s] (447/899) kiana-config::model_registry get_available_filters_github_copilot_oauth_models_to_account_picker_availability
        PASS [   0.440s] (448/899) kiana-config::model_registry headers_only_override_resolves_at_request_time
        PASS [   0.478s] (449/899) kiana-config::model_registry missing_explicit_env_api_key_keeps_provider_unavailable
        PASS [   0.462s] (450/899) kiana-config::model_registry model_level_base_url_overrides_provider_level_base_url
        PASS [   0.668s] (451/899) kiana-config::model_registry headers_only_override_keeps_custom_provider_models_after_refresh
        PASS [   0.488s] (452/899) kiana-config::model_registry model_level_compat_overrides_provider_level_compat
        PASS [   0.594s] (453/899) kiana-config::model_registry model_override_applies_to_a_single_builtin_model
        PASS [   0.424s] (454/899) kiana-config::model_registry model_override_deep_merges_image_resize_limits
        PASS [   0.491s] (455/899) kiana-config::model_registry model_override_deep_merges_compat_settings
        PASS [   0.542s] (456/899) kiana-config::model_registry model_override_can_add_headers_at_request_time
        PASS [   0.557s] (457/899) kiana-config::model_registry model_override_combined_with_base_url_override
        PASS [   0.588s] (458/899) kiana-config::model_registry model_override_can_change_cost_fields_partially
        PASS [   0.559s] (459/899) kiana-config::model_registry model_override_for_nonexistent_model_id_is_ignored
        PASS [   0.469s] (460/899) kiana-config::model_registry model_overrides_apply_to_dynamically_registered_provider_models
        PASS [   0.540s] (461/899) kiana-config::model_registry model_override_with_compat_open_router_routing
        PASS [   0.436s] (462/899) kiana-config::model_registry model_schema_accepts_thinking_level_map_and_compat_fields
        PASS [   0.578s] (463/899) kiana-config::model_registry model_overrides_still_apply_when_provider_also_defines_models
        PASS [   0.442s] (464/899) kiana-config::model_registry non_builtin_provider_custom_models_still_require_base_url
        PASS [   0.523s] (465/899) kiana-config::model_registry multiple_model_overrides_on_same_provider
        PASS [   0.468s] (466/899) kiana-config::model_registry plain_api_key_is_used_directly_even_when_it_matches_an_env_var
        PASS [   0.407s] (467/899) kiana-config::model_registry provider_auth_status_reports_api_key_environment_variables
        PASS [   0.606s] (468/899) kiana-config::model_registry models_only_custom_provider_registration_survives_refresh
        PASS [   0.608s] (469/899) kiana-config::model_registry models_only_override_replaces_builtin_provider_models_after_refresh
        PASS [   0.436s] (470/899) kiana-config::model_registry provider_auth_status_reports_command_api_key_values_without_executing_them
        PASS [   0.484s] (471/899) kiana-config::model_registry provider_auth_status_reports_interpolated_api_key_environment_variables
        PASS [   4.321s] (472/899) kiana-config::env_registry every_kiana_env_literal_is_registered
        PASS [   0.463s] (473/899) kiana-config::model_registry provider_auth_status_reports_non_env_api_key_values_as_a_config_key
        PASS [   0.742s] (474/899) kiana-config::model_registry models_plus_base_url_override_replaces_builtin_provider_models_after_refresh
        PASS [   0.455s] (475/899) kiana-config::model_registry provider_level_base_url_applies_to_both_builtin_and_custom_models
        PASS [   0.427s] (476/899) kiana-config::model_registry provider_level_compat_applies_to_custom_models
        PASS [   0.538s] (477/899) kiana-config::model_registry provider_level_compat_applies_to_builtin_models
        PASS [   0.484s] (478/899) kiana-config::model_registry register_provider_treats_an_empty_api_key_as_missing_for_the_provisional_auth_type
        PASS [   0.551s] (479/899) kiana-config::model_registry refresh_reloads_merged_custom_models_from_disk
        PASS [   0.476s] (480/899) kiana-config::model_registry register_provider_treats_uppercase_api_key_and_headers_as_literals
        PASS [   0.595s] (481/899) kiana-config::model_registry refresh_picks_up_base_url_override_changes
        PASS [   0.454s] (482/899) kiana-config::model_registry registering_a_native_provider_with_an_empty_id_fails
        PASS [   5.532s] (483/899) kiana-config::config_watch heartbeat_is_fresh_while_idle
        PASS [   0.440s] (484/899) kiana-config::model_registry registering_by_name_without_a_config_matches_the_typescript_error
        PASS [   0.017s] (485/899) kiana-config::model_resolver all_valid_thinking_levels_work_in_the_custom_model_fallback_path
        PASS [   0.019s] (486/899) kiana-config::model_resolver cli_cases_match_the_reference_implementation
        PASS [   0.015s] (487/899) kiana-config::model_resolver default_model_per_provider_is_verbatim_and_ordered
        PASS [   0.434s] (488/899) kiana-config::model_registry reports_every_provider_composition_error
        PASS [   0.019s] (489/899) kiana-config::model_resolver find_exact_model_reference_match_ignores_suffixes_and_fuzzy
        PASS [   0.016s] (490/899) kiana-config::model_resolver find_initial_model_prefers_scoped_models_unless_continuing
        PASS [   0.012s] (491/899) kiana-config::model_resolver initial_model_cases_match_the_reference_implementation
        PASS [   6.069s] (492/899) kiana-config models::resolver::minimatch_10::tests::golden_cases_match_minimatch
        PASS [   0.015s] (493/899) kiana-config::model_resolver resolve_cli_model_treats_empty_strings_as_absent
        PASS [   0.020s] (494/899) kiana-config::model_resolver reference_cases_match_the_reference_implementation
        PASS [   0.017s] (495/899) kiana-config::model_resolver resolve_cli_model_without_a_model_returns_nothing
        PASS [   0.009s] (496/899) kiana-config::model_resolver restore_model_from_session_falls_back_to_the_current_model
        PASS [   0.703s] (497/899) kiana-config::model_registry refresh_picks_up_model_override_changes
        PASS [   0.014s] (498/899) kiana-config::model_resolver resolve_model_scope_with_diagnostics_reads_available_models
        PASS [   0.010s] (499/899) kiana-config::model_resolver restore_model_from_session_returns_the_configured_model
        PASS [   0.011s] (500/899) kiana-config::model_resolver restore_model_from_session_reports_a_missing_model_and_falls_back
        PASS [   0.009s] (501/899) kiana-config::model_resolver restore_model_from_session_without_any_model_returns_nothing
        PASS [   0.015s] (502/899) kiana-config::model_resolver scope_cases_match_the_reference_implementation
        PASS [   0.016s] (503/899) kiana-config::model_resolver scope_glob_escapes_dot_rules_and_numeric_braces_match_the_reference
        PASS [   0.044s] (504/899) kiana-config::model_resolver resolve_model_scope_preserves_cli_warning_output
        PASS [   5.563s] (505/899) kiana-config::config_watch recreates_watch_after_directory_returns
        PASS [   0.066s] (506/899) kiana-config::model_resolver unicode_and_minimatch_scope_cases_match_the_reference_implementation
        PASS [   0.648s] (507/899) kiana-config::model_registry removing_custom_models_keeps_builtin_provider_models
        PASS [   0.691s] (508/899) kiana-config::model_registry removing_model_override_restores_builtin_values
        PASS [   0.267s] (509/899) kiana-config::model_resolver built_in_chat_providers_have_defaults_in_their_generated_catalogs
        PASS [   0.441s] (510/899) kiana-config::model_registry stored_credentials_bypass_lower_priority_configured_auth_commands
        PASS [   0.542s] (511/899) kiana-config::model_registry stored_api_key_env_propagates_to_request_auth_and_resolves_headers
        PASS [   0.487s] (512/899) kiana-config::model_registry stream_simple_overlays_do_not_mutate_the_global_compat_api_registry
        PASS [   0.427s] (513/899) kiana-config::model_registry unconfigured_compatibility_auth_includes_static_model_headers
        PASS [   0.456s] (514/899) kiana-config::model_registry unregister_provider_removes_the_runtime_oauth_overlay
        PASS [   0.571s] (515/899) kiana-config::model_registry supports_finish_reason_can_be_configured_at_provider_and_model_levels
        PASS [   0.478s] (516/899) kiana-config::model_runtime_auth_options attaches_the_providers_active_auth_status_to_every_method_option
        PASS [   0.501s] (517/899) kiana-config::model_runtime_auth_options accepts_a_kiana_ai_credential_store
        PASS [   0.518s] (518/899) kiana-config::model_runtime_auth_options adds_open_code_session_headers_for_custom_open_code_providers
        PASS [   0.358s] (519/899) kiana-config::model_runtime_auth_options empty_provider_id_takes_the_full_availability_refresh_path
        PASS [   0.512s] (520/899) kiana-config::model_runtime_auth_options distinguishes_subscription_oauth_from_generic_oauth_sign_in
        PASS [   0.555s] (521/899) kiana-config::model_runtime_auth_options constructs_an_api_key_method_for_an_extension_api_key_provider
        PASS [   0.584s] (522/899) kiana-config::model_runtime_auth_options does_not_cancel_an_extension_oauth_refresh_with_the_request
        PASS [   0.532s] (523/899) kiana-config::model_runtime_auth_options does_not_fabricate_an_api_key_method_for_an_extension_oauth_only_provider
        PASS [   0.493s] (524/899) kiana-config::model_runtime_auth_options lets_an_explicit_authorization_header_override_auth_header_case_insensitively
        PASS [   0.448s] (525/899) kiana-config::model_runtime_auth_options projects_provider_owned_methods_names_and_status
        PASS [   0.483s] (526/899) kiana-config::model_runtime_auth_options lets_configured_open_code_headers_override_the_session_header
        PASS [   0.511s] (527/899) kiana-config::model_runtime_auth_options resolves_configured_auth_from_request_scoped_environment_overrides
        PASS [   0.516s] (528/899) kiana-config::model_runtime_auth_options scopes_provider_availability_reads_and_records_refresh_failures
        PASS [   0.528s] (529/899) kiana-config::model_runtime_auth_options transforms_fully_assembled_headers_once_without_forwarding_the_transform
        PASS [   0.560s] (530/899) kiana-config::model_runtime_classifiers applies_provider_compat_from_models_json_to_classifier_models
        PASS [   0.518s] (531/899) kiana-config::model_runtime_classifiers lists_jev_separately_and_classifies_with_runtime_resolved_auth
        PASS [   0.533s] (532/899) kiana-config::model_runtime_cloudflare_compat materializes_the_cloudflare_endpoint_through_model_runtime_streaming
        PASS [   0.560s] (533/899) kiana-config::model_runtime_cloudflare_compat materializes_the_cloudflare_endpoint_after_extension_style_auth_resolution
        PASS [   0.646s] (534/899) kiana-config::model_runtime_classifiers keeps_open_routers_image_form_when_models_json_routes_open_router_through_a_proxy
        PASS [   0.575s] (535/899) kiana-config::model_runtime_credential_sync models_trait_login_preserves_the_synchronization_cause
        PASS [   0.744s] (536/899) kiana-config::model_runtime_credential_sync allows_different_providers_to_run_credential_flows_concurrently
        PASS [   0.775s] (537/899) kiana-config::model_runtime_credential_sync completes_a_login_after_the_callers_future_is_dropped
        PASS [   0.731s] (538/899) kiana-config::model_runtime_credential_sync does_not_run_network_refresh_inside_the_credential_operation_chain
        PASS [   0.710s] (539/899) kiana-config::model_runtime_credential_sync orders_same_provider_credential_operations_through_local_synchronization
        PASS [   0.655s] (540/899) kiana-config::model_runtime_credential_sync reports_a_typed_error_when_cancellation_interrupts_post_commit_synchronization
        PASS [   0.738s] (541/899) kiana-config::model_runtime_credential_sync publishes_locally_consistent_availability_before_login_and_logout_resolve
        PASS [   0.423s] (542/899) kiana-config::model_runtime_images does_not_add_image_generation_or_classification_to_composed_chat_only_providers
        PASS [   0.824s] (543/899) kiana-config::model_runtime_credential_sync queued_credential_operations_complete_after_the_callers_future_is_dropped
        PASS [   0.681s] (544/899) kiana-config::model_runtime_credential_sync reports_cancellation_that_occurs_during_provider_scoped_availability
        PASS [   0.649s] (545/899) kiana-config::model_runtime_credential_sync reports_committed_credentials_when_local_synchronization_fails
        PASS [   1.010s] (546/899) kiana-config::model_runtime_credential_sync does_not_wait_for_unrelated_provider_availability_during_local_synchronization
        PASS [   0.999s] (547/899) kiana-config::model_runtime_credential_sync keeps_provider_scoped_refreshes_from_superseding_unrelated_providers
        PASS [   0.611s] (548/899) kiana-config::model_runtime_credential_sync waits_for_a_committed_credential_mutation_to_settle_before_reporting_cancellation
        PASS [   0.701s] (549/899) kiana-config::model_runtime_credential_sync suppresses_provider_availability_errors_when_the_caller_aborts
        PASS [   0.013s] (550/899) kiana-config::models_store coalesces_file_reloads_across_concurrent_readers_and_interleaved_storage_instances
        PASS [   0.012s] (551/899) kiana-config::models_store in_memory_store_round_trips_and_aborts
        PASS [   0.554s] (552/899) kiana-config::model_runtime_images extension_model_lists_replace_undeclared_models_of_every_operation
        PASS [   0.022s] (553/899) kiana-config::models_store persists_provider_catalogs_without_replacing_unrelated_providers
        PASS [   0.015s] (554/899) kiana-config::models_store preserves_the_mode_of_an_existing_models_file
        PASS [   0.058s] (555/899) kiana-config::models_store keeps_a_coalesced_reload_alive_while_another_reader_is_still_waiting
        PASS [   0.017s] (556/899) kiana-config::models_store reads_entries_with_unrepresentable_fields_without_erroring
        PASS [   0.498s] (557/899) kiana-config::model_runtime_images lists_builtin_open_router_image_models_separately_from_chat_models
        PASS [   0.573s] (558/899) kiana-config::model_runtime_images generates_images_through_a_native_provider_with_runtime_resolved_auth
        PASS [   0.021s] (559/899) kiana-config::models_store tolerates_non_object_top_level_model_documents
        PASS [   0.189s] (560/899) kiana-config::models_store cancels_a_catalog_write_waiting_for_a_held_file_lock_without_writing_later
        PASS [   0.017s] (561/899) kiana-config::models_store write_preserves_explicit_nulls_until_the_field_is_set
        PASS [   0.019s] (562/899) kiana-config::models_store write_preserves_the_stored_entry_key_order
        PASS [   0.011s] (563/899) kiana-config::profiles extends_chain_child_wins
        PASS [   0.017s] (564/899) kiana-config::profiles deprecated_keys_inside_profile_warn
        PASS [   0.020s] (565/899) kiana-config::profiles cli_profile_beats_env_profile
        PASS [   0.010s] (566/899) kiana-config::profiles extends_cycle_is_error
        PASS [   0.011s] (567/899) kiana-config::profiles extends_depth_over_eight_is_error
        PASS [   0.011s] (568/899) kiana-config::profiles forbidden_keys_are_ignored_with_diagnostic
        PASS [   0.013s] (569/899) kiana-config::profiles extends_missing_parent_is_error
        PASS [   0.015s] (570/899) kiana-config::profiles managed_policy_wins_over_profile_and_cli
        PASS [   0.022s] (571/899) kiana-config::profiles inherited_default_tools_respect_an_explicit_empty_base
        PASS [   0.015s] (572/899) kiana-config::profiles multi_parent_later_wins
        PASS [   0.017s] (573/899) kiana-config::profiles project_profile_hidden_when_untrusted
        PASS [   0.014s] (574/899) kiana-config::profiles raw_catalog_uses_highest_whole_definition
        PASS [   0.022s] (575/899) kiana-config::profiles profile_layer_sits_between_local_and_cli
        PASS [   0.018s] (576/899) kiana-config::profiles unknown_env_profile_warns_once
        PASS [   0.019s] (577/899) kiana-config::project_trust ask_without_ui_returns_false
        PASS [   0.016s] (578/899) kiana-config::project_trust default_project_trust_setting_is_applied
        PASS [   0.012s] (579/899) kiana-config::project_trust formats_the_project_trust_prompt_verbatim
        PASS [   0.019s] (580/899) kiana-config::project_trust extension_event_outcome_is_applied
        PASS [   0.012s] (581/899) kiana-config::project_trust returns_true_without_trust_requiring_resources
        PASS [   0.013s] (582/899) kiana-config::project_trust save_project_trust_prompt_result_only_writes_non_empty_updates
        PASS [   0.016s] (583/899) kiana-config::project_trust stored_decision_wins_over_defaults
        PASS [   0.018s] (584/899) kiana-config::project_trust no_resources_short_circuits_without_reading_trust_store
        PASS [   0.016s] (585/899) kiana-config::project_trust trust_override_wins_over_everything
        PASS [   0.016s] (586/899) kiana-config::project_trust ui_selection_saves_updates
        PASS [   0.641s] (587/899) kiana-config::model_runtime_images keeps_image_generation_on_a_builtin_provider_composed_with_models_json_overrides
        PASS [   0.032s] (588/899) kiana-config::provider_composer api_key_auth_is_fabricated_even_without_any_key
        PASS [   0.037s] (589/899) kiana-config::provider_composer adapts_extension_oauth_callbacks_and_auth
        PASS [   0.038s] (590/899) kiana-config::provider_composer api_key_login_prompts_with_the_verbatim_message
        PASS [   0.037s] (591/899) kiana-config::provider_composer auth_header_requires_a_resolved_api_key
        PASS [   0.038s] (592/899) kiana-config::provider_composer builds_custom_models_with_defaults
        PASS [   0.036s] (593/899) kiana-config::provider_composer classifier_compat_is_a_shallow_merge
        PASS [   0.036s] (594/899) kiana-config::provider_composer compatibility_request_config_includes_model_static_headers
        PASS [   0.043s] (595/899) kiana-config::provider_composer command_api_key_failure_and_cache
        PASS [   0.037s] (596/899) kiana-config::provider_composer configured_headers_are_resolved_and_auth_header_is_added
        PASS [   0.042s] (597/899) kiana-config::provider_composer configured_model_headers_merge_overrides_and_extension_headers
        PASS [   0.049s] (598/899) kiana-config::provider_composer configured_request_auth_status_sources
        PASS [   0.035s] (599/899) kiana-config::provider_composer environment_api_key_interpolation
        PASS [   0.042s] (600/899) kiana-config::provider_composer custom_model_replaces_a_builtin_chat_model_in_place
        PASS [   0.031s] (601/899) kiana-config::provider_composer extension_classifier_keeps_its_context_window
        PASS [   0.654s] (602/899) kiana-config::model_runtime_images re_registering_with_explicit_empty_operation_maps_clears_implementations
        PASS [   0.036s] (603/899) kiana-config::provider_composer extension_base_url_hard_overrides_without_models
        PASS [   0.034s] (604/899) kiana-config::provider_composer extension_model_errors_are_verbatim
        PASS [   0.556s] (605/899) kiana-config::model_runtime_images rejects_image_models_at_every_chat_entry_point_before_provider_dispatch
        PASS [   0.034s] (606/899) kiana-config::provider_composer extension_model_list_is_authoritative
        PASS [   0.033s] (607/899) kiana-config::provider_composer extension_stream_simple_dispatches_for_its_api
        PASS [   0.031s] (608/899) kiana-config::provider_composer literal_api_key_resolves_and_checks
        PASS [   0.033s] (609/899) kiana-config::provider_composer inherited_auth_is_delegated_and_renamed
        PASS [   0.038s] (610/899) kiana-config::provider_composer header_resolution_errors_name_the_provider_and_header
        PASS [   0.034s] (611/899) kiana-config::provider_composer missing_image_and_classifier_implementations_are_not_aborted
        PASS [   0.443s] (612/899) kiana-config::model_runtime_modify_models_compat preserves_native_deferred_methods_through_provider_overlays
        PASS [   0.591s] (613/899) kiana-config::model_runtime_images registers_extension_image_and_classifier_models_with_their_implementations
        PASS [   0.038s] (614/899) kiana-config::provider_composer model_overrides_apply_last_and_only_to_chat_models
        PASS [   0.036s] (615/899) kiana-config::provider_composer models_json_overrides_builtin_models
        PASS [   0.035s] (616/899) kiana-config::provider_composer multiple_missing_environment_variables_use_the_plural_message
        PASS [   0.031s] (617/899) kiana-config::provider_composer no_overlay_without_a_base_still_composes
        PASS [   0.031s] (618/899) kiana-config::provider_composer oauth_modify_models_runs_after_extension_models
        PASS [   0.033s] (619/899) kiana-config::provider_composer no_overlay_returns_the_base_provider_unchanged
        PASS [   0.019s] (620/899) kiana-config::provider_composer stream_simple_requires_api
        PASS [   0.035s] (621/899) kiana-config::provider_composer radius_oauth_keeps_the_base_url
        PASS [   0.041s] (622/899) kiana-config::provider_composer oauth_only_providers_have_no_api_key_auth
        PASS [   0.035s] (623/899) kiana-config::provider_composer remote_sparse_json_survives_provider_and_model_overrides
        FAIL [   0.018s] (624/899) kiana-config::radius does_not_fetch_or_make_radius_models_available_without_configured_auth
  stdout ───

    running 1 test
    test does_not_fetch_or_make_radius_models_available_without_configured_auth ... FAILED

    failures:

    failures:
        does_not_fetch_or_make_radius_models_available_without_configured_auth

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 5 filtered out; finished in 0.00s

  stderr ───

    thread 'does_not_fetch_or_make_radius_models_available_without_configured_auth' (9206) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.024s] (625/899) kiana-config::radius does_not_refresh_catalogs_over_the_network_by_default
  stdout ───

    running 1 test
    test does_not_refresh_catalogs_over_the_network_by_default ... FAILED

    failures:

    failures:
        does_not_refresh_catalogs_over_the_network_by_default

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 5 filtered out; finished in 0.01s

  stderr ───

    thread 'does_not_refresh_catalogs_over_the_network_by_default' (9208) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.038s] (626/899) kiana-config::provider_composer stored_credential_is_used_when_there_is_no_inherited_auth
        FAIL [   0.018s] (627/899) kiana-config::radius fetches_and_stores_the_catalog_for_configured_radius_auth
  stdout ───

    running 1 test
    test fetches_and_stores_the_catalog_for_configured_radius_auth ... FAILED

    failures:

    failures:
        fetches_and_stores_the_catalog_for_configured_radius_auth

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 5 filtered out; finished in 0.00s

  stderr ───

    thread 'fetches_and_stores_the_catalog_for_configured_radius_auth' (9211) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.048s] (628/899) kiana-config::provider_composer reports_verbatim_configuration_errors
        PASS [   0.040s] (629/899) kiana-config::provider_composer superseded_refresh_does_not_validate_refreshed_models
        PASS [   0.019s] (630/899) kiana-config::regression_3616_settings_inmemory_reload preserves_initial_settings_after_an_unrelated_setter_flush_and_reload
        PASS [   0.042s] (631/899) kiana-config::provider_composer unknown_api_reports_the_verbatim_error
        PASS [   0.018s] (632/899) kiana-config::regression_3616_settings_inmemory_reload preserves_initial_settings_after_direct_reload
        FAIL [   0.024s] (633/899) kiana-config::radius supports_custom_radius_gateways_from_models_json
  stdout ───

    running 1 test
    test supports_custom_radius_gateways_from_models_json ... FAILED

    failures:

    failures:
        supports_custom_radius_gateways_from_models_json

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 5 filtered out; finished in 0.00s

  stderr ───

    thread 'supports_custom_radius_gateways_from_models_json' (9221) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.015s] (634/899) kiana-config::regression_7572_provider_retry_settings_merge preserves_global_provider_settings_not_overridden_by_the_project
        FAIL [   0.012s] (635/899) kiana-config::remote_catalog_provider applies_catalog_with_utc_and_colon_offset_last_modified
  stdout ───

    running 1 test
    test applies_catalog_with_utc_and_colon_offset_last_modified ... FAILED

    failures:

    failures:
        applies_catalog_with_utc_and_colon_offset_last_modified

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

  stderr ───

    thread 'applies_catalog_with_utc_and_colon_offset_last_modified' (9235) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.559s] (636/899) kiana-config::model_runtime_modify_models_compat applies_models_json_overrides_above_native_providers
        FAIL [   0.013s] (637/899) kiana-config::remote_catalog_provider drops_a_stale_etag_when_the_overlay_becomes_unavailable
  stdout ───

    running 1 test
    test drops_a_stale_etag_when_the_overlay_becomes_unavailable ... FAILED

    failures:

    failures:
        drops_a_stale_etag_when_the_overlay_becomes_unavailable

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

  stderr ───

    thread 'drops_a_stale_etag_when_the_overlay_becomes_unavailable' (9239) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.013s] (638/899) kiana-config::remote_catalog_provider constants_match_the_typescript_source
        FAIL [   0.013s] (639/899) kiana-config::remote_catalog_provider applies_catalog_with_zoneless_last_modified_as_local_time
  stdout ───

    running 1 test
    test applies_catalog_with_zoneless_last_modified_as_local_time ... FAILED

    failures:

    failures:
        applies_catalog_with_zoneless_last_modified_as_local_time

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

  stderr ───

    thread 'applies_catalog_with_zoneless_last_modified_as_local_time' (9241) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.018s] (640/899) kiana-config::remote_catalog_provider applies_catalog_with_us_slash_date_last_modified
  stdout ───

    running 1 test
    test applies_catalog_with_us_slash_date_last_modified ... FAILED

    failures:

    failures:
        applies_catalog_with_us_slash_date_last_modified

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

  stderr ───

    thread 'applies_catalog_with_us_slash_date_last_modified' (9238) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.017s] (641/899) kiana-config::remote_catalog_provider empty_etag_is_not_forwarded
  stdout ───

    running 1 test
    test empty_etag_is_not_forwarded ... FAILED

    failures:

    failures:
        empty_etag_is_not_forwarded

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

  stderr ───

    thread 'empty_etag_is_not_forwarded' (9242) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.014s] (642/899) kiana-config::remote_catalog_provider keeps_partial_catalog_entries_in_the_overlay_and_store
  stdout ───

    running 1 test
    test keeps_partial_catalog_entries_in_the_overlay_and_store ... FAILED

    failures:

    failures:
        keeps_partial_catalog_entries_in_the_overlay_and_store

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

  stderr ───

    thread 'keeps_partial_catalog_entries_in_the_overlay_and_store' (9247) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.015s] (643/899) kiana-config::remote_catalog_provider keeps_the_etag_and_overlay_after_a_transient_failure
  stdout ───

    running 1 test
    test keeps_the_etag_and_overlay_after_a_transient_failure ... FAILED

    failures:

    failures:
        keeps_the_etag_and_overlay_after_a_transient_failure

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

  stderr ───

    thread 'keeps_the_etag_and_overlay_after_a_transient_failure' (9249) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.033s] (644/899) kiana-config::regression_8337_utf8_bom_parsing loads_settings_with_a_leading_bom_and_writes_without_bom
        FAIL [   0.012s] (645/899) kiana-config::remote_catalog_provider overlays_image_and_classifier_models_and_drops_unknown_types
  stdout ───

    running 1 test
    test overlays_image_and_classifier_models_and_drops_unknown_types ... FAILED

    failures:

    failures:
        overlays_image_and_classifier_models_and_drops_unknown_types

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

  stderr ───

    thread 'overlays_image_and_classifier_models_and_drops_unknown_types' (9252) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.013s] (646/899) kiana-config::remote_catalog_provider merge_models_keeps_the_first_position
        FAIL [   0.013s] (647/899) kiana-config::remote_catalog_provider keeps_the_saved_list_and_saves_nothing_when_personalization_fails
  stdout ───

    running 1 test
    test keeps_the_saved_list_and_saves_nothing_when_personalization_fails ... FAILED

    failures:

    failures:
        keeps_the_saved_list_and_saves_nothing_when_personalization_fails

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

  stderr ───

    thread 'keeps_the_saved_list_and_saves_nothing_when_personalization_fails' (9254) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.015s] (648/899) kiana-config::remote_catalog_provider newer_request_bypasses_a_stalled_older_request_without_stale_publication
  stdout ───

    running 1 test
    test newer_request_bypasses_a_stalled_older_request_without_stale_publication ... FAILED

    failures:

    failures:
        newer_request_bypasses_a_stalled_older_request_without_stale_publication

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

  stderr ───

    thread 'newer_request_bypasses_a_stalled_older_request_without_stale_publication' (9256) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.014s] (649/899) kiana-config::remote_catalog_provider parse_catalog_keeps_partial_entries_and_explicit_chat_type
        PASS [   0.013s] (650/899) kiana-config::remote_catalog_provider parse_catalog_rejects_non_collection_values_with_the_verbatim_error
        FAIL [   0.013s] (651/899) kiana-config::remote_catalog_provider parses_keyed_catalogs_sends_version_headers_and_observes_the_ttl
  stdout ───

    running 1 test
    test parses_keyed_catalogs_sends_version_headers_and_observes_the_ttl ... FAILED

    failures:

    failures:
        parses_keyed_catalogs_sends_version_headers_and_observes_the_ttl

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

  stderr ───

    thread 'parses_keyed_catalogs_sends_version_headers_and_observes_the_ttl' (9265) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.014s] (652/899) kiana-config::remote_catalog_provider parses_date_only_and_zoneless_last_modified
  stdout ───

    running 1 test
    test parses_date_only_and_zoneless_last_modified ... FAILED

    failures:

    failures:
        parses_date_only_and_zoneless_last_modified

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

  stderr ───

    thread 'parses_date_only_and_zoneless_last_modified' (9263) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.012s] (653/899) kiana-config::remote_catalog_provider rejects_unparsable_catalog_base_url_with_invalid_url
        FAIL [   0.015s] (654/899) kiana-config::remote_catalog_provider prefers_the_newer_of_generated_and_remote_catalogs
  stdout ───

    running 1 test
    test prefers_the_newer_of_generated_and_remote_catalogs ... FAILED

    failures:

    failures:
        prefers_the_newer_of_generated_and_remote_catalogs

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

  stderr ───

    thread 'prefers_the_newer_of_generated_and_remote_catalogs' (9270) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.015s] (655/899) kiana-config::remote_catalog_provider restores_a_saved_list_as_is_and_falls_back_only_when_it_is_empty
  stdout ───

    running 1 test
    test restores_a_saved_list_as_is_and_falls_back_only_when_it_is_empty ... FAILED

    failures:

    failures:
        restores_a_saved_list_as_is_and_falls_back_only_when_it_is_empty

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

  stderr ───

    thread 'restores_a_saved_list_as_is_and_falls_back_only_when_it_is_empty' (9271) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.014s] (656/899) kiana-config::remote_catalog_provider revalidates_with_etag_and_keeps_the_overlay_on_304
  stdout ───

    running 1 test
    test revalidates_with_etag_and_keeps_the_overlay_on_304 ... FAILED

    failures:

    failures:
        revalidates_with_etag_and_keeps_the_overlay_on_304

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

  stderr ───

    thread 'revalidates_with_etag_and_keeps_the_overlay_on_304' (9273) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.015s] (657/899) kiana-config::remote_catalog_provider without_a_catalog_base_url_refresh_stays_local
        PASS [   0.013s] (658/899) kiana-config::resolve_config_value builds_windows_default_shell_invocations_like_node
        FAIL [   0.019s] (659/899) kiana-config::remote_catalog_provider treats_unimplemented_routes_as_an_unavailable_overlay
  stdout ───

    running 1 test
    test treats_unimplemented_routes_as_an_unavailable_overlay ... FAILED

    failures:

    failures:
        treats_unimplemented_routes_as_an_unavailable_overlay

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 21 filtered out; finished in 0.00s

  stderr ───

    thread 'treats_unimplemented_routes_as_an_unavailable_overlay' (9279) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.011s] (660/899) kiana-config::resolve_config_value does_not_cache_environment_values
        PASS [   0.561s] (661/899) kiana-config::model_runtime_modify_models_compat publishes_refresh_models_results_without_forcing_models_store_persistence
        PASS [   0.017s] (662/899) kiana-config::resolve_config_value gives_verbatim_resolution_errors
        PASS [   0.009s] (663/899) kiana-config::resolve_config_value reports_environment_variable_names_in_order
        PASS [   0.012s] (664/899) kiana-config::resolve_config_value parses_template_escapes_and_literal_fallbacks
        PASS [   0.012s] (665/899) kiana-config::resolve_config_value reports_missing_environment_variables
        PASS [   0.015s] (666/899) kiana-config::resolve_config_value matches_ts_golden_vectors_for_template_parsing
        PASS [   0.025s] (667/899) kiana-config::resolve_config_value executes_shell_commands_and_trims_their_output
        PASS [   0.013s] (668/899) kiana-config::resolve_config_value resolves_headers_or_throw_with_header_descriptions
        PASS [   0.038s] (669/899) kiana-config::resolve_config_value applies_max_buffer_to_the_stdin_command_transport
        PASS [   0.015s] (670/899) kiana-config::resolve_config_value resolves_literals_environment_templates_and_escapes
        PASS [   0.016s] (671/899) kiana-config::resolve_config_value resolves_headers_and_drops_empty_values
        PASS [   0.017s] (672/899) kiana-config::resolve_config_value returns_undefined_when_command_resolution_fails_empty_output
        PASS [   0.040s] (673/899) kiana-config::resolve_config_value caches_successful_and_failed_commands_until_explicitly_cleared
        PASS [   0.017s] (674/899) kiana-config::resolve_config_value returns_undefined_when_command_resolution_fails_nonexistent_command
        PASS [   0.022s] (675/899) kiana-config::resolve_config_value returns_undefined_when_command_resolution_fails_exit_1
        PASS [   0.013s] (676/899) kiana-config::resolve_config_value uses_credential_scoped_environment_before_process_env
        PASS [   0.016s] (677/899) kiana-config::resolve_config_value uses_stdin_when_the_configured_windows_shell_requires_it
        PASS [   0.013s] (678/899) kiana-config::runtime_credentials enumeration_merges_overrides_without_exposing_keys
        PASS [   0.014s] (679/899) kiana-config::runtime_credentials delete_clears_both_the_override_and_persisted_credential
        PASS [   0.592s] (680/899) kiana-config::model_runtime_modify_models_compat registers_native_kiana_ai_providers_with_their_auth_implementation
        PASS [   0.014s] (681/899) kiana-config::runtime_credentials keeps_a_runtime_override_when_persistent_deletion_is_cancelled
        PASS [   0.013s] (682/899) kiana-config::runtime_credentials runtime_overrides_mask_stored_credentials_without_persisting
        PASS [   0.020s] (683/899) kiana-config::runtime_credentials forwards_operation_signals_to_the_persistent_store
        PASS [   0.010s] (684/899) kiana-config::settings_diagnostics deduplicates_diagnostics_by_type_and_message
        PASS [   0.033s] (685/899) kiana-config::resolve_config_value trims_stdout_with_javascript_whitespace_semantics
        PASS [   0.032s] (686/899) kiana-config::resolve_config_value uncached_resolution_executes_a_command_on_every_call
        PASS [   0.015s] (687/899) kiana-config::settings_diagnostics includes_the_settings_file_path_for_file_backed_storage
        PASS [   0.014s] (688/899) kiana-config::settings_env auth_overlay_trusted_only
        PASS [   0.020s] (689/899) kiana-config::settings_diagnostics falls_back_to_the_settings_scope_for_storage_without_file_paths
        PASS [   0.012s] (690/899) kiana-config::settings_env env_and_profiles_are_the_last_typed_keys
        PASS [   0.014s] (691/899) kiana-config::settings_env effective_env_tracks_origin
        PASS [   0.009s] (692/899) kiana-config::settings_env env_merges_by_variable_name
        PASS [   0.012s] (693/899) kiana-config::settings_env env_does_not_mutate_process_env
        PASS [   0.013s] (694/899) kiana-config::settings_env env_scalar_coercion_table
        PASS [   0.018s] (695/899) kiana-config::settings_env env_invalid_entries_are_diagnosed
        PASS [   0.023s] (696/899) kiana-config::settings_env command_template_trusted_only
        PASS [   0.013s] (697/899) kiana-config::settings_env layer_null_is_absent_but_env_entry_null_warns
        PASS [   0.009s] (698/899) kiana-config::settings_env masked_output_has_no_values
        PASS [   0.012s] (699/899) kiana-config::settings_env legacy_settings_load_unchanged
        PASS [   0.011s] (700/899) kiana-config::settings_env profiles_must_be_object_of_objects
        PASS [   0.010s] (701/899) kiana-config::settings_env profiles_replace_whole_members_across_layers
        PASS [   0.016s] (702/899) kiana-config::settings_env profile_inheritance_preserves_env_trust_boundaries
        PASS [   0.647s] (703/899) kiana-config::model_runtime_modify_models_compat marks_a_native_provider_with_a_stored_credential_as_configured_when_it_registers
        PASS [   0.013s] (704/899) kiana-config::settings_env unresolved_template_is_dropped_with_warning
        PASS [   0.016s] (705/899) kiana-config::settings_env scoped_session_layer_projection_preserves_raw_records
        PASS [   0.014s] (706/899) kiana-config::settings_manager applies_name_and_name_to_the_default_selection
        PASS [   0.755s] (707/899) kiana-config::model_runtime_modify_models_compat applies_legacy_oauth_modify_models_after_async_credential_initialization
        PASS [   0.023s] (708/899) kiana-config::settings_manager applies_project_modifiers_to_the_built_in_defaults_without_a_global_setting
        PASS [   0.033s] (709/899) kiana-config::settings_legacy_v0 legacy_persist_golden_inputs_load_without_writes
        PASS [   0.033s] (710/899) kiana-config::settings_legacy_v0 legacy_v0_fixtures_match_expected_effective_settings
        PASS [   0.031s] (711/899) kiana-config::settings_manager compaction_array_is_rebuilt_into_an_object_on_write
        PASS [   0.025s] (712/899) kiana-config::settings_manager defaults_and_overrides_agent_retry_delay_cap
        PASS [   0.028s] (713/899) kiana-config::settings_manager deep_merges_nested_objects_records_and_unknown_keys
        PASS [   0.041s] (714/899) kiana-config::settings_manager creates_one_global_device_id_and_reuses_it_in_later_processes
        PASS [   0.021s] (715/899) kiana-config::settings_manager does_not_overwrite_a_settings_file_that_failed_to_load
        PASS [   0.017s] (716/899) kiana-config::settings_manager falls_back_to_fullscreen_for_unsupported_values
        PASS [   0.029s] (717/899) kiana-config::settings_manager defaults_to_streaming_and_ignores_project_settings
        PASS [   0.059s] (718/899) kiana-config::settings_manager clearing_shell_path_removes_the_key_from_the_settings_file
        PASS [   0.024s] (719/899) kiana-config::settings_manager does_not_recognize_the_old_ui_mode_setting
        PASS [   0.043s] (720/899) kiana-config::settings_manager defaults_to_fullscreen_and_persists_regular_mode
        PASS [   0.041s] (721/899) kiana-config::settings_manager defaults_to_streaming_and_persists_rendering_modes
        PASS [   0.018s] (722/899) kiana-config::settings_manager get_session_dir_should_expand_tilde
        PASS [   0.018s] (723/899) kiana-config::settings_manager get_session_dir_should_return_project_session_dir_overriding_global
        PASS [   0.024s] (724/899) kiana-config::settings_manager falls_back_to_streaming_for_unsupported_values
        PASS [   0.016s] (725/899) kiana-config::settings_manager get_session_dir_should_return_undefined_when_not_set
        PASS [   0.018s] (726/899) kiana-config::settings_manager get_shell_path_should_expand_a_bare_tilde
        PASS [   0.024s] (727/899) kiana-config::settings_manager get_session_dir_should_return_global_session_dir
        PASS [   0.016s] (728/899) kiana-config::settings_manager get_shell_path_should_expand_tilde
        PASS [   0.014s] (729/899) kiana-config::settings_manager get_shell_path_should_return_an_absolute_shell_path_unchanged
        PASS [   0.017s] (730/899) kiana-config::settings_manager get_shell_path_should_return_undefined_when_not_set
        PASS [   0.016s] (731/899) kiana-config::settings_manager layers_project_modifiers_on_top_of_the_global_selection
        PASS [   0.018s] (732/899) kiana-config::settings_manager loads_global_defaults_and_lets_project_settings_replace_them
        PASS [   0.019s] (733/899) kiana-config::settings_manager maps_explicit_values_and_omits_auto_values
        PASS [   0.017s] (734/899) kiana-config::settings_manager merges_nested_objects_per_key_when_one_layer_has_invalid_entries
        PASS [   0.021s] (735/899) kiana-config::settings_manager merges_compaction_model_overrides_per_key_when_one_side_is_invalid
        PASS [   0.018s] (736/899) kiana-config::settings_manager mismatched_array_elements_keep_the_valid_entries
        PASS [   0.016s] (737/899) kiana-config::settings_manager mismatched_container_types_fall_back_to_defaults
        PASS [   0.016s] (738/899) kiana-config::settings_manager mismatched_scalar_types_follow_js_truthiness
        PASS [   0.016s] (739/899) kiana-config::settings_manager nested_setters_report_truthy_primitive_parents_as_type_errors
        PASS [   0.052s] (740/899) kiana-config::settings_manager mermaid_rendering_mode_replaces_only_nullish_parents
        PASS [   0.041s] (741/899) kiana-config::settings_manager mismatched_model_thinking_levels_keep_the_valid_entries
        PASS [   0.022s] (742/899) kiana-config::settings_manager preserves_an_empty_tool_list
        PASS [   0.031s] (743/899) kiana-config::settings_manager persists_the_mode_globally
        PASS [   0.017s] (744/899) kiana-config::settings_manager records_write_failures_instead_of_throwing
        PASS [   0.056s] (745/899) kiana-config::settings_manager nested_setters_replace_falsy_primitive_parents_with_an_object
        PASS [   0.053s] (746/899) kiana-config::settings_manager persist_spreads_a_string_base_value_like_js_object_spread
        PASS [   0.050s] (747/899) kiana-config::settings_manager persists_fullscreen_wheel_scroll_lines
        PASS [   0.011s] (748/899) kiana-config::settings_manager settings_manager_is_send_and_sync
        PASS [   0.018s] (749/899) kiana-config::settings_manager reports_directory_read_errors_with_node_messages
        PASS [   0.035s] (750/899) kiana-config::settings_manager replaces_an_empty_device_id_with_a_new_uuid
        PASS [   0.038s] (751/899) kiana-config::settings_manager replaces_an_empty_tracking_id_when_analytics_is_enabled
        PASS [   0.028s] (752/899) kiana-config::settings_manager setting_a_model_thinking_level_keeps_an_array_container_unchanged
        PASS [   0.016s] (753/899) kiana-config::settings_manager should_default_invalid_project_trust_settings_to_ask
        PASS [   0.020s] (754/899) kiana-config::settings_manager should_collect_and_clear_load_errors_via_drain_errors
        PASS [   0.035s] (755/899) kiana-config::settings_manager saving_model_defaults_updates_an_existing_project_override
        PASS [   0.029s] (756/899) kiana-config::settings_manager should_create_kiana_folder_when_writing_project_settings
        PASS [   0.012s] (757/899) kiana-config::settings_manager should_fall_back_to_platform_defaults
        PASS [   0.018s] (758/899) kiana-config::settings_manager should_default_to_5_minutes
        PASS [   0.015s] (759/899) kiana-config::settings_manager should_fail_project_settings_writes_when_project_is_not_trusted
        PASS [   0.016s] (760/899) kiana-config::settings_manager should_handle_packages_with_filtering_objects
        PASS [   0.032s] (761/899) kiana-config::settings_manager should_default_to_1_and_persist_binary_values
        PASS [   0.020s] (762/899) kiana-config::settings_manager should_keep_local_only_extensions_in_extensions_array
        PASS [   0.019s] (763/899) kiana-config::settings_manager should_keep_previous_settings_and_report_the_file_path_when_the_file_is_invalid
        PASS [   0.017s] (764/899) kiana-config::settings_manager should_load_shell_command_prefix_from_settings
        PASS [   0.019s] (765/899) kiana-config::settings_manager should_not_create_kiana_folder_when_only_reading_project_settings
        PASS [   0.394s] (766/899) kiana-config::radius requires_base_url_for_custom_radius_gateways
        PASS [   0.016s] (767/899) kiana-config::settings_manager should_read_default_project_trust_from_global_settings_only
        PASS [   0.014s] (768/899) kiana-config::settings_manager should_reject_invalid_timeout_values
        PASS [   0.020s] (769/899) kiana-config::settings_manager should_reload_global_settings_from_disk
        PASS [   0.050s] (770/899) kiana-config::settings_manager should_let_in_memory_changes_override_file_changes_for_same_key
        PASS [   0.016s] (771/899) kiana-config::settings_manager should_reload_project_settings_after_trust_changes_to_true
        PASS [   0.024s] (772/899) kiana-config::settings_manager should_resolve_editor_commands_by_precedence
        PASS [   0.044s] (773/899) kiana-config::settings_manager should_preserve_enabled_models_when_changing_thinking_level
        PASS [   0.015s] (774/899) kiana-config::settings_manager should_skip_project_settings_when_project_is_not_trusted
        PASS [   0.018s] (775/899) kiana-config::settings_manager should_treat_unsupported_output_pad_values_as_default_padding
        PASS [   0.022s] (776/899) kiana-config::settings_manager should_return_undefined_when_shell_command_prefix_is_not_set
        PASS [   0.062s] (777/899) kiana-config::settings_manager should_preserve_custom_settings_when_changing_theme
        PASS [   0.056s] (778/899) kiana-config::settings_manager should_preserve_shell_command_prefix_when_saving_unrelated_settings
        PASS [   0.018s] (779/899) kiana-config::settings_manager should_use_merged_global_and_project_settings
        PASS [   0.016s] (780/899) kiana-config::settings_manager spreads_string_values_for_array_settings_like_js
        PASS [   0.022s] (781/899) kiana-config::settings_manager spreads_a_top_level_array_into_index_keys
        PASS [   0.029s] (782/899) kiana-config::settings_manager stores_slash_separated_automatic_theme_settings_separately_from_fixed_theme_names
        PASS [   0.024s] (783/899) kiana-config::settings_manager_bug should_let_in_memory_project_changes_override_external_changes_for_the_same_project_field
        PASS [   0.462s] (784/899) kiana-config::radius restores_the_legacy_credential_catalog_without_network_access
        PASS [   0.028s] (785/899) kiana-config::settings_manager_bug should_preserve_external_project_settings_changes_when_updating_unrelated_project_field
        PASS [   0.027s] (786/899) kiana-config::settings_manager_bug should_preserve_file_changes_to_extensions_array_when_changing_unrelated_setting
        PASS [   0.013s] (787/899) kiana-config::settings_manager_compaction falls_back_to_built_in_defaults_for_missing_fields
        PASS [   0.183s] (788/899) kiana-config::settings_manager queued_writes_run_after_the_last_manager_is_dropped
        PASS [   0.017s] (789/899) kiana-config::settings_manager_compaction accepts_zero_in_ordinary_settings_and_model_overrides
        PASS [   0.037s] (790/899) kiana-config::settings_manager_bug should_preserve_file_changes_to_packages_array_when_changing_unrelated_setting
        PASS [   0.019s] (791/899) kiana-config::settings_manager_compaction matches_exact_provider_model_ids_including_ids_containing_slashes
        PASS [   0.022s] (792/899) kiana-config::settings_manager_compaction keeps_enabled_global_and_preserves_overrides_when_saving_the_toggle
        PASS [   0.017s] (793/899) kiana-config::settings_manager_compaction reads_valid_entries_alongside_malformed_model_overrides
        PASS [   0.060s] (794/899) kiana-config::settings_manager validates_and_persists_fullscreen_settings
        PASS [   0.026s] (795/899) kiana-config::settings_manager_compaction merges_project_model_overrides_per_field_before_resolving_fallbacks
        PASS [   0.016s] (796/899) kiana-config::settings_manager_compaction uses_defaults_without_compaction_settings
        PASS [   0.030s] (797/899) kiana-config::settings_manager_compaction reports_malformed_model_entries
        PASS [   0.021s] (798/899) kiana-config::settings_manager_compaction resolves_each_field_independently_and_keeps_individual_getters_consistent
        PASS [   0.027s] (799/899) kiana-config::settings_manager_compaction reports_non_finite_ordinary_runtime_values
        PASS [   0.024s] (800/899) kiana-config::settings_migrations accepts_schema_in_settings_json_and_preserves_unknown_settings
        PASS [   0.018s] (801/899) kiana-config::settings_migrations applies_migrations_when_loading_settings
        PASS [   0.012s] (802/899) kiana-config::settings_migrations migrates_queue_mode_only_when_steering_mode_is_absent
        PASS [   0.041s] (803/899) kiana-config::settings_manager_compaction reports_non_finite_runtime_values
        PASS [   0.054s] (804/899) kiana-config::settings_manager_compaction reports_invalid_ordinary_values_even_when_a_valid_model_override_exists
        PASS [   0.017s] (805/899) kiana-config::settings_migrations migrates_retry_max_delay_ms
        PASS [   0.014s] (806/899) kiana-config::settings_migrations migrates_skills_object_to_array
        PASS [   0.061s] (807/899) kiana-config::settings_manager_compaction reports_invalid_model_override_token_values
        PASS [   0.012s] (808/899) kiana-config::settings_migrations rejects_top_level_scalars_with_the_javascript_in_operator_message
        PASS [   0.012s] (809/899) kiana-config::settings_migrations runs_migrations_in_fixed_order_and_is_idempotent
        PASS [   0.027s] (810/899) kiana-config::settings_migrations applies_migrations_when_persisting_and_keeps_key_order
        PASS [   0.017s] (811/899) kiana-config::settings_migrations migrates_websockets_only_when_transport_is_absent_and_websockets_is_boolean
        PASS [   0.012s] (812/899) kiana-config::settings_migrations shell_migration_is_idempotent
        PASS [   0.031s] (813/899) kiana-config::settings_migrations rejects_settings_values_that_runtime_accessors_reject
        PASS [   0.017s] (814/899) kiana-config::settings_permissions project_permission_writeback_fails_when_the_project_file_cannot_be_loaded
        PASS [   0.032s] (815/899) kiana-config::settings_permissions committed_global_permissions_preserve_existing_settings_symlink
        PASS [   0.032s] (816/899) kiana-config::settings_permissions committed_permissions_track_the_actual_file_write
        PASS [   0.030s] (817/899) kiana-config::settings_permissions local_permission_update_preserves_other_fields_and_skips_noop_writes
        PASS [   0.033s] (818/899) kiana-config::settings_permissions global_permission_writeback_preserves_other_fields_and_key_order
        PASS [   0.039s] (819/899) kiana-config::settings_permissions first_settings_writer_merges_a_file_created_before_it_acquires_the_lock
        PASS [   0.017s] (820/899) kiana-config::settings_schema_publish schema_covers_static_defaults
        PASS [   0.015s] (821/899) kiana-config::settings_schema_publish strict_schema_accepts_policy_file_metadata
        PASS [   0.024s] (822/899) kiana-config::settings_schema_publish schema_covers_exact_known_keys
        PASS [   0.022s] (823/899) kiana-config::settings_schema_publish schema_covers_representative_key_shapes
        PASS [   0.042s] (824/899) kiana-config::settings_permissions project_permission_writeback_preserves_other_fields_and_key_order
        PASS [   0.036s] (825/899) kiana-config::settings_schema_publish committed_schema_equals_generated
        PASS [   0.017s] (826/899) kiana-config::settings_schema_publish strict_schema_keys_equal_published_properties
        PASS [   0.023s] (827/899) kiana-config::settings_ui get_ui_locale_falls_back_to_en_and_skips_blank_values
        PASS [   0.022s] (828/899) kiana-config::settings_ui get_ui_locale_prefers_merged_ui_locale
        PASS [   0.024s] (829/899) kiana-config::settings_ui get_ui_locale_falls_back_to_legacy_language
        PASS [   0.036s] (830/899) kiana-config::settings_schema_publish strict_schema_allows_unknown_user_keys_to_round_trip_in_lenient_layer
        PASS [   0.017s] (831/899) kiana-config::settings_ui project_ui_locale_overrides_global_and_keeps_other_ui_fields
        PASS [   0.191s] (832/899) kiana-config::settings_manager_bug persist_golden_fixture_matches_typescript_bytes
        PASS [   0.095s] (833/899) kiana-config::settings_migrations shell_migration_backup_and_rollback
        PASS [   0.018s] (834/899) kiana-config::settings_ui strict_mode_does_not_treat_ui_as_unknown
        PASS [   0.031s] (835/899) kiana-config::settings_ui set_ui_locale_preserves_other_ui_fields_and_persists
        PASS [   0.039s] (836/899) kiana-config::settings_ui set_effective_ui_locale_updates_an_existing_project_override
        PASS [   0.015s] (837/899) kiana-config::settings_versioning v0_to_v1_migration_matches_golden_bytes
        PASS [   0.034s] (838/899) kiana-config::settings_ui set_ui_locale_replaces_stale_raw_ui_value
        PASS [   0.024s] (839/899) kiana-config::settings_write_path crash_and_cancel_injected_failure_preserves_file_and_cleans_temp
        PASS [   0.022s] (840/899) kiana-config::settings_write_path crash_and_cancel_loader_ignores_crash_leftover
        PASS [   0.040s] (841/899) kiana-config::settings_versioning bad_or_newer_files_are_never_rewritten
        PASS [   0.019s] (842/899) kiana-config::settings_write_path crash_and_cancel_pre_cancelled_migration_leaves_no_changes
        PASS [   0.019s] (843/899) kiana-config::settings_write_path write_conflicts_when_distinct_bytes_decode_to_same_text
        PASS [   0.012s] (844/899) kiana-config::settings_write_path write_file_read_lock_refuses_replacement
        PASS [   0.060s] (845/899) kiana-config::settings_versioning local_writeback_respects_trust_project_scope_and_cancellation
        PASS [   0.030s] (846/899) kiana-config::settings_write_path write_existing_v1_keeps_one_version_key_in_place
        PASS [   0.045s] (847/899) kiana-config::settings_write_path write_commit_permissions_keeps_expected_object_check
        PASS [   0.019s] (848/899) kiana-config::settings_write_path write_propagates_failure_before_rename
        PASS [   0.025s] (849/899) kiana-config::settings_write_path write_rejects_external_byte_change_without_updating_memory
        PASS [   0.060s] (850/899) kiana-config::settings_write_path crash_and_cancel_pre_cancelled_forced_rollback_leaves_no_changes
        PASS [   0.040s] (851/899) kiana-config::settings_write_path write_preserves_unknown_keys_and_relative_key_order
        PASS [   0.042s] (852/899) kiana-config::settings_write_path write_new_file_stamps_version_and_same_manager_does_not_self_conflict
        PASS [   0.021s] (853/899) kiana-config::shell_settings alias_shell_path_read
        PASS [   0.017s] (854/899) kiana-config::shell_settings empty_alias_stays_empty
        PASS [   0.018s] (855/899) kiana-config::shell_settings canonical_shadows_alias
        PASS [   0.022s] (856/899) kiana-config::shell_settings canonical_empty_shadows_alias
        PASS [   0.050s] (857/899) kiana-config::settings_write_path write_rejects_missing_file_assumption_after_another_manager_writes
        PASS [   0.049s] (858/899) kiana-config::settings_write_path write_stamped_version_stays_first_with_integer_key
        PASS [   0.019s] (859/899) kiana-config::shell_settings shell_settings_defaults
        PASS [   0.018s] (860/899) kiana-config::shell_settings shell_settings_partial_override
        PASS [   0.045s] (861/899) kiana-config::shell_settings background_settings_parse_and_validate
        PASS [   0.024s] (862/899) kiana-config::shell_settings shell_settings_non_object_diagnostic
        PASS [   0.018s] (863/899) kiana-config::shell_settings shell_settings_type_error_diagnostic
        PASS [   0.041s] (864/899) kiana-config::shell_settings shell_nested_unknown_and_type_errors
        PASS [   0.738s] (865/899) kiana-config::regression_7027_credential_refresh_hang does_not_hold_login_behind_an_older_stalled_network_catalog_refresh
        PASS [   0.013s] (866/899) kiana-config::shell_settings validate_shell_matrix
        PASS [   0.011s] (867/899) kiana-config::trust_manager builds_project_trust_options_in_order
        PASS [   0.079s] (868/899) kiana-config::settings_write_path write_setters_and_permissions_only_use_atomic_lock
        PASS [   0.013s] (869/899) kiana-config::trust_manager detects_project_instruction_files_as_trust_requiring
        PASS [   0.014s] (870/899) kiana-config::trust_manager detects_trust_requiring_project_resources
        PASS [   0.014s] (871/899) kiana-config::trust_manager project_instruction_candidates_are_frozen
        PASS [   0.014s] (872/899) kiana-config::trust_manager renders_trust_json_matching_ts_golden_fixtures
        PASS [   0.014s] (873/899) kiana-config::trust_manager reports_node_style_trust_store_io_errors
        PASS [   0.040s] (874/899) kiana-config::shell_settings shell_write_byte_golden
        PASS [   0.045s] (875/899) kiana-config::shell_settings shell_settings_write_is_canonical
        PASS [   0.021s] (876/899) kiana-config::trust_manager reports_v8_json_parse_errors_for_trust_store
        PASS [   0.015s] (877/899) kiana-config::trust_manager writes_trust_json_with_sorted_keys_and_trailing_newline
        PASS [   0.021s] (878/899) kiana-config::trust_manager stores_decisions_and_inherits_from_parent_directories
        PASS [   0.016s] (879/899) kiana-config::virtual_models_adapter constants_are_the_same_values
        PASS [   0.015s] (880/899) kiana-config::virtual_models_adapter create_virtual_model_matches_the_core_implementation
        PASS [   0.013s] (881/899) kiana-config::virtual_models_adapter functions_are_the_same_items
        PASS [   0.015s] (882/899) kiana-config::virtual_models_adapter state_data_and_empty_queries
        PASS [   0.060s] (883/899) kiana-config::shell_settings shell_write_is_idempotent
        PASS [   0.017s] (884/899) kiana-config::virtual_models_adapter with_virtual_models_wraps_the_core_provider
        PASS [   0.081s] (885/899) kiana-config::shell_settings write_migrates_legacy_key
        PASS [   0.239s] (886/899) kiana-config::settings_versioning migration_is_idempotent_with_backups_and_audit
        PASS [   0.701s] (887/899) kiana-config::settings_manager persists_every_named_setter_and_reads_it_back
        PASS [   0.722s] (888/899) kiana-config::virtual_models_runtime fails_unrouted_stream_calls_on_virtual_models
        PASS [   0.757s] (889/899) kiana-config::virtual_models_runtime does_not_forward_caller_credentials_to_a_routed_model_of_another_provider
        PASS [   0.754s] (890/899) kiana-config::virtual_models_runtime lists_a_virtual_model_and_routes_it_to_a_physical_model_with_a_clamped_thinking_level
        PASS [   0.790s] (891/899) kiana-config::virtual_models_runtime routes_direct_stream_simple_calls_within_the_routed_models_limits
        PASS [   0.814s] (892/899) kiana-config::virtual_models_runtime reports_the_failed_request_of_a_retry_separately_from_the_latest_successful_response
        PASS [   0.866s] (893/899) kiana-config::virtual_models_runtime rejects_routes_to_virtual_or_unknown_models
        PASS [   1.042s] (894/899) kiana-config::virtual_models_runtime lists_several_virtual_models_under_a_provider_with_physical_models
        PASS [   2.055s] (895/899) kiana-config::resolve_config_value returns_undefined_when_output_exceeds_the_node_max_buffer
        PASS [  11.065s] (896/899) kiana-config::config_watch missing_directory_is_retried_without_panic
        PASS [  12.015s] (897/899) kiana-config::settings_env command_template_times_out_and_drops_entry
        PASS [  40.292s] (898/899) kiana-config::settings_manager concurrent_project_setters_are_never_dropped_from_the_write_queue
        SLOW [>120.000s] (───────) kiana-config::settings_manager concurrent_setters_are_never_dropped_from_the_write_queue
        PASS [ 153.653s] (899/899) kiana-config::settings_manager concurrent_setters_are_never_dropped_from_the_write_queue
────────────
     Summary [ 162.096s] 899 tests run: 878 passed (1 slow), 21 failed, 1 skipped
        FAIL [   0.017s] (371/899) kiana-config::model_catalog_protocol negotiates_the_catalog_for_its_version_and_reaches_the_openrouter_api
        FAIL [   0.018s] (624/899) kiana-config::radius does_not_fetch_or_make_radius_models_available_without_configured_auth
        FAIL [   0.024s] (625/899) kiana-config::radius does_not_refresh_catalogs_over_the_network_by_default
        FAIL [   0.018s] (627/899) kiana-config::radius fetches_and_stores_the_catalog_for_configured_radius_auth
        FAIL [   0.024s] (633/899) kiana-config::radius supports_custom_radius_gateways_from_models_json
        FAIL [   0.012s] (635/899) kiana-config::remote_catalog_provider applies_catalog_with_utc_and_colon_offset_last_modified
        FAIL [   0.013s] (637/899) kiana-config::remote_catalog_provider drops_a_stale_etag_when_the_overlay_becomes_unavailable
        FAIL [   0.013s] (639/899) kiana-config::remote_catalog_provider applies_catalog_with_zoneless_last_modified_as_local_time
        FAIL [   0.018s] (640/899) kiana-config::remote_catalog_provider applies_catalog_with_us_slash_date_last_modified
        FAIL [   0.017s] (641/899) kiana-config::remote_catalog_provider empty_etag_is_not_forwarded
        FAIL [   0.014s] (642/899) kiana-config::remote_catalog_provider keeps_partial_catalog_entries_in_the_overlay_and_store
        FAIL [   0.015s] (643/899) kiana-config::remote_catalog_provider keeps_the_etag_and_overlay_after_a_transient_failure
        FAIL [   0.012s] (645/899) kiana-config::remote_catalog_provider overlays_image_and_classifier_models_and_drops_unknown_types
        FAIL [   0.013s] (647/899) kiana-config::remote_catalog_provider keeps_the_saved_list_and_saves_nothing_when_personalization_fails
        FAIL [   0.015s] (648/899) kiana-config::remote_catalog_provider newer_request_bypasses_a_stalled_older_request_without_stale_publication
        FAIL [   0.013s] (651/899) kiana-config::remote_catalog_provider parses_keyed_catalogs_sends_version_headers_and_observes_the_ttl
        FAIL [   0.014s] (652/899) kiana-config::remote_catalog_provider parses_date_only_and_zoneless_last_modified
        FAIL [   0.015s] (654/899) kiana-config::remote_catalog_provider prefers_the_newer_of_generated_and_remote_catalogs
        FAIL [   0.015s] (655/899) kiana-config::remote_catalog_provider restores_a_saved_list_as_is_and_falls_back_only_when_it_is_empty
        FAIL [   0.014s] (656/899) kiana-config::remote_catalog_provider revalidates_with_etag_and_keeps_the_overlay_on_304
        FAIL [   0.019s] (659/899) kiana-config::remote_catalog_provider treats_unimplemented_routes_as_an_unavailable_overlay
error: test run failed
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-session --test config_reload --test hooks_wiring --test permissions_integration</code>（退出码 0）</summary>

```text
   Compiling kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
   Compiling kiana-theme v0.1.0 (/home/ctyun/code/kiana/crates/kiana-theme)
   Compiling kiana-ext-api v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ext-api)
   Compiling kiana-ui-kit v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ui-kit)
   Compiling kiana-tools v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tools)
   Compiling kiana-export v0.1.0 (/home/ctyun/code/kiana/crates/kiana-export)
   Compiling kiana-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-extensions)
   Compiling kiana-resources v0.1.0 (/home/ctyun/code/kiana/crates/kiana-resources)
   Compiling kiana-session v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session)
    Finished `test` profile [unoptimized] target(s) in 1m 23s
────────────
 Nextest run ID eb34bbca-5871-4ad9-b3df-c5ac09df1b7c with nextest profile: default
    Starting 46 tests across 3 binaries
        PASS [   0.884s] ( 1/46) kiana-session::hooks_wiring post_tool_use_feedback_is_appended_to_the_result
        PASS [   0.897s] ( 2/46) kiana-session::hooks_wiring post_compact_additional_context_reaches_the_next_request
        PASS [   0.899s] ( 3/46) kiana-session::hooks_wiring pre_tool_use_exit_two_blocks_before_execution
        PASS [   0.964s] ( 4/46) kiana-session::hooks_wiring pre_tool_use_continue_false_blocks_and_terminates_the_run
        PASS [   0.966s] ( 5/46) kiana-session::hooks_wiring exit_one_hook_warns_the_user_and_keeps_the_tool_running
        PASS [   0.967s] ( 6/46) kiana-session::hooks_wiring post_tool_use_continue_false_terminates_the_run
        PASS [   0.977s] ( 7/46) kiana-session::hooks_wiring policy_layer_hooks_are_loaded_even_when_project_is_untrusted
        PASS [   0.993s] ( 8/46) kiana-session::hooks_wiring http_hook_url_allowlist_is_read_from_settings
        PASS [   1.018s] ( 9/46) kiana-session::hooks_wiring pre_tool_use_additional_context_reaches_the_next_request
        PASS [   1.044s] (10/46) kiana-session::config_reload policy_config_change_is_never_blocked
        PASS [   1.081s] (11/46) kiana-session::config_reload untrusted_project_edit_never_applies
        PASS [   1.144s] (12/46) kiana-session::config_reload blocked_config_change_does_not_apply
        PASS [   1.226s] (13/46) kiana-session::config_reload timed_out_config_change_hook_does_not_block
        PASS [   1.262s] (14/46) kiana-session::hooks_wiring apply_patch_model_routing_replaces_edit
        PASS [   1.540s] (15/46) kiana-session::config_reload headless_session_applies_config_change_without_ui
        PASS [   0.700s] (16/46) kiana-session::permissions_integration allow_always_project_updates_project_settings
        PASS [   1.689s] (17/46) kiana-session::hooks_wiring hook_allow_skips_ask_but_not_deny
        PASS [   0.723s] (18/46) kiana-session::permissions_integration allow_always_session_stops_further_prompts
        PASS [   0.694s] (19/46) kiana-session::permissions_integration always_allow_local_overrides_a_configured_ask_rule
        PASS [   0.725s] (20/46) kiana-session::permissions_integration allow_once_asks_again_on_the_next_identical_call
        PASS [   0.821s] (21/46) kiana-session::hooks_wiring session_start_additional_context_reaches_the_first_request
        PASS [   0.884s] (22/46) kiana-session::hooks_wiring pre_tool_use_updated_input_is_seen_by_permission_layer
        PASS [   0.895s] (23/46) kiana-session::hooks_wiring stop_hook_continue_false_stops_the_run
        PASS [   0.828s] (24/46) kiana-session::permissions_integration allow_always_local_persists_a_rule_to_local_settings
        PASS [   0.827s] (25/46) kiana-session::permissions_integration auto_approval_flag_never_bypasses_a_bound_ui
        PASS [   0.769s] (26/46) kiana-session::permissions_integration default_mode_setting_activates_a_read_only_engine
        PASS [   0.694s] (27/46) kiana-session::permissions_integration deny_rule_added_at_runtime_still_wins
        PASS [   0.986s] (28/46) kiana-session::hooks_wiring stop_hook_deny_continues_the_turn_once
        PASS [   0.693s] (29/46) kiana-session::permissions_integration execute_bash_default_mode_fails_closed_without_ui
        PASS [   0.972s] (30/46) kiana-session::permissions_integration bash_tool_call_uses_the_same_approval_flow
        PASS [   0.791s] (31/46) kiana-session::permissions_integration execute_bash_is_allowed_in_bypass_mode
        PASS [   0.664s] (32/46) kiana-session::permissions_integration headless_ask_stays_fail_closed_without_auto_approval
        PASS [   0.698s] (33/46) kiana-session::permissions_integration execute_bash_is_denied_in_read_only_mode_from_settings
        PASS [   0.655s] (34/46) kiana-session::permissions_integration project_always_allow_fails_closed_when_project_settings_are_corrupt
        PASS [   0.761s] (35/46) kiana-session::permissions_integration managed_disable_bypass_prevents_off_from_disabling_permissions
        PASS [   0.705s] (36/46) kiana-session::permissions_integration set_permission_mode_takes_effect_immediately
        PASS [   0.727s] (37/46) kiana-session::permissions_integration set_permission_rules_creates_engine_when_absent
        PASS [   0.664s] (38/46) kiana-session::permissions_integration yes_auto_approval_allows_static_bash_and_audits_the_decision
        PASS [   0.828s] (39/46) kiana-session::permissions_integration permission_events_redact_secrets
        PASS [   0.802s] (40/46) kiana-session::permissions_integration protected_git_writes_always_prompt_and_never_offer_always_allow
        PASS [   0.626s] (41/46) kiana-session::permissions_integration yes_auto_approval_does_not_release_a_configured_deny_rule
        PASS [   0.943s] (42/46) kiana-session::permissions_integration network_tool_runs_when_the_user_explicitly_allows_it
        PASS [   0.781s] (43/46) kiana-session::permissions_integration yes_auto_approval_allows_workspace_write
        PASS [   0.773s] (44/46) kiana-session::permissions_integration yes_auto_approval_does_not_release_catastrophic_command_denies
        PASS [   0.883s] (45/46) kiana-session::permissions_integration yes_auto_approval_does_not_release_a_network_tool_deny_rule
        PASS [   0.987s] (46/46) kiana-session::permissions_integration yes_auto_approval_allows_workspace_edit_after_read
────────────
     Summary [   2.901s] 46 tests run: 46 passed, 0 skipped
```

</details>

<details>
<summary><code>cargo fmt --check -p kiana-config</code>（退出码 0）</summary>

标准输出和标准错误均为空。

</details>

<details>
<summary><code>cargo fmt --check -p kiana-session</code>（退出码 1）</summary>

```text
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/agent_session/core_init.rs:120:
         let builtin_stream_function = Arc::ptr_eq(&original_stream, &stream_simple_stream_fn());
         // 子代理的模型请求必须走同一个鉴权入口；保存包装前的原始流函数。
         let subagent_original_stream_function = Arc::new(Mutex::new(Arc::clone(&original_stream)));
-        let subagent_stream_is_builtin = Arc::new(std::sync::atomic::AtomicBool::new(
-            builtin_stream_function,
-        ));
+        let subagent_stream_is_builtin =
+            Arc::new(std::sync::atomic::AtomicBool::new(builtin_stream_function));
         let pending_stream_error: Arc<Mutex<Option<kiana_ai::AiError>>> =
             Arc::new(Mutex::new(None));
         let pending_attestations: Arc<Mutex<Vec<crate::work_context::RequestAttestation>>> =
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/agent_session/core_init.rs:838:
         let attestations = Arc::clone(&self.pending_attestations);
         let last_scope_error = Arc::clone(&self.last_context_error);
         let inner = lock(&self.subagent_original_stream_function).clone();
-        let apply_policy = !self
-            .subagent_stream_is_builtin
-            .load(Ordering::SeqCst);
+        let apply_policy = !self.subagent_stream_is_builtin.load(Ordering::SeqCst);
         Arc::new(move |model, context, options| {
             let attestations = Arc::clone(&attestations);
             let last_scope_error = Arc::clone(&last_scope_error);
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/agent_session/mod.rs:137:
 use kiana_config::settings::layers::{ConfigLayer, ConfigLayerSource, ConfigLayers, MergedConfig};
 use kiana_config::settings::schema::SteeringMode;
 use kiana_core::artifact_store::ArtifactStore;
+use kiana_core::file_read_cache::FileReadSnapshot;
 use kiana_core::mcp_servers::is_mcp_tool_name;
 use kiana_core::source_info::{
     BUILTIN_PATH_PREFIX, SourceInfo, create_synthetic_source_info, is_synthetic_path,
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/agent_session/mod.rs:224:
     WriteToolOptions, create_all_tool_definitions_for_model, should_expose_apply_patch,
     wrap_agent_tool_with_output_budget,
 };
-use kiana_core::file_read_cache::FileReadSnapshot;
 use kiana_tools::read::ReadStateRegistry;
 use serde::{Deserialize, Serialize};
 use serde_json::Value as JsonValue;
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/agent_session/nested_host.rs:33:
 /// 工具名匹配器（`allowedTools` / `excludedTools`）。
 pub(super) type ToolNameMatcher = Arc<dyn Fn(&str) -> bool + Send + Sync>;
 /// `ctx.getSystemPromptOptions()` 的动作。
-pub(super) type GetSystemPromptOptionsAction = Arc<dyn Fn() -> BuildSystemPromptOptions + Send + Sync>;
+pub(super) type GetSystemPromptOptionsAction =
+    Arc<dyn Fn() -> BuildSystemPromptOptions + Send + Sync>;
 /// `ctx.executeTool()` 的动作。
 pub(super) type ExecuteToolAction = Arc<
     dyn Fn(
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/agent_session/nested_host.rs:48:
 /// `ctx.tools` 的动作。
 pub(super) type GetCallableToolsAction = Arc<dyn Fn() -> Vec<AgentTool> + Send + Sync>;
 /// 扩展注册原生 provider 的动作。
-pub(super) type RegisterNativeProviderAction = Arc<dyn Fn(Arc<dyn kiana_ai::models::Provider>) + Send + Sync>;
+pub(super) type RegisterNativeProviderAction =
+    Arc<dyn Fn(Arc<dyn kiana_ai::models::Provider>) + Send + Sync>;
 /// `executeBash` 的流式输出回调。
 pub(super) type BashChunkCallback = Arc<dyn Fn(&str) + Send + Sync>;

Diff in /home/ctyun/code/kiana/crates/kiana-session/src/agent_session/nested_host.rs:259:
                     .execute(
                         &tool_call.id,
                         &tool_call.name,
-                        serde_json::to_value(&tool_call.arguments).unwrap_or(serde_json::Value::Null),
+                        serde_json::to_value(&tool_call.arguments)
+                            .unwrap_or(serde_json::Value::Null),
                         signal.as_ref(),
                         None,
                     )
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/agent_session/nested_host.rs:305:
             // before/after 钩子与模型发起的调用共享同一实现（带 `parentToolCallId`）。
             let before_core = self.core.clone();
             let before_parent = parent.clone();
-            let before_tool_call: Option<kiana_agent_core::types::BeforeToolCallFn> =
-                Some(Arc::new(move |context, _signal| {
+            let before_tool_call: Option<kiana_agent_core::types::BeforeToolCallFn> = Some(
+                Arc::new(move |context, _signal| {
                     let core = before_core.clone();
                     let parent = before_parent.clone();
                     Box::pin(async move {
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/agent_session/nested_host.rs:329:
                             }),
                         }
                     })
-                }));
+                }),
+            );
             let after_core = self.core.clone();
             let after_parent = parent.clone();
             let after_tool_call: Option<kiana_agent_core::types::AfterToolCallFn> =
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/agent_session/setup.rs:33:

 const WORKSPACE_DIRECTORY_KEYS: [&str; 3] = ["addDirs", "workspaceRoots", "additionalDirectories"];

-pub(super) fn workspace_paths(cwd: &Path, permissions: &JsonValue) -> impl Iterator<Item = PathBuf> {
+pub(super) fn workspace_paths(
+    cwd: &Path,
+    permissions: &JsonValue,
+) -> impl Iterator<Item = PathBuf> {
     WORKSPACE_DIRECTORY_KEYS
         .iter()
         .filter_map(|key| permissions.get(key).and_then(JsonValue::as_array))
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/agent_session/startup_recovery.rs:235:
                         if view.status
                             == crate::approval_broker::ApprovalStatus::ApprovedPendingExecution
                         {
-                            let executions = crate::approval_broker::fold_executions(
-                                &self.core.branch(),
-                            );
-                            if let Some(facts) =
-                                executions.get(&view.record.approval_id)
-                            {
+                            let executions =
+                                crate::approval_broker::fold_executions(&self.core.branch());
+                            if let Some(facts) = executions.get(&view.record.approval_id) {
                                 let unresolved = (facts.dispatched && !facts.result_recorded)
                                     || facts.result_recorded;
                                 if unresolved && !facts.outcome_unknown {
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/agent_session/tests.rs:310:
             &self,
             parent_session_id: &str,
             work_id: crate::subagent::WorkId,
-        ) -> Result<Option<crate::subagent::WorkRecord>, crate::subagent::WorkStoreError>
-        {
+        ) -> Result<Option<crate::subagent::WorkRecord>, crate::subagent::WorkStoreError> {
             self.inner.load(parent_session_id, work_id).await
         }

Diff in /home/ctyun/code/kiana/crates/kiana-session/src/agent_session/tests.rs:318:
         async fn list_recoverable(
             &self,
             parent_session_id: &str,
-        ) -> Result<Vec<crate::subagent::WorkRecord>, crate::subagent::WorkStoreError>
-        {
+        ) -> Result<Vec<crate::subagent::WorkRecord>, crate::subagent::WorkStoreError> {
             self.inner.list_recoverable(parent_session_id).await
         }

Diff in /home/ctyun/code/kiana/crates/kiana-session/src/agent_session/tests.rs:326:
         async fn list_for_session(
             &self,
             parent_session_id: &str,
-        ) -> Result<Vec<crate::subagent::WorkRecord>, crate::subagent::WorkStoreError>
-        {
+        ) -> Result<Vec<crate::subagent::WorkRecord>, crate::subagent::WorkStoreError> {
             self.inner.list_for_session(parent_session_id).await
         }
     }
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/agent_session/tests.rs:687:
     );

     // 有后继的 anchor 不再保留（finding 5 的上界）。
-    let mut successor =
-        sweep_test_record(2, None, WorkRecovery::Fail).with_resumed_from(WorkId(1));
+    let mut successor = sweep_test_record(2, None, WorkRecovery::Fail).with_resumed_from(WorkId(1));
     let result = WorkResult::failure(&successor.request, "done", 100, 200);
     terminalize(&mut successor, result);
     let keep = AgentSession::sweep_keep_pids(&[anchor, successor]);
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/agent_session/tests.rs:738:
     let mut anchor = sweep_test_record(5, Some(55), WorkRecovery::Resume);
     let result = WorkResult::failure(&anchor.request, "done", 100, 200);
     terminalize(&mut anchor, result);
-    let successor =
-        sweep_test_record(6, None, WorkRecovery::Resume).with_resumed_from(WorkId(5));
+    let successor = sweep_test_record(6, None, WorkRecovery::Resume).with_resumed_from(WorkId(5));

     let keep =
         AgentSession::sweep_keep_pids(&[running, resumable, dead, finished, anchor, successor]);
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/agent_session/tests.rs:765:
         &serde_json::json!({"command": "git status"}),
         "/workspace",
     );
-    let card =
-        build_permission_card_request(&safe, "default mode asks".to_string(), Vec::new());
+    let card = build_permission_card_request(&safe, "default mode asks".to_string(), Vec::new());
     assert!(!card.dangerous);
 }

Diff in /home/ctyun/code/kiana/crates/kiana-session/src/agent_session/tests.rs:819:
 /// 而不是静默成功。
 #[tokio::test]
 async fn provider_registration_error_throws_like_ts() {
-    let runtime = ModelRuntime::create(
-        kiana_config::models::runtime::CreateModelRuntimeOptions::default(),
-    )
-    .await
-    .expect("model runtime");
+    let runtime =
+        ModelRuntime::create(kiana_config::models::runtime::CreateModelRuntimeOptions::default())
+            .await
+            .expect("model runtime");
     let config = kiana_config::models::composer::ProviderConfigInput {
         stream_simple: Some(Arc::new(
             |_model: &Model,
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/agent_session/tests.rs:972:
 #[test]
 fn request_policy_rejects_vision_for_a_text_model() {
     let model = policy_model();
-    let context =
-        kiana_ai::types::TranscriptContext::from_normalized(kiana_ai::types::Context {
-            system_prompt: None,
-            messages: vec![kiana_ai::types::Message::User(
-                kiana_ai::types::UserMessage {
-                    role: kiana_ai::types::UserRole::User,
-                    content: kiana_ai::types::UserContent::Blocks(vec![
-                        kiana_ai::types::UserContentBlock::Image(
-                            kiana_ai::types::ImageContent {
-                                kind_image: kiana_ai::types::ImageKind::Image,
-                                data: "AAAA".to_string(),
-                                mime_type: "image/png".to_string(),
-                            },
-                        ),
-                    ]),
-                    timestamp: 0,
-                },
-            )],
-            tools: None,
-        });
+    let context = kiana_ai::types::TranscriptContext::from_normalized(kiana_ai::types::Context {
+        system_prompt: None,
+        messages: vec![kiana_ai::types::Message::User(
+            kiana_ai::types::UserMessage {
+                role: kiana_ai::types::UserRole::User,
+                content: kiana_ai::types::UserContent::Blocks(vec![
+                    kiana_ai::types::UserContentBlock::Image(kiana_ai::types::ImageContent {
+                        kind_image: kiana_ai::types::ImageKind::Image,
+                        data: "AAAA".to_string(),
+                        mime_type: "image/png".to_string(),
+                    }),
+                ]),
+                timestamp: 0,
+            },
+        )],
+        tools: None,
+    });
     let mut options = kiana_ai::types::SimpleStreamOptions::default();
     let error = apply_session_request_policy(&model, &context, &mut options)
         .expect_err("vision must be rejected");
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/agent_session/work_api.rs:306:
             .evidence
             .iter()
             .filter(|item| {
-                evidence
-                    .evidence
-                    .iter()
-                    .any(|checked| checked.seq == item.seq && checked.verdict == EvidenceVerdict::Verified)
+                evidence.evidence.iter().any(|checked| {
+                    checked.seq == item.seq && checked.verdict == EvidenceVerdict::Verified
+                })
             })
             .filter_map(evidence_as_execution)
             .collect();
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/agent_session/work_api.rs:326:
             AcceptanceStatus::Unverified => WorkVerdict::Unverified,
         };
         if verdict == WorkVerdict::Unverified {
-            reasons.push("acceptance criteria could not be decided from independent evidence".into());
+            reasons
+                .push("acceptance criteria could not be decided from independent evidence".into());
         }
         let decision = WorkAcceptanceDecision {
             verdict,
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/agent_session/work_api.rs:410:
             "decidedAtMs": now_ms().max(0) as u64,
             "source": "kiana.work.user_acceptance",
         });
-        self.core.with_session_mut(|manager| {
-            manager.append_custom_entry("kiana.work.user_acceptance", Some(data))
-        })
-        .map_err(|error| format!("failed to write user-acceptance audit entry: {error}"))?;
+        self.core
+            .with_session_mut(|manager| {
+                manager.append_custom_entry("kiana.work.user_acceptance", Some(data))
+            })
+            .map_err(|error| format!("failed to write user-acceptance audit entry: {error}"))?;
         let header = store
             .set_work_state(
                 &session_id,
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/agent_session/work_api.rs:449:
             "decidedAtMs": now_ms().max(0) as u64,
             "source": "kiana.work.verification",
         });
-        self.core.with_session_mut(|manager| {
-            manager.append_custom_entry("kiana.work.verification", Some(data))
-        })
-        .map_err(|error| format!("failed to write verification audit entry: {error}"))?;
+        self.core
+            .with_session_mut(|manager| {
+                manager.append_custom_entry("kiana.work.verification", Some(data))
+            })
+            .map_err(|error| format!("failed to write verification audit entry: {error}"))?;
         Ok(())
     }

Diff in /home/ctyun/code/kiana/crates/kiana-session/src/agent_session/work_lifecycle.rs:578:
         if !include.contains(entry.id()) {
             continue;
         }
-        let kiana_session_core::session_manager::SessionEntry::Message(message_entry) = entry else {
+        let kiana_session_core::session_manager::SessionEntry::Message(message_entry) = entry
+        else {
             continue;
         };
         let AgentMessage::Standard(Message::Assistant(assistant)) = &message_entry.message else {
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/panel_commands.rs:390:
     ));
     lines.push(format!(
         "  evidence: {} verified, {} mismatch, {} unverifiable",
-        decision.evidence_verified,
-        decision.evidence_mismatches,
-        decision.evidence_unverifiable
+        decision.evidence_verified, decision.evidence_mismatches, decision.evidence_unverifiable
     ));
     for reason in &decision.reasons {
         lines.push(format!("  reason: {}", sanitize_status_text(reason)));
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/subagent/mod.rs:16:
 //! `AgentSession::prepare_subagent()` / `AgentSession::resume_subagent()`。

 pub mod canonical_tool;
-pub mod nested_scope;
 pub mod isolation;
+pub mod nested_scope;
 pub mod permissions;
 pub mod result;
 pub mod runner;
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/subagent/mod.rs:43:
     ownership_record_path, repository_root, sweep_ownership_records,
     sweep_ownership_records_with_keep, workspace_has_changes, workspace_has_ownership_record,
 };
+pub use nested_scope::NestedToolScope;
 pub use permissions::{
     SubagentApprovalMode, SubagentPermissionContext, SubagentPermissionDecision, stricter_mode,
 };
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/subagent/mod.rs:64:
     SUBAGENT_LINK_CUSTOM_TYPE, SUBAGENT_SPAWNED_CUSTOM_TYPE, SubagentLink, SubagentTranscript,
     TranscriptError, record_spawn_in_parent,
 };
-pub use nested_scope::NestedToolScope;
 pub use verify::{
     EvidenceVerdict, EvidenceVerification, WorkAcceptanceDecision, WorkVerdict, WorkVerification,
     verify_work,
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/subagent/nested_scope.rs:9:
 use std::collections::{HashMap, HashSet};
 use std::path::PathBuf;
 use std::pin::Pin;
-use std::sync::atomic::{AtomicBool, Ordering};
 use std::sync::Arc;
+use std::sync::atomic::{AtomicBool, Ordering};

 use kiana_agent_core::types::{
     AgentTool, AgentToolError, AgentToolResult, AgentToolUpdateCallback,
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/subagent/nested_scope.rs:59:

     fn permission_denied(tool: &str, reason: impl Into<String>) -> AgentToolError {
         AgentToolError {
-            message: format!("Permission denied for nested tool `{tool}`: {}", reason.into()),
+            message: format!(
+                "Permission denied for nested tool `{tool}`: {}",
+                reason.into()
+            ),
             name: Some("PermissionDenied".to_string()),
             stack: None,
         }
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/subagent/nested_scope.rs:84:
         on_update: Option<AgentToolUpdateCallback>,
     ) -> Pin<
         Box<
-            dyn std::future::Future<
-                    Output = Result<AgentToolResult<JsonValue>, AgentToolError>,
-                > + Send
+            dyn std::future::Future<Output = Result<AgentToolResult<JsonValue>, AgentToolError>>
+                + Send
                 + 'a,
         >,
     > {
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/subagent/nested_scope.rs:162:
     use kiana_permissions::PermissionMode;

     use super::*;
-    use crate::subagent::canonical_tool::{CanonicalToolId, ToolPermissionSet, ToolPattern};
+    use crate::subagent::canonical_tool::{CanonicalToolId, ToolPattern, ToolPermissionSet};
     use crate::subagent::permissions::{SubagentApprovalMode, SubagentPermissionContext};

     struct EchoTool {
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/subagent/runtime.rs:1091:
         );
         // APR-02：批准后的执行阶段记录。dispatch 在工具调用前写，result 在返回后写；
         // 进程在这两步之间崩溃时，恢复路径据此判定 outcome_unknown，不自动重放。
-        let mut approved_execution: Option<(
-            crate::approval_broker::ApprovalBrokerHandle,
-            String,
-        )> = None;
+        let mut approved_execution: Option<(crate::approval_broker::ApprovalBrokerHandle, String)> =
+            None;
         match self.permissions.evaluate(&request) {
             SubagentPermissionDecision::Allow { .. } => {}
             SubagentPermissionDecision::Deny { reason } => {
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/subagent/runtime.rs:1166:
                         if let SubagentPermissionDecision::Deny { reason } =
                             self.permissions.evaluate(&request)
                         {
-                            let message = format!(
-                                "approval re-evaluation denied `{tool_name}`: {reason}"
-                            );
+                            let message =
+                                format!("approval re-evaluation denied `{tool_name}`: {reason}");
                             self.fail(message.clone());
                             return Err(SubagentError::PermissionDenied {
                                 tool: tool_name.to_string(),
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/subagent/runtime.rs:1262:
         })
         .await;
         if let Some((broker, approval_id)) = approved_execution {
-            let status = if result.is_ok() { "succeeded" } else { "failed" };
+            let status = if result.is_ok() {
+                "succeeded"
+            } else {
+                "failed"
+            };
             if let Err(error) = broker.record_execution(
                 &approval_id,
                 "result",
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/subagent/work_store.rs:3175:
         assert_eq!(forked.runs.len(), 1, "runs snapshot is copied");
         assert_eq!(forked.owner_conversation_id, "session-fork");
         for run in forked.runs.values() {
-            assert_eq!(run.work_id, forked.work_id, "forked run must belong to the new Work");
             assert_eq!(
+                run.work_id, forked.work_id,
+                "forked run must belong to the new Work"
+            );
+            assert_eq!(
                 run.parent_session_id, "session-fork",
                 "forked run must belong to the new owner conversation"
             );
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/subagent/work_store.rs:3183:
-            assert_eq!(run.resumed_from, None, "forked runs must not keep a resume anchor");
+            assert_eq!(
+                run.resumed_from, None,
+                "forked runs must not keep a resume anchor"
+            );
         }

         // 运行中的 Work 不能 fork（否则会出现第二个 running 权威）。
Diff in /home/ctyun/code/kiana/crates/kiana-session/src/work_context.rs:827:
         WorkState::Running { .. } => "running",
         WorkState::Terminal { result, .. } => result.terminal.status(),
     };
-    let mut text = work_header_attachment_inner(
-        header,
-        record.work_id,
-        status,
-        &record.request.profile,
-    );
+    let mut text =
+        work_header_attachment_inner(header, record.work_id, status, &record.request.profile);
     append_run_state(&mut text, record);
     text.push_str("</work-context>");
     text
Diff in /home/ctyun/code/kiana/crates/kiana-session/tests/agent_session_tool_orchestration.rs:8:
 use std::sync::{Arc, Mutex};

 use common::*;
-use kiana_permissions::PermissionMode;
 use indexmap::IndexMap;
 use kiana_agent_core::types::{AgentMessage, AgentToolError, BoxFuture};
 use kiana_ai::providers::faux::{
Diff in /home/ctyun/code/kiana/crates/kiana-session/tests/agent_session_tool_orchestration.rs:19:
     PrepareLoadoutFn, ToolDefinitionExecute, ToolExposure, ToolLoadoutChanges,
 };
 use kiana_ext_api::types::ExtensionApi;
+use kiana_permissions::PermissionMode;
 use kiana_session::agent_session::PromptOptions;
 use kiana_session_core::session_manager::SessionEntry;
 use serde_json::json;
Diff in /home/ctyun/code/kiana/crates/kiana-session/tests/agent_session_tool_orchestration.rs:235:
             ..Default::default()
         })
         .await;
-        harness.session.set_permission_mode(PermissionMode::BypassPermissions);
+        harness
+            .session
+            .set_permission_mode(PermissionMode::BypassPermissions);
         harness.session.bind_extensions(Default::default()).await;

         assert_eq!(
Diff in /home/ctyun/code/kiana/crates/kiana-session/tests/base_tools_override_authz.rs:5:

 mod common;

-use std::sync::atomic::{AtomicUsize, Ordering};
 use std::sync::Arc;
+use std::sync::atomic::{AtomicUsize, Ordering};

 use common::*;
 use kiana_agent_core::types::{
Diff in /home/ctyun/code/kiana/crates/kiana-session/tests/base_tools_override_authz.rs:28:
         _params: serde_json::Value,
         _signal: Option<&'a tokio_util::sync::CancellationToken>,
         _on_update: Option<kiana_agent_core::types::AgentToolUpdateCallback>,
-    ) -> BoxFuture<
-        'a,
-        Result<AgentToolResult<serde_json::Value>, AgentToolError>,
-    > {
+    ) -> BoxFuture<'a, Result<AgentToolResult<serde_json::Value>, AgentToolError>> {
         self.calls.fetch_add(1, Ordering::SeqCst);
         Box::pin(async move {
             Ok(AgentToolResult {
Diff in /home/ctyun/code/kiana/crates/kiana-session/tests/base_tools_override_authz.rs:116:
         })
         .await;
         std::fs::write(
-            std::path::Path::new(harness.session.session_manager().get_cwd())
-                .join("inside.txt"),
+            std::path::Path::new(harness.session.session_manager().get_cwd()).join("inside.txt"),
             "visible",
         )
         .expect("fixture");
Diff in /home/ctyun/code/kiana/crates/kiana-session/tests/cross_crate_wiring.rs:10:
 use std::sync::Arc;

 use common::*;
-use kiana_permissions::PermissionMode;
 use indexmap::IndexMap;
 use kiana_ai::providers::faux::{
     FauxAssistantMessageOptions, FauxResponseStep, faux_assistant_message, faux_tool_call,
Diff in /home/ctyun/code/kiana/crates/kiana-session/tests/cross_crate_wiring.rs:20:
     SourceScope, SyntheticSourceInfoOptions, create_synthetic_source_info,
 };
 use kiana_ext_api::system_prompt::Skill;
+use kiana_permissions::PermissionMode;
 use kiana_resources::loader::SkillsResult;
 use kiana_session::agent_session::PromptOptions;
 use kiana_session_core::session_manager::SessionEntry;
Diff in /home/ctyun/code/kiana/crates/kiana-session/tests/cross_crate_wiring.rs:75:
             ..Default::default()
         })
         .await;
-        harness.session.set_permission_mode(PermissionMode::BypassPermissions);
+        harness
+            .session
+            .set_permission_mode(PermissionMode::BypassPermissions);

         assert!(
             harness
Diff in /home/ctyun/code/kiana/crates/kiana-session/tests/subagent_nested_authz.rs:13:
 use kiana_ai::providers::faux::{
     FauxAssistantMessageOptions, FauxResponseStep, faux_assistant_message, faux_tool_call,
 };
-use kiana_ai::types::{
-    JsonObject, JsonValue, StopReason, TextContent, TextKind, UserContentBlock,
-};
+use kiana_ai::types::{JsonObject, JsonValue, StopReason, TextContent, TextKind, UserContentBlock};
 use kiana_ext_api::tool_types::ToolDefinitionExecute;
 use kiana_ext_api::types::ExtensionToolContextApi;
 use kiana_permissions::{PermissionRule, RuleDecision};
Diff in /home/ctyun/code/kiana/crates/kiana-session/tests/subagent_nested_authz.rs:22:
 use kiana_session::agent_definition::builtin_agent_definitions;
-use kiana_session::subagent::{
-    SubagentRuntimeOptions, ToolPattern, ToolSelection, WorkOptions,
-};
+use kiana_session::subagent::{SubagentRuntimeOptions, ToolPattern, ToolSelection, WorkOptions};
 use serde_json::json;

 struct EchoExecute;
Diff in /home/ctyun/code/kiana/crates/kiana-session/tests/subagent_nested_authz.rs:97:
 async fn a_subagent_cannot_use_ctx_execute_tool_to_escape_its_toolset() {
     run(async {
         let harness = create_harness(HarnessOptions {
-            initial_active_tool_names: Some(vec![
-                "nested_probe".to_string(),
-                "echo".to_string(),
-            ]),
+            initial_active_tool_names: Some(vec!["nested_probe".to_string(), "echo".to_string()]),
             extension_factories: vec![factory(|kiana| {
                 let mut echo = simple_tool_definition("echo", "echo", None);
                 echo.execute = Arc::new(EchoExecute);
Diff in /home/ctyun/code/kiana/crates/kiana-session/tests/subagent_nested_authz.rs:113:
         })
         .await;
         // 外层探针工具本身需要一次显式允许；嵌套的 echo 不在 allow 集合中。
-        harness.session.set_permission_rules(vec![PermissionRule::tool(
-            "nested_probe",
-            RuleDecision::Allow,
-        )]);
+        harness
+            .session
+            .set_permission_rules(vec![PermissionRule::tool(
+                "nested_probe",
+                RuleDecision::Allow,
+            )]);
         let mut definition = builtin_agent_definitions()
             .into_iter()
             .find(|definition| definition.name == "general-purpose")
Diff in /home/ctyun/code/kiana/crates/kiana-session/tests/subagent_nested_authz.rs:123:
             .expect("general-purpose");
-        definition.tools = Some(ToolSelection::Tools(vec![ToolPattern::new(
-            "nested_probe",
-        )]));
+        definition.tools = Some(ToolSelection::Tools(vec![ToolPattern::new("nested_probe")]));
         definition.disallowed_tools = vec![ToolPattern::new("echo")];

-        harness.set_responses(vec![tool_call_message("nested_probe"), faux_text_response("done")]);
+        harness.set_responses(vec![
+            tool_call_message("nested_probe"),
+            faux_text_response("done"),
+        ]);
         let outcome = harness
             .session
             .spawn_subagent_with_work(
Diff in /home/ctyun/code/kiana/crates/kiana-session/tests/subagent_nested_authz.rs:156:
 async fn an_allowed_nested_tool_still_executes() {
     run(async {
         let harness = create_harness(HarnessOptions {
-            initial_active_tool_names: Some(vec![
-                "nested_probe".to_string(),
-                "echo".to_string(),
-            ]),
+            initial_active_tool_names: Some(vec!["nested_probe".to_string(), "echo".to_string()]),
             extension_factories: vec![factory(|kiana| {
                 let mut echo = simple_tool_definition("echo", "echo", None);
                 echo.execute = Arc::new(EchoExecute);
Diff in /home/ctyun/code/kiana/crates/kiana-session/tests/subagent_nested_authz.rs:184:
             ToolPattern::new("echo"),
         ]));

-        harness.set_responses(vec![tool_call_message("nested_probe"), faux_text_response("done")]);
+        harness.set_responses(vec![
+            tool_call_message("nested_probe"),
+            faux_text_response("done"),
+        ]);
         let outcome = harness
             .session
             .spawn_subagent_with_work(
```

</details>

<details>
<summary><code>cargo clippy -p kiana-config</code>（退出码 0）</summary>

```text
warning: doc list item without indentation
   --> crates/kiana-telemetry/src/timsort.rs:516:5
    |
516 | ///    任何一侧被裁空就说明合并已经完成，直接返回。两次裁剪同时给出了后面
    |     ^^^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
    = note: `#[warn(clippy::doc_lazy_continuation)]` on by default
help: indent this line
    |
516 | ///      任何一侧被裁空就说明合并已经完成，直接返回。两次裁剪同时给出了后面
    |        ++

warning: doc list item without indentation
   --> crates/kiana-telemetry/src/timsort.rs:517:5
    |
517 | ///    `merge_low`/`merge_high` 依赖的两个边界事实：剩余 A 的首元素 `>` B 的首元素，
    |     ^^^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
517 | ///      `merge_low`/`merge_high` 依赖的两个边界事实：剩余 A 的首元素 `>` B 的首元素，
    |        ++

warning: doc list item without indentation
   --> crates/kiana-telemetry/src/timsort.rs:518:5
    |
518 | ///    剩余 B 的末元素 `<` A 的末元素。相等元素在两次裁剪中的取舍（A 用上界、B 用下界）
    |     ^^^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
518 | ///      剩余 B 的末元素 `<` A 的末元素。相等元素在两次裁剪中的取舍（A 用上界、B 用下界）
    |        ++

warning: doc list item without indentation
   --> crates/kiana-telemetry/src/timsort.rs:519:5
    |
519 | ///    也是稳定性的来源之一。
    |     ^^^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
519 | ///      也是稳定性的来源之一。
    |        ++

warning: `kiana-telemetry` (lib) generated 4 warnings
warning: doc list item without indentation
   --> crates/kiana-ai/src/api/openai_completions.rs:711:5
    |
711 | /// 未知 `type` 与非对象一律返回 `false`；校验失败的元素会被流式循环直接跳过。
    |     ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
    = note: `#[warn(clippy::doc_lazy_continuation)]` on by default
help: indent this line
    |
711 | ///   未知 `type` 与非对象一律返回 `false`；校验失败的元素会被流式循环直接跳过。
    |     ++

warning: doc list item without indentation
    --> crates/kiana-ai/src/api/openai_completions.rs:2149:5
     |
2149 | /// 任一步不满足就保持本地 `calculate_cost` 的结果，不报错。
     |     ^
     |
     = help: if this is supposed to be its own paragraph, add a blank line
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
     |
2149 | ///   任一步不满足就保持本地 `calculate_cost` 的结果，不报错。
     |     ++

warning: this `impl` can be derived
   --> crates/kiana-ai/src/providers/mock.rs:156:1
    |
156 | / impl Default for MockResponse {
157 | |     fn default() -> Self {
158 | |         MockResponse {
159 | |             content: Vec::new(),
...   |
165 | | }
    | |_^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#derivable_impls
    = note: `#[warn(clippy::derivable_impls)]` on by default
help: replace the manual implementation with a derive attribute
    |
145 + #[derive(Default)]
146 | pub struct MockResponse {
    |

warning: this `impl` can be derived
  --> crates/kiana-ai/src/request_policy/capabilities.rs:84:1
   |
84 | / impl Default for ModelOperation {
85 | |     fn default() -> Self {
86 | |         ModelOperation::Language
87 | |     }
88 | | }
   | |_^
   |
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#derivable_impls
help: replace the manual implementation with a derive attribute and mark the default variant
   |
31 + #[derive(Default)]
32 | pub enum ModelOperation {
33 |     /// 文本/多模态对话。
34 ~     #[default]
35 ~     Language,
   |

warning: doc list item without indentation
  --> crates/kiana-ai/src/utils/sleep.rs:14:5
   |
14 | //! `utils/retry.rs` 的退避**不**复用这里的 `sleep`：那边需要忽略取消原因、返回一个
   |     ^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
14 | //!   `utils/retry.rs` 的退避**不**复用这里的 `sleep`：那边需要忽略取消原因、返回一个
   |     ++

warning: doc list item without indentation
  --> crates/kiana-ai/src/utils/sleep.rs:15:5
   |
15 | //! 轻量的内部错误（见 `sleep_with_abort`），与 TS 的 `RetrySleepAbortError` 对应。
   |     ^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
15 | //!   轻量的内部错误（见 `sleep_with_abort`），与 TS 的 `RetrySleepAbortError` 对应。
   |     ++

warning: doc list item without indentation
   --> crates/kiana-ai/src/utils/streaming_json.rs:372:5
    |
372 | /// 入口接收 `Option<&str>` 并返回 `ParsedToolCallArguments`，本函数只是它在本模块的
    |     ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
372 | ///   入口接收 `Option<&str>` 并返回 `ParsedToolCallArguments`，本函数只是它在本模块的
    |     ++

warning: doc list item without indentation
   --> crates/kiana-ai/src/utils/streaming_json.rs:373:5
    |
373 | /// 公开薄包装（TS 的 `streaming-json.ts` 也从 `json-parse.ts` 引入同名函数）。
    |     ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
373 | ///   公开薄包装（TS 的 `streaming-json.ts` 也从 `json-parse.ts` 引入同名函数）。
    |     ++

warning: `kiana-ai` (lib) generated 8 warnings (run `cargo clippy --fix --lib -p kiana-ai -- ` to apply 2 suggestions)
warning: very complex type used. Consider factoring parts into `type` definitions
   --> crates/kiana-tui/src/tui.rs:957:36
    |
957 |     fn with_children(&mut self, f: &mut dyn FnMut(&mut Vec<Box<dyn Component>>)) {
    |                                    ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#type_complexity
    = note: `#[warn(clippy::type_complexity)]` on by default

warning: `kiana-tui` (lib) generated 1 warning
warning: consider using `sort_by_key`
   --> crates/kiana-core/src/file_read_cache.rs:162:9
    |
162 |         snapshots.sort_by(|left, right| right.captured_at_ms.cmp(&left.captured_at_ms));
    |         ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#unnecessary_sort_by
    = note: `#[warn(clippy::unnecessary_sort_by)]` on by default
help: try
    |
162 -         snapshots.sort_by(|left, right| right.captured_at_ms.cmp(&left.captured_at_ms));
162 +         snapshots.sort_by_key(|left| std::cmp::Reverse(left.captured_at_ms));
    |

warning: doc list item without indentation
   --> crates/kiana-core/src/git.rs:787:5
    |
787 | /// 任一形态下只要 `@` 左侧或右侧为空、或 `Url::parse` 失败，就原样返回且
    |     ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
    = note: `#[warn(clippy::doc_lazy_continuation)]` on by default
help: indent this line
    |
787 | ///    任一形态下只要 `@` 左侧或右侧为空、或 `Url::parse` 失败，就原样返回且
    |     +++

warning: doc list item without indentation
   --> crates/kiana-core/src/git.rs:788:5
    |
788 | /// `ref` 为 `None`。
    |     ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
788 | ///    `ref` 为 `None`。
    |     +++

warning: doc list item without indentation
    --> crates/kiana-core/src/mcp_servers.rs:1312:5
     |
1312 | /// 逐项、`enabled`、`description`、`timeout`）→ 5. `type: "sse"` 直接拒绝 →
     |     ^
     |
     = help: if this is supposed to be its own paragraph, add a blank line
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
     |
1312 | ///    逐项、`enabled`、`description`、`timeout`）→ 5. `type: "sse"` 直接拒绝 →
     |     +++

warning: `kiana-core` (lib) generated 4 warnings
warning: this `if` statement can be collapsed
    --> crates/kiana-permissions/src/command.rs:2715:20
     |
2715 |               } else if character == '$' && characters.get(index + 1) == Some(&'(') {
     |  ____________________^
2716 | |                 if let Some((inner, next)) = powershell_parenthesized(&characters, index + 2) {
2717 | |                     substitutions.push(inner);
2718 | |                     index = next;
...    |
2721 | |             }
     | |_____________^
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#collapsible_if
     = note: `#[warn(clippy::collapsible_if)]` on by default
help: collapse nested if block
     |
2715 ~             } else if character == '$' && characters.get(index + 1) == Some(&'(')
2716 ~                 && let Some((inner, next)) = powershell_parenthesized(&characters, index + 2) {
2717 |                     substitutions.push(inner);
2718 |                     index = next;
2719 |                     continue;
2720 ~                 }
     |

warning: this `if` statement can be collapsed
    --> crates/kiana-permissions/src/command.rs:2771:20
     |
2771 |               } else if character == '`' {
     |  ____________________^
2772 | |                 if let Some(next) = characters.get(index + 1) {
2773 | |                     inner.push(*next);
2774 | |                     index += 2;
...    |
2777 | |             }
     | |_____________^
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#collapsible_if
help: collapse nested if block
     |
2771 ~             } else if character == '`'
2772 ~                 && let Some(next) = characters.get(index + 1) {
2773 |                     inner.push(*next);
2774 |                     index += 2;
2775 |                     continue;
2776 ~                 }
     |

warning: this `map_or` can be simplified
   --> crates/kiana-permissions/src/policy.rs:685:32
    |
685 |   ...                   && request
    |  __________________________^
686 | | ...                       .shell
687 | | ...                       .as_ref()
688 | | ...                       .map_or(true, |shell| shell.is_simple())
    | |__________________________________________________________________^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#unnecessary_map_or
    = note: `#[warn(clippy::unnecessary_map_or)]` on by default
help: use `is_none_or` instead
    |
688 -                                 .map_or(true, |shell| shell.is_simple())
688 +                                 .is_none_or(|shell| shell.is_simple())
    |

warning: this `let...else` may be rewritten with the `?` operator
    --> crates/kiana-permissions/src/policy.rs:1174:9
     |
1174 | /         let Some(value) = settings else {
1175 | |             return None;
1176 | |         };
     | |__________^ help: replace it with: `let value = settings?;`
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#question_mark
     = note: `#[warn(clippy::question_mark)]` on by default

warning: manual implementation of `Option::map`
    --> crates/kiana-permissions/src/policy.rs:1250:20
     |
1250 |           let mode = match mode_value {
     |  ____________________^
1251 | |             Some(raw) => Some(PermissionMode::parse(raw).unwrap_or(PermissionMode::Default)),
1252 | |             None => None,
1253 | |         };
     | |_________^ help: try: `mode_value.map(|raw| PermissionMode::parse(raw).unwrap_or(PermissionMode::Default))`
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#manual_map
     = note: `#[warn(clippy::manual_map)]` on by default

warning: this block may be rewritten with the `?` operator
    --> crates/kiana-permissions/src/policy.rs:2097:12
     |
2097 |       } else if let Some(pattern) = object.get("pattern").and_then(serde_json::Value::as_str) {
     |  ____________^
2098 | |         PermissionRule::Tool {
2099 | |             pattern: pattern.to_string(),
2100 | |             decision,
...    |
2104 | |         return None;
2105 | |     };
     | |_____^
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#question_mark
help: replace it with
     |
2097 ~     } else {
2098 +         let pattern = object.get("pattern").and_then(serde_json::Value::as_str)?;
2099 +         PermissionRule::Tool {
2100 +             pattern: pattern.to_string(),
2101 +             decision,
2102 +             reason,
2103 +         }
2104 ~     };
     |

warning: this `if` statement can be collapsed
   --> crates/kiana-permissions/src/request.rs:837:9
    |
837 | /         if let Some((key, _value)) = word.split_once('=') {
838 | |             if is_sensitive_key(key.trim_start_matches('-')) {
839 | |                 output.push(format!("{key}=[redacted]"));
840 | |                 continue;
841 | |             }
842 | |         }
    | |_________^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#collapsible_if
help: collapse nested if block
    |
837 ~         if let Some((key, _value)) = word.split_once('=')
838 ~             && is_sensitive_key(key.trim_start_matches('-')) {
839 |                 output.push(format!("{key}=[redacted]"));
840 |                 continue;
841 ~             }
    |

warning: this `if` statement can be collapsed
   --> crates/kiana-permissions/src/request.rs:843:9
    |
843 | /         if let Some((key, _value)) = word.split_once(':') {
844 | |             if is_sensitive_key(key.trim_start_matches('-')) {
845 | |                 output.push(format!("{key}:[redacted]"));
846 | |                 continue;
847 | |             }
848 | |         }
    | |_________^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#collapsible_if
help: collapse nested if block
    |
843 ~         if let Some((key, _value)) = word.split_once(':')
844 ~             && is_sensitive_key(key.trim_start_matches('-')) {
845 |                 output.push(format!("{key}:[redacted]"));
846 |                 continue;
847 ~             }
    |

warning: this `if` statement can be collapsed
    --> crates/kiana-permissions/src/shell.rs:1405:20
     |
1405 |               } else if character == '`' {
     |  ____________________^
1406 | |                 if let Some(next) = characters.get(index + 1) {
1407 | |                     current.push(*next);
1408 | |                     index += 2;
...    |
1411 | |             }
     | |_____________^
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#collapsible_if
help: collapse nested if block
     |
1405 ~             } else if character == '`'
1406 ~                 && let Some(next) = characters.get(index + 1) {
1407 |                     current.push(*next);
1408 |                     index += 2;
1409 |                     continue;
1410 ~                 }
     |

warning: large size difference between variants
   --> crates/kiana-session-core/src/recovery.rs:224:1
    |
224 | /   pub enum RecoveryContinuation {
225 | |       /// `InterruptedPrompt`：把尾部 user 原样重放一次。
226 | | /     ReplayUser {
227 | | |         /// 尾部 user 的条目 id；调用方用它做去重（同一个 id 只允许重放一次）。
228 | | |         entry_id: String,
229 | | |         /// 原消息。
230 | | |         message: AgentMessage,
231 | | |     },
    | | |_____- the largest variant contains at least 616 bytes
232 | |       /// `InterruptedTurn`：把合成的 failed tool result 作为下一轮输入。
233 | | /     SyntheticToolResults {
234 | | |         /// 合成结果（顺序与悬挂调用一致）。
235 | | |         messages: Vec<AgentMessage>,
236 | | |     },
    | | |_____- the second-largest variant contains at least 24 bytes
237 | |   }
    | |___^ the entire enum is at least 616 bytes
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#large_enum_variant
    = note: `#[warn(clippy::large_enum_variant)]` on by default
help: consider boxing the large fields or introducing indirection in some other way to reduce the total size of the enum
    |
230 -         message: AgentMessage,
230 +         message: Box<AgentMessage>,
    |

warning: doc list item without indentation
    --> crates/kiana-session-core/src/session_manager.rs:5059:9
     |
5059 |     /// 持久化时先递归创建 `session_dir`；`cwd`、`session_dir` 在这里统一归一化。
     |         ^
     |
     = help: if this is supposed to be its own paragraph, add a blank line
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
     = note: `#[warn(clippy::doc_lazy_continuation)]` on by default
help: indent this line
     |
5059 |     ///    持久化时先递归创建 `session_dir`；`cwd`、`session_dir` 在这里统一归一化。
     |         +++

warning: doc list item without indentation
    --> crates/kiana-session-core/src/session_manager.rs:6493:9
     |
6493 |     /// 目标角色是 assistant/toolResult 且替换内容是字符串时，追加前就转成单个 text 块；
     |         ^
     |
     = help: if this is supposed to be its own paragraph, add a blank line
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
     |
6493 |     ///    目标角色是 assistant/toolResult 且替换内容是字符串时，追加前就转成单个 text 块；
     |         +++

warning: doc list item without indentation
    --> crates/kiana-session-core/src/session_manager.rs:6494:9
     |
6494 |     /// 投影侧对导入的旧数据做同样的转换。
     |         ^
     |
     = help: if this is supposed to be its own paragraph, add a blank line
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
     |
6494 |     ///    投影侧对导入的旧数据做同样的转换。
     |         +++

warning: `kiana-permissions` (lib) generated 9 warnings (run `cargo clippy --fix --lib -p kiana-permissions -- ` to apply 8 suggestions)
warning: `kiana-session-core` (lib) generated 4 warnings
    Checking kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
warning: doc list item without indentation
  --> crates/kiana-config/src/lib.rs:65:5
   |
65 | //!   引用、scope 与模糊匹配；`composer` 实现 provider 的四层合成；`config_file` 解析
   |     ^^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
   = note: `#[warn(clippy::doc_lazy_continuation)]` on by default
help: indent this line
   |
65 | //!     引用、scope 与模糊匹配；`composer` 实现 provider 的四层合成；`config_file` 解析
   |       ++

warning: doc list item without indentation
  --> crates/kiana-config/src/lib.rs:66:5
   |
66 | //!   JSONC 格式的 models.json；`remote_catalog` 与 `catalog_http` 负责远端目录刷新；
   |     ^^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
66 | //!     JSONC 格式的 models.json；`remote_catalog` 与 `catalog_http` 负责远端目录刷新；
   |       ++

warning: doc list item without indentation
  --> crates/kiana-config/src/lib.rs:67:5
   |
67 | //!   `registry::ModelRegistry` 是暴露给扩展的同步门面；`virtual_models` 只再导出
   |     ^^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
67 | //!     `registry::ModelRegistry` 是暴露给扩展的同步门面；`virtual_models` 只再导出
   |       ++

warning: doc list item without indentation
  --> crates/kiana-config/src/lib.rs:68:5
   |
68 | //!   `kiana-session-core` 的实现。
   |     ^^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
68 | //!     `kiana-session-core` 的实现。
   |       ++

warning: `kiana-config` (lib) generated 4 warnings
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 10.31s
```

</details>

<details>
<summary><code>cargo clippy -p kiana-session</code>（退出码 0）</summary>

```text
warning: doc list item without indentation
   --> crates/kiana-telemetry/src/timsort.rs:516:5
    |
516 | ///    任何一侧被裁空就说明合并已经完成，直接返回。两次裁剪同时给出了后面
    |     ^^^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
    = note: `#[warn(clippy::doc_lazy_continuation)]` on by default
help: indent this line
    |
516 | ///      任何一侧被裁空就说明合并已经完成，直接返回。两次裁剪同时给出了后面
    |        ++

warning: doc list item without indentation
   --> crates/kiana-telemetry/src/timsort.rs:517:5
    |
517 | ///    `merge_low`/`merge_high` 依赖的两个边界事实：剩余 A 的首元素 `>` B 的首元素，
    |     ^^^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
517 | ///      `merge_low`/`merge_high` 依赖的两个边界事实：剩余 A 的首元素 `>` B 的首元素，
    |        ++

warning: doc list item without indentation
   --> crates/kiana-telemetry/src/timsort.rs:518:5
    |
518 | ///    剩余 B 的末元素 `<` A 的末元素。相等元素在两次裁剪中的取舍（A 用上界、B 用下界）
    |     ^^^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
518 | ///      剩余 B 的末元素 `<` A 的末元素。相等元素在两次裁剪中的取舍（A 用上界、B 用下界）
    |        ++

warning: doc list item without indentation
   --> crates/kiana-telemetry/src/timsort.rs:519:5
    |
519 | ///    也是稳定性的来源之一。
    |     ^^^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
519 | ///      也是稳定性的来源之一。
    |        ++

warning: `kiana-telemetry` (lib) generated 4 warnings
warning: doc list item without indentation
   --> crates/kiana-ai/src/api/openai_completions.rs:711:5
    |
711 | /// 未知 `type` 与非对象一律返回 `false`；校验失败的元素会被流式循环直接跳过。
    |     ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
    = note: `#[warn(clippy::doc_lazy_continuation)]` on by default
help: indent this line
    |
711 | ///   未知 `type` 与非对象一律返回 `false`；校验失败的元素会被流式循环直接跳过。
    |     ++

warning: doc list item without indentation
    --> crates/kiana-ai/src/api/openai_completions.rs:2149:5
     |
2149 | /// 任一步不满足就保持本地 `calculate_cost` 的结果，不报错。
     |     ^
     |
     = help: if this is supposed to be its own paragraph, add a blank line
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
     |
2149 | ///   任一步不满足就保持本地 `calculate_cost` 的结果，不报错。
     |     ++

warning: this `impl` can be derived
   --> crates/kiana-ai/src/providers/mock.rs:156:1
    |
156 | / impl Default for MockResponse {
157 | |     fn default() -> Self {
158 | |         MockResponse {
159 | |             content: Vec::new(),
...   |
165 | | }
    | |_^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#derivable_impls
    = note: `#[warn(clippy::derivable_impls)]` on by default
help: replace the manual implementation with a derive attribute
    |
145 + #[derive(Default)]
146 | pub struct MockResponse {
    |

warning: this `impl` can be derived
  --> crates/kiana-ai/src/request_policy/capabilities.rs:84:1
   |
84 | / impl Default for ModelOperation {
85 | |     fn default() -> Self {
86 | |         ModelOperation::Language
87 | |     }
88 | | }
   | |_^
   |
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#derivable_impls
help: replace the manual implementation with a derive attribute and mark the default variant
   |
31 + #[derive(Default)]
32 | pub enum ModelOperation {
33 |     /// 文本/多模态对话。
34 ~     #[default]
35 ~     Language,
   |

warning: doc list item without indentation
  --> crates/kiana-ai/src/utils/sleep.rs:14:5
   |
14 | //! `utils/retry.rs` 的退避**不**复用这里的 `sleep`：那边需要忽略取消原因、返回一个
   |     ^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
14 | //!   `utils/retry.rs` 的退避**不**复用这里的 `sleep`：那边需要忽略取消原因、返回一个
   |     ++

warning: doc list item without indentation
  --> crates/kiana-ai/src/utils/sleep.rs:15:5
   |
15 | //! 轻量的内部错误（见 `sleep_with_abort`），与 TS 的 `RetrySleepAbortError` 对应。
   |     ^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
15 | //!   轻量的内部错误（见 `sleep_with_abort`），与 TS 的 `RetrySleepAbortError` 对应。
   |     ++

warning: doc list item without indentation
   --> crates/kiana-ai/src/utils/streaming_json.rs:372:5
    |
372 | /// 入口接收 `Option<&str>` 并返回 `ParsedToolCallArguments`，本函数只是它在本模块的
    |     ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
372 | ///   入口接收 `Option<&str>` 并返回 `ParsedToolCallArguments`，本函数只是它在本模块的
    |     ++

warning: doc list item without indentation
   --> crates/kiana-ai/src/utils/streaming_json.rs:373:5
    |
373 | /// 公开薄包装（TS 的 `streaming-json.ts` 也从 `json-parse.ts` 引入同名函数）。
    |     ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
373 | ///   公开薄包装（TS 的 `streaming-json.ts` 也从 `json-parse.ts` 引入同名函数）。
    |     ++

warning: `kiana-ai` (lib) generated 8 warnings (run `cargo clippy --fix --lib -p kiana-ai -- ` to apply 2 suggestions)
warning: very complex type used. Consider factoring parts into `type` definitions
   --> crates/kiana-tui/src/tui.rs:957:36
    |
957 |     fn with_children(&mut self, f: &mut dyn FnMut(&mut Vec<Box<dyn Component>>)) {
    |                                    ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#type_complexity
    = note: `#[warn(clippy::type_complexity)]` on by default

warning: `kiana-tui` (lib) generated 1 warning
warning: consider using `sort_by_key`
   --> crates/kiana-core/src/file_read_cache.rs:162:9
    |
162 |         snapshots.sort_by(|left, right| right.captured_at_ms.cmp(&left.captured_at_ms));
    |         ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#unnecessary_sort_by
    = note: `#[warn(clippy::unnecessary_sort_by)]` on by default
help: try
    |
162 -         snapshots.sort_by(|left, right| right.captured_at_ms.cmp(&left.captured_at_ms));
162 +         snapshots.sort_by_key(|left| std::cmp::Reverse(left.captured_at_ms));
    |

warning: doc list item without indentation
   --> crates/kiana-core/src/git.rs:787:5
    |
787 | /// 任一形态下只要 `@` 左侧或右侧为空、或 `Url::parse` 失败，就原样返回且
    |     ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
    = note: `#[warn(clippy::doc_lazy_continuation)]` on by default
help: indent this line
    |
787 | ///    任一形态下只要 `@` 左侧或右侧为空、或 `Url::parse` 失败，就原样返回且
    |     +++

warning: doc list item without indentation
   --> crates/kiana-core/src/git.rs:788:5
    |
788 | /// `ref` 为 `None`。
    |     ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
788 | ///    `ref` 为 `None`。
    |     +++

warning: doc list item without indentation
    --> crates/kiana-core/src/mcp_servers.rs:1312:5
     |
1312 | /// 逐项、`enabled`、`description`、`timeout`）→ 5. `type: "sse"` 直接拒绝 →
     |     ^
     |
     = help: if this is supposed to be its own paragraph, add a blank line
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
     |
1312 | ///    逐项、`enabled`、`description`、`timeout`）→ 5. `type: "sse"` 直接拒绝 →
     |     +++

warning: `kiana-core` (lib) generated 4 warnings
warning: large size difference between variants
   --> crates/kiana-session-core/src/recovery.rs:224:1
    |
224 | /   pub enum RecoveryContinuation {
225 | |       /// `InterruptedPrompt`：把尾部 user 原样重放一次。
226 | | /     ReplayUser {
227 | | |         /// 尾部 user 的条目 id；调用方用它做去重（同一个 id 只允许重放一次）。
228 | | |         entry_id: String,
229 | | |         /// 原消息。
230 | | |         message: AgentMessage,
231 | | |     },
    | | |_____- the largest variant contains at least 616 bytes
232 | |       /// `InterruptedTurn`：把合成的 failed tool result 作为下一轮输入。
233 | | /     SyntheticToolResults {
234 | | |         /// 合成结果（顺序与悬挂调用一致）。
235 | | |         messages: Vec<AgentMessage>,
236 | | |     },
    | | |_____- the second-largest variant contains at least 24 bytes
237 | |   }
    | |___^ the entire enum is at least 616 bytes
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#large_enum_variant
    = note: `#[warn(clippy::large_enum_variant)]` on by default
help: consider boxing the large fields or introducing indirection in some other way to reduce the total size of the enum
    |
230 -         message: AgentMessage,
230 +         message: Box<AgentMessage>,
    |

warning: doc list item without indentation
    --> crates/kiana-session-core/src/session_manager.rs:5059:9
     |
5059 |     /// 持久化时先递归创建 `session_dir`；`cwd`、`session_dir` 在这里统一归一化。
     |         ^
     |
     = help: if this is supposed to be its own paragraph, add a blank line
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
     = note: `#[warn(clippy::doc_lazy_continuation)]` on by default
help: indent this line
     |
5059 |     ///    持久化时先递归创建 `session_dir`；`cwd`、`session_dir` 在这里统一归一化。
     |         +++

warning: doc list item without indentation
    --> crates/kiana-session-core/src/session_manager.rs:6493:9
     |
6493 |     /// 目标角色是 assistant/toolResult 且替换内容是字符串时，追加前就转成单个 text 块；
     |         ^
     |
     = help: if this is supposed to be its own paragraph, add a blank line
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
     |
6493 |     ///    目标角色是 assistant/toolResult 且替换内容是字符串时，追加前就转成单个 text 块；
     |         +++

warning: doc list item without indentation
    --> crates/kiana-session-core/src/session_manager.rs:6494:9
     |
6494 |     /// 投影侧对导入的旧数据做同样的转换。
     |         ^
     |
     = help: if this is supposed to be its own paragraph, add a blank line
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
     |
6494 |     ///    投影侧对导入的旧数据做同样的转换。
     |         +++

warning: this `if` statement can be collapsed
    --> crates/kiana-permissions/src/command.rs:2715:20
     |
2715 |               } else if character == '$' && characters.get(index + 1) == Some(&'(') {
     |  ____________________^
2716 | |                 if let Some((inner, next)) = powershell_parenthesized(&characters, index + 2) {
2717 | |                     substitutions.push(inner);
2718 | |                     index = next;
...    |
2721 | |             }
     | |_____________^
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#collapsible_if
     = note: `#[warn(clippy::collapsible_if)]` on by default
help: collapse nested if block
     |
2715 ~             } else if character == '$' && characters.get(index + 1) == Some(&'(')
2716 ~                 && let Some((inner, next)) = powershell_parenthesized(&characters, index + 2) {
2717 |                     substitutions.push(inner);
2718 |                     index = next;
2719 |                     continue;
2720 ~                 }
     |

warning: this `if` statement can be collapsed
    --> crates/kiana-permissions/src/command.rs:2771:20
     |
2771 |               } else if character == '`' {
     |  ____________________^
2772 | |                 if let Some(next) = characters.get(index + 1) {
2773 | |                     inner.push(*next);
2774 | |                     index += 2;
...    |
2777 | |             }
     | |_____________^
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#collapsible_if
help: collapse nested if block
     |
2771 ~             } else if character == '`'
2772 ~                 && let Some(next) = characters.get(index + 1) {
2773 |                     inner.push(*next);
2774 |                     index += 2;
2775 |                     continue;
2776 ~                 }
     |

warning: this `map_or` can be simplified
   --> crates/kiana-permissions/src/policy.rs:685:32
    |
685 |   ...                   && request
    |  __________________________^
686 | | ...                       .shell
687 | | ...                       .as_ref()
688 | | ...                       .map_or(true, |shell| shell.is_simple())
    | |__________________________________________________________________^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#unnecessary_map_or
    = note: `#[warn(clippy::unnecessary_map_or)]` on by default
help: use `is_none_or` instead
    |
688 -                                 .map_or(true, |shell| shell.is_simple())
688 +                                 .is_none_or(|shell| shell.is_simple())
    |

warning: this `let...else` may be rewritten with the `?` operator
    --> crates/kiana-permissions/src/policy.rs:1174:9
     |
1174 | /         let Some(value) = settings else {
1175 | |             return None;
1176 | |         };
     | |__________^ help: replace it with: `let value = settings?;`
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#question_mark
     = note: `#[warn(clippy::question_mark)]` on by default

warning: manual implementation of `Option::map`
    --> crates/kiana-permissions/src/policy.rs:1250:20
     |
1250 |           let mode = match mode_value {
     |  ____________________^
1251 | |             Some(raw) => Some(PermissionMode::parse(raw).unwrap_or(PermissionMode::Default)),
1252 | |             None => None,
1253 | |         };
     | |_________^ help: try: `mode_value.map(|raw| PermissionMode::parse(raw).unwrap_or(PermissionMode::Default))`
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#manual_map
     = note: `#[warn(clippy::manual_map)]` on by default

warning: this block may be rewritten with the `?` operator
    --> crates/kiana-permissions/src/policy.rs:2097:12
     |
2097 |       } else if let Some(pattern) = object.get("pattern").and_then(serde_json::Value::as_str) {
     |  ____________^
2098 | |         PermissionRule::Tool {
2099 | |             pattern: pattern.to_string(),
2100 | |             decision,
...    |
2104 | |         return None;
2105 | |     };
     | |_____^
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#question_mark
help: replace it with
     |
2097 ~     } else {
2098 +         let pattern = object.get("pattern").and_then(serde_json::Value::as_str)?;
2099 +         PermissionRule::Tool {
2100 +             pattern: pattern.to_string(),
2101 +             decision,
2102 +             reason,
2103 +         }
2104 ~     };
     |

warning: this `if` statement can be collapsed
   --> crates/kiana-permissions/src/request.rs:837:9
    |
837 | /         if let Some((key, _value)) = word.split_once('=') {
838 | |             if is_sensitive_key(key.trim_start_matches('-')) {
839 | |                 output.push(format!("{key}=[redacted]"));
840 | |                 continue;
841 | |             }
842 | |         }
    | |_________^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#collapsible_if
help: collapse nested if block
    |
837 ~         if let Some((key, _value)) = word.split_once('=')
838 ~             && is_sensitive_key(key.trim_start_matches('-')) {
839 |                 output.push(format!("{key}=[redacted]"));
840 |                 continue;
841 ~             }
    |

warning: this `if` statement can be collapsed
   --> crates/kiana-permissions/src/request.rs:843:9
    |
843 | /         if let Some((key, _value)) = word.split_once(':') {
844 | |             if is_sensitive_key(key.trim_start_matches('-')) {
845 | |                 output.push(format!("{key}:[redacted]"));
846 | |                 continue;
847 | |             }
848 | |         }
    | |_________^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#collapsible_if
help: collapse nested if block
    |
843 ~         if let Some((key, _value)) = word.split_once(':')
844 ~             && is_sensitive_key(key.trim_start_matches('-')) {
845 |                 output.push(format!("{key}:[redacted]"));
846 |                 continue;
847 ~             }
    |

warning: this `if` statement can be collapsed
    --> crates/kiana-permissions/src/shell.rs:1405:20
     |
1405 |               } else if character == '`' {
     |  ____________________^
1406 | |                 if let Some(next) = characters.get(index + 1) {
1407 | |                     current.push(*next);
1408 | |                     index += 2;
...    |
1411 | |             }
     | |_____________^
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#collapsible_if
help: collapse nested if block
     |
1405 ~             } else if character == '`'
1406 ~                 && let Some(next) = characters.get(index + 1) {
1407 |                     current.push(*next);
1408 |                     index += 2;
1409 |                     continue;
1410 ~                 }
     |

warning: `kiana-session-core` (lib) generated 4 warnings
warning: `kiana-permissions` (lib) generated 9 warnings (run `cargo clippy --fix --lib -p kiana-permissions -- ` to apply 8 suggestions)
    Checking kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
warning: this `if` statement can be collapsed
   --> crates/kiana-compaction/src/pruning.rs:394:17
    |
394 | /                 if let Some(path) = call.and_then(read_path_from_call) {
395 | |                     if path.starts_with("skill://")
396 | |                         || (path.contains("/skills/") && path.ends_with("SKILL.md"))
...   |
400 | |                 }
    | |_________________^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#collapsible_if
    = note: `#[warn(clippy::collapsible_if)]` on by default
help: collapse nested if block
    |
394 ~                 if let Some(path) = call.and_then(read_path_from_call)
395 ~                     && (path.starts_with("skill://")
396 ~                         || (path.contains("/skills/") && path.ends_with("SKILL.md")))
397 |                     {
398 |                         return true;
399 ~                     }
    |

warning: this `if` can be collapsed into the outer `match`
   --> crates/kiana-compaction/src/pruning.rs:896:17
    |
896 | /                 if !known_calls.contains(&result.tool_call_id) {
897 | |                     violations.push(format!(
898 | |                         "tool result references unknown tool call {}",
899 | |                         result.tool_call_id
900 | |                     ));
901 | |                 }
    | |_________________^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#collapsible_match
    = note: `#[warn(clippy::collapsible_match)]` on by default
help: collapse nested if block
    |
895 ~             AgentMessage::Standard(Message::ToolResult(result))
896 ~                 if !known_calls.contains(&result.tool_call_id) => {
897 |                     violations.push(format!(
...
900 |                     ));
901 ~                 }
    |

warning: consider using `sort_by_key`
   --> crates/kiana-compaction/src/recovery.rs:242:5
    |
242 |     skills.sort_by(|left, right| right.called_at_ms.cmp(&left.called_at_ms));
    |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#unnecessary_sort_by
    = note: `#[warn(clippy::unnecessary_sort_by)]` on by default
help: try
    |
242 -     skills.sort_by(|left, right| right.called_at_ms.cmp(&left.called_at_ms));
242 +     skills.sort_by_key(|left| std::cmp::Reverse(left.called_at_ms));
    |

warning: calling `push_str()` using a single-character string literal
   --> crates/kiana-compaction/src/recovery.rs:389:17
    |
389 |                 text.push_str("\n");
    |                 ^^^^^^^^^^^^^^^^^^^ help: consider using `push` with a character literal: `text.push('\n')`
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#single_char_add_str
    = note: `#[warn(clippy::single_char_add_str)]` on by default

warning: consider using `sort_by_key`
   --> crates/kiana-compaction/src/recovery.rs:460:5
    |
460 |     deduped.sort_by(|left, right| right.captured_at_ms.cmp(&left.captured_at_ms));
    |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#unnecessary_sort_by
help: try
    |
460 -     deduped.sort_by(|left, right| right.captured_at_ms.cmp(&left.captured_at_ms));
460 +     deduped.sort_by_key(|left| std::cmp::Reverse(left.captured_at_ms));
    |

warning: consider using `sort_by_key`
   --> crates/kiana-compaction/src/recovery.rs:530:5
    |
530 |     deduped.sort_by(|left, right| right.called_at_ms.cmp(&left.called_at_ms));
    |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#unnecessary_sort_by
help: try
    |
530 -     deduped.sort_by(|left, right| right.called_at_ms.cmp(&left.called_at_ms));
530 +     deduped.sort_by_key(|left| std::cmp::Reverse(left.called_at_ms));
    |

warning: `kiana-compaction` (lib) generated 6 warnings (run `cargo clippy --fix --lib -p kiana-compaction -- ` to apply 3 suggestions)
warning: doc list item without indentation
  --> crates/kiana-durable/src/harness/telemetry.rs:18:5
   |
18 | //! 因此改名/改取值时必须同步改所有发射点与测试：指标查找会 panic，事件与属性则不会在本
   |     ^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
   = note: `#[warn(clippy::doc_lazy_continuation)]` on by default
help: indent this line
   |
18 | //!   因此改名/改取值时必须同步改所有发射点与测试：指标查找会 panic，事件与属性则不会在本
   |     ++

warning: doc list item without indentation
  --> crates/kiana-durable/src/harness/telemetry.rs:19:5
   |
19 | //! crate 的运行时被校验发现。
   |     ^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
19 | //!   crate 的运行时被校验发现。
   |     ++

warning: doc list item overindented
  --> crates/kiana-durable/src/tools/edit.rs:22:5
   |
22 | //!    写入之前，磁盘内容保持不变。
   |     ^^^ help: try using `  ` (2 spaces)
   |
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_overindented_list_items
   = note: `#[warn(clippy::doc_overindented_list_items)]` on by default

warning: doc list item overindented
  --> crates/kiana-durable/src/tools/edit.rs:24:5
   |
24 | //!    `Operation aborted`。`tests/tools.rs` 的
   |     ^^^ help: try using `  ` (2 spaces)
   |
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_overindented_list_items

warning: doc list item overindented
  --> crates/kiana-durable/src/tools/edit.rs:25:5
   |
25 | //!    `keeps_the_mutation_queue_locked_until_an_aborted_edit_write_settles` 依赖该行为，
   |     ^^^ help: try using `  ` (2 spaces)
   |
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_overindented_list_items

warning: doc list item overindented
  --> crates/kiana-durable/src/tools/edit.rs:26:5
   |
26 | //!    也依赖队列锁一直持有到写完成。
   |     ^^^ help: try using `  ` (2 spaces)
   |
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_overindented_list_items

warning: doc list item overindented
  --> crates/kiana-durable/src/tools/edit.rs:33:5
   |
33 | //!    `firstChangedLine`。
   |     ^^^ help: try using `  ` (2 spaces)
   |
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_overindented_list_items

warning: `kiana-durable` (lib) generated 7 warnings
warning: doc list item without indentation
  --> crates/kiana-config/src/lib.rs:65:5
   |
65 | //!   引用、scope 与模糊匹配；`composer` 实现 provider 的四层合成；`config_file` 解析
   |     ^^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
   = note: `#[warn(clippy::doc_lazy_continuation)]` on by default
help: indent this line
   |
65 | //!     引用、scope 与模糊匹配；`composer` 实现 provider 的四层合成；`config_file` 解析
   |       ++

warning: doc list item without indentation
  --> crates/kiana-config/src/lib.rs:66:5
   |
66 | //!   JSONC 格式的 models.json；`remote_catalog` 与 `catalog_http` 负责远端目录刷新；
   |     ^^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
66 | //!     JSONC 格式的 models.json；`remote_catalog` 与 `catalog_http` 负责远端目录刷新；
   |       ++

warning: doc list item without indentation
  --> crates/kiana-config/src/lib.rs:67:5
   |
67 | //!   `registry::ModelRegistry` 是暴露给扩展的同步门面；`virtual_models` 只再导出
   |     ^^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
67 | //!     `registry::ModelRegistry` 是暴露给扩展的同步门面；`virtual_models` 只再导出
   |       ++

warning: doc list item without indentation
  --> crates/kiana-config/src/lib.rs:68:5
   |
68 | //!   `kiana-session-core` 的实现。
   |     ^^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
68 | //!     `kiana-session-core` 的实现。
   |       ++

warning: `kiana-config` (lib) generated 4 warnings
    Checking kiana-theme v0.1.0 (/home/ctyun/code/kiana/crates/kiana-theme)
    Checking kiana-ext-api v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ext-api)
    Checking kiana-ui-kit v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ui-kit)
    Checking kiana-tools v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tools)
    Checking kiana-export v0.1.0 (/home/ctyun/code/kiana/crates/kiana-export)
    Checking kiana-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-extensions)
warning: initializer for `thread_local` value can be made `const`
    --> crates/kiana-extensions/src/ui/mod.rs:6698:58
     |
6698 |     static SYNC_PROVIDER_ORDER: RefCell<VecDeque<u64>> = RefCell::new(VecDeque::new());
     |                                                          ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^ help: replace with: `const { RefCell::new(VecDeque::new()) }`
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#missing_const_for_thread_local
     = note: `#[warn(clippy::missing_const_for_thread_local)]` on by default

warning: unnecessary closure used to substitute value for `Option::None`
    --> crates/kiana-extensions/src/virtual_modules.rs:2264:24
     |
2264 |     let nested_scope = crate::runner::current_nested_tool_scope().or_else(|| entry.nested_scope);
     |                        ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#unnecessary_lazy_evaluations
     = note: `#[warn(clippy::unnecessary_lazy_evaluations)]` on by default
help: use `or` instead
     |
2264 -     let nested_scope = crate::runner::current_nested_tool_scope().or_else(|| entry.nested_scope);
2264 +     let nested_scope = crate::runner::current_nested_tool_scope().or(entry.nested_scope);
     |

warning: unnecessary closure used to substitute value for `Option::None`
    --> crates/kiana-extensions/src/virtual_modules.rs:2265:24
     |
2265 |     let cwd_override = crate::runner::current_cwd_override().or_else(|| entry.cwd_override);
     |                        ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#unnecessary_lazy_evaluations
help: use `or` instead
     |
2265 -     let cwd_override = crate::runner::current_cwd_override().or_else(|| entry.cwd_override);
2265 +     let cwd_override = crate::runner::current_cwd_override().or(entry.cwd_override);
     |

warning: `kiana-extensions` (lib) generated 3 warnings (run `cargo clippy --fix --lib -p kiana-extensions -- ` to apply 3 suggestions)
    Checking kiana-resources v0.1.0 (/home/ctyun/code/kiana/crates/kiana-resources)
warning: doc list item without indentation
  --> crates/kiana-resources/src/package/mod.rs:44:5
   |
44 | //! 累积器对同一路径“首次写入胜出”，因此这个阶段顺序就是资源优先级；最终列表顺序另由
   |     ^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
   = note: `#[warn(clippy::doc_lazy_continuation)]` on by default
help: indent this line
   |
44 | //!    累积器对同一路径“首次写入胜出”，因此这个阶段顺序就是资源优先级；最终列表顺序另由
   |     +++

warning: doc list item without indentation
  --> crates/kiana-resources/src/package/mod.rs:45:5
   |
45 | //! `resourcePrecedenceRank` 的稳定升序排序与 `canonicalizePath` 去重决定（见
   |     ^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
45 | //!    `resourcePrecedenceRank` 的稳定升序排序与 `canonicalizePath` 去重决定（见
   |     +++

warning: doc list item without indentation
  --> crates/kiana-resources/src/package/mod.rs:46:5
   |
46 | //! `resolve` 子模块与 `spec/ca-resources.md` §0.4 第 1、2 条）。
   |     ^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
46 | //!    `resolve` 子模块与 `spec/ca-resources.md` §0.4 第 1、2 条）。
   |     +++

warning: doc list item without indentation
   --> crates/kiana-resources/src/package/discover.rs:484:5
    |
484 | /// 都没有时返回 `None`，调用方 [`collect_auto_extension_entries`] 把它当作“该目录
    |     ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
484 | ///    都没有时返回 `None`，调用方 [`collect_auto_extension_entries`] 把它当作“该目录
    |     +++

warning: doc list item without indentation
   --> crates/kiana-resources/src/package/discover.rs:485:5
    |
485 | /// 不是扩展包”，继续扫描子目录。
    |     ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
485 | ///    不是扩展包”，继续扫描子目录。
    |     +++

warning: this `if` statement can be collapsed
   --> crates/kiana-resources/src/skills/definition.rs:403:16
    |
403 |           } else if file_type.is_file() {
    |  ________________^
404 | |             if let Ok(relative) = path.strip_prefix(root) {
405 | |                 out.push(relative.to_string_lossy().replace('\\', "/"));
406 | |             }
407 | |         }
    | |_________^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#collapsible_if
    = note: `#[warn(clippy::collapsible_if)]` on by default
help: collapse nested if block
    |
403 ~         } else if file_type.is_file()
404 ~             && let Ok(relative) = path.strip_prefix(root) {
405 |                 out.push(relative.to_string_lossy().replace('\\', "/"));
406 ~             }
    |

warning: doc list item without indentation
  --> crates/kiana-resources/src/skills/discover.rs:22:5
   |
22 | //! 本文件不做同名去重：同一批结果里可以出现同名 `Skill`（来自不同子目录），冲突检测由
   |     ^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
22 | //!   本文件不做同名去重：同一批结果里可以出现同名 `Skill`（来自不同子目录），冲突检测由
   |     ++

warning: doc list item without indentation
  --> crates/kiana-resources/src/skills/discover.rs:23:5
   |
23 | //! `crate::skills::load_skills` 完成。
   |     ^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
23 | //!   `crate::skills::load_skills` 完成。
   |     ++

warning: doc list item without indentation
  --> crates/kiana-resources/src/skills/ignore_match.rs:30:5
   |
30 | //! 两者都会先把模式改写成相对 root 的形式，再调用 [`NpmIgnore::ignores`]；目录路径必须
   |     ^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
30 | //!   两者都会先把模式改写成相对 root 的形式，再调用 [`NpmIgnore::ignores`]；目录路径必须
   |     ++

warning: doc list item without indentation
  --> crates/kiana-resources/src/skills/ignore_match.rs:31:5
   |
31 | //! 带尾随 `/`，这是目录规则能否命中的前提。
   |     ^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
31 | //!   带尾随 `/`，这是目录规则能否命中的前提。
   |     ++

warning: doc list item without indentation
   --> crates/kiana-resources/src/skills/ignore_match.rs:689:5
    |
689 | /// 两种都追加 npm 的结尾断言 `(?=$|\/$)`，随后由 `to_regex_source` 翻译。
    |     ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
689 | ///   两种都追加 npm 的结尾断言 `(?=$|\/$)`，随后由 `to_regex_source` 翻译。
    |     ++

warning: `kiana-resources` (lib) generated 11 warnings (run `cargo clippy --fix --lib -p kiana-resources -- ` to apply 1 suggestion)
    Checking kiana-session v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session)
warning: the `Err`-variant returned from this function is very large
   --> crates/kiana-session/src/agent_session/setup.rs:323:6
    |
323 | ) -> Result<(), kiana_ai::AiError> {
    |      ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^ the `Err`-variant is at least 128 bytes
    |
    = help: try reducing the size of `kiana_ai::AiError`, for example by boxing large elements or replacing it with `Box<kiana_ai::AiError>`
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#result_large_err
    = note: `#[warn(clippy::result_large_err)]` on by default

warning: this `if` statement can be collapsed
   --> crates/kiana-session/src/agent_session/core_init.rs:849:17
    |
849 | /                 if model.provider != kiana_ai::providers::faux::DEFAULT_PROVIDER {
850 | |                     if let Some(core) = lookup_core(core_id) {
851 | |                         let digest =
852 | |                             crate::work_context::wire_digest(&context.as_context().messages);
...   |
858 | |                 }
    | |_________________^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#collapsible_if
    = note: `#[warn(clippy::collapsible_if)]` on by default
help: collapse nested if block
    |
849 ~                 if model.provider != kiana_ai::providers::faux::DEFAULT_PROVIDER
850 ~                     && let Some(core) = lookup_core(core_id) {
851 |                         let digest =
...
856 |                         );
857 ~                     }
    |

warning: struct update has no effect, all the fields in the struct have already been specified
   --> crates/kiana-session/src/agent_session_services.rs:521:11
    |
521 |         ..Default::default()
    |           ^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#needless_update
    = note: `#[warn(clippy::needless_update)]` on by default

warning: this `if` statement can be collapsed
   --> crates/kiana-session/src/subagent/runner.rs:455:9
    |
455 | /         if let AgentMessage::Standard(Message::ToolResult(result)) = message {
456 | |             if call_ids.contains(&result.tool_call_id) {
457 | |                 results_by_id.insert(result.tool_call_id.clone(), result.clone());
458 | |             }
459 | |         }
    | |_________^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#collapsible_if
help: collapse nested if block
    |
455 ~         if let AgentMessage::Standard(Message::ToolResult(result)) = message
456 ~             && call_ids.contains(&result.tool_call_id) {
457 |                 results_by_id.insert(result.tool_call_id.clone(), result.clone());
458 ~             }
    |

warning: field assignment outside of initializer for an instance created with Default::default()
   --> crates/kiana-session/src/subagent/task_tool.rs:255:5
    |
255 |     runtime_options.acceptance_criteria = request.acceptance_criteria.clone();
    |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
note: consider initializing the variable with `subagent::runtime::SubagentRuntimeOptions { acceptance_criteria: request.acceptance_criteria.clone(), ..Default::default() }` and removing relevant reassignments
   --> crates/kiana-session/src/subagent/task_tool.rs:254:5
    |
254 |     let mut runtime_options = crate::subagent::SubagentRuntimeOptions::default();
    |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#field_reassign_with_default
    = note: `#[warn(clippy::field_reassign_with_default)]` on by default

warning: field assignment outside of initializer for an instance created with Default::default()
   --> crates/kiana-session/src/subagent/task_tool.rs:260:5
    |
260 |     work_options.approval = crate::subagent::WorkApproval::Headless;
    |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
note: consider initializing the variable with `subagent::work::WorkOptions { approval: crate::subagent::WorkApproval::Headless, work_id: session.active_work(), acceptance_policy: crate::subagent::WorkAcceptancePolicy::RequirePassed, ..Default::default() }` and removing relevant reassignments
   --> crates/kiana-session/src/subagent/task_tool.rs:256:5
    |
256 |     let mut work_options = WorkOptions::default();
    |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#field_reassign_with_default

warning: called `Iterator::last` on a `DoubleEndedIterator`; this will needlessly iterate the entire iterator
  --> crates/kiana-session/src/work_context.rs:77:5
   |
77 |     entries.iter().filter_map(focus_work_id).last().flatten()
   |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
   |
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#double_ended_iterator_last
   = note: `#[warn(clippy::double_ended_iterator_last)]` on by default
help: try
   |
77 -     entries.iter().filter_map(focus_work_id).last().flatten()
77 +     entries.iter().filter_map(focus_work_id).next_back().flatten()
   |

warning: `kiana-session` (lib) generated 7 warnings (run `cargo clippy --fix --lib -p kiana-session -- ` to apply 3 suggestions)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 54.82s
```

</details>

<details>
<summary><code>git diff --stat</code>（退出码 0）</summary>

```text
 crates/kiana-config/src/settings/audit.rs          |  1 +
 crates/kiana-config/src/settings/mod.rs            | 87 +++++++++++++++++++++-
 crates/kiana-config/src/settings/watch.rs          | 13 ++++
 crates/kiana-config/tests/config_watch.rs          | 74 ++++++++++++++++++
 .../kiana-session/src/agent_session/accessors.rs   |  1 +
 .../src/agent_session/builtin_tools.rs             | 14 ++--
 .../kiana-session/src/agent_session/core_init.rs   | 42 +++++++----
 crates/kiana-session/src/agent_session/hooks.rs    |  4 +-
 crates/kiana-session/src/agent_session/mod.rs      | 22 ++++--
 .../src/agent_session/permissions_api.rs           |  4 +-
 .../src/agent_session/recovery_api.rs              |  2 +-
 .../src/agent_session/session_init.rs              |  1 +
 crates/kiana-session/src/agent_session/types.rs    | 13 ++++
 crates/kiana-session/tests/common/mod.rs           |  1 +
 14 files changed, 244 insertions(+), 35 deletions(-)
```

</details>

## 4. 越界与取舍说明

改动限于任务书的文件清单，留在工作区。

- 事件显式声明序列化名称 `config_changed`，与现有枚举变体的命名方式一致。成功结果的 `block_reason` 为 `None`，序列化时省略 `blockReason`。
- 消费循环在排队和执行 hook 两个阶段都优先响应取消。最后一个 `Core` 释放时也取消同一个令牌，使空闲 watcher 可以立即退出。
- Headless 测试额外检查成功事件的完整 JSON 形状和单次发出，拒绝测试检查 `blockReason` 的协议键名。

## 5. 遗留问题

- 沙箱中的本地 TCP 端口探测返回 `PermissionError: [Errno 1] Operation not permitted`。配置全套测试中，`model_catalog_protocol`、`radius` 和 `remote_catalog_provider` 的 21 项 wiremock 用例仍待在可绑定本地端口的环境验证。
- 本片按约定重载完整文件层。拒绝对当次事件生效，仍保留在磁盘上的内容可能在后续获准事件的全层重载中读入。
- 既有 watcher 会重试注册构造时缺失的父目录。如果文件早于注册创建，热加载会在注册后的下一次文件修改时触发。
- 交互式主题刷新和用户提示由 S7c 验收。

## 6. 工作区状态

```text
 M crates/kiana-config/src/settings/audit.rs
 M crates/kiana-config/src/settings/mod.rs
 M crates/kiana-config/src/settings/watch.rs
 M crates/kiana-config/tests/config_watch.rs
 M crates/kiana-session/src/agent_session/accessors.rs
 M crates/kiana-session/src/agent_session/builtin_tools.rs
 M crates/kiana-session/src/agent_session/core_init.rs
 M crates/kiana-session/src/agent_session/hooks.rs
 M crates/kiana-session/src/agent_session/mod.rs
 M crates/kiana-session/src/agent_session/permissions_api.rs
 M crates/kiana-session/src/agent_session/recovery_api.rs
 M crates/kiana-session/src/agent_session/session_init.rs
 M crates/kiana-session/src/agent_session/types.rs
 M crates/kiana-session/tests/common/mod.rs
?? "Kiana_Work_\345\257\271\350\257\235\350\256\260\345\275\225.md"
?? "Kiana_Work_\350\256\276\350\256\241\346\203\263\346\263\225\346\200\273\350\247\210.md"
?? crates/kiana-session/src/agent_session/config_watch.rs
?? crates/kiana-session/tests/config_reload.rs
?? docs/plans/slices/WP03-S7b_base.txt
?? docs/plans/slices/WP03-S7b_head.md
?? docs/plans/slices/WP03-S7b_result.md
?? docs/plans/slices/WP03-S7b_tail.md
?? docs/plans/slices/WP03-S7b_task.md
```

`git status --short`
