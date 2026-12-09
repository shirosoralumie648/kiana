# W9-S2 实施与验收结果

实施日期为 2026-12-02（北京时间）。`kiana-sandbox` 的格式检查、Linux 全目标检查、Windows MSVC 交叉检查、两种目标范围的严格 Clippy 和严格 rustdoc 均通过。完整验收仍有两项未通过。Nextest 的一项用例在当前环境无法创建本地 TCP 监听器。全仓架构复跑报告 `kiana-env` 和 `kiana-tui` 的 ratchet 超限。

## 代码改动

`crates/kiana-sandbox/src/spawn.rs:146` 将嵌套条件合并为 let 链，修正 `clippy::collapsible_if`。仅当 `status_fd` 为 `Some(fd)` 时，才先调用 `dup2(fd, 3)`。该调用失败时立即返回 `last_os_error()`，并短路跳过 `fcntl`。成功后才调用 `fcntl(3, F_SETFD, 0)`，失败时立即返回对应错误。既有的 `setsid`、Landlock 设置和状态描述符处理顺序均保留。

与修改前的磁盘快照逐文件比对，crate 内唯一发生变化的是 `spawn.rs` 的这一处条件。既有未提交改动均保留。工作区 `Cargo.toml`、`Cargo.lock` 和 `crates/kiana-sandbox/Cargo.toml` 的 SHA-256 前后一致。Git 仅用于读取状态和检查差异，`git diff --check -- crates/kiana-sandbox/src/spawn.rs` 退出码为 `0`。

## 验收环境

Linux 宿主为 `x86_64-unknown-linux-gnu`，Rust 与 Cargo 均为 `1.99.1`，cargo-nextest 为 `0.9.151`，已安装 `x86_64-pc-windows-msvc` 目标。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

## 验收汇总

| 命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-sandbox -- --check` | 0 | 通过，输出为空 |
| `cargo check -p kiana-sandbox --all-targets` | 0 | Linux 全目标通过，零警告 |
| `cargo check -p kiana-sandbox --target x86_64-pc-windows-msvc` | 0 | Windows MSVC 交叉检查通过，零警告 |
| `cargo clippy -p kiana-sandbox --lib --bins --no-deps -- -D warnings` | 0 | 补充执行以覆盖任务指定的库和二进制目标范围，零告警 |
| `cargo clippy -p kiana-sandbox --all-targets --no-deps -- -D warnings` | 0 | 全目标通过，零告警 |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-sandbox --no-deps` | 0 | 文档生成成功，零警告 |
| `cargo nextest run -p kiana-sandbox --test-threads 4` | 100 | 两次均为 112 项运行、111 项通过、1 项失败、0 项跳过 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0、1、1 | 首次 2/2 通过，后两次 serde 通过、ratchet 失败 |

`landlock_blocks_tcp_connect_when_network_is_disabled` 两次都在 `crates/kiana-sandbox/tests/sandbox.rs:189` 绑定 `127.0.0.1:0` 时收到 `EPERM`，测试未执行第 192 行的子进程启动。独立的 Python 标准库套接字探测在同一地址绑定时也收到 `EPERM`。Landlock TCP 拒连行为因此未在该用例上得到验证。已有的 `landlock_relay_child_has_no_status_writer` 状态描述符回归用例两次均通过。

全仓架构检查首次通过。之后共享工作区中的 `crates/kiana-tui/src/terminal.rs` 发生修改，第二次检查报告该文件生产行数超限。第三次检查仍报告该项，并新增三个 `kiana-env` 文件的超限项。最终执行的 ratchet 共报告 4 项超限，均在本切片范围外。

## 原始输出

以下保留各命令实际捕获的标准输出和标准错误。格式检查的输出为空。

<details>
<summary>cargo check -p kiana-sandbox --all-targets</summary>

```text
    Checking kiana-sandbox v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sandbox)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.34s
```

</details>

<details>
<summary>cargo check -p kiana-sandbox --target x86_64-pc-windows-msvc</summary>

```text
    Checking windows-sys v0.61.2
    Checking mio v1.2.4
    Checking socket2 v0.6.5
    Checking tokio v1.54.1
    Checking kiana-sandbox v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sandbox)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 7.59s
```

</details>

<details>
<summary>cargo clippy -p kiana-sandbox --lib --bins --no-deps -- -D warnings</summary>

```text
    Checking kiana-sandbox v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sandbox)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.86s
```

</details>

<details>
<summary>cargo clippy -p kiana-sandbox --all-targets --no-deps -- -D warnings</summary>

```text
    Checking kiana-sandbox v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sandbox)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.32s
```

</details>

<details>
<summary>RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-sandbox --no-deps</summary>

```text
 Documenting kiana-sandbox v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sandbox)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 3.61s
   Generated /data/cargo-target/doc/kiana_sandbox/index.html
```

</details>

<details>
<summary>Nextest 首次执行</summary>

```text
   Compiling kiana-sandbox v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sandbox)
    Finished `test` profile [unoptimized] target(s) in 3.21s
────────────
 Nextest run ID 05e42fa9-5954-4a63-9417-70067dff8223 with nextest profile: default
    Starting 112 tests across 8 binaries
        PASS [   0.009s] (  1/112) kiana-sandbox bwrap::tests::filesystem_root_write_keeps_private_dev_proc_and_tmp
        PASS [   0.009s] (  2/112) kiana-sandbox bwrap::tests::read_only_mounts_root_and_isolates_network
        PASS [   0.009s] (  3/112) kiana-sandbox bwrap::tests::masks_host_credentials_except_explicit_workspace
        PASS [   0.010s] (  4/112) kiana-sandbox bwrap::tests::non_utf8_cwd_is_rejected
        PASS [   0.008s] (  5/112) kiana-sandbox bwrap::tests::read_only_with_tmp_cwd_keeps_private_tmp_and_a_visible_cwd
        PASS [   0.008s] (  6/112) kiana-sandbox bwrap::tests::read_only_with_network_skips_net_namespace
        PASS [   0.009s] (  7/112) kiana-sandbox bwrap::tests::workspace_write_binds_root_then_protects_subpaths
        PASS [   0.009s] (  8/112) kiana-sandbox bwrap::tests::workspace_write_protects_subpaths_that_do_not_exist_yet
        PASS [   0.008s] (  9/112) kiana-sandbox execution_policy::tests::dangling_symlink_cannot_escape_a_writable_root
        PASS [   0.008s] ( 10/112) kiana-sandbox bwrap::tests::writable_policy_keeps_tmp_cwd_writable
        PASS [   0.007s] ( 11/112) kiana-sandbox execution_policy::tests::every_shell_tool_name_resolves_to_the_same_policy
        PASS [   0.008s] ( 12/112) kiana-sandbox execution_policy::tests::execution_status_messages_are_safety_contracts
        PASS [   0.008s] ( 13/112) kiana-sandbox execution_policy::tests::lexical_normalization_removes_dot_and_parent_components
        PASS [   0.007s] ( 14/112) kiana-sandbox execution_policy::tests::invalid_configuration_denies_everything
        PASS [   0.007s] ( 15/112) kiana-sandbox execution_policy::tests::file_write_requires_at_least_one_path
        PASS [   0.008s] ( 16/112) kiana-sandbox execution_policy::tests::only_backend_unavailable_may_be_retried_automatically
        PASS [   0.009s] ( 17/112) kiana-sandbox execution_policy::tests::read_only_rejects_every_write
        PASS [   0.009s] ( 18/112) kiana-sandbox execution_policy::tests::path_comparison_handles_case_sensitivity
        PASS [   0.009s] ( 19/112) kiana-sandbox execution_policy::tests::reads_are_not_restricted_by_the_write_policy
        PASS [   0.013s] ( 20/112) kiana-sandbox execution_policy::tests::resolve_write_target_returns_the_resolved_path_and_checks_the_tool
        PASS [   0.007s] ( 21/112) kiana-sandbox execution_policy::tests::sandbox_errors_map_to_backend_unavailable
        PASS [   0.008s] ( 22/112) kiana-sandbox execution_policy::tests::shell_and_mcp_are_allowed_under_the_policy
        PASS [   0.008s] ( 23/112) kiana-sandbox execution_policy::tests::symlink_loops_fail_closed
        PASS [   0.011s] ( 24/112) kiana-sandbox execution_policy::tests::unknown_tools_and_mismatched_inputs_fail_closed
        PASS [   0.007s] ( 25/112) kiana-sandbox landlock::tests::writable_roots_do_not_grant_device_creation_or_ioctl
        PASS [   0.008s] ( 26/112) kiana-sandbox landlock::tests::abi_below_four_cannot_enforce_network_denial
        PASS [   0.008s] ( 27/112) kiana-sandbox landlock::tests::access_mask_is_abi_aware
        PASS [   0.007s] ( 28/112) kiana-sandbox relay::tests::parse_status_matrix
        PASS [   0.007s] ( 29/112) kiana-sandbox relay::tests::missing_markers_mean_the_command_never_started
        PASS [   0.007s] ( 30/112) kiana-sandbox landlock::tests::write_mask_blocks_device_node_creation
        PASS [   0.007s] ( 31/112) kiana-sandbox relay::tests::confirmed_exit_is_parsed
        PASS [   0.008s] ( 32/112) kiana-sandbox relay::tests::signal_like_exit_codes_are_not_guessed_as_signals
        PASS [   0.008s] ( 33/112) kiana-sandbox relay::tests::started_without_exit_is_unconfirmed
        PASS [   0.008s] ( 34/112) kiana-sandbox seatbelt::tests::alias_table_maps_tmp
        PASS [   0.008s] ( 35/112) kiana-sandbox relay::tests::unknown_lines_are_ignored
        PASS [   0.008s] ( 36/112) kiana-sandbox seatbelt::tests::dedups_identical_subpaths
        PASS [   0.008s] ( 37/112) kiana-sandbox seatbelt::tests::network_allow_lines_track_policy
        PASS [   0.009s] ( 38/112) kiana-sandbox seatbelt::tests::always_on_denies_present
        PASS [   0.012s] ( 39/112) kiana-sandbox seatbelt::tests::deny_rules_come_after_allows
        PASS [   0.008s] ( 40/112) kiana-sandbox seatbelt::tests::no_allow_default
        PASS [   0.009s] ( 41/112) kiana-sandbox seatbelt::tests::normalizes_paths_idempotently
        PASS [   0.009s] ( 42/112) kiana-sandbox seatbelt::tests::overlapping_write_rules_preserve_exclusions_and_ancestors
        PASS [   0.008s] ( 43/112) kiana-sandbox seatbelt::tests::profile_escaping_golden
        PASS [   0.008s] ( 44/112) kiana-sandbox seatbelt::tests::profile_is_deterministic
        PASS [   0.007s] ( 45/112) kiana-sandbox seatbelt::tests::profile_options_surface_is_closed
        PASS [   0.007s] ( 46/112) kiana-sandbox seatbelt::tests::profile_read_only_golden
        PASS [   0.009s] ( 47/112) kiana-sandbox seatbelt::tests::profile_workspace_write_golden
        PASS [   0.008s] ( 48/112) kiana-sandbox seatbelt::tests::seatbelt_args_are_not_shell_joined
        PASS [   0.009s] ( 49/112) kiana-sandbox seatbelt::tests::rejects_control_chars
        PASS [   0.009s] ( 50/112) kiana-sandbox seatbelt::tests::seatbelt_args_argv_shape_is_exact
        PASS [   0.008s] ( 51/112) kiana-sandbox seatbelt::tests::seatbelt_args_definition_args_are_single_tokens
        PASS [   0.007s] ( 52/112) kiana-sandbox seatbelt::tests::seatbelt_args_profile_is_not_written_to_disk
        PASS [   0.007s] ( 53/112) kiana-sandbox seatbelt::tests::seatbelt_probe_executable_bits
        PASS [   0.008s] ( 54/112) kiana-sandbox tests::auto_selection_degrades_with_structured_event
        PASS [   0.007s] ( 55/112) kiana-sandbox tests::auto_selection_prefers_bubblewrap_and_degrades_to_landlock
        PASS [   0.007s] ( 56/112) kiana-sandbox tests::backend_preference_parsing_is_case_insensitive_and_trimmed
        PASS [   0.009s] ( 57/112) kiana-sandbox tests::auto_selection_without_any_backend_fails_closed_with_guidance
        PASS [   0.007s] ( 58/112) kiana-sandbox tests::degradation_message_explains_the_protection_gap
        PASS [   0.009s] ( 59/112) kiana-sandbox tests::danger_full_access_needs_no_backend
        PASS [   0.008s] ( 60/112) kiana-sandbox tests::degradation_message_without_subpaths_describes_weaker_isolation
        PASS [   0.007s] ( 61/112) kiana-sandbox tests::explicit_backends_never_switch_silently
        PASS [   0.007s] ( 62/112) kiana-sandbox tests::explicit_bubblewrap_failure_does_not_degrade
        PASS [   0.007s] ( 63/112) kiana-sandbox tests::explicit_none_disables_a_sandboxed_policy
        PASS [   0.008s] ( 64/112) kiana-sandbox tests::fail_closed_manager_never_spawns_unsandboxed
        PASS [   0.007s] ( 65/112) kiana-sandbox tests::policy_accessors_round_trip
        PASS [   0.008s] ( 66/112) kiana-sandbox tests::no_backend_guidance_is_actionable
        PASS [   0.007s] ( 67/112) kiana-sandbox::env_policy env_policy_extra_allow_excludes_sensitive_names
        PASS [   0.008s] ( 68/112) kiana-sandbox::env_policy env_policy_filters_inherited_environment_and_applies_overrides
        PASS [   0.009s] ( 69/112) kiana-sandbox::execution_policy parent_traversal_cannot_escape_a_writable_root
        PASS [   0.008s] ( 70/112) kiana-sandbox::execution_policy protected_git_and_kiana_paths_are_denied_under_every_root
        PASS [   0.028s] ( 71/112) kiana-sandbox tests::linux_backend_support_for_subtractive_read_only_subpaths
        PASS [   0.008s] ( 72/112) kiana-sandbox::execution_policy read_only_and_danger_full_access_have_opposite_write_decisions
        PASS [   0.012s] ( 73/112) kiana-sandbox::execution_policy relay_reports_a_confirmed_exit_code
        PASS [   0.035s] ( 74/112) kiana-sandbox::execution_policy bubblewrap_backend_is_available_or_explicitly_skipped
        PASS [   0.009s] ( 75/112) kiana-sandbox::execution_policy shell_resolution_uses_the_same_policy_without_path_checks
        PASS [   0.009s] ( 76/112) kiana-sandbox::execution_policy symlinks_are_resolved_before_the_write_decision
        PASS [   0.010s] ( 77/112) kiana-sandbox::execution_policy two_symlinks_resolve_before_parent_of_new_file
        PASS [   0.008s] ( 78/112) kiana-sandbox::execution_policy unavailable_backend_fails_closed_without_running_the_command
        PASS [   0.011s] ( 79/112) kiana-sandbox::execution_policy workspace_write_allows_every_root_and_rejects_outside_paths
        PASS [   0.014s] ( 80/112) kiana-sandbox::platform_support auto_falls_back_to_landlock_with_degradation
        PASS [   0.031s] ( 81/112) kiana-sandbox::execution_policy unavailable_bubblewrap_is_backend_unavailable_or_explicitly_skipped
        PASS [   0.009s] ( 82/112) kiana-sandbox::platform_support auto_prefers_bubblewrap
        PASS [   0.008s] ( 83/112) kiana-sandbox::platform_support explicit_bubblewrap_never_falls_back
        PASS [   0.007s] ( 84/112) kiana-sandbox::platform_support explicit_landlock_never_falls_back
        PASS [   0.007s] ( 85/112) kiana-sandbox::platform_support explicit_none_disables
        PASS [   0.007s] ( 86/112) kiana-sandbox::platform_support macos_rejects_bubblewrap_and_landlock
        PASS [   0.008s] ( 87/112) kiana-sandbox::platform_support seatbelt_and_bwrap_enforce_read_only_subpaths
        PASS [   0.008s] ( 88/112) kiana-sandbox::platform_support seatbelt_only_on_macos
        PASS [   0.007s] ( 89/112) kiana-sandbox::platform_support windows_guidance_mentions_wsl2
        PASS [   0.122s] ( 90/112) kiana-sandbox::execution_policy relay_killed_after_start_is_unconfirmed_and_the_command_is_not_retried
        PASS [   0.029s] ( 91/112) kiana-sandbox::sandbox auto_detection_picks_a_backend_when_available
        PASS [   0.013s] ( 92/112) kiana-sandbox::sandbox danger_full_access_is_a_passthrough
        PASS [   0.050s] ( 93/112) kiana-sandbox::sandbox bubblewrap_allows_workspace_writes_and_blocks_outside_writes
        PASS [   0.014s] ( 94/112) kiana-sandbox::sandbox landlock_allows_workspace_writes_and_blocks_outside_writes
        FAIL [   0.011s] ( 95/112) kiana-sandbox::sandbox landlock_blocks_tcp_connect_when_network_is_disabled
  stdout ───

    running 1 test
    test landlock_blocks_tcp_connect_when_network_is_disabled ... FAILED

    failures:

    failures:
        landlock_blocks_tcp_connect_when_network_is_disabled

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 7 filtered out; finished in 0.00s

  stderr ───

    thread 'landlock_blocks_tcp_connect_when_network_is_disabled' (1564) panicked at crates/kiana-sandbox/tests/sandbox.rs:189:63:
    bind listener: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.017s] ( 96/112) kiana-sandbox::sandbox landlock_relay_child_has_no_status_writer
        PASS [   0.050s] ( 97/112) kiana-sandbox::sandbox bubblewrap_read_only_blocks_workspace_writes_but_allows_private_tmp
        PASS [   0.009s] ( 98/112) kiana-sandbox::seatbelt_fake_exec args_are_not_shell_joined
        PASS [   0.009s] ( 99/112) kiana-sandbox::seatbelt_fake_exec argv_shape_is_exact
        PASS [   0.008s] (100/112) kiana-sandbox::seatbelt_fake_exec definition_args_are_single_tokens
        PASS [   0.018s] (101/112) kiana-sandbox::seatbelt_fake_exec exit_code_is_confirmed
        PASS [   0.018s] (102/112) kiana-sandbox::seatbelt_fake_exec fake_seatbelt_receives_wrapped_argv_on_linux
        PASS [   0.047s] (103/112) kiana-sandbox::sandbox spawn_uses_the_per_call_cwd_for_chdir
        PASS [   0.010s] (104/112) kiana-sandbox::seatbelt_fake_exec missing_executable_is_unavailable
        PASS [   0.008s] (105/112) kiana-sandbox::seatbelt_fake_exec probe_executable_bits
        PASS [   0.224s] (106/112) kiana-sandbox::execution_policy relay_forwards_termination_to_the_command_and_confirms_the_exit
        PASS [   0.025s] (107/112) kiana-sandbox::seatbelt_fake_exec killed_relay_is_unconfirmed
        PASS [   0.015s] (108/112) kiana-sandbox::seatbelt_fake_exec profile_is_not_written_to_disk
        PASS [   0.018s] (109/112) kiana-sandbox::traceparent no_trace_variables_when_not_requested
        PASS [   0.014s] (110/112) kiana-sandbox::traceparent traceparent_is_injected_after_env_clear
        PASS [   0.028s] (111/112) kiana-sandbox::seatbelt_fake_exec sigkilled_relay_is_unconfirmed
        PASS [   0.019s] (112/112) kiana-sandbox::traceparent relayed_spawn_also_receives_traceparent
────────────
     Summary [   0.402s] 112 tests run: 111 passed, 1 failed, 0 skipped
        FAIL [   0.011s] ( 95/112) kiana-sandbox::sandbox landlock_blocks_tcp_connect_when_network_is_disabled
error: test run failed
```

</details>

<details>
<summary>Nextest 复跑</summary>

```text
    Finished `test` profile [unoptimized] target(s) in 0.27s
────────────
 Nextest run ID cfb7ce2e-c176-4b36-ab47-04d1124741aa with nextest profile: default
    Starting 112 tests across 8 binaries
        PASS [   0.009s] (  1/112) kiana-sandbox bwrap::tests::read_only_mounts_root_and_isolates_network
        PASS [   0.010s] (  2/112) kiana-sandbox bwrap::tests::masks_host_credentials_except_explicit_workspace
        PASS [   0.010s] (  3/112) kiana-sandbox bwrap::tests::filesystem_root_write_keeps_private_dev_proc_and_tmp
        PASS [   0.012s] (  4/112) kiana-sandbox bwrap::tests::non_utf8_cwd_is_rejected
        PASS [   0.010s] (  5/112) kiana-sandbox bwrap::tests::read_only_with_tmp_cwd_keeps_private_tmp_and_a_visible_cwd
        PASS [   0.010s] (  6/112) kiana-sandbox bwrap::tests::workspace_write_binds_root_then_protects_subpaths
        PASS [   0.013s] (  7/112) kiana-sandbox bwrap::tests::read_only_with_network_skips_net_namespace
        PASS [   0.015s] (  8/112) kiana-sandbox bwrap::tests::workspace_write_protects_subpaths_that_do_not_exist_yet
        PASS [   0.010s] (  9/112) kiana-sandbox bwrap::tests::writable_policy_keeps_tmp_cwd_writable
        PASS [   0.010s] ( 10/112) kiana-sandbox execution_policy::tests::dangling_symlink_cannot_escape_a_writable_root
        PASS [   0.010s] ( 11/112) kiana-sandbox execution_policy::tests::every_shell_tool_name_resolves_to_the_same_policy
        PASS [   0.008s] ( 12/112) kiana-sandbox execution_policy::tests::execution_status_messages_are_safety_contracts
        PASS [   0.008s] ( 13/112) kiana-sandbox execution_policy::tests::file_write_requires_at_least_one_path
        PASS [   0.008s] ( 14/112) kiana-sandbox execution_policy::tests::invalid_configuration_denies_everything
        PASS [   0.008s] ( 15/112) kiana-sandbox execution_policy::tests::lexical_normalization_removes_dot_and_parent_components
        PASS [   0.008s] ( 16/112) kiana-sandbox execution_policy::tests::path_comparison_handles_case_sensitivity
        PASS [   0.009s] ( 17/112) kiana-sandbox execution_policy::tests::read_only_rejects_every_write
        PASS [   0.012s] ( 18/112) kiana-sandbox execution_policy::tests::only_backend_unavailable_may_be_retried_automatically
        PASS [   0.014s] ( 19/112) kiana-sandbox execution_policy::tests::reads_are_not_restricted_by_the_write_policy
        PASS [   0.008s] ( 20/112) kiana-sandbox execution_policy::tests::resolve_write_target_returns_the_resolved_path_and_checks_the_tool
        PASS [   0.008s] ( 21/112) kiana-sandbox execution_policy::tests::sandbox_errors_map_to_backend_unavailable
        PASS [   0.012s] ( 22/112) kiana-sandbox execution_policy::tests::shell_and_mcp_are_allowed_under_the_policy
        PASS [   0.009s] ( 23/112) kiana-sandbox execution_policy::tests::unknown_tools_and_mismatched_inputs_fail_closed
        PASS [   0.011s] ( 24/112) kiana-sandbox execution_policy::tests::symlink_loops_fail_closed
        PASS [   0.010s] ( 25/112) kiana-sandbox landlock::tests::abi_below_four_cannot_enforce_network_denial
        PASS [   0.012s] ( 26/112) kiana-sandbox landlock::tests::access_mask_is_abi_aware
        PASS [   0.010s] ( 27/112) kiana-sandbox landlock::tests::writable_roots_do_not_grant_device_creation_or_ioctl
        PASS [   0.008s] ( 28/112) kiana-sandbox landlock::tests::write_mask_blocks_device_node_creation
        PASS [   0.010s] ( 29/112) kiana-sandbox relay::tests::confirmed_exit_is_parsed
        PASS [   0.010s] ( 30/112) kiana-sandbox relay::tests::parse_status_matrix
        PASS [   0.010s] ( 31/112) kiana-sandbox relay::tests::signal_like_exit_codes_are_not_guessed_as_signals
        PASS [   0.012s] ( 32/112) kiana-sandbox relay::tests::missing_markers_mean_the_command_never_started
        PASS [   0.012s] ( 33/112) kiana-sandbox relay::tests::started_without_exit_is_unconfirmed
        PASS [   0.009s] ( 34/112) kiana-sandbox seatbelt::tests::alias_table_maps_tmp
        PASS [   0.009s] ( 35/112) kiana-sandbox seatbelt::tests::always_on_denies_present
        PASS [   0.010s] ( 36/112) kiana-sandbox relay::tests::unknown_lines_are_ignored
        PASS [   0.010s] ( 37/112) kiana-sandbox seatbelt::tests::dedups_identical_subpaths
        PASS [   0.008s] ( 38/112) kiana-sandbox seatbelt::tests::deny_rules_come_after_allows
        PASS [   0.011s] ( 39/112) kiana-sandbox seatbelt::tests::no_allow_default
        PASS [   0.012s] ( 40/112) kiana-sandbox seatbelt::tests::network_allow_lines_track_policy
        PASS [   0.009s] ( 41/112) kiana-sandbox seatbelt::tests::normalizes_paths_idempotently
        PASS [   0.011s] ( 42/112) kiana-sandbox seatbelt::tests::overlapping_write_rules_preserve_exclusions_and_ancestors
        PASS [   0.009s] ( 43/112) kiana-sandbox seatbelt::tests::profile_escaping_golden
        PASS [   0.009s] ( 44/112) kiana-sandbox seatbelt::tests::profile_is_deterministic
        PASS [   0.010s] ( 45/112) kiana-sandbox seatbelt::tests::profile_options_surface_is_closed
        PASS [   0.010s] ( 46/112) kiana-sandbox seatbelt::tests::profile_read_only_golden
        PASS [   0.008s] ( 47/112) kiana-sandbox seatbelt::tests::rejects_control_chars
        PASS [   0.010s] ( 48/112) kiana-sandbox seatbelt::tests::profile_workspace_write_golden
        PASS [   0.010s] ( 49/112) kiana-sandbox seatbelt::tests::seatbelt_args_are_not_shell_joined
        PASS [   0.009s] ( 50/112) kiana-sandbox seatbelt::tests::seatbelt_args_argv_shape_is_exact
        PASS [   0.009s] ( 51/112) kiana-sandbox seatbelt::tests::seatbelt_args_definition_args_are_single_tokens
        PASS [   0.009s] ( 52/112) kiana-sandbox seatbelt::tests::seatbelt_args_profile_is_not_written_to_disk
        PASS [   0.009s] ( 53/112) kiana-sandbox seatbelt::tests::seatbelt_probe_executable_bits
        PASS [   0.008s] ( 54/112) kiana-sandbox tests::auto_selection_degrades_with_structured_event
        PASS [   0.008s] ( 55/112) kiana-sandbox tests::auto_selection_prefers_bubblewrap_and_degrades_to_landlock
        PASS [   0.009s] ( 56/112) kiana-sandbox tests::auto_selection_without_any_backend_fails_closed_with_guidance
        PASS [   0.008s] ( 57/112) kiana-sandbox tests::backend_preference_parsing_is_case_insensitive_and_trimmed
        PASS [   0.009s] ( 58/112) kiana-sandbox tests::degradation_message_explains_the_protection_gap
        PASS [   0.009s] ( 59/112) kiana-sandbox tests::danger_full_access_needs_no_backend
        PASS [   0.010s] ( 60/112) kiana-sandbox tests::degradation_message_without_subpaths_describes_weaker_isolation
        PASS [   0.009s] ( 61/112) kiana-sandbox tests::explicit_backends_never_switch_silently
        PASS [   0.008s] ( 62/112) kiana-sandbox tests::explicit_bubblewrap_failure_does_not_degrade
        PASS [   0.009s] ( 63/112) kiana-sandbox tests::explicit_none_disables_a_sandboxed_policy
        PASS [   0.010s] ( 64/112) kiana-sandbox tests::fail_closed_manager_never_spawns_unsandboxed
        PASS [   0.008s] ( 65/112) kiana-sandbox tests::no_backend_guidance_is_actionable
        PASS [   0.009s] ( 66/112) kiana-sandbox tests::policy_accessors_round_trip
        PASS [   0.008s] ( 67/112) kiana-sandbox::env_policy env_policy_extra_allow_excludes_sensitive_names
        PASS [   0.007s] ( 68/112) kiana-sandbox::env_policy env_policy_filters_inherited_environment_and_applies_overrides
        PASS [   0.009s] ( 69/112) kiana-sandbox::execution_policy parent_traversal_cannot_escape_a_writable_root
        PASS [   0.011s] ( 70/112) kiana-sandbox::execution_policy protected_git_and_kiana_paths_are_denied_under_every_root
        PASS [   0.033s] ( 71/112) kiana-sandbox tests::linux_backend_support_for_subtractive_read_only_subpaths
        PASS [   0.009s] ( 72/112) kiana-sandbox::execution_policy read_only_and_danger_full_access_have_opposite_write_decisions
        PASS [   0.017s] ( 73/112) kiana-sandbox::execution_policy relay_reports_a_confirmed_exit_code
        PASS [   0.047s] ( 74/112) kiana-sandbox::execution_policy bubblewrap_backend_is_available_or_explicitly_skipped
        PASS [   0.014s] ( 75/112) kiana-sandbox::execution_policy shell_resolution_uses_the_same_policy_without_path_checks
        PASS [   0.010s] ( 76/112) kiana-sandbox::execution_policy symlinks_are_resolved_before_the_write_decision
        PASS [   0.009s] ( 77/112) kiana-sandbox::execution_policy unavailable_backend_fails_closed_without_running_the_command
        PASS [   0.018s] ( 78/112) kiana-sandbox::execution_policy two_symlinks_resolve_before_parent_of_new_file
        PASS [   0.010s] ( 79/112) kiana-sandbox::execution_policy workspace_write_allows_every_root_and_rejects_outside_paths
        PASS [   0.010s] ( 80/112) kiana-sandbox::platform_support auto_falls_back_to_landlock_with_degradation
        PASS [   0.010s] ( 81/112) kiana-sandbox::platform_support auto_prefers_bubblewrap
        PASS [   0.034s] ( 82/112) kiana-sandbox::execution_policy unavailable_bubblewrap_is_backend_unavailable_or_explicitly_skipped
        PASS [   0.008s] ( 83/112) kiana-sandbox::platform_support explicit_landlock_never_falls_back
        PASS [   0.008s] ( 84/112) kiana-sandbox::platform_support explicit_bubblewrap_never_falls_back
        PASS [   0.008s] ( 85/112) kiana-sandbox::platform_support explicit_none_disables
        PASS [   0.008s] ( 86/112) kiana-sandbox::platform_support macos_rejects_bubblewrap_and_landlock
        PASS [   0.009s] ( 87/112) kiana-sandbox::platform_support seatbelt_and_bwrap_enforce_read_only_subpaths
        PASS [   0.009s] ( 88/112) kiana-sandbox::platform_support seatbelt_only_on_macos
        PASS [   0.012s] ( 89/112) kiana-sandbox::platform_support windows_guidance_mentions_wsl2
        PASS [   0.128s] ( 90/112) kiana-sandbox::execution_policy relay_killed_after_start_is_unconfirmed_and_the_command_is_not_retried
        PASS [   0.031s] ( 91/112) kiana-sandbox::sandbox auto_detection_picks_a_backend_when_available
        PASS [   0.011s] ( 92/112) kiana-sandbox::sandbox danger_full_access_is_a_passthrough
        PASS [   0.015s] ( 93/112) kiana-sandbox::sandbox landlock_allows_workspace_writes_and_blocks_outside_writes
        PASS [   0.047s] ( 94/112) kiana-sandbox::sandbox bubblewrap_allows_workspace_writes_and_blocks_outside_writes
        FAIL [   0.008s] ( 95/112) kiana-sandbox::sandbox landlock_blocks_tcp_connect_when_network_is_disabled
  stdout ───

    running 1 test
    test landlock_blocks_tcp_connect_when_network_is_disabled ... FAILED

    failures:

    failures:
        landlock_blocks_tcp_connect_when_network_is_disabled

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 7 filtered out; finished in 0.00s

  stderr ───

    thread 'landlock_blocks_tcp_connect_when_network_is_disabled' (341) panicked at crates/kiana-sandbox/tests/sandbox.rs:189:63:
    bind listener: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.044s] ( 96/112) kiana-sandbox::sandbox bubblewrap_read_only_blocks_workspace_writes_but_allows_private_tmp
        PASS [   0.014s] ( 97/112) kiana-sandbox::sandbox landlock_relay_child_has_no_status_writer
        PASS [   0.008s] ( 98/112) kiana-sandbox::seatbelt_fake_exec args_are_not_shell_joined
        PASS [   0.008s] ( 99/112) kiana-sandbox::seatbelt_fake_exec argv_shape_is_exact
        PASS [   0.008s] (100/112) kiana-sandbox::seatbelt_fake_exec definition_args_are_single_tokens
        PASS [   0.016s] (101/112) kiana-sandbox::seatbelt_fake_exec fake_seatbelt_receives_wrapped_argv_on_linux
        PASS [   0.035s] (102/112) kiana-sandbox::sandbox spawn_uses_the_per_call_cwd_for_chdir
        PASS [   0.021s] (103/112) kiana-sandbox::seatbelt_fake_exec exit_code_is_confirmed
        PASS [   0.008s] (104/112) kiana-sandbox::seatbelt_fake_exec probe_executable_bits
        PASS [   0.011s] (105/112) kiana-sandbox::seatbelt_fake_exec missing_executable_is_unavailable
        PASS [   0.225s] (106/112) kiana-sandbox::execution_policy relay_forwards_termination_to_the_command_and_confirms_the_exit
        PASS [   0.012s] (107/112) kiana-sandbox::seatbelt_fake_exec profile_is_not_written_to_disk
        PASS [   0.010s] (108/112) kiana-sandbox::traceparent no_trace_variables_when_not_requested
        PASS [   0.027s] (109/112) kiana-sandbox::seatbelt_fake_exec killed_relay_is_unconfirmed
        PASS [   0.010s] (110/112) kiana-sandbox::traceparent traceparent_is_injected_after_env_clear
        PASS [   0.015s] (111/112) kiana-sandbox::traceparent relayed_spawn_also_receives_traceparent
        PASS [   0.027s] (112/112) kiana-sandbox::seatbelt_fake_exec sigkilled_relay_is_unconfirmed
────────────
     Summary [   0.435s] 112 tests run: 111 passed, 1 failed, 0 skipped
        FAIL [   0.008s] ( 95/112) kiana-sandbox::sandbox landlock_blocks_tcp_connect_when_network_is_disabled
error: test run failed
```

</details>

<details>
<summary>独立 TCP 绑定探测</summary>

```text
Local TCP fixture probe failed: PermissionError(1, 'Operation not permitted')
```

</details>

<details>
<summary>架构检查首次执行</summary>

```text
[PASS] ratchet (scanned_files=1721, baseline_entries=518, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1721)
Architecture checks: PASS (2/2)
```

</details>

<details>
<summary>架构检查第二次执行</summary>

```text
[FAIL] ratchet (scanned_files=1721, baseline_entries=518, data_table_exempt_files=0, data_table_prod_lines=0)
  crates/kiana-tui/src/terminal.rs: prod_lines 2074 exceeds limit 2072
[PASS] serde (scanned_files=1721)
Architecture checks: FAIL (1/2)
```

</details>

<details>
<summary>架构检查第三次执行</summary>

```text
[FAIL] ratchet (scanned_files=1722, baseline_entries=518, data_table_exempt_files=0, data_table_prod_lines=0)
  crates/kiana-env/src/pty/mod.rs: prod_lines 509 exceeds limit 508
  crates/kiana-env/src/watch/mod.rs: inline_test_lines 522 exceeds limit 521
  crates/kiana-env/src/watch/native.rs: prod_lines 216 exceeds limit 214
  crates/kiana-tui/src/terminal.rs: prod_lines 2074 exceeds limit 2072
[PASS] serde (scanned_files=1722)
Architecture checks: FAIL (1/2)
```

</details>
