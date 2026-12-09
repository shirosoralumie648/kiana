# W3-S5 实施与验收报告

已完成 `kiana-env` 的 `watch` 和 `pty` 目录模块拆分。生产模块最长 574 行，格式检查与 Linux 全目标编译检查通过。Clippy 的 7 条文档缩进诊断均可在拆分前复现，降级命令退出码为 `0`。Nextest 共运行 185 项，183 项通过，2 项失败，0 项跳过。两项失败都在拆分前复现，`watch` 和 `pty` 的 43 项单元与集成测试全部通过。

## 模块拆分

| 文件 | 行数 | 职责 |
| --- | ---: | --- |
| `watch/mod.rs` | 574 | 请求入口、参数、共享状态和平台选择 |
| `watch/native.rs` | 214 | 原生监视器安装、事件处理和轮询回退 |
| `watch/scan.rs` | 306 | 目录遍历、快照、差异比较和变更上报 |
| `watch/tests.rs` | 223 | 原有监视单元测试 |
| `pty/mod.rs` | 510 | PTY 请求与控制入口、Unix 执行和非 Unix 降级 |
| `pty/unix.rs` | 300 | Unix 伪终端系统调用 |
| `pty/tests.rs` | 292 | 原有 PTY 单元测试 |

用拆分开始前保存的源文件复核了 `watch` 的 57 个定义、`pty` 的 42 个定义及其平台谓词。现有入口、测试名称和平台分支均已保留。`watch` 为跨文件调用最小化调整了四个固有方法的可见性。`pty` 保留原有的 6 处 `PoisonError::into_inner` 调用，包括工作区已有的修复。测试移到独立文件后，按格式检查要求调整了缩进和换行，其中一处单参数调用去掉了可选尾逗号。

拆分前后比对确认，`kiana-env` 的其他文件及 `Cargo.toml`、`Cargo.lock` 与任务开始时一致。下方 Git 状态中的 `exec.rs`、`main.rs`、`output.rs`、`sys/unix.rs` 和 `sys/windows.rs` 改动均在任务开始前已存在。Git 操作均为只读。

## 验收命令原始输出

以下按任务书顺序列出实测命令，合并记录标准输出与标准错误。首轮编译提示 `scan.rs` 缺少 `Entry` 导入，补齐后编译检查通过。此处收录修复后源码的各项输出。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

### 文件行数

`wc -l crates/kiana-env/src/watch/*.rs crates/kiana-env/src/pty/*.rs`

退出码为 `0`。

```text
   574 crates/kiana-env/src/watch/mod.rs
   214 crates/kiana-env/src/watch/native.rs
   306 crates/kiana-env/src/watch/scan.rs
   223 crates/kiana-env/src/watch/tests.rs
   510 crates/kiana-env/src/pty/mod.rs
   292 crates/kiana-env/src/pty/tests.rs
   300 crates/kiana-env/src/pty/unix.rs
  2419 总计
```

### 格式检查

`cargo fmt --check -p kiana-env`

退出码为 `0`。标准输出与标准错误均为空。

```text
```

### 编译检查

`cargo check -p kiana-env --all-targets`

退出码为 `0`。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-env v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 3m 45s
```

### Clippy

`cargo clippy -p kiana-env --no-deps -- -D warnings || cargo clippy -p kiana-env --no-deps`

严格模式退出码为 `101`，含 7 条 `doc_lazy_continuation` 诊断。降级命令退出码为 `0`。

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-env v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env)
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

error: doc list item without indentation
   --> crates/kiana-env/src/main.rs:195:5
    |
195 | /// `controls`、`groups`、`terminals` 各自独立，持有其中任何一个时都不会再去拿句柄锁。
    |     ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
195 | ///    `controls`、`groups`、`terminals` 各自独立，持有其中任何一个时都不会再去拿句柄锁。
    |     +++

error: could not compile `kiana-env` (bin "kiana-env") due to 7 previous errors
    Blocking waiting for file lock on build directory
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

warning: doc list item without indentation
   --> crates/kiana-env/src/main.rs:195:5
    |
195 | /// `controls`、`groups`、`terminals` 各自独立，持有其中任何一个时都不会再去拿句柄锁。
    |     ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
195 | ///    `controls`、`groups`、`terminals` 各自独立，持有其中任何一个时都不会再去拿句柄锁。
    |     +++

warning: `kiana-env` (bin "kiana-env") generated 7 warnings
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 19.63s
```

### Nextest

`cargo nextest run -p kiana-env --test-threads 4`

退出码为 `100`。

```text
    Blocking waiting for file lock on build directory
   Compiling crossbeam-utils v0.8.23
   Compiling regex-syntax v0.8.11
   Compiling inotify v0.11.5
   Compiling notify-types v2.1.0
   Compiling mio v1.2.4
   Compiling kiana-env v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env)
   Compiling notify v8.2.1
   Compiling crossbeam-epoch v0.9.21
   Compiling serde_json v1.0.154
   Compiling crossbeam-deque v0.8.8
   Compiling regex-automata v0.4.18
   Compiling globset v0.4.20
   Compiling ignore v0.4.33
    Finished `test` profile [unoptimized] target(s) in 16.25s
────────────
 Nextest run ID 5f54455b-9ddc-493f-8dde-f93cb7d41c87 with nextest profile: default
    Starting 185 tests across 9 binaries
        PASS [   0.014s] (  1/185) kiana-env::cli prints_usage_for_an_unknown_command
        PASS [   0.015s] (  2/185) kiana-env::cli prints_the_version_for_its_only_argument
        PASS [   0.015s] (  3/185) kiana-env::cli exits_zero_at_the_end_of_stdin
        PASS [   0.016s] (  4/185) kiana-env::cli prints_the_version_when_more_arguments_follow
        PASS [   0.015s] (  5/185) kiana-env::cli prints_usage_without_arguments
        PASS [   0.015s] (  6/185) kiana-env::cli prints_usage_when_the_token_is_missing
        PASS [   0.017s] (  7/185) kiana-env::cli prints_usage_when_the_token_has_no_value
        PASS [   0.019s] (  8/185) kiana-env::cli serves_after_extra_arguments_and_finds_the_token_anywhere
        PASS [   0.008s] (  9/185) kiana-env::docs keeps_the_documented_line_counts
        PASS [   0.011s] ( 10/185) kiana-env::docs documents_every_operation_the_daemon_dispatches
        PASS [   0.009s] ( 11/185) kiana-env::docs keeps_the_upstream_documents_verbatim
        PASS [   0.018s] ( 12/185) kiana-env::cli treats_a_partial_length_header_as_a_clean_end
        PASS [   0.024s] ( 13/185) kiana-env::exec a_command_killed_by_a_signal_reports_128_plus_the_signal
        PASS [   0.021s] ( 14/185) kiana-env::exec a_spill_below_the_threshold_leaves_no_file
        PASS [   0.033s] ( 15/185) kiana-env::exec a_large_stdout_arrives_in_order
        PASS [   0.018s] ( 16/185) kiana-env::exec a_string_command_runs_through_the_shell
        PASS [   0.017s] ( 17/185) kiana-env::exec a_window_without_skips_delivers_each_stream_apart
        PASS [   0.015s] ( 18/185) kiana-env::exec an_immediate_cancel_settles_as_aborted
        PASS [   0.019s] ( 19/185) kiana-env::exec environment_and_inherit_env_follow_node
        PASS [   0.015s] ( 20/185) kiana-env::exec events_carry_the_request_id
        PASS [   0.016s] ( 21/185) kiana-env::exec ignores_a_window_that_is_not_an_object
        PASS [   0.017s] ( 22/185) kiana-env::exec sends_stdout_and_stderr_apart_with_the_exit_code
        PASS [   0.018s] ( 23/185) kiana-env::exec reports_the_documented_spawn_errors
        PASS [   0.121s] ( 24/185) kiana-env::exec times_out_and_still_reports_the_spill_path
        PASS [   0.213s] ( 25/185) kiana-env::exec a_kill_cancel_settles_with_the_killed_process_status
        PASS [   0.016s] ( 26/185) kiana-env::protocol a_failed_chunk_write_poisons_the_handle
        PASS [   0.017s] ( 27/185) kiana-env::protocol a_frame_with_no_json_is_the_same_as_an_empty_object
        PASS [   0.106s] ( 28/185) kiana-env::golden replays_the_reference_daemon_session
        PASS [   0.046s] ( 29/185) kiana-env::protocol a_result_with_a_large_payload_keeps_its_bytes
        PASS [   0.024s] ( 30/185) kiana-env::protocol answers_requests_concurrently_and_in_any_order
        PASS [   0.321s] ( 31/185) kiana-env::exec times_out_a_command_that_produces_no_output
        PASS [   0.028s] ( 32/185) kiana-env::protocol cancelling_a_list_files_request_stops_it
        PASS [   0.020s] ( 33/185) kiana-env::protocol close_of_an_unknown_handle_succeeds
        PASS [   0.063s] ( 34/185) kiana-env::protocol cancelling_a_scan_lines_request_stops_it
        PASS [   0.022s] ( 35/185) kiana-env::protocol frame_length_limits_end_the_connection
        PASS [   0.017s] ( 36/185) kiana-env::protocol handles_of_the_kind_mismatch_report_ebadf
        PASS [   0.016s] ( 37/185) kiana-env::protocol handshake_then_hello_reports_the_machine
        PASS [   0.018s] ( 38/185) kiana-env::protocol ignores_unsolicited_cancels_and_other_frame_types
        PASS [   0.021s] ( 39/185) kiana-env::protocol json_length_beyond_the_frame_ends_the_connection
        PASS [   0.028s] ( 40/185) kiana-env::protocol list_files_lists_the_tree
        PASS [   0.021s] ( 41/185) kiana-env::protocol lstat_reports_info_and_missing_paths
        PASS [   0.021s] ( 42/185) kiana-env::protocol mkdir_recursive_and_rm_follow_node
        PASS [   0.017s] ( 43/185) kiana-env::protocol mkdtemp_creates_a_random_directory
        PASS [   0.556s] ( 44/185) kiana-env::exec transfers_only_about_a_window_of_output_with_exact_counts
        PASS [   0.014s] ( 45/185) kiana-env::protocol open_in_read_mode_opens_any_file_like_node
        PASS [   0.016s] ( 46/185) kiana-env::protocol open_reads_regular_files_and_refuses_others
        PASS [   0.015s] ( 47/185) kiana-env::protocol open_refuses_a_final_symbolic_link_with_no_follow
        PASS [   0.017s] ( 48/185) kiana-env::protocol opendir_and_readdir_page_entries
        PASS [   0.018s] ( 49/185) kiana-env::protocol readdir_reports_names_that_are_not_utf8_like_node
        PASS [   0.023s] ( 50/185) kiana-env::protocol realpath_resolves_links
        PASS [   0.019s] ( 51/185) kiana-env::protocol rejects_unknown_and_malformed_operations
        PASS [   0.018s] ( 52/185) kiana-env::protocol scan_lines_measures_the_selection
        PASS [   0.024s] ( 53/185) kiana-env::protocol truncate_fsync_and_rename_behave_like_node
        PASS [   0.017s] ( 54/185) kiana-env::protocol write_creates_parents_and_can_keep_a_handle
        PASS [   0.017s] ( 55/185) kiana-env::pty rejects_writes_to_a_terminal_that_does_not_exist
        PASS [   0.016s] ( 56/185) kiana-env::pty requires_a_working_directory_and_terminal_size
        PASS [   0.015s] ( 57/185) kiana-env::pty unix::a_terminal_request_that_is_cancelled_before_it_starts_is_aborted
        PASS [   0.073s] ( 58/185) kiana-env::pty unix::delivers_input_in_arrival_order_at_full_speed
        PASS [   0.019s] ( 59/185) kiana-env::pty unix::delivers_raw_bytes_not_decoded_text
        PASS [   0.015s] ( 60/185) kiana-env::pty unix::fails_to_open_in_a_missing_directory
        PASS [   0.185s] ( 61/185) kiana-env::pty unix::keeps_input_in_order
        PASS [   0.025s] ( 62/185) kiana-env::pty unix::kills_the_program_on_close
        PASS [   0.026s] ( 63/185) kiana-env::pty unix::output_events_carry_the_request_id
        PASS [   0.046s] ( 64/185) kiana-env::pty unix::reports_the_job_in_the_foreground_not_the_shell_at_its_prompt
        PASS [   0.023s] ( 65/185) kiana-env::pty unix::runs_a_program_with_input_resizing_and_its_exit_code
        PASS [   0.030s] ( 66/185) kiana-env::pty unix::runs_the_shell_as_a_login_shell_without_argv
        PASS [   0.025s] ( 67/185) kiana-env::version env_version_matches_npm_package
        PASS [   0.020s] ( 68/185) kiana-env::watch a_directory_budget_reports_an_error
        PASS [   0.224s] ( 69/185) kiana-env::watch a_missing_target_waits_to_be_created
        PASS [   0.168s] ( 70/185) kiana-env::watch a_target_that_is_a_file_is_watched_directly
        PASS [   0.016s] ( 71/185) kiana-env::watch an_unreadable_target_reports_an_error
        PASS [   0.115s] ( 72/185) kiana-env::watch events_of_a_watch_request_carry_its_id
        PASS [   1.265s] ( 73/185) kiana-env::protocol refuses_more_than_4096_open_handles
        PASS [   0.216s] ( 74/185) kiana-env::watch exclude_hidden_and_names_are_honoured
        PASS [   0.216s] ( 75/185) kiana-env::watch polling_mode_scans_on_its_interval
        PASS [   0.220s] ( 76/185) kiana-env::watch removing_a_watched_file_is_a_change
        PASS [   0.226s] ( 77/185) kiana-env::watch reports_changes_and_finishes_with_an_empty_result_when_cancelled
        PASS [   0.219s] ( 78/185) kiana-env::watch reports_only_changes_inside_the_targets
        PASS [   0.012s] ( 79/185) kiana-env::bin/kiana-env decode::tests::drops_only_a_leading_mark_and_never_sniffs_utf16
        PASS [   0.118s] ( 80/185) kiana-env::watch requires_targets
        PASS [   0.009s] ( 81/185) kiana-env::bin/kiana-env decode::tests::keeps_a_feff_that_does_not_start_the_stream
        PASS [   0.010s] ( 82/185) kiana-env::bin/kiana-env decode::tests::replaces_an_incomplete_sequence_once
        PASS [   0.011s] ( 83/185) kiana-env::bin/kiana-env errors::tests::a_two_path_error_names_both_paths
        PASS [   0.008s] ( 84/185) kiana-env::bin/kiana-env errors::tests::describes_every_libuv_code_verbatim
        PASS [   0.008s] ( 85/185) kiana-env::bin/kiana-env errors::tests::extra_fields_merge_into_the_object_only
        PASS [   0.008s] ( 86/185) kiana-env::bin/kiana-env errors::tests::json_has_code_and_message_and_details
        PASS [   0.007s] ( 87/185) kiana-env::bin/kiana-env errors::tests::unknown_codes_lowercase_the_os_text_without_the_error_number
        PASS [   0.007s] ( 88/185) kiana-env::bin/kiana-env exec::exec_tests::a_bad_argv_element_drops_the_whole_argv
        PASS [   0.008s] ( 89/185) kiana-env::bin/kiana-env exec::exec_tests::a_fractional_timeout_is_seconds_in_floating_point
        PASS [   0.008s] ( 90/185) kiana-env::bin/kiana-env exec::exec_tests::a_spill_below_both_thresholds_keeps_a_prefix_only
        PASS [   0.008s] ( 91/185) kiana-env::bin/kiana-env exec::exec_tests::a_spill_in_a_missing_tmpdir_records_the_failure
        PASS [   0.013s] ( 92/185) kiana-env::bin/kiana-env exec::exec_tests::a_spill_needs_both_thresholds
        PASS [   0.017s] ( 93/185) kiana-env::bin/kiana-env exec::exec_tests::a_spill_starts_once_a_threshold_is_crossed_and_writes_everything_after
        PASS [   0.012s] ( 94/185) kiana-env::bin/kiana-env exec::exec_tests::cancel_sets_the_flag_and_forwards_the_message
        PASS [   0.009s] ( 95/185) kiana-env::bin/kiana-env exec::exec_tests::invalid_timeouts_are_einval_instead_of_panicking
        PASS [   0.010s] ( 96/185) kiana-env::bin/kiana-env exec::exec_tests::output_frames_carry_the_stream_and_optional_skipped_counts
        PASS [   0.012s] ( 97/185) kiana-env::bin/kiana-env exec::exec_tests::requests_take_the_documented_defaults
        PASS [   0.010s] ( 98/185) kiana-env::bin/kiana-env exec::exec_tests::uuids_are_version_four_and_lowercase_hex
        PASS [   0.010s] ( 99/185) kiana-env::bin/kiana-env frame::tests::a_json_length_past_the_frame_is_an_error
        PASS [   0.011s] (100/185) kiana-env::bin/kiana-env frame::tests::a_partial_header_is_a_clean_end
        PASS [   0.013s] (101/185) kiana-env::bin/kiana-env frame::tests::a_short_body_is_an_error_not_an_end
        PASS [   0.013s] (102/185) kiana-env::bin/kiana-env frame::tests::frame_constants_match_the_protocol_document
        PASS [   0.012s] (103/185) kiana-env::bin/kiana-env frame::tests::out_of_range_lengths_are_errors
        PASS [   0.012s] (104/185) kiana-env::bin/kiana-env frame::tests::round_trips_json_and_payload
        PASS [   0.010s] (105/185) kiana-env::bin/kiana-env frame::tests::unparseable_json_becomes_null_and_zero_length_is_an_empty_object
        PASS [   0.086s] (106/185) kiana-env::bin/kiana-env frame::tests::a_frame_too_large_to_write_is_refused_but_the_limit_is_inclusive
        PASS [   0.012s] (107/185) kiana-env::bin/kiana-env frame::tests::write_frame_flushes_and_encodes_big_endian_headers
        PASS [   0.013s] (108/185) kiana-env::bin/kiana-env fs::tests::dir_entry_carries_raw_bytes_of_a_name_that_is_not_utf8
        PASS [   0.011s] (109/185) kiana-env::bin/kiana-env fs::tests::dir_entry_reports_lstat_failures_and_raw_names
        PASS [   0.013s] (110/185) kiana-env::bin/kiana-env fs::tests::info_names_the_file_and_a_root_has_no_name
        PASS [   0.011s] (111/185) kiana-env::bin/kiana-env fs::tests::lstat_and_realpath_name_their_syscalls
        PASS [   0.012s] (112/185) kiana-env::bin/kiana-env fs::tests::mkdir_recursive_accepts_directories_and_refuses_files
        PASS [   0.012s] (113/185) kiana-env::bin/kiana-env fs::tests::mkdir_recursive_returns_the_original_error_at_the_root
        PASS [   0.009s] (114/185) kiana-env::bin/kiana-env fs::tests::mkdtemp_appends_the_template_to_the_reported_path
        PASS [   0.009s] (115/185) kiana-env::bin/kiana-env fs::tests::open_reader_refuses_a_final_symbolic_link_with_no_follow
        PASS [   0.008s] (116/185) kiana-env::bin/kiana-env fs::tests::open_reader_rejects_directories_and_irregular_files
        PASS [   0.008s] (117/185) kiana-env::bin/kiana-env fs::tests::rename_names_both_paths
        PASS [   0.009s] (118/185) kiana-env::bin/kiana-env fs::tests::pread_stops_at_the_end_and_read_makes_one_call
        PASS [   0.009s] (119/185) kiana-env::bin/kiana-env fs::tests::rm_follows_node
        PASS [   0.008s] (120/185) kiana-env::bin/kiana-env fs::tests::truncate_errors_name_ftruncate
        PASS [   0.010s] (121/185) kiana-env::bin/kiana-env fs::tests::write_creates_parents_and_reports_the_failing_syscall
        PASS [   0.039s] (122/185) kiana-env::bin/kiana-env fs::tests::truncate_and_fsync_never_create_a_file
        PASS [   0.013s] (123/185) kiana-env::bin/kiana-env list::tests::fails_on_missing_roots_files_and_aborts
        PASS [   0.016s] (124/185) kiana-env::bin/kiana-env list::tests::lists_symbolic_links_without_following_them
        PASS [   0.020s] (125/185) kiana-env::bin/kiana-env list::tests::lists_files_and_directories_depth_first_in_name_order
        FAIL [   0.013s] (126/185) kiana-env::bin/kiana-env list::tests::skips_what_git_ignores_only_in_work_trees
  stdout ───

    running 1 test
    test list::tests::skips_what_git_ignores_only_in_work_trees ... FAILED

    failures:

    failures:
        list::tests::skips_what_git_ignores_only_in_work_trees

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 103 filtered out; finished in 0.01s

  stderr ───

    thread 'list::tests::skips_what_git_ignores_only_in_work_trees' (4576) panicked at crates/kiana-env/src/list.rs:386:9:
    assertion failed: entries.contains(&"f out/x.js".to_string())
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.016s] (127/185) kiana-env::bin/kiana-env list::tests::stops_at_bounds_with_truncated
        PASS [   0.009s] (128/185) kiana-env::bin/kiana-env main_tests::a_cancelled_control_stops_the_scan
        PASS [   0.008s] (129/185) kiana-env::bin/kiana-env main_tests::events_carry_the_request_id_and_scan_lines_rejects_empty_ranges
        PASS [   0.008s] (130/185) kiana-env::bin/kiana-env main_tests::handles_start_at_one_and_file_handles_report_a_kind_mismatch
        PASS [   0.010s] (131/185) kiana-env::bin/kiana-env main_tests::heartbeat_clock_is_monotonic
        PASS [   0.008s] (132/185) kiana-env::bin/kiana-env main_tests::poisoned_request_registry_recovers_and_bounds_in_flight_requests
        PASS [   0.007s] (133/185) kiana-env::bin/kiana-env main_tests::request_helpers_report_the_field_names
        PASS [   0.008s] (134/185) kiana-env::bin/kiana-env main_tests::serving_constants_match_the_documented_values
        PASS [   0.008s] (135/185) kiana-env::bin/kiana-env main_tests::the_version_comes_from_the_build_script
        PASS [   0.059s] (136/185) kiana-env::bin/kiana-env output::tests::close_wakes_a_waiting_writer
        PASS [   0.101s] (137/185) kiana-env::bin/kiana-env main_tests::the_handle_limit_is_4096_with_libuv_wording
        PASS [   0.023s] (138/185) kiana-env::bin/kiana-env output::tests::run_drains_control_and_bulk_in_order_and_decrements_unsent
        PASS [   0.065s] (139/185) kiana-env::bin/kiana-env output::tests::control_frames_go_before_queued_bulk_output
        PASS [   0.010s] (140/185) kiana-env::bin/kiana-env output::tests::wait_for_room_stops_when_the_flag_is_set
        PASS [   0.010s] (141/185) kiana-env::bin/kiana-env pty::tests::a_registered_terminal_is_found_and_a_write_reaches_its_channel
        PASS [   0.011s] (142/185) kiana-env::bin/kiana-env pty::tests::a_request_defaults_to_the_users_shell_and_inherited_environment
        PASS [   0.010s] (143/185) kiana-env::bin/kiana-env pty::tests::a_request_needs_a_working_directory
        PASS [   0.009s] (144/185) kiana-env::bin/kiana-env pty::tests::a_request_takes_argv_and_keeps_non_string_environment_values
        PASS [   0.009s] (145/185) kiana-env::bin/kiana-env pty::tests::argv_must_be_a_non_empty_array_of_strings
        PASS [   0.008s] (146/185) kiana-env::bin/kiana-env pty::tests::console_operations_reject_missing_and_unknown_targets
        PASS [   0.011s] (147/185) kiana-env::bin/kiana-env pty::tests::resize_reports_ioctl_on_pty_and_foreground_reports_tcgetpgrp
        PASS [   0.009s] (148/185) kiana-env::bin/kiana-env pty::tests::sizes_are_checked_against_the_terminal_bounds
        PASS [   0.009s] (149/185) kiana-env::bin/kiana-env pty::tests::the_target_is_truncated_to_the_wide_of_a_terminal_id
        PASS [   0.008s] (150/185) kiana-env::bin/kiana-env pty::tests::the_terminal_constants_match_the_spec
        PASS [   0.012s] (151/185) kiana-env::bin/kiana-env pty::tests::writing_to_a_terminal_whose_program_ended_reports_ebadf
        PASS [   0.009s] (152/185) kiana-env::bin/kiana-env scan::tests::locates_and_measures_lines_like_whole_file_decoding
        PASS [   0.009s] (153/185) kiana-env::bin/kiana-env sys::tests::a_synthetic_code_names_its_error
        PASS [   0.011s] (154/185) kiana-env::bin/kiana-env sys::tests::cwd_is_the_process_directory_not_a_dot
        PASS [   0.010s] (155/185) kiana-env::bin/kiana-env sys::tests::path_exists_follows_links
        PASS [   0.008s] (156/185) kiana-env::bin/kiana-env sys::tests::random_bytes_are_sixteen_and_differ_between_calls
        PASS [   0.010s] (157/185) kiana-env::bin/kiana-env sys::unix::tests::exit_code_is_the_code_or_128_plus_the_signal
        PASS [   0.009s] (158/185) kiana-env::bin/kiana-env sys::unix::tests::mkdtemp_creates_a_directory_with_six_random_characters
        PASS [   0.009s] (159/185) kiana-env::bin/kiana-env sys::unix::tests::names_every_libuv_error_and_unknown_otherwise
        PASS [   0.211s] (160/185) kiana-env::bin/kiana-env output::tests::wait_for_room_returns_once_the_bulk_bytes_are_written
        PASS [   0.009s] (161/185) kiana-env::bin/kiana-env sys::unix::tests::open_modes_follow_node
        FAIL [   0.010s] (162/185) kiana-env::bin/kiana-env sys::unix::tests::read_pipe_stops_at_the_end_of_the_pipe
  stdout ───

    running 1 test
    test sys::unix::tests::read_pipe_stops_at_the_end_of_the_pipe ... FAILED

    failures:

    failures:
        sys::unix::tests::read_pipe_stops_at_the_end_of_the_pipe

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 103 filtered out; finished in 0.00s

  stderr ───

    thread 'sys::unix::tests::read_pipe_stops_at_the_end_of_the_pipe' (4652) panicked at crates/kiana-env/src/sys/unix.rs:634:36:
    called `Result::unwrap()` on an `Err` value: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.009s] (163/185) kiana-env::bin/kiana-env sys::unix::tests::reader_errors_become_symlink_for_a_final_link
        PASS [   0.009s] (164/185) kiana-env::bin/kiana-env sys::unix::tests::resolve_program_and_raw_name_leave_them_to_execvp
        PASS [   0.009s] (165/185) kiana-env::bin/kiana-env sys::unix::tests::shell_config_prefers_an_existing_path_then_bash_then_sh
        PASS [   0.010s] (166/185) kiana-env::bin/kiana-env sys::unix::tests::tmpdir_falls_back_through_the_environment_and_drops_one_trailing_slash
        PASS [   0.009s] (167/185) kiana-env::bin/kiana-env watch::tests::a_watcher_with_only_pure_fields_can_be_built
        PASS [   0.009s] (168/185) kiana-env::bin/kiana-env watch::tests::ancestors_are_nearest_first_and_exclude_the_path_itself
        PASS [   0.009s] (169/185) kiana-env::bin/kiana-env watch::tests::entries_zero_the_timestamp_of_a_directory
        PASS [   0.008s] (170/185) kiana-env::bin/kiana-env watch::tests::exclusions_cover_hidden_names_and_the_named_set
        PASS [   0.008s] (171/185) kiana-env::bin/kiana-env watch::tests::modes_are_named_as_the_protocol_says
        PASS [   0.008s] (172/185) kiana-env::bin/kiana-env watch::tests::parse_targets_defaults_and_rejects
        PASS [   0.009s] (173/185) kiana-env::bin/kiana-env watch::tests::scan_errors_map_to_the_documented_failures
        PASS [   0.008s] (174/185) kiana-env::bin/kiana-env watch::tests::separators_and_containment_follow_the_platform
        PASS [   0.009s] (175/185) kiana-env::bin/kiana-env watch::tests::sorting_is_by_utf16_code_units
        PASS [   0.008s] (176/185) kiana-env::bin/kiana-env window::parsing_tests::a_window_needs_all_four_fields_and_keeps_fractions
        PASS [   0.008s] (177/185) kiana-env::bin/kiana-env window::parsing_tests::fractional_milliseconds_clamp_negative_intervals_and_a_slow_rate
        PASS [   0.008s] (178/185) kiana-env::bin/kiana-env window::pending_tests::a_skip_collapses_the_segments_into_one_event_with_counts
        PASS [   0.009s] (179/185) kiana-env::bin/kiana-env window::pending_tests::take_resets_the_counters_and_paces_the_next_send
        PASS [   0.009s] (180/185) kiana-env::bin/kiana-env window::pending_tests::an_empty_push_is_ignored_and_segments_merge_per_stream
        PASS [   0.009s] (181/185) kiana-env::bin/kiana-env window::pending_tests::trimming_never_splits_a_character
        PASS [   0.011s] (182/185) kiana-env::bin/kiana-env window::tests::counts_everything_and_keeps_more_than_the_window_after_a_skip
        PASS [   0.011s] (183/185) kiana-env::bin/kiana-env window::tests::delivers_streams_apart_without_skips
        PASS [   5.014s] (184/185) kiana-env::protocol a_ping_frame_is_sent_every_five_seconds
        PASS [  30.015s] (185/185) kiana-env::protocol exits_after_thirty_seconds_without_stdin_bytes
────────────
     Summary [  30.484s] 185 tests run: 183 passed, 2 failed, 0 skipped
        FAIL [   0.013s] (126/185) kiana-env::bin/kiana-env list::tests::skips_what_git_ignores_only_in_work_trees
        FAIL [   0.010s] (162/185) kiana-env::bin/kiana-env sys::unix::tests::read_pipe_stops_at_the_end_of_the_pipe
error: test run failed
```

### Git 状态

`git status --short -- crates/kiana-env/`

退出码为 `0`。

```text
 M crates/kiana-env/src/exec.rs
 M crates/kiana-env/src/main.rs
 M crates/kiana-env/src/output.rs
 D crates/kiana-env/src/pty.rs
 M crates/kiana-env/src/sys/unix.rs
 M crates/kiana-env/src/sys/windows.rs
 D crates/kiana-env/src/watch.rs
?? crates/kiana-env/src/pty/
?? crates/kiana-env/src/watch/
```

## 基线复测与平台验证范围

在临时目录用任务开始前保存的 `watch.rs`、`pty.rs` 和相同的其余 crate 源码复测。基线使用与本次 Nextest 构建相同的依赖产物，由 `clippy-driver` 检查，再由 `rustc --test` 构建并运行两个失败用例。Clippy 的 7 条诊断按类别和对应源码逐条匹配，拆分前后一致。

- `list::tests::skips_what_git_ignores_only_in_work_trees` 在验证普通目录时失败。当前环境的临时目录祖先存在 `/tmp/.git`，`ignore` 会据此认定测试目录位于工作树内，导致 `out/x.js` 被测试生成的规则忽略。
- `sys::unix::tests::read_pipe_stops_at_the_end_of_the_pipe` 在向 Unix 域套接字写入 `hello` 时收到 `EPERM`。在当前环境中，单独向 Unix 套接字执行 `send` 也复现了该错误。
- `git diff --check -- crates/kiana-env/` 通过。
- 本次编译和测试在 Linux 运行。Windows、macOS 等平台分支通过源码条件逐项比对。

### 原始源码的失败用例复测

定向复测退出码为 `101`。

```text

running 2 tests
test sys::unix::tests::read_pipe_stops_at_the_end_of_the_pipe ... FAILED
test list::tests::skips_what_git_ignores_only_in_work_trees ... FAILED

failures:

---- sys::unix::tests::read_pipe_stops_at_the_end_of_the_pipe stdout ----

thread 'sys::unix::tests::read_pipe_stops_at_the_end_of_the_pipe' (64) panicked at /tmp/kiana-w3-s5.PaByRO/baseline/crates/kiana-env/src/sys/unix.rs:634:36:
called `Result::unwrap()` on an `Err` value: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

---- list::tests::skips_what_git_ignores_only_in_work_trees stdout ----

thread 'list::tests::skips_what_git_ignores_only_in_work_trees' (63) panicked at /tmp/kiana-w3-s5.PaByRO/baseline/crates/kiana-env/src/list.rs:386:9:
assertion failed: entries.contains(&"f out/x.js".to_string())


failures:
    list::tests::skips_what_git_ignores_only_in_work_trees
    sys::unix::tests::read_pipe_stops_at_the_end_of_the_pipe

test result: FAILED. 0 passed; 2 failed; 0 ignored; 0 measured; 102 filtered out; finished in 0.01s

```
