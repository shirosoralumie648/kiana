# W9-S4 验收报告

2026-12-02。`kiana-env` 的六处 Rustdoc lint 已修复，Windows 平台层已完成结构拆分。六条指定验收命令均已执行，其中五条通过。Nextest 共运行 104 项，102 项通过，2 项在当前沙箱失败。用拆分前的平台源码和同一组 Cargo 依赖产物重新编译后，两项测试均复现了相同错误。

## 修改与核对

- `pty/mod.rs`、`watch/native.rs`、`watch/scan.rs` 和 `watch/mod.rs` 的六处 `clippy::doc_lazy_continuation` 已通过分段、调整说明位置或补齐列表缩进修复。四个文件的原文字句与行数均保留，严格 Clippy 退出码为 `0`，输出无警告。
- 原 `sys/windows.rs` 的 840 行以磁盘工作副本为基线，拆为下表所列子模块。逐项核对了原有的 34 个生产条目、27 个公开导出及其签名和 9 条 `SAFETY` 注释。`child_environment` 用 `pub(super)` 供同一 Windows 平台模块的子模块调用，参数、返回类型和函数体保持一致。
- 保留了 `kill_tree` 中既有未提交的 `pid <= 1` 防护，以及 Job Object、管道取消、进程树清理、Win32 文件句柄所有权和路径身份查询。磁盘基线中的 Windows PTY 走非 Unix 分支并返回 `ENOTSUP`，ConPTY 未在该基线中实现。Unix 的生产代码含进程组逻辑，与磁盘基线逐字节相同。
- Windows 的原有参数转义测试移到 `sys/windows/tests.rs`。为落实全 crate 的物理行数上限，也把 `sys/unix.rs` 原有的 9 项内联测试完整迁到 `sys/unix/tests.rs`。Unix 生产文件由 660 行减至 465 行，测试迁移仅涉及缩进和格式化换行。
- `crates/kiana-env/src/` 共 41 个 Rust 文件，最大的生产文件是 `watch/mod.rs`，有 574 行。新 Windows 生产文件最多 296 行，最长生产函数为 47 行。120 行按新生产模块检查。既有 `pty/mod.rs`、`dispatch.rs` 和 `watch/native.rs` 分别有 191、167、130 行的函数，由现有 ratchet 基线覆盖。
- 根目录 `Cargo.toml`、`Cargo.lock` 和 `crates/kiana-env/Cargo.toml` 的前后 SHA-256 一致。本切片未增加依赖、未引入 `serde_json::to_string`，也未执行 Git 写命令。

| Windows 文件 | 职责 | 物理行数 | 最长生产函数行数 |
| --- | --- | ---: | ---: |
| `mod.rs` | 模块声明与原有平台接口重导出 | 51 | 0 |
| `command.rs` | 可执行文件与 Shell 查找、参数转义 | 203 | 47 |
| `environment.rs` | 环境变量、临时目录、主目录与各盘工作目录 | 115 | 37 |
| `errors.rs` | Win32 错误码映射 | 36 | 28 |
| `filesystem.rs` | 文件读写、路径处理和句柄身份查询 | 296 | 38 |
| `process.rs` | 子进程配置、Job Object、管道读取与取消、退出状态 | 149 | 24 |
| `tests.rs` | 原有 Windows 参数转义测试 | 20 | — |

## 指定验收

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 指定命令 | 退出码 | 实测结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-env -- --check` | 0 | 无输出 |
| `cargo check -p kiana-env --all-targets` | 0 | Linux 全目标通过，无警告 |
| `cargo check -p kiana-env --target x86_64-pc-windows-msvc` | 0 | Windows 交叉检查通过，无警告 |
| `cargo clippy -p kiana-env --bins --no-deps -- -D warnings` | 0 | 通过，无警告 |
| `cargo nextest run -p kiana-env --bin kiana-env --test-threads 4` | 100 | 104 项运行，102 项通过，2 项失败，0 项跳过 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | ratchet 与 serde 均通过，扫描 1757 个文件 |

补充运行 `cargo check -p kiana-env --all-targets --target x86_64-pc-windows-msvc`，退出码为 `0`，无警告，覆盖了迁移后的 Windows 测试代码编译。Windows 验收在 Linux 上进行，未运行 Windows 测试二进制。

## Nextest 失败复核

- `list::tests::skips_what_git_ignores_only_in_work_trees` 在第一条断言失败，期望的 `f out/x.js` 未出现。测试临时目录的父目录 `/tmp` 有一个沙箱提供的只读 `.git` 挂载点。`ignore` 依赖检查到祖先的 `.git` 即启用 Git 工作树忽略规则，因此用来模拟普通目录的测试夹具已处在其识别的工作树下。
- `sys::unix::tests::read_pipe_stops_at_the_end_of_the_pipe` 在向 `UnixStream::pair()` 写入 `hello` 时得到 `EPERM`，尚未调用被测的 `read_pipe`。独立的 `AF_UNIX` socketpair 发送探针也得到 `errno=1 Operation not permitted`。
- 在临时目录中用拆分前的磁盘平台源码和本次 Nextest 对应的依赖产物执行 `rustc --test`。两项测试分别以 `101` 退出，并复现相同断言及 `EPERM`。测试断言和生产实现保留原意。

## 验收原始输出

```text
$ cargo fmt -p kiana-env -- --check
exit 0
```

```text
$ cargo check -p kiana-env --all-targets
    Blocking waiting for file lock on build directory
    Checking kiana-env v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 9.11s
exit 0
```

```text
$ cargo check -p kiana-env --target x86_64-pc-windows-msvc
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.31s
exit 0
```

```text
$ cargo clippy -p kiana-env --bins --no-deps -- -D warnings
   Compiling kiana-env v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.32s
exit 0
```

<details>
<summary>Nextest 完整输出</summary>

```text
$ cargo nextest run -p kiana-env --bin kiana-env --test-threads 4
   Compiling kiana-env v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env)
    Finished `test` profile [unoptimized] target(s) in 3.69s
────────────
 Nextest run ID 386a039b-0229-43d9-aa94-edf7d84ce6b2 with nextest profile: default
    Starting 104 tests across 1 binary
        PASS [   0.009s] (  1/104) kiana-env::bin/kiana-env decode::tests::keeps_a_feff_that_does_not_start_the_stream
        PASS [   0.012s] (  2/104) kiana-env::bin/kiana-env decode::tests::drops_only_a_leading_mark_and_never_sniffs_utf16
        PASS [   0.013s] (  3/104) kiana-env::bin/kiana-env errors::tests::a_two_path_error_names_both_paths
        PASS [   0.015s] (  4/104) kiana-env::bin/kiana-env decode::tests::replaces_an_incomplete_sequence_once
        PASS [   0.009s] (  5/104) kiana-env::bin/kiana-env errors::tests::describes_every_libuv_code_verbatim
        PASS [   0.013s] (  6/104) kiana-env::bin/kiana-env errors::tests::extra_fields_merge_into_the_object_only
        PASS [   0.013s] (  7/104) kiana-env::bin/kiana-env errors::tests::json_has_code_and_message_and_details
        PASS [   0.013s] (  8/104) kiana-env::bin/kiana-env errors::tests::unknown_codes_lowercase_the_os_text_without_the_error_number
        PASS [   0.010s] (  9/104) kiana-env::bin/kiana-env exec::exec_tests::a_bad_argv_element_drops_the_whole_argv
        PASS [   0.010s] ( 10/104) kiana-env::bin/kiana-env exec::exec_tests::a_fractional_timeout_is_seconds_in_floating_point
        PASS [   0.014s] ( 11/104) kiana-env::bin/kiana-env exec::exec_tests::a_spill_below_both_thresholds_keeps_a_prefix_only
        PASS [   0.014s] ( 12/104) kiana-env::bin/kiana-env exec::exec_tests::a_spill_needs_both_thresholds
        PASS [   0.016s] ( 13/104) kiana-env::bin/kiana-env exec::exec_tests::a_spill_in_a_missing_tmpdir_records_the_failure
        PASS [   0.015s] ( 14/104) kiana-env::bin/kiana-env exec::exec_tests::a_spill_starts_once_a_threshold_is_crossed_and_writes_everything_after
        PASS [   0.012s] ( 15/104) kiana-env::bin/kiana-env exec::exec_tests::cancel_sets_the_flag_and_forwards_the_message
        PASS [   0.009s] ( 16/104) kiana-env::bin/kiana-env exec::exec_tests::output_frames_carry_the_stream_and_optional_skipped_counts
        PASS [   0.012s] ( 17/104) kiana-env::bin/kiana-env exec::exec_tests::invalid_timeouts_are_einval_instead_of_panicking
        PASS [   0.009s] ( 18/104) kiana-env::bin/kiana-env exec::exec_tests::uuids_are_version_four_and_lowercase_hex
        PASS [   0.012s] ( 19/104) kiana-env::bin/kiana-env exec::exec_tests::requests_take_the_documented_defaults
        PASS [   0.009s] ( 20/104) kiana-env::bin/kiana-env frame::tests::a_json_length_past_the_frame_is_an_error
        PASS [   0.010s] ( 21/104) kiana-env::bin/kiana-env frame::tests::a_partial_header_is_a_clean_end
        PASS [   0.008s] ( 22/104) kiana-env::bin/kiana-env frame::tests::frame_constants_match_the_protocol_document
        PASS [   0.014s] ( 23/104) kiana-env::bin/kiana-env frame::tests::a_short_body_is_an_error_not_an_end
        PASS [   0.010s] ( 24/104) kiana-env::bin/kiana-env frame::tests::round_trips_json_and_payload
        PASS [   0.011s] ( 25/104) kiana-env::bin/kiana-env frame::tests::out_of_range_lengths_are_errors
        PASS [   0.010s] ( 26/104) kiana-env::bin/kiana-env frame::tests::unparseable_json_becomes_null_and_zero_length_is_an_empty_object
        PASS [   0.009s] ( 27/104) kiana-env::bin/kiana-env fs::tests::dir_entry_carries_raw_bytes_of_a_name_that_is_not_utf8
        PASS [   0.010s] ( 28/104) kiana-env::bin/kiana-env frame::tests::write_frame_flushes_and_encodes_big_endian_headers
        PASS [   0.010s] ( 29/104) kiana-env::bin/kiana-env fs::tests::dir_entry_reports_lstat_failures_and_raw_names
        PASS [   0.010s] ( 30/104) kiana-env::bin/kiana-env fs::tests::info_names_the_file_and_a_root_has_no_name
        PASS [   0.010s] ( 31/104) kiana-env::bin/kiana-env fs::tests::lstat_and_realpath_name_their_syscalls
        PASS [   0.012s] ( 32/104) kiana-env::bin/kiana-env fs::tests::mkdir_recursive_accepts_directories_and_refuses_files
        PASS [   0.009s] ( 33/104) kiana-env::bin/kiana-env fs::tests::mkdir_recursive_returns_the_original_error_at_the_root
        PASS [   0.015s] ( 34/104) kiana-env::bin/kiana-env fs::tests::mkdtemp_appends_the_template_to_the_reported_path
        PASS [   0.010s] ( 35/104) kiana-env::bin/kiana-env fs::tests::open_reader_refuses_a_final_symbolic_link_with_no_follow
        PASS [   0.013s] ( 36/104) kiana-env::bin/kiana-env fs::tests::open_reader_rejects_directories_and_irregular_files
        PASS [   0.013s] ( 37/104) kiana-env::bin/kiana-env fs::tests::pread_stops_at_the_end_and_read_makes_one_call
        PASS [   0.012s] ( 38/104) kiana-env::bin/kiana-env fs::tests::rename_names_both_paths
        PASS [   0.010s] ( 39/104) kiana-env::bin/kiana-env fs::tests::rm_follows_node
        PASS [   0.012s] ( 40/104) kiana-env::bin/kiana-env fs::tests::truncate_errors_name_ftruncate
        PASS [   0.011s] ( 41/104) kiana-env::bin/kiana-env fs::tests::write_creates_parents_and_reports_the_failing_syscall
        PASS [   0.015s] ( 42/104) kiana-env::bin/kiana-env list::tests::fails_on_missing_roots_files_and_aborts
        PASS [   0.014s] ( 43/104) kiana-env::bin/kiana-env list::tests::lists_files_and_directories_depth_first_in_name_order
        PASS [   0.108s] ( 44/104) kiana-env::bin/kiana-env frame::tests::a_frame_too_large_to_write_is_refused_but_the_limit_is_inclusive
        PASS [   0.035s] ( 45/104) kiana-env::bin/kiana-env fs::tests::truncate_and_fsync_never_create_a_file
        PASS [   0.017s] ( 46/104) kiana-env::bin/kiana-env list::tests::lists_symbolic_links_without_following_them
        PASS [   0.015s] ( 47/104) kiana-env::bin/kiana-env list::tests::stops_at_bounds_with_truncated
        FAIL [   0.018s] ( 48/104) kiana-env::bin/kiana-env list::tests::skips_what_git_ignores_only_in_work_trees
  stdout ───

    running 1 test
    test list::tests::skips_what_git_ignores_only_in_work_trees ... FAILED

    failures:

    failures:
        list::tests::skips_what_git_ignores_only_in_work_trees

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 103 filtered out; finished in 0.01s

  stderr ───

    thread 'list::tests::skips_what_git_ignores_only_in_work_trees' (629) panicked at crates/kiana-env/src/list.rs:386:9:
    assertion failed: entries.contains(&"f out/x.js".to_string())
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.015s] ( 49/104) kiana-env::bin/kiana-env main_tests::a_cancelled_control_stops_the_scan
        PASS [   0.009s] ( 50/104) kiana-env::bin/kiana-env main_tests::events_carry_the_request_id_and_scan_lines_rejects_empty_ranges
        PASS [   0.012s] ( 51/104) kiana-env::bin/kiana-env main_tests::handles_start_at_one_and_file_handles_report_a_kind_mismatch
        PASS [   0.009s] ( 52/104) kiana-env::bin/kiana-env main_tests::poisoned_request_registry_recovers_and_bounds_in_flight_requests
        PASS [   0.015s] ( 53/104) kiana-env::bin/kiana-env main_tests::heartbeat_clock_is_monotonic
        PASS [   0.011s] ( 54/104) kiana-env::bin/kiana-env main_tests::request_helpers_report_the_field_names
        PASS [   0.009s] ( 55/104) kiana-env::bin/kiana-env main_tests::serving_constants_match_the_documented_values
        PASS [   0.013s] ( 56/104) kiana-env::bin/kiana-env main_tests::the_version_comes_from_the_build_script
        PASS [   0.023s] ( 57/104) kiana-env::bin/kiana-env output::tests::run_drains_control_and_bulk_in_order_and_decrements_unsent
        PASS [   0.060s] ( 58/104) kiana-env::bin/kiana-env output::tests::close_wakes_a_waiting_writer
        PASS [   0.009s] ( 59/104) kiana-env::bin/kiana-env output::tests::wait_for_room_stops_when_the_flag_is_set
        PASS [   0.069s] ( 60/104) kiana-env::bin/kiana-env output::tests::control_frames_go_before_queued_bulk_output
        PASS [   0.009s] ( 61/104) kiana-env::bin/kiana-env pty::tests::a_registered_terminal_is_found_and_a_write_reaches_its_channel
        PASS [   0.009s] ( 62/104) kiana-env::bin/kiana-env pty::tests::a_request_defaults_to_the_users_shell_and_inherited_environment
        PASS [   0.009s] ( 63/104) kiana-env::bin/kiana-env pty::tests::a_request_needs_a_working_directory
        PASS [   0.008s] ( 64/104) kiana-env::bin/kiana-env pty::tests::a_request_takes_argv_and_keeps_non_string_environment_values
        PASS [   0.008s] ( 65/104) kiana-env::bin/kiana-env pty::tests::argv_must_be_a_non_empty_array_of_strings
        PASS [   0.007s] ( 66/104) kiana-env::bin/kiana-env pty::tests::console_operations_reject_missing_and_unknown_targets
        PASS [   0.009s] ( 67/104) kiana-env::bin/kiana-env pty::tests::sizes_are_checked_against_the_terminal_bounds
        PASS [   0.009s] ( 68/104) kiana-env::bin/kiana-env pty::tests::resize_reports_ioctl_on_pty_and_foreground_reports_tcgetpgrp
        PASS [   0.009s] ( 69/104) kiana-env::bin/kiana-env pty::tests::the_target_is_truncated_to_the_wide_of_a_terminal_id
        PASS [   0.009s] ( 70/104) kiana-env::bin/kiana-env pty::tests::the_terminal_constants_match_the_spec
        PASS [   0.009s] ( 71/104) kiana-env::bin/kiana-env pty::tests::writing_to_a_terminal_whose_program_ended_reports_ebadf
        PASS [   0.009s] ( 72/104) kiana-env::bin/kiana-env scan::tests::locates_and_measures_lines_like_whole_file_decoding
        PASS [   0.009s] ( 73/104) kiana-env::bin/kiana-env sys::tests::cwd_is_the_process_directory_not_a_dot
        PASS [   0.010s] ( 74/104) kiana-env::bin/kiana-env sys::tests::a_synthetic_code_names_its_error
        PASS [   0.007s] ( 75/104) kiana-env::bin/kiana-env sys::tests::random_bytes_are_sixteen_and_differ_between_calls
        PASS [   0.009s] ( 76/104) kiana-env::bin/kiana-env sys::tests::path_exists_follows_links
        PASS [   0.148s] ( 77/104) kiana-env::bin/kiana-env main_tests::the_handle_limit_is_4096_with_libuv_wording
        PASS [   0.008s] ( 78/104) kiana-env::bin/kiana-env sys::unix::tests::exit_code_is_the_code_or_128_plus_the_signal
        PASS [   0.010s] ( 79/104) kiana-env::bin/kiana-env sys::unix::tests::mkdtemp_creates_a_directory_with_six_random_characters
        PASS [   0.011s] ( 80/104) kiana-env::bin/kiana-env sys::unix::tests::names_every_libuv_error_and_unknown_otherwise
        PASS [   0.009s] ( 81/104) kiana-env::bin/kiana-env sys::unix::tests::open_modes_follow_node
        FAIL [   0.008s] ( 82/104) kiana-env::bin/kiana-env sys::unix::tests::read_pipe_stops_at_the_end_of_the_pipe
  stdout ───

    running 1 test
    test sys::unix::tests::read_pipe_stops_at_the_end_of_the_pipe ... FAILED

    failures:

    failures:
        sys::unix::tests::read_pipe_stops_at_the_end_of_the_pipe

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 103 filtered out; finished in 0.00s

  stderr ───

    thread 'sys::unix::tests::read_pipe_stops_at_the_end_of_the_pipe' (705) panicked at crates/kiana-env/src/sys/unix/tests.rs:167:32:
    called `Result::unwrap()` on an `Err` value: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.010s] ( 83/104) kiana-env::bin/kiana-env sys::unix::tests::reader_errors_become_symlink_for_a_final_link
        PASS [   0.008s] ( 84/104) kiana-env::bin/kiana-env sys::unix::tests::resolve_program_and_raw_name_leave_them_to_execvp
        PASS [   0.009s] ( 85/104) kiana-env::bin/kiana-env sys::unix::tests::shell_config_prefers_an_existing_path_then_bash_then_sh
        PASS [   0.008s] ( 86/104) kiana-env::bin/kiana-env sys::unix::tests::tmpdir_falls_back_through_the_environment_and_drops_one_trailing_slash
        PASS [   0.008s] ( 87/104) kiana-env::bin/kiana-env watch::tests::a_watcher_with_only_pure_fields_can_be_built
        PASS [   0.008s] ( 88/104) kiana-env::bin/kiana-env watch::tests::ancestors_are_nearest_first_and_exclude_the_path_itself
        PASS [   0.008s] ( 89/104) kiana-env::bin/kiana-env watch::tests::entries_zero_the_timestamp_of_a_directory
        PASS [   0.008s] ( 90/104) kiana-env::bin/kiana-env watch::tests::exclusions_cover_hidden_names_and_the_named_set
        PASS [   0.009s] ( 91/104) kiana-env::bin/kiana-env watch::tests::modes_are_named_as_the_protocol_says
        PASS [   0.008s] ( 92/104) kiana-env::bin/kiana-env watch::tests::parse_targets_defaults_and_rejects
        PASS [   0.008s] ( 93/104) kiana-env::bin/kiana-env watch::tests::separators_and_containment_follow_the_platform
        PASS [   0.013s] ( 94/104) kiana-env::bin/kiana-env watch::tests::scan_errors_map_to_the_documented_failures
        PASS [   0.010s] ( 95/104) kiana-env::bin/kiana-env watch::tests::sorting_is_by_utf16_code_units
        PASS [   0.011s] ( 96/104) kiana-env::bin/kiana-env window::parsing_tests::a_window_needs_all_four_fields_and_keeps_fractions
        PASS [   0.012s] ( 97/104) kiana-env::bin/kiana-env window::parsing_tests::fractional_milliseconds_clamp_negative_intervals_and_a_slow_rate
        PASS [   0.014s] ( 98/104) kiana-env::bin/kiana-env window::pending_tests::a_skip_collapses_the_segments_into_one_event_with_counts
        PASS [   0.012s] ( 99/104) kiana-env::bin/kiana-env window::pending_tests::an_empty_push_is_ignored_and_segments_merge_per_stream
        PASS [   0.014s] (100/104) kiana-env::bin/kiana-env window::pending_tests::take_resets_the_counters_and_paces_the_next_send
        PASS [   0.011s] (101/104) kiana-env::bin/kiana-env window::pending_tests::trimming_never_splits_a_character
        PASS [   0.013s] (102/104) kiana-env::bin/kiana-env window::tests::counts_everything_and_keeps_more_than_the_window_after_a_skip
        PASS [   0.010s] (103/104) kiana-env::bin/kiana-env window::tests::delivers_streams_apart_without_skips
        PASS [   0.216s] (104/104) kiana-env::bin/kiana-env output::tests::wait_for_room_returns_once_the_bulk_bytes_are_written
────────────
     Summary [   0.451s] 104 tests run: 102 passed, 2 failed, 0 skipped
        FAIL [   0.018s] ( 48/104) kiana-env::bin/kiana-env list::tests::skips_what_git_ignores_only_in_work_trees
        FAIL [   0.008s] ( 82/104) kiana-env::bin/kiana-env sys::unix::tests::read_pipe_stops_at_the_end_of_the_pipe
error: test run failed
exit 100
```

</details>

```text
$ python3 scripts/check_architecture.py --check-ratchet --check-serde
[PASS] ratchet (scanned_files=1757, baseline_entries=518, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1757)
Architecture checks: PASS (2/2)
exit 0
```

```text
$ cargo check -p kiana-env --all-targets --target x86_64-pc-windows-msvc
    Blocking waiting for file lock on build directory
    Checking kiana-env v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 40.45s
exit 0
```

<details>
<summary>拆分前测试复核输出</summary>

```text
rustc --test (pre-split platform sources, matching Cargo dependency artifacts): exit 0
$ pre-split-tests --exact list::tests::skips_what_git_ignores_only_in_work_trees

running 1 test
test list::tests::skips_what_git_ignores_only_in_work_trees ... FAILED

failures:

---- list::tests::skips_what_git_ignores_only_in_work_trees stdout ----

thread 'list::tests::skips_what_git_ignores_only_in_work_trees' (53) panicked at /tmp/kiana-w9-s4.AYuMVlQp/pre-split-src/list.rs:386:9:
assertion failed: entries.contains(&"f out/x.js".to_string())
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace


failures:
    list::tests::skips_what_git_ignores_only_in_work_trees

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 103 filtered out; finished in 0.01s

exit 101
$ pre-split-tests --exact sys::unix::tests::read_pipe_stops_at_the_end_of_the_pipe

running 1 test
test sys::unix::tests::read_pipe_stops_at_the_end_of_the_pipe ... FAILED

failures:

---- sys::unix::tests::read_pipe_stops_at_the_end_of_the_pipe stdout ----

thread 'sys::unix::tests::read_pipe_stops_at_the_end_of_the_pipe' (55) panicked at /tmp/kiana-w9-s4.AYuMVlQp/pre-split-src/sys/unix.rs:634:36:
called `Result::unwrap()` on an `Err` value: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace


failures:
    sys::unix::tests::read_pipe_stops_at_the_end_of_the_pipe

test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 103 filtered out; finished in 0.00s

exit 101
```

</details>
