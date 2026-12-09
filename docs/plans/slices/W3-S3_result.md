# W3-S3 结果报告

## 实施结果

- 删除了 `kiana-env-client` 自有的 `format_js_number` 与 `decompose_number`。`js_number_string` 直接调用 `kiana_json::js_num::to_radix_string(value, 10)`，事件消息的浮点转换、远端执行超时和 SSH 超时三个调用点均已切换。
- 保留并扩充 `format_js_number_matches_javascript_string_conversion`，直接比较 UTF-8 字节。用例覆盖 `NaN`、`±Infinity`、`±0`、`1e-7`、`1e+21`、指数切换点相邻值和浮点极值。共享函数对全部非有限值和零沿用旧输出，有限非零值使用同一 `ryu` 依赖及等价的十进制拆解、排版分支。额外使用 Node v26.12.1 对照了 1,020,480 个 IEEE-754 位模式，旧实现、共享实现与 Node 的输出逐字节一致。
- 将 2,992 行的 `ssh.rs` 拆为 `mod.rs`、八个职责子模块和 `tests.rs`。原先 23 个顶层公开项通过 `ssh::` 保持原访问路径，30 个 SSH 单测保持原路径。最大生产文件是 `host_key.rs`（457 行），所有生产文件都在 600 行以内。
- 对照任务开始时的 2,992 行 SSH 源码快照，逐个还原模块边界、导入、内部可见性、文档链接、排版和指定的数字函数调用替换后，十个文件内容逐字节匹配。已保留 host key 别名校验、无会话扫描、Windows `cmd` 路径处理及对应测试等原有未提交修复。`lib.rs` 既有的等待、子进程信号处理与回归测试也逐字节保留。`connection.rs`、`Cargo.toml` 和根 `Cargo.lock` 已与任务开始时的副本进行字节比对。

## 验收结论

重复定义扫描为零。包级格式检查和 `cargo check --all-targets` 通过。Nextest 运行 70 个单测，70 通过，0 跳过。

严格 Clippy 将 7 条已有的 `doc_lazy_continuation` 告警提升为错误，涉及 `lib.rs`、`terminal.rs` 和 `watch.rs`。任务书指定的回退命令正常退出，本次改动新增告警为零。

## 任务书命令及原始输出

以下为逐条执行时捕获的标准输出与标准错误。四条环境变量导出命令正常退出，原始输出为空。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

### 1. 重复函数扫描

```bash
rg -n "fn format_js_number\b" crates/kiana-env-client/ || echo "CLEAN: zero hits"
```

退出码 `0`。

```text
CLEAN: zero hits
```

### 2. SSH 模块行数

```bash
wc -l crates/kiana-env-client/src/ssh/*.rs
```

退出码 `0`。

```text
   193 crates/kiana-env-client/src/ssh/arguments.rs
   244 crates/kiana-env-client/src/ssh/connection.rs
   304 crates/kiana-env-client/src/ssh/daemon.rs
   155 crates/kiana-env-client/src/ssh/error.rs
   457 crates/kiana-env-client/src/ssh/host_key.rs
   150 crates/kiana-env-client/src/ssh/mod.rs
   293 crates/kiana-env-client/src/ssh/platform.rs
   214 crates/kiana-env-client/src/ssh/process.rs
    34 crates/kiana-env-client/src/ssh/shell.rs
   989 crates/kiana-env-client/src/ssh/tests.rs
  3033 总计
```

### 3. 格式检查

```bash
cargo fmt --check -p kiana-env-client
```

首次退出码 `1`。手工调整两条新测试数据的换行后，原命令复跑退出码为 `0`，复跑的原始输出为空。以下为首次运行的原始输出。

```text
Diff in /home/ctyun/code/kiana/crates/kiana-env-client/src/lib.rs:555:
             (1.0 / 3.0, "0.3333333333333333"),
             (1e-5, "0.00001"),
             (1e-6, "0.000001"),
-            (f64::from_bits(1e-6_f64.to_bits() - 1), "9.999999999999997e-7"),
+            (
+                f64::from_bits(1e-6_f64.to_bits() - 1),
+                "9.999999999999997e-7",
+            ),
             (0.000001234, "0.000001234"),
             (1e-7, "1e-7"),
             (-1e-7, "-1e-7"),
Diff in /home/ctyun/code/kiana/crates/kiana-env-client/src/lib.rs:563:
             (1.23e-7, "1.23e-7"),
             (1.0000000000000002e-7, "1.0000000000000002e-7"),
             (1e20, "100000000000000000000"),
-            (f64::from_bits(1e21_f64.to_bits() - 1), "999999999999999900000"),
+            (
+                f64::from_bits(1e21_f64.to_bits() - 1),
+                "999999999999999900000",
+            ),
             (1e21, "1e+21"),
             (-1e21, "-1e+21"),
             (1.23e21, "1.23e+21"),
```

### 4. 全目标编译检查

```bash
cargo check -p kiana-env-client --all-targets
```

退出码 `0`。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-env-client v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env-client)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 27.50s
```

### 5. 严格 Clippy 与回退检查

```bash
cargo clippy -p kiana-env-client --no-deps -- -D warnings || cargo clippy -p kiana-env-client --no-deps
```

严格检查失败并触发回退，整条命令退出码为 `0`。以下保留两次检查的完整原始输出。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
    Checking kiana-codemode v0.1.0 (/home/ctyun/code/kiana/crates/kiana-codemode)
    Checking kiana-chord v0.1.0 (/home/ctyun/code/kiana/crates/kiana-chord)
    Checking kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
    Checking kiana-env-client v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env-client)
error: doc list item without indentation
  --> crates/kiana-env-client/src/lib.rs:89:5
   |
89 | //! 周期）→ 4. [`ssh`]（部署与 SSH 启动）→ 5. [`remote_env`]（`ExecutionEnv` 语义主体）→
   |     ^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
   = note: `-D clippy::doc-lazy-continuation` implied by `-D warnings`
   = help: to override `-D warnings` add `#[allow(clippy::doc_lazy_continuation)]`
help: indent this line
   |
89 | //!    周期）→ 4. [`ssh`]（部署与 SSH 启动）→ 5. [`remote_env`]（`ExecutionEnv` 语义主体）→
   |     +++

error: doc list item without indentation
  --> crates/kiana-env-client/src/terminal.rs:28:5
   |
28 | //! 失败/取消的入口不止一种：请求在 `started` 之前失败 → open 返回 `Err`；`started` 之后失败
   |     ^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
28 | //!   失败/取消的入口不止一种：请求在 `started` 之前失败 → open 返回 `Err`；`started` 之后失败
   |     ++

error: doc list item without indentation
  --> crates/kiana-env-client/src/terminal.rs:29:5
   |
29 | //! → 只体现在 `exited`；`close()` → abort → daemon 取消 → `exited` 为 `aborted`。
   |     ^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
29 | //!   → 只体现在 `exited`；`close()` → abort → daemon 取消 → `exited` 为 `aborted`。
   |     ++

error: doc list item without indentation
   --> crates/kiana-env-client/src/terminal.rs:288:5
    |
288 | /// 请求的 RESULT 带 `exitCode`，成为 [`RemoteTerminal::exited`] 的结果。
    |     ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
288 | ///   请求的 RESULT 带 `exitCode`，成为 [`RemoteTerminal::exited`] 的结果。
    |     ++

error: doc list item without indentation
   --> crates/kiana-env-client/src/watch.rs:330:5
    |
330 | /// 这样 `close()` 只有两种可能：在安装前（看到 closed，什么都不装）或安装后（拿到并中止
    |     ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
330 | ///    这样 `close()` 只有两种可能：在安装前（看到 closed，什么都不装）或安装后（拿到并中止
    |     +++

error: doc list item without indentation
   --> crates/kiana-env-client/src/watch.rs:331:5
    |
331 | /// 新的 controller）。测试 `close_during_reconnect_installs_no_watch_request` 用钩子把
    |     ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
331 | ///    新的 controller）。测试 `close_during_reconnect_installs_no_watch_request` 用钩子把
    |     +++

error: doc list item without indentation
   --> crates/kiana-env-client/src/watch.rs:332:5
    |
332 | /// `close()` 恰好塞进“检查与安装之间”来锁定这一点。
    |     ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
332 | ///    `close()` 恰好塞进“检查与安装之间”来锁定这一点。
    |     +++

error: could not compile `kiana-env-client` (lib) due to 7 previous errors
    Blocking waiting for file lock on build directory
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
    Checking kiana-codemode v0.1.0 (/home/ctyun/code/kiana/crates/kiana-codemode)
    Checking kiana-chord v0.1.0 (/home/ctyun/code/kiana/crates/kiana-chord)
    Checking kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
    Checking kiana-env-client v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env-client)
warning: doc list item without indentation
  --> crates/kiana-env-client/src/lib.rs:89:5
   |
89 | //! 周期）→ 4. [`ssh`]（部署与 SSH 启动）→ 5. [`remote_env`]（`ExecutionEnv` 语义主体）→
   |     ^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
   = note: `#[warn(clippy::doc_lazy_continuation)]` on by default
help: indent this line
   |
89 | //!    周期）→ 4. [`ssh`]（部署与 SSH 启动）→ 5. [`remote_env`]（`ExecutionEnv` 语义主体）→
   |     +++

warning: doc list item without indentation
  --> crates/kiana-env-client/src/terminal.rs:28:5
   |
28 | //! 失败/取消的入口不止一种：请求在 `started` 之前失败 → open 返回 `Err`；`started` 之后失败
   |     ^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
28 | //!   失败/取消的入口不止一种：请求在 `started` 之前失败 → open 返回 `Err`；`started` 之后失败
   |     ++

warning: doc list item without indentation
  --> crates/kiana-env-client/src/terminal.rs:29:5
   |
29 | //! → 只体现在 `exited`；`close()` → abort → daemon 取消 → `exited` 为 `aborted`。
   |     ^
   |
   = help: if this is supposed to be its own paragraph, add a blank line
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
   |
29 | //!   → 只体现在 `exited`；`close()` → abort → daemon 取消 → `exited` 为 `aborted`。
   |     ++

warning: doc list item without indentation
   --> crates/kiana-env-client/src/terminal.rs:288:5
    |
288 | /// 请求的 RESULT 带 `exitCode`，成为 [`RemoteTerminal::exited`] 的结果。
    |     ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
288 | ///   请求的 RESULT 带 `exitCode`，成为 [`RemoteTerminal::exited`] 的结果。
    |     ++

warning: doc list item without indentation
   --> crates/kiana-env-client/src/watch.rs:330:5
    |
330 | /// 这样 `close()` 只有两种可能：在安装前（看到 closed，什么都不装）或安装后（拿到并中止
    |     ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
330 | ///    这样 `close()` 只有两种可能：在安装前（看到 closed，什么都不装）或安装后（拿到并中止
    |     +++

warning: doc list item without indentation
   --> crates/kiana-env-client/src/watch.rs:331:5
    |
331 | /// 新的 controller）。测试 `close_during_reconnect_installs_no_watch_request` 用钩子把
    |     ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
331 | ///    新的 controller）。测试 `close_during_reconnect_installs_no_watch_request` 用钩子把
    |     +++

warning: doc list item without indentation
   --> crates/kiana-env-client/src/watch.rs:332:5
    |
332 | /// `close()` 恰好塞进“检查与安装之间”来锁定这一点。
    |     ^
    |
    = help: if this is supposed to be its own paragraph, add a blank line
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#doc_lazy_continuation
help: indent this line
    |
332 | ///    `close()` 恰好塞进“检查与安装之间”来锁定这一点。
    |     +++

warning: `kiana-env-client` (lib) generated 7 warnings
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 19.72s
```

### 6. Nextest 库单测

```bash
cargo nextest run -p kiana-env-client --lib --test-threads 4
```

退出码 `0`。

```text
   Compiling kiana-env-client v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env-client)
    Finished `test` profile [unoptimized] target(s) in 7.66s
────────────
 Nextest run ID ca2739e9-ff38-4a54-a3bb-308124e43249 with nextest profile: default
    Starting 70 tests across 1 binary
        PASS [   0.010s] ( 1/70) kiana-env-client connection::tests::a_synchronous_spawn_error_is_not_a_lost_connection
        PASS [   0.011s] ( 2/70) kiana-env-client connection::tests::a_missing_daemon_reports_the_node_spawn_message
        PASS [   0.011s] ( 3/70) kiana-env-client connection::tests::an_e2big_spawn_error_is_not_a_lost_connection
        PASS [   0.017s] ( 4/70) kiana-env-client connection::tests::a_hello_reply_that_arrives_before_the_exit_starts_the_connection
        PASS [   0.013s] ( 5/70) kiana-env-client connection::tests::an_empty_json_object_is_two_braces
        PASS [   0.025s] ( 6/70) kiana-env-client connection::tests::close_between_the_check_and_the_session_install_kills_the_child
        PASS [   0.036s] ( 7/70) kiana-env-client connection::tests::an_exit_by_signal_before_hello_reports_a_null_code
        PASS [   0.036s] ( 8/70) kiana-env-client connection::tests::an_exit_before_hello_reports_the_exit_code
        PASS [   0.016s] ( 9/70) kiana-env-client connection::tests::frames_have_the_documented_header
        PASS [   0.016s] (10/70) kiana-env-client connection::tests::find_subslice_locates_the_marker
        PASS [   0.045s] (11/70) kiana-env-client connection::tests::close_between_the_liveness_check_and_the_pending_install_settles_the_request
        PASS [   0.011s] (12/70) kiana-env-client connection::tests::node_platform_translates_rust_names
        PASS [   0.011s] (13/70) kiana-env-client connection::tests::remote_errors_default_like_the_typescript_class
        PASS [   0.009s] (14/70) kiana-env-client connection::tests::tokens_are_thirty_two_lowercase_hex_characters
        PASS [   0.009s] (15/70) kiana-env-client connection::tests::unit_daemon_child
        PASS [   0.011s] (16/70) kiana-env-client errors::tests::abort_result_reports_aborted_with_the_lowercase_message
        PASS [   0.008s] (17/70) kiana-env-client errors::tests::to_file_error_keeps_an_existing_file_error
        PASS [   0.009s] (18/70) kiana-env-client errors::tests::to_file_error_leaves_the_path_unset_without_a_fallback
        PASS [   0.010s] (19/70) kiana-env-client errors::tests::to_file_error_maps_every_daemon_code
        PASS [   0.012s] (20/70) kiana-env-client errors::tests::to_file_error_prefers_the_daemon_path
        PASS [   0.009s] (21/70) kiana-env-client errors::tests::to_file_error_wraps_other_errors_as_unknown
        PASS [   0.061s] (22/70) kiana-env-client connection::tests::close_during_hello_reports_connection_closed
        PASS [   0.008s] (23/70) kiana-env-client remote_env::tests::a_missing_signal_forwards_nothing
        PASS [   0.011s] (24/70) kiana-env-client list_files::tests::kind_bytes_map_to_the_file_kinds
        PASS [   0.010s] (25/70) kiana-env-client remote_env::tests::absolute_windows_paths_use_the_client_cwd
        PASS [   0.012s] (26/70) kiana-env-client remote_env::tests::drive_relative_recognizes_only_a_drive_without_a_separator
        PASS [   0.011s] (27/70) kiana-env-client remote_env::tests::file_urls_follow_node_rules
        PASS [   0.011s] (28/70) kiana-env-client remote_env::tests::forwarding_an_abort_replays_one_that_already_happened
        PASS [   0.012s] (29/70) kiana-env-client remote_env::tests::forwarding_an_abort_subscribes_before_the_abort_happens
        PASS [   0.009s] (30/70) kiana-env-client remote_env::tests::timeout_validation_messages_are_verbatim
        PASS [   0.011s] (31/70) kiana-env-client remote_env::tests::line_scan_mirror_parses_the_daemon_shape
        PASS [   0.011s] (32/70) kiana-env-client remote_env::tests::to_info_rejects_unsupported_kinds
        PASS [   0.013s] (33/70) kiana-env-client remote_env::tests::to_info_uses_the_basename_and_millisecond_mtime
        PASS [   0.009s] (34/70) kiana-env-client remote_env::tests::uuids_have_the_version_4_shape
        PASS [   0.011s] (35/70) kiana-env-client ssh::tests::a_missing_ssh_reports_the_node_spawn_message
        PASS [   0.014s] (36/70) kiana-env-client ssh::tests::a_missing_ssh_program_fails_the_connection_with_the_node_message
        PASS [   0.011s] (37/70) kiana-env-client ssh::tests::a_synchronously_rejected_spawn_is_not_an_ssh_error
        PASS [   0.014s] (38/70) kiana-env-client ssh::tests::accept_host_key_finds_a_changed_key_behind_a_javascript_space
        PASS [   0.015s] (39/70) kiana-env-client ssh::tests::architectures_normalize_like_the_typescript_helper
        PASS [   0.012s] (40/70) kiana-env-client ssh::tests::base64_upload_lines_are_wrapped_at_76_characters
        PASS [   0.012s] (41/70) kiana-env-client ssh::tests::change_known_hosts_reports_node_write_errors
        PASS [   0.013s] (42/70) kiana-env-client ssh::tests::control_characters_are_escaped_like_json_stringify
        PASS [   0.011s] (43/70) kiana-env-client ssh::tests::daemon_paths_are_named_by_the_hash_prefix
        PASS [   0.011s] (44/70) kiana-env-client ssh::tests::deploy_daemon_reports_node_fs_errors_for_the_binary
        PASS [   0.013s] (45/70) kiana-env-client ssh::tests::detect_platform_propagates_a_changed_host_key_without_retrying
        PASS [   0.019s] (46/70) kiana-env-client ssh::tests::detect_platform_retries_the_windows_probe_when_the_posix_answer_is_unparseable
        PASS [   0.011s] (47/70) kiana-env-client ssh::tests::forget_host_key_uses_javascript_whitespace
        PASS [   0.009s] (48/70) kiana-env-client ssh::tests::host_key_lines_are_validated
        PASS [   0.009s] (49/70) kiana-env-client ssh::tests::invalid_fields_use_the_typescript_messages
        PASS [   0.009s] (50/70) kiana-env-client ssh::tests::host_key_scan_disables_sessions_and_authentication
        PASS [   0.008s] (51/70) kiana-env-client ssh::tests::known_hosts_whitespace_follows_javascript
        PASS [   0.017s] (52/70) kiana-env-client ssh::tests::launch_commands_match_the_typescript_forms
        PASS [   0.010s] (53/70) kiana-env-client ssh::tests::local_names_follow_process_platform_and_arch
        PASS [   0.009s] (54/70) kiana-env-client ssh::tests::mkdtemp_reports_the_node_error
        PASS [   0.011s] (55/70) kiana-env-client ssh::tests::make_directory_reports_the_failing_component
        PASS [   0.010s] (56/70) kiana-env-client ssh::tests::powershell_scripts_are_encoded_as_utf16le_base64
        PASS [   0.011s] (57/70) kiana-env-client ssh::tests::probe_output_is_parsed_after_the_marker
        PASS [   0.010s] (58/70) kiana-env-client ssh::tests::rename_errors_use_the_node_message
        PASS [   0.010s] (59/70) kiana-env-client ssh::tests::ssh_arguments_default_to_accept_new_and_double_percent
        PASS [   0.010s] (60/70) kiana-env-client ssh::tests::termux_warnings_are_in_order
        PASS [   0.011s] (61/70) kiana-env-client ssh::tests::ssh_arguments_have_the_documented_order
        PASS [   0.009s] (62/70) kiana-env-client tests::closed_shared_result_does_not_self_wake
        PASS [   0.009s] (63/70) kiana-env-client ssh::tests::unknown_host_key_stderr_is_recognized
        PASS [   0.009s] (64/70) kiana-env-client tests::format_js_number_matches_javascript_string_conversion
        PASS [   0.009s] (65/70) kiana-env-client tests::filesystem_error_text_matches_node
        PASS [   0.008s] (66/70) kiana-env-client tests::spawn_errors_use_the_node_message
        PASS [   0.009s] (67/70) kiana-env-client tests::spawn_error_modes_match_node
        PASS [   0.234s] (68/70) kiana-env-client ssh::tests::a_timed_out_ssh_is_terminated_with_sigterm
        PASS [   0.512s] (69/70) kiana-env-client ssh::tests::known_hosts_changes_are_serialized_for_every_overlapping_caller
        PASS [   1.016s] (70/70) kiana-env-client watch::tests::close_during_reconnect_installs_no_watch_request
────────────
     Summary [   1.301s] 70 tests run: 70 passed, 0 skipped
```

### 7. Git 状态

```bash
git status --short -- crates/kiana-env-client/
```

退出码 `0`。清单中的 `Cargo.toml` 和 `src/connection.rs` 在任务开始前已处于修改状态。

```text
 M crates/kiana-env-client/Cargo.toml
 M crates/kiana-env-client/src/connection.rs
 M crates/kiana-env-client/src/lib.rs
 M crates/kiana-env-client/src/remote_env.rs
 D crates/kiana-env-client/src/ssh.rs
?? crates/kiana-env-client/src/ssh/
```

## 补充核验

### 数字格式逐字节对照

样本由覆盖两个符号位及所有指数域的 20,480 组代表位模式，以及固定种子产生的 1,000,000 组位模式组成。

```text
Old env-client formatter and working-tree kiana-json: 1020480 IEEE-754 bit patterns checked, 0 byte mismatches.
Node v26.12.1: 1020480 IEEE-754 bit patterns checked, 0 byte mismatches.
```

### 工作树快照对照

```text
UNCHANGED 823de8e46dd4f5709c0932c936f72a78a644432e396019def96236b6ca609305 Cargo.lock
UNCHANGED 19c731638968adb8e788eb936998ee88ae980e5d6250d00f38338d7b9074407e crates/kiana-env-client/Cargo.toml
UNCHANGED a41b199fce2c5ee0bd543f259f8ace3de49569bb430dd01bf33aee66044ce6a2 crates/kiana-env-client/src/connection.rs
PRESERVED remote_env.rs except the one number helper call
PRESERVED lib.rs SharedResult::wait and its docs
PRESERVED lib.rs kill_child and adjacent helpers
PRESERVED lib.rs closed_shared_result_does_not_self_wake
mod.rs: byte-for-byte match after reversing documented structural edits
arguments.rs: byte-for-byte match after reversing documented structural edits
error.rs: byte-for-byte match after reversing documented structural edits
process.rs: byte-for-byte match after reversing documented structural edits
host_key.rs: byte-for-byte match after reversing documented structural edits
platform.rs: byte-for-byte match after reversing documented structural edits
shell.rs: byte-for-byte match after reversing documented structural edits
daemon.rs: byte-for-byte match after reversing documented structural edits
connection.rs: byte-for-byte match after reversing documented structural edits
tests.rs: byte-for-byte match after reversing documented structural edits
```

### 依赖与重复定义门禁

```bash
python3 scripts/check_architecture.py --check-dag
```

本切片的重复定义已清除。全仓门禁仍报告本切片之外的项目，退出码为 `1`。

```text
[FAIL] dag
  crates/kiana-evals/src/report.rs:82: format_js_number must be defined only in crates/kiana-json/src/js_num.rs
  crates/kiana-ai/tests/stream.rs:508: format_js_number must be defined only in crates/kiana-json/src/js_num.rs
Architecture checks: FAIL (0/1)
```
