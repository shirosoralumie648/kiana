# W16-S5 整改结果

五项 Hook 整改已实现，五条指定验收命令均已执行。格式、全目标编译、Clippy 和全仓架构复检通过。完整 Nextest 为 131 项通过、11 项因本地 TCP 套接字权限受阻。

## 整改内容

- **HOOK-001 · 审批哈希 v2**。审批使用词典序规范 JSON 和 SHA-256。覆盖 HTTP 请求头和值、去重排序的环境变量白名单（含 `allowed_env_vars`）、Prompt 的 `model`、Command 的 `async` 和 `asyncRewake`，以及各 handler 的超时、`if`、`once`、`enforcement` 和 `on_failure`。相同名称且仅大小写不同的请求头保留相对声明顺序，以反映运行时覆盖规则。纯展示字段 `statusMessage` 排除在哈希外。v1 审批需重新确认，能匹配当前配置的旧摘要会产生版本不匹配诊断。参见 [trust.rs](../../../crates/kiana-hooks/src/trust.rs)。
- **HOOK-002 · Prompt 权限决定**。`ok: true` 仅在 `PermissionRequest` 签发 `Allow`。`PreToolUse` 保持 `Passthrough`，权限层仍处理人工 `Ask`。`ok: false` 按事件定义分别拒绝、提供模型反馈或记录告警。参见 [runner/prompt.rs](../../../crates/kiana-hooks/src/runner/prompt.rs)。
- **HOOK-007 · OAP 失败关闭**。三类 handler 支持 `Advisory` / `Enforcing` 与 `Warn` / `Block`，默认 `Advisory` + `Warn`。启用 `Enforcing` 或 `Block` 后，超时、启动失败、异常退出、HTTP 非 2xx 或输出协议错误返回 `Deny`，并保留审计中的失败类型。此类命令即使声明异步也同步执行。强制 HTTP 拒绝 3xx，允许 204 等无内容的成功响应。`Managed` / `Policy` 的拒绝以及显式强制拒绝均不消耗普通拒绝预算，也不会因该预算耗尽降为 `Ask`。受策略配置变更影响的普通 hook 继续遵循原有事件语义，显式强制拒绝可阻断变更。参见 [runner/audit_merge.rs](../../../crates/kiana-hooks/src/runner/audit_merge.rs) 和 [runner/command_run.rs](../../../crates/kiana-hooks/src/runner/command_run.rs)。
- **HOOK-005 · 后台执行生命周期**。使用 `Semaphore` 限制为 8 个运行中任务，有界队列最多等待 32 个任务。队列满或已关闭时明确告警。`shutdown().await` 停止接收任务，取消待处理及运行中的后台任务，并等待命令清理完成。`once` 在执行前原子占位，成功后消费，失败、取消或排队被拒时释放。并发的强制 `once` 调用等待占位结果，并可在前一次失败后重试。`asyncRewake` 仅在支持阻断的事件收到退出码 2 时触发。Unix 等待子进程时增加了状态复查，避免运行时未收到 `SIGCHLD` 唤醒时把已经退出的命令误判为超时。参见 [runner/async_hooks.rs](../../../crates/kiana-hooks/src/runner/async_hooks.rs)、[runner/once.rs](../../../crates/kiana-hooks/src/runner/once.rs) 和 [command.rs](../../../crates/kiana-hooks/src/command.rs)。
- **HOOK-006 · HTTP 配置与执行**。`if` 使用事件对应的语法与运行时工具输入求值，未匹配时跳过请求。`once` 与其他 handler 共用占位逻辑。`statusMessage` 经统一 accessor、运行记录和审计记录传递。参见 [config/handlers.rs](../../../crates/kiana-hooks/src/config/handlers.rs) 和 [runner/execute.rs](../../../crates/kiana-hooks/src/runner/execute.rs)。

实施前完整读取了任务文件、[kiana-hooks 审计报告](../../../reports/crate-gap-audit/kiana-hooks.md) 和[前沿论文与参考项目审计报告](../../../reports/crate-gap-audit/01-frontier-papers-and-new-repos.md)，并核对了本地 OAP 论文原文中的 Fail-Closed 段落。修改范围为 `crates/kiana-hooks` 和本报告。任务前后 `Cargo.toml` 与 `Cargo.lock` 的 SHA-256 一致。使用的 Git 命令均为只读查询。

## 验收命令

所有命令在仓库根目录执行。Cargo 环境与任务一致。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```


| 命令 | 退出码 | 结果 |
|---|---|---|
| `cargo fmt -p kiana-hooks -- --check` | 0 | 通过，无输出 |
| `cargo check -p kiana-hooks --all-targets` | 0 | 通过 |
| `cargo clippy -p kiana-hooks --lib --bins --no-deps -- -D warnings` | 0 | 通过 |
| `cargo nextest run -p kiana-hooks --test-threads 4` | 100 | 131 通过，11 因本地 TCP 套接字权限失败 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 1 → 0 | 整组复测退出 1，单独复跑通过 |

首轮 Nextest 有 3 个命令用例把正常退出误判为超时。加入子进程状态复查后，这 3 个定向复跑均通过。完整复跑执行了 142 个用例，11 个失败均发生在建立本地 HTTP 测试服务时（10 个 Wiremock 用例，1 个同步取消用例），错误为 `Operation not permitted`。独立 Python 探针在创建 TCP 套接字时收到同一错误。过滤掉这些用例后，剩余 131 个用例全部通过。无需套接字的 HTTP 结果测试覆盖了 204、无效响应、503、超时和状态文案。需要建立本地 HTTP 服务的端到端验收仍受环境阻断。

全仓架构检查结果随共享工作区变化。整组复测发现 `kiana-config/src/models/runtime.rs` 超限一行，随后用同一命令复跑通过。对 `kiana-hooks` 使用仓库脚本相同规则单独检查了 27 个 Rust 文件，ratchet 和 Serde 检查均通过。

## 命令原始输出

`cargo fmt -p kiana-hooks -- --check` 无标准输出或标准错误。

<details>
<summary>cargo check -p kiana-hooks --all-targets</summary>

```text
    Checking kiana-hooks v0.1.0 (/home/ctyun/code/kiana/crates/kiana-hooks)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.91s
```

</details>

<details>
<summary>cargo clippy -p kiana-hooks --lib --bins --no-deps -- -D warnings</summary>

```text
    Checking kiana-hooks v0.1.0 (/home/ctyun/code/kiana/crates/kiana-hooks)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.26s
```

</details>

<details>
<summary>cargo nextest run -p kiana-hooks --test-threads 4</summary>

```text
   Compiling kiana-hooks v0.1.0 (/home/ctyun/code/kiana/crates/kiana-hooks)
    Finished `test` profile [unoptimized] target(s) in 6.80s
────────────
 Nextest run ID e1f082cc-2b32-4ea7-b5c0-a5677b588deb with nextest profile: default
    Starting 142 tests across 13 binaries
        PASS [   0.010s] (  1/142) kiana-hooks command::process_group_targets_exclude_reserved_and_overflowing_pids
        PASS [   0.010s] (  2/142) kiana-hooks command::tests::capped_reader_keeps_limit_and_counts_all_bytes
        PASS [   0.010s] (  3/142) kiana-hooks command::tests::capped_reader_does_not_truncate_short_output
        PASS [   0.011s] (  4/142) kiana-hooks command::tests::environment_is_filtered_to_the_allowlist_and_overrides_win
        PASS [   0.010s] (  5/142) kiana-hooks config::tests::defaults_type_to_command_and_timeout_to_30s
        PASS [   0.010s] (  6/142) kiana-hooks config::tests::http_url_is_validated_at_load_time
        PASS [   0.012s] (  7/142) kiana-hooks config::tests::from_settings_reads_hooks_key
        PASS [   0.012s] (  8/142) kiana-hooks config::tests::bad_entries_are_skipped_with_diagnostics
        PASS [   0.008s] (  9/142) kiana-hooks event::tests::config_change_event_contract
        PASS [   0.009s] ( 10/142) kiana-hooks config::tests::timeout_must_be_positive_and_bounded
        PASS [   0.010s] ( 11/142) kiana-hooks config::tests::parses_command_and_http_handlers
        PASS [   0.011s] ( 12/142) kiana-hooks http::tests::env_interpolation_only_uses_allowed_variables
        PASS [   0.010s] ( 13/142) kiana-hooks http::tests::url_host_wildcard_stops_at_the_path
        PASS [   0.011s] ( 14/142) kiana-hooks http::tests::header_values_are_sanitized_against_crlf_injection
        PASS [   0.011s] ( 15/142) kiana-hooks if_condition::tests::condition_delimiters_respect_escape_parity
        PASS [   0.011s] ( 16/142) kiana-hooks http::tests::url_patterns_use_star_as_wildcard
        PASS [   0.020s] ( 17/142) kiana-hooks http::tests::url_patterns_are_escaped_globs_not_raw_regex
        PASS [   0.010s] ( 18/142) kiana-hooks if_condition::tests::shell_prefix_rule_matches_subcommands_at_whitespace_boundaries
        PASS [   0.034s] ( 19/142) kiana-hooks http::tests::remote_redirect_to_loopback_requires_url_allowlist
        PASS [   0.012s] ( 20/142) kiana-hooks if_condition::tests::path_conditions_fail_closed_without_roots
        PASS [   0.012s] ( 21/142) kiana-hooks if_condition::tests::powershell_conditions_require_a_matching_command
        PASS [   0.010s] ( 22/142) kiana-hooks if_condition::tests::wildcard_segments_match_in_order_without_overlapping
        PASS [   0.009s] ( 23/142) kiana-hooks input::tests::matcher_subject_reports_event_field
        PASS [   0.010s] ( 24/142) kiana-hooks input::tests::serializes_expected_fields_and_omits_none
        PASS [   0.015s] ( 25/142) kiana-hooks input::tests::serializes_config_change_fields
        PASS [   0.010s] ( 26/142) kiana-hooks matcher::tests::empty_and_star_match_everything
        PASS [   0.010s] ( 27/142) kiana-hooks matcher::tests::exact_and_pipe_list_do_not_treat_dot_as_wildcard
        PASS [   0.010s] ( 28/142) kiana-hooks matcher::tests::invalid_regex_is_a_typed_error
        PASS [   0.014s] ( 29/142) kiana-hooks matcher::tests::missing_subject_matches_all
        PASS [   0.011s] ( 30/142) kiana-hooks output::tests::invalid_json_and_wrong_types_are_reported
        PASS [   0.014s] ( 31/142) kiana-hooks output::tests::escapes_xml_in_the_right_order
        PASS [   0.015s] ( 32/142) kiana-hooks matcher::tests::regex_patterns_compile_and_match
        PASS [   0.009s] ( 33/142) kiana-hooks output::tests::parses_plain_and_empty
        PASS [   0.009s] ( 34/142) kiana-hooks ssrf::tests::loopback_is_allowed_but_private_and_link_local_are_not
        PASS [   0.013s] ( 35/142) kiana-hooks output::tests::parses_full_json_contract
        PASS [   0.009s] ( 36/142) kiana-hooks ssrf::tests::metadata_ip_detection_covers_mapped_forms
        PASS [   0.008s] ( 37/142) kiana-hooks ssrf::tests::redirect_dns_answers_cannot_alias_loopback
        PASS [   0.008s] ( 38/142) kiana-hooks ssrf::tests::url_validation_allows_loopback_and_public_hosts
        PASS [   0.012s] ( 39/142) kiana-hooks ssrf::tests::url_validation_rejects_file_and_private_targets
        PASS [   0.029s] ( 40/142) kiana-hooks runner::tests::enforcing_http_results_preserve_the_failure_cause_and_status_message
        PASS [   0.010s] ( 41/142) kiana-hooks trust::tests::hash_preserves_prompt_http_and_matcher_text
        PASS [   0.012s] ( 42/142) kiana-hooks trust::tests::hash_is_stable_and_normalized
        PASS [   0.010s] ( 43/142) kiana-hooks trust::tests::hash_version_change_invalidates_entries
        PASS [   0.012s] ( 44/142) kiana-hooks trust::tests::invalid_entries_do_not_bypass_approval_at_a_shared_event_path
        PASS [   0.048s] ( 45/142) kiana-hooks::hooks_async_rewake async_concurrency_and_pending_queue_are_bounded
        PASS [   0.010s] ( 46/142) kiana-hooks::hooks_config_v2 failure_policy_defaults_and_overrides_for_each_handler
        PASS [   0.010s] ( 47/142) kiana-hooks::hooks_config_v2 http_common_fields_are_validated_and_exposed
        PASS [   0.010s] ( 48/142) kiana-hooks::hooks_config_v2 if_condition_parsing_table
        PASS [   0.011s] ( 49/142) kiana-hooks::hooks_config_v2 if_on_unsupported_event_is_diagnostic
        PASS [   0.009s] ( 50/142) kiana-hooks::hooks_config_v2 invalid_failure_policy_reports_field_path
        PASS [   0.012s] ( 51/142) kiana-hooks::hooks_config_v2 invalid_if_is_disabled_with_diagnostic
        PASS [   0.010s] ( 52/142) kiana-hooks::hooks_config_v2 once_status_message_async_rewake_parse
        PASS [   0.011s] ( 53/142) kiana-hooks::hooks_config_v2 prompt_handler_model_optional
        PASS [   0.126s] ( 54/142) kiana-hooks::hooks_async_rewake shutdown_kills_process_group
        PASS [   0.136s] ( 55/142) kiana-hooks::hooks_async_rewake only_rewake_exit_two_produces_a_wakeup_key
        PASS [   0.009s] ( 56/142) kiana-hooks::hooks_config_v2 prompt_handler_requires_prompt
        PASS [   0.009s] ( 57/142) kiana-hooks::hooks_config_v2 prompt_handler_timeout_bounds
        PASS [   0.009s] ( 58/142) kiana-hooks::hooks_config_v2 strict_and_lenient_agree_on_valid_config
        PASS [   0.009s] ( 59/142) kiana-hooks::hooks_config_v2 unsupported_if_content_reports_diagnostic_at_the_field
        PASS [   0.009s] ( 60/142) kiana-hooks::hooks_config_v2 valid_if_compiles
        PASS [   0.009s] ( 61/142) kiana-hooks::hooks_config_v2 wrong_types_are_typed_errors_with_field_path
        PASS [   0.009s] ( 62/142) kiana-hooks::hooks_doc docs_event_matrix_matches_hook_event_all
        PASS [   0.030s] ( 63/142) kiana-hooks::hooks_enforcement enforcing_command_spawn_failure_denies
        PASS [   0.043s] ( 64/142) kiana-hooks::hooks_enforcement command_on_failure_block_waits_for_an_async_configured_hook
        PASS [   0.041s] ( 65/142) kiana-hooks::hooks_enforcement explicit_policy_failure_denies_on_config_change
        PASS [   0.009s] ( 66/142) kiana-hooks::hooks_event_matrix all_events_roundtrip_names
        PASS [   0.126s] ( 67/142) kiana-hooks::hooks_enforcement managed_and_policy_denials_do_not_consume_or_follow_advisory_budget
        PASS [   0.009s] ( 68/142) kiana-hooks::hooks_event_matrix new_event_metadata_matches_spec
        PASS [   0.082s] ( 69/142) kiana-hooks::hooks_if apply_patch_matches_each_file_header
        PASS [   0.178s] ( 70/142) kiana-hooks::hooks_event_matrix event_metadata_matrix_matches_snapshot
        PASS [   0.040s] ( 71/142) kiana-hooks::hooks_if if_and_matcher_are_anded
        PASS [   0.321s] ( 72/142) kiana-hooks::hooks_enforcement enforcing_command_failures_deny_at_the_advisory_cap
        PASS [   0.068s] ( 73/142) kiana-hooks::hooks_if if_absent_matches_all
        PASS [   0.042s] ( 74/142) kiana-hooks::hooks_if if_tool_name_only
        PASS [   0.107s] ( 75/142) kiana-hooks::hooks_if if_bash_git_commit_matches_only_commit
        PASS [   0.091s] ( 76/142) kiana-hooks::hooks_if if_edit_path_glob
        PASS [   0.049s] ( 77/142) kiana-hooks::hooks_if path_glob_matches_normalized_symlink_target
        PASS [   0.093s] ( 78/142) kiana-hooks::hooks_if if_uses_input_rewritten_by_the_previous_hook
        PASS [   0.011s] ( 79/142) kiana-hooks::hooks_input_v2 all_events_serialize_without_null
        PASS [   0.063s] ( 80/142) kiana-hooks::hooks_if read_matches_path_glob
        PASS [   0.189s] ( 81/142) kiana-hooks::hooks_input_v2 notification_json_has_message_and_type
        PASS [   0.186s] ( 82/142) kiana-hooks::hooks_input_v2 permission_request_json_has_suggestions
        PASS [   0.185s] ( 83/142) kiana-hooks::hooks_input_v2 pre_tool_use_json_is_byte_stable
        PASS [   0.181s] ( 84/142) kiana-hooks::hooks_input_v2 subagent_stop_json_has_agent_fields
        PASS [   0.181s] ( 85/142) kiana-hooks::hooks_input_v2 v1_field_subset_unchanged
        PASS [   0.043s] ( 86/142) kiana-hooks::hooks_integration config_change_hook_exit_two_denies
        PASS [   1.032s] ( 87/142) kiana-hooks::hooks_async_rewake timeout_does_not_wake
        PASS [   0.056s] ( 88/142) kiana-hooks::hooks_integration config_change_matcher_filters_on_source
        PASS [   0.056s] ( 89/142) kiana-hooks::hooks_integration cwd_and_stdin_are_pinned_to_the_project_root
        PASS [   0.111s] ( 90/142) kiana-hooks::hooks_integration deny_cap_downgrades_further_denials_to_ask
        PASS [   0.239s] ( 91/142) kiana-hooks::hooks_integration config_change_hook_timeout_is_warning
        PASS [   0.042s] ( 92/142) kiana-hooks::hooks_integration exit_one_only_warns_and_tool_continues
        PASS [   0.170s] ( 93/142) kiana-hooks::hooks_integration event_specific_exit_two_semantics
        PASS [   0.041s] ( 94/142) kiana-hooks::hooks_integration invalid_json_output_only_warns
        PASS [   0.054s] ( 95/142) kiana-hooks::hooks_integration injected_hook_environment_is_visible_and_large_output_is_truncated
        PASS [   0.041s] ( 96/142) kiana-hooks::hooks_integration json_contract_is_applied_and_additional_context_is_escaped
        PASS [   0.029s] ( 97/142) kiana-hooks::hooks_integration missing_tool_name_is_a_typed_input_error
        PASS [   0.042s] ( 98/142) kiana-hooks::hooks_integration matcher_filters_tool_names
        PASS [   0.042s] ( 99/142) kiana-hooks::hooks_integration policy_hooks_can_still_deny_tool_events
        PASS [   0.068s] (100/142) kiana-hooks::hooks_integration policy_config_change_hook_cannot_block
        PASS [   0.086s] (101/142) kiana-hooks::hooks_integration plain_stdout_is_context_only_for_context_events
        PASS [   0.046s] (102/142) kiana-hooks::hooks_integration pre_tool_use_exit_two_blocks_and_exposes_stderr_once
        PASS [   0.041s] (103/142) kiana-hooks::hooks_integration recursion_depth_is_a_typed_error_and_depth_is_forwarded
        FAIL [   0.011s] (104/142) kiana-hooks::hooks_integration synchronous_hooks_observe_turn_cancellation
  stdout ───

    running 1 test
    test synchronous_hooks_observe_turn_cancellation ... FAILED

    failures:

    failures:
        synchronous_hooks_observe_turn_cancellation

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 23 filtered out; finished in 0.00s

  stderr ───

    thread 'synchronous_hooks_observe_turn_cancellation' (2751) panicked at crates/kiana-hooks/tests/hooks_integration.rs:1041:71:
    called `Result::unwrap()` on an `Err` value: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.085s] (105/142) kiana-hooks::hooks_integration stdin_carries_event_specific_fields
        PASS [   0.116s] (106/142) kiana-hooks::hooks_integration sources_run_local_then_project_then_user_and_deny_wins
        PASS [   0.046s] (107/142) kiana-hooks::hooks_integration untrusted_project_and_local_sources_are_not_loaded
        PASS [   0.061s] (108/142) kiana-hooks::hooks_once async_once_json_denial_does_not_consume_or_rewake
        PASS [   0.100s] (109/142) kiana-hooks::hooks_integration updated_input_is_replaced_in_declaration_order
        PASS [   0.061s] (110/142) kiana-hooks::hooks_once async_once_retries_after_failure_and_consumes_after_success
        PASS [   0.233s] (111/142) kiana-hooks::hooks_integration timeout_kills_the_whole_process_group
        PASS [   0.091s] (112/142) kiana-hooks::hooks_once concurrent_enforcing_once_waits_and_retries_after_failure
        PASS [   0.055s] (113/142) kiana-hooks::hooks_once once_failure_keeps_hook
        PASS [   0.082s] (114/142) kiana-hooks::hooks_once once_is_not_persisted
        PASS [   0.045s] (115/142) kiana-hooks::hooks_once once_success_removes_hook
        PASS [   0.084s] (116/142) kiana-hooks::hooks_once status_message_reaches_run_and_audit_records
        PASS [   0.094s] (117/142) kiana-hooks::hooks_prompt_handler enforcing_prompt_blocks_when_evaluation_cannot_complete
        PASS [   1.054s] (118/142) kiana-hooks::hooks_integration async_hooks_return_immediately_and_only_write_audit
        PASS [   0.168s] (119/142) kiana-hooks::hooks_once once_json_deny_with_exit_zero_keeps_hook
        PASS [   0.027s] (120/142) kiana-hooks::hooks_prompt_handler prompt_hook_timeout_is_non_blocking
        PASS [   0.010s] (121/142) kiana-hooks::hooks_trust changed_content_produces_new_hash
        PASS [   0.010s] (122/142) kiana-hooks::hooks_trust command_execution_options_require_reapproval
        PASS [   0.056s] (123/142) kiana-hooks::hooks_prompt_handler prompt_hook_renders_arguments_and_parses_ok_false
        PASS [   0.012s] (124/142) kiana-hooks::hooks_trust hash_excludes_status_message
        PASS [   0.012s] (125/142) kiana-hooks::hooks_trust hash_is_key_order_and_whitespace_insensitive
        PASS [   0.010s] (126/142) kiana-hooks::hooks_trust hash_is_stable_and_normalized
        PASS [   0.012s] (127/142) kiana-hooks::hooks_trust hash_version_change_invalidates_entries
        PASS [   0.015s] (128/142) kiana-hooks::hooks_trust http_fields_and_prompt_model_require_reapproval
        PASS [   0.012s] (129/142) kiana-hooks::hooks_trust http_hash_canonicalizes_header_and_environment_order
        PASS [   0.124s] (130/142) kiana-hooks::hooks_prompt_handler invalid_prompt_json_is_non_blocking
        PASS [   0.014s] (131/142) kiana-hooks::hooks_trust identical_content_shares_hash
        FAIL [   0.014s] (132/142) kiana-hooks::http_hooks blocking_http_rejects_a_redirect_without_requesting_the_target
  stdout ───

    running 1 test
    test blocking_http_rejects_a_redirect_without_requesting_the_target ... FAILED

    failures:

    failures:
        blocking_http_rejects_a_redirect_without_requesting_the_target

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 9 filtered out; finished in 0.00s

  stderr ───

    thread 'blocking_http_rejects_a_redirect_without_requesting_the_target' (2846) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.013s] (133/142) kiana-hooks::http_hooks cross_origin_redirect_strips_all_configured_headers
  stdout ───

    running 1 test
    test cross_origin_redirect_strips_all_configured_headers ... FAILED

    failures:

    failures:
        cross_origin_redirect_strips_all_configured_headers

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 9 filtered out; finished in 0.00s

  stderr ───

    thread 'cross_origin_redirect_strips_all_configured_headers' (2847) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.013s] (134/142) kiana-hooks::http_hooks enforcing_http_distinguishes_failures_from_success
  stdout ───

    running 1 test
    test enforcing_http_distinguishes_failures_from_success ... FAILED

    failures:

    failures:
        enforcing_http_distinguishes_failures_from_success

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 9 filtered out; finished in 0.00s

  stderr ───

    thread 'enforcing_http_distinguishes_failures_from_success' (2850) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.011s] (135/142) kiana-hooks::http_hooks http_if_filters_requests_and_once_consumes_only_success
  stdout ───

    running 1 test
    test http_if_filters_requests_and_once_consumes_only_success ... FAILED

    failures:

    failures:
        http_if_filters_requests_and_once_consumes_only_success

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 9 filtered out; finished in 0.00s

  stderr ───

    thread 'http_if_filters_requests_and_once_consumes_only_success' (2851) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.013s] (136/142) kiana-hooks::http_hooks http_hook_timeout_is_reported_and_does_not_block
  stdout ───

    running 1 test
    test http_hook_timeout_is_reported_and_does_not_block ... FAILED

    failures:

    failures:
        http_hook_timeout_is_reported_and_does_not_block

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 9 filtered out; finished in 0.00s

  stderr ───

    thread 'http_hook_timeout_is_reported_and_does_not_block' (2853) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.010s] (137/142) kiana-hooks::http_hooks non_success_status_is_a_warning_only
  stdout ───

    running 1 test
    test non_success_status_is_a_warning_only ... FAILED

    failures:

    failures:
        non_success_status_is_a_warning_only

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 9 filtered out; finished in 0.00s

  stderr ───

    thread 'non_success_status_is_a_warning_only' (2856) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.012s] (138/142) kiana-hooks::http_hooks loopback_http_hook_is_allowed_and_json_output_applies
  stdout ───

    running 1 test
    test loopback_http_hook_is_allowed_and_json_output_applies ... FAILED

    failures:

    failures:
        loopback_http_hook_is_allowed_and_json_output_applies

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 9 filtered out; finished in 0.00s

  stderr ───

    thread 'loopback_http_hook_is_allowed_and_json_output_applies' (2857) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.010s] (139/142) kiana-hooks::http_hooks plain_text_http_body_is_rejected
  stdout ───

    running 1 test
    test plain_text_http_body_is_rejected ... FAILED

    failures:

    failures:
        plain_text_http_body_is_rejected

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 9 filtered out; finished in 0.00s

  stderr ───

    thread 'plain_text_http_body_is_rejected' (2858) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.012s] (140/142) kiana-hooks::http_hooks url_allowlist_blocks_non_matching_hosts
  stdout ───

    running 1 test
    test url_allowlist_blocks_non_matching_hosts ... FAILED

    failures:

    failures:
        url_allowlist_blocks_non_matching_hosts

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 9 filtered out; finished in 0.00s

  stderr ───

    thread 'url_allowlist_blocks_non_matching_hosts' (2861) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.013s] (141/142) kiana-hooks::http_hooks redirect_to_cloud_metadata_is_rejected
  stdout ───

    running 1 test
    test redirect_to_cloud_metadata_is_rejected ... FAILED

    failures:

    failures:
        redirect_to_cloud_metadata_is_rejected

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 9 filtered out; finished in 0.00s

  stderr ───

    thread 'redirect_to_cloud_metadata_is_rejected' (2862) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.163s] (142/142) kiana-hooks::hooks_prompt_handler prompt_decision_respects_each_events_permissions_and_feedback
────────────
     Summary [   2.152s] 142 tests run: 131 passed, 11 failed, 0 skipped
        FAIL [   0.011s] (104/142) kiana-hooks::hooks_integration synchronous_hooks_observe_turn_cancellation
        FAIL [   0.014s] (132/142) kiana-hooks::http_hooks blocking_http_rejects_a_redirect_without_requesting_the_target
        FAIL [   0.013s] (133/142) kiana-hooks::http_hooks cross_origin_redirect_strips_all_configured_headers
        FAIL [   0.013s] (134/142) kiana-hooks::http_hooks enforcing_http_distinguishes_failures_from_success
        FAIL [   0.011s] (135/142) kiana-hooks::http_hooks http_if_filters_requests_and_once_consumes_only_success
        FAIL [   0.013s] (136/142) kiana-hooks::http_hooks http_hook_timeout_is_reported_and_does_not_block
        FAIL [   0.010s] (137/142) kiana-hooks::http_hooks non_success_status_is_a_warning_only
        FAIL [   0.012s] (138/142) kiana-hooks::http_hooks loopback_http_hook_is_allowed_and_json_output_applies
        FAIL [   0.010s] (139/142) kiana-hooks::http_hooks plain_text_http_body_is_rejected
        FAIL [   0.012s] (140/142) kiana-hooks::http_hooks url_allowlist_blocks_non_matching_hosts
        FAIL [   0.013s] (141/142) kiana-hooks::http_hooks redirect_to_cloud_metadata_is_rejected
error: test run failed
```

</details>

<details>
<summary>python3 scripts/check_architecture.py --check-ratchet --check-serde</summary>

```text
[FAIL] ratchet (scanned_files=1950, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
  crates/kiana-config/src/models/runtime.rs: prod_lines 3564 exceeds limit 3563
[PASS] serde (scanned_files=1950)
Architecture checks: FAIL (1/2)
```

</details>

全仓架构检查复跑输出

```text
[PASS] ratchet (scanned_files=1950, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1950)
Architecture checks: PASS (2/2)
```

状态复查修正后的定向 Nextest 复跑输出

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-hooks v0.1.0 (/home/ctyun/code/kiana/crates/kiana-hooks)
    Finished `test` profile [unoptimized] target(s) in 27.74s
────────────
 Nextest run ID 567f9206-f73f-4eab-a2f8-ad59cb8e6a6f with nextest profile: default
    Starting 3 tests across 13 binaries (138 tests skipped)
        PASS [   0.126s] (1/3) kiana-hooks::hooks_enforcement managed_and_policy_denials_do_not_consume_or_follow_advisory_budget
        PASS [   0.139s] (2/3) kiana-hooks::hooks_async_rewake only_rewake_exit_two_produces_a_wakeup_key
        PASS [   0.310s] (3/3) kiana-hooks::hooks_enforcement enforcing_command_failures_deny_at_the_advisory_cap
────────────
     Summary [   0.312s] 3 tests run: 3 passed, 138 skipped
```

排除需要本地 TCP 套接字的用例后，命令退出码为 0。

```bash
cargo nextest run -p kiana-hooks --test-threads 4 -E 'not binary(http_hooks) and not test(=synchronous_hooks_observe_turn_cancellation)'
```

```text
     Summary [   2.203s] 131 tests run: 131 passed, 1 skipped
```
