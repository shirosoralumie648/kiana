# W13-S1 实施与验收结果

验收日期为 2026-12-02，环境为 Linux x86_64。任务书指定的五条命令全部退出 `0`，Nextest 通过 171 项，架构检查通过 5 项。宿主机 Grand Gate II 的真实 TCP 流程仍待验证。W12 会话内部的凭证副本也仍缺少擦零机制，具体边界见下文。

## 实施结果

### 出站 Mesh 远控

- `kiana connect` 的实连路径已接入 W12-S1 的 `run_mesh_live_session`。通过 `--token-env <ENV_VAR>` 指定凭证环境变量，默认使用 `KIANA_MESH_TOKEN`。`--max-reconnects <N>` 限制首次连接后的重试次数，`0` 表示只尝试一次。生产中继使用 WSS，既有显式回环 WS 例外仍用于调试。实连入口拒绝含查询串的中继 URL，离线环境会在拨号前退出。
- 默认拒绝任务执行。显式 `--auto-approve-readonly` 后，只允许在 `--allow-root` 指定的本机目录内读取至多 4 KiB 的 UTF-8 常规文件。执行器直接按已校验的路径句柄读取，拒绝越界、符号链接、硬链接以及特殊文件。写入、命令执行和任务网络权限仍须可信本机 Step-Up，本入口的默认审批结果为拒绝。安全只读句柄适配覆盖 Linux 和 Windows。Linux 依赖 `openat2` 与 `/proc/self/fd`，其他平台对显式只读根采用拒绝策略。
- Ctrl-C 触发取消令牌，正常收尾后输出成功认证连接、重连、以及完成、失败和取消任务数。`--json` 输出该摘要的 JSON 形式。保留 `connect --help` 的原有字节、`--dry-run --json` 的字段与脱敏行为，以及原有设备 ID、根路径和权限校验。新增参数由本报告列出。
- CLI 从环境取得的有效 UTF-8 凭证缓冲区在移交配置后通过 volatile 写入擦零。W12 的公开配置必须接收普通 `String` 并持有它供重连使用，W12 和握手库内部持有的副本没有擦零保证。本切片的 crate 边界使这部分无法完整验收。

[命令实现](../../../crates/kiana-coding-agent/src/connect_cli.rs) · [受限文件执行器](../../../crates/kiana-coding-agent/src/connect_cli/local_read.rs) · [命令集成测试](../../../crates/kiana-coding-agent/tests/connect_cli.rs)

### 配置与记忆同步检查

- 新增 `kiana sync status`、`kiana sync plan`、`kiana sync check-isolation` 和 `kiana sync --help`，前三项支持 `--json`。复用 `config_sync_engine` 读取并校验账号和设备设置，复用 `cloud_sync` 判断出站资格。`account-settings.json` 只有在账号选择同步且存在可信认证目标时才有出站资格，`device-settings.json` 和 `trust.json` 始终留在设备。
- 报告 `Account` 的账号选择条件、`Project` 的项目白名单条件，以及 `Device` 和 `Ephemeral` 的出站禁令。生产报告检查本调用的出站规则与阻断结果，检查范围限于策略，现有记忆正文和实时同步传输未参与检查。集成测试通过现有开发依赖，逐层与 W9-S5 `MemorySharingPolicy` 比对。
- 三个检查命令均走只读入口。`--offline` 和 `--ephemeral` 报告 `outbound_requests: 0`、`disk_writes: 0`。测试验证既有文件的内容和修改时间保持不变，也覆盖了无配置目录和便携层出现违规字段的情况。JSON 使用 `kiana_json::js_object::stringify`。[命令实现](../../../crates/kiana-coding-agent/src/sync_cli.rs) · [集成测试](../../../crates/kiana-coding-agent/tests/sync_cli.rs)

### 临时设备配对

- `kiana auth device-code` 默认在临时会话内配对，也支持 `kiana login --ephemeral --device-code`。Worker 地址通过 `KIANA_API_BASE_URL` 配置。客户端发起申请并按指数退避轮询，处理 `202` 待批准、`403` 拒绝、`410` 过期或已领取，以及 `429` 和 `Retry-After`。HTTPS 为正常传输，仅允许字面回环 IP 走测试用 HTTP。
- 一次领取成功后校验 Bearer 与会话绑定，并直接写入 `EphemeralSessionGuard` 的内存凭证库。客户端持有的设备码、请求正文、响应正文和库内凭证均在析构时 volatile 擦零，HTTP/TLS 依赖管理的传输缓冲区由依赖自身负责。测试覆盖隔离目录零落盘，以及保留库引用时 Guard 退出仍清空凭证。
- 独立命令完成配对后随退出清空本机凭证。同进程调用方可通过 `with_device_session` 在 Guard 生命周期内消费临时凭证。远端授权由 Worker 的 TTL 或控制端撤销管理，未联调线上 Worker。[协议实现](../../../crates/kiana-coding-agent/src/device_auth_cli.rs) · [HTTP 与命令入口](../../../crates/kiana-coding-agent/src/device_auth_cli/worker.rs) · [集成测试](../../../crates/kiana-coding-agent/tests/device_auth_cli.rs)

### Clippy 与变更范围

- 基线严格 Clippy 报出 13 项错误。调整了子命令返回表达式、IDE 连接争用时的所有权交接、保留策略回调参数和更新检查的结构体初始化。对既有线程本地 `Arc` 接口、`async_trait` 展开和跨 Unix ABI 的类型转换采用局部 lint 标注。最终 `--lib --bins --no-deps -- -D warnings` 退出 `0`。
- `sync_cli.rs` 为 319 行，`device_auth_cli.rs` 为 260 行，其 HTTP 传输和 CLI 接线位于同目录子模块。新增 Rust 代码未使用禁用的 `serde_json` 输出函数。`git diff --check -- crates/kiana-coding-agent` 退出 `0`。三份 Cargo 文件与实施前的 SHA-256 相同，零新增外部依赖。未执行 Git 写操作。

## 任务书指定命令与实际输出

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

### 1. `cargo fmt -p kiana-coding-agent -- --check`

退出码 `0`。

标准输出与标准错误均为空。

### 2. `cargo check -p kiana-coding-agent --all-targets`

退出码 `0`。

```text
    Checking kiana-coding-agent v0.1.0 (/home/ctyun/code/kiana/crates/kiana-coding-agent)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 7.41s
```

### 3. `cargo clippy -p kiana-coding-agent --lib --bins --no-deps -- -D warnings`

退出码 `0`。

```text
    Checking kiana-coding-agent v0.1.0 (/home/ctyun/code/kiana/crates/kiana-coding-agent)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 3.87s
```

### 4. `cargo nextest run -p kiana-coding-agent --test connect_cli --test sync_cli --test device_auth_cli --test ephemeral_zero_trace --test args --test-threads 4`

退出码 `0`。

5 个测试二进制通过 171 项，其中 `args` 146 项、`connect_cli` 13 项、`sync_cli` 5 项、`device_auth_cli` 5 项、`ephemeral_zero_trace` 2 项。回环用例中的沙箱回退见补充验收。

<details>
<summary>展开 Nextest 实际输出</summary>

```text
   Compiling kiana-coding-agent v0.1.0 (/home/ctyun/code/kiana/crates/kiana-coding-agent)
    Finished `test` profile [unoptimized] target(s) in 12.68s
────────────
 Nextest run ID 59ce0da3-d2e7-4d50-8bea-08c910482062 with nextest profile: default
    Starting 171 tests across 5 binaries
        PASS [   0.027s] (  1/171) kiana-coding-agent::args args_rejects_input_format_value
        PASS [   0.029s] (  2/171) kiana-coding-agent::args args_accepts_output_format_values
        PASS [   0.031s] (  3/171) kiana-coding-agent::args args_accepts_input_format_values
        PASS [   0.034s] (  4/171) kiana-coding-agent::args args_rejects_invalid_headless_combinations
        PASS [   0.024s] (  5/171) kiana-coding-agent::args audit_print_treats_triple_dash_as_message
        PASS [   0.029s] (  6/171) kiana-coding-agent::args audit_invalid_tui_mode_consumes_the_value
        PASS [   0.033s] (  7/171) kiana-coding-agent::args args_rejects_output_format_value
        PASS [   0.035s] (  8/171) kiana-coding-agent::args audit_name_consumes_a_leading_dash_value
        PASS [   0.026s] (  9/171) kiana-coding-agent::args audit_single_dash_and_multi_char_short_options_are_whole_token_errors
        PASS [   0.027s] ( 10/171) kiana-coding-agent::args audit_tools_error_leaves_tools_unset
        PASS [   0.026s] ( 11/171) kiana-coding-agent::args audit_unknown_equals_split_applies_to_any_long_option
        PASS [   0.035s] ( 12/171) kiana-coding-agent::args audit_trailing_value_options_fall_into_unknown_long_branch
        PASS [   0.024s] ( 13/171) kiana-coding-agent::args audit_unknown_long_option_does_not_consume_at_or_dash_values
        PASS [   0.026s] ( 14/171) kiana-coding-agent::args audit_unknown_flag_with_empty_equals_value
        PASS [   0.030s] ( 15/171) kiana-coding-agent::args captures_unknown_boolean_long_flags
        PASS [   0.028s] ( 16/171) kiana-coding-agent::args captures_unknown_long_flags_with_equals_syntax
        PASS [   0.026s] ( 17/171) kiana-coding-agent::args cli_parses_memory_overrides
        PASS [   0.028s] ( 18/171) kiana-coding-agent::args captures_unknown_long_flags_with_string_values
        PASS [   0.025s] ( 19/171) kiana-coding-agent::args config_flags_preserve_argv_order_and_parse_forms
        PASS [   0.026s] ( 20/171) kiana-coding-agent::args config_value_flags_report_missing_values
        PASS [   0.026s] ( 21/171) kiana-coding-agent::args does_not_consume_options_after_p_as_prompts
        PASS [   0.027s] ( 22/171) kiana-coding-agent::args does_not_consume_another_option_as_a_mode_value
        PASS [   0.031s] ( 23/171) kiana-coding-agent::args does_not_recognize_the_old_ui_mode_flag
        PASS [   0.031s] ( 24/171) kiana-coding-agent::args empty_extension_flags_and_none_are_identical
        PASS [   0.028s] ( 25/171) kiana-coding-agent::args help_matches_ts_cli_golden
        PASS [   0.026s] ( 26/171) kiana-coding-agent::args help_with_extensions_matches_ts_golden
        PASS [   0.027s] ( 27/171) kiana-coding-agent::args invalid_permission_mode_is_an_error
        PASS [   0.029s] ( 28/171) kiana-coding-agent::args ignores_empty_entries_in_models
        PASS [   0.027s] ( 29/171) kiana-coding-agent::args invalid_permission_rule_is_an_error
        PASS [   0.029s] ( 30/171) kiana-coding-agent::args json_schema_inline_and_file
        PASS [   0.025s] ( 31/171) kiana-coding-agent::args json_schema_rejects_bad_regex
        PASS [   0.024s] ( 32/171) kiana-coding-agent::args json_schema_rejects_invalid_keywords
        PASS [   0.026s] ( 33/171) kiana-coding-agent::args json_schema_rejects_non_object
        PASS [   0.024s] ( 34/171) kiana-coding-agent::args json_schema_rejects_remote_ref
        PASS [   0.025s] ( 35/171) kiana-coding-agent::args name_works_alongside_other_flags
        PASS [   0.024s] ( 36/171) kiana-coding-agent::args no_config_rejects_value
        PASS [   0.024s] ( 37/171) kiana-coding-agent::args no_sandbox_maps_to_danger_plus_none
        PASS [   0.024s] ( 38/171) kiana-coding-agent::args normalizes_display_names_and_rejects_whitespace_only_values
        PASS [   0.024s] ( 39/171) kiana-coding-agent::args parses_add_dir_repeats
        PASS [   0.029s] ( 40/171) kiana-coding-agent::args parses_a_shorthand
        PASS [   0.024s] ( 41/171) kiana-coding-agent::args parses_api_key
        PASS [   0.024s] ( 42/171) kiana-coding-agent::args parses_append_system_prompt
        PASS [   0.031s] ( 43/171) kiana-coding-agent::args parses_approve
        PASS [   0.026s] ( 44/171) kiana-coding-agent::args parses_budget_and_loop_guard_flags
        PASS [   0.026s] ( 45/171) kiana-coding-agent::args parses_continue_flag
        PASS [   0.032s] ( 46/171) kiana-coding-agent::args parses_c_shorthand
        PASS [   0.024s] ( 47/171) kiana-coding-agent::args parses_e_shorthand
        PASS [   0.022s] ( 48/171) kiana-coding-agent::args parses_exclude_tools_flag
        PASS [   0.021s] ( 49/171) kiana-coding-agent::args parses_file_arguments
        PASS [   0.024s] ( 50/171) kiana-coding-agent::args parses_export
        PASS [   0.026s] ( 51/171) kiana-coding-agent::args parses_fullscreen_mode
        PASS [   0.026s] ( 52/171) kiana-coding-agent::args parses_fork
        PASS [   0.024s] ( 53/171) kiana-coding-agent::args parses_h_shorthand
        PASS [   0.024s] ( 54/171) kiana-coding-agent::args parses_help_flag
        PASS [   0.022s] ( 55/171) kiana-coding-agent::args parses_mixed_messages_and_file_args
        PASS [   0.021s] ( 56/171) kiana-coding-agent::args parses_mode_json
        PASS [   0.022s] ( 57/171) kiana-coding-agent::args parses_mode_rpc
        PASS [   0.023s] ( 58/171) kiana-coding-agent::args parses_mode_text
        PASS [   0.032s] ( 59/171) kiana-coding-agent::args parses_model
        PASS [   0.032s] ( 60/171) kiana-coding-agent::args parses_models_as_comma_separated_list
        PASS [   0.024s] ( 61/171) kiana-coding-agent::args parses_multiple_extension_flags
        PASS [   0.024s] ( 62/171) kiana-coding-agent::args parses_multiple_append_system_prompt_flags
        PASS [   0.022s] ( 63/171) kiana-coding-agent::args parses_multiple_prompt_template_flags
        PASS [   0.025s] ( 64/171) kiana-coding-agent::args parses_multiple_flags_together
        PASS [   0.023s] ( 65/171) kiana-coding-agent::args parses_multiple_skill_flags
        PASS [   0.021s] ( 66/171) kiana-coding-agent::args parses_multiple_theme_flags
        PASS [   0.025s] ( 67/171) kiana-coding-agent::args parses_na_shorthand
        PASS [   0.026s] ( 68/171) kiana-coding-agent::args parses_n_shorthand
        PASS [   0.025s] ( 69/171) kiana-coding-agent::args parses_name_flag_with_value
        PASS [   0.026s] ( 70/171) kiana-coding-agent::args parses_nbt_shorthand
        PASS [   0.025s] ( 71/171) kiana-coding-agent::args parses_no_approve
        PASS [   0.029s] ( 72/171) kiana-coding-agent::args parses_nc_shorthand
        PASS [   0.024s] ( 73/171) kiana-coding-agent::args parses_no_builtin_tools_flag
        PASS [   0.023s] ( 74/171) kiana-coding-agent::args parses_no_builtin_tools_with_explicit_tools_flags
        PASS [   0.024s] ( 75/171) kiana-coding-agent::args parses_no_extensions_flag
        PASS [   0.026s] ( 76/171) kiana-coding-agent::args parses_no_context_files_flag
        PASS [   0.027s] ( 77/171) kiana-coding-agent::args parses_no_loop_guard
        PASS [   0.035s] ( 78/171) kiana-coding-agent::args parses_no_extensions_with_explicit_e_flags
        PASS [   0.024s] ( 79/171) kiana-coding-agent::args parses_no_mcp_flag
        PASS [   0.026s] ( 80/171) kiana-coding-agent::args parses_no_prompt_templates_flag
        PASS [   0.025s] ( 81/171) kiana-coding-agent::args parses_no_session_flag
        PASS [   0.025s] ( 82/171) kiana-coding-agent::args parses_no_skills_flag
        PASS [   0.026s] ( 83/171) kiana-coding-agent::args parses_no_themes_flag
        PASS [   0.030s] ( 84/171) kiana-coding-agent::args parses_no_tools_flag
        PASS [   0.028s] ( 85/171) kiana-coding-agent::args parses_no_tools_with_explicit_tools_flags
        PASS [   0.024s] ( 86/171) kiana-coding-agent::args parses_nt_shorthand
        PASS [   0.025s] ( 87/171) kiana-coding-agent::args parses_offline_flag
        PASS [   0.033s] ( 88/171) kiana-coding-agent::args parses_p_shorthand
        PASS [   0.041s] ( 89/171) kiana-coding-agent::args parses_permission_mode_and_rules
        PASS [   0.025s] ( 90/171) kiana-coding-agent::args parses_plain_text_messages
        PASS [   0.026s] ( 91/171) kiana-coding-agent::args parses_plus_name_and_minus_name_tool_modifiers
        PASS [   0.025s] ( 92/171) kiana-coding-agent::args parses_print_flag
        PASS [   0.023s] ( 93/171) kiana-coding-agent::args parses_provider
        PASS [   0.024s] ( 94/171) kiana-coding-agent::args parses_prompt_after_p_even_when_it_starts_with_yaml_frontmatter
        PASS [   0.026s] ( 95/171) kiana-coding-agent::args parses_regular_mode
        PASS [   0.028s] ( 96/171) kiana-coding-agent::args parses_r_shorthand
        PASS [   0.026s] ( 97/171) kiana-coding-agent::args parses_resume_flag
        PASS [   0.025s] ( 98/171) kiana-coding-agent::args parses_serve_flags
        PASS [   0.024s] ( 99/171) kiana-coding-agent::args parses_session_id
        PASS [   0.028s] (100/171) kiana-coding-agent::args parses_session
        PASS [   0.024s] (101/171) kiana-coding-agent::args parses_single_extension
        PASS [   0.028s] (102/171) kiana-coding-agent::args parses_single_prompt_template
        PASS [   0.024s] (103/171) kiana-coding-agent::args parses_single_skill
        PASS [   0.025s] (104/171) kiana-coding-agent::args parses_single_theme
        PASS [   0.027s] (105/171) kiana-coding-agent::args parses_system_prompt
        PASS [   0.028s] (106/171) kiana-coding-agent::args parses_t_shorthand
        PASS [   0.025s] (107/171) kiana-coding-agent::args parses_thinking
        PASS [   0.025s] (108/171) kiana-coding-agent::args parses_tools_flag
        PASS [   0.027s] (109/171) kiana-coding-agent::args parses_use_theme
        PASS [   0.023s] (110/171) kiana-coding-agent::args parses_v_shorthand
        PASS [   0.023s] (111/171) kiana-coding-agent::args parses_verbose_flag
        PASS [   0.025s] (112/171) kiana-coding-agent::args parses_version_flag
        PASS [   0.031s] (113/171) kiana-coding-agent::args parses_xt_shorthand
        PASS [   0.024s] (114/171) kiana-coding-agent::args parses_yes_flag_and_shorthand
        PASS [   0.024s] (115/171) kiana-coding-agent::args permission_flags_reject_a_following_option_as_value
        PASS [   0.027s] (116/171) kiana-coding-agent::args permission_flags_accept_equals_values
        PASS [   0.023s] (117/171) kiana-coding-agent::args permission_flags_report_missing_values_at_end_of_args
        PASS [   0.021s] (118/171) kiana-coding-agent::args permission_prompt_tool_and_last_message_arg_validation
        PASS [   0.025s] (119/171) kiana-coding-agent::args preserves_custom_session_ids_for_non_persisting_commands
        PASS [   0.025s] (120/171) kiana-coding-agent::args preserves_empty_values_for_main_validation
        PASS [   0.025s] (121/171) kiana-coding-agent::args rejects_invalid_budget_values
        PASS [   0.025s] (122/171) kiana-coding-agent::args print_help_writes_the_same_bytes
        PASS [   0.026s] (123/171) kiana-coding-agent::args rejects_invalid_mode_value_yaml
        PASS [   0.027s] (124/171) kiana-coding-agent::args rejects_invalid_mode_value_empty
        PASS [   0.023s] (125/171) kiana-coding-agent::args rejects_patterns_in_tool_modifiers
        PASS [   0.025s] (126/171) kiana-coding-agent::args rejects_invalid_modes
        PASS [   0.023s] (127/171) kiana-coding-agent::args reports_a_missing_mode_value
        PASS [   0.025s] (128/171) kiana-coding-agent::args rejects_tool_names_mixed_with_modifiers
        PASS [   0.026s] (129/171) kiana-coding-agent::args reports_an_invalid_thinking_level_as_a_warning
        PASS [   0.031s] (130/171) kiana-coding-agent::args reports_an_invalid_mode_value_after_a_valid_one
        PASS [   0.028s] (131/171) kiana-coding-agent::args reports_missing_value
        PASS [   0.034s] (132/171) kiana-coding-agent::args reports_when_the_theme_name_value_is_missing
        PASS [   0.030s] (133/171) kiana-coding-agent::args requires_a_mode
        PASS [   0.026s] (134/171) kiana-coding-agent::args sandbox_flag_accepts_canonical_values
        PASS [   0.032s] (135/171) kiana-coding-agent::args sandbox_flag_conflicts
        PASS [   0.032s] (136/171) kiana-coding-agent::args sandbox_flag_errors
        PASS [   0.026s] (137/171) kiana-coding-agent::args sandbox_flags_after_end_of_options_are_positional
        PASS [   0.025s] (138/171) kiana-coding-agent::args sandbox_help_flags_align_with_adjacent_options
        PASS [   0.023s] (139/171) kiana-coding-agent::args serve_defaults_are_off
        PASS [   0.022s] (140/171) kiana-coding-agent::args short_c_is_still_continue
        PASS [   0.024s] (141/171) kiana-coding-agent::args thinking_levels_cover_all_seven_values
        PASS [   0.022s] (142/171) kiana-coding-agent::args unknown_flags_unchanged
        PASS [   0.030s] (143/171) kiana-coding-agent::args version_takes_precedence_over_other_args
        PASS [   0.028s] (144/171) kiana-coding-agent::args yes_flag_does_not_consume_the_prompt
        PASS [   0.584s] (145/171) kiana-coding-agent::connect_cli authenticates_to_a_loopback_relay_and_limits_remote_reads
        PASS [   2.222s] (146/171) kiana-coding-agent::args fallback_model_flag_is_repeatable_and_overrides_settings
        PASS [   2.424s] (147/171) kiana-coding-agent::args fallback_model_flag_requires_value
        PASS [   0.558s] (148/171) kiana-coding-agent::connect_cli dry_run_redacts_the_relay_and_defaults_to_a_closed_readonly_ceiling
        PASS [   0.653s] (149/171) kiana-coding-agent::connect_cli help_shows_all_connect_options_without_relay_or_credentials
        PASS [   1.117s] (150/171) kiana-coding-agent::connect_cli e2ee_and_ephemeral_flags_survive_validation_without_creating_device_state
        PASS [   0.011s] (151/171) kiana-coding-agent::connect_cli mock_relay::websocket_upgrade_accept_matches_rfc6455
        PASS [   0.624s] (152/171) kiana-coding-agent::connect_cli normalizes_and_deduplicates_explicit_workspace_roots
        PASS [   2.899s] (153/171) kiana-coding-agent::connect_cli disallows_cleartext_remotely_or_with_an_implicit_loopback_relay
        PASS [   2.364s] (154/171) kiana-coding-agent::connect_cli live_mode_requires_environment_credentials_without_echoing_secret_arguments
        PASS [   1.198s] (155/171) kiana-coding-agent::connect_cli offline_environment_blocks_live_connect_but_preserves_dry_run
        PASS [   0.575s] (156/171) kiana-coding-agent::connect_cli rejects_embedded_url_credentials_without_echoing_them
        PASS [   1.795s] (157/171) kiana-coding-agent::connect_cli readonly_and_elevating_flags_cannot_be_combined
        PASS [   0.010s] (158/171) kiana-coding-agent::device_auth_cli cli_pairs_over_loopback_without_printing_or_persisting_secrets
        PASS [   0.011s] (159/171) kiana-coding-agent::device_auth_cli pending_then_denied_or_expired_ends_without_consuming_a_credential
        PASS [   0.011s] (160/171) kiana-coding-agent::device_auth_cli polls_pending_with_exponential_backoff_and_stores_the_single_claim_until_drop
        PASS [   0.009s] (161/171) kiana-coding-agent::device_auth_cli rejects_a_bearer_bound_to_a_different_session_without_exposing_it
        PASS [   3.459s] (162/171) kiana-coding-agent::connect_cli live_options_validate_without_reading_the_token_in_dry_run
        PASS [   2.245s] (163/171) kiana-coding-agent::ephemeral_zero_trace ephemeral_login_and_named_rpc_session_leave_isolated_directories_empty
        PASS [   3.440s] (164/171) kiana-coding-agent::connect_cli rejects_unsafe_or_missing_roots
        PASS [   2.368s] (165/171) kiana-coding-agent::ephemeral_zero_trace ephemeral_login_and_rpc_session_preserve_existing_state
        PASS [   3.519s] (166/171) kiana-coding-agent::device_auth_cli cli_forms_show_help_and_fail_closed_offline_or_on_invalid_endpoint_without_writes
        PASS [   0.613s] (167/171) kiana-coding-agent::sync_cli malformed_outbound_account_data_fails_the_isolation_check_without_leaking
        PASS [   0.632s] (168/171) kiana-coding-agent::sync_cli reported_memory_boundaries_match_the_sync_engine_policy
        PASS [   1.264s] (169/171) kiana-coding-agent::sync_cli help_and_text_report_cover_the_supported_commands_and_boundaries
        PASS [   1.270s] (170/171) kiana-coding-agent::sync_cli status_reports_metadata_and_plan_requires_an_authenticated_destination
        PASS [   3.114s] (171/171) kiana-coding-agent::sync_cli ephemeral_and_offline_options_prevent_activity_and_preserve_settings
────────────
     Summary [  11.839s] 171 tests run: 171 passed, 0 skipped
```

</details>

### 5. `python3 scripts/check_architecture.py`

退出码 `0`。

```text
[PASS] ratchet (scanned_files=1830, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] dag
[PASS] serde (scanned_files=1830)
[PASS] docs
[PASS] hygiene (scanned_files=1830)
Architecture checks: PASS (5/5)
```

## 补充验收与环境限制

以下命令使用同一编译环境。实测输出节选保留了各命令的结果和相关错误。

```bash
cargo nextest run -p kiana-coding-agent --test cli_smoke --test credential_print --test-threads 4 --no-fail-fast
```

退出码 `100`。

```text
    stderr=Error: failed to start daemon on 127.0.0.1:0: Operation not permitted (os error 1)
     Summary [   5.459s] 26 tests run: 25 passed, 1 failed, 0 skipped
```

```bash
cargo nextest run -p kiana-coding-agent --test cli_smoke --test credential_print --test-threads 4 -E 'not test(=serve_mode_serves_health_and_events_then_shuts_down_on_sigint)'
```

退出码 `0`。

```text
        PASS [   1.177s] ( 1/25) kiana-coding-agent::cli_smoke help_matches_the_checked_in_golden_on_stdout
        PASS [   0.009s] (13/25) kiana-coding-agent::credential_print auth_command_help_text_matches_ts
     Summary [   5.058s] 25 tests run: 25 passed, 1 skipped
```

```bash
cargo nextest run -p kiana-coding-agent --lib -E 'test(live_local_read_checks_the_handle_and_defaults_to_denial)'
```

退出码 `0`。

```text
        PASS [   0.017s] (1/1) kiana-coding-agent connect_cli::local_read::tests::live_local_read_checks_the_handle_and_defaults_to_denial
     Summary [   0.019s] 1 test run: 1 passed, 253 skipped
```

```bash
cargo nextest run -p kiana-rpc-print --test mesh_live_e2e -E 'test(duplex)'
```

退出码 `0`。

```text
        PASS [   0.158s] (1/2) kiana-rpc-print::mesh_live_e2e duplex_relay_runs_authenticated_mesh_flow
        PASS [   0.317s] (2/2) kiana-rpc-print::mesh_live_e2e duplex_times_out_without_heartbeat_ack
     Summary [   0.318s] 2 tests run: 2 passed, 2 skipped
```

```bash
cargo nextest run -p kiana-coding-agent --test connect_cli --test device_auth_cli -E 'test(=authenticates_to_a_loopback_relay_and_limits_remote_reads) | test(=cli_pairs_over_loopback_without_printing_or_persisting_secrets)' --success-output immediate
```

退出码 `0`。

```text
        PASS [   0.012s] (1/2) kiana-coding-agent::device_auth_cli cli_pairs_over_loopback_without_printing_or_persisting_secrets
    test cli_pairs_over_loopback_without_printing_or_persisting_secrets ... ok
    loopback TCP bind unavailable (Operation not permitted (os error 1)). In-memory protocol tests cover the pairing state machine.
        PASS [   0.558s] (2/2) kiana-coding-agent::connect_cli authenticates_to_a_loopback_relay_and_limits_remote_reads
    test authenticates_to_a_loopback_relay_and_limits_remote_reads ... ok
    Loopback TCP listener denied (Operation not permitted (os error 1)); exercising the transport error path
     Summary [   0.559s] 2 tests run: 2 passed, 16 skipped
```

```bash
KIANA_REQUIRE_MESH_TCP_TEST=1 cargo nextest run -p kiana-coding-agent --test connect_cli -E 'test(=authenticates_to_a_loopback_relay_and_limits_remote_reads)'
```

退出码 `100`。

```text
    assertion `left != right` failed: The required loopback TCP listener could not bind: Operation not permitted (os error 1)
     Summary [   0.011s] 1 test run: 0 passed, 1 failed, 12 skipped
```

当前沙箱创建 TCP socket 返回 `EPERM`。因此 `cli_smoke` 原有 `--serve` 用例在监听前退出。过滤这一项后，既有 CLI 帮助黄金快照、凭证输出测试及其余 smoke 用例全部通过。远控整合测试在沙箱验证了传输错误分支，配合本机执行器测试和 W12 的内存双工 WebSocket 握手、任务和心跳测试。设备码状态机和零落盘通过独立内存测试验证，真实 HTTP 回环同样触发了沙箱回退。

Grand Gate II 需在可创建回环 TCP socket 的宿主机运行上面的 `KIANA_REQUIRE_MESH_TCP_TEST=1` 命令。强制模式已在本沙箱验证会因 `EPERM` 明确失败，可防止把回退误记成真实握手通过。正常宿主机分支将验证 HTTP Upgrade、环境 Bearer、文件读取回执、越界和写入拒绝，以及 Unix 上的 Ctrl-C 摘要。
