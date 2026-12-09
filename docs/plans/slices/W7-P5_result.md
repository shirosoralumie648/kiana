# W7-P5 执行结果

在当前工作树完成配置结构拆分，六条指定验收命令均已执行。格式、编译、Rustdoc 和架构门禁通过，严格 Clippy 与全量 Nextest 失败。记录时间为 2026-12-02 15:32 CST。

## 结构拆分

已用 `crates/kiana-hooks/src/config/` 替换原来 767 行的 `src/config.rs`。

| 文件 | 职责 | 物理行数 | 生产行数 | 最长生产函数 |
| --- | --- | ---: | ---: | ---: |
| `src/config/mod.rs` | 配置模型、诊断类型、严格和宽松解析入口 | 305 | 303 | 48 |
| `src/config/groups.rs` | matcher 组解析、组内 handler 的顺序及错误收集 | 78 | 78 | 69 |
| `src/config/handlers.rs` | Command、HTTP、Prompt 分派、字段解析及校验 | 317 | 317 | 43 |
| `src/config/tests.rs` | 迁移原有的 6 项单元测试 | 116 | 0 | — |

- `src/lib.rs` 中 `config` 的可见性及 crate 根的 9 项重导出保持原样。配置模型、公开方法及 4 个 `pub(crate)` 诊断方法的签名均保留。
- 对照原文件核验了三个 handler 分支、组解析、字段解析辅助函数和迁移测试。默认值、字段校验顺序、严格解析的首错与宽松解析的诊断收集规则均保持一致。诊断代码、字段路径和消息文本逐项相同。
- 架构脚本扫描到本 crate 有 22 个生产源文件。生产行数最高的是 `src/command.rs`，为 482 行。计入内联测试后的文件物理行数最高的是 `src/http.rs`，为 544 行。新生产函数最长为 69 行。
- 按执行计划的存量棘轮口径核验 120 行函数限制。此切片以外已纳入基线的 5 个超长函数仍在 `command.rs`、`event.rs`、`runner/audit_merge.rs` 和 `runner/execute.rs`。
- 新模块未引入依赖或使用任务禁止的 `serde_json` 序列化 API。仓库根 `Cargo.toml`、`Cargo.lock` 和 `kiana-hooks/Cargo.toml` 的 SHA-256 分别与验收前一致。源码改动限于 `kiana-hooks` 的配置模块。未执行 Git 写操作。

## 验收命令

所有命令使用以下环境变量。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 指定命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-hooks -- --check` | 0 | 通过，输出为空 |
| `cargo check -p kiana-hooks --all-targets` | 0 | 通过 |
| `cargo clippy -p kiana-hooks --all-targets -- -D warnings` | 101 | 失败，依赖 crate 的 lint 被提升为错误 |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-hooks --no-deps` | 0 | 通过，无文档警告 |
| `cargo nextest run -p kiana-hooks --test-threads 4` | 100 | 失败，详见测试汇总 |
| `python3 scripts/check_architecture.py --check-ratchet` | 0 | 通过 |

## 未通过项与补充核验

- **严格 Clippy**。在 `crates/kiana-ai/build.rs:279,344,568` 报告 3 处 `serde_json::to_string` 禁用项，在 `crates/kiana-sandbox/src/spawn.rs:146` 报告 1 处 `collapsible_if`。
- **全量 Nextest**。迁移的 6 项单测和 `hooks_config_v2` 的 12 项测试全部通过。涉及 HTTP 本地监听的失败包含 `Operation not permitted`，独立探测确认当前沙箱禁止创建 `AF_INET` TCP 套接字。另对 shell 用例 `only_rewake_exit_two_produces_a_wakeup_key` 单独复测，观察到子 shell 已退出并进入僵尸态，等待仍在 5 秒后报告 `Timeout`。现象出现在既有 `command.rs::wait_for_hook` 等待路径，具体原因尚未确认。

```text
Summary [ 455.550s] 122 tests run: 91 passed (3 slow), 31 failed, 0 skipped
```

| 补充命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo clippy -p kiana-hooks --all-targets --no-deps -- -D warnings` | 101 | 已有 Prompt handler 集成测试报告 lint |
| `cargo clippy -p kiana-hooks --lib --test hooks_config_v2 --no-deps -- -D warnings` | 0 | 生产库及配置集成测试目标通过 |

`--all-targets --no-deps` 诊断位于既有的 `tests/hooks_prompt_handler.rs:134`，涉及 `MutexGuard` 跨 `await`。

## 命令原始输出

<details>
<summary><code>cargo fmt -p kiana-hooks -- --check</code>（退出码 0）</summary>

```text
（无标准输出或标准错误）
```

</details>

<details>
<summary><code>cargo check -p kiana-hooks --all-targets</code>（退出码 0）</summary>

```text
    Blocking waiting for file lock on build directory
    Checking kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
    Checking kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
    Checking kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
    Checking kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
    Checking kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
    Checking kiana-hooks v0.1.0 (/home/ctyun/code/kiana/crates/kiana-hooks)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2m 33s
```

</details>

<details>
<summary><code>cargo clippy -p kiana-hooks --all-targets -- -D warnings</code>（退出码 101）</summary>

```text
    Blocking waiting for file lock on build directory
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-sandbox v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sandbox)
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
<summary><code>RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-hooks --no-deps</code>（退出码 0）</summary>

```text
    Blocking waiting for file lock on build directory
    Checking kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
 Documenting kiana-hooks v0.1.0 (/home/ctyun/code/kiana/crates/kiana-hooks)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 22.63s
   Generated /data/cargo-target/doc/kiana_hooks/index.html
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-hooks --test-threads 4</code>（退出码 100）</summary>

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
   Compiling kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
   Compiling kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
   Compiling kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
   Compiling kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
   Compiling kiana-hooks v0.1.0 (/home/ctyun/code/kiana/crates/kiana-hooks)
    Finished `test` profile [unoptimized] target(s) in 1m 47s
────────────
 Nextest run ID 76065035-fef9-488f-8368-6d4a2eacc54c with nextest profile: default
    Starting 122 tests across 12 binaries
        PASS [   0.014s] (  1/122) kiana-hooks command::tests::environment_is_filtered_to_the_allowlist_and_overrides_win
        PASS [   0.014s] (  2/122) kiana-hooks command::tests::capped_reader_does_not_truncate_short_output
        PASS [   0.014s] (  3/122) kiana-hooks command::tests::capped_reader_keeps_limit_and_counts_all_bytes
        PASS [   0.015s] (  4/122) kiana-hooks command::process_group_targets_exclude_reserved_and_overflowing_pids
        PASS [   0.012s] (  5/122) kiana-hooks config::tests::from_settings_reads_hooks_key
        PASS [   0.013s] (  6/122) kiana-hooks config::tests::defaults_type_to_command_and_timeout_to_30s
        PASS [   0.012s] (  7/122) kiana-hooks config::tests::http_url_is_validated_at_load_time
        PASS [   0.013s] (  8/122) kiana-hooks config::tests::bad_entries_are_skipped_with_diagnostics
        PASS [   0.012s] (  9/122) kiana-hooks config::tests::timeout_must_be_positive_and_bounded
        PASS [   0.012s] ( 10/122) kiana-hooks config::tests::parses_command_and_http_handlers
        PASS [   0.012s] ( 11/122) kiana-hooks http::tests::env_interpolation_only_uses_allowed_variables
        PASS [   0.013s] ( 12/122) kiana-hooks event::tests::config_change_event_contract
        PASS [   0.021s] ( 13/122) kiana-hooks http::tests::url_host_wildcard_stops_at_the_path
        PASS [   0.022s] ( 14/122) kiana-hooks http::tests::header_values_are_sanitized_against_crlf_injection
        PASS [   0.021s] ( 15/122) kiana-hooks http::tests::url_patterns_are_escaped_globs_not_raw_regex
        PASS [   0.030s] ( 16/122) kiana-hooks http::tests::remote_redirect_to_loopback_requires_url_allowlist
        PASS [   0.013s] ( 17/122) kiana-hooks if_condition::tests::condition_delimiters_respect_escape_parity
        PASS [   0.016s] ( 18/122) kiana-hooks if_condition::tests::path_conditions_fail_closed_without_roots
        PASS [   0.016s] ( 19/122) kiana-hooks http::tests::url_patterns_use_star_as_wildcard
        PASS [   0.011s] ( 20/122) kiana-hooks if_condition::tests::powershell_conditions_require_a_matching_command
        PASS [   0.012s] ( 21/122) kiana-hooks if_condition::tests::shell_prefix_rule_matches_subcommands_at_whitespace_boundaries
        PASS [   0.010s] ( 22/122) kiana-hooks if_condition::tests::wildcard_segments_match_in_order_without_overlapping
        PASS [   0.012s] ( 23/122) kiana-hooks input::tests::matcher_subject_reports_event_field
        PASS [   0.014s] ( 24/122) kiana-hooks input::tests::serializes_config_change_fields
        PASS [   0.013s] ( 25/122) kiana-hooks input::tests::serializes_expected_fields_and_omits_none
        PASS [   0.012s] ( 26/122) kiana-hooks matcher::tests::empty_and_star_match_everything
        PASS [   0.010s] ( 27/122) kiana-hooks matcher::tests::exact_and_pipe_list_do_not_treat_dot_as_wildcard
        PASS [   0.011s] ( 28/122) kiana-hooks matcher::tests::invalid_regex_is_a_typed_error
        PASS [   0.010s] ( 29/122) kiana-hooks output::tests::escapes_xml_in_the_right_order
        PASS [   0.012s] ( 30/122) kiana-hooks matcher::tests::missing_subject_matches_all
        PASS [   0.011s] ( 31/122) kiana-hooks output::tests::invalid_json_and_wrong_types_are_reported
        PASS [   0.018s] ( 32/122) kiana-hooks matcher::tests::regex_patterns_compile_and_match
        PASS [   0.009s] ( 33/122) kiana-hooks output::tests::parses_full_json_contract
        PASS [   0.009s] ( 34/122) kiana-hooks output::tests::parses_plain_and_empty
        PASS [   0.011s] ( 35/122) kiana-hooks ssrf::tests::metadata_ip_detection_covers_mapped_forms
        PASS [   0.012s] ( 36/122) kiana-hooks ssrf::tests::loopback_is_allowed_but_private_and_link_local_are_not
        PASS [   0.010s] ( 37/122) kiana-hooks ssrf::tests::redirect_dns_answers_cannot_alias_loopback
        PASS [   0.010s] ( 38/122) kiana-hooks ssrf::tests::url_validation_allows_loopback_and_public_hosts
        PASS [   0.010s] ( 39/122) kiana-hooks ssrf::tests::url_validation_rejects_file_and_private_targets
        PASS [   0.010s] ( 40/122) kiana-hooks trust::tests::hash_is_stable_and_normalized
        PASS [   0.013s] ( 41/122) kiana-hooks trust::tests::hash_preserves_prompt_http_and_matcher_text
        PASS [   0.013s] ( 42/122) kiana-hooks trust::tests::hash_version_change_invalidates_entries
        PASS [   0.010s] ( 43/122) kiana-hooks trust::tests::invalid_entries_do_not_bypass_approval_at_a_shared_event_path
        PASS [   0.010s] ( 44/122) kiana-hooks::hooks_config_v2 http_if_is_ignored
        PASS [   0.010s] ( 45/122) kiana-hooks::hooks_config_v2 if_condition_parsing_table
        PASS [   0.011s] ( 46/122) kiana-hooks::hooks_config_v2 if_on_unsupported_event_is_diagnostic
        PASS [   0.010s] ( 47/122) kiana-hooks::hooks_config_v2 invalid_if_is_disabled_with_diagnostic
        PASS [   0.011s] ( 48/122) kiana-hooks::hooks_config_v2 once_status_message_async_rewake_parse
        PASS [   0.015s] ( 49/122) kiana-hooks::hooks_config_v2 prompt_handler_model_optional
        PASS [   0.010s] ( 50/122) kiana-hooks::hooks_config_v2 prompt_handler_requires_prompt
        PASS [   0.012s] ( 51/122) kiana-hooks::hooks_config_v2 prompt_handler_timeout_bounds
        PASS [   0.011s] ( 52/122) kiana-hooks::hooks_config_v2 strict_and_lenient_agree_on_valid_config
        PASS [   0.115s] ( 53/122) kiana-hooks::hooks_async_rewake shutdown_kills_process_group
        PASS [   0.013s] ( 54/122) kiana-hooks::hooks_config_v2 unsupported_if_content_reports_diagnostic_at_the_field
        PASS [   0.011s] ( 55/122) kiana-hooks::hooks_config_v2 valid_if_compiles
        PASS [   0.015s] ( 56/122) kiana-hooks::hooks_config_v2 wrong_types_are_typed_errors_with_field_path
        PASS [   0.012s] ( 57/122) kiana-hooks::hooks_doc docs_event_matrix_matches_hook_event_all
        PASS [   0.017s] ( 58/122) kiana-hooks::hooks_event_matrix all_events_roundtrip_names
        PASS [   0.015s] ( 59/122) kiana-hooks::hooks_event_matrix new_event_metadata_matches_spec
        PASS [   0.205s] ( 60/122) kiana-hooks::hooks_event_matrix event_metadata_matrix_matches_snapshot
        PASS [   1.048s] ( 61/122) kiana-hooks::hooks_async_rewake timeout_does_not_wake
        PASS [   0.040s] ( 62/122) kiana-hooks::hooks_if if_and_matcher_are_anded
        FAIL [   5.047s] ( 63/122) kiana-hooks::hooks_async_rewake only_rewake_exit_two_produces_a_wakeup_key
  stdout ───

    running 1 test
    test only_rewake_exit_two_produces_a_wakeup_key ... FAILED

    failures:

    failures:
        only_rewake_exit_two_produces_a_wakeup_key

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 2 filtered out; finished in 5.03s

  stderr ───

    thread 'only_rewake_exit_two_produces_a_wakeup_key' (3825) panicked at crates/kiana-hooks/tests/hooks_async_rewake.rs:82:13:
    assertion `left == right` failed
      left: Timeout
     right: Success
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [  90.038s] ( 64/122) kiana-hooks::hooks_if if_absent_matches_all
        SLOW [>120.000s] (───────) kiana-hooks::hooks_if apply_patch_matches_each_file_header
        PASS [ 120.057s] ( 65/122) kiana-hooks::hooks_if apply_patch_matches_each_file_header
        PASS [  30.049s] ( 66/122) kiana-hooks::hooks_if if_tool_name_only
        SLOW [>120.000s] (───────) kiana-hooks::hooks_if if_bash_git_commit_matches_only_commit
        SLOW [>120.000s] (───────) kiana-hooks::hooks_if if_edit_path_glob
        FAIL [  30.044s] ( 67/122) kiana-hooks::hooks_if if_uses_input_rewritten_by_the_previous_hook
  stdout ───

    running 1 test
    test if_uses_input_rewritten_by_the_previous_hook ... FAILED

    failures:

    failures:
        if_uses_input_rewritten_by_the_previous_hook

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 8 filtered out; finished in 30.03s

  stderr ───

    thread 'if_uses_input_rewritten_by_the_previous_hook' (3897) panicked at crates/kiana-hooks/tests/hooks_if.rs:90:9:
    assertion `left == right` failed
      left: None
     right: Some(Object {"command": String("git commit -m ok")})
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [  30.036s] ( 68/122) kiana-hooks::hooks_if path_glob_matches_normalized_symlink_target
        PASS [   0.010s] ( 69/122) kiana-hooks::hooks_input_v2 all_events_serialize_without_null
        PASS [   0.227s] ( 70/122) kiana-hooks::hooks_input_v2 notification_json_has_message_and_type
        PASS [   0.247s] ( 71/122) kiana-hooks::hooks_input_v2 permission_request_json_has_suggestions
        PASS [   0.190s] ( 72/122) kiana-hooks::hooks_input_v2 pre_tool_use_json_is_byte_stable
        PASS [   0.209s] ( 73/122) kiana-hooks::hooks_input_v2 subagent_stop_json_has_agent_fields
        PASS [   0.211s] ( 74/122) kiana-hooks::hooks_input_v2 v1_field_subset_unchanged
        PASS [ 150.051s] ( 75/122) kiana-hooks::hooks_if if_edit_path_glob
        FAIL [   5.052s] ( 76/122) kiana-hooks::hooks_integration async_hooks_return_immediately_and_only_write_audit
  stdout ───

    running 1 test
    test async_hooks_return_immediately_and_only_write_audit ... FAILED

    failures:

    failures:
        async_hooks_return_immediately_and_only_write_audit

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 23 filtered out; finished in 5.04s

  stderr ───

    thread 'async_hooks_return_immediately_and_only_write_audit' (3926) panicked at crates/kiana-hooks/tests/hooks_integration.rs:627:9:
    async audit never finished
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.248s] ( 77/122) kiana-hooks::hooks_integration config_change_hook_timeout_is_warning
        PASS [ 180.053s] ( 78/122) kiana-hooks::hooks_if if_bash_git_commit_matches_only_commit
        FAIL [  30.036s] ( 79/122) kiana-hooks::hooks_integration config_change_hook_exit_two_denies
  stdout ───

    running 1 test
    test config_change_hook_exit_two_denies ... FAILED

    failures:

    failures:
        config_change_hook_exit_two_denies

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 23 filtered out; finished in 30.02s

  stderr ───

    thread 'config_change_hook_exit_two_denies' (3931) panicked at crates/kiana-hooks/tests/hooks_integration.rs:801:5:
    assertion `left == right` failed
      left: Passthrough
     right: Deny
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [  30.043s] ( 80/122) kiana-hooks::hooks_integration config_change_matcher_filters_on_source
  stdout ───

    running 1 test
    test config_change_matcher_filters_on_source ... FAILED

    failures:

    failures:
        config_change_matcher_filters_on_source

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 23 filtered out; finished in 30.03s

  stderr ───

    thread 'config_change_matcher_filters_on_source' (3939) panicked at crates/kiana-hooks/tests/hooks_integration.rs:934:9:
    assertion failed: outcome.warnings.is_empty()
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [  60.039s] ( 81/122) kiana-hooks::hooks_if read_matches_path_glob
        FAIL [  30.037s] ( 82/122) kiana-hooks::hooks_integration event_specific_exit_two_semantics
  stdout ───

    running 1 test
    test event_specific_exit_two_semantics ... FAILED

    failures:

    failures:
        event_specific_exit_two_semantics

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 23 filtered out; finished in 30.02s

  stderr ───

    thread 'event_specific_exit_two_semantics' (3949) panicked at crates/kiana-hooks/tests/hooks_integration.rs:704:5:
    assertion `left == right` failed
      left: []
     right: ["tool boom"]
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [  30.038s] ( 83/122) kiana-hooks::hooks_integration exit_one_only_warns_and_tool_continues
  stdout ───

    running 1 test
    test exit_one_only_warns_and_tool_continues ... FAILED

    failures:

    failures:
        exit_one_only_warns_and_tool_continues

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 23 filtered out; finished in 30.03s

  stderr ───

    thread 'exit_one_only_warns_and_tool_continues' (3952) panicked at crates/kiana-hooks/tests/hooks_integration.rs:125:5:
    assertion `left == right` failed
      left: Timeout
     right: Warning
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [  60.048s] ( 84/122) kiana-hooks::hooks_integration cwd_and_stdin_are_pinned_to_the_project_root
  stdout ───

    running 1 test
    test cwd_and_stdin_are_pinned_to_the_project_root has been running for over 60 seconds
    test cwd_and_stdin_are_pinned_to_the_project_root ... FAILED

    failures:

    failures:
        cwd_and_stdin_are_pinned_to_the_project_root

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 23 filtered out; finished in 60.04s

  stderr ───

    thread 'cwd_and_stdin_are_pinned_to_the_project_root' (3943) panicked at crates/kiana-hooks/tests/hooks_integration.rs:506:67:
    index out of bounds: the len is 0 but the index is 0
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [  30.041s] ( 85/122) kiana-hooks::hooks_integration invalid_json_output_only_warns
  stdout ───

    running 1 test
    test invalid_json_output_only_warns ... FAILED

    failures:

    failures:
        invalid_json_output_only_warns

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 23 filtered out; finished in 30.03s

  stderr ───

    thread 'invalid_json_output_only_warns' (3961) panicked at crates/kiana-hooks/tests/hooks_integration.rs:950:5:
    assertion `left == right` failed
      left: Timeout
     right: InvalidOutput
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [  30.036s] ( 86/122) kiana-hooks::hooks_integration json_contract_is_applied_and_additional_context_is_escaped
  stdout ───

    running 1 test
    test json_contract_is_applied_and_additional_context_is_escaped ... FAILED

    failures:

    failures:
        json_contract_is_applied_and_additional_context_is_escaped

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 23 filtered out; finished in 30.03s

  stderr ───

    thread 'json_contract_is_applied_and_additional_context_is_escaped' (3964) panicked at crates/kiana-hooks/tests/hooks_integration.rs:189:5:
    assertion `left == right` failed
      left: Passthrough
     right: Ask
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.034s] ( 87/122) kiana-hooks::hooks_integration missing_tool_name_is_a_typed_input_error
        FAIL [  90.042s] ( 88/122) kiana-hooks::hooks_integration deny_cap_downgrades_further_denials_to_ask
  stdout ───

    running 1 test
    test deny_cap_downgrades_further_denials_to_ask has been running for over 60 seconds
    test deny_cap_downgrades_further_denials_to_ask ... FAILED

    failures:

    failures:
        deny_cap_downgrades_further_denials_to_ask

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 23 filtered out; finished in 90.03s

  stderr ───

    thread 'deny_cap_downgrades_further_denials_to_ask' (3946) panicked at crates/kiana-hooks/tests/hooks_integration.rs:400:5:
    assertion `left == right` failed: outcome: HookOutcome { event: PreToolUse, decision: Passthrough, reason: None, updated_input: None, additional_context: [], system_messages: [], model_feedback: [], stop_reason: None, continue_execution: true, suppress_output: false, retry: None, warnings: ["user command hook `exit 2` timed out after 30s and its process group was killed", "user command hook `exit 2` timed out after 30s and its process group was killed", "user command hook `exit 2` timed out after 30s and its process group was killed"], runs: [HookRunRecord { event: PreToolUse, source: User, handler: Command, summary: "exit 2", outcome: Timeout, exit_code: Some(2), http_status: None, stdout: "", stderr: "", output_truncated: false, duration: 30.002053123s, asynchronous: false, status_message: None, warnings: ["user command hook `exit 2` timed out after 30s and its process group was killed"] }, HookRunRecord { event: PreToolUse, source: User, handler: Command, summary: "exit 2", outcome: Timeout, exit_code: Some(2), http_status: None, stdout: "", stderr: "", output_truncated: false, duration: 30.002423692s, asynchronous: false, status_message: None, warnings: ["user command hook `exit 2` timed out after 30s and its process group was killed"] }, HookRunRecord { event: PreToolUse, source: User, handler: Command, summary: "exit 2", outcome: Timeout, exit_code: Some(2), http_status: None, stdout: "", stderr: "", output_truncated: false, duration: 30.001813292s, asynchronous: false, status_message: None, warnings: ["user command hook `exit 2` timed out after 30s and its process group was killed"] }], deny_cap_reached: false }, state: HookTurnState { deny_count: 0, depth: 0 }
      left: Passthrough
     right: Deny
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [  60.042s] ( 89/122) kiana-hooks::hooks_integration injected_hook_environment_is_visible_and_large_output_is_truncated
  stdout ───

    running 1 test
    test injected_hook_environment_is_visible_and_large_output_is_truncated has been running for over 60 seconds
    test injected_hook_environment_is_visible_and_large_output_is_truncated ... FAILED

    failures:

    failures:
        injected_hook_environment_is_visible_and_large_output_is_truncated

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 23 filtered out; finished in 60.03s

  stderr ───

    thread 'injected_hook_environment_is_visible_and_large_output_is_truncated' (3958) panicked at crates/kiana-hooks/tests/hooks_integration.rs:541:35:
    index out of bounds: the len is 0 but the index is 0
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [  30.040s] ( 90/122) kiana-hooks::hooks_integration matcher_filters_tool_names
  stdout ───

    running 1 test
    test matcher_filters_tool_names ... FAILED

    failures:

    failures:
        matcher_filters_tool_names

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 23 filtered out; finished in 30.03s

  stderr ───

    thread 'matcher_filters_tool_names' (3971) panicked at crates/kiana-hooks/tests/hooks_integration.rs:102:5:
    assertion failed: matched.is_denied()
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [  30.037s] ( 91/122) kiana-hooks::hooks_integration plain_stdout_is_context_only_for_context_events
  stdout ───

    running 1 test
    test plain_stdout_is_context_only_for_context_events ... FAILED

    failures:

    failures:
        plain_stdout_is_context_only_for_context_events

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 23 filtered out; finished in 30.03s

  stderr ───

    thread 'plain_stdout_is_context_only_for_context_events' (3976) panicked at crates/kiana-hooks/tests/hooks_integration.rs:155:5:
    assertion `left == right` failed
      left: []
     right: ["remember this"]
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [  30.040s] ( 92/122) kiana-hooks::hooks_integration policy_hooks_can_still_deny_tool_events
  stdout ───

    running 1 test
    test policy_hooks_can_still_deny_tool_events ... FAILED

    failures:

    failures:
        policy_hooks_can_still_deny_tool_events

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 23 filtered out; finished in 30.03s

  stderr ───

    thread 'policy_hooks_can_still_deny_tool_events' (3982) panicked at crates/kiana-hooks/tests/hooks_integration.rs:893:5:
    assertion `left == right` failed
      left: Passthrough
     right: Deny
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [  30.046s] ( 93/122) kiana-hooks::hooks_integration pre_tool_use_exit_two_blocks_and_exposes_stderr_once
  stdout ───

    running 1 test
    test pre_tool_use_exit_two_blocks_and_exposes_stderr_once ... FAILED

    failures:

    failures:
        pre_tool_use_exit_two_blocks_and_exposes_stderr_once

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 23 filtered out; finished in 30.03s

  stderr ───

    thread 'pre_tool_use_exit_two_blocks_and_exposes_stderr_once' (3985) panicked at crates/kiana-hooks/tests/hooks_integration.rs:70:5:
    assertion `left == right` failed
      left: Passthrough
     right: Deny
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [  30.043s] ( 94/122) kiana-hooks::hooks_integration recursion_depth_is_a_typed_error_and_depth_is_forwarded
  stdout ───

    running 1 test
    test recursion_depth_is_a_typed_error_and_depth_is_forwarded ... FAILED

    failures:

    failures:
        recursion_depth_is_a_typed_error_and_depth_is_forwarded

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 23 filtered out; finished in 30.03s

  stderr ───

    thread 'recursion_depth_is_a_typed_error_and_depth_is_forwarded' (3988) panicked at crates/kiana-hooks/tests/hooks_integration.rs:476:5:
    assertion `left == right` failed
      left: []
     right: ["3"]
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.012s] ( 95/122) kiana-hooks::hooks_integration synchronous_hooks_observe_turn_cancellation
  stdout ───

    running 1 test
    test synchronous_hooks_observe_turn_cancellation ... FAILED

    failures:

    failures:
        synchronous_hooks_observe_turn_cancellation

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 23 filtered out; finished in 0.00s

  stderr ───

    thread 'synchronous_hooks_observe_turn_cancellation' (3999) panicked at crates/kiana-hooks/tests/hooks_integration.rs:1041:71:
    called `Result::unwrap()` on an `Err` value: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.236s] ( 96/122) kiana-hooks::hooks_integration timeout_kills_the_whole_process_group
        PASS [   0.036s] ( 97/122) kiana-hooks::hooks_integration untrusted_project_and_local_sources_are_not_loaded
        FAIL [  60.038s] ( 98/122) kiana-hooks::hooks_integration policy_config_change_hook_cannot_block
  stdout ───

    running 1 test
    test policy_config_change_hook_cannot_block has been running for over 60 seconds
    test policy_config_change_hook_cannot_block ... FAILED

    failures:

    failures:
        policy_config_change_hook_cannot_block

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 23 filtered out; finished in 60.03s

  stderr ───

    thread 'policy_config_change_hook_cannot_block' (3979) panicked at crates/kiana-hooks/tests/hooks_integration.rs:872:5:
    assertion `left == right` failed
      left: 2
     right: 1
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [  30.048s] ( 99/122) kiana-hooks::hooks_once once_failure_keeps_hook
  stdout ───

    running 1 test
    test once_failure_keeps_hook ... FAILED

    failures:

    failures:
        once_failure_keeps_hook

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 4 filtered out; finished in 30.03s

  stderr ───

    thread 'once_failure_keeps_hook' (4011) panicked at crates/kiana-hooks/tests/hooks_once.rs:81:9:
    assertion `left == right` failed
      left: Timeout
     right: Blocked
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [  60.069s] (100/122) kiana-hooks::hooks_integration stdin_carries_event_specific_fields
        FAIL [  60.049s] (101/122) kiana-hooks::hooks_integration updated_input_is_replaced_in_declaration_order
  stdout ───

    running 1 test
    test updated_input_is_replaced_in_declaration_order has been running for over 60 seconds
    test updated_input_is_replaced_in_declaration_order ... FAILED

    failures:

    failures:
        updated_input_is_replaced_in_declaration_order

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 23 filtered out; finished in 60.03s

  stderr ───

    thread 'updated_input_is_replaced_in_declaration_order' (4008) panicked at crates/kiana-hooks/tests/hooks_integration.rs:295:5:
    assertion `left == right` failed
      left: Object {"original": Bool(true)}
     right: Object {"a": Number(2)}
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [  30.084s] (102/122) kiana-hooks::hooks_once once_is_not_persisted
        FAIL [  90.043s] (103/122) kiana-hooks::hooks_integration sources_run_local_then_project_then_user_and_deny_wins
  stdout ───

    running 1 test
    test sources_run_local_then_project_then_user_and_deny_wins has been running for over 60 seconds
    test sources_run_local_then_project_then_user_and_deny_wins ... FAILED

    failures:

    failures:
        sources_run_local_then_project_then_user_and_deny_wins

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 23 filtered out; finished in 90.03s

  stderr ───

    thread 'sources_run_local_then_project_then_user_and_deny_wins' (3992) panicked at crates/kiana-hooks/tests/hooks_integration.rs:238:5:
    assertion `left == right` failed
      left: []
     right: ["local", "project", "user"]
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.146s] (104/122) kiana-hooks::hooks_prompt_handler invalid_prompt_json_is_non_blocking
        PASS [   0.053s] (105/122) kiana-hooks::hooks_prompt_handler prompt_hook_renders_arguments_and_parses_ok_false
        PASS [   0.032s] (106/122) kiana-hooks::hooks_prompt_handler prompt_hook_timeout_is_non_blocking
        PASS [   0.012s] (107/122) kiana-hooks::hooks_trust changed_content_produces_new_hash
        PASS [   0.012s] (108/122) kiana-hooks::hooks_trust hash_excludes_non_security_fields
        PASS [   0.011s] (109/122) kiana-hooks::hooks_trust hash_is_key_order_and_whitespace_insensitive
        PASS [   0.010s] (110/122) kiana-hooks::hooks_trust hash_is_stable_and_normalized
        PASS [   0.013s] (111/122) kiana-hooks::hooks_trust hash_version_change_invalidates_entries
        PASS [   0.010s] (112/122) kiana-hooks::hooks_trust identical_content_shares_hash
        FAIL [   0.014s] (113/122) kiana-hooks::http_hooks cross_origin_redirect_strips_all_configured_headers
  stdout ───

    running 1 test
    test cross_origin_redirect_strips_all_configured_headers ... FAILED

    failures:

    failures:
        cross_origin_redirect_strips_all_configured_headers

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 6 filtered out; finished in 0.00s

  stderr ───

    thread 'cross_origin_redirect_strips_all_configured_headers' (4051) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.012s] (114/122) kiana-hooks::http_hooks http_hook_timeout_is_reported_and_does_not_block
  stdout ───

    running 1 test
    test http_hook_timeout_is_reported_and_does_not_block ... FAILED

    failures:

    failures:
        http_hook_timeout_is_reported_and_does_not_block

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 6 filtered out; finished in 0.00s

  stderr ───

    thread 'http_hook_timeout_is_reported_and_does_not_block' (4053) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.012s] (115/122) kiana-hooks::http_hooks loopback_http_hook_is_allowed_and_json_output_applies
  stdout ───

    running 1 test
    test loopback_http_hook_is_allowed_and_json_output_applies ... FAILED

    failures:

    failures:
        loopback_http_hook_is_allowed_and_json_output_applies

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 6 filtered out; finished in 0.00s

  stderr ───

    thread 'loopback_http_hook_is_allowed_and_json_output_applies' (4055) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.013s] (116/122) kiana-hooks::http_hooks non_success_status_is_a_warning_only
  stdout ───

    running 1 test
    test non_success_status_is_a_warning_only ... FAILED

    failures:

    failures:
        non_success_status_is_a_warning_only

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 6 filtered out; finished in 0.00s

  stderr ───

    thread 'non_success_status_is_a_warning_only' (4057) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.012s] (117/122) kiana-hooks::http_hooks plain_text_http_body_is_rejected
  stdout ───

    running 1 test
    test plain_text_http_body_is_rejected ... FAILED

    failures:

    failures:
        plain_text_http_body_is_rejected

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 6 filtered out; finished in 0.00s

  stderr ───

    thread 'plain_text_http_body_is_rejected' (4059) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.015s] (118/122) kiana-hooks::http_hooks redirect_to_cloud_metadata_is_rejected
  stdout ───

    running 1 test
    test redirect_to_cloud_metadata_is_rejected ... FAILED

    failures:

    failures:
        redirect_to_cloud_metadata_is_rejected

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 6 filtered out; finished in 0.00s

  stderr ───

    thread 'redirect_to_cloud_metadata_is_rejected' (4061) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [   0.015s] (119/122) kiana-hooks::http_hooks url_allowlist_blocks_non_matching_hosts
  stdout ───

    running 1 test
    test url_allowlist_blocks_non_matching_hosts ... FAILED

    failures:

    failures:
        url_allowlist_blocks_non_matching_hosts

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 6 filtered out; finished in 0.00s

  stderr ───

    thread 'url_allowlist_blocks_non_matching_hosts' (4063) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [  30.042s] (120/122) kiana-hooks::hooks_once once_json_deny_with_exit_zero_keeps_hook
  stdout ───

    running 1 test
    test once_json_deny_with_exit_zero_keeps_hook ... FAILED

    failures:

    failures:
        once_json_deny_with_exit_zero_keeps_hook

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 4 filtered out; finished in 30.03s

  stderr ───

    thread 'once_json_deny_with_exit_zero_keeps_hook' (4024) panicked at crates/kiana-hooks/tests/hooks_once.rs:104:13:
    assertion `left == right` failed
      left: Passthrough
     right: Deny
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        FAIL [  30.038s] (121/122) kiana-hooks::hooks_once once_success_removes_hook
  stdout ───

    running 1 test
    test once_success_removes_hook ... FAILED

    failures:

    failures:
        once_success_removes_hook

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 4 filtered out; finished in 30.03s

  stderr ───

    thread 'once_success_removes_hook' (4027) panicked at crates/kiana-hooks/tests/hooks_once.rs:62:5:
    assertion `left == right` failed
      left: Timeout
     right: Success
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [  60.059s] (122/122) kiana-hooks::hooks_once status_message_reaches_run_and_audit_records
────────────
     Summary [ 455.550s] 122 tests run: 91 passed (3 slow), 31 failed, 0 skipped
        FAIL [   5.047s] ( 63/122) kiana-hooks::hooks_async_rewake only_rewake_exit_two_produces_a_wakeup_key
        FAIL [  30.044s] ( 67/122) kiana-hooks::hooks_if if_uses_input_rewritten_by_the_previous_hook
        FAIL [   5.052s] ( 76/122) kiana-hooks::hooks_integration async_hooks_return_immediately_and_only_write_audit
        FAIL [  30.036s] ( 79/122) kiana-hooks::hooks_integration config_change_hook_exit_two_denies
        FAIL [  30.043s] ( 80/122) kiana-hooks::hooks_integration config_change_matcher_filters_on_source
        FAIL [  30.037s] ( 82/122) kiana-hooks::hooks_integration event_specific_exit_two_semantics
        FAIL [  30.038s] ( 83/122) kiana-hooks::hooks_integration exit_one_only_warns_and_tool_continues
        FAIL [  60.048s] ( 84/122) kiana-hooks::hooks_integration cwd_and_stdin_are_pinned_to_the_project_root
        FAIL [  30.041s] ( 85/122) kiana-hooks::hooks_integration invalid_json_output_only_warns
        FAIL [  30.036s] ( 86/122) kiana-hooks::hooks_integration json_contract_is_applied_and_additional_context_is_escaped
        FAIL [  90.042s] ( 88/122) kiana-hooks::hooks_integration deny_cap_downgrades_further_denials_to_ask
        FAIL [  60.042s] ( 89/122) kiana-hooks::hooks_integration injected_hook_environment_is_visible_and_large_output_is_truncated
        FAIL [  30.040s] ( 90/122) kiana-hooks::hooks_integration matcher_filters_tool_names
        FAIL [  30.037s] ( 91/122) kiana-hooks::hooks_integration plain_stdout_is_context_only_for_context_events
        FAIL [  30.040s] ( 92/122) kiana-hooks::hooks_integration policy_hooks_can_still_deny_tool_events
        FAIL [  30.046s] ( 93/122) kiana-hooks::hooks_integration pre_tool_use_exit_two_blocks_and_exposes_stderr_once
        FAIL [  30.043s] ( 94/122) kiana-hooks::hooks_integration recursion_depth_is_a_typed_error_and_depth_is_forwarded
        FAIL [   0.012s] ( 95/122) kiana-hooks::hooks_integration synchronous_hooks_observe_turn_cancellation
        FAIL [  60.038s] ( 98/122) kiana-hooks::hooks_integration policy_config_change_hook_cannot_block
        FAIL [  30.048s] ( 99/122) kiana-hooks::hooks_once once_failure_keeps_hook
        FAIL [  60.049s] (101/122) kiana-hooks::hooks_integration updated_input_is_replaced_in_declaration_order
        FAIL [  90.043s] (103/122) kiana-hooks::hooks_integration sources_run_local_then_project_then_user_and_deny_wins
        FAIL [   0.014s] (113/122) kiana-hooks::http_hooks cross_origin_redirect_strips_all_configured_headers
        FAIL [   0.012s] (114/122) kiana-hooks::http_hooks http_hook_timeout_is_reported_and_does_not_block
        FAIL [   0.012s] (115/122) kiana-hooks::http_hooks loopback_http_hook_is_allowed_and_json_output_applies
        FAIL [   0.013s] (116/122) kiana-hooks::http_hooks non_success_status_is_a_warning_only
        FAIL [   0.012s] (117/122) kiana-hooks::http_hooks plain_text_http_body_is_rejected
        FAIL [   0.015s] (118/122) kiana-hooks::http_hooks redirect_to_cloud_metadata_is_rejected
        FAIL [   0.015s] (119/122) kiana-hooks::http_hooks url_allowlist_blocks_non_matching_hosts
        FAIL [  30.042s] (120/122) kiana-hooks::hooks_once once_json_deny_with_exit_zero_keeps_hook
        FAIL [  30.038s] (121/122) kiana-hooks::hooks_once once_success_removes_hook
error: test run failed
```

</details>

<details>
<summary><code>python3 scripts/check_architecture.py --check-ratchet</code>（退出码 0）</summary>

```text
[PASS] ratchet (scanned_files=1610, baseline_entries=533, data_table_exempt_files=0, data_table_prod_lines=0)
Architecture checks: PASS (1/1)
```

</details>

<details>
<summary><code>cargo clippy -p kiana-hooks --all-targets --no-deps -- -D warnings</code>（退出码 101）</summary>

```text
    Blocking waiting for file lock on build directory
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-sandbox v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sandbox)
    Checking kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
    Checking kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
    Checking kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
    Checking kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
    Checking kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
    Checking kiana-hooks v0.1.0 (/home/ctyun/code/kiana/crates/kiana-hooks)
error: this `MutexGuard` is held across an await point
   --> crates/kiana-hooks/tests/hooks_prompt_handler.rs:134:9
    |
134 |     let records = audit.0.lock().unwrap();
    |         ^^^^^^^
    |
    = help: consider using an async-aware `Mutex` type or ensuring the `MutexGuard` is dropped before calling `await`
note: these are all the await points this lock is held through
   --> crates/kiana-hooks/tests/hooks_prompt_handler.rs:150:36
    |
150 |         runner.run_event(&matched).await.unwrap().decision,
    |                                    ^^^^^
...
153 |     assert!(runner.run_event(&matched).await.unwrap().runs.is_empty());
    |                                        ^^^^^
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#await_holding_lock
    = note: `-D clippy::await-holding-lock` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(clippy::await_holding_lock)]`

error: could not compile `kiana-hooks` (test "hooks_prompt_handler") due to 1 previous error
warning: build failed, waiting for other jobs to finish...
```

</details>

<details>
<summary><code>cargo clippy -p kiana-hooks --lib --test hooks_config_v2 --no-deps -- -D warnings</code>（退出码 0）</summary>

```text
    Blocking waiting for file lock on build directory
    Checking kiana-hooks v0.1.0 (/home/ctyun/code/kiana/crates/kiana-hooks)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 58.57s
```

</details>

<details>
<summary>单次 shell 用例复测及进程观察</summary>

```text
/data/cargo-target/debug/deps/hooks_async_rewake-15c72d5c60d4af43 --exact only_rewake_exit_two_produces_a_wakeup_key --nocapture
0.043s: child sh is already a zombie

running 1 test

thread 'only_rewake_exit_two_produces_a_wakeup_key' (5) panicked at crates/kiana-hooks/tests/hooks_async_rewake.rs:82:13:
assertion `left == right` failed
  left: Timeout
 right: Success
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace
test only_rewake_exit_two_produces_a_wakeup_key ... FAILED

failures:

failures:
    only_rewake_exit_two_produces_a_wakeup_key

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 2 filtered out; finished in 5.03s

exit code: 101, elapsed: 5.033s
```

</details>
