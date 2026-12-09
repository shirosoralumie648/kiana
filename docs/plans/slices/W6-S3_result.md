# W6-S3 实施与验收结果

已将磁盘上原有的 2,842 行 `crates/kiana-env-client/src/remote_env.rs` 拆为目录模块。六条指定命令均已执行，四条退出成功。严格全目标 Clippy 被 `kiana-ai` 构建脚本的既有禁用调用阻塞。工作区架构检查中 Ratchet 通过，Serde 仍报告 `kiana-interactive` 的两处既有禁用调用。

## 拆分与兼容性

- 以拆分前直接从工作树保存的文件为基线，其 SHA-256 为 `e96fef201b903a3b2c3581260b5f26452e0a1dbe0b612b8dcaa09ec681221a33`。保留原有未提交修改，`timeout_text` 继续调用 `crate::js_number_string`。
- 保留 `remote_env` 和 crate 根原有公开入口、类型定义位置和 trait 签名。核对了 13 行公开声明、507 个 Rust 字面量和 11 个既有单测函数体。拆分前后逐项一致，原模块无 `pub(crate)` 声明。原注释随实现迁移，模块概览中更新了文件描述和 Rustdoc 链接目标。
- 长函数仅做职责提取。整文件读取保留已知与未知大小的分支、解码及句柄关闭顺序。分块写入保留发送顺序、在途队列排空、错误优先级和 append 的取消检查点。Shell 保留请求字段顺序、取消订阅生命周期、输出事件派发及回调错误优先级。
- 改动只涉及原模块及本报告，未引入新依赖。通过 SHA-256 核对根目录 `Cargo.toml`、`Cargo.lock` 和本 crate 的 `Cargo.toml` 与任务开始时一致。Git 仅用于读取差异和状态。拆分目录内四种禁用的 `serde_json` 调用均为零。

## 文件行数

路径相对于 `crates/kiana-env-client/src/remote_env/`。函数长度按仓库 Ratchet 口径计算，计入签名和闭合花括号。

| 文件 | 文件行数 | 最长生产函数行数 | 职责 |
| --- | ---: | ---: | --- |
| `mod.rs` | 324 | 31 | 原有公开入口、环境状态、共用请求流程和清理 |
| `paths.rs` | 206 | 42 | 远端路径解析和 Node 文件 URL 规则 |
| `filesystem.rs` | 585 | 47 | `FileSystem` trait 实现及各操作入口 |
| `handle.rs` | 141 | 29 | daemon 句柄、session 绑定和句柄请求 |
| `metadata.rs` | 67 | 34 | daemon 文件元数据转换 |
| `read.rs` | 298 | 63 | 整文件读取、分块读取和解码 |
| `readers.rs` | 375 | 63 | 二进制读取器、逐行读取器和打开逻辑 |
| `directory.rs` | 321 | 90 | 目录条目解析、分页和全量目录列表 |
| `write.rs` | 153 | 62 | 首块与后续写入、在途请求结算 |
| `shell.rs` | 377 | 106 | Shell 请求、取消、输出事件和结果映射 |
| `tests.rs` | 222 | — | 原有 11 个单元测试 |

## 指定验收

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-env-client -- --check` | 0 | 通过，无格式差异 |
| `cargo check -p kiana-env-client --all-targets` | 0 | 通过，无警告 |
| `cargo clippy -p kiana-env-client --all-targets -- -D warnings` | 101 | 失败，依赖 `kiana-ai/build.rs` 有 3 处既有禁用调用 |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-env-client --no-deps` | 0 | 通过，无断链或其他警告 |
| `cargo nextest run -p kiana-env-client --lib --test-threads 4` | 0 | 通过，70 通过、0 跳过 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 1 | Ratchet 通过，Serde 有 2 处范围外的既有违规 |

## 补充核查

- 严格 Clippy 加 `--no-deps` 后实际检查了本 crate 的库与库测试目标。七条文档列表诊断均位于原有 `src/lib.rs`、`src/terminal.rs` 和 `src/watch.rs`。本次拆分文件无诊断。
- 补充执行 `cargo clippy -p kiana-env-client --all-targets --no-deps -- -D warnings -A clippy::doc_lazy_continuation` 以检查后续目标，退出码 101。余下三条诊断来自原有 `tests/differential.rs` 的禁用调用。
- 拆分前的工作区 Serde 检查已报告同两处 `kiana-interactive` 违规。本次拆分后复跑确认结果一致。全量宿主机集成验收属于 Gate 6。
- 补充运行远端协议集成用例 `cargo nextest run -p kiana-env-client --test remote --test-threads 4`，使用共享目标目录中已有的 daemon 二进制。退出码 0，通过。实际摘要为 `Summary [   1.249s] 19 tests run: 19 passed, 0 skipped`。

## 指定命令的原始输出

<details>
<summary><code>cargo fmt -p kiana-env-client -- --check</code>，退出码 0</summary>

原始输出为空。

</details>

<details>
<summary><code>cargo check -p kiana-env-client --all-targets</code>，退出码 0</summary>

```text
    Blocking waiting for file lock on build directory
    Checking kiana-env-client v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env-client)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 53.41s
```

</details>

<details>
<summary><code>cargo clippy -p kiana-env-client --all-targets -- -D warnings</code>，退出码 101</summary>

```text
    Blocking waiting for file lock on build directory
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
error: use of a disallowed method `serde_json::to_string`
   --> crates/kiana-ai/build.rs:279:9
    |
279 |         serde_json::to_string(&Value::Object(document)).expect("catalog document is serializable");
    |         ^^^^^^^^^^^^^^^^^^^^^
    |
    = note: Use kiana-json for stable JSON serialization (CLAUDE.md, hard constraint #3).
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#disallowed_methods
    = note: `-D clippy::disallowed-methods` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(clippy::disallowed_methods)]`

error: use of a disallowed method `serde_json::to_string`
   --> crates/kiana-ai/build.rs:344:5
    |
344 |     serde_json::to_string(&value).expect("structure is serializable")
    |     ^^^^^^^^^^^^^^^^^^^^^
    |
    = note: Use kiana-json for stable JSON serialization (CLAUDE.md, hard constraint #3).
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#disallowed_methods

error: use of a disallowed method `serde_json::to_string`
   --> crates/kiana-ai/build.rs:568:5
    |
568 |     serde_json::to_string(value).expect("strings are serializable")
    |     ^^^^^^^^^^^^^^^^^^^^^
    |
    = note: Use kiana-json for stable JSON serialization (CLAUDE.md, hard constraint #3).
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#disallowed_methods

error: could not compile `kiana-ai` (build script) due to 3 previous errors
warning: build failed, waiting for other jobs to finish...
```

</details>

<details>
<summary><code>RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-env-client --no-deps</code>，退出码 0</summary>

```text
    Blocking waiting for file lock on build directory
 Documenting kiana-env-client v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env-client)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 30.06s
   Generated /data/cargo-target/doc/kiana_env_client/index.html
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-env-client --lib --test-threads 4</code>，退出码 0</summary>

```text
    Blocking waiting for file lock on build directory
    Finished `test` profile [unoptimized] target(s) in 1m 30s
────────────
 Nextest run ID ae187503-e89c-4b90-83eb-dc41d76e61e8 with nextest profile: default
    Starting 70 tests across 1 binary
        PASS [   0.014s] ( 1/70) kiana-env-client connection::tests::a_missing_daemon_reports_the_node_spawn_message
        PASS [   0.013s] ( 2/70) kiana-env-client connection::tests::a_synchronous_spawn_error_is_not_a_lost_connection
        PASS [   0.016s] ( 3/70) kiana-env-client connection::tests::an_e2big_spawn_error_is_not_a_lost_connection
        PASS [   0.018s] ( 4/70) kiana-env-client connection::tests::a_hello_reply_that_arrives_before_the_exit_starts_the_connection
        PASS [   0.014s] ( 5/70) kiana-env-client connection::tests::an_empty_json_object_is_two_braces
        PASS [   0.021s] ( 6/70) kiana-env-client connection::tests::close_between_the_check_and_the_session_install_kills_the_child
        PASS [   0.033s] ( 7/70) kiana-env-client connection::tests::an_exit_by_signal_before_hello_reports_a_null_code
        PASS [   0.037s] ( 8/70) kiana-env-client connection::tests::an_exit_before_hello_reports_the_exit_code
        PASS [   0.011s] ( 9/70) kiana-env-client connection::tests::find_subslice_locates_the_marker
        PASS [   0.009s] (10/70) kiana-env-client connection::tests::frames_have_the_documented_header
        PASS [   0.009s] (11/70) kiana-env-client connection::tests::node_platform_translates_rust_names
        PASS [   0.012s] (12/70) kiana-env-client connection::tests::remote_errors_default_like_the_typescript_class
        PASS [   0.049s] (13/70) kiana-env-client connection::tests::close_between_the_liveness_check_and_the_pending_install_settles_the_request
        PASS [   0.010s] (14/70) kiana-env-client connection::tests::tokens_are_thirty_two_lowercase_hex_characters
        PASS [   0.009s] (15/70) kiana-env-client errors::tests::abort_result_reports_aborted_with_the_lowercase_message
        PASS [   0.013s] (16/70) kiana-env-client connection::tests::unit_daemon_child
        PASS [   0.009s] (17/70) kiana-env-client errors::tests::to_file_error_keeps_an_existing_file_error
        PASS [   0.057s] (18/70) kiana-env-client connection::tests::close_during_hello_reports_connection_closed
        PASS [   0.011s] (19/70) kiana-env-client errors::tests::to_file_error_maps_every_daemon_code
        PASS [   0.013s] (20/70) kiana-env-client errors::tests::to_file_error_leaves_the_path_unset_without_a_fallback
        PASS [   0.010s] (21/70) kiana-env-client errors::tests::to_file_error_prefers_the_daemon_path
        PASS [   0.008s] (22/70) kiana-env-client errors::tests::to_file_error_wraps_other_errors_as_unknown
        PASS [   0.008s] (23/70) kiana-env-client list_files::tests::kind_bytes_map_to_the_file_kinds
        PASS [   0.008s] (24/70) kiana-env-client remote_env::tests::a_missing_signal_forwards_nothing
        PASS [   0.009s] (25/70) kiana-env-client remote_env::tests::absolute_windows_paths_use_the_client_cwd
        PASS [   0.009s] (26/70) kiana-env-client remote_env::tests::drive_relative_recognizes_only_a_drive_without_a_separator
        PASS [   0.008s] (27/70) kiana-env-client remote_env::tests::file_urls_follow_node_rules
        PASS [   0.007s] (28/70) kiana-env-client remote_env::tests::forwarding_an_abort_replays_one_that_already_happened
        PASS [   0.010s] (29/70) kiana-env-client remote_env::tests::forwarding_an_abort_subscribes_before_the_abort_happens
        PASS [   0.008s] (30/70) kiana-env-client remote_env::tests::line_scan_mirror_parses_the_daemon_shape
        PASS [   0.008s] (31/70) kiana-env-client remote_env::tests::timeout_validation_messages_are_verbatim
        PASS [   0.009s] (32/70) kiana-env-client remote_env::tests::to_info_rejects_unsupported_kinds
        PASS [   0.008s] (33/70) kiana-env-client remote_env::tests::to_info_uses_the_basename_and_millisecond_mtime
        PASS [   0.009s] (34/70) kiana-env-client ssh::tests::a_missing_ssh_reports_the_node_spawn_message
        PASS [   0.010s] (35/70) kiana-env-client ssh::tests::a_missing_ssh_program_fails_the_connection_with_the_node_message
        PASS [   0.011s] (36/70) kiana-env-client remote_env::tests::uuids_have_the_version_4_shape
        PASS [   0.009s] (37/70) kiana-env-client ssh::tests::a_synchronously_rejected_spawn_is_not_an_ssh_error
        PASS [   0.008s] (38/70) kiana-env-client ssh::tests::architectures_normalize_like_the_typescript_helper
        PASS [   0.009s] (39/70) kiana-env-client ssh::tests::base64_upload_lines_are_wrapped_at_76_characters
        PASS [   0.015s] (40/70) kiana-env-client ssh::tests::accept_host_key_finds_a_changed_key_behind_a_javascript_space
        PASS [   0.009s] (41/70) kiana-env-client ssh::tests::control_characters_are_escaped_like_json_stringify
        PASS [   0.010s] (42/70) kiana-env-client ssh::tests::daemon_paths_are_named_by_the_hash_prefix
        PASS [   0.017s] (43/70) kiana-env-client ssh::tests::change_known_hosts_reports_node_write_errors
        PASS [   0.013s] (44/70) kiana-env-client ssh::tests::deploy_daemon_reports_node_fs_errors_for_the_binary
        PASS [   0.015s] (45/70) kiana-env-client ssh::tests::detect_platform_propagates_a_changed_host_key_without_retrying
        PASS [   0.027s] (46/70) kiana-env-client ssh::tests::detect_platform_retries_the_windows_probe_when_the_posix_answer_is_unparseable
        PASS [   0.012s] (47/70) kiana-env-client ssh::tests::host_key_lines_are_validated
        PASS [   0.019s] (48/70) kiana-env-client ssh::tests::forget_host_key_uses_javascript_whitespace
        PASS [   0.012s] (49/70) kiana-env-client ssh::tests::host_key_scan_disables_sessions_and_authentication
        PASS [   0.012s] (50/70) kiana-env-client ssh::tests::invalid_fields_use_the_typescript_messages
        PASS [   0.011s] (51/70) kiana-env-client ssh::tests::known_hosts_whitespace_follows_javascript
        PASS [   0.011s] (52/70) kiana-env-client ssh::tests::launch_commands_match_the_typescript_forms
        PASS [   0.012s] (53/70) kiana-env-client ssh::tests::local_names_follow_process_platform_and_arch
        PASS [   0.013s] (54/70) kiana-env-client ssh::tests::make_directory_reports_the_failing_component
        PASS [   0.009s] (55/70) kiana-env-client ssh::tests::powershell_scripts_are_encoded_as_utf16le_base64
        PASS [   0.010s] (56/70) kiana-env-client ssh::tests::mkdtemp_reports_the_node_error
        PASS [   0.009s] (57/70) kiana-env-client ssh::tests::rename_errors_use_the_node_message
        PASS [   0.009s] (58/70) kiana-env-client ssh::tests::probe_output_is_parsed_after_the_marker
        PASS [   0.010s] (59/70) kiana-env-client ssh::tests::ssh_arguments_default_to_accept_new_and_double_percent
        PASS [   0.010s] (60/70) kiana-env-client ssh::tests::ssh_arguments_have_the_documented_order
        PASS [   0.010s] (61/70) kiana-env-client ssh::tests::unknown_host_key_stderr_is_recognized
        PASS [   0.012s] (62/70) kiana-env-client ssh::tests::termux_warnings_are_in_order
        PASS [   0.012s] (63/70) kiana-env-client tests::closed_shared_result_does_not_self_wake
        PASS [   0.010s] (64/70) kiana-env-client tests::filesystem_error_text_matches_node
        PASS [   0.011s] (65/70) kiana-env-client tests::format_js_number_matches_javascript_string_conversion
        PASS [   0.012s] (66/70) kiana-env-client tests::spawn_error_modes_match_node
        PASS [   0.011s] (67/70) kiana-env-client tests::spawn_errors_use_the_node_message
        PASS [   0.233s] (68/70) kiana-env-client ssh::tests::a_timed_out_ssh_is_terminated_with_sigterm
        PASS [   0.522s] (69/70) kiana-env-client ssh::tests::known_hosts_changes_are_serialized_for_every_overlapping_caller
        PASS [   1.018s] (70/70) kiana-env-client watch::tests::close_during_reconnect_installs_no_watch_request
────────────
     Summary [   1.305s] 70 tests run: 70 passed, 0 skipped
```

</details>

<details>
<summary><code>python3 scripts/check_architecture.py --check-ratchet --check-serde</code>，退出码 1</summary>

```text
[PASS] ratchet (scanned_files=1518, baseline_entries=537, data_table_exempt_files=0, data_table_prod_lines=0)
[FAIL] serde (scanned_files=1518)
  crates/kiana-interactive/src/interactive_mode/commands/export_import_share.rs:495: use kiana-json instead of serde_json::to_string
  crates/kiana-interactive/src/render_core/approval.rs:1249: use kiana-json instead of serde_json::to_string
Architecture checks: FAIL (1/2)
```

</details>

## 补充命令的原始输出

<details>
<summary><code>cargo clippy -p kiana-env-client --all-targets --no-deps -- -D warnings</code>，退出码 101</summary>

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
warning: build failed, waiting for other jobs to finish...
error: could not compile `kiana-env-client` (lib test) due to 7 previous errors
```

</details>

<details>
<summary><code>cargo clippy -p kiana-env-client --all-targets --no-deps -- -D warnings -A clippy::doc_lazy_continuation</code>，退出码 101</summary>

```text
    Blocking waiting for file lock on build directory
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
    Checking kiana-codemode v0.1.0 (/home/ctyun/code/kiana/crates/kiana-codemode)
    Checking kiana-chord v0.1.0 (/home/ctyun/code/kiana/crates/kiana-chord)
    Checking kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
    Checking kiana-env-client v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env-client)
error: use of a disallowed method `serde_json::to_string`
   --> crates/kiana-env-client/tests/differential.rs:152:9
    |
152 |         serde_json::to_string(text).expect("a string serializes")
    |         ^^^^^^^^^^^^^^^^^^^^^
    |
    = note: Use kiana-json for stable JSON serialization (CLAUDE.md, hard constraint #3).
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#disallowed_methods
    = note: `-D clippy::disallowed-methods` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(clippy::disallowed_methods)]`

error: use of a disallowed method `serde_json::to_string`
   --> crates/kiana-env-client/tests/differential.rs:276:16
    |
276 |     let text = serde_json::to_string(&value).expect("the result serializes");
    |                ^^^^^^^^^^^^^^^^^^^^^
    |
    = note: Use kiana-json for stable JSON serialization (CLAUDE.md, hard constraint #3).
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#disallowed_methods

error: use of a disallowed method `serde_json::to_string`
   --> crates/kiana-env-client/tests/differential.rs:289:18
    |
289 |     let quoted = serde_json::to_string(text).expect("a string serializes");
    |                  ^^^^^^^^^^^^^^^^^^^^^
    |
    = note: Use kiana-json for stable JSON serialization (CLAUDE.md, hard constraint #3).
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#disallowed_methods

error: could not compile `kiana-env-client` (test "differential") due to 3 previous errors
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-env-client --test remote --test-threads 4</code>，退出码 0</summary>

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-env-client v0.1.0 (/home/ctyun/code/kiana/crates/kiana-env-client)
    Finished `test` profile [unoptimized] target(s) in 1m 03s
────────────
 Nextest run ID 7df520cf-8b4c-41cc-af35-12014adf1d01 with nextest profile: default
    Starting 19 tests across 1 binary
        PASS [   0.012s] ( 1/19) kiana-env-client::remote common::fake_daemon_child
        PASS [   0.013s] ( 2/19) kiana-env-client::remote common::old_daemon_child
        PASS [   0.031s] ( 3/19) kiana-env-client::remote cleanup_kills_running_commands_without_aborting_them
        PASS [   0.023s] ( 4/19) kiana-env-client::remote computes_the_command_at_each_start_and_retries_a_start_that_failed
        PASS [   0.070s] ( 5/19) kiana-env-client::remote aborts_commands_cancelled_right_after_they_are_sent
        PASS [   0.022s] ( 6/19) kiana-env-client::remote exec_keeps_the_panicking_callback_as_the_cause
        PASS [   0.321s] ( 7/19) kiana-env-client::remote does_not_ping_immediately_after_hello
        PASS [   0.016s] ( 8/19) kiana-env-client::remote list_dir_reports_entry_errors_against_the_entry_path
        PASS [   0.341s] ( 9/19) kiana-env-client::remote fails_requests_on_handles_of_a_lost_connection_instead_of_reaching_the_new_daemon
        PASS [   0.021s] (10/19) kiana-env-client::remote rejects_parameters_above_the_safe_integer_range_without_a_request
        PASS [   0.021s] (11/19) kiana-env-client::remote reports_list_files_as_not_supported_by_daemons_released_before_it
        PASS [   0.016s] (12/19) kiana-env-client::remote reports_the_remote_system_in_node_s_names
        PASS [   0.533s] (13/19) kiana-env-client::remote cancels_a_listing_in_the_daemon
        PASS [   0.519s] (14/19) kiana-env-client::remote list_dir_honors_an_abort_before_an_entry_error
        PASS [   0.324s] (15/19) kiana-env-client::remote times_out_a_command_that_produces_no_output
        PASS [   0.314s] (16/19) kiana-env-client::remote watch_open_does_not_settle_without_a_ready_event
        PASS [   0.155s] (17/19) kiana-env-client::remote writes_and_reads_files_larger_than_one_transfer_chunk_in_order
        PASS [   0.627s] (18/19) kiana-env-client::remote readers_do_not_cancel_the_daemons_fstat_or_readdir
        PASS [   0.714s] (19/19) kiana-env-client::remote transfers_only_about_a_window_of_output_a_caller_keeps_with_exact_counts
────────────
     Summary [   1.249s] 19 tests run: 19 passed, 0 skipped
```

</details>
