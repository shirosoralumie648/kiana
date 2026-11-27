# WP03-S8b 验收报告

## 1. 目标与结论

AC26 的内置斜杠命令表共 27 项。`settings` 后依次为 `config`、`doctor`，原有 25 项的名称、描述、参数提示和相对顺序保持一致。

`/config` 与 `/settings` 打开同一个设置选择器。集成测试确认两次渲染逐行一致，均包含 `Type to search`。`/doctor` 将宿主启动时采集的检查结果与当前会话的实时配置层级追加到聊天区，再通过 `show_status` 显示检查总数和失败数。

## 2. 变更清单

- `crates/kiana-core/src/slash_commands.rs` 增加两个无参数提示的命令，更新文档和命令顺序测试。
- `crates/kiana-core/tests/slash_commands.rs` 在整表及序列化用例中以 25 项 fixture 和两个原生扩展为基准。
- `crates/kiana-interactive/src/interactive_mode.rs` 增加可选检查快照，供整个会话读取，并同步命令表注释。
- `crates/kiana-interactive/src/interactive_mode/commands/mod.rs` 接入两个命令。`/config` 调用既有选择器，`/doctor` 调用诊断处理器。
- `crates/kiana-interactive/src/interactive_mode/commands/doctor.rs` 添加同步处理器、纯文本报告和状态行格式化函数。两个单测直接调用渲染器，覆盖 11 条合成检查以及临时配置层级。
- `crates/kiana-interactive/tests/interactive_mode_config_reload.rs` 注入合成快照并验证两个斜杠命令的派发结果。
- `crates/kiana-coding-agent/src/app.rs` 在 Interactive 分支采集并注入启动检查快照。
- `docs/plans/slices/WP03-S8b_result.md` 记录验证输出和取舍。

## 3. 验证结果

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
```

| 检查 | 结果 |
| --- | --- |
| 联合 `cargo check` | 三个 crate 通过 |
| kiana-core 斜杠命令单测 | 3 项通过 |
| kiana-core 斜杠命令集成测试 | 6 项通过 |
| kiana-interactive doctor 单测 | 2 项通过 |
| kiana-interactive 配置热加载及新命令集成测试 | 4 项通过 |
| kiana-interactive 内置命令回归 | 默认后端三次均为 42 项通过、1 项失败。Landlock 复验 43 项通过 |
| kiana-session 面板命令回归 | 7 项通过 |
| kiana-coding-agent doctor 单测 | 26 项通过 |
| 格式检查 | `kiana-core` 保留三处基线差异，`kiana-interactive` 和 `kiana-coding-agent` 均通过且零输出 |
| Clippy | 三个 crate 通过，保留既有警告 |
| 工作区检查 | `git diff --check` 通过，Cargo 清单、锁文件和 fixture 均与 HEAD 一致，改动限于八个许可文件 |

七组 Nextest 用例合计 91 项通过，其中内置命令回归取 Landlock 复验结果。

`kiana-core` 的 fmt 输出与 S8a 基线逐行一致，位置为 `src/file_lock.rs:52`、`src/file_lock.rs:108` 和 `src/lib.rs:123`。任务书中的 `src/lib.rs:122` 对应同一项模块排序差异。Clippy 带位置的警告均已出现在 S8a。

以下保留各命令输出，去除 ANSI 终端标记和行尾空白。空代码块表示零输出。

### 首轮验证与重试

首轮停在 `kiana-interactive` 格式检查，诊断实现和配置集成测试两个文件共出现 8 处排版差异。手工调整后完整复验。

<details>
<summary><code>cargo check -p kiana-core -p kiana-interactive -p kiana-coding-agent</code>（退出码 0）</summary>

```text
    Checking kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
    Checking kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
    Checking kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
    Checking kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
    Checking kiana-compaction v0.1.0 (/home/ctyun/code/kiana/crates/kiana-compaction)
    Checking kiana-theme v0.1.0 (/home/ctyun/code/kiana/crates/kiana-theme)
    Checking kiana-ext-api v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ext-api)
    Checking kiana-ui-kit v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ui-kit)
    Checking kiana-tools v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tools)
    Checking kiana-export v0.1.0 (/home/ctyun/code/kiana/crates/kiana-export)
    Checking kiana-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-extensions)
    Checking kiana-resources v0.1.0 (/home/ctyun/code/kiana/crates/kiana-resources)
    Checking kiana-builtin-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-builtin-extensions)
    Checking kiana-session v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session)
    Checking kiana-rpc-print v0.1.0 (/home/ctyun/code/kiana/crates/kiana-rpc-print)
    Checking kiana-interactive v0.1.0 (/home/ctyun/code/kiana/crates/kiana-interactive)
    Checking kiana-coding-agent v0.1.0 (/home/ctyun/code/kiana/crates/kiana-coding-agent)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 08s
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-core --lib slash_commands</code>（退出码 0）</summary>

```text
   Compiling kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
    Finished `test` profile [unoptimized] target(s) in 6.91s
────────────
 Nextest run ID 37dc203d-ae58-48db-8730-2166a64b743f with nextest profile: default
    Starting 3 tests across 1 binary (101 tests skipped)
        PASS [   0.013s] (1/3) kiana-core slash_commands::tests::argument_hints_match_the_builtin_table
        PASS [   0.013s] (2/3) kiana-core slash_commands::tests::quit_uses_app_name_and_docs_commands_are_absent
        PASS [   0.014s] (3/3) kiana-core slash_commands::tests::table_has_the_27_builtin_entries_in_order
────────────
     Summary [   0.016s] 3 tests run: 3 passed, 101 skipped
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-core --test slash_commands</code>（退出码 0）</summary>

```text
   Compiling kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
    Finished `test` profile [unoptimized] target(s) in 7.62s
────────────
 Nextest run ID f5528930-9437-48e3-8bc7-e281e4153a5a with nextest profile: default
    Starting 6 tests across 1 binary
        PASS [   0.010s] (1/6) kiana-core::slash_commands slash_command_source_uses_the_ts_literals
        PASS [   0.010s] (2/6) kiana-core::slash_commands docs_only_commands_are_not_in_the_table
        PASS [   0.010s] (3/6) kiana-core::slash_commands serialization_round_trips_the_fixture
        PASS [   0.010s] (4/6) kiana-core::slash_commands quit_description_uses_app_name_at_runtime
        PASS [   0.011s] (5/6) kiana-core::slash_commands builtin_table_matches_the_ts_golden_fixture
        PASS [   0.011s] (6/6) kiana-core::slash_commands slash_command_info_serializes_source_info_camel_case
────────────
     Summary [   0.012s] 6 tests run: 6 passed, 0 skipped
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-interactive --lib doctor</code>（退出码 0）</summary>

```text
   Compiling kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
   Compiling kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
   Compiling kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
   Compiling kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
   Compiling kiana-compaction v0.1.0 (/home/ctyun/code/kiana/crates/kiana-compaction)
   Compiling kiana-theme v0.1.0 (/home/ctyun/code/kiana/crates/kiana-theme)
   Compiling kiana-ext-api v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ext-api)
   Compiling kiana-ui-kit v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ui-kit)
   Compiling kiana-tools v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tools)
   Compiling kiana-export v0.1.0 (/home/ctyun/code/kiana/crates/kiana-export)
   Compiling kiana-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-extensions)
   Compiling kiana-resources v0.1.0 (/home/ctyun/code/kiana/crates/kiana-resources)
   Compiling kiana-builtin-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-builtin-extensions)
   Compiling kiana-session v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session)
   Compiling kiana-interactive v0.1.0 (/home/ctyun/code/kiana/crates/kiana-interactive)
    Finished `test` profile [unoptimized] target(s) in 4m 47s
────────────
 Nextest run ID b6f3b377-64df-4916-a60a-d396e45f46e1 with nextest profile: default
    Starting 2 tests across 1 binary (141 tests skipped)
        PASS [   0.017s] (1/2) kiana-interactive interactive_mode::commands::doctor::tests::report_renders_every_check_and_summary
        PASS [   0.023s] (2/2) kiana-interactive interactive_mode::commands::doctor::tests::report_includes_live_config_layers
────────────
     Summary [   0.024s] 2 tests run: 2 passed, 141 skipped
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-interactive --test interactive_mode_config_reload</code>（退出码 0）</summary>

```text
   Compiling kiana-interactive v0.1.0 (/home/ctyun/code/kiana/crates/kiana-interactive)
    Finished `test` profile [unoptimized] target(s) in 1m 08s
────────────
 Nextest run ID 22b1e72f-e0ad-4c05-9c91-75978de6b720 with nextest profile: default
    Starting 4 tests across 1 binary
        PASS [   1.302s] (1/4) kiana-interactive::interactive_mode_config_reload config_slash_opens_same_settings_panel
        PASS [   1.303s] (2/4) kiana-interactive::interactive_mode_config_reload doctor_slash_renders_report_and_fail_count
        PASS [   1.439s] (3/4) kiana-interactive::interactive_mode_config_reload blocked_config_change_renders_reason_warning
        PASS [   1.758s] (4/4) kiana-interactive::interactive_mode_config_reload external_settings_edit_applies_theme_within_one_second
────────────
     Summary [   1.759s] 4 tests run: 4 passed, 0 skipped
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-interactive --test interactive_mode_commands</code>（首次运行）（退出码 100）</summary>

```text
   Compiling kiana-interactive v0.1.0 (/home/ctyun/code/kiana/crates/kiana-interactive)
    Finished `test` profile [unoptimized] target(s) in 13.02s
────────────
 Nextest run ID 1fb2c1c3-c6ea-44c2-b186-bc5e28fe5e52 with nextest profile: default
    Starting 43 tests across 1 binary
        PASS [   0.037s] ( 1/43) kiana-interactive::interactive_mode_commands enforces_command_token_boundaries
        PASS [   1.379s] ( 2/43) kiana-interactive::interactive_mode_commands dispatch_clears_the_editor_for_commands
        PASS [   1.398s] ( 3/43) kiana-interactive::interactive_mode_commands bom_prefixed_command_still_dispatches_as_a_command
        PASS [   1.483s] ( 4/43) kiana-interactive::interactive_mode_commands fork_on_empty_session_reports_no_messages
        PASS [   1.489s] ( 5/43) kiana-interactive::interactive_mode_commands export_to_jsonl_writes_the_file_and_reports_the_path
        PASS [   1.555s] ( 6/43) kiana-interactive::interactive_mode_commands clone_without_a_leaf_reports_nothing_to_clone
        PASS [   1.570s] ( 7/43) kiana-interactive::interactive_mode_commands copy_without_messages_reports_the_exact_error
        PASS [   1.611s] ( 8/43) kiana-interactive::interactive_mode_commands bash_executor_error_appears_in_the_submitted_command_card
        FAIL [   1.656s] ( 9/43) kiana-interactive::interactive_mode_commands bash_command_runs_and_clears_bash_mode
  stdout ───

    running 1 test
    test bash_command_runs_and_clears_bash_mode ... FAILED

    failures:

    failures:
        bash_command_runs_and_clears_bash_mode

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 42 filtered out; finished in 1.58s

  stderr ───

    thread 'bash_command_runs_and_clears_bash_mode' (4824) panicked at crates/kiana-interactive/tests/interactive_mode_commands.rs:621:9:

    ────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
     $ echo hi

     bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted


     (exit 1)
    ────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────

    ────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
     $ exit 7

     bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted


     (exit 1)
    ────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   1.665s] (10/43) kiana-interactive::interactive_mode_commands bash_command_cancelled_from_the_editor_keeps_cancelled_status
        PASS [   1.685s] (11/43) kiana-interactive::interactive_mode_commands copy_code_lists_recent_assistant_blocks_and_escape_restores_editor
        PASS [   1.775s] (12/43) kiana-interactive::interactive_mode_commands command_submitted_from_the_editor_mounts_and_closes_its_selector
        PASS [   1.803s] (13/43) kiana-interactive::interactive_mode_commands bom_prefixed_bang_still_enables_bash_mode
        PASS [   0.065s] (14/43) kiana-interactive::interactive_mode_commands preserves_apostrophes_in_unquoted_import_path_arguments
        PASS [   2.487s] (15/43) kiana-interactive::interactive_mode_commands clone_forked_the_current_leaf_into_a_new_session
        PASS [   1.519s] (16/43) kiana-interactive::interactive_mode_commands name_normalization_warns_with_the_json_quoted_names
        PASS [   1.672s] (17/43) kiana-interactive::interactive_mode_commands import_reports_a_missing_file_as_a_non_fatal_error
        PASS [   1.707s] (18/43) kiana-interactive::interactive_mode_commands model_command_without_arguments_mounts_the_model_selector
        PASS [   1.591s] (19/43) kiana-interactive::interactive_mode_commands name_sets_the_session_name
        PASS [   1.609s] (20/43) kiana-interactive::interactive_mode_commands name_without_argument_reports_usage
        PASS [   3.377s] (21/43) kiana-interactive::interactive_mode_commands changing_cache_miss_setting_defers_transcript_rebuild_until_input_returns
        PASS [   1.726s] (22/43) kiana-interactive::interactive_mode_commands name_with_a_bom_only_argument_reports_usage
        PASS [   1.721s] (23/43) kiana-interactive::interactive_mode_commands permissions_workspace_revokes_only_the_single_source_and_updates_the_session
        PASS [   1.887s] (24/43) kiana-interactive::interactive_mode_commands non_command_input_goes_to_pending_user_inputs
        PASS [   0.082s] (25/43) kiana-interactive::interactive_mode_commands strips_quotes_from_import_path_arguments
        PASS [   1.799s] (26/43) kiana-interactive::interactive_mode_commands real_editor_submit_clears_the_editor_and_records_pending_input
        PASS [   2.439s] (27/43) kiana-interactive::interactive_mode_commands model_settings_preserve_drafts_and_apply_supported_ultra_effort
        PASS [   4.377s] (28/43) kiana-interactive::interactive_mode_commands hotkeys_command_displays_rebound_and_unbound_contextual_keys
        PASS [   3.077s] (29/43) kiana-interactive::interactive_mode_commands import_confirms_then_replaces_the_current_session
        PASS [   4.518s] (30/43) kiana-interactive::interactive_mode_commands hotkeys_command_groups_fullscreen_and_session_picker_defaults
        PASS [   2.097s] (31/43) kiana-interactive::interactive_mode_commands selecting_a_model_closes_the_selector
        PASS [   1.465s] (32/43) kiana-interactive::interactive_mode_commands settings_command_mounts_the_selector
        PASS [   3.297s] (33/43) kiana-interactive::interactive_mode_commands hotkeys_command_lists_the_bash_shortcuts
        PASS [   1.609s] (34/43) kiana-interactive::interactive_mode_commands session_command_renders_the_template
        PASS [   1.740s] (35/43) kiana-interactive::interactive_mode_commands settings_changes_apply_to_existing_chat_components
        PASS [   1.717s] (36/43) kiana-interactive::interactive_mode_commands settings_expose_retry_branch_summary_and_analytics_preferences
        PASS [   1.708s] (37/43) kiana-interactive::interactive_mode_commands settings_language_change_persists_and_localizes_pending_lines
        PASS [   1.419s] (38/43) kiana-interactive::interactive_mode_commands tree_selector_mounts_for_a_session_with_entries
        PASS [   1.498s] (39/43) kiana-interactive::interactive_mode_commands thinking_argument_with_a_bom_prefix_selects_the_level
        PASS [   1.704s] (40/43) kiana-interactive::interactive_mode_commands settings_text_submenus_persist_shell_options
        PASS [   1.700s] (41/43) kiana-interactive::interactive_mode_commands settings_write_error_is_reported_and_reverts_the_displayed_value
        PASS [   1.700s] (42/43) kiana-interactive::interactive_mode_commands typing_bang_toggles_bash_mode_and_escape_restores_it
        PASS [   1.514s] (43/43) kiana-interactive::interactive_mode_commands user_bash_invalid_extension_result_fails_closed_from_the_editor
────────────
     Summary [   5.511s] 43 tests run: 42 passed, 1 failed, 0 skipped
        FAIL [   1.656s] ( 9/43) kiana-interactive::interactive_mode_commands bash_command_runs_and_clears_bash_mode
error: test run failed
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-interactive --test interactive_mode_commands</code>（第一次重试）（退出码 100）</summary>

```text
    Finished `test` profile [unoptimized] target(s) in 1.05s
────────────
 Nextest run ID 416a5357-9d7c-40d3-97ea-e468856aa791 with nextest profile: default
    Starting 43 tests across 1 binary
        PASS [   0.035s] ( 1/43) kiana-interactive::interactive_mode_commands enforces_command_token_boundaries
        PASS [   1.494s] ( 2/43) kiana-interactive::interactive_mode_commands copy_without_messages_reports_the_exact_error
        PASS [   1.602s] ( 3/43) kiana-interactive::interactive_mode_commands fork_on_empty_session_reports_no_messages
        PASS [   1.611s] ( 4/43) kiana-interactive::interactive_mode_commands clone_without_a_leaf_reports_nothing_to_clone
        PASS [   1.668s] ( 5/43) kiana-interactive::interactive_mode_commands dispatch_clears_the_editor_for_commands
        PASS [   1.776s] ( 6/43) kiana-interactive::interactive_mode_commands export_to_jsonl_writes_the_file_and_reports_the_path
        FAIL [   1.872s] ( 7/43) kiana-interactive::interactive_mode_commands bash_command_runs_and_clears_bash_mode
  stdout ───

    running 1 test
    test bash_command_runs_and_clears_bash_mode ... FAILED

    failures:

    failures:
        bash_command_runs_and_clears_bash_mode

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 42 filtered out; finished in 1.79s

  stderr ───

    thread 'bash_command_runs_and_clears_bash_mode' (111) panicked at crates/kiana-interactive/tests/interactive_mode_commands.rs:621:9:

    ────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
     $ echo hi

     bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted


     (exit 1)
    ────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────

    ────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
     $ exit 7

     bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted


     (exit 1)
    ────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   1.887s] ( 8/43) kiana-interactive::interactive_mode_commands bash_executor_error_appears_in_the_submitted_command_card
        PASS [   1.887s] ( 9/43) kiana-interactive::interactive_mode_commands bom_prefixed_bang_still_enables_bash_mode
        PASS [   1.892s] (10/43) kiana-interactive::interactive_mode_commands bash_command_cancelled_from_the_editor_keeps_cancelled_status
        PASS [   1.992s] (11/43) kiana-interactive::interactive_mode_commands bom_prefixed_command_still_dispatches_as_a_command
        PASS [   2.101s] (12/43) kiana-interactive::interactive_mode_commands copy_code_lists_recent_assistant_blocks_and_escape_restores_editor
        PASS [   2.174s] (13/43) kiana-interactive::interactive_mode_commands command_submitted_from_the_editor_mounts_and_closes_its_selector
        PASS [   0.043s] (14/43) kiana-interactive::interactive_mode_commands preserves_apostrophes_in_unquoted_import_path_arguments
        PASS [   3.004s] (15/43) kiana-interactive::interactive_mode_commands clone_forked_the_current_leaf_into_a_new_session
        PASS [   1.388s] (16/43) kiana-interactive::interactive_mode_commands name_with_a_bom_only_argument_reports_usage
        PASS [   1.694s] (17/43) kiana-interactive::interactive_mode_commands import_reports_a_missing_file_as_a_non_fatal_error
        PASS [   1.426s] (18/43) kiana-interactive::interactive_mode_commands name_sets_the_session_name
        PASS [   1.601s] (19/43) kiana-interactive::interactive_mode_commands name_normalization_warns_with_the_json_quoted_names
        PASS [   1.622s] (20/43) kiana-interactive::interactive_mode_commands name_without_argument_reports_usage
        PASS [   3.571s] (21/43) kiana-interactive::interactive_mode_commands changing_cache_miss_setting_defers_transcript_rebuild_until_input_returns
        PASS [   2.128s] (22/43) kiana-interactive::interactive_mode_commands model_command_without_arguments_mounts_the_model_selector
        PASS [   2.028s] (23/43) kiana-interactive::interactive_mode_commands model_settings_preserve_drafts_and_apply_supported_ultra_effort
        PASS [   0.069s] (24/43) kiana-interactive::interactive_mode_commands strips_quotes_from_import_path_arguments
        PASS [   1.889s] (25/43) kiana-interactive::interactive_mode_commands non_command_input_goes_to_pending_user_inputs
        PASS [   1.899s] (26/43) kiana-interactive::interactive_mode_commands permissions_workspace_revokes_only_the_single_source_and_updates_the_session
        PASS [   1.880s] (27/43) kiana-interactive::interactive_mode_commands real_editor_submit_clears_the_editor_and_records_pending_input
        PASS [   4.202s] (28/43) kiana-interactive::interactive_mode_commands hotkeys_command_displays_rebound_and_unbound_contextual_keys
        PASS [   2.783s] (29/43) kiana-interactive::interactive_mode_commands import_confirms_then_replaces_the_current_session
        PASS [   4.661s] (30/43) kiana-interactive::interactive_mode_commands hotkeys_command_groups_fullscreen_and_session_picker_defaults
        PASS [   3.303s] (31/43) kiana-interactive::interactive_mode_commands hotkeys_command_lists_the_bash_shortcuts
        PASS [   1.632s] (32/43) kiana-interactive::interactive_mode_commands session_command_renders_the_template
        PASS [   1.609s] (33/43) kiana-interactive::interactive_mode_commands settings_command_mounts_the_selector
        PASS [   2.106s] (34/43) kiana-interactive::interactive_mode_commands selecting_a_model_closes_the_selector
        PASS [   1.818s] (35/43) kiana-interactive::interactive_mode_commands settings_changes_apply_to_existing_chat_components
        PASS [   1.802s] (36/43) kiana-interactive::interactive_mode_commands settings_expose_retry_branch_summary_and_analytics_preferences
        PASS [   1.397s] (37/43) kiana-interactive::interactive_mode_commands tree_selector_mounts_for_a_session_with_entries
        PASS [   1.809s] (38/43) kiana-interactive::interactive_mode_commands settings_language_change_persists_and_localizes_pending_lines
        PASS [   1.515s] (39/43) kiana-interactive::interactive_mode_commands thinking_argument_with_a_bom_prefix_selects_the_level
        PASS [   1.849s] (40/43) kiana-interactive::interactive_mode_commands settings_text_submenus_persist_shell_options
        PASS [   1.899s] (41/43) kiana-interactive::interactive_mode_commands settings_write_error_is_reported_and_reverts_the_displayed_value
        PASS [   1.629s] (42/43) kiana-interactive::interactive_mode_commands user_bash_invalid_extension_result_fails_closed_from_the_editor
        PASS [   1.774s] (43/43) kiana-interactive::interactive_mode_commands typing_bang_toggles_bash_mode_and_escape_restores_it
────────────
     Summary [   5.776s] 43 tests run: 42 passed, 1 failed, 0 skipped
        FAIL [   1.872s] ( 7/43) kiana-interactive::interactive_mode_commands bash_command_runs_and_clears_bash_mode
error: test run failed
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-interactive --test interactive_mode_commands</code>（第二次重试）（退出码 100）</summary>

```text
    Finished `test` profile [unoptimized] target(s) in 0.94s
────────────
 Nextest run ID dd51d724-1e37-4e65-8d05-9414d603be1b with nextest profile: default
    Starting 43 tests across 1 binary
        PASS [   0.031s] ( 1/43) kiana-interactive::interactive_mode_commands enforces_command_token_boundaries
        PASS [   1.356s] ( 2/43) kiana-interactive::interactive_mode_commands clone_without_a_leaf_reports_nothing_to_clone
        PASS [   1.417s] ( 3/43) kiana-interactive::interactive_mode_commands export_to_jsonl_writes_the_file_and_reports_the_path
        PASS [   1.421s] ( 4/43) kiana-interactive::interactive_mode_commands dispatch_clears_the_editor_for_commands
        PASS [   1.425s] ( 5/43) kiana-interactive::interactive_mode_commands bom_prefixed_command_still_dispatches_as_a_command
        PASS [   1.489s] ( 6/43) kiana-interactive::interactive_mode_commands fork_on_empty_session_reports_no_messages
        PASS [   1.490s] ( 7/43) kiana-interactive::interactive_mode_commands copy_without_messages_reports_the_exact_error
        PASS [   1.541s] ( 8/43) kiana-interactive::interactive_mode_commands copy_code_lists_recent_assistant_blocks_and_escape_restores_editor
        PASS [   1.597s] ( 9/43) kiana-interactive::interactive_mode_commands bom_prefixed_bang_still_enables_bash_mode
        FAIL [   1.606s] (10/43) kiana-interactive::interactive_mode_commands bash_command_runs_and_clears_bash_mode
  stdout ───

    running 1 test
    test bash_command_runs_and_clears_bash_mode ... FAILED

    failures:

    failures:
        bash_command_runs_and_clears_bash_mode

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 42 filtered out; finished in 1.55s

  stderr ───

    thread 'bash_command_runs_and_clears_bash_mode' (671) panicked at crates/kiana-interactive/tests/interactive_mode_commands.rs:621:9:

    ────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
     $ echo hi

     bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted


     (exit 1)
    ────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────

    ────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
     $ exit 7

     bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted


     (exit 1)
    ────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   1.623s] (11/43) kiana-interactive::interactive_mode_commands command_submitted_from_the_editor_mounts_and_closes_its_selector
        PASS [   1.631s] (12/43) kiana-interactive::interactive_mode_commands bash_executor_error_appears_in_the_submitted_command_card
        PASS [   1.712s] (13/43) kiana-interactive::interactive_mode_commands bash_command_cancelled_from_the_editor_keeps_cancelled_status
        PASS [   0.019s] (14/43) kiana-interactive::interactive_mode_commands preserves_apostrophes_in_unquoted_import_path_arguments
        PASS [   2.531s] (15/43) kiana-interactive::interactive_mode_commands clone_forked_the_current_leaf_into_a_new_session
        PASS [   1.329s] (16/43) kiana-interactive::interactive_mode_commands name_normalization_warns_with_the_json_quoted_names
        PASS [   1.468s] (17/43) kiana-interactive::interactive_mode_commands import_reports_a_missing_file_as_a_non_fatal_error
        PASS [   1.438s] (18/43) kiana-interactive::interactive_mode_commands name_with_a_bom_only_argument_reports_usage
        PASS [   1.668s] (19/43) kiana-interactive::interactive_mode_commands model_command_without_arguments_mounts_the_model_selector
        PASS [   1.482s] (20/43) kiana-interactive::interactive_mode_commands non_command_input_goes_to_pending_user_inputs
        PASS [   1.503s] (21/43) kiana-interactive::interactive_mode_commands name_without_argument_reports_usage
        PASS [   1.648s] (22/43) kiana-interactive::interactive_mode_commands name_sets_the_session_name
        PASS [   3.291s] (23/43) kiana-interactive::interactive_mode_commands changing_cache_miss_setting_defers_transcript_rebuild_until_input_returns
        PASS [   0.031s] (24/43) kiana-interactive::interactive_mode_commands strips_quotes_from_import_path_arguments
        PASS [   1.691s] (25/43) kiana-interactive::interactive_mode_commands permissions_workspace_revokes_only_the_single_source_and_updates_the_session
        PASS [   1.771s] (26/43) kiana-interactive::interactive_mode_commands real_editor_submit_clears_the_editor_and_records_pending_input
        PASS [   2.050s] (27/43) kiana-interactive::interactive_mode_commands model_settings_preserve_drafts_and_apply_supported_ultra_effort
        PASS [   2.486s] (28/43) kiana-interactive::interactive_mode_commands import_confirms_then_replaces_the_current_session
        PASS [   4.130s] (29/43) kiana-interactive::interactive_mode_commands hotkeys_command_displays_rebound_and_unbound_contextual_keys
        PASS [   4.172s] (30/43) kiana-interactive::interactive_mode_commands hotkeys_command_groups_fullscreen_and_session_picker_defaults
        PASS [   1.694s] (31/43) kiana-interactive::interactive_mode_commands selecting_a_model_closes_the_selector
        PASS [   1.503s] (32/43) kiana-interactive::interactive_mode_commands session_command_renders_the_template
        PASS [   1.374s] (33/43) kiana-interactive::interactive_mode_commands settings_command_mounts_the_selector
        PASS [   1.552s] (34/43) kiana-interactive::interactive_mode_commands settings_changes_apply_to_existing_chat_components
        PASS [   1.499s] (35/43) kiana-interactive::interactive_mode_commands settings_language_change_persists_and_localizes_pending_lines
        PASS [   1.543s] (36/43) kiana-interactive::interactive_mode_commands settings_expose_retry_branch_summary_and_analytics_preferences
        PASS [   3.293s] (37/43) kiana-interactive::interactive_mode_commands hotkeys_command_lists_the_bash_shortcuts
        PASS [   1.328s] (38/43) kiana-interactive::interactive_mode_commands thinking_argument_with_a_bom_prefix_selects_the_level
        PASS [   1.338s] (39/43) kiana-interactive::interactive_mode_commands tree_selector_mounts_for_a_session_with_entries
        PASS [   1.542s] (40/43) kiana-interactive::interactive_mode_commands settings_write_error_is_reported_and_reverts_the_displayed_value
        PASS [   1.726s] (41/43) kiana-interactive::interactive_mode_commands settings_text_submenus_persist_shell_options
        PASS [   1.444s] (42/43) kiana-interactive::interactive_mode_commands typing_bang_toggles_bash_mode_and_escape_restores_it
        PASS [   1.518s] (43/43) kiana-interactive::interactive_mode_commands user_bash_invalid_extension_result_fails_closed_from_the_editor
────────────
     Summary [   5.058s] 43 tests run: 42 passed, 1 failed, 0 skipped
        FAIL [   1.606s] (10/43) kiana-interactive::interactive_mode_commands bash_command_runs_and_clears_bash_mode
error: test run failed
```

</details>

<details>
<summary><code>KIANA_SANDBOX=landlock cargo nextest run -p kiana-interactive --test interactive_mode_commands</code>（Landlock 复验）（退出码 0）</summary>

```text
    Finished `test` profile [unoptimized] target(s) in 1.13s
────────────
 Nextest run ID 5fdcf745-8267-4717-9da3-2af51e3e7243 with nextest profile: default
    Starting 43 tests across 1 binary
        PASS [   0.021s] ( 1/43) kiana-interactive::interactive_mode_commands enforces_command_token_boundaries
        PASS [   1.268s] ( 2/43) kiana-interactive::interactive_mode_commands clone_without_a_leaf_reports_nothing_to_clone
        PASS [   1.376s] ( 3/43) kiana-interactive::interactive_mode_commands fork_on_empty_session_reports_no_messages
        PASS [   1.462s] ( 4/43) kiana-interactive::interactive_mode_commands bash_command_runs_and_clears_bash_mode
        PASS [   1.468s] ( 5/43) kiana-interactive::interactive_mode_commands command_submitted_from_the_editor_mounts_and_closes_its_selector
        PASS [   1.488s] ( 6/43) kiana-interactive::interactive_mode_commands dispatch_clears_the_editor_for_commands
        PASS [   1.497s] ( 7/43) kiana-interactive::interactive_mode_commands bom_prefixed_command_still_dispatches_as_a_command
        PASS [   1.498s] ( 8/43) kiana-interactive::interactive_mode_commands bash_command_cancelled_from_the_editor_keeps_cancelled_status
        PASS [   1.599s] ( 9/43) kiana-interactive::interactive_mode_commands bash_executor_error_appears_in_the_submitted_command_card
        PASS [   1.706s] (10/43) kiana-interactive::interactive_mode_commands bom_prefixed_bang_still_enables_bash_mode
        PASS [   1.752s] (11/43) kiana-interactive::interactive_mode_commands copy_code_lists_recent_assistant_blocks_and_escape_restores_editor
        PASS [   1.768s] (12/43) kiana-interactive::interactive_mode_commands copy_without_messages_reports_the_exact_error
        PASS [   1.786s] (13/43) kiana-interactive::interactive_mode_commands export_to_jsonl_writes_the_file_and_reports_the_path
        PASS [   0.078s] (14/43) kiana-interactive::interactive_mode_commands preserves_apostrophes_in_unquoted_import_path_arguments
        PASS [   2.275s] (15/43) kiana-interactive::interactive_mode_commands clone_forked_the_current_leaf_into_a_new_session
        PASS [   1.411s] (16/43) kiana-interactive::interactive_mode_commands import_reports_a_missing_file_as_a_non_fatal_error
        PASS [   1.403s] (17/43) kiana-interactive::interactive_mode_commands name_sets_the_session_name
        PASS [   1.572s] (18/43) kiana-interactive::interactive_mode_commands name_normalization_warns_with_the_json_quoted_names
        PASS [   1.401s] (19/43) kiana-interactive::interactive_mode_commands non_command_input_goes_to_pending_user_inputs
        PASS [   3.175s] (20/43) kiana-interactive::interactive_mode_commands changing_cache_miss_setting_defers_transcript_rebuild_until_input_returns
        PASS [   1.665s] (21/43) kiana-interactive::interactive_mode_commands name_with_a_bom_only_argument_reports_usage
        PASS [   1.987s] (22/43) kiana-interactive::interactive_mode_commands model_command_without_arguments_mounts_the_model_selector
        PASS [   1.596s] (23/43) kiana-interactive::interactive_mode_commands real_editor_submit_clears_the_editor_and_records_pending_input
        PASS [   1.758s] (24/43) kiana-interactive::interactive_mode_commands name_without_argument_reports_usage
        PASS [   0.020s] (25/43) kiana-interactive::interactive_mode_commands strips_quotes_from_import_path_arguments
        PASS [   1.716s] (26/43) kiana-interactive::interactive_mode_commands permissions_workspace_revokes_only_the_single_source_and_updates_the_session
        PASS [   2.262s] (27/43) kiana-interactive::interactive_mode_commands model_settings_preserve_drafts_and_apply_supported_ultra_effort
        PASS [   1.800s] (28/43) kiana-interactive::interactive_mode_commands selecting_a_model_closes_the_selector
        PASS [   4.077s] (29/43) kiana-interactive::interactive_mode_commands hotkeys_command_groups_fullscreen_and_session_picker_defaults
        PASS [   4.163s] (30/43) kiana-interactive::interactive_mode_commands hotkeys_command_displays_rebound_and_unbound_contextual_keys
        PASS [   2.889s] (31/43) kiana-interactive::interactive_mode_commands import_confirms_then_replaces_the_current_session
        PASS [   1.391s] (32/43) kiana-interactive::interactive_mode_commands session_command_renders_the_template
        PASS [   1.401s] (33/43) kiana-interactive::interactive_mode_commands settings_command_mounts_the_selector
        PASS [   1.681s] (34/43) kiana-interactive::interactive_mode_commands settings_changes_apply_to_existing_chat_components
        PASS [   3.439s] (35/43) kiana-interactive::interactive_mode_commands hotkeys_command_lists_the_bash_shortcuts
        PASS [   1.618s] (36/43) kiana-interactive::interactive_mode_commands settings_language_change_persists_and_localizes_pending_lines
        PASS [   1.392s] (37/43) kiana-interactive::interactive_mode_commands thinking_argument_with_a_bom_prefix_selects_the_level
        PASS [   1.409s] (38/43) kiana-interactive::interactive_mode_commands tree_selector_mounts_for_a_session_with_entries
        PASS [   1.749s] (39/43) kiana-interactive::interactive_mode_commands settings_expose_retry_branch_summary_and_analytics_preferences
        PASS [   1.515s] (40/43) kiana-interactive::interactive_mode_commands typing_bang_toggles_bash_mode_and_escape_restores_it
        PASS [   1.799s] (41/43) kiana-interactive::interactive_mode_commands settings_text_submenus_persist_shell_options
        PASS [   1.617s] (42/43) kiana-interactive::interactive_mode_commands settings_write_error_is_reported_and_reverts_the_displayed_value
        PASS [   1.462s] (43/43) kiana-interactive::interactive_mode_commands user_bash_invalid_extension_result_fails_closed_from_the_editor
────────────
     Summary [   5.215s] 43 tests run: 43 passed, 0 skipped
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-session --test panel_commands</code>（退出码 0）</summary>

```text
   Compiling kiana-session v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session)
    Finished `test` profile [unoptimized] target(s) in 7.99s
────────────
 Nextest run ID 0fa0239a-8bf3-4c9b-bc2f-b21bb9115798 with nextest profile: default
    Starting 7 tests across 1 binary
        PASS [   0.018s] (1/7) kiana-session::panel_commands panel_commands_are_disjoint_from_builtins_and_extensions
        PASS [   0.018s] (2/7) kiana-session::panel_commands task_records_are_sorted_sanitized_and_filtered_by_kind
        PASS [   0.017s] (3/7) kiana-session::panel_commands command_text_matching_is_exact_and_ignores_surrounding_space
        PASS [   0.019s] (4/7) kiana-session::panel_commands memory_journal_lists_only_the_requested_session_in_time_order
        PASS [   0.019s] (5/7) kiana-session::panel_commands empty_task_list_reports_the_empty_state
        PASS [   0.874s] (6/7) kiana-session::panel_commands permissions_text_sanitizes_repository_controlled_rule_text
        PASS [   0.880s] (7/7) kiana-session::panel_commands execute_headless_outputs_permissions_and_tasks_text_without_a_model
────────────
     Summary [   0.881s] 7 tests run: 7 passed, 0 skipped
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-coding-agent --lib doctor</code>（退出码 0）</summary>

```text
   Compiling kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
   Compiling kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
   Compiling kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
   Compiling kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
   Compiling kiana-compaction v0.1.0 (/home/ctyun/code/kiana/crates/kiana-compaction)
   Compiling kiana-theme v0.1.0 (/home/ctyun/code/kiana/crates/kiana-theme)
   Compiling kiana-ext-api v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ext-api)
   Compiling kiana-ui-kit v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ui-kit)
   Compiling kiana-tools v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tools)
   Compiling kiana-export v0.1.0 (/home/ctyun/code/kiana/crates/kiana-export)
   Compiling kiana-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-extensions)
   Compiling kiana-resources v0.1.0 (/home/ctyun/code/kiana/crates/kiana-resources)
   Compiling kiana-builtin-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-builtin-extensions)
   Compiling kiana-session v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session)
   Compiling kiana-rpc-print v0.1.0 (/home/ctyun/code/kiana/crates/kiana-rpc-print)
   Compiling kiana-interactive v0.1.0 (/home/ctyun/code/kiana/crates/kiana-interactive)
   Compiling kiana-coding-agent v0.1.0 (/home/ctyun/code/kiana/crates/kiana-coding-agent)
    Finished `test` profile [unoptimized] target(s) in 2m 17s
────────────
 Nextest run ID ef90d475-a7aa-4616-972b-793d6ac36c51 with nextest profile: default
    Starting 26 tests across 1 binary (179 tests skipped)
        PASS [   0.018s] ( 1/26) kiana-coding-agent doctor::tests::config_file_states_map_to_expected_statuses
        PASS [   0.018s] ( 2/26) kiana-coding-agent doctor::tests::migration_errors_do_not_echo_the_top_level_value
        PASS [   0.017s] ( 3/26) kiana-coding-agent doctor::tests::environment_escapes_values_and_reports_internal_families
        PASS [   0.018s] ( 4/26) kiana-coding-agent doctor::tests::crash_check_reports_only_counts
        PASS [   0.019s] ( 5/26) kiana-coding-agent doctor::tests::exit_code_is_one_only_when_something_fails
        PASS [   0.018s] ( 6/26) kiana-coding-agent doctor::tests::auth_reports_configuration_without_any_values
        PASS [   0.019s] ( 7/26) kiana-coding-agent doctor::tests::models_states_report_provider_counts
        PASS [   0.070s] ( 8/26) kiana-coding-agent doctor::tests::json_report_marks_missing_audit_check_as_warn
        PASS [   0.052s] ( 9/26) kiana-coding-agent doctor::tests::report_lists_every_check_with_status_and_summary
        PASS [   0.071s] (10/26) kiana-coding-agent doctor::tests::auth_probe_never_retains_secret_values
        PASS [   0.070s] (11/26) kiana-coding-agent doctor::tests::long_details_are_single_line_and_truncated
        PASS [   0.070s] (12/26) kiana-coding-agent doctor::tests::json_syntax_errors_drop_the_excerpt_but_keep_the_position
        PASS [   0.052s] (13/26) kiana-coding-agent doctor::tests::sandbox_evaluation_tracks_policy_and_backend_availability
        PASS [   0.070s] (14/26) kiana-coding-agent doctor::tests::json_report_serializes_status_and_null_hint
        PASS [   0.071s] (15/26) kiana-coding-agent doctor::tests::crash_probe_requires_a_top_level_array
        PASS [   0.052s] (16/26) kiana-coding-agent doctor::tests::session_dir_check_rejects_files_and_unwritable_parents
        PASS [   0.052s] (17/26) kiana-coding-agent doctor::tests::serde_string_values_are_redacted_from_error_text
        PASS [   0.070s] (18/26) kiana-coding-agent doctor::tests::format_bytes_uses_binary_units
        PASS [   0.053s] (19/26) kiana-coding-agent doctor::tests::path_info_probes_do_not_create_directories
        PASS [   0.050s] (20/26) kiana-coding-agent doctor::tests::settings_probe_matches_runtime_loading_semantics
        PASS [   0.060s] (21/26) kiana-coding-agent doctor::tests::session_dir_precedence_matches_startup_order
        PASS [   0.079s] (22/26) kiana-coding-agent doctor::tests::logging_check_honors_off_and_invalid_env_values
        PASS [   0.080s] (23/26) kiana-coding-agent doctor::tests::disk_check_uses_the_one_gib_threshold
        PASS [   0.015s] (24/26) kiana-coding-agent doctor::tests::terminal_warns_only_on_a_tty_with_limited_term
        PASS [   0.015s] (25/26) kiana-coding-agent doctor::tests::status_labels_and_prefixes_are_stable
        PASS [   0.015s] (26/26) kiana-coding-agent doctor::tests::version_check_uses_the_package_version
────────────
     Summary [   0.088s] 26 tests run: 26 passed, 179 skipped
```

</details>

<details>
<summary><code>cargo fmt --check -p kiana-core</code>（退出码 1）</summary>

```text
Diff in /home/ctyun/code/kiana/crates/kiana-core/src/file_lock.rs:52:
                 .open(&path)?;
             loop {
                 // SAFETY: `fd` 来自仍然存活的 `file`；`flock` 只操作该 fd。
-                let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
+                let result =
+                    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
                 if result == 0 {
-                    return Ok(Some(Self {
-                        path,
-                        _file: file,
-                    }));
+                    return Ok(Some(Self { path, _file: file }));
                 }
                 let error = io::Error::last_os_error();
                 match error.raw_os_error() {
Diff in /home/ctyun/code/kiana/crates/kiana-core/src/file_lock.rs:108:
     fn second_open_description_conflicts_and_release_unblocks() {
         let dir = tempfile::tempdir().unwrap();
         let path = dir.path().join("test.lock");
-        let first = FileLock::try_acquire_exclusive(&path).unwrap().expect("first lock");
+        let first = FileLock::try_acquire_exclusive(&path)
+            .unwrap()
+            .expect("first lock");
         // `flock` 绑定 open file description：同一进程的第二次 open 也会冲突。
         assert!(FileLock::try_acquire_exclusive(&path).unwrap().is_none());
         drop(first);
Diff in /home/ctyun/code/kiana/crates/kiana-core/src/lib.rs:123:
 pub mod mime;
 pub mod output_budget;
 pub mod output_files;
-pub mod process;
 pub mod output_guard;
 pub mod paths;
+pub mod process;
 pub mod shell;
 pub mod slash_commands;
 pub mod sleep;
```

</details>

<details>
<summary><code>cargo fmt --check -p kiana-interactive</code>（退出码 1）</summary>

```text
Diff in /home/ctyun/code/kiana/crates/kiana-interactive/src/interactive_mode/commands/doctor.rs:81:
                 };
                 report.push_str(&format!(
                     "\n    diagnostic: {} at {} (line {}, column {}): {}",
-                    diagnostic.code, key_path, diagnostic.line, diagnostic.column, diagnostic.message,
+                    diagnostic.code,
+                    key_path,
+                    diagnostic.line,
+                    diagnostic.column,
+                    diagnostic.message,
                 ));
             }
         }
Diff in /home/ctyun/code/kiana/crates/kiana-interactive/src/interactive_mode/commands/doctor.rs:126:
             Check::ok("logging", "debug logging disabled"),
             Check::warn("auth", "no provider credentials", "run /login"),
             Check::warn("crashes", "no recent crashes", "no action needed"),
-            Check::fail("config.audit", "audit directory blocked", "remove the blocker"),
+            Check::fail(
+                "config.audit",
+                "audit directory blocked",
+                "remove the blocker",
+            ),
         ];

         let report = render_doctor_report(&checks, &ConfigLayerView::empty());
Diff in /home/ctyun/code/kiana/crates/kiana-interactive/src/interactive_mode/commands/doctor.rs:146:
         ] {
             assert!(report.contains(line), "missing {line:?} in {report}");
         }
-        assert!(report.contains("\n\n汇总：11 项检查，2 项警告，1 项失败"), "{report}");
+        assert!(
+            report.contains("\n\n汇总：11 项检查，2 项警告，1 项失败"),
+            "{report}"
+        );
         assert!(!report.contains("配置层级"), "{report}");
         assert_eq!(doctor_status_line(&checks), "doctor：11 项检查，1 项失败");
     }
Diff in /home/ctyun/code/kiana/crates/kiana-interactive/src/interactive_mode/commands/doctor.rs:180:
             report.contains("\n（宿主未提供检查快照，仅显示配置层级）"),
             "{report}"
         );
-        assert!(report.contains("\n\n配置层级（低 → 高优先级）："), "{report}");
         assert!(
+            report.contains("\n\n配置层级（低 → 高优先级）："),
+            "{report}"
+        );
+        assert!(
             report.contains(&format!(
                 " user path={} exists=true keys=1 fingerprint=sha256:",
                 paths.user_settings.display(),
Diff in /home/ctyun/code/kiana/crates/kiana-interactive/src/interactive_mode/commands/doctor.rs:198:
             "{report}"
         );
         assert!(report.contains("\n配置指纹：sha256:"), "{report}");
-        assert!(report.contains("\n\n汇总：0 项检查，0 项警告，0 项失败"), "{report}");
+        assert!(
+            report.contains("\n\n汇总：0 项检查，0 项警告，0 项失败"),
+            "{report}"
+        );
         assert!(!report.contains("[OK]"), "{report}");
     }
 }
Diff in /home/ctyun/code/kiana/crates/kiana-interactive/tests/interactive_mode_config_reload.rs:53:
         Check::ok("logging", "debug logging disabled"),
         Check::warn("auth", "no provider credentials", "run /login"),
         Check::warn("crashes", "no recent crashes", "no action needed"),
-        Check::fail("config.audit", "audit directory blocked", "remove the blocker"),
+        Check::fail(
+            "config.audit",
+            "audit directory blocked",
+            "remove the blocker",
+        ),
     ]
 }

Diff in /home/ctyun/code/kiana/crates/kiana-interactive/tests/interactive_mode_config_reload.rs:183:
         assert!(fixture.mode.test_has_active_selector());
         let settings_panel = fixture.mode.test_selector_render_text();
         assert!(!settings_panel.is_empty());
-        assert!(settings_panel.contains("Type to search"), "{settings_panel}");
+        assert!(
+            settings_panel.contains("Type to search"),
+            "{settings_panel}"
+        );

         fixture.mode.test_set_editor_text("/config");
         fixture.mode.test_dispatch_submit("/config");
Diff in /home/ctyun/code/kiana/crates/kiana-interactive/tests/interactive_mode_config_reload.rs:217:
             rendered.contains("[FAIL] config.audit: audit directory blocked"),
             "{rendered}"
         );
-        assert!(rendered.contains("配置层级（低 → 高优先级）："), "{rendered}");
+        assert!(
+            rendered.contains("配置层级（低 → 高优先级）："),
+            "{rendered}"
+        );
         assert!(
             rendered.contains("汇总：11 项检查，2 项警告，1 项失败"),
             "{rendered}"
```

</details>

### 手工调整后的验收

<details>
<summary><code>cargo check -p kiana-core -p kiana-interactive -p kiana-coding-agent</code>（退出码 0）</summary>

```text
    Checking kiana-interactive v0.1.0 (/home/ctyun/code/kiana/crates/kiana-interactive)
    Checking kiana-coding-agent v0.1.0 (/home/ctyun/code/kiana/crates/kiana-coding-agent)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 11.18s
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-core --lib slash_commands</code>（退出码 0）</summary>

```text
    Finished `test` profile [unoptimized] target(s) in 0.84s
────────────
 Nextest run ID 3456f842-1f01-41b8-a5ee-8a2ca7b43fa0 with nextest profile: default
    Starting 3 tests across 1 binary (101 tests skipped)
        PASS [   0.013s] (1/3) kiana-core slash_commands::tests::argument_hints_match_the_builtin_table
        PASS [   0.013s] (2/3) kiana-core slash_commands::tests::quit_uses_app_name_and_docs_commands_are_absent
        PASS [   0.013s] (3/3) kiana-core slash_commands::tests::table_has_the_27_builtin_entries_in_order
────────────
     Summary [   0.014s] 3 tests run: 3 passed, 101 skipped
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-core --test slash_commands</code>（退出码 0）</summary>

```text
    Finished `test` profile [unoptimized] target(s) in 0.96s
────────────
 Nextest run ID 815bf7c8-a2ee-46ab-a2f4-0ba1a30d2c84 with nextest profile: default
    Starting 6 tests across 1 binary
        PASS [   0.011s] (1/6) kiana-core::slash_commands builtin_table_matches_the_ts_golden_fixture
        PASS [   0.011s] (2/6) kiana-core::slash_commands slash_command_info_serializes_source_info_camel_case
        PASS [   0.010s] (3/6) kiana-core::slash_commands quit_description_uses_app_name_at_runtime
        PASS [   0.011s] (4/6) kiana-core::slash_commands docs_only_commands_are_not_in_the_table
        PASS [   0.011s] (5/6) kiana-core::slash_commands slash_command_source_uses_the_ts_literals
        PASS [   0.013s] (6/6) kiana-core::slash_commands serialization_round_trips_the_fixture
────────────
     Summary [   0.013s] 6 tests run: 6 passed, 0 skipped
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-interactive --lib doctor</code>（退出码 0）</summary>

```text
   Compiling kiana-interactive v0.1.0 (/home/ctyun/code/kiana/crates/kiana-interactive)
    Finished `test` profile [unoptimized] target(s) in 19.22s
────────────
 Nextest run ID bbe95f05-33ba-40c9-b4d0-49ea99eff60e with nextest profile: default
    Starting 2 tests across 1 binary (141 tests skipped)
        PASS [   0.023s] (1/2) kiana-interactive interactive_mode::commands::doctor::tests::report_renders_every_check_and_summary
        PASS [   0.031s] (2/2) kiana-interactive interactive_mode::commands::doctor::tests::report_includes_live_config_layers
────────────
     Summary [   0.032s] 2 tests run: 2 passed, 141 skipped
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-interactive --test interactive_mode_config_reload</code>（退出码 0）</summary>

```text
   Compiling kiana-interactive v0.1.0 (/home/ctyun/code/kiana/crates/kiana-interactive)
    Finished `test` profile [unoptimized] target(s) in 24.41s
────────────
 Nextest run ID 66868470-5706-4d46-8d91-52ded261241c with nextest profile: default
    Starting 4 tests across 1 binary
        PASS [   1.102s] (1/4) kiana-interactive::interactive_mode_config_reload config_slash_opens_same_settings_panel
        PASS [   1.327s] (2/4) kiana-interactive::interactive_mode_config_reload doctor_slash_renders_report_and_fail_count
        PASS [   1.401s] (3/4) kiana-interactive::interactive_mode_config_reload blocked_config_change_renders_reason_warning
        PASS [   1.665s] (4/4) kiana-interactive::interactive_mode_config_reload external_settings_edit_applies_theme_within_one_second
────────────
     Summary [   1.666s] 4 tests run: 4 passed, 0 skipped
```

</details>

<details>
<summary><code>KIANA_SANDBOX=landlock cargo nextest run -p kiana-interactive --test interactive_mode_commands</code>（退出码 0）</summary>

```text
   Compiling kiana-interactive v0.1.0 (/home/ctyun/code/kiana/crates/kiana-interactive)
    Finished `test` profile [unoptimized] target(s) in 7.89s
────────────
 Nextest run ID acc94380-e703-47ce-a994-045d25ebdfdc with nextest profile: default
    Starting 43 tests across 1 binary
        PASS [   0.021s] ( 1/43) kiana-interactive::interactive_mode_commands enforces_command_token_boundaries
        PASS [   1.410s] ( 2/43) kiana-interactive::interactive_mode_commands export_to_jsonl_writes_the_file_and_reports_the_path
        PASS [   1.426s] ( 3/43) kiana-interactive::interactive_mode_commands bom_prefixed_command_still_dispatches_as_a_command
        PASS [   1.482s] ( 4/43) kiana-interactive::interactive_mode_commands fork_on_empty_session_reports_no_messages
        PASS [   1.524s] ( 5/43) kiana-interactive::interactive_mode_commands dispatch_clears_the_editor_for_commands
        PASS [   1.524s] ( 6/43) kiana-interactive::interactive_mode_commands copy_without_messages_reports_the_exact_error
        PASS [   1.586s] ( 7/43) kiana-interactive::interactive_mode_commands clone_without_a_leaf_reports_nothing_to_clone
        PASS [   1.598s] ( 8/43) kiana-interactive::interactive_mode_commands bom_prefixed_bang_still_enables_bash_mode
        PASS [   1.630s] ( 9/43) kiana-interactive::interactive_mode_commands bash_command_runs_and_clears_bash_mode
        PASS [   1.629s] (10/43) kiana-interactive::interactive_mode_commands copy_code_lists_recent_assistant_blocks_and_escape_restores_editor
        PASS [   1.685s] (11/43) kiana-interactive::interactive_mode_commands bash_command_cancelled_from_the_editor_keeps_cancelled_status
        PASS [   1.685s] (12/43) kiana-interactive::interactive_mode_commands command_submitted_from_the_editor_mounts_and_closes_its_selector
        PASS [   1.796s] (13/43) kiana-interactive::interactive_mode_commands bash_executor_error_appears_in_the_submitted_command_card
        PASS [   0.035s] (14/43) kiana-interactive::interactive_mode_commands preserves_apostrophes_in_unquoted_import_path_arguments
        PASS [   2.505s] (15/43) kiana-interactive::interactive_mode_commands clone_forked_the_current_leaf_into_a_new_session
        PASS [   1.404s] (16/43) kiana-interactive::interactive_mode_commands name_normalization_warns_with_the_json_quoted_names
        PASS [   1.527s] (17/43) kiana-interactive::interactive_mode_commands import_reports_a_missing_file_as_a_non_fatal_error
        PASS [   1.388s] (18/43) kiana-interactive::interactive_mode_commands name_with_a_bom_only_argument_reports_usage
        PASS [   1.518s] (19/43) kiana-interactive::interactive_mode_commands name_sets_the_session_name
        PASS [   1.515s] (20/43) kiana-interactive::interactive_mode_commands non_command_input_goes_to_pending_user_inputs
        PASS [   1.688s] (21/43) kiana-interactive::interactive_mode_commands model_command_without_arguments_mounts_the_model_selector
        PASS [   1.597s] (22/43) kiana-interactive::interactive_mode_commands name_without_argument_reports_usage
        PASS [   3.298s] (23/43) kiana-interactive::interactive_mode_commands changing_cache_miss_setting_defers_transcript_rebuild_until_input_returns
        PASS [   0.025s] (24/43) kiana-interactive::interactive_mode_commands strips_quotes_from_import_path_arguments
        PASS [   1.817s] (25/43) kiana-interactive::interactive_mode_commands permissions_workspace_revokes_only_the_single_source_and_updates_the_session
        PASS [   1.685s] (26/43) kiana-interactive::interactive_mode_commands real_editor_submit_clears_the_editor_and_records_pending_input
        PASS [   2.178s] (27/43) kiana-interactive::interactive_mode_commands model_settings_preserve_drafts_and_apply_supported_ultra_effort
        PASS [   2.475s] (28/43) kiana-interactive::interactive_mode_commands import_confirms_then_replaces_the_current_session
        PASS [   4.307s] (29/43) kiana-interactive::interactive_mode_commands hotkeys_command_displays_rebound_and_unbound_contextual_keys
        PASS [   1.375s] (30/43) kiana-interactive::interactive_mode_commands settings_command_mounts_the_selector
        PASS [   1.912s] (31/43) kiana-interactive::interactive_mode_commands selecting_a_model_closes_the_selector
        PASS [   3.073s] (32/43) kiana-interactive::interactive_mode_commands hotkeys_command_lists_the_bash_shortcuts
        PASS [   1.502s] (33/43) kiana-interactive::interactive_mode_commands session_command_renders_the_template
        PASS [   4.576s] (34/43) kiana-interactive::interactive_mode_commands hotkeys_command_groups_fullscreen_and_session_picker_defaults
        PASS [   1.624s] (35/43) kiana-interactive::interactive_mode_commands settings_changes_apply_to_existing_chat_components
        PASS [   1.531s] (36/43) kiana-interactive::interactive_mode_commands settings_text_submenus_persist_shell_options
        PASS [   1.545s] (37/43) kiana-interactive::interactive_mode_commands settings_language_change_persists_and_localizes_pending_lines
        PASS [   1.672s] (38/43) kiana-interactive::interactive_mode_commands settings_expose_retry_branch_summary_and_analytics_preferences
        PASS [   1.468s] (39/43) kiana-interactive::interactive_mode_commands thinking_argument_with_a_bom_prefix_selects_the_level
        PASS [   1.576s] (40/43) kiana-interactive::interactive_mode_commands settings_write_error_is_reported_and_reverts_the_displayed_value
        PASS [   1.431s] (41/43) kiana-interactive::interactive_mode_commands tree_selector_mounts_for_a_session_with_entries
        PASS [   1.447s] (42/43) kiana-interactive::interactive_mode_commands typing_bang_toggles_bash_mode_and_escape_restores_it
        PASS [   1.461s] (43/43) kiana-interactive::interactive_mode_commands user_bash_invalid_extension_result_fails_closed_from_the_editor
────────────
     Summary [   5.167s] 43 tests run: 43 passed, 0 skipped
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-session --test panel_commands</code>（退出码 0）</summary>

```text
    Finished `test` profile [unoptimized] target(s) in 1.07s
────────────
 Nextest run ID 1e949c21-715f-49a3-b8aa-9449df009a41 with nextest profile: default
    Starting 7 tests across 1 binary
        PASS [   0.015s] (1/7) kiana-session::panel_commands empty_task_list_reports_the_empty_state
        PASS [   0.015s] (2/7) kiana-session::panel_commands command_text_matching_is_exact_and_ignores_surrounding_space
        PASS [   0.015s] (3/7) kiana-session::panel_commands task_records_are_sorted_sanitized_and_filtered_by_kind
        PASS [   0.016s] (4/7) kiana-session::panel_commands memory_journal_lists_only_the_requested_session_in_time_order
        PASS [   0.016s] (5/7) kiana-session::panel_commands panel_commands_are_disjoint_from_builtins_and_extensions
        PASS [   0.899s] (6/7) kiana-session::panel_commands permissions_text_sanitizes_repository_controlled_rule_text
        PASS [   0.954s] (7/7) kiana-session::panel_commands execute_headless_outputs_permissions_and_tasks_text_without_a_model
────────────
     Summary [   0.955s] 7 tests run: 7 passed, 0 skipped
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-coding-agent --lib doctor</code>（退出码 0）</summary>

```text
   Compiling kiana-interactive v0.1.0 (/home/ctyun/code/kiana/crates/kiana-interactive)
   Compiling kiana-coding-agent v0.1.0 (/home/ctyun/code/kiana/crates/kiana-coding-agent)
    Finished `test` profile [unoptimized] target(s) in 26.24s
────────────
 Nextest run ID 4573d899-c14e-47ba-a22c-2a37c8789222 with nextest profile: default
    Starting 26 tests across 1 binary (179 tests skipped)
        PASS [   0.013s] ( 1/26) kiana-coding-agent doctor::tests::crash_check_reports_only_counts
        PASS [   0.012s] ( 2/26) kiana-coding-agent doctor::tests::models_states_report_provider_counts
        PASS [   0.013s] ( 3/26) kiana-coding-agent doctor::tests::long_details_are_single_line_and_truncated
        PASS [   0.015s] ( 4/26) kiana-coding-agent doctor::tests::migration_errors_do_not_echo_the_top_level_value
        PASS [   0.017s] ( 5/26) kiana-coding-agent doctor::tests::environment_escapes_values_and_reports_internal_families
        PASS [   0.020s] ( 6/26) kiana-coding-agent doctor::tests::format_bytes_uses_binary_units
        PASS [   0.021s] ( 7/26) kiana-coding-agent doctor::tests::json_report_serializes_status_and_null_hint
        PASS [   0.022s] ( 8/26) kiana-coding-agent doctor::tests::crash_probe_requires_a_top_level_array
        PASS [   0.011s] ( 9/26) kiana-coding-agent doctor::tests::path_info_probes_do_not_create_directories
        PASS [   0.010s] (10/26) kiana-coding-agent doctor::tests::sandbox_evaluation_tracks_policy_and_backend_availability
        PASS [   0.010s] (11/26) kiana-coding-agent doctor::tests::serde_string_values_are_redacted_from_error_text
        PASS [   0.013s] (12/26) kiana-coding-agent doctor::tests::report_lists_every_check_with_status_and_summary
        PASS [   0.012s] (13/26) kiana-coding-agent doctor::tests::session_dir_check_rejects_files_and_unwritable_parents
        PASS [   0.031s] (14/26) kiana-coding-agent doctor::tests::auth_probe_never_retains_secret_values
        PASS [   0.031s] (15/26) kiana-coding-agent doctor::tests::auth_reports_configuration_without_any_values
        PASS [   0.032s] (16/26) kiana-coding-agent doctor::tests::config_file_states_map_to_expected_statuses
        PASS [   0.031s] (17/26) kiana-coding-agent doctor::tests::disk_check_uses_the_one_gib_threshold
        PASS [   0.032s] (18/26) kiana-coding-agent doctor::tests::json_report_marks_missing_audit_check_as_warn
        PASS [   0.032s] (19/26) kiana-coding-agent doctor::tests::exit_code_is_one_only_when_something_fails
        PASS [   0.012s] (20/26) kiana-coding-agent doctor::tests::session_dir_precedence_matches_startup_order
        PASS [   0.011s] (21/26) kiana-coding-agent doctor::tests::status_labels_and_prefixes_are_stable
        PASS [   0.011s] (22/26) kiana-coding-agent doctor::tests::terminal_warns_only_on_a_tty_with_limited_term
        PASS [   0.034s] (23/26) kiana-coding-agent doctor::tests::json_syntax_errors_drop_the_excerpt_but_keep_the_position
        PASS [   0.011s] (24/26) kiana-coding-agent doctor::tests::version_check_uses_the_package_version
        PASS [   0.022s] (25/26) kiana-coding-agent doctor::tests::settings_probe_matches_runtime_loading_semantics
        PASS [   0.046s] (26/26) kiana-coding-agent doctor::tests::logging_check_honors_off_and_invalid_env_values
────────────
     Summary [   0.048s] 26 tests run: 26 passed, 179 skipped
```

</details>

<details>
<summary><code>cargo fmt --check -p kiana-core</code>（退出码 1）</summary>

```text
Diff in /home/ctyun/code/kiana/crates/kiana-core/src/file_lock.rs:52:
                 .open(&path)?;
             loop {
                 // SAFETY: `fd` 来自仍然存活的 `file`；`flock` 只操作该 fd。
-                let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
+                let result =
+                    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
                 if result == 0 {
-                    return Ok(Some(Self {
-                        path,
-                        _file: file,
-                    }));
+                    return Ok(Some(Self { path, _file: file }));
                 }
                 let error = io::Error::last_os_error();
                 match error.raw_os_error() {
Diff in /home/ctyun/code/kiana/crates/kiana-core/src/file_lock.rs:108:
     fn second_open_description_conflicts_and_release_unblocks() {
         let dir = tempfile::tempdir().unwrap();
         let path = dir.path().join("test.lock");
-        let first = FileLock::try_acquire_exclusive(&path).unwrap().expect("first lock");
+        let first = FileLock::try_acquire_exclusive(&path)
+            .unwrap()
+            .expect("first lock");
         // `flock` 绑定 open file description：同一进程的第二次 open 也会冲突。
         assert!(FileLock::try_acquire_exclusive(&path).unwrap().is_none());
         drop(first);
Diff in /home/ctyun/code/kiana/crates/kiana-core/src/lib.rs:123:
 pub mod mime;
 pub mod output_budget;
 pub mod output_files;
-pub mod process;
 pub mod output_guard;
 pub mod paths;
+pub mod process;
 pub mod shell;
 pub mod slash_commands;
 pub mod sleep;
```

</details>

<details>
<summary><code>cargo fmt --check -p kiana-interactive</code>（退出码 0）</summary>

```text
```

</details>

<details>
<summary><code>cargo fmt --check -p kiana-coding-agent</code>（退出码 0）</summary>

```text
```

</details>

<details>
<summary><code>cargo clippy -p kiana-core</code>（退出码 0）</summary>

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
    Checking kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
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
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 5.56s
```

</details>

<details>
<summary><code>cargo clippy -p kiana-interactive</code>（退出码 0）</summary>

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
    Checking kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
warning: method `from_str` can be confused for the standard trait method `std::str::FromStr::from_str`
   --> crates/kiana-mcp/src/protocol_types.rs:602:5
    |
602 | /     pub fn from_str(value: &str) -> Option<Self> {
603 | |         match value {
604 | |             "user" => Some(PromptRole::User),
605 | |             "assistant" => Some(PromptRole::Assistant),
...   |
608 | |     }
    | |_____^
    |
    = help: consider implementing the trait `std::str::FromStr` or choosing a less ambiguous method name
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#should_implement_trait
    = note: `#[warn(clippy::should_implement_trait)]` on by default

warning: `kiana-mcp` (lib) generated 1 warning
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
    Checking kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
    Checking kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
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

warning: `kiana-permissions` (lib) generated 9 warnings (run `cargo clippy --fix --lib -p kiana-permissions -- ` to apply 8 suggestions)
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

warning: `kiana-session-core` (lib) generated 4 warnings
    Checking kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
    Checking kiana-compaction v0.1.0 (/home/ctyun/code/kiana/crates/kiana-compaction)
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
    Checking kiana-builtin-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-builtin-extensions)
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
warning: this `if` statement can be collapsed
   --> crates/kiana-builtin-extensions/src/mcp/oauth.rs:483:9
    |
483 | /         if let Some(value) = states.get(&self.key) {
484 | |             if kiana_json::js_string::is_truthy(Some(value)) {
485 | |                 if self.issuer_matches(value) {
486 | |                     return (Some(value.clone()), Vec::new(), None);
...   |
490 | |         }
    | |_________^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#collapsible_if
    = note: `#[warn(clippy::collapsible_if)]` on by default
help: collapse nested if block
    |
483 ~         if let Some(value) = states.get(&self.key)
484 ~             && kiana_json::js_string::is_truthy(Some(value)) {
485 |                 if self.issuer_matches(value) {
...
488 |                 return (None, vec![self.key.clone()], None);
489 ~             }
    |

warning: `kiana-builtin-extensions` (lib) generated 1 warning (run `cargo clippy --fix --lib -p kiana-builtin-extensions -- ` to apply 1 suggestion)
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
    Checking kiana-interactive v0.1.0 (/home/ctyun/code/kiana/crates/kiana-interactive)
warning: unnecessary `>= y + 1` or `x - 1 >=`
   --> crates/kiana-interactive/src/components/footer.rs:843:20
    |
843 |                 && visible_width(&context) + METER_CELLS + 1 <= context_budget
    |                    ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^ help: change it to: `visible_width(&context) + METER_CELLS < context_budget`
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#int_plus_one
    = note: `#[warn(clippy::int_plus_one)]` on by default

warning: this loop could be written as a `while let` loop
    --> crates/kiana-interactive/src/components/session_selector.rs:1642:5
     |
1642 | /     loop {
1643 | |         let Ok(content) = read_session_tail(&session.path, max_bytes) else {
1644 | |             // 文件不存在/不可读：不必再试更大的窗口，直接走兜底。
1645 | |             break;
...    |
1655 | |         max_bytes = (max_bytes * 4).min(PREVIEW_TAIL_MAX_BYTES);
1656 | |     }
     | |_____^ help: try: `while let Ok(content) = read_session_tail(&session.path, max_bytes) { .. }`
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#while_let_loop
     = note: `#[warn(clippy::while_let_loop)]` on by default

warning: this expression creates a reference which is immediately dereferenced by the compiler
    --> crates/kiana-interactive/src/components/settings_selector.rs:2938:42
     |
2938 |                 &[("cycle_thinking_key", &cycle_thinking_key)],
     |                                          ^^^^^^^^^^^^^^^^^^^ help: change this to: `cycle_thinking_key`
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#needless_borrow
     = note: `#[warn(clippy::needless_borrow)]` on by default

warning: doc list item without indentation
  --> crates/kiana-interactive/src/components/tool_execution.rs:56:5
   |
56 | //!   首行是否留空由 `render_self_shell` 决定。
   |     ^^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
   = note: `#[warn(clippy::doc_lazy_continuation)]` on by default
help: indent this line
   |
56 | //!     首行是否留空由 `render_self_shell` 决定。
   |       ++

warning: this let-binding has unit value
   --> crates/kiana-interactive/src/interactive_mode/commands/permissions.rs:599:9
    |
599 |         let changed = edit_workspace_permissions(permissions, edit)?;
    |         ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#let_unit_value
    = note: `#[warn(clippy::let_unit_value)]` on by default
help: omit the `let` binding and replace variable usages with `()`
    |
599 ~         edit_workspace_permissions(permissions, edit)?;
600 |         session.validate_workspace_directory_edit(
...
605 |         )?;
606 ~         Ok::<_, String>(())
    |

warning: very complex type used. Consider factoring parts into `type` definitions
   --> crates/kiana-interactive/src/tui_renderer.rs:286:40
    |
286 |     pub fn with_children(&mut self, f: &mut dyn FnMut(&mut Vec<Box<dyn Component>>)) {
    |                                        ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#type_complexity
    = note: `#[warn(clippy::type_complexity)]` on by default

warning: very complex type used. Consider factoring parts into `type` definitions
   --> crates/kiana-interactive/src/tui_renderer.rs:949:40
    |
949 |     pub fn with_children(&mut self, f: &mut dyn FnMut(&mut Vec<Box<dyn Component>>)) {
    |                                        ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#type_complexity

warning: `kiana-interactive` (lib) generated 7 warnings (run `cargo clippy --fix --lib -p kiana-interactive -- ` to apply 3 suggestions)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2m 52s
```

</details>

<details>
<summary><code>cargo clippy -p kiana-coding-agent</code>（退出码 0）</summary>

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
    Checking kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
warning: method `from_str` can be confused for the standard trait method `std::str::FromStr::from_str`
   --> crates/kiana-mcp/src/protocol_types.rs:602:5
    |
602 | /     pub fn from_str(value: &str) -> Option<Self> {
603 | |         match value {
604 | |             "user" => Some(PromptRole::User),
605 | |             "assistant" => Some(PromptRole::Assistant),
...   |
608 | |     }
    | |_____^
    |
    = help: consider implementing the trait `std::str::FromStr` or choosing a less ambiguous method name
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#should_implement_trait
    = note: `#[warn(clippy::should_implement_trait)]` on by default

warning: `kiana-mcp` (lib) generated 1 warning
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
    Checking kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
    Checking kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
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

warning: `kiana-permissions` (lib) generated 9 warnings (run `cargo clippy --fix --lib -p kiana-permissions -- ` to apply 8 suggestions)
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

warning: `kiana-session-core` (lib) generated 4 warnings
    Checking kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
    Checking kiana-compaction v0.1.0 (/home/ctyun/code/kiana/crates/kiana-compaction)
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
    Checking kiana-builtin-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-builtin-extensions)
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
warning: this `if` statement can be collapsed
   --> crates/kiana-builtin-extensions/src/mcp/oauth.rs:483:9
    |
483 | /         if let Some(value) = states.get(&self.key) {
484 | |             if kiana_json::js_string::is_truthy(Some(value)) {
485 | |                 if self.issuer_matches(value) {
486 | |                     return (Some(value.clone()), Vec::new(), None);
...   |
490 | |         }
    | |_________^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#collapsible_if
    = note: `#[warn(clippy::collapsible_if)]` on by default
help: collapse nested if block
    |
483 ~         if let Some(value) = states.get(&self.key)
484 ~             && kiana_json::js_string::is_truthy(Some(value)) {
485 |                 if self.issuer_matches(value) {
...
488 |                 return (None, vec![self.key.clone()], None);
489 ~             }
    |

warning: `kiana-builtin-extensions` (lib) generated 1 warning (run `cargo clippy --fix --lib -p kiana-builtin-extensions -- ` to apply 1 suggestion)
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
    Checking kiana-interactive v0.1.0 (/home/ctyun/code/kiana/crates/kiana-interactive)
    Checking kiana-rpc-print v0.1.0 (/home/ctyun/code/kiana/crates/kiana-rpc-print)
warning: unnecessary `>= y + 1` or `x - 1 >=`
   --> crates/kiana-interactive/src/components/footer.rs:843:20
    |
843 |                 && visible_width(&context) + METER_CELLS + 1 <= context_budget
    |                    ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^ help: change it to: `visible_width(&context) + METER_CELLS < context_budget`
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#int_plus_one
    = note: `#[warn(clippy::int_plus_one)]` on by default

warning: this loop could be written as a `while let` loop
    --> crates/kiana-interactive/src/components/session_selector.rs:1642:5
     |
1642 | /     loop {
1643 | |         let Ok(content) = read_session_tail(&session.path, max_bytes) else {
1644 | |             // 文件不存在/不可读：不必再试更大的窗口，直接走兜底。
1645 | |             break;
...    |
1655 | |         max_bytes = (max_bytes * 4).min(PREVIEW_TAIL_MAX_BYTES);
1656 | |     }
     | |_____^ help: try: `while let Ok(content) = read_session_tail(&session.path, max_bytes) { .. }`
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#while_let_loop
     = note: `#[warn(clippy::while_let_loop)]` on by default

warning: this expression creates a reference which is immediately dereferenced by the compiler
    --> crates/kiana-interactive/src/components/settings_selector.rs:2938:42
     |
2938 |                 &[("cycle_thinking_key", &cycle_thinking_key)],
     |                                          ^^^^^^^^^^^^^^^^^^^ help: change this to: `cycle_thinking_key`
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#needless_borrow
     = note: `#[warn(clippy::needless_borrow)]` on by default

warning: doc list item without indentation
  --> crates/kiana-interactive/src/components/tool_execution.rs:56:5
   |
56 | //!   首行是否留空由 `render_self_shell` 决定。
   |     ^^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
   = note: `#[warn(clippy::doc_lazy_continuation)]` on by default
help: indent this line
   |
56 | //!     首行是否留空由 `render_self_shell` 决定。
   |       ++

warning: this let-binding has unit value
   --> crates/kiana-interactive/src/interactive_mode/commands/permissions.rs:599:9
    |
599 |         let changed = edit_workspace_permissions(permissions, edit)?;
    |         ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#let_unit_value
    = note: `#[warn(clippy::let_unit_value)]` on by default
help: omit the `let` binding and replace variable usages with `()`
    |
599 ~         edit_workspace_permissions(permissions, edit)?;
600 |         session.validate_workspace_directory_edit(
...
605 |         )?;
606 ~         Ok::<_, String>(())
    |

warning: very complex type used. Consider factoring parts into `type` definitions
   --> crates/kiana-interactive/src/tui_renderer.rs:286:40
    |
286 |     pub fn with_children(&mut self, f: &mut dyn FnMut(&mut Vec<Box<dyn Component>>)) {
    |                                        ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#type_complexity
    = note: `#[warn(clippy::type_complexity)]` on by default

warning: very complex type used. Consider factoring parts into `type` definitions
   --> crates/kiana-interactive/src/tui_renderer.rs:949:40
    |
949 |     pub fn with_children(&mut self, f: &mut dyn FnMut(&mut Vec<Box<dyn Component>>)) {
    |                                        ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#type_complexity

warning: `kiana-interactive` (lib) generated 7 warnings (run `cargo clippy --fix --lib -p kiana-interactive -- ` to apply 3 suggestions)
    Checking kiana-coding-agent v0.1.0 (/home/ctyun/code/kiana/crates/kiana-coding-agent)
warning: casting to the same type is unnecessary (`u64` -> `u64`)
    --> crates/kiana-coding-agent/src/doctor.rs:1181:22
     |
1181 |       let block_size = if stats.f_frsize > 0 {
     |  ______________________^
1182 | |         stats.f_frsize
1183 | |     } else {
1184 | |         stats.f_bsize
1185 | |     } as u64;
     | |____________^
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#unnecessary_cast
     = note: `#[warn(clippy::unnecessary_cast)]` on by default
help: try
     |
1181 ~     let block_size = if stats.f_frsize > 0 {
1182 +         stats.f_frsize
1183 +     } else {
1184 +         stats.f_bsize
1185 ~     };
     |

warning: casting to the same type is unnecessary (`u64` -> `u64`)
    --> crates/kiana-coding-agent/src/doctor.rs:1186:10
     |
1186 |     Some((stats.f_bavail as u64).saturating_mul(block_size))
     |          ^^^^^^^^^^^^^^^^^^^^^^^ help: try: `stats.f_bavail`
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#unnecessary_cast

warning: `kiana-coding-agent` (lib) generated 2 warnings (run `cargo clippy --fix --lib -p kiana-coding-agent -- ` to apply 2 suggestions)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 31s
```

</details>

<details>
<summary><code>git diff --stat</code>（退出码 0）</summary>

```text
 crates/kiana-coding-agent/src/app.rs               |  7 ++
 crates/kiana-core/src/slash_commands.rs            | 30 ++++----
 crates/kiana-core/tests/slash_commands.rs          | 31 +++++---
 crates/kiana-interactive/src/interactive_mode.rs   |  9 ++-
 .../src/interactive_mode/commands/mod.rs           | 18 ++++-
 .../tests/interactive_mode_config_reload.rs        | 83 ++++++++++++++++++++++
 6 files changed, 151 insertions(+), 27 deletions(-)
```

</details>

## 4. 越界与取舍说明

1. AC26 写的是 11 项检查，当前 `collect_checks()` 固定收集 13 项。报告和状态行按传入列表计数，11 项用于合成测试数据。
2. 25 项 fixture 逐字节保留。整表测试在解析后的 fixture 中插入两个原生扩展，序列化测试确认前三项顺序后剔除这两项，再与 fixture 比较。
3. `/doctor` 使用宿主启动时的检查快照。每次执行命令只重新读取当前会话目录的配置层级。报告标题、层级标题、汇总和状态提示使用中文，检查名称、前缀、详情及 `hint` 沿用英文检查行口径。
4. AC26 要求直接调用渲染函数测试。新增的 `doctor_slash_renders_report_and_fail_count` 额外验证实际分派、报告挂载和状态行，断言使用稳定子串。斜杠命令没有进程退出码。
5. 按 D6 直接复用设置选择器。打开 `/config` 只读取当前设置，用户主动修改选项时沿用 `/settings` 的既有保存行为。改动均在本切片许可范围内。
6. 默认后端下，`bash_command_runs_and_clears_bash_mode` 三次都因当前环境拒绝 Bubblewrap 创建 `NETLINK_ROUTE` socket 而失败。复验单次以 `KIANA_SANDBOX=landlock` 选择项目已有后端，完整测试二进制通过。测试代码和断言保持原样。

## 5. 遗留问题

- 当前宿主注入 13 项检查，运行时 `/doctor` 的报告和状态行均显示该总数。
- 启动检查快照可能随会话进行而过期。
- 当前执行环境的 Bubblewrap 回归用例仍受 `NETLINK_ROUTE` 权限限制，默认后端的失败输出见第 3 节。
- `kiana-session` 的面板命令源码和测试模块各有一处文档注释仍写 25 项，属于切片许可范围之外。面板无重名检查遍历当前命令表。

## 6. `git status --short`

工作区保留本切片改动。两份 `Kiana_Work_*` 笔记和四份切片任务材料在开始前已存在，报告原为同名空文件。

```text
 M crates/kiana-coding-agent/src/app.rs
 M crates/kiana-core/src/slash_commands.rs
 M crates/kiana-core/tests/slash_commands.rs
 M crates/kiana-interactive/src/interactive_mode.rs
 M crates/kiana-interactive/src/interactive_mode/commands/mod.rs
 M crates/kiana-interactive/tests/interactive_mode_config_reload.rs
?? "Kiana_Work_\345\257\271\350\257\235\350\256\260\345\275\225.md"
?? "Kiana_Work_\350\256\276\350\256\241\346\203\263\346\263\225\346\200\273\350\247\210.md"
?? crates/kiana-interactive/src/interactive_mode/commands/doctor.rs
?? docs/plans/slices/WP03-S8b_base.txt
?? docs/plans/slices/WP03-S8b_head.md
?? docs/plans/slices/WP03-S8b_result.md
?? docs/plans/slices/WP03-S8b_tail.md
?? docs/plans/slices/WP03-S8b_task.md
```
