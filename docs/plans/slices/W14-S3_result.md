# W14-S3 实施与验收结果

**`kiana-env` 的 Linux 全量测试 211 项通过，Windows MSVC 交叉检查零警告。** 已执行任务要求的六条验收命令。全仓架构检查、单独 crate 扫描和原始输出见下文。

实施前完整阅读了任务文件、`reports/crate-gap-audit/kiana-env.md` 和 `reports/crate-gap-audit/01-frontier-papers-and-new-repos.md`，其中持久化 Bash 设计依据为后者第 4 节。本次写入范围为 `crates/kiana-env` 与本报告。根 `Cargo.toml` 和 `Cargo.lock` 的验收 SHA-256 与实施前一致。没有执行 Git 写操作。

## 实施结果

| 任务 | 实现与验证 |
| --- | --- |
| `ENV-001` 帧预算与请求槽位 | `exec` 输出按 UTF-8 字符边界切分到 `MAX_PAYLOAD`，同批的 `skipped` 只附在首帧。stdout 在入队前校验实际帧大小，超限事件告警并丢弃，超限终局回复改为同一请求的 `E2BIG`。写端将帧校验的 `InvalidData` 与底层输出 I/O 失败分别处理。`watch` 超过 1 MiB 的变化批次发送 `overflow`，`readdir` 每页最多 50,000 项和 1 MiB JSON，并保留跨页条目。`pread` 检查偏移范围。窗口使用 `Duration::try_from_secs_f64`，完整窗口的非法数值返回 `EINVAL`，历史的不完整窗口继续使用非窗口模式。监视轮询间隔限于 10 毫秒至 24 小时。请求登记由 RAII 释放，处理器 panic 转为结构化错误。 |
| `ENV-002` Unix 生命周期 | 守护进程在启动线程前屏蔽 `SIGTERM`、`SIGHUP` 和 `SIGINT`，由 `sigwait` 线程关闭进程准入、杀掉已登记的进程组并有界收尾。Linux 子进程在 `pre_exec` 设置 `PR_SET_PDEATHSIG` 并复检父 PID。`waitid(WEXITED \| WNOWAIT)` 观察退出，回收与发送信号共享同一把锁，直到回收前都保留 PID。Linux/Android 使用原子 close-on-exec PTY 打开，其他 Unix 在共享锁内设置 `FD_CLOEXEC`，描述符由 RAII 管理。`exec` 与 PTY 在退出后最多排空一秒，stdin 命令写入和输出读取可以并行推进。测试覆盖三个终止信号、父进程异常退出、PID 保留、PTY 描述符标志和孙进程持续输出。 |
| `ENV-003` Windows Job 与 PTY | `exec` 将挂起子进程加入独立 Job 后恢复运行。ConPTY 在创建进程时绑定独立 Job。Job 禁用 breakaway，取消、超时和断线通过 Job 句柄终止进程树。新增 Windows 专用测试覆盖 Job 隔离、关闭回收、双终端取消隔离、终端调整和退出码 259。 |
| `ENV-005` 背压 | `exec` 和 PTY 的数据通道改用 `sync_channel`。单个终端最多排队 4,096 条输入，连接共享 32 MiB 在途 PTY 输入预算，饱和时 `ptyWrite` 返回 `EAGAIN`。stdout 按序列化字节计量，写完才释放在途预算。溢写单次上限为 256 MiB，失败时清理部分日志。PTY 原有的 4,000 次输入顺序测试和新增饱和测试均通过。 |
| `ENV-007` CLI token | 握手前验证 `--token` 为非空 ASCII 十六进制字符串。CLI 测试覆盖空串、空白、换行、控制字符、非十六进制字符和 Unix 非 UTF-8 参数。 |
| `SWE-ReX` 持久化 `BashSession` | `kiana_env::bash_session` 公开 `BashConfig`、`BashTransport` 和 `BashSession`。每个会话用独立的 `PS1` 和 `PS2` 标记，`PS1` 携带退出码及命令序号。执行前运行 `bash -n`，语法失败返回 `BashSyntaxError`。中断先重试 Ctrl-C，再以 Ctrl-Z 停止前台作业并强制终止它。通常使用 `kill -9 %1`，已有后台作业占用 `%1` 时使用刚停止的当前作业。5 项单测和 4 项真实守护进程 PTY 集成测试均通过，覆盖状态保留、多行命令、交互、语法错误与中断后复用。 |

同步更新了 crate 的协议说明、运行语义和文档快照。首轮全量测试中的文档快照差异已同步。Unix 管道测试现在使用实际匿名管道，列表测试按临时目录继承的工作树标记校验预期。这两个测试夹具修复后，下一轮全量测试通过。

## 验收命令与环境

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 验收命令 | 退出码 | 结果 |
| --- | --- | --- |
| `cargo fmt -p kiana-env -- --check` | `0` | 通过，无 stdout 或 stderr 输出 |
| `cargo check -p kiana-env --all-targets` | `0` | 通过 |
| `cargo check -p kiana-env --target x86_64-pc-windows-msvc` | `0` | 通过，零警告 |
| `cargo clippy -p kiana-env --all-targets --no-deps -- -D warnings` | `0` | 通过 |
| `cargo nextest run -p kiana-env --test-threads 4` | `0` | 211 通过，0 跳过 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | `1` | 全仓 `serde` 通过。全仓 `ratchet` 在本切片范围外报告 5 项超限。 |

使用同一架构检查器和 `.config/arch-ratchet.json` 单独扫描 `kiana-env` 的 53 个 Rust 源文件，`ratchet` 和 `serde` 均通过。`bash_session.rs` 共 300 个物理行、297 个生产行，最长函数 57 行。全仓检查在实施前也因其他 crate 超限而返回 `1`，并行更新期间的超限文件随工作树变化。完整列出本切片最终复查的诊断于下方。

补充执行的 Windows MSVC 和 macOS 全目标交叉检查均通过。两条交叉检查覆盖各平台的测试目标编译，运行时测试在 Linux 执行。Windows ConPTY、Job Object 及 macOS 进程行为的原生运行结果尚未验证。

## 验收原始输出

### `cargo fmt -p kiana-env -- --check`

无输出。

### `cargo check -p kiana-env --all-targets`

```text
    Checking kiana-env v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.91s
```

### `cargo check -p kiana-env --target x86_64-pc-windows-msvc`

```text
    Checking kiana-env v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.63s
```

### `cargo clippy -p kiana-env --all-targets --no-deps -- -D warnings`

```text
    Checking kiana-env v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.10s
```

### `cargo nextest run -p kiana-env --test-threads 4`

<details>
<summary>211 项测试的完整输出</summary>

```text
    Finished `test` profile [unoptimized] target(s) in 0.32s
────────────
 Nextest run ID e1ac29a6-2b08-4ff7-9fd7-03199fba9ac3 with nextest profile: default
    Starting 211 tests across 13 binaries
        PASS [   0.012s] (  1/211) kiana-env bash_session::tests::rejects_nul_without_spawning_a_validator
        PASS [   0.012s] (  2/211) kiana-env bash_session::tests::isolates_session_markers_and_parses_only_complete_exit_statuses
        PASS [   0.012s] (  3/211) kiana-env bash_session::tests::receives_interactive_markers_across_chunks_and_preserves_bytes_after_them
        PASS [   0.013s] (  4/211) kiana-env bash_session::tests::ignores_idle_prompts_between_a_finished_command_and_the_next_output
        PASS [   0.010s] (  5/211) kiana-env bash_session::tests::retries_interrupt_before_stopping_and_killing_the_job
        PASS [   0.032s] (  6/211) kiana-env::bash_session syntax_errors_are_structured_and_have_no_side_effects
        PASS [   0.049s] (  7/211) kiana-env::bash_session accepts_interactive_input_then_interrupts_a_foreground_job
        PASS [   0.016s] (  8/211) kiana-env::cli prints_the_version_for_its_only_argument
        PASS [   0.028s] (  9/211) kiana-env::cli exits_zero_at_the_end_of_stdin
        PASS [   0.021s] ( 10/211) kiana-env::cli prints_the_version_when_more_arguments_follow
        PASS [   0.018s] ( 11/211) kiana-env::cli prints_usage_for_an_unknown_command
        PASS [   0.015s] ( 12/211) kiana-env::cli prints_usage_when_the_token_has_no_value
        PASS [   0.103s] ( 13/211) kiana-env::bash_session retains_shell_state_across_multiline_commands_and_reports_real_status
        PASS [   0.015s] ( 14/211) kiana-env::cli prints_usage_when_the_token_is_missing
        PASS [   0.011s] ( 15/211) kiana-env::cli rejects_non_utf8_tokens_without_panicking
        PASS [   0.017s] ( 16/211) kiana-env::cli prints_usage_without_arguments
        PASS [   0.025s] ( 17/211) kiana-env::cli rejects_tokens_outside_ascii_hex_before_handshaking
        PASS [   0.008s] ( 18/211) kiana-env::docs documents_every_operation_the_daemon_dispatches
        PASS [   0.026s] ( 19/211) kiana-env::cli serves_after_extra_arguments_and_finds_the_token_anywhere
        PASS [   0.026s] ( 20/211) kiana-env::cli treats_a_partial_length_header_as_a_clean_end
        PASS [   0.007s] ( 21/211) kiana-env::docs keeps_the_documented_line_counts
        PASS [   0.008s] ( 22/211) kiana-env::docs keeps_the_reviewed_document_snapshots
        PASS [   0.017s] ( 23/211) kiana-env::exec a_command_killed_by_a_signal_reports_128_plus_the_signal
        PASS [   0.029s] ( 24/211) kiana-env::exec a_large_stdout_arrives_in_order
        PASS [   0.020s] ( 25/211) kiana-env::exec a_spill_below_the_threshold_leaves_no_file
        PASS [   0.021s] ( 26/211) kiana-env::exec a_string_command_runs_through_the_shell
        PASS [   0.021s] ( 27/211) kiana-env::exec a_window_without_skips_delivers_each_stream_apart
        PASS [   0.018s] ( 28/211) kiana-env::exec an_immediate_cancel_settles_as_aborted
        PASS [   0.027s] ( 29/211) kiana-env::exec environment_and_inherit_env_follow_node
        PASS [   0.021s] ( 30/211) kiana-env::exec events_carry_the_request_id
        PASS [   0.040s] ( 31/211) kiana-env::exec exec_receives_sigterm_after_abrupt_daemon_death
        PASS [   0.213s] ( 32/211) kiana-env::exec a_kill_cancel_settles_with_the_killed_process_status
        PASS [   0.025s] ( 33/211) kiana-env::exec reports_the_documented_spawn_errors
        PASS [   0.025s] ( 34/211) kiana-env::exec ignores_a_window_that_is_not_an_object
        PASS [   0.018s] ( 35/211) kiana-env::exec sends_stdout_and_stderr_apart_with_the_exit_code
        PASS [   0.121s] ( 36/211) kiana-env::exec times_out_and_still_reports_the_spill_path
        PASS [   0.562s] ( 37/211) kiana-env::bash_session stops_and_kills_an_interrupt_resistant_job_without_killing_an_earlier_job
        PASS [   0.024s] ( 38/211) kiana-env::fs a_file_written_in_new_parents_can_be_renamed_and_read_by_handle
        PASS [   0.319s] ( 39/211) kiana-env::exec times_out_a_command_that_produces_no_output
        PASS [   0.158s] ( 40/211) kiana-env::golden replays_the_reference_daemon_session
        PASS [   0.051s] ( 41/211) kiana-env::hardening malformed_requests_keep_releasing_the_same_concurrency_slot
        PASS [   0.280s] ( 42/211) kiana-env::exec transfers_only_about_a_window_of_output_with_exact_counts
        PASS [   0.016s] ( 43/211) kiana-env::protocol a_failed_chunk_write_poisons_the_handle
        PASS [   0.016s] ( 44/211) kiana-env::protocol a_frame_with_no_json_is_the_same_as_an_empty_object
        PASS [   0.092s] ( 45/211) kiana-env::hardening termination_signals_reap_the_running_child_with_stdin_open
        PASS [   0.041s] ( 46/211) kiana-env::protocol a_result_with_a_large_payload_keeps_its_bytes
        PASS [   0.018s] ( 47/211) kiana-env::protocol answers_requests_concurrently_and_in_any_order
        PASS [   0.023s] ( 48/211) kiana-env::protocol cancelling_a_list_files_request_stops_it
        PASS [   0.052s] ( 49/211) kiana-env::protocol cancelling_a_scan_lines_request_stops_it
        PASS [   0.015s] ( 50/211) kiana-env::protocol close_of_an_unknown_handle_succeeds
        PASS [   1.019s] ( 51/211) kiana-env::exec a_chatty_descendant_cannot_extend_exec_drain_indefinitely
        PASS [   0.032s] ( 52/211) kiana-env::protocol frame_length_limits_end_the_connection
        PASS [   0.047s] ( 53/211) kiana-env::protocol handles_of_the_kind_mismatch_report_ebadf
        PASS [   0.028s] ( 54/211) kiana-env::protocol handshake_then_hello_reports_the_machine
        PASS [   0.578s] ( 55/211) kiana-env::hardening large_readdir_pages_keep_every_entry_and_pread_rejects_wrapping_ranges
        PASS [   0.026s] ( 56/211) kiana-env::protocol ignores_unsolicited_cancels_and_other_frame_types
        PASS [   0.031s] ( 57/211) kiana-env::protocol json_length_beyond_the_frame_ends_the_connection
        PASS [   0.025s] ( 58/211) kiana-env::protocol list_files_lists_the_tree
        PASS [   0.019s] ( 59/211) kiana-env::protocol lstat_reports_info_and_missing_paths
        PASS [   0.020s] ( 60/211) kiana-env::protocol mkdir_recursive_and_rm_follow_node
        PASS [   0.017s] ( 61/211) kiana-env::protocol mkdtemp_creates_a_random_directory
        PASS [   0.017s] ( 62/211) kiana-env::protocol open_in_read_mode_opens_any_file_like_node
        PASS [   0.022s] ( 63/211) kiana-env::protocol open_reads_regular_files_and_refuses_others
        PASS [   0.016s] ( 64/211) kiana-env::protocol open_refuses_a_final_symbolic_link_with_no_follow
        PASS [   0.023s] ( 65/211) kiana-env::protocol opendir_and_readdir_page_entries
        PASS [   0.017s] ( 66/211) kiana-env::protocol readdir_reports_names_that_are_not_utf8_like_node
        PASS [   0.018s] ( 67/211) kiana-env::protocol realpath_resolves_links
        PASS [   0.021s] ( 68/211) kiana-env::protocol rejects_unknown_and_malformed_operations
        PASS [   0.020s] ( 69/211) kiana-env::protocol scan_lines_measures_the_selection
        PASS [   0.038s] ( 70/211) kiana-env::protocol truncate_fsync_and_rename_behave_like_node
        PASS [   0.020s] ( 71/211) kiana-env::protocol write_creates_parents_and_can_keep_a_handle
        PASS [   0.020s] ( 72/211) kiana-env::pty rejects_writes_to_a_terminal_that_does_not_exist
        PASS [   0.019s] ( 73/211) kiana-env::pty requires_a_working_directory_and_terminal_size
        PASS [   0.017s] ( 74/211) kiana-env::pty unix::a_terminal_request_that_is_cancelled_before_it_starts_is_aborted
        PASS [   0.202s] ( 75/211) kiana-env::pty unix::delivers_input_in_arrival_order_at_full_speed
        PASS [   0.122s] ( 76/211) kiana-env::pty unix::delivers_raw_bytes_not_decoded_text
        PASS [   0.017s] ( 77/211) kiana-env::pty unix::fails_to_open_in_a_missing_directory
        PASS [   0.281s] ( 78/211) kiana-env::pty unix::keeps_input_in_order
        PASS [   0.128s] ( 79/211) kiana-env::pty unix::kills_the_program_on_close
        PASS [   0.124s] ( 80/211) kiana-env::pty unix::output_events_carry_the_request_id
        PASS [   0.121s] ( 81/211) kiana-env::pty unix::reports_the_job_in_the_foreground_not_the_shell_at_its_prompt
        PASS [   0.129s] ( 82/211) kiana-env::pty unix::runs_a_program_with_input_resizing_and_its_exit_code
        PASS [   1.353s] ( 83/211) kiana-env::protocol refuses_more_than_4096_open_handles
        PASS [   0.027s] ( 84/211) kiana-env::version env_version_matches_npm_package
        PASS [   0.018s] ( 85/211) kiana-env::watch a_directory_budget_reports_an_error
        PASS [   0.122s] ( 86/211) kiana-env::pty unix::runs_the_shell_as_a_login_shell_without_argv
        PASS [   0.171s] ( 87/211) kiana-env::watch a_target_that_is_a_file_is_watched_directly
        PASS [   0.018s] ( 88/211) kiana-env::watch an_unreadable_target_reports_an_error
        PASS [   0.220s] ( 89/211) kiana-env::watch a_missing_target_waits_to_be_created
        PASS [   0.121s] ( 90/211) kiana-env::watch events_of_a_watch_request_carry_its_id
        PASS [   0.219s] ( 91/211) kiana-env::watch exclude_hidden_and_names_are_honoured
        PASS [   0.218s] ( 92/211) kiana-env::watch polling_mode_scans_on_its_interval
        PASS [   0.217s] ( 93/211) kiana-env::watch removing_a_watched_file_is_a_change
        PASS [   0.219s] ( 94/211) kiana-env::watch reports_changes_and_finishes_with_an_empty_result_when_cancelled
        PASS [   0.220s] ( 95/211) kiana-env::watch reports_only_changes_inside_the_targets
        PASS [   0.121s] ( 96/211) kiana-env::watch requires_targets
        PASS [   0.014s] ( 97/211) kiana-env::bin/kiana-env decode::tests::drops_only_a_leading_mark_and_never_sniffs_utf16
        PASS [   0.010s] ( 98/211) kiana-env::bin/kiana-env decode::tests::keeps_a_feff_that_does_not_start_the_stream
        PASS [   0.011s] ( 99/211) kiana-env::bin/kiana-env decode::tests::replaces_an_incomplete_sequence_once
        PASS [   0.009s] (100/211) kiana-env::bin/kiana-env errors::tests::describes_every_libuv_code_verbatim
        PASS [   0.010s] (101/211) kiana-env::bin/kiana-env errors::tests::a_two_path_error_names_both_paths
        PASS [   0.010s] (102/211) kiana-env::bin/kiana-env errors::tests::extra_fields_merge_into_the_object_only
        PASS [   0.011s] (103/211) kiana-env::bin/kiana-env errors::tests::json_has_code_and_message_and_details
        PASS [   0.011s] (104/211) kiana-env::bin/kiana-env errors::tests::unknown_codes_lowercase_the_os_text_without_the_error_number
        PASS [   0.010s] (105/211) kiana-env::bin/kiana-env exec::exec_tests::a_bad_argv_element_drops_the_whole_argv
        PASS [   0.009s] (106/211) kiana-env::bin/kiana-env exec::exec_tests::a_fractional_timeout_is_seconds_in_floating_point
        PASS [   0.010s] (107/211) kiana-env::bin/kiana-env exec::exec_tests::a_spill_below_both_thresholds_keeps_a_prefix_only
        PASS [   0.009s] (108/211) kiana-env::bin/kiana-env exec::exec_tests::a_spill_in_a_missing_tmpdir_records_the_failure
        PASS [   0.010s] (109/211) kiana-env::bin/kiana-env exec::exec_tests::a_spill_needs_both_thresholds
        PASS [   0.011s] (110/211) kiana-env::bin/kiana-env exec::exec_tests::a_spill_starts_once_a_threshold_is_crossed_and_writes_everything_after
        PASS [   0.010s] (111/211) kiana-env::bin/kiana-env exec::exec_tests::cancel_sets_the_flag_and_forwards_the_message
        PASS [   0.011s] (112/211) kiana-env::bin/kiana-env exec::exec_tests::invalid_timeouts_are_einval_instead_of_panicking
        PASS [   0.010s] (113/211) kiana-env::bin/kiana-env exec::exec_tests::output_frames_carry_the_stream_and_optional_skipped_counts
        PASS [   0.015s] (114/211) kiana-env::bin/kiana-env exec::exec_tests::requests_take_the_documented_defaults
        PASS [   0.013s] (115/211) kiana-env::bin/kiana-env exec::exec_tests::uuids_are_version_four_and_lowercase_hex
        PASS [   0.011s] (116/211) kiana-env::bin/kiana-env exec::spill::tests::exceeding_the_spill_limit_removes_the_partial_log
        PASS [   0.088s] (117/211) kiana-env::bin/kiana-env frame::tests::a_frame_too_large_to_write_is_refused_but_the_limit_is_inclusive
        PASS [   0.010s] (118/211) kiana-env::bin/kiana-env frame::tests::a_json_length_past_the_frame_is_an_error
        PASS [   0.009s] (119/211) kiana-env::bin/kiana-env frame::tests::a_partial_header_is_a_clean_end
        PASS [   0.009s] (120/211) kiana-env::bin/kiana-env frame::tests::a_short_body_is_an_error_not_an_end
        PASS [   0.010s] (121/211) kiana-env::bin/kiana-env frame::tests::frame_constants_match_the_protocol_document
        PASS [   0.012s] (122/211) kiana-env::bin/kiana-env frame::tests::out_of_range_lengths_are_errors
        PASS [   0.013s] (123/211) kiana-env::bin/kiana-env frame::tests::round_trips_json_and_payload
        PASS [   0.012s] (124/211) kiana-env::bin/kiana-env frame::tests::unparseable_json_becomes_null_and_zero_length_is_an_empty_object
        PASS [   0.014s] (125/211) kiana-env::bin/kiana-env frame::tests::write_frame_flushes_and_encodes_big_endian_headers
        PASS [   0.012s] (126/211) kiana-env::bin/kiana-env fs::tests::dir_entry_carries_raw_bytes_of_a_name_that_is_not_utf8
        PASS [   0.011s] (127/211) kiana-env::bin/kiana-env fs::tests::dir_entry_reports_lstat_failures_and_raw_names
        PASS [   0.014s] (128/211) kiana-env::bin/kiana-env fs::tests::info_names_the_file_and_a_root_has_no_name
        PASS [   0.011s] (129/211) kiana-env::bin/kiana-env fs::tests::lstat_and_realpath_name_their_syscalls
        PASS [   0.013s] (130/211) kiana-env::bin/kiana-env fs::tests::mkdir_recursive_accepts_directories_and_refuses_files
        PASS [   0.013s] (131/211) kiana-env::bin/kiana-env fs::tests::mkdir_recursive_returns_the_original_error_at_the_root
        PASS [   0.016s] (132/211) kiana-env::bin/kiana-env fs::tests::mkdtemp_appends_the_template_to_the_reported_path
        PASS [   0.011s] (133/211) kiana-env::bin/kiana-env fs::tests::open_reader_refuses_a_final_symbolic_link_with_no_follow
        PASS [   0.012s] (134/211) kiana-env::bin/kiana-env fs::tests::open_reader_rejects_directories_and_irregular_files
        PASS [   0.011s] (135/211) kiana-env::bin/kiana-env fs::tests::pread_stops_at_the_end_and_read_makes_one_call
        PASS [   0.011s] (136/211) kiana-env::bin/kiana-env fs::tests::rename_names_both_paths
        PASS [   0.443s] (137/211) kiana-env::bin/kiana-env exec::exec_tests::a_large_window_delivers_ordered_utf8_frames
        PASS [   0.012s] (138/211) kiana-env::bin/kiana-env fs::tests::rm_follows_node
        PASS [   0.012s] (139/211) kiana-env::bin/kiana-env fs::tests::truncate_errors_name_ftruncate
        PASS [   0.013s] (140/211) kiana-env::bin/kiana-env fs::tests::write_creates_parents_and_reports_the_failing_syscall
        PASS [   0.034s] (141/211) kiana-env::bin/kiana-env fs::tests::truncate_and_fsync_never_create_a_file
        PASS [   0.016s] (142/211) kiana-env::bin/kiana-env list::tests::fails_on_missing_roots_files_and_aborts
        PASS [   0.014s] (143/211) kiana-env::bin/kiana-env list::tests::lists_files_and_directories_depth_first_in_name_order
        PASS [   0.016s] (144/211) kiana-env::bin/kiana-env list::tests::lists_symbolic_links_without_following_them
        PASS [   0.015s] (145/211) kiana-env::bin/kiana-env list::tests::skips_what_git_ignores_only_in_work_trees
        PASS [   0.011s] (146/211) kiana-env::bin/kiana-env main_tests::a_cancelled_control_stops_the_scan
        PASS [   0.018s] (147/211) kiana-env::bin/kiana-env list::tests::stops_at_bounds_with_truncated
        PASS [   0.012s] (148/211) kiana-env::bin/kiana-env main_tests::events_carry_the_request_id_and_scan_lines_rejects_empty_ranges
        PASS [   0.009s] (149/211) kiana-env::bin/kiana-env main_tests::handles_start_at_one_and_file_handles_report_a_kind_mismatch
        PASS [   0.011s] (150/211) kiana-env::bin/kiana-env main_tests::heartbeat_clock_is_monotonic
        PASS [   0.009s] (151/211) kiana-env::bin/kiana-env main_tests::panic_returns_an_error_and_unwinding_releases_the_request_slot
        PASS [   0.010s] (152/211) kiana-env::bin/kiana-env main_tests::request_helpers_report_the_field_names
        PASS [   0.012s] (153/211) kiana-env::bin/kiana-env main_tests::poisoned_request_registry_recovers_and_bounds_in_flight_requests
        PASS [   0.010s] (154/211) kiana-env::bin/kiana-env main_tests::serving_constants_match_the_documented_values
        PASS [   0.010s] (155/211) kiana-env::bin/kiana-env main_tests::the_version_comes_from_the_build_script
        PASS [   0.063s] (156/211) kiana-env::bin/kiana-env output::tests::close_wakes_a_waiting_writer
        PASS [   0.134s] (157/211) kiana-env::bin/kiana-env main_tests::the_handle_limit_is_4096_with_libuv_wording
        PASS [   0.014s] (158/211) kiana-env::bin/kiana-env output::tests::invalid_data_from_stdout_is_a_transport_error
        PASS [   0.068s] (159/211) kiana-env::bin/kiana-env output::tests::control_frames_go_before_queued_bulk_output
        PASS [   0.021s] (160/211) kiana-env::bin/kiana-env output::tests::run_drains_control_and_bulk_in_order_and_decrements_unsent
        PASS [   0.212s] (161/211) kiana-env::bin/kiana-env output::tests::wait_for_room_returns_once_the_bulk_bytes_are_written
        PASS [   0.009s] (162/211) kiana-env::bin/kiana-env output::tests::wait_for_room_stops_when_the_flag_is_set
        PASS [   0.009s] (163/211) kiana-env::bin/kiana-env pty::tests::a_registered_terminal_is_found_and_a_write_reaches_its_channel
        PASS [   0.009s] (164/211) kiana-env::bin/kiana-env pty::tests::a_request_defaults_to_the_users_shell_and_inherited_environment
        PASS [   0.010s] (165/211) kiana-env::bin/kiana-env pty::tests::a_request_needs_a_working_directory
        PASS [   0.011s] (166/211) kiana-env::bin/kiana-env pty::tests::a_request_takes_argv_and_keeps_non_string_environment_values
        PASS [   0.010s] (167/211) kiana-env::bin/kiana-env pty::tests::argv_must_be_a_non_empty_array_of_strings
        PASS [   0.010s] (168/211) kiana-env::bin/kiana-env pty::tests::console_operations_reject_missing_and_unknown_targets
        PASS [   0.010s] (169/211) kiana-env::bin/kiana-env pty::tests::resize_reports_ioctl_on_pty_and_foreground_reports_tcgetpgrp
        PASS [   0.010s] (170/211) kiana-env::bin/kiana-env pty::tests::sizes_are_checked_against_the_terminal_bounds
        PASS [   0.010s] (171/211) kiana-env::bin/kiana-env pty::tests::the_input_budget_holds_bytes_until_the_write_finishes_or_is_dropped
        PASS [   0.010s] (172/211) kiana-env::bin/kiana-env pty::tests::the_target_is_truncated_to_the_wide_of_a_terminal_id
        PASS [   0.012s] (173/211) kiana-env::bin/kiana-env pty::tests::write_reports_backpressure_without_discarding_queued_input
        PASS [   0.010s] (174/211) kiana-env::bin/kiana-env pty::tests::writing_to_a_terminal_whose_program_ended_reports_ebadf
        PASS [   0.012s] (175/211) kiana-env::bin/kiana-env pty::unix::tests::pty_descriptors_are_close_on_exec_and_only_the_master_is_nonblocking
        PASS [   0.014s] (176/211) kiana-env::bin/kiana-env scan::tests::locates_and_measures_lines_like_whole_file_decoding
        PASS [   0.011s] (177/211) kiana-env::bin/kiana-env sys::tests::a_synthetic_code_names_its_error
        PASS [   0.010s] (178/211) kiana-env::bin/kiana-env sys::tests::cwd_is_the_process_directory_not_a_dot
        PASS [   0.011s] (179/211) kiana-env::bin/kiana-env sys::tests::path_exists_follows_links
        PASS [   0.010s] (180/211) kiana-env::bin/kiana-env sys::tests::random_bytes_are_sixteen_and_differ_between_calls
        PASS [   0.011s] (181/211) kiana-env::bin/kiana-env sys::unix::tests::exit_code_is_the_code_or_128_plus_the_signal
        PASS [   0.010s] (182/211) kiana-env::bin/kiana-env sys::unix::tests::mkdtemp_creates_a_directory_with_six_random_characters
        PASS [   0.011s] (183/211) kiana-env::bin/kiana-env sys::unix::tests::names_every_libuv_error_and_unknown_otherwise
        PASS [   0.030s] (184/211) kiana-env::bin/kiana-env sys::unix::tests::open_modes_follow_node
        PASS [   0.011s] (185/211) kiana-env::bin/kiana-env sys::unix::tests::read_pipe_stops_at_the_end_of_the_pipe
        PASS [   0.017s] (186/211) kiana-env::bin/kiana-env sys::unix::tests::reader_errors_become_symlink_for_a_final_link
        PASS [   0.013s] (187/211) kiana-env::bin/kiana-env sys::unix::tests::resolve_program_and_raw_name_leave_them_to_execvp
        PASS [   0.013s] (188/211) kiana-env::bin/kiana-env sys::unix::tests::shell_config_prefers_an_existing_path_then_bash_then_sh
        PASS [   0.009s] (189/211) kiana-env::bin/kiana-env sys::unix::tests::tmpdir_falls_back_through_the_environment_and_drops_one_trailing_slash
        PASS [   0.012s] (190/211) kiana-env::bin/kiana-env sys::unix::tests::waitid_preserves_the_exit_status_until_the_child_is_reaped
        PASS [   0.011s] (191/211) kiana-env::bin/kiana-env watch::tests::a_watcher_with_only_pure_fields_can_be_built
        PASS [   0.015s] (192/211) kiana-env::bin/kiana-env watch::tests::ancestors_are_nearest_first_and_exclude_the_path_itself
        PASS [   0.009s] (193/211) kiana-env::bin/kiana-env watch::tests::entries_zero_the_timestamp_of_a_directory
        PASS [   0.036s] (194/211) kiana-env::bin/kiana-env watch::tests::escaped_watch_paths_over_budget_report_overflow
        PASS [   0.011s] (195/211) kiana-env::bin/kiana-env watch::tests::exclusions_cover_hidden_names_and_the_named_set
        PASS [   0.015s] (196/211) kiana-env::bin/kiana-env watch::tests::modes_are_named_as_the_protocol_says
        PASS [   0.012s] (197/211) kiana-env::bin/kiana-env watch::tests::parse_targets_defaults_and_rejects
        PASS [   0.010s] (198/211) kiana-env::bin/kiana-env watch::tests::scan_errors_map_to_the_documented_failures
        PASS [   0.009s] (199/211) kiana-env::bin/kiana-env watch::tests::separators_and_containment_follow_the_platform
        PASS [   0.009s] (200/211) kiana-env::bin/kiana-env watch::tests::sorting_is_by_utf16_code_units
        PASS [   0.010s] (201/211) kiana-env::bin/kiana-env window::parsing_tests::a_window_needs_all_four_fields_and_keeps_fractions
        PASS [   0.010s] (202/211) kiana-env::bin/kiana-env window::parsing_tests::fractional_milliseconds_and_a_slow_rate
        PASS [   0.009s] (203/211) kiana-env::bin/kiana-env window::pending_tests::a_skip_collapses_the_segments_into_one_event_with_counts
        PASS [   0.015s] (204/211) kiana-env::bin/kiana-env window::pending_tests::an_empty_push_is_ignored_and_segments_merge_per_stream
        PASS [   0.010s] (205/211) kiana-env::bin/kiana-env window::pending_tests::take_resets_the_counters_and_paces_the_next_send
        PASS [   0.012s] (206/211) kiana-env::bin/kiana-env window::pending_tests::trimming_never_splits_a_character
        PASS [   0.013s] (207/211) kiana-env::bin/kiana-env window::tests::counts_everything_and_keeps_more_than_the_window_after_a_skip
        PASS [   0.030s] (208/211) kiana-env::bin/kiana-env window::tests::delivers_streams_apart_without_skips
        PASS [   0.926s] (209/211) kiana-env::bin/kiana-env output::tests::oversized_frames_cannot_break_the_stdout_writer
        PASS [   5.017s] (210/211) kiana-env::protocol a_ping_frame_is_sent_every_five_seconds
        PASS [  30.014s] (211/211) kiana-env::protocol exits_after_thirty_seconds_without_stdin_bytes
────────────
     Summary [  31.065s] 211 tests run: 211 passed, 0 skipped
```

</details>

### `python3 scripts/check_architecture.py --check-ratchet --check-serde`

```text
[FAIL] ratchet (scanned_files=1880, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
  crates/kiana-codemode/src/wasm.rs: inline_test_lines 368 exceeds limit 360
  crates/kiana-lsp/src/client.rs: prod_lines 768 exceeds limit 699
  crates/kiana-memory/src/recall.rs: inline_test_lines 22 exceeds limit 20
  crates/kiana-telemetry/src/otel/exporter.rs: max_fn_lines 87 exceeds limit 84
  crates/kiana-tui/src/components/loader.rs: prod_lines 520 exceeds limit 518
[PASS] serde (scanned_files=1880)
Architecture checks: FAIL (1/2)
```

## 补充核验输出

### cargo check -p kiana-env --target x86_64-pc-windows-msvc --all-targets

```text
    Checking kiana-env v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.86s
```

### cargo check -p kiana-env --target x86_64-apple-darwin --all-targets

```text
    Checking kiana-env v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.86s
```

### 限定 kiana-env 源文件的架构检查

```text
{'ok': True, 'errors': [], 'scanned_files': 53, 'baseline_entries': 509, 'data_table_exempt_files': 0, 'data_table_prod_lines': 0}
serde diagnostics (53 files): []
BashSession: 300 physical lines, {'prod_lines': 297, 'max_fn_lines': 57, 'inline_test_lines': 3}
```

### 根清单和锁文件 SHA-256

```text
d302d8c8f1bf5ae1d76d4fcab4e4259ee46de3b71fb6b196f2917cfa27447afe  Cargo.toml
e4fd9de15c134793f66b32369359a698e5a43b1f5aa2987b85a5dc965ff29a21  Cargo.lock
```
