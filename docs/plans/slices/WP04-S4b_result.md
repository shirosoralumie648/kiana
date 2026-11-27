# WP04-S4b 结果报告

## 1. 目标达成

- **AC-S4b-1** `rule_parse::display_text_with_reason_and_actions` 原样通过。冻结测试保留了 `assert_eq!(engine.policy().rules, rules)`，三个非法对象均未进入规则集。
- **AC-S4b-2** `rule_diagnostics::object_shape_errors_without_tool_are_dropped` 在 `bypass` 模式下用 `deny` 数组载入三个冻结对象。断言规则集为空、诊断恰好三条，顺序为 `permissions.deny.0`、`.1`、`.2`。每条诊断均通过 `assert_diagnostic` 校验为 `invalid-entry-type`、`Error`、`Dropped`，并校验 `raw` 非空且最多 200 个字符。
- **AC-S4b-3** `rule_diagnostics::every_invalid_rule_produces_a_diagnostic` 通过。缺 `actions` 的 glob 和布尔 `pattern` 的两条期望改为 `Dropped`，追加三个冻结对象的 `rules` 表项，期望均为 `Dropped`。规则数守恒和末尾分类汇总沿用原断言。
- **AC-S4b-4** 权限包原样通过 AC13–AC16 对应的 `diagnostics_have_key_path_code_and_disposition`、`invalid_deny_ask_downgrade_to_action_tool_wide`、`invalid_allow_is_dropped_and_never_grants` 和 `entry_type_and_decision_errors`。守恒表里的 `argv: []`（bash）、`domain: "*"`、空白 `command`、附 `approved: true` 的 bash 工具项及非法 glob 值循环中的 deny/ask 惰性 `PathGlob` 均仍为 `DowngradedToToolWide`。非对象条目与 `{}` 的 deny/ask Global 回退，以及 CLI 空白 allow 丢弃、deny/ask Global 的断言均通过。`policy.rs` 中的 `malformed_rule_actions_do_not_widen_the_rule`、`rules_round_trip_through_settings_json`、`cli_rule_syntax_is_parsed` 和 `malformed_permissions_object_does_not_disable_the_engine` 原样通过。
  AC17 的 `permissions_integration::malformed_permission_rule_is_reported`、`args::invalid_permission_rule_is_an_error`、`permission_cli::invalid_permission_rule_exits_1_in_print_mode` 和 `permission_cli::parses_all_permission_flags` 均在三 crate 全量补跑中原样通过。

```rust
assert!(engine.policy().rules.is_empty());
assert_eq!(diagnostics.len(), 3, "{diagnostics:#?}");
```

```rust
assert_eq!(
    engine.policy().rules.len(),
    usize::from(disposition != Dropped),
    "{key}: {entry:?}"
);
assert_eq!(cases.len(), classified.iter().sum::<usize>());
assert_eq!(retained, classified[..3].iter().sum::<usize>());
```

## 2. 改动清单

行数以本切片开始时的工作区为基线。

| 文件 | 位置 | 行数与改动 |
| --- | --- | --- |
| `crates/kiana-permissions/src/policy.rs` | 第 2277–2298 行 | 增 20 行、删 7 行。`EntryType` 按 `tool` 分流，沿用原诊断文案、严重度和 `kiana-json` 序列化。 |
| `crates/kiana-permissions/tests/rule_diagnostics.rs` | 第 310–341、377–396、408–412 行 | 增 49 行、删 2 行。新测试占 32 行，三个表项占 15 行，两条既有期望各替换 1 行。 |
| `docs/plans/slices/WP04-S4b_result.md` | 全文 | 新增本报告，共 164 行、6 节。 |

```rust
Err(InvalidRuleShape::EntryType { tool, message }) => {
    if let Some(tool) = tool {
        return invalid_rule_entry(
            &stringify_js_value(value),
            key_path,
            Some(decision),
            Some(tool),
            message,
        );
    }
    return RuleParseOutcome {
        rule: None,
        diagnostics: vec![synthesized_diagnostic(
            "invalid-entry-type",
            message,
            invalid_rule_severity(Some(decision)),
            RuleDisposition::Dropped,
            &stringify_js_value(value),
            key_path,
        )],
    };
}
```

## 3. 验证输出

按指定顺序执行五项门禁，使用 `RUSTC_WRAPPER=` 和 `CARGO_TARGET_DIR=/data/cargo-target`，每项退出码单独落盘。

| 命令 | 退出码 | 关键输出 |
| --- | --- | --- |
| `cargo check -p kiana-permissions --tests` | 0 | `` Finished `dev` profile [unoptimized + debuginfo] target(s) in 2.15s `` |
| `cargo nextest run -p kiana-permissions` | 0 | `Starting 252 tests across 12 binaries`。`Summary [   0.237s] 252 tests run: 252 passed, 0 skipped`。 |
| `cargo fmt --check -p kiana-permissions` | 0 | `grep -c '^Diff in ' /tmp/s4b_fmt.log` 输出 `0`。 |
| `git diff -- Cargo.lock` | 0 | `/tmp/s4b_lock.diff` 为空，0 字节。 |
| `git diff -- crates/kiana-permissions/tests/rule_parse.rs` | 0 | `/tmp/s4b_frozen.diff` 为空，0 字节。 |

### 三 crate 全量补跑

使用相同的构建环境运行 `cargo nextest run -p kiana-permissions -p kiana-session -p kiana-coding-agent`，退出码 `100`。原始日志为 `/tmp/s4b_nextest_three.log`，退出码记录在 `/tmp/s4b_nextest_three.exit`。

```text
Starting 1899 tests across 167 binaries (10 tests skipped)
Summary [ 108.435s] 1899 tests run: 1839 passed, 60 failed, 10 skipped
```

`kiana-coding-agent` 的下列 46 项均在启动 TCP 监听时遇到 `Operation not permitted (os error 1)`。其中 `cli_smoke` 的 daemon 监听 `127.0.0.1:0` 失败，其余为 mock server 或 mock provider 绑定失败。名称按测试二进制分组。

```text
cli_smoke
  serve_mode_serves_health_and_events_then_shuts_down_on_sigint
config_cli
  extends_cycle_exits_one
  inline_settings_set_model
  later_settings_wins
  legacy_session_still_resumes
  no_config_ignores_user_settings
  no_config_skips_bootstrap_proxy
  no_config_still_applies_cli
  profile_sets_model
  removing_flags_restores_baseline_fingerprint
  settings_file_sets_model
  source_order_is_argv_order
  stdin_settings_set_model
  unknown_env_profile
  unknown_profile_exits_one
config_crash
  kill_minus_nine_leaves_valid_session
config_env_e2e
  project_env_cannot_override_path
  project_env_does_not_set_provider_key
  settings_env_reaches_bash_child
  user_env_sets_provider_key
config_headless
  headless_denies_bash_with_reason
  headless_output_has_no_ansi
package_command_paths
  accepts_a_managed_install_marker_with_a_utf8_bom
  allows_explicit_self_update_checks_when_automatic_checks_are_disabled
  fails_self_update_when_renamed_npm_package_installation_fails
  installs_the_active_package_name_from_the_update_check_during_self_update
  keeps_npm_self_updates_non_managed_when_the_managed_environment_is_inherited
  keeps_the_managed_release_active_when_its_update_fails
  prints_a_pnpm_metadata_hint_when_self_update_fails
  rejects_a_concurrent_managed_update
  rejects_forced_managed_reinstalls
  removes_older_managed_releases_after_an_update
  reports_invalid_managed_install_markers
  reports_mkdtemp_failures_with_the_node_mkdtemp_syscall
  reports_self_update_check_failures
  reports_self_update_unavailable_with_the_executable_location
  reports_stale_lock_removal_failures_with_the_rmdir_syscall
  retries_a_transient_self_update_version_check
  updates_installer_managed_kiana_through_a_staged_immutable_release
  uses_the_current_package_name_when_the_update_check_omits_package_name
product_e2e
  e2e_a_create_zero_run_work_and_carry_its_header_into_the_request
  e2e_b_work_scope_isolates_a_from_b_across_a_b_a
  e2e_c_rpc_approval_allow_executes_and_reject_has_no_side_effect
  e2e_d_verify_never_accepts_without_evidence_and_records_user_override
  e2e_default_permissions_allow_inside_and_deny_escape_paths
  e2e_nested_disallowed_tool_is_denied_by_the_subagent_scope
```

`kiana-session` 的 14 项失败按日志分组如下。

| 错误摘要 | 用例 |
| --- | --- |
| 写入默认会话目录的锁文件时遇到 `EROFS: read-only file system` | `work_context::tests::clearing_the_focus_marker_and_corrupt_data_fail_closed`、`work_context::tests::delegate_created_works_do_not_require_focus`、`work_context::tests::legacy_opt_in_bypasses_focus_required`、`work_context::tests::resolve_scope_applies_focus_and_excludes_other_work`、`work_context::tests::resolve_scope_survives_a_marker_that_is_pruned_from_the_projection`、`work_context::tests::unavailable_scope_fails_closed_unless_explicitly_degraded`、`work_context::tests::work_focus_required_when_a_user_work_exists_without_focus` |
| 本地 TCP collector 绑定失败，`Operation not permitted (os error 1)` | `telemetry_wiring::flush_exports_traces_logs_and_metrics` |
| Bubblewrap 建立 `NETLINK_ROUTE` socket 失败，`Operation not permitted` | `security_baseline::default_shell_runs_in_the_workspace_sandbox`、`sdk_session_manager::exposes_current_session_state_to_the_builtin_bash_tool` |
| Bash 输出缺少 `hello` | `agent_session_bash_persistence::executes_bash_commands_and_records_the_result` |
| 后台 shell 退出码 1，任务状态为 `failed` | `continuity_wiring::bash_background_returns_task_id_and_delivers_terminal_notification` |
| 显式使用 Bubblewrap 时，预期的 shell 标准错误文件缺失或为空 | `porting_e2e::workspace_write_shell_uses_real_bubblewrap_or_reports_backend_unavailable` |
| shell 应产生的 cwd 结果无法规范化，`NotFound` | `sdk_session_manager::derives_cwd_from_an_explicit_session_manager_when_cwd_is_omitted` |

后四项的日志只显示 shell 运行结果异常，具体环境原因尚未由各自的日志确认。`kiana-permissions` 在全量补跑中零失败。

## 4. 与 WP04-S4 任务书 D4 的偏差

S4 的 D4 原先会在 `EntryType` 对象形状错误且缺少可用 `tool` 时，为 deny/ask 合成 `Tool("*")`。本切片将该分支修订为 `Dropped`。冻结测试要求这三个对象对规则集零贡献。对象无法提供可用工具时也无法确定合适的规则范围，丢弃并给出诊断将 fail-closed 回退限制在有依据的作用域内。Allow 的严重度为 `Warning`，Deny/Ask 为 `Error`。诊断 `raw` 由 `synthesized_diagnostic` 按字符截到 200。

## 5. 未做/偏离

无。

## 6. 风险

曾依赖这类无可用工具的畸形 deny/ask 对象拦截所有工具的配置，修复后会按其他有效规则和当前模式决策。`bypass` 模式在无其他匹配限制时默认 Allow，因此实际使用此回退的下游需要根据 `invalid-entry-type` 的键路径修正对象。判断依据是该分支返回 `rule: None`，以及权限引擎对 `BypassPermissions` 的默认决策。带可用工具的对象、非对象和无可识别规则字段对象仍走各自原有回退路径。
