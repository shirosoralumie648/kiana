# W4-S5 实施与验收结果

已完成 `kiana-env` 的结构拆分。`main.rs` 从 1,149 行降至 228 行，两个新增生产模块均在 600 行以内。格式检查、Linux 全目标检查、Windows MSVC 交叉检查和指定 Nextest 均通过。严格 Clippy 仍有 6 条受保护文件中的既有文档诊断，按任务指定命令回退后成功退出。整个 crate 的严格零警告项未达成。

| 文件 | 行数 | 职责 |
| --- | ---: | --- |
| `crates/kiana-env/src/main.rs` | 228 | 二进制入口、版本与共享状态定义 |
| `crates/kiana-env/src/dispatch.rs` | 370 | 请求字段解析、文件句柄管理、协议操作分发与行扫描 |
| `crates/kiana-env/src/session_loop.rs` | 382 | 握手、帧循环、请求登记与调度、取消、心跳和断线清理 |
| `crates/kiana-env/src/main_tests.rs` | 216 | 原有的 9 个单元测试，继续由 `#[cfg(test)]` 的 `main_tests` 模块载入 |

## 变更范围与保留项

- 以实施前的工作树版本为基线。保留了单调心跳计时、64 个活动请求的上限、重复请求 ID 返回 `EBUSY`、锁中毒恢复及其现有测试。对比了移动前后的代码词元，覆盖入口、共享状态、分发、连接处理和单元测试。调整限于模块引用、`pub(super)` 可见性、格式和随拆分更新的注释，协议行为保持一致。
- 既有平台模块及其条件编译保留在原位置。Linux `--all-targets` 与 `x86_64-pc-windows-msvc` 的 `cargo check` 均通过，两个检查均未产生警告。
- 对 crate 内除 `main.rs` 外的所有实施前既有文件及工作区 `Cargo.lock` 做了 SHA-256 复核，全部一致。下方 Git 状态中 `exec.rs`、`output.rs`、`sys/` 的修改，以及 `pty`、`watch` 的文件删除和目录新增均在实施前已存在。Git 操作保持只读。
- 拆分前的严格 Clippy 有 7 条同类文档诊断。在 `main.rs` 中给 `Server` 的锁说明补了 Markdown 段落空行，消除了该文件原有的 1 条诊断。拆分后其余 6 条 `clippy::doc_lazy_continuation` 位于受保护的 `pty` 和 `watch` 文件，位置与基线一致。按任务要求执行回退，退出码为 0，原始诊断完整保留在下方。
- Nextest 按任务指定过滤器运行，跨 9 个测试二进制的 181 项全部通过，共跳过 4 项。

## 验收命令与原始输出

每条 Cargo 验收命令均使用以下环境变量。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

### 1. `wc -l crates/kiana-env/src/*.rs`

退出码为 0。

```text
   143 crates/kiana-env/src/decode.rs
   370 crates/kiana-env/src/dispatch.rs
   315 crates/kiana-env/src/errors.rs
   976 crates/kiana-env/src/exec.rs
   321 crates/kiana-env/src/frame.rs
   797 crates/kiana-env/src/fs.rs
   477 crates/kiana-env/src/list.rs
   228 crates/kiana-env/src/main.rs
   216 crates/kiana-env/src/main_tests.rs
   325 crates/kiana-env/src/output.rs
   311 crates/kiana-env/src/scan.rs
   382 crates/kiana-env/src/session_loop.rs
   537 crates/kiana-env/src/window.rs
  5398 总计
```

### 2. `cargo fmt --check -p kiana-env`

退出码为 0，原始输出为空。

```text
```

### 3. `cargo check -p kiana-env --all-targets`

退出码为 0。

```text
    Checking kiana-env v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.21s
```

### 4. `cargo check -p kiana-env --target x86_64-pc-windows-msvc`

退出码为 0。

```text
    Checking kiana-env v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.92s
```

### 5. `cargo clippy -p kiana-env --no-deps -- -D warnings || cargo clippy -p kiana-env --no-deps`

严格检查因 6 条既有诊断失败，回退成功，整条命令退出码为 0。

```text
    Checking kiana-env v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env)
error: doc list item without indentation
   --> crates/kiana-env/src/pty/mod.rs:294:5
    |
294 | /// 结束条件：`status` 已记录且 `Eof` 已到；或收尾期限已过（后台任务可能继续占用终端，
    |     ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
    = note: `-D clippy::doc-lazy-continuation` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(clippy::doc_lazy_continuation)]`
help: indent this line
    |
294 | ///   结束条件：`status` 已记录且 `Eof` 已到；或收尾期限已过（后台任务可能继续占用终端，
    |     ++

error: doc list item without indentation
   --> crates/kiana-env/src/pty/mod.rs:295:5
    |
295 | /// 不能无限等）；或所有发送端消失导致通道断开。
    |     ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
295 | ///   不能无限等）；或所有发送端消失导致通道断开。
    |     ++

error: doc list item without indentation
  --> crates/kiana-env/src/watch/native.rs:24:9
   |
24 |     /// 返回 `true` 表示本轮装了新 watcher，`sync` 会再扫一轮补齐间隙内的变化。
   |         ^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
24 |     ///    返回 `true` 表示本轮装了新 watcher，`sync` 会再扫一轮补齐间隙内的变化。
   |         +++

error: doc list item without indentation
   --> crates/kiana-env/src/watch/native.rs:182:9
    |
182 |     /// 返回值只表示"是否需要安排一次 flush"，不表示是否真的发现了变化。
    |         ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
182 |     ///    返回值只表示"是否需要安排一次 flush"，不表示是否真的发现了变化。
    |         +++

error: doc list item without indentation
   --> crates/kiana-env/src/watch/scan.rs:286:9
    |
286 |     /// 取消后不再发事件，避免客户端已经关闭请求还收到帧。
    |         ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
286 |     ///    取消后不再发事件，避免客户端已经关闭请求还收到帧。
    |         +++

error: doc list item without indentation
   --> crates/kiana-env/src/watch/mod.rs:393:9
    |
393 |     /// 调用方（`on_event`）已在之前过滤掉 `Access` 事件。
    |         ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
393 |     ///   调用方（`on_event`）已在之前过滤掉 `Access` 事件。
    |         ++

error: could not compile `kiana-env` (bin "kiana-env") due to 6 previous errors
   Compiling kiana-env v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env)
warning: doc list item without indentation
   --> crates/kiana-env/src/pty/mod.rs:294:5
    |
294 | /// 结束条件：`status` 已记录且 `Eof` 已到；或收尾期限已过（后台任务可能继续占用终端，
    |     ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
    = note: `#[warn(clippy::doc_lazy_continuation)]` on by default
help: indent this line
    |
294 | ///   结束条件：`status` 已记录且 `Eof` 已到；或收尾期限已过（后台任务可能继续占用终端，
    |     ++

warning: doc list item without indentation
   --> crates/kiana-env/src/pty/mod.rs:295:5
    |
295 | /// 不能无限等）；或所有发送端消失导致通道断开。
    |     ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
295 | ///   不能无限等）；或所有发送端消失导致通道断开。
    |     ++

warning: doc list item without indentation
  --> crates/kiana-env/src/watch/native.rs:24:9
   |
24 |     /// 返回 `true` 表示本轮装了新 watcher，`sync` 会再扫一轮补齐间隙内的变化。
   |         ^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
24 |     ///    返回 `true` 表示本轮装了新 watcher，`sync` 会再扫一轮补齐间隙内的变化。
   |         +++

warning: doc list item without indentation
   --> crates/kiana-env/src/watch/native.rs:182:9
    |
182 |     /// 返回值只表示"是否需要安排一次 flush"，不表示是否真的发现了变化。
    |         ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
182 |     ///    返回值只表示"是否需要安排一次 flush"，不表示是否真的发现了变化。
    |         +++

warning: doc list item without indentation
   --> crates/kiana-env/src/watch/scan.rs:286:9
    |
286 |     /// 取消后不再发事件，避免客户端已经关闭请求还收到帧。
    |         ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
286 |     ///    取消后不再发事件，避免客户端已经关闭请求还收到帧。
    |         +++

warning: doc list item without indentation
   --> crates/kiana-env/src/watch/mod.rs:393:9
    |
393 |     /// 调用方（`on_event`）已在之前过滤掉 `Access` 事件。
    |         ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
393 |     ///   调用方（`on_event`）已在之前过滤掉 `Access` 事件。
    |         ++

warning: `kiana-env` (bin "kiana-env") generated 6 warnings
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1.17s
```

### 6. `cargo nextest run -p kiana-env --test-threads 4 -E 'not test(skips_what_git_ignores_only_in_work_trees) and not test(read_pipe_stops_at_the_end_of_the_pipe) and not test(4096)'`

退出码为 0。

```text
   Compiling kiana-env v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env)
    Finished `test` profile [unoptimized] target(s) in 2.64s
────────────
 Nextest run ID 337f4506-275d-4e30-a9cb-f2f6569f6ae5 with nextest profile: default
    Starting 181 tests across 9 binaries (4 tests skipped)
        PASS [   0.015s] (  1/181) kiana-env::cli prints_usage_for_an_unknown_command
        PASS [   0.016s] (  2/181) kiana-env::cli prints_the_version_for_its_only_argument
        PASS [   0.018s] (  3/181) kiana-env::cli prints_the_version_when_more_arguments_follow
        PASS [   0.020s] (  4/181) kiana-env::cli exits_zero_at_the_end_of_stdin
        PASS [   0.014s] (  5/181) kiana-env::cli prints_usage_when_the_token_has_no_value
        PASS [   0.013s] (  6/181) kiana-env::cli prints_usage_when_the_token_is_missing
        PASS [   0.015s] (  7/181) kiana-env::cli prints_usage_without_arguments
        PASS [   0.015s] (  8/181) kiana-env::cli serves_after_extra_arguments_and_finds_the_token_anywhere
        PASS [   0.010s] (  9/181) kiana-env::docs documents_every_operation_the_daemon_dispatches
        PASS [   0.009s] ( 10/181) kiana-env::docs keeps_the_documented_line_counts
        PASS [   0.009s] ( 11/181) kiana-env::docs keeps_the_upstream_documents_verbatim
        PASS [   0.017s] ( 12/181) kiana-env::cli treats_a_partial_length_header_as_a_clean_end
        PASS [   0.024s] ( 13/181) kiana-env::exec a_command_killed_by_a_signal_reports_128_plus_the_signal
        PASS [   0.023s] ( 14/181) kiana-env::exec a_spill_below_the_threshold_leaves_no_file
        PASS [   0.032s] ( 15/181) kiana-env::exec a_large_stdout_arrives_in_order
        PASS [   0.028s] ( 16/181) kiana-env::exec a_string_command_runs_through_the_shell
        PASS [   0.024s] ( 17/181) kiana-env::exec a_window_without_skips_delivers_each_stream_apart
        PASS [   0.024s] ( 18/181) kiana-env::exec an_immediate_cancel_settles_as_aborted
        PASS [   0.021s] ( 19/181) kiana-env::exec events_carry_the_request_id
        PASS [   0.030s] ( 20/181) kiana-env::exec environment_and_inherit_env_follow_node
        PASS [   0.022s] ( 21/181) kiana-env::exec ignores_a_window_that_is_not_an_object
        PASS [   0.019s] ( 22/181) kiana-env::exec reports_the_documented_spawn_errors
        PASS [   0.017s] ( 23/181) kiana-env::exec sends_stdout_and_stderr_apart_with_the_exit_code
        PASS [   0.116s] ( 24/181) kiana-env::exec times_out_and_still_reports_the_spill_path
        PASS [   0.218s] ( 25/181) kiana-env::exec a_kill_cancel_settles_with_the_killed_process_status
        PASS [   0.017s] ( 26/181) kiana-env::protocol a_failed_chunk_write_poisons_the_handle
        PASS [   0.016s] ( 27/181) kiana-env::protocol a_frame_with_no_json_is_the_same_as_an_empty_object
        PASS [   0.104s] ( 28/181) kiana-env::golden replays_the_reference_daemon_session
        PASS [   0.041s] ( 29/181) kiana-env::protocol a_result_with_a_large_payload_keeps_its_bytes
        PASS [   0.017s] ( 30/181) kiana-env::protocol answers_requests_concurrently_and_in_any_order
        PASS [   0.026s] ( 31/181) kiana-env::protocol cancelling_a_list_files_request_stops_it
        PASS [   0.321s] ( 32/181) kiana-env::exec times_out_a_command_that_produces_no_output
        PASS [   0.019s] ( 33/181) kiana-env::protocol close_of_an_unknown_handle_succeeds
        PASS [   0.054s] ( 34/181) kiana-env::protocol cancelling_a_scan_lines_request_stops_it
        PASS [   0.017s] ( 35/181) kiana-env::protocol frame_length_limits_end_the_connection
        PASS [   0.015s] ( 36/181) kiana-env::protocol handles_of_the_kind_mismatch_report_ebadf
        PASS [   0.013s] ( 37/181) kiana-env::protocol handshake_then_hello_reports_the_machine
        PASS [   0.016s] ( 38/181) kiana-env::protocol ignores_unsolicited_cancels_and_other_frame_types
        PASS [   0.021s] ( 39/181) kiana-env::protocol json_length_beyond_the_frame_ends_the_connection
        PASS [   0.023s] ( 40/181) kiana-env::protocol list_files_lists_the_tree
        PASS [   0.015s] ( 41/181) kiana-env::protocol lstat_reports_info_and_missing_paths
        PASS [   0.018s] ( 42/181) kiana-env::protocol mkdir_recursive_and_rm_follow_node
        PASS [   0.018s] ( 43/181) kiana-env::protocol mkdtemp_creates_a_random_directory
        PASS [   0.023s] ( 44/181) kiana-env::protocol open_in_read_mode_opens_any_file_like_node
        PASS [   0.023s] ( 45/181) kiana-env::protocol open_reads_regular_files_and_refuses_others
        PASS [   0.578s] ( 46/181) kiana-env::exec transfers_only_about_a_window_of_output_with_exact_counts
        PASS [   0.022s] ( 47/181) kiana-env::protocol open_refuses_a_final_symbolic_link_with_no_follow
        PASS [   0.018s] ( 48/181) kiana-env::protocol opendir_and_readdir_page_entries
        PASS [   0.017s] ( 49/181) kiana-env::protocol readdir_reports_names_that_are_not_utf8_like_node
        PASS [   0.019s] ( 50/181) kiana-env::protocol rejects_unknown_and_malformed_operations
        PASS [   0.021s] ( 51/181) kiana-env::protocol realpath_resolves_links
        PASS [   0.022s] ( 52/181) kiana-env::protocol scan_lines_measures_the_selection
        PASS [   0.032s] ( 53/181) kiana-env::protocol truncate_fsync_and_rename_behave_like_node
        PASS [   0.020s] ( 54/181) kiana-env::protocol write_creates_parents_and_can_keep_a_handle
        PASS [   0.016s] ( 55/181) kiana-env::pty rejects_writes_to_a_terminal_that_does_not_exist
        PASS [   0.015s] ( 56/181) kiana-env::pty requires_a_working_directory_and_terminal_size
        PASS [   0.013s] ( 57/181) kiana-env::pty unix::a_terminal_request_that_is_cancelled_before_it_starts_is_aborted
        PASS [   0.021s] ( 58/181) kiana-env::pty unix::delivers_raw_bytes_not_decoded_text
        PASS [   0.021s] ( 59/181) kiana-env::pty unix::fails_to_open_in_a_missing_directory
        PASS [   0.070s] ( 60/181) kiana-env::pty unix::delivers_input_in_arrival_order_at_full_speed
        PASS [   0.020s] ( 61/181) kiana-env::pty unix::kills_the_program_on_close
        PASS [   0.018s] ( 62/181) kiana-env::pty unix::output_events_carry_the_request_id
        PASS [   0.040s] ( 63/181) kiana-env::pty unix::reports_the_job_in_the_foreground_not_the_shell_at_its_prompt
        PASS [   0.027s] ( 64/181) kiana-env::pty unix::runs_a_program_with_input_resizing_and_its_exit_code
        PASS [   0.028s] ( 65/181) kiana-env::pty unix::runs_the_shell_as_a_login_shell_without_argv
        PASS [   0.023s] ( 66/181) kiana-env::version env_version_matches_npm_package
        PASS [   0.184s] ( 67/181) kiana-env::pty unix::keeps_input_in_order
        PASS [   0.017s] ( 68/181) kiana-env::watch a_directory_budget_reports_an_error
        PASS [   0.174s] ( 69/181) kiana-env::watch a_target_that_is_a_file_is_watched_directly
        PASS [   0.016s] ( 70/181) kiana-env::watch an_unreadable_target_reports_an_error
        PASS [   0.217s] ( 71/181) kiana-env::watch a_missing_target_waits_to_be_created
        PASS [   0.118s] ( 72/181) kiana-env::watch events_of_a_watch_request_carry_its_id
        PASS [   0.220s] ( 73/181) kiana-env::watch exclude_hidden_and_names_are_honoured
        PASS [   0.218s] ( 74/181) kiana-env::watch polling_mode_scans_on_its_interval
        PASS [   0.216s] ( 75/181) kiana-env::watch removing_a_watched_file_is_a_change
        PASS [   0.124s] ( 76/181) kiana-env::watch reports_changes_and_finishes_with_an_empty_result_when_cancelled
        PASS [   0.115s] ( 77/181) kiana-env::watch requires_targets
        PASS [   0.008s] ( 78/181) kiana-env::bin/kiana-env decode::tests::drops_only_a_leading_mark_and_never_sniffs_utf16
        PASS [   0.008s] ( 79/181) kiana-env::bin/kiana-env decode::tests::keeps_a_feff_that_does_not_start_the_stream
        PASS [   0.010s] ( 80/181) kiana-env::bin/kiana-env decode::tests::replaces_an_incomplete_sequence_once
        PASS [   0.010s] ( 81/181) kiana-env::bin/kiana-env errors::tests::a_two_path_error_names_both_paths
        PASS [   0.009s] ( 82/181) kiana-env::bin/kiana-env errors::tests::describes_every_libuv_code_verbatim
        PASS [   0.009s] ( 83/181) kiana-env::bin/kiana-env errors::tests::extra_fields_merge_into_the_object_only
        PASS [   0.010s] ( 84/181) kiana-env::bin/kiana-env errors::tests::json_has_code_and_message_and_details
        PASS [   0.009s] ( 85/181) kiana-env::bin/kiana-env errors::tests::unknown_codes_lowercase_the_os_text_without_the_error_number
        PASS [   0.008s] ( 86/181) kiana-env::bin/kiana-env exec::exec_tests::a_bad_argv_element_drops_the_whole_argv
        PASS [   0.216s] ( 87/181) kiana-env::watch reports_only_changes_inside_the_targets
        PASS [   0.009s] ( 88/181) kiana-env::bin/kiana-env exec::exec_tests::a_fractional_timeout_is_seconds_in_floating_point
        PASS [   0.008s] ( 89/181) kiana-env::bin/kiana-env exec::exec_tests::a_spill_in_a_missing_tmpdir_records_the_failure
        PASS [   0.009s] ( 90/181) kiana-env::bin/kiana-env exec::exec_tests::a_spill_below_both_thresholds_keeps_a_prefix_only
        PASS [   0.009s] ( 91/181) kiana-env::bin/kiana-env exec::exec_tests::a_spill_needs_both_thresholds
        PASS [   0.009s] ( 92/181) kiana-env::bin/kiana-env exec::exec_tests::a_spill_starts_once_a_threshold_is_crossed_and_writes_everything_after
        PASS [   0.008s] ( 93/181) kiana-env::bin/kiana-env exec::exec_tests::cancel_sets_the_flag_and_forwards_the_message
        PASS [   0.008s] ( 94/181) kiana-env::bin/kiana-env exec::exec_tests::invalid_timeouts_are_einval_instead_of_panicking
        PASS [   0.010s] ( 95/181) kiana-env::bin/kiana-env exec::exec_tests::output_frames_carry_the_stream_and_optional_skipped_counts
        PASS [   0.011s] ( 96/181) kiana-env::bin/kiana-env exec::exec_tests::requests_take_the_documented_defaults
        PASS [   0.009s] ( 97/181) kiana-env::bin/kiana-env exec::exec_tests::uuids_are_version_four_and_lowercase_hex
        PASS [   0.009s] ( 98/181) kiana-env::bin/kiana-env frame::tests::a_json_length_past_the_frame_is_an_error
        PASS [   0.010s] ( 99/181) kiana-env::bin/kiana-env frame::tests::a_partial_header_is_a_clean_end
        PASS [   0.009s] (100/181) kiana-env::bin/kiana-env frame::tests::a_short_body_is_an_error_not_an_end
        PASS [   0.009s] (101/181) kiana-env::bin/kiana-env frame::tests::frame_constants_match_the_protocol_document
        PASS [   0.011s] (102/181) kiana-env::bin/kiana-env frame::tests::out_of_range_lengths_are_errors
        PASS [   0.011s] (103/181) kiana-env::bin/kiana-env frame::tests::round_trips_json_and_payload
        PASS [   0.076s] (104/181) kiana-env::bin/kiana-env frame::tests::a_frame_too_large_to_write_is_refused_but_the_limit_is_inclusive
        PASS [   0.011s] (105/181) kiana-env::bin/kiana-env frame::tests::unparseable_json_becomes_null_and_zero_length_is_an_empty_object
        PASS [   0.009s] (106/181) kiana-env::bin/kiana-env frame::tests::write_frame_flushes_and_encodes_big_endian_headers
        PASS [   0.011s] (107/181) kiana-env::bin/kiana-env fs::tests::dir_entry_carries_raw_bytes_of_a_name_that_is_not_utf8
        PASS [   0.011s] (108/181) kiana-env::bin/kiana-env fs::tests::dir_entry_reports_lstat_failures_and_raw_names
        PASS [   0.011s] (109/181) kiana-env::bin/kiana-env fs::tests::info_names_the_file_and_a_root_has_no_name
        PASS [   0.015s] (110/181) kiana-env::bin/kiana-env fs::tests::lstat_and_realpath_name_their_syscalls
        PASS [   0.012s] (111/181) kiana-env::bin/kiana-env fs::tests::mkdir_recursive_accepts_directories_and_refuses_files
        PASS [   0.011s] (112/181) kiana-env::bin/kiana-env fs::tests::mkdir_recursive_returns_the_original_error_at_the_root
        PASS [   0.012s] (113/181) kiana-env::bin/kiana-env fs::tests::mkdtemp_appends_the_template_to_the_reported_path
        PASS [   0.012s] (114/181) kiana-env::bin/kiana-env fs::tests::open_reader_refuses_a_final_symbolic_link_with_no_follow
        PASS [   0.013s] (115/181) kiana-env::bin/kiana-env fs::tests::open_reader_rejects_directories_and_irregular_files
        PASS [   0.011s] (116/181) kiana-env::bin/kiana-env fs::tests::pread_stops_at_the_end_and_read_makes_one_call
        PASS [   0.012s] (117/181) kiana-env::bin/kiana-env fs::tests::rename_names_both_paths
        PASS [   0.012s] (118/181) kiana-env::bin/kiana-env fs::tests::rm_follows_node
        PASS [   0.009s] (119/181) kiana-env::bin/kiana-env fs::tests::truncate_errors_name_ftruncate
        PASS [   0.026s] (120/181) kiana-env::bin/kiana-env fs::tests::truncate_and_fsync_never_create_a_file
        PASS [   0.010s] (121/181) kiana-env::bin/kiana-env fs::tests::write_creates_parents_and_reports_the_failing_syscall
        PASS [   0.012s] (122/181) kiana-env::bin/kiana-env list::tests::fails_on_missing_roots_files_and_aborts
        PASS [   0.015s] (123/181) kiana-env::bin/kiana-env list::tests::lists_files_and_directories_depth_first_in_name_order
        PASS [   0.013s] (124/181) kiana-env::bin/kiana-env list::tests::lists_symbolic_links_without_following_them
        PASS [   0.016s] (125/181) kiana-env::bin/kiana-env list::tests::stops_at_bounds_with_truncated
        PASS [   0.012s] (126/181) kiana-env::bin/kiana-env main_tests::a_cancelled_control_stops_the_scan
        PASS [   0.012s] (127/181) kiana-env::bin/kiana-env main_tests::events_carry_the_request_id_and_scan_lines_rejects_empty_ranges
        PASS [   0.018s] (128/181) kiana-env::bin/kiana-env main_tests::handles_start_at_one_and_file_handles_report_a_kind_mismatch
        PASS [   0.013s] (129/181) kiana-env::bin/kiana-env main_tests::heartbeat_clock_is_monotonic
        PASS [   0.013s] (130/181) kiana-env::bin/kiana-env main_tests::poisoned_request_registry_recovers_and_bounds_in_flight_requests
        PASS [   0.012s] (131/181) kiana-env::bin/kiana-env main_tests::request_helpers_report_the_field_names
        PASS [   0.010s] (132/181) kiana-env::bin/kiana-env main_tests::serving_constants_match_the_documented_values
        PASS [   0.011s] (133/181) kiana-env::bin/kiana-env main_tests::the_version_comes_from_the_build_script
        PASS [   0.063s] (134/181) kiana-env::bin/kiana-env output::tests::close_wakes_a_waiting_writer
        PASS [   0.069s] (135/181) kiana-env::bin/kiana-env output::tests::control_frames_go_before_queued_bulk_output
        PASS [   0.022s] (136/181) kiana-env::bin/kiana-env output::tests::run_drains_control_and_bulk_in_order_and_decrements_unsent
        PASS [   0.010s] (137/181) kiana-env::bin/kiana-env output::tests::wait_for_room_stops_when_the_flag_is_set
        PASS [   0.009s] (138/181) kiana-env::bin/kiana-env pty::tests::a_registered_terminal_is_found_and_a_write_reaches_its_channel
        PASS [   0.008s] (139/181) kiana-env::bin/kiana-env pty::tests::a_request_defaults_to_the_users_shell_and_inherited_environment
        PASS [   0.010s] (140/181) kiana-env::bin/kiana-env pty::tests::a_request_needs_a_working_directory
        PASS [   0.008s] (141/181) kiana-env::bin/kiana-env pty::tests::a_request_takes_argv_and_keeps_non_string_environment_values
        PASS [   0.009s] (142/181) kiana-env::bin/kiana-env pty::tests::argv_must_be_a_non_empty_array_of_strings
        PASS [   0.009s] (143/181) kiana-env::bin/kiana-env pty::tests::console_operations_reject_missing_and_unknown_targets
        PASS [   0.011s] (144/181) kiana-env::bin/kiana-env pty::tests::resize_reports_ioctl_on_pty_and_foreground_reports_tcgetpgrp
        PASS [   0.009s] (145/181) kiana-env::bin/kiana-env pty::tests::sizes_are_checked_against_the_terminal_bounds
        PASS [   0.012s] (146/181) kiana-env::bin/kiana-env pty::tests::the_target_is_truncated_to_the_wide_of_a_terminal_id
        PASS [   0.012s] (147/181) kiana-env::bin/kiana-env pty::tests::the_terminal_constants_match_the_spec
        PASS [   0.009s] (148/181) kiana-env::bin/kiana-env pty::tests::writing_to_a_terminal_whose_program_ended_reports_ebadf
        PASS [   0.008s] (149/181) kiana-env::bin/kiana-env scan::tests::locates_and_measures_lines_like_whole_file_decoding
        PASS [   0.011s] (150/181) kiana-env::bin/kiana-env sys::tests::a_synthetic_code_names_its_error
        PASS [   0.009s] (151/181) kiana-env::bin/kiana-env sys::tests::cwd_is_the_process_directory_not_a_dot
        PASS [   0.008s] (152/181) kiana-env::bin/kiana-env sys::tests::path_exists_follows_links
        PASS [   0.013s] (153/181) kiana-env::bin/kiana-env sys::tests::random_bytes_are_sixteen_and_differ_between_calls
        PASS [   0.016s] (154/181) kiana-env::bin/kiana-env sys::unix::tests::exit_code_is_the_code_or_128_plus_the_signal
        PASS [   0.010s] (155/181) kiana-env::bin/kiana-env sys::unix::tests::mkdtemp_creates_a_directory_with_six_random_characters
        PASS [   0.213s] (156/181) kiana-env::bin/kiana-env output::tests::wait_for_room_returns_once_the_bulk_bytes_are_written
        PASS [   0.010s] (157/181) kiana-env::bin/kiana-env sys::unix::tests::names_every_libuv_error_and_unknown_otherwise
        PASS [   0.009s] (158/181) kiana-env::bin/kiana-env sys::unix::tests::open_modes_follow_node
        PASS [   0.008s] (159/181) kiana-env::bin/kiana-env sys::unix::tests::reader_errors_become_symlink_for_a_final_link
        PASS [   0.008s] (160/181) kiana-env::bin/kiana-env sys::unix::tests::resolve_program_and_raw_name_leave_them_to_execvp
        PASS [   0.009s] (161/181) kiana-env::bin/kiana-env sys::unix::tests::shell_config_prefers_an_existing_path_then_bash_then_sh
        PASS [   0.008s] (162/181) kiana-env::bin/kiana-env sys::unix::tests::tmpdir_falls_back_through_the_environment_and_drops_one_trailing_slash
        PASS [   0.007s] (163/181) kiana-env::bin/kiana-env watch::tests::a_watcher_with_only_pure_fields_can_be_built
        PASS [   0.008s] (164/181) kiana-env::bin/kiana-env watch::tests::entries_zero_the_timestamp_of_a_directory
        PASS [   0.010s] (165/181) kiana-env::bin/kiana-env watch::tests::ancestors_are_nearest_first_and_exclude_the_path_itself
        PASS [   0.010s] (166/181) kiana-env::bin/kiana-env watch::tests::modes_are_named_as_the_protocol_says
        PASS [   0.011s] (167/181) kiana-env::bin/kiana-env watch::tests::exclusions_cover_hidden_names_and_the_named_set
        PASS [   0.010s] (168/181) kiana-env::bin/kiana-env watch::tests::parse_targets_defaults_and_rejects
        PASS [   0.011s] (169/181) kiana-env::bin/kiana-env watch::tests::scan_errors_map_to_the_documented_failures
        PASS [   0.009s] (170/181) kiana-env::bin/kiana-env watch::tests::separators_and_containment_follow_the_platform
        PASS [   0.009s] (171/181) kiana-env::bin/kiana-env watch::tests::sorting_is_by_utf16_code_units
        PASS [   0.008s] (172/181) kiana-env::bin/kiana-env window::parsing_tests::a_window_needs_all_four_fields_and_keeps_fractions
        PASS [   0.009s] (173/181) kiana-env::bin/kiana-env window::parsing_tests::fractional_milliseconds_clamp_negative_intervals_and_a_slow_rate
        PASS [   0.008s] (174/181) kiana-env::bin/kiana-env window::pending_tests::a_skip_collapses_the_segments_into_one_event_with_counts
        PASS [   0.009s] (175/181) kiana-env::bin/kiana-env window::pending_tests::an_empty_push_is_ignored_and_segments_merge_per_stream
        PASS [   0.009s] (176/181) kiana-env::bin/kiana-env window::pending_tests::take_resets_the_counters_and_paces_the_next_send
        PASS [   0.008s] (177/181) kiana-env::bin/kiana-env window::pending_tests::trimming_never_splits_a_character
        PASS [   0.010s] (178/181) kiana-env::bin/kiana-env window::tests::counts_everything_and_keeps_more_than_the_window_after_a_skip
        PASS [   0.010s] (179/181) kiana-env::bin/kiana-env window::tests::delivers_streams_apart_without_skips
        PASS [   5.017s] (180/181) kiana-env::protocol a_ping_frame_is_sent_every_five_seconds
        PASS [  30.016s] (181/181) kiana-env::protocol exits_after_thirty_seconds_without_stdin_bytes
────────────
     Summary [  30.481s] 181 tests run: 181 passed, 4 skipped
```

### 7. `git status --short -- crates/kiana-env/src/`

退出码为 0。

```text
 M crates/kiana-env/src/exec.rs
 M crates/kiana-env/src/main.rs
 M crates/kiana-env/src/output.rs
 D crates/kiana-env/src/pty.rs
 M crates/kiana-env/src/sys/unix.rs
 M crates/kiana-env/src/sys/windows.rs
 D crates/kiana-env/src/watch.rs
?? crates/kiana-env/src/dispatch.rs
?? crates/kiana-env/src/main_tests.rs
?? crates/kiana-env/src/pty/
?? crates/kiana-env/src/session_loop.rs
?? crates/kiana-env/src/watch/
```
