# WP04-S4 验收报告

基线提交 `e92ad173ac436b79c55dfe32195d39a84a3c1846`。改动保留在工作区。

> 注：本报告记录 S4 交付时的状态。其中「与冻结测试
> `rule_parse::display_text_with_reason_and_actions` 的冲突」已由后续修复切片 WP04-S4b 解决
> （对象形状错误且无可用 `tool` 时改为 Dropped、不追加规则），最终行为见
> `WP04-S4b_result.md`，两切片同批提交。

## 1. 改动文件和行为

| 文件 | 行为变化 |
| --- | --- |
| `crates/kiana-permissions/src/rule_parse.rs` | 增加带诊断代码的 `summary()`，保留既有 `Display`。 |
| `crates/kiana-permissions/src/path_glob.rs` | 增加 `is_unparsed()`，供引擎识别解析阶段已经恢复的路径规则。 |
| `crates/kiana-permissions/src/policy.rs` | 保留解析和编译诊断及 settings 键路径，按序提供快照。按规则形状与数组决策执行恢复。CLI flags 新增 ask，并保存无文件路径的解析诊断。 |
| `crates/kiana-core/src/json.rs` | 重导出已有的 JS 语义 JSON 序列化函数，用于诊断的原始对象文本。 |
| `crates/kiana-session/src/agent_session/core_init.rs` | 初始化会话配置快照时追加引擎规则诊断，strict 同键诊断优先。 |
| `crates/kiana-session/src/agent_session/setup.rs` | 按有效配置与 cwd 构造诊断用引擎，复用 strict 去重逻辑。 |
| `crates/kiana-session/src/agent_session/permissions_api.rs` | 补充 `settings_config_diagnostics()` 的诊断范围。 |
| `crates/kiana-coding-agent/src/cli/args.rs` | 支持 `--ask <rule>` 和 `--ask=<rule>`，在会话创建前检查权限参数，含 glob 编译期能发现的语法错误。同步帮助。 |
| `crates/kiana-coding-agent/src/app.rs` | 将 ask 覆盖传入 flags 和会话。覆盖解析诊断进入现有运行时汇总。 |
| `crates/kiana-permissions/tests/rule_diagnostics.rs` | 保留原有 raw 测试，增加 AC13、AC14、AC15、AC16、AC19 五个测试。 |
| `crates/kiana-session/tests/permissions_integration.rs` | 验证同一 user settings 中的规则错误经启动与会话快照两条通道可读。 |
| `crates/kiana-coding-agent/tests/args.rs` | 验证权限参数错误、原文、ask 两种取值语法与缺值处理，扩展帮助继续做完整文本比较。 |
| `crates/kiana-coding-agent/tests/permission_cli.rs` | 验证 ask-only flags 的引擎决策，以及非法 deny 在 `--print` 子进程中带诊断退出。 |
| `crates/kiana-coding-agent/tests/golden/help.txt` | 补充 `--ask` 帮助行。 |

## 2. 新增验收

- **AC13** 单条 `permissions.deny.0` 诊断携带 `unbalanced-bracket`、Error 与 Tool-wide 处置。断言原文、字符上限、`Display`、有无键路径的 `summary()` 以及重复读取一致。
- **AC14** workspace 模式下，read、ls、grep、find 的越界读均被 Deny。write 仍按原策略判定，普通 bash 为 Ask，web_fetch 为 Deny。三条诊断分别校验代码、键路径、严重度和 Tool-wide 处置，同时锁定先解析后编译的顺序。
- **AC15** workspace 模式下三个非法 Allow 均报 Warning/Dropped。工作区外读写与网络请求未获放行。写入测试从工作区外的请求 cwd 解析相对路径 `./secret/x`，使测试能区分规则放行和 workspace 的默认放行。
- **AC16** deny 的数字与 null、ask 的空对象、allow 的布尔、rules 的字符串和空数组分别验证。显式冲突和缺失 decision 的 deny 对象仍执行 Deny。独立 rules 缺 decision 的规则被丢弃。
- **AC17** 启动与会话快照的同一诊断包含键路径和代码。参数错误保留输入和旧空白 allow 文案。进程级用例设 10 秒上限，断言非法 deny 的 `--print` 退出码为 1。合法 ask 经 flags 按路径匹配，缺值和等号写法均有测试。
- **AC18** 属于 S6。本切片覆盖 AC17 和 AC19。
- **AC19** 枚举危险 glob、设置类型、恢复形状和程序化 CLI flags，检查诊断与规则数守恒。decision 冲突的 Dropped 描述对象字段，规则按数组决策执行，因此单独检查。编译失败的 Allow 会留在策略里且不匹配，在 AC15 单独验证。

以下摘录保留命令原始输出中的匹配、通过、失败和汇总行。完整日志路径随命令列出。

完整输出保存在 `/tmp/wp04-s4-list-permissions.txt`。

```text
$ cargo nextest list -p kiana-permissions --test rule_diagnostics
    Finished `test` profile [unoptimized] target(s) in 2.84s
kiana-permissions::rule_diagnostics diagnostics_have_key_path_code_and_disposition
kiana-permissions::rule_diagnostics entry_type_and_decision_errors
kiana-permissions::rule_diagnostics every_invalid_rule_produces_a_diagnostic
kiana-permissions::rule_diagnostics invalid_allow_is_dropped_and_never_grants
kiana-permissions::rule_diagnostics invalid_deny_ask_downgrade_to_action_tool_wide
kiana-permissions::rule_diagnostics raw_is_truncated
$ echo $?
0
```

完整输出保存在 `/tmp/wp04-s4-list-session.txt`。

```text
$ cargo nextest list -p kiana-session --test permissions_integration -E 'test(malformed_permission_rule_is_reported)'
    Finished `test` profile [unoptimized] target(s) in 2m 03s
kiana-session::permissions_integration malformed_permission_rule_is_reported
$ echo $?
0
```

完整输出保存在 `/tmp/wp04-s4-list-args.txt`。

```text
$ cargo nextest list -p kiana-coding-agent --test args -E 'test(invalid_permission_rule_is_an_error)'
    Finished `test` profile [unoptimized] target(s) in 2m 44s
kiana-coding-agent::args invalid_permission_rule_is_an_error
$ echo $?
0
```

完整输出保存在 `/tmp/wp04-s4-list-cli.txt`。

```text
$ cargo nextest list -p kiana-coding-agent --test permission_cli -E 'test(invalid_permission_rule_exits_1_in_print_mode)'
    Finished `test` profile [unoptimized] target(s) in 3.77s
kiana-coding-agent::permission_cli invalid_permission_rule_exits_1_in_print_mode
$ echo $?
0
```

完整输出保存在 `/tmp/wp04-s4-ac-permissions.txt`。

```text
$ cargo nextest run -p kiana-permissions --test rule_diagnostics
    Starting 6 tests across 1 binary
        PASS [   0.011s] (1/6) kiana-permissions::rule_diagnostics raw_is_truncated
        PASS [   0.012s] (2/6) kiana-permissions::rule_diagnostics diagnostics_have_key_path_code_and_disposition
        PASS [   0.012s] (3/6) kiana-permissions::rule_diagnostics invalid_allow_is_dropped_and_never_grants
        PASS [   0.016s] (4/6) kiana-permissions::rule_diagnostics entry_type_and_decision_errors
        PASS [   0.016s] (5/6) kiana-permissions::rule_diagnostics invalid_deny_ask_downgrade_to_action_tool_wide
        PASS [   0.020s] (6/6) kiana-permissions::rule_diagnostics every_invalid_rule_produces_a_diagnostic
     Summary [   0.021s] 6 tests run: 6 passed, 0 skipped
$ echo $?
0
```

完整输出保存在 `/tmp/wp04-s4-ac-session.txt`。

```text
$ cargo nextest run -p kiana-session --test permissions_integration
    Starting 27 tests across 1 binary
        PASS [   0.649s] ( 4/27) kiana-session::permissions_integration malformed_permission_rule_is_reported
     Summary [   1.539s] 27 tests run: 27 passed, 0 skipped
$ echo $?
0
```

完整输出保存在 `/tmp/wp04-s4-ac-args.txt`。

```text
$ cargo nextest run -p kiana-coding-agent --test args
    Starting 125 tests across 1 binary
        PASS [   0.011s] ( 19/125) kiana-coding-agent::args help_with_extensions_matches_ts_golden
        PASS [   0.012s] ( 24/125) kiana-coding-agent::args invalid_permission_rule_is_an_error
        PASS [   0.010s] (102/125) kiana-coding-agent::args permission_flags_accept_equals_values
        PASS [   0.013s] (105/125) kiana-coding-agent::args permission_flags_report_missing_values_at_end_of_args
     Summary [   0.104s] 125 tests run: 125 passed, 0 skipped
$ echo $?
0
```

完整输出保存在 `/tmp/wp04-s4-ac-cli.txt`。

```text
$ cargo nextest run -p kiana-coding-agent --test permission_cli
    Starting 9 tests across 1 binary
        PASS [   0.014s] (8/9) kiana-coding-agent::permission_cli parses_all_permission_flags
        PASS [   0.702s] (9/9) kiana-coding-agent::permission_cli invalid_permission_rule_exits_1_in_print_mode
     Summary [   0.703s] 9 tests run: 9 passed, 0 skipped
$ echo $?
0
```

## 3. 回归和自检

Rust 命令使用 `RUSTC_WRAPPER=`、`CARGO_TARGET_DIR=/data/cargo-target`。按顺序运行各组命令，构建并发上限为 2。

完整输出保存在 `/tmp/wp04-s4-build-env.txt`。

```text
$ cargo build -p kiana-env
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.44s
$ echo $?
0
```

完整输出保存在 `/tmp/wp04-s4-check-all.txt`。

```text
$ cargo check -p kiana-permissions -p kiana-session -p kiana-coding-agent
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 26s
$ echo $?
0
```

完整输出保存在 `/tmp/wp04-s4-check-permissions-tests.txt`。

```text
$ cargo check -p kiana-permissions --tests
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2.31s
$ echo $?
0
```

完整输出保存在 `/tmp/wp04-s4-check-session-tests.txt`。

```text
$ cargo check -p kiana-session --tests
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 53s
$ echo $?
0
```

完整输出保存在 `/tmp/wp04-s4-check-cli-tests.txt`。

```text
$ cargo check -p kiana-coding-agent --tests
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 34s
$ echo $?
0
```

完整输出保存在 `/tmp/wp04-s4-full-permissions.txt`。

```text
$ cargo nextest run -p kiana-permissions
    Starting 251 tests across 12 binaries
        FAIL [   0.014s] (214/251) kiana-permissions::rule_parse display_text_with_reason_and_actions
     Summary [   0.212s] 251 tests run: 250 passed, 1 failed, 0 skipped
        FAIL [   0.014s] (214/251) kiana-permissions::rule_parse display_text_with_reason_and_actions
error: test run failed
$ echo $?
100
```

完整输出保存在 `/tmp/wp04-s4-regression-session.txt`。

```text
$ cargo nextest run -p kiana-session --test config_single_source
    Starting 4 tests across 1 binary
     Summary [   0.925s] 4 tests run: 4 passed, 0 skipped
$ echo $?
0
```

完整输出保存在 `/tmp/wp04-s4-regression-cli.txt`。

```text
$ cargo nextest run -p kiana-coding-agent --test cli_smoke
    Starting 16 tests across 1 binary
        FAIL [   1.370s] ( 9/16) kiana-coding-agent::cli_smoke serve_mode_serves_health_and_events_then_shuts_down_on_sigint
     Summary [   4.018s] 16 tests run: 15 passed, 1 failed, 0 skipped
        FAIL [   1.370s] ( 9/16) kiana-coding-agent::cli_smoke serve_mode_serves_health_and_events_then_shuts_down_on_sigint
error: test run failed
$ echo $?
100
```

完整输出保存在 `/tmp/wp04-s4-full-session.txt`。

```text
$ cargo nextest run -p kiana-session
    Starting 1072 tests across 120 binaries (5 tests skipped)
        FAIL [   0.024s] ( 359/1072) kiana-session work_context::tests::delegate_created_works_do_not_require_focus
        FAIL [   0.025s] ( 361/1072) kiana-session work_context::tests::clearing_the_focus_marker_and_corrupt_data_fail_closed
        FAIL [   0.024s] ( 362/1072) kiana-session work_context::tests::resolve_scope_applies_focus_and_excludes_other_work
        FAIL [   0.027s] ( 363/1072) kiana-session work_context::tests::legacy_opt_in_bypasses_focus_required
        FAIL [   0.018s] ( 364/1072) kiana-session work_context::tests::work_focus_required_when_a_user_work_exists_without_focus
        FAIL [   0.019s] ( 365/1072) kiana-session work_context::tests::unavailable_scope_fails_closed_unless_explicitly_degraded
        FAIL [   0.024s] ( 369/1072) kiana-session work_context::tests::resolve_scope_survives_a_marker_that_is_pruned_from_the_projection
        FAIL [   0.750s] ( 400/1072) kiana-session::agent_session_bash_persistence executes_bash_commands_and_records_the_result
        FAIL [   0.934s] ( 711/1072) kiana-session::continuity_wiring bash_background_returns_task_id_and_delivers_terminal_notification
        FAIL [   0.055s] ( 820/1072) kiana-session::porting_e2e workspace_write_shell_uses_real_bubblewrap_or_reports_backend_unavailable
        FAIL [   0.756s] ( 913/1072) kiana-session::security_baseline default_shell_runs_in_the_workspace_sandbox
        FAIL [   0.021s] (1035/1072) kiana-session::telemetry_wiring flush_exports_traces_logs_and_metrics
        FAIL [  25.842s] (1055/1072) kiana-session::sdk_session_manager derives_cwd_from_an_explicit_session_manager_when_cwd_is_omitted
        FAIL [  26.382s] (1063/1072) kiana-session::sdk_session_manager exposes_current_session_state_to_the_builtin_bash_tool
     Summary [  94.821s] 1072 tests run: 1058 passed, 14 failed, 5 skipped
        FAIL [   0.024s] ( 359/1072) kiana-session work_context::tests::delegate_created_works_do_not_require_focus
        FAIL [   0.025s] ( 361/1072) kiana-session work_context::tests::clearing_the_focus_marker_and_corrupt_data_fail_closed
        FAIL [   0.024s] ( 362/1072) kiana-session work_context::tests::resolve_scope_applies_focus_and_excludes_other_work
        FAIL [   0.027s] ( 363/1072) kiana-session work_context::tests::legacy_opt_in_bypasses_focus_required
        FAIL [   0.018s] ( 364/1072) kiana-session work_context::tests::work_focus_required_when_a_user_work_exists_without_focus
        FAIL [   0.019s] ( 365/1072) kiana-session work_context::tests::unavailable_scope_fails_closed_unless_explicitly_degraded
        FAIL [   0.024s] ( 369/1072) kiana-session work_context::tests::resolve_scope_survives_a_marker_that_is_pruned_from_the_projection
        FAIL [   0.750s] ( 400/1072) kiana-session::agent_session_bash_persistence executes_bash_commands_and_records_the_result
        FAIL [   0.934s] ( 711/1072) kiana-session::continuity_wiring bash_background_returns_task_id_and_delivers_terminal_notification
        FAIL [   0.055s] ( 820/1072) kiana-session::porting_e2e workspace_write_shell_uses_real_bubblewrap_or_reports_backend_unavailable
        FAIL [   0.756s] ( 913/1072) kiana-session::security_baseline default_shell_runs_in_the_workspace_sandbox
        FAIL [   0.021s] (1035/1072) kiana-session::telemetry_wiring flush_exports_traces_logs_and_metrics
        FAIL [  25.842s] (1055/1072) kiana-session::sdk_session_manager derives_cwd_from_an_explicit_session_manager_when_cwd_is_omitted
        FAIL [  26.382s] (1063/1072) kiana-session::sdk_session_manager exposes_current_session_state_to_the_builtin_bash_tool
error: test run failed
$ echo $?
100
```

完整输出保存在 `/tmp/wp04-s4-full-cli.txt`。

```text
$ cargo nextest run -p kiana-coding-agent
    Starting 575 tests across 35 binaries (5 tests skipped)
        FAIL [   0.018s] (342/575) kiana-coding-agent::config_cli extends_cycle_exits_one
        FAIL [   0.017s] (344/575) kiana-coding-agent::config_cli inline_settings_set_model
        FAIL [   0.011s] (346/575) kiana-coding-agent::config_cli later_settings_wins
        FAIL [   0.012s] (347/575) kiana-coding-agent::config_cli legacy_session_still_resumes
        FAIL [   0.011s] (348/575) kiana-coding-agent::config_cli no_config_ignores_user_settings
        FAIL [   0.012s] (349/575) kiana-coding-agent::config_cli no_config_skips_bootstrap_proxy
        FAIL [   0.014s] (350/575) kiana-coding-agent::config_cli no_config_still_applies_cli
        FAIL [   0.014s] (351/575) kiana-coding-agent::config_cli profile_sets_model
        FAIL [   0.016s] (352/575) kiana-coding-agent::config_cli removing_flags_restores_baseline_fingerprint
        FAIL [   0.014s] (353/575) kiana-coding-agent::config_cli settings_file_sets_model
        FAIL [   0.014s] (354/575) kiana-coding-agent::config_cli source_order_is_argv_order
        FAIL [   0.013s] (355/575) kiana-coding-agent::config_cli stdin_settings_set_model
        FAIL [   0.013s] (356/575) kiana-coding-agent::config_cli unknown_env_profile
        FAIL [   0.013s] (357/575) kiana-coding-agent::config_cli unknown_profile_exits_one
        FAIL [   0.013s] (358/575) kiana-coding-agent::config_crash kill_minus_nine_leaves_valid_session
        FAIL [   0.015s] (361/575) kiana-coding-agent::config_env_e2e project_env_cannot_override_path
        FAIL [   0.009s] (362/575) kiana-coding-agent::config_env_e2e settings_env_reaches_bash_child
        FAIL [   0.012s] (363/575) kiana-coding-agent::config_env_e2e project_env_does_not_set_provider_key
        FAIL [   0.011s] (364/575) kiana-coding-agent::config_headless headless_denies_bash_with_reason
        FAIL [   0.012s] (365/575) kiana-coding-agent::config_env_e2e user_env_sets_provider_key
        FAIL [   0.013s] (366/575) kiana-coding-agent::config_headless headless_output_has_no_ansi
        FAIL [   1.342s] (378/575) kiana-coding-agent::cli_smoke serve_mode_serves_health_and_events_then_shuts_down_on_sigint
        FAIL [   0.033s] (473/575) kiana-coding-agent::package_command_paths accepts_a_managed_install_marker_with_a_utf8_bom
        FAIL [   0.025s] (474/575) kiana-coding-agent::package_command_paths allows_explicit_self_update_checks_when_automatic_checks_are_disabled
        FAIL [   0.026s] (482/575) kiana-coding-agent::package_command_paths fails_self_update_when_renamed_npm_package_installation_fails
        FAIL [   0.028s] (484/575) kiana-coding-agent::package_command_paths installs_the_active_package_name_from_the_update_check_during_self_update
        FAIL [   0.024s] (485/575) kiana-coding-agent::package_command_paths keeps_the_managed_release_active_when_its_update_fails
        FAIL [   0.028s] (486/575) kiana-coding-agent::package_command_paths keeps_npm_self_updates_non_managed_when_the_managed_environment_is_inherited
        FAIL [   0.028s] (490/575) kiana-coding-agent::package_command_paths rejects_a_concurrent_managed_update
        FAIL [   0.036s] (491/575) kiana-coding-agent::package_command_paths prints_a_pnpm_metadata_hint_when_self_update_fails
        FAIL [   0.038s] (492/575) kiana-coding-agent::package_command_paths rejects_forced_managed_reinstalls
        FAIL [   0.032s] (495/575) kiana-coding-agent::package_command_paths reports_invalid_managed_install_markers
        FAIL [   0.036s] (496/575) kiana-coding-agent::package_command_paths removes_older_managed_releases_after_an_update
        FAIL [   0.037s] (497/575) kiana-coding-agent::package_command_paths reports_mkdtemp_failures_with_the_node_mkdtemp_syscall
        FAIL [   0.031s] (499/575) kiana-coding-agent::package_command_paths reports_self_update_check_failures
        FAIL [   0.033s] (500/575) kiana-coding-agent::package_command_paths reports_self_update_unavailable_with_the_executable_location
        FAIL [   0.027s] (501/575) kiana-coding-agent::package_command_paths reports_stale_lock_removal_failures_with_the_rmdir_syscall
        FAIL [   0.022s] (503/575) kiana-coding-agent::package_command_paths retries_a_transient_self_update_version_check
        FAIL [   0.028s] (515/575) kiana-coding-agent::package_command_paths updates_installer_managed_kiana_through_a_staged_immutable_release
        FAIL [   0.028s] (518/575) kiana-coding-agent::package_command_paths uses_the_current_package_name_when_the_update_check_omits_package_name
        FAIL [   0.014s] (530/575) kiana-coding-agent::product_e2e e2e_a_create_zero_run_work_and_carry_its_header_into_the_request
        FAIL [   0.013s] (531/575) kiana-coding-agent::product_e2e e2e_b_work_scope_isolates_a_from_b_across_a_b_a
        FAIL [   0.012s] (532/575) kiana-coding-agent::product_e2e e2e_c_rpc_approval_allow_executes_and_reject_has_no_side_effect
        FAIL [   0.015s] (533/575) kiana-coding-agent::product_e2e e2e_d_verify_never_accepts_without_evidence_and_records_user_override
        FAIL [   0.015s] (534/575) kiana-coding-agent::product_e2e e2e_default_permissions_allow_inside_and_deny_escape_paths
        FAIL [   0.024s] (536/575) kiana-coding-agent::product_e2e e2e_nested_disallowed_tool_is_denied_by_the_subagent_scope
     Summary [  28.838s] 575 tests run: 529 passed, 46 failed, 5 skipped
        FAIL [   0.018s] (342/575) kiana-coding-agent::config_cli extends_cycle_exits_one
        FAIL [   0.017s] (344/575) kiana-coding-agent::config_cli inline_settings_set_model
        FAIL [   0.011s] (346/575) kiana-coding-agent::config_cli later_settings_wins
        FAIL [   0.012s] (347/575) kiana-coding-agent::config_cli legacy_session_still_resumes
        FAIL [   0.011s] (348/575) kiana-coding-agent::config_cli no_config_ignores_user_settings
        FAIL [   0.012s] (349/575) kiana-coding-agent::config_cli no_config_skips_bootstrap_proxy
        FAIL [   0.014s] (350/575) kiana-coding-agent::config_cli no_config_still_applies_cli
        FAIL [   0.014s] (351/575) kiana-coding-agent::config_cli profile_sets_model
        FAIL [   0.016s] (352/575) kiana-coding-agent::config_cli removing_flags_restores_baseline_fingerprint
        FAIL [   0.014s] (353/575) kiana-coding-agent::config_cli settings_file_sets_model
        FAIL [   0.014s] (354/575) kiana-coding-agent::config_cli source_order_is_argv_order
        FAIL [   0.013s] (355/575) kiana-coding-agent::config_cli stdin_settings_set_model
        FAIL [   0.013s] (356/575) kiana-coding-agent::config_cli unknown_env_profile
        FAIL [   0.013s] (357/575) kiana-coding-agent::config_cli unknown_profile_exits_one
        FAIL [   0.013s] (358/575) kiana-coding-agent::config_crash kill_minus_nine_leaves_valid_session
        FAIL [   0.015s] (361/575) kiana-coding-agent::config_env_e2e project_env_cannot_override_path
        FAIL [   0.009s] (362/575) kiana-coding-agent::config_env_e2e settings_env_reaches_bash_child
        FAIL [   0.012s] (363/575) kiana-coding-agent::config_env_e2e project_env_does_not_set_provider_key
        FAIL [   0.011s] (364/575) kiana-coding-agent::config_headless headless_denies_bash_with_reason
        FAIL [   0.012s] (365/575) kiana-coding-agent::config_env_e2e user_env_sets_provider_key
        FAIL [   0.013s] (366/575) kiana-coding-agent::config_headless headless_output_has_no_ansi
        FAIL [   1.342s] (378/575) kiana-coding-agent::cli_smoke serve_mode_serves_health_and_events_then_shuts_down_on_sigint
        FAIL [   0.033s] (473/575) kiana-coding-agent::package_command_paths accepts_a_managed_install_marker_with_a_utf8_bom
        FAIL [   0.025s] (474/575) kiana-coding-agent::package_command_paths allows_explicit_self_update_checks_when_automatic_checks_are_disabled
        FAIL [   0.026s] (482/575) kiana-coding-agent::package_command_paths fails_self_update_when_renamed_npm_package_installation_fails
        FAIL [   0.028s] (484/575) kiana-coding-agent::package_command_paths installs_the_active_package_name_from_the_update_check_during_self_update
        FAIL [   0.024s] (485/575) kiana-coding-agent::package_command_paths keeps_the_managed_release_active_when_its_update_fails
        FAIL [   0.028s] (486/575) kiana-coding-agent::package_command_paths keeps_npm_self_updates_non_managed_when_the_managed_environment_is_inherited
        FAIL [   0.028s] (490/575) kiana-coding-agent::package_command_paths rejects_a_concurrent_managed_update
        FAIL [   0.036s] (491/575) kiana-coding-agent::package_command_paths prints_a_pnpm_metadata_hint_when_self_update_fails
        FAIL [   0.038s] (492/575) kiana-coding-agent::package_command_paths rejects_forced_managed_reinstalls
        FAIL [   0.032s] (495/575) kiana-coding-agent::package_command_paths reports_invalid_managed_install_markers
        FAIL [   0.036s] (496/575) kiana-coding-agent::package_command_paths removes_older_managed_releases_after_an_update
        FAIL [   0.037s] (497/575) kiana-coding-agent::package_command_paths reports_mkdtemp_failures_with_the_node_mkdtemp_syscall
        FAIL [   0.031s] (499/575) kiana-coding-agent::package_command_paths reports_self_update_check_failures
        FAIL [   0.033s] (500/575) kiana-coding-agent::package_command_paths reports_self_update_unavailable_with_the_executable_location
        FAIL [   0.027s] (501/575) kiana-coding-agent::package_command_paths reports_stale_lock_removal_failures_with_the_rmdir_syscall
        FAIL [   0.022s] (503/575) kiana-coding-agent::package_command_paths retries_a_transient_self_update_version_check
        FAIL [   0.028s] (515/575) kiana-coding-agent::package_command_paths updates_installer_managed_kiana_through_a_staged_immutable_release
        FAIL [   0.028s] (518/575) kiana-coding-agent::package_command_paths uses_the_current_package_name_when_the_update_check_omits_package_name
        FAIL [   0.014s] (530/575) kiana-coding-agent::product_e2e e2e_a_create_zero_run_work_and_carry_its_header_into_the_request
        FAIL [   0.013s] (531/575) kiana-coding-agent::product_e2e e2e_b_work_scope_isolates_a_from_b_across_a_b_a
        FAIL [   0.012s] (532/575) kiana-coding-agent::product_e2e e2e_c_rpc_approval_allow_executes_and_reject_has_no_side_effect
        FAIL [   0.015s] (533/575) kiana-coding-agent::product_e2e e2e_d_verify_never_accepts_without_evidence_and_records_user_override
        FAIL [   0.015s] (534/575) kiana-coding-agent::product_e2e e2e_default_permissions_allow_inside_and_deny_escape_paths
        FAIL [   0.024s] (536/575) kiana-coding-agent::product_e2e e2e_nested_disallowed_tool_is_denied_by_the_subagent_scope
error: test run failed
$ echo $?
100
```

完整输出保存在 `/tmp/wp04-s4-full-all.txt`。

```text
$ cargo nextest run -p kiana-permissions -p kiana-session -p kiana-coding-agent
    Starting 1898 tests across 167 binaries (10 tests skipped)
        FAIL [   0.013s] ( 342/1898) kiana-coding-agent::config_cli extends_cycle_exits_one
        FAIL [   0.020s] ( 344/1898) kiana-coding-agent::config_cli inline_settings_set_model
        FAIL [   0.018s] ( 347/1898) kiana-coding-agent::config_cli later_settings_wins
        FAIL [   0.014s] ( 348/1898) kiana-coding-agent::config_cli legacy_session_still_resumes
        FAIL [   0.015s] ( 349/1898) kiana-coding-agent::config_cli no_config_ignores_user_settings
        FAIL [   0.013s] ( 350/1898) kiana-coding-agent::config_cli no_config_skips_bootstrap_proxy
        FAIL [   0.012s] ( 351/1898) kiana-coding-agent::config_cli no_config_still_applies_cli
        FAIL [   0.014s] ( 352/1898) kiana-coding-agent::config_cli profile_sets_model
        FAIL [   0.010s] ( 353/1898) kiana-coding-agent::config_cli removing_flags_restores_baseline_fingerprint
        FAIL [   0.013s] ( 354/1898) kiana-coding-agent::config_cli settings_file_sets_model
        FAIL [   0.013s] ( 355/1898) kiana-coding-agent::config_cli source_order_is_argv_order
        FAIL [   0.010s] ( 356/1898) kiana-coding-agent::config_cli stdin_settings_set_model
        FAIL [   0.010s] ( 357/1898) kiana-coding-agent::config_cli unknown_env_profile
        FAIL [   0.010s] ( 358/1898) kiana-coding-agent::config_cli unknown_profile_exits_one
        FAIL [   0.011s] ( 359/1898) kiana-coding-agent::config_crash kill_minus_nine_leaves_valid_session
        FAIL [   0.012s] ( 360/1898) kiana-coding-agent::config_env_e2e project_env_cannot_override_path
        FAIL [   0.011s] ( 361/1898) kiana-coding-agent::config_env_e2e project_env_does_not_set_provider_key
        FAIL [   0.010s] ( 362/1898) kiana-coding-agent::config_env_e2e settings_env_reaches_bash_child
        FAIL [   0.011s] ( 363/1898) kiana-coding-agent::config_env_e2e user_env_sets_provider_key
        FAIL [   0.013s] ( 364/1898) kiana-coding-agent::config_headless headless_denies_bash_with_reason
        FAIL [   0.012s] ( 365/1898) kiana-coding-agent::config_headless headless_output_has_no_ansi
        FAIL [   2.252s] ( 380/1898) kiana-coding-agent::cli_smoke serve_mode_serves_health_and_events_then_shuts_down_on_sigint
        FAIL [   0.022s] ( 474/1898) kiana-coding-agent::package_command_paths allows_explicit_self_update_checks_when_automatic_checks_are_disabled
        FAIL [   0.027s] ( 475/1898) kiana-coding-agent::package_command_paths accepts_a_managed_install_marker_with_a_utf8_bom
        FAIL [   0.032s] ( 484/1898) kiana-coding-agent::package_command_paths installs_the_active_package_name_from_the_update_check_during_self_update
        FAIL [   0.034s] ( 485/1898) kiana-coding-agent::package_command_paths fails_self_update_when_renamed_npm_package_installation_fails
        FAIL [   0.027s] ( 486/1898) kiana-coding-agent::package_command_paths keeps_npm_self_updates_non_managed_when_the_managed_environment_is_inherited
        FAIL [   0.026s] ( 487/1898) kiana-coding-agent::package_command_paths keeps_the_managed_release_active_when_its_update_fails
        FAIL [   0.027s] ( 490/1898) kiana-coding-agent::package_command_paths prints_a_pnpm_metadata_hint_when_self_update_fails
        FAIL [   0.025s] ( 491/1898) kiana-coding-agent::package_command_paths rejects_a_concurrent_managed_update
        FAIL [   0.028s] ( 493/1898) kiana-coding-agent::package_command_paths rejects_forced_managed_reinstalls
        FAIL [   0.035s] ( 495/1898) kiana-coding-agent::package_command_paths removes_older_managed_releases_after_an_update
        FAIL [   0.031s] ( 496/1898) kiana-coding-agent::package_command_paths reports_invalid_managed_install_markers
        FAIL [   0.034s] ( 497/1898) kiana-coding-agent::package_command_paths reports_mkdtemp_failures_with_the_node_mkdtemp_syscall
        FAIL [   0.019s] ( 499/1898) kiana-coding-agent::package_command_paths reports_self_update_check_failures
        FAIL [   0.025s] ( 501/1898) kiana-coding-agent::package_command_paths reports_self_update_unavailable_with_the_executable_location
        FAIL [   0.023s] ( 503/1898) kiana-coding-agent::package_command_paths reports_stale_lock_removal_failures_with_the_rmdir_syscall
        FAIL [   0.025s] ( 504/1898) kiana-coding-agent::package_command_paths retries_a_transient_self_update_version_check
        FAIL [   0.027s] ( 514/1898) kiana-coding-agent::package_command_paths updates_installer_managed_kiana_through_a_staged_immutable_release
        FAIL [   0.020s] ( 515/1898) kiana-coding-agent::package_command_paths uses_the_current_package_name_when_the_update_check_omits_package_name
        FAIL [   0.008s] ( 529/1898) kiana-coding-agent::product_e2e e2e_c_rpc_approval_allow_executes_and_reject_has_no_side_effect
        FAIL [   0.009s] ( 530/1898) kiana-coding-agent::product_e2e e2e_a_create_zero_run_work_and_carry_its_header_into_the_request
        FAIL [   0.009s] ( 531/1898) kiana-coding-agent::product_e2e e2e_b_work_scope_isolates_a_from_b_across_a_b_a
        FAIL [   0.008s] ( 532/1898) kiana-coding-agent::product_e2e e2e_nested_disallowed_tool_is_denied_by_the_subagent_scope
        FAIL [   0.008s] ( 533/1898) kiana-coding-agent::product_e2e e2e_default_permissions_allow_inside_and_deny_escape_paths
        FAIL [   0.009s] ( 534/1898) kiana-coding-agent::product_e2e e2e_d_verify_never_accepts_without_evidence_and_records_user_override
        FAIL [   0.019s] ( 785/1898) kiana-permissions::rule_parse display_text_with_reason_and_actions
        FAIL [   0.018s] (1179/1898) kiana-session work_context::tests::clearing_the_focus_marker_and_corrupt_data_fail_closed
        FAIL [   0.018s] (1181/1898) kiana-session work_context::tests::legacy_opt_in_bypasses_focus_required
        FAIL [   0.021s] (1182/1898) kiana-session work_context::tests::delegate_created_works_do_not_require_focus
        FAIL [   0.022s] (1183/1898) kiana-session work_context::tests::resolve_scope_applies_focus_and_excludes_other_work
        FAIL [   0.021s] (1185/1898) kiana-session work_context::tests::resolve_scope_survives_a_marker_that_is_pruned_from_the_projection
        FAIL [   0.026s] (1187/1898) kiana-session work_context::tests::unavailable_scope_fails_closed_unless_explicitly_degraded
        FAIL [   0.026s] (1190/1898) kiana-session work_context::tests::work_focus_required_when_a_user_work_exists_without_focus
        FAIL [   0.845s] (1229/1898) kiana-session::agent_session_bash_persistence executes_bash_commands_and_records_the_result
        FAIL [   0.966s] (1538/1898) kiana-session::continuity_wiring bash_background_returns_task_id_and_delivers_terminal_notification
        FAIL [   0.054s] (1646/1898) kiana-session::porting_e2e workspace_write_shell_uses_real_bubblewrap_or_reports_backend_unavailable
        FAIL [   0.795s] (1741/1898) kiana-session::security_baseline default_shell_runs_in_the_workspace_sandbox
        FAIL [   0.026s] (1861/1898) kiana-session::telemetry_wiring flush_exports_traces_logs_and_metrics
        FAIL [  25.534s] (1887/1898) kiana-session::sdk_session_manager derives_cwd_from_an_explicit_session_manager_when_cwd_is_omitted
        FAIL [  25.842s] (1891/1898) kiana-session::sdk_session_manager exposes_current_session_state_to_the_builtin_bash_tool
     Summary [ 109.280s] 1898 tests run: 1837 passed, 61 failed, 10 skipped
        FAIL [   0.013s] ( 342/1898) kiana-coding-agent::config_cli extends_cycle_exits_one
        FAIL [   0.020s] ( 344/1898) kiana-coding-agent::config_cli inline_settings_set_model
        FAIL [   0.018s] ( 347/1898) kiana-coding-agent::config_cli later_settings_wins
        FAIL [   0.014s] ( 348/1898) kiana-coding-agent::config_cli legacy_session_still_resumes
        FAIL [   0.015s] ( 349/1898) kiana-coding-agent::config_cli no_config_ignores_user_settings
        FAIL [   0.013s] ( 350/1898) kiana-coding-agent::config_cli no_config_skips_bootstrap_proxy
        FAIL [   0.012s] ( 351/1898) kiana-coding-agent::config_cli no_config_still_applies_cli
        FAIL [   0.014s] ( 352/1898) kiana-coding-agent::config_cli profile_sets_model
        FAIL [   0.010s] ( 353/1898) kiana-coding-agent::config_cli removing_flags_restores_baseline_fingerprint
        FAIL [   0.013s] ( 354/1898) kiana-coding-agent::config_cli settings_file_sets_model
        FAIL [   0.013s] ( 355/1898) kiana-coding-agent::config_cli source_order_is_argv_order
        FAIL [   0.010s] ( 356/1898) kiana-coding-agent::config_cli stdin_settings_set_model
        FAIL [   0.010s] ( 357/1898) kiana-coding-agent::config_cli unknown_env_profile
        FAIL [   0.010s] ( 358/1898) kiana-coding-agent::config_cli unknown_profile_exits_one
        FAIL [   0.011s] ( 359/1898) kiana-coding-agent::config_crash kill_minus_nine_leaves_valid_session
        FAIL [   0.012s] ( 360/1898) kiana-coding-agent::config_env_e2e project_env_cannot_override_path
        FAIL [   0.011s] ( 361/1898) kiana-coding-agent::config_env_e2e project_env_does_not_set_provider_key
        FAIL [   0.010s] ( 362/1898) kiana-coding-agent::config_env_e2e settings_env_reaches_bash_child
        FAIL [   0.011s] ( 363/1898) kiana-coding-agent::config_env_e2e user_env_sets_provider_key
        FAIL [   0.013s] ( 364/1898) kiana-coding-agent::config_headless headless_denies_bash_with_reason
        FAIL [   0.012s] ( 365/1898) kiana-coding-agent::config_headless headless_output_has_no_ansi
        FAIL [   2.252s] ( 380/1898) kiana-coding-agent::cli_smoke serve_mode_serves_health_and_events_then_shuts_down_on_sigint
        FAIL [   0.022s] ( 474/1898) kiana-coding-agent::package_command_paths allows_explicit_self_update_checks_when_automatic_checks_are_disabled
        FAIL [   0.027s] ( 475/1898) kiana-coding-agent::package_command_paths accepts_a_managed_install_marker_with_a_utf8_bom
        FAIL [   0.032s] ( 484/1898) kiana-coding-agent::package_command_paths installs_the_active_package_name_from_the_update_check_during_self_update
        FAIL [   0.034s] ( 485/1898) kiana-coding-agent::package_command_paths fails_self_update_when_renamed_npm_package_installation_fails
        FAIL [   0.027s] ( 486/1898) kiana-coding-agent::package_command_paths keeps_npm_self_updates_non_managed_when_the_managed_environment_is_inherited
        FAIL [   0.026s] ( 487/1898) kiana-coding-agent::package_command_paths keeps_the_managed_release_active_when_its_update_fails
        FAIL [   0.027s] ( 490/1898) kiana-coding-agent::package_command_paths prints_a_pnpm_metadata_hint_when_self_update_fails
        FAIL [   0.025s] ( 491/1898) kiana-coding-agent::package_command_paths rejects_a_concurrent_managed_update
        FAIL [   0.028s] ( 493/1898) kiana-coding-agent::package_command_paths rejects_forced_managed_reinstalls
        FAIL [   0.035s] ( 495/1898) kiana-coding-agent::package_command_paths removes_older_managed_releases_after_an_update
        FAIL [   0.031s] ( 496/1898) kiana-coding-agent::package_command_paths reports_invalid_managed_install_markers
        FAIL [   0.034s] ( 497/1898) kiana-coding-agent::package_command_paths reports_mkdtemp_failures_with_the_node_mkdtemp_syscall
        FAIL [   0.019s] ( 499/1898) kiana-coding-agent::package_command_paths reports_self_update_check_failures
        FAIL [   0.025s] ( 501/1898) kiana-coding-agent::package_command_paths reports_self_update_unavailable_with_the_executable_location
        FAIL [   0.023s] ( 503/1898) kiana-coding-agent::package_command_paths reports_stale_lock_removal_failures_with_the_rmdir_syscall
        FAIL [   0.025s] ( 504/1898) kiana-coding-agent::package_command_paths retries_a_transient_self_update_version_check
        FAIL [   0.027s] ( 514/1898) kiana-coding-agent::package_command_paths updates_installer_managed_kiana_through_a_staged_immutable_release
        FAIL [   0.020s] ( 515/1898) kiana-coding-agent::package_command_paths uses_the_current_package_name_when_the_update_check_omits_package_name
        FAIL [   0.008s] ( 529/1898) kiana-coding-agent::product_e2e e2e_c_rpc_approval_allow_executes_and_reject_has_no_side_effect
        FAIL [   0.009s] ( 530/1898) kiana-coding-agent::product_e2e e2e_a_create_zero_run_work_and_carry_its_header_into_the_request
        FAIL [   0.009s] ( 531/1898) kiana-coding-agent::product_e2e e2e_b_work_scope_isolates_a_from_b_across_a_b_a
        FAIL [   0.008s] ( 532/1898) kiana-coding-agent::product_e2e e2e_nested_disallowed_tool_is_denied_by_the_subagent_scope
        FAIL [   0.008s] ( 533/1898) kiana-coding-agent::product_e2e e2e_default_permissions_allow_inside_and_deny_escape_paths
        FAIL [   0.009s] ( 534/1898) kiana-coding-agent::product_e2e e2e_d_verify_never_accepts_without_evidence_and_records_user_override
        FAIL [   0.019s] ( 785/1898) kiana-permissions::rule_parse display_text_with_reason_and_actions
        FAIL [   0.018s] (1179/1898) kiana-session work_context::tests::clearing_the_focus_marker_and_corrupt_data_fail_closed
        FAIL [   0.018s] (1181/1898) kiana-session work_context::tests::legacy_opt_in_bypasses_focus_required
        FAIL [   0.021s] (1182/1898) kiana-session work_context::tests::delegate_created_works_do_not_require_focus
        FAIL [   0.022s] (1183/1898) kiana-session work_context::tests::resolve_scope_applies_focus_and_excludes_other_work
        FAIL [   0.021s] (1185/1898) kiana-session work_context::tests::resolve_scope_survives_a_marker_that_is_pruned_from_the_projection
        FAIL [   0.026s] (1187/1898) kiana-session work_context::tests::unavailable_scope_fails_closed_unless_explicitly_degraded
        FAIL [   0.026s] (1190/1898) kiana-session work_context::tests::work_focus_required_when_a_user_work_exists_without_focus
        FAIL [   0.845s] (1229/1898) kiana-session::agent_session_bash_persistence executes_bash_commands_and_records_the_result
        FAIL [   0.966s] (1538/1898) kiana-session::continuity_wiring bash_background_returns_task_id_and_delivers_terminal_notification
        FAIL [   0.054s] (1646/1898) kiana-session::porting_e2e workspace_write_shell_uses_real_bubblewrap_or_reports_backend_unavailable
        FAIL [   0.795s] (1741/1898) kiana-session::security_baseline default_shell_runs_in_the_workspace_sandbox
        FAIL [   0.026s] (1861/1898) kiana-session::telemetry_wiring flush_exports_traces_logs_and_metrics
        FAIL [  25.534s] (1887/1898) kiana-session::sdk_session_manager derives_cwd_from_an_explicit_session_manager_when_cwd_is_omitted
        FAIL [  25.842s] (1891/1898) kiana-session::sdk_session_manager exposes_current_session_state_to_the_builtin_bash_tool
error: test run failed
$ echo $?
100
```

### 环境探针和补充复跑

默认跑中，session 的 work_context 用例向只读的默认会话目录写入时返回 `EROFS`。CLI 的 46 项失败发生在 TCP 监听启动阶段，session 的 telemetry collector 同样失败。独立探针在创建 TCP socket 时即复现拒绝。

```text
$ python3 - <<'PY'
import socket
with socket.socket() as listener:
    listener.bind(("127.0.0.1", 0))
    listener.listen()
    print(listener.getsockname())
PY
Traceback (most recent call last):
  File "<stdin>", line 2, in <module>
  File "/usr/lib/python3.10/socket.py", line 232, in __init__
    _socket.socket.__init__(self, family, type, proto, fileno)
PermissionError: [Errno 1] Operation not permitted
$ echo $?
1
```

```text
$ bwrap --ro-bind / / --unshare-net /bin/true
bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted
$ echo $?
1
```

完整输出保存在 `/tmp/wp04-s4-full-session-landlock.txt`。

```text
$ KIANA_SANDBOX=landlock KIANA_CODING_AGENT_DIR=/tmp/wp04-s4-agent-data.sGKvwY cargo nextest run -p kiana-session
    Starting 1072 tests across 120 binaries (5 tests skipped)
        PASS [   1.258s] ( 411/1072) kiana-session::agent_session_bash_persistence executes_bash_commands_and_records_the_result
        FAIL [   0.675s] ( 480/1072) kiana-session::agent_session_concurrent allows_prompt_after_previous_completes
        FAIL [   0.364s] ( 481/1072) kiana-session::agent_session_concurrent throws_when_prompt_called_while_streaming
        FAIL [   0.712s] ( 482/1072) kiana-session::agent_session_concurrent allows_follow_up_while_streaming
        FAIL [   0.496s] ( 483/1072) kiana-session::agent_session_concurrent allows_steer_while_streaming
        FAIL [   0.458s] ( 484/1072) kiana-session::agent_session_concurrent queues_extension_origin_steering_messages_while_streaming
        FAIL [   0.449s] ( 485/1072) kiana-session::agent_session_dynamic_provider applies_session_start_register_provider_overrides_to_the_active_model
        FAIL [   0.455s] ( 486/1072) kiana-session::agent_session_dynamic_provider applies_command_time_register_provider_overrides_without_reload
        FAIL [   0.782s] ( 517/1072) kiana-session::agent_session_prompt dispatches_extension_commands_without_consuming_a_provider_response
        FAIL [   0.063s] ( 820/1072) kiana-session::porting_e2e workspace_write_shell_uses_real_bubblewrap_or_reports_backend_unavailable
        FAIL [   1.019s] ( 866/1072) kiana-session::regression_8537_custom_message_ordering appends_custom_message_after_tool_results
        FAIL [   0.952s] ( 867/1072) kiana-session::regression_8537_custom_message_ordering produces_llm_history_with_tool_result_after_its_call
        FAIL [   1.019s] ( 868/1072) kiana-session::regression_8537_custom_message_ordering keeps_session_entries_and_message_events_in_agent_order
        PASS [   1.420s] ( 914/1072) kiana-session::security_baseline default_shell_runs_in_the_workspace_sandbox
        FAIL [   0.520s] (1027/1072) kiana-session::subagent_work_graph session_work_graph_projects_the_durable_ledger
        FAIL [   0.335s] (1037/1072) kiana-session::telemetry_wiring flush_exports_traces_logs_and_metrics
        PASS [  25.415s] (1065/1072) kiana-session::sdk_session_manager exposes_current_session_state_to_the_builtin_bash_tool
     Summary [  96.148s] 1072 tests run: 1058 passed, 14 failed, 5 skipped
        FAIL [   0.675s] ( 480/1072) kiana-session::agent_session_concurrent allows_prompt_after_previous_completes
        FAIL [   0.364s] ( 481/1072) kiana-session::agent_session_concurrent throws_when_prompt_called_while_streaming
        FAIL [   0.712s] ( 482/1072) kiana-session::agent_session_concurrent allows_follow_up_while_streaming
        FAIL [   0.496s] ( 483/1072) kiana-session::agent_session_concurrent allows_steer_while_streaming
        FAIL [   0.458s] ( 484/1072) kiana-session::agent_session_concurrent queues_extension_origin_steering_messages_while_streaming
        FAIL [   0.449s] ( 485/1072) kiana-session::agent_session_dynamic_provider applies_session_start_register_provider_overrides_to_the_active_model
        FAIL [   0.455s] ( 486/1072) kiana-session::agent_session_dynamic_provider applies_command_time_register_provider_overrides_without_reload
        FAIL [   0.782s] ( 517/1072) kiana-session::agent_session_prompt dispatches_extension_commands_without_consuming_a_provider_response
        FAIL [   0.063s] ( 820/1072) kiana-session::porting_e2e workspace_write_shell_uses_real_bubblewrap_or_reports_backend_unavailable
        FAIL [   1.019s] ( 866/1072) kiana-session::regression_8537_custom_message_ordering appends_custom_message_after_tool_results
        FAIL [   0.952s] ( 867/1072) kiana-session::regression_8537_custom_message_ordering produces_llm_history_with_tool_result_after_its_call
        FAIL [   1.019s] ( 868/1072) kiana-session::regression_8537_custom_message_ordering keeps_session_entries_and_message_events_in_agent_order
        FAIL [   0.520s] (1027/1072) kiana-session::subagent_work_graph session_work_graph_projects_the_durable_ledger
        FAIL [   0.335s] (1037/1072) kiana-session::telemetry_wiring flush_exports_traces_logs_and_metrics
error: test run failed
$ echo $?
100
```

临时 agent 目录与 Landlock 使默认 session 跑中的 12 项失败转为通过。两项在两种配置下均失败。porting_e2e 明确要求真实 Bubblewrap，telemetry collector 需要 TCP 监听。

临时 agent 目录下另有 12 项在扩展引擎 prelude 阶段失败。保留 Landlock，去掉全局 agent 目录覆盖，对相应用例做定向补跑。选择器还匹配同二进制的三项用例。全部首轮通过，未触发 nextest 的重试。

完整输出保存在 `/tmp/wp04-s4-landlock-extension-retry.txt`。

```text
$ KIANA_SANDBOX=landlock cargo nextest run -p kiana-session --retries 2 -E 'binary(agent_session_concurrent) | binary(agent_session_dynamic_provider) | test(dispatches_extension_commands_without_consuming_a_provider_response) | binary(regression_8537_custom_message_ordering) | test(session_work_graph_projects_the_durable_ledger)'
    Starting 15 tests across 120 binaries (1062 tests skipped)
        PASS [   0.606s] ( 1/15) kiana-session::agent_session_dynamic_provider registers_native_kiana_ai_providers_during_extension_loading
        PASS [   0.620s] ( 2/15) kiana-session::agent_session_dynamic_provider registers_native_kiana_ai_providers_at_command_time
        PASS [   0.620s] ( 3/15) kiana-session::agent_session_prompt dispatches_extension_commands_without_consuming_a_provider_response
        PASS [   0.626s] ( 4/15) kiana-session::agent_session_dynamic_provider applies_top_level_register_provider_overrides_to_the_active_model
        PASS [   0.628s] ( 5/15) kiana-session::agent_session_dynamic_provider applies_command_time_register_provider_overrides_without_reload
        PASS [   0.732s] ( 6/15) kiana-session::agent_session_dynamic_provider applies_session_start_register_provider_overrides_to_the_active_model
        PASS [   1.064s] ( 7/15) kiana-session::agent_session_concurrent allows_follow_up_while_streaming
        PASS [   1.065s] ( 8/15) kiana-session::agent_session_concurrent throws_when_prompt_called_while_streaming
        PASS [   1.066s] ( 9/15) kiana-session::agent_session_concurrent queues_extension_origin_steering_messages_while_streaming
        PASS [   1.067s] (10/15) kiana-session::agent_session_concurrent allows_steer_while_streaming
        PASS [   1.171s] (11/15) kiana-session::subagent_work_graph session_work_graph_projects_the_durable_ledger
        PASS [   1.175s] (12/15) kiana-session::agent_session_concurrent allows_prompt_after_previous_completes
        PASS [   1.338s] (13/15) kiana-session::regression_8537_custom_message_ordering keeps_session_entries_and_message_events_in_agent_order
        PASS [   1.340s] (14/15) kiana-session::regression_8537_custom_message_ordering appends_custom_message_after_tool_results
        PASS [   1.361s] (15/15) kiana-session::regression_8537_custom_message_ordering produces_llm_history_with_tool_result_after_its_call
────────────
     Summary [   1.365s] 15 tests run: 15 passed, 1062 skipped
$ echo $?
0
```

合并全量和三个单包全量的失败集合一致。可复现的 D4 断言冲突、只读目录、Bubblewrap 和 TCP 限制以原结果报告。

### 诊断路径和依赖

```text
$ rg "Ignored malformed" crates | tee /dev/stderr | wc -l
crates/kiana-interactive/src/components/permissions_dialog.rs:                            "Ignored malformed {} rule: {}",
crates/kiana-interactive/src/components/permissions_dialog.rs:                            "Ignored malformed {} {key} entry: {item}",
crates/kiana-interactive/src/components/permissions_dialog.rs:                            "Ignored malformed {} {key} rule: {text}",
3
```

```text
$ rg "Ignored malformed" crates | tee /tmp/wp04-s4-ignored.txt | wc -l
3
```

```text
$ rg -n "Ignored malformed" crates
crates/kiana-interactive/src/components/permissions_dialog.rs:329:                            "Ignored malformed {} rule: {}",
crates/kiana-interactive/src/components/permissions_dialog.rs:354:                            "Ignored malformed {} {key} entry: {item}",
crates/kiana-interactive/src/components/permissions_dialog.rs:362:                            "Ignored malformed {} {key} rule: {text}",
```

```text
$ rg -n "parse_cli_rule\(" crates --glob '*.rs'
crates/kiana-permissions/tests/rule_parse.rs:203:        assert_eq!(parse_cli_rule(spec, allow), Some(expected), "{spec}");
crates/kiana-permissions/tests/rule_parse.rs:206:        assert_eq!(parse_cli_rule(spec, allow), None, "{spec}");
crates/kiana-permissions/src/policy.rs:2110:pub fn parse_cli_rule(spec: &str, decision: RuleDecision) -> Option<PermissionRule> {
crates/kiana-permissions/src/policy.rs:2793:        assert!(parse_cli_rule("path:", RuleDecision::Allow).is_none());
crates/kiana-permissions/src/policy.rs:2794:        assert!(parse_cli_rule("path:   ", RuleDecision::Deny).is_none());
crates/kiana-permissions/src/policy.rs:2816:        let rule = parse_cli_rule("path:~/secrets", RuleDecision::Deny).expect("rule");
crates/kiana-permissions/src/policy.rs:2945:            let rule = parse_cli_rule(spec, RuleDecision::Deny).expect("rule parses");
crates/kiana-permissions/src/policy.rs:2952:        let rule = parse_cli_rule("git status", RuleDecision::Deny).expect("rule parses");
crates/kiana-permissions/src/policy.rs:3281:            parse_cli_rule("read", RuleDecision::Allow),
crates/kiana-permissions/src/policy.rs:3285:            parse_cli_rule("tool:mcp__*", RuleDecision::Allow),
crates/kiana-permissions/src/policy.rs:3289:            parse_cli_rule("command:git status", RuleDecision::Deny),
crates/kiana-permissions/src/policy.rs:3293:            parse_cli_rule("/tmp/extra", RuleDecision::Allow),
crates/kiana-permissions/src/policy.rs:3296:        assert!(parse_cli_rule("   ", RuleDecision::Allow).is_none());
crates/kiana-interactive/tests/permissions_dialog.rs:1163:        parse_cli_rule("command:git status", RuleDecision::Allow).expect("shorthand rule"),
crates/kiana-interactive/src/components/permissions_dialog.rs:1573:            match parse_cli_rule(text.trim(), decision) {
```

生产代码只有 policy.rs 的薄封装定义与 interactive 面板调用。policy.rs 其余命中和两个 tests 目录的命中均为原有测试。skills 的旧封装没有这组字符串命中。

```text
$ git diff --stat -- Cargo.lock
$ echo $?
0
```

```text
$ git diff -- Cargo.lock
$ echo $?
0
```

```text
$ git diff --check
$ echo $?
0
```

```text
$ find crates -name '*.snap.new'
$ echo $?
0
```

### 格式和 clippy

```text
$ cargo fmt --check -p kiana-permissions -p kiana-session -p kiana-coding-agent > /tmp/wp04-s4-fmt-all.txt 2>&1
$ echo $?
1
```

```text
$ grep -c '^Diff in ' /tmp/wp04-s4-fmt-all.txt
54
```

```text
$ grep '^Diff in ' /tmp/wp04-s4-fmt-all.txt | sed -E 's/:[0-9]+:?$//' | sort -u | wc -l
18
```

```text
$ cargo fmt --check -p kiana-permissions > /tmp/wp04-s4-fmt-perm.txt 2>&1
$ echo $?
0
```

```text
$ grep -c '^Diff in ' /tmp/wp04-s4-fmt-perm.txt
0
```

```text
$ grep '^Diff in ' /tmp/wp04-s4-fmt-perm.txt | sed -E 's/:[0-9]+:?$//' | sort -u | wc -l
0
```

```text
$ cargo fmt --check -p kiana-coding-agent > /tmp/wp04-s4-fmt-agent.txt 2>&1
$ echo $?
0
```

```text
$ grep -c '^Diff in ' /tmp/wp04-s4-fmt-agent.txt
0
```

```text
$ grep '^Diff in ' /tmp/wp04-s4-fmt-agent.txt | sed -E 's/:[0-9]+:?$//' | sort -u | wc -l
0
```

```text
$ cargo fmt --check -p kiana-session > /tmp/wp04-s4-fmt-session.txt 2>&1
$ echo $?
1
```

```text
$ grep -c '^Diff in ' /tmp/wp04-s4-fmt-session.txt
54
```

```text
$ grep '^Diff in ' /tmp/wp04-s4-fmt-session.txt | sed -E 's/:[0-9]+:?$//' | sort -u | wc -l
18
```

开工基线为 permissions 0 处、coding-agent 0 处、session 54 处涉及 18 个文件。session 格式日志去掉差异标题行号后，前后全文比较退出 0。

```text
$ cargo clippy -p kiana-permissions -p kiana-session -p kiana-coding-agent --all-targets --message-format=short > /tmp/wp04-s4-clippy-baseline.raw 2>&1
$ echo $?
0
```

```text
$ grep -E 'warning:|error:' /tmp/wp04-s4-clippy-baseline.raw | sort | uniq -c > /tmp/wp04-s4-clippy-baseline.txt
```

原始输出末行 `    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 57s`。

```text
$ cargo clippy -p kiana-permissions -p kiana-session -p kiana-coding-agent --all-targets --message-format=short > /tmp/wp04-s4-clippy-after.raw 2>&1
$ echo $?
0
```

```text
$ grep -E 'warning:|error:' /tmp/wp04-s4-clippy-after.raw | sort | uniq -c > /tmp/wp04-s4-clippy-after.txt
```

原始输出末行 `    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2m 41s`。

```text
$ diff /tmp/wp04-s4-clippy-baseline.txt /tmp/wp04-s4-clippy-after.txt
30,33c30,32
<       1 crates/kiana-permissions/src/policy.rs:1174:9: warning: this `let...else` may be rewritten with the `?` operator: help: replace it with: `let value = settings?;`
<       1 crates/kiana-permissions/src/policy.rs:1250:20: warning: manual implementation of `Option::map`: help: try: `mode_value.map(|raw| PermissionMode::parse(raw).unwrap_or(PermissionMode::Default))`
<       1 crates/kiana-permissions/src/policy.rs:2097:12: warning: this block may be rewritten with the `?` operator
<       1 crates/kiana-permissions/src/policy.rs:685:32: warning: this `map_or` can be simplified
---
>       1 crates/kiana-permissions/src/policy.rs:1245:9: warning: this `let...else` may be rewritten with the `?` operator: help: replace it with: `let value = settings?;`
>       1 crates/kiana-permissions/src/policy.rs:1334:20: warning: manual implementation of `Option::map`: help: try: `mode_value.map(|raw| PermissionMode::parse(raw).unwrap_or(PermissionMode::Default))`
>       1 crates/kiana-permissions/src/policy.rs:691:32: warning: this `map_or` can be simplified
53,54c52,53
<       1 crates/kiana-session/src/agent_session/core_init.rs:858:17: warning: this `if` statement can be collapsed
<       1 crates/kiana-session/src/agent_session/setup.rs:323:6: warning: the `Err`-variant returned from this function is very large: the `Err`-variant is at least 128 bytes
---
>       1 crates/kiana-session/src/agent_session/core_init.rs:865:17: warning: this `if` statement can be collapsed
>       1 crates/kiana-session/src/agent_session/setup.rs:350:6: warning: the `Err`-variant returned from this function is very large: the `Err`-variant is at least 128 bytes
73,74c72,73
<       1 warning: `kiana-permissions` (lib test) generated 10 warnings (9 duplicates) (run `cargo clippy --fix --lib -p kiana-permissions --tests -- ` to apply 1 suggestion)
<       1 warning: `kiana-permissions` (lib) generated 9 warnings (run `cargo clippy --fix --lib -p kiana-permissions -- ` to apply 8 suggestions)
---
>       1 warning: `kiana-permissions` (lib test) generated 9 warnings (8 duplicates) (run `cargo clippy --fix --lib -p kiana-permissions --tests -- ` to apply 1 suggestion)
>       1 warning: `kiana-permissions` (lib) generated 8 warnings (run `cargo clippy --fix --lib -p kiana-permissions -- ` to apply 7 suggestions)
$ echo $?
1
```

clippy 前后均退出 0。原始 diff 因既有告警位置移动以及旧对象解析分支的一条告警消失而退出 1。忽略行列号与 crate 汇总行后，按文件和诊断内容比较没有新增告警。

```text
$ python3 /tmp/wp04-s4-clippy-compare.py
baseline total: 61
after total: 60
added
removed
     1 crates/kiana-permissions/src/policy.rs: warning: this block may be rewritten with the `?` operator
```

## 4. 与任务书已知偏差

1. `Ignored malformed` 的三个命中都在 interactive 面板，属 S6（AC18）。本切片的三个 crate 均为零命中。
2. skills 的 `parse_allowed_tool` 在 `kiana-resources/src/skills/activation.rs`，属 S6，本切片未覆盖该封装。
3. 显式 `off` 且未禁止关闭权限时，`settings_engine` 仍返回 `Some(None)`，规则与其诊断随该引擎一起舍弃。
4. 非对象 `permissions` 仍构造默认引擎，由 strict schema 报配置类型错误。会话合并诊断时，非空同键的 strict 诊断优先。
5. `settings_engine` 文档中的 rules 对象简写仍与实现存在差异。rules 数组只接受对象。
6. 空白 `--allow` 与缺值 `--deny` 保留原英文错误文案。携带可保留规则的仅 Warning 结果由运行时汇总一次。

## 5. 未做与偏离

- **触点表扩展一处**。`kiana-permissions` 已依赖 `kiana-core`，其依赖清单无法直接访问 `kiana-json`。为遵守诊断 JSON 序列化口径、依赖零变化和 `Cargo.lock` 零变化，先在报告登记，再在 `crates/kiana-core/src/json.rs` 增加具名重导出，直接调用已有 `kiana_json::js_object::stringify`。
- 扩展帮助另有冻结的 golden。允许修改的 `tests/args.rs` 从新增的普通帮助 golden 取一行，拼入冻结的预期后继续断言完整输出相等。
- 同键同码去重适用于 settings 规则。无键路径的程序化 flags 在显式动作 glob 的恢复规则上可能同时保留解析和编译诊断。编译阶段的 `raw` 来源是 glob 文本，settings 对象的解析诊断使用原条目的 JSON 文本。
- CLI 参数阶段检查的是 glob 语法。实际缺少 HOME 或工作区根仍由引擎在编译期处理。运行时覆盖汇总使用文本解析诊断，初始化的配置汇总使用 settings 引擎诊断。配置热重载快照的重建路径未纳入触点。
- **D4 与冻结的回归断言冲突**。`crates/kiana-permissions/tests/rule_parse.rs:389` 要求两条 actions 无效的 glob 对象和一条 domain 类型错误的对象不出现在 `policy().rules` 中。这三个对象都声明了 Deny。D4 对缺少可恢复工具的同类形状错误要求追加 Global Deny。验收中策略确实追加三条全局拒绝，旧断言因此失败。保留 D4 及原用例，三 crate 全量零失败的门槛未达成。
- **额外修复的输入缺口**。空值型前缀如 `tool:` 也可能从旧文本解析入口返回无规则、无诊断。settings 和程序化 CLI flags 的接入端为这类结果补充诊断与决策恢复，保留公共薄封装的旧返回值。

## 6. 工作区原始输出

开工前已有计划和其他文档变动。下方保留它们在 Git 输出中的原样。

```text
$ git status --short
 M crates/kiana-coding-agent/src/app.rs
 M crates/kiana-coding-agent/src/cli/args.rs
 M crates/kiana-coding-agent/tests/args.rs
 M crates/kiana-coding-agent/tests/golden/help.txt
 M crates/kiana-coding-agent/tests/permission_cli.rs
 M crates/kiana-core/src/json.rs
 M crates/kiana-permissions/src/path_glob.rs
 M crates/kiana-permissions/src/policy.rs
 M crates/kiana-permissions/src/rule_parse.rs
 M crates/kiana-permissions/tests/rule_diagnostics.rs
 M crates/kiana-session/src/agent_session/core_init.rs
 M crates/kiana-session/src/agent_session/permissions_api.rs
 M crates/kiana-session/src/agent_session/setup.rs
 M crates/kiana-session/tests/permissions_integration.rs
 M docs/plans/README.md
 M docs/plans/ROADMAP.md
 M docs/plans/plan/00-MASTER-PLAN.md
 M docs/plans/plan/WP09-plan-todo-ask.md
 M docs/plans/plan/WP11-memory.md
 M docs/plans/plan/WP12-work-multiagent.md
 M docs/plans/plan/WP17-mcp-governance.md
 M docs/plans/plan/v2/WP15-commands-tui.v2.md
 M docs/plans/plan/v2/WP21-control-plane-protocol.v2.md
 M docs/plans/plan/v2/WP22-desktop-mvp.v2.md
?? "Kiana_Work_\345\257\271\350\257\235\350\256\260\345\275\225.md"
?? "Kiana_Work_\350\256\276\350\256\241\346\203\263\346\263\225\346\200\273\350\247\210.md"
?? docs/plans/design/work-design/00-DYNAMIC-AMENDMENT.md
?? docs/plans/logs/WP04-S4.final.md
?? docs/plans/logs/WP05-S4b.exit
?? docs/plans/logs/WP05-S4b.final.md
?? docs/plans/logs/WP05-S5.exit
?? docs/plans/logs/WP05-S5.final.md
?? docs/plans/logs/WP05-S6.exit
?? docs/plans/logs/WP05-S6.final.md
?? docs/plans/logs/WP05-S7.exit
?? docs/plans/logs/WP05-S7.final.md
?? docs/plans/logs/WP05-S8.exit
?? docs/plans/logs/WP05-S8.final.md
?? docs/plans/plan/WP-D0-domain-contracts.md
?? docs/plans/plan/WP-D1-dynamic-orchestration-repair.md
?? docs/plans/plan/WP-D2-context-compiler-invalidation.md
?? docs/plans/plan/WP-D3-independent-acceptance.md
?? docs/plans/plan/WP-D4-local-trust-approval.md
?? docs/plans/slices/WP04-S4_base.txt
?? docs/plans/slices/WP04-S4_head.md
?? docs/plans/slices/WP04-S4_result.md
?? docs/plans/slices/WP04-S4_tail.md
?? docs/plans/slices/WP04-S4_task.md
?? docs/research/work-dynamic-architecture-survey.md
```

```text
$ git diff --stat
 crates/kiana-coding-agent/src/app.rs               |  65 +-
 crates/kiana-coding-agent/src/cli/args.rs          |  86 ++-
 crates/kiana-coding-agent/tests/args.rs            |  49 +-
 crates/kiana-coding-agent/tests/golden/help.txt    |   1 +
 crates/kiana-coding-agent/tests/permission_cli.rs  |  74 ++-
 crates/kiana-core/src/json.rs                      |   3 +
 crates/kiana-permissions/src/path_glob.rs          |   4 +
 crates/kiana-permissions/src/policy.rs             | 686 ++++++++++++++++-----
 crates/kiana-permissions/src/rule_parse.rs         |  11 +
 crates/kiana-permissions/tests/rule_diagnostics.rs | 492 ++++++++++++++-
 .../kiana-session/src/agent_session/core_init.rs   |   7 +
 .../src/agent_session/permissions_api.rs           |   2 +-
 crates/kiana-session/src/agent_session/setup.rs    |  41 +-
 .../kiana-session/tests/permissions_integration.rs |  24 +
 docs/plans/README.md                               |  18 +-
 docs/plans/ROADMAP.md                              | 171 ++---
 docs/plans/plan/00-MASTER-PLAN.md                  |   2 +
 docs/plans/plan/WP09-plan-todo-ask.md              |  12 +
 docs/plans/plan/WP11-memory.md                     |   8 +
 docs/plans/plan/WP12-work-multiagent.md            |   3 +
 docs/plans/plan/WP17-mcp-governance.md             |   8 +
 docs/plans/plan/v2/WP15-commands-tui.v2.md         |  10 +
 .../plan/v2/WP21-control-plane-protocol.v2.md      |  10 +
 docs/plans/plan/v2/WP22-desktop-mvp.v2.md          |  10 +
 24 files changed, 1515 insertions(+), 282 deletions(-)
```
