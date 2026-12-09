# W10-S1 结果报告

已完成 `frontmatter.rs` 的结构拆分和 `kiana-core` 的严格 Clippy、Rustdoc 验收。六条指定命令均已执行，五条退出 0。库测试 112/113 项通过，唯一失败发生在 Wiremock 绑定本地 TCP 端口时。原有的 frontmatter 黄金语料测试通过，补充运行的 frontmatter 集成测试 45 项通过。

## 实现与范围

原 `crates/kiana-core/src/frontmatter.rs` 共 4,160 行，已迁入 `frontmatter/`。目录包含 16 个生产文件和 1 个纯测试文件。各文件按物理行计数，最长的生产文件为 `parser/flow.rs`（430 行），最长的生产函数为 `scan_block_scalar_lines`（119 行）。 [模块入口](../../../crates/kiana-core/src/frontmatter/mod.rs) · [最长生产函数](../../../crates/kiana-core/src/frontmatter/parser/block_scalar.rs#L141)

| 文件 | 职责 | 物理行数 | 最长生产函数行数 |
| --- | --- | ---: | ---: |
| `mod.rs` | 模块文档、公开 API、BOM 与换行处理、头部提取 | 372 | 48 |
| `error.rs` | UTF-16 位置与错误片段排版 | 77 | 66 |
| `keys.rs` | YAML 键身份、键字符串化、JS 对象键序 | 226 | 54 |
| `scalar.rs` | YAML 1.2 core schema 标量和数字解析 | 99 | 32 |
| `tagged_scalar.rs` | 显式二进制和时间戳标量转换 | 133 | 80 |
| `parser/mod.rs` | 解析入口、解析器状态、游标、共用空白与标记处理 | 353 | 46 |
| `parser/document.rs` | 单文档解析、意外 token 与错误范围 | 326 | 63 |
| `parser/properties.rs` | 节点属性、锚点、别名与显式 tag | 413 | 68 |
| `parser/block_node.rs` | 块节点与行内节点分派 | 204 | 51 |
| `parser/block_collection.rs` | 块映射、块序列、映射值与错误定位 | 359 | 105 |
| `parser/mapping_key.rs` | 隐式与显式块映射键 | 274 | 100 |
| `parser/flow.rs` | 流映射、流序列、闭合和续行缩进约束 | 430 | 84 |
| `parser/flow_plain_scalar.rs` | 流式普通标量扫描与换行折叠 | 144 | 97 |
| `parser/plain_scalar.rs` | 块上下文普通标量与续行处理 | 203 | 86 |
| `parser/quoted_scalar.rs` | 引号标量、折行与转义 | 231 | 65 |
| `parser/block_scalar.rs` | 块标量头、缩进、字面换行、折叠与尾随换行处理 | 368 | 119 |
| `tests.rs` | 原有的 YAML 黄金语料单元测试 | 54 | 不适用 |

`ParsedFrontmatter`、`FrontmatterError`、`parse_frontmatter`、`strip_frontmatter` 保持原有模块路径、签名、字段和 trait 实现。crate 根的源码与拆分前逐字节一致。跨文件辅助项的可见性限定在 `frontmatter` 或 `parser` 内。原黄金测试迁到 `tests.rs`，保留 `frontmatter::golden_tests::matches_yaml_package_on_corpus` 测试名、断言和夹具。现有集成测试仅更新了指向该测试的源码注释。

按原分支边界提取了块映射键扫描、缺失映射值的错误构造、流式标量扫描及其他标量处理步骤，以满足函数行数限制。差分验证使用拆分前的源文件，覆盖 281 条黄金语料和 200,000 条确定性生成的 YAML 输入，并分别通过原始 YAML 与 frontmatter 入口执行。另一轮独立差分验证了 11,405 种公开入口输入形式，逐项比较头部键序、正文、完整错误文本、`Display` 以及行列号。两轮均退出 0。生产代码中的字符串字面量及其出现次数也逐项一致。

拆分前严格库 Clippy 已经通过。严格 Rustdoc 初次执行报两条 `rustdoc::private-intra-doc-links`，都来自 `exec.rs` 公开文档指向私有常量 `SIGKILL_GRACE`。两处链接改为直接写明现有的 5 秒宽限期。 [exec.rs](../../../crates/kiana-core/src/exec.rs#L46)

本切片的源码修改位于 `crates/kiana-core`。根目录 `Cargo.toml`、`Cargo.lock` 及 `crates/kiana-core/Cargo.toml` 的 SHA-256 前后一致。没有执行 Git 写操作、引入依赖或调用任务列出的四个 `serde_json` 序列化函数。

## 指定验收

以下命令使用任务指定的编译环境。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 命令 | 退出码 | 实际结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-core -- --check` | 0 | 通过，命令无输出 |
| `cargo check -p kiana-core --all-targets` | 0 | 通过 |
| `cargo clippy -p kiana-core --lib --no-deps -- -D warnings` | 0 | 零告警 |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-core --no-deps` | 0 | 零告警，已生成库文档 |
| `cargo nextest run -p kiana-core --lib --test-threads 4` | 100 | 113 项执行，112 项通过，1 项失败，0 项跳过 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 棘轮与 Serde 均通过，扫描 1,806 个文件 |

补充执行 `cargo nextest run -p kiana-core --test frontmatter --test-threads 4`，退出 0，45 项执行，45 项通过，0 项失败，0 项跳过。

唯一失败项是 `tools_manager::tests::mismatched_published_checksum_removes_download`。该测试在 `MockServer::start()` 处尝试绑定本地端口，沙箱返回 `PermissionDenied`，测试尚未运行校验和断言。用 Python 单独尝试绑定 `127.0.0.1:0` 同样得到 `[Errno 1] Operation not permitted`。库测试的全绿结果仍待在允许绑定本地 TCP 端口的环境中通过原命令复验。 [失败用例源码](../../../crates/kiana-core/src/tools_manager.rs#L1290)

## 命令原始输出

### 格式检查

标准输出和标准错误均为空。

### 全目标编译

```text
    Blocking waiting for file lock on build directory
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 36.09s
```

### 严格库 Clippy

```text
    Blocking waiting for file lock on build directory
    Checking kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 16.14s
```

### 严格 Rustdoc

```text
    Blocking waiting for file lock on build directory
 Documenting kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 26s
   Generated /data/cargo-target/doc/kiana_core/index.html
```

### 库 Nextest

<details>
<summary>展开完整输出</summary>

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
   Compiling kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
   Compiling kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
   Compiling kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
    Finished `test` profile [unoptimized] target(s) in 57.82s
────────────
 Nextest run ID fbd1dbf8-70f3-4182-8040-b0d9e2465a43 with nextest profile: default
    Starting 113 tests across 1 binary
        PASS [   0.037s] (  1/113) kiana-core artifact_store::tests::artifact_file_mode_is_0600
        PASS [   0.038s] (  2/113) kiana-core artifact_store::tests::redacts_prefixed_env_assignments
        PASS [   0.040s] (  3/113) kiana-core artifact_store::tests::redacts_secrets_before_write
        PASS [   0.042s] (  4/113) kiana-core artifact_store::tests::handle_survives_and_resolves_to_same_artifact
        PASS [   0.044s] (  5/113) kiana-core artifact_store::tests::rejects_path_traversal
        PASS [   0.044s] (  6/113) kiana-core artifact_store::tests::resume_allocates_past_existing_ids
        PASS [   0.046s] (  7/113) kiana-core artifact_store::tests::save_and_read_range_is_byte_exact
        PASS [   0.010s] (  8/113) kiana-core changelog::tests::formats_node_read_errors
        PASS [   0.052s] (  9/113) kiana-core artifact_store::tests::session_stores_are_isolated
        PASS [   0.013s] ( 10/113) kiana-core child_process::tests::wait_for_child_process_drains_output
        PASS [   0.010s] ( 11/113) kiana-core clipboard::tests::node_tmpdir_checks_tmpdir_tmp_temp_then_slash_tmp
        PASS [   0.018s] ( 12/113) kiana-core child_process::tests::wait_for_child_process_returns_exit_code
        PASS [   0.010s] ( 13/113) kiana-core clipboard::tests::osc52_encodes_utf8_bytes
        PASS [   0.010s] ( 14/113) kiana-core clipboard::tests::osc52_limit_is_private_and_exact
        PASS [   0.009s] ( 15/113) kiana-core clipboard::tests::process_platform_matches_node_platform_names
        PASS [   0.010s] ( 16/113) kiana-core config::tests::codemode_worker_specifier_three_states
        PASS [   0.010s] ( 17/113) kiana-core config::tests::display_quotes_only_arguments_with_whitespace
        PASS [   0.013s] ( 18/113) kiana-core config::tests::entrypoint_defaults_to_the_executable_path
        PASS [   0.011s] ( 19/113) kiana-core config::tests::entrypoint_override_is_resolved_like_process_argv
        PASS [   0.010s] ( 20/113) kiana-core config::tests::env_constants_derive_from_app_name
        PASS [   0.010s] ( 21/113) kiana-core config::tests::npm_command_destructuring
        PASS [   0.011s] ( 22/113) kiana-core config::tests::self_update_command_combines_steps
        PASS [   0.009s] ( 23/113) kiana-core config::tests::version_is_the_workspace_package_version
        PASS [   0.009s] ( 24/113) kiana-core diagnostics::tests::deserializes_all_type_strings
        PASS [   0.010s] ( 25/113) kiana-core diagnostics::tests::collision_serializes_in_ts_field_order
        PASS [   0.009s] ( 26/113) kiana-core diagnostics::tests::diagnostic_omits_absent_optional_fields
        PASS [   0.009s] ( 27/113) kiana-core doctor::tests::summary_and_exit_code_follow_statuses
        PASS [   0.009s] ( 28/113) kiana-core event_bus::tests::a_panicking_handler_does_not_break_emit
        PASS [   0.012s] ( 29/113) kiana-core event_bus::tests::calls_handlers_synchronously_in_registration_order
        PASS [   0.012s] ( 30/113) kiana-core event_bus::tests::channels_are_isolated_and_handlers_are_not_awaited
        PASS [   0.011s] ( 31/113) kiana-core event_bus::tests::clear_removes_every_channel
        PASS [   0.011s] ( 32/113) kiana-core event_bus::tests::controller_and_bus_trait_objects_are_interchangeable
        PASS [   0.014s] ( 33/113) kiana-core event_bus::tests::unsubscribe_removes_only_its_own_listener_and_is_idempotent
        PASS [   0.012s] ( 34/113) kiana-core exec::tests::incomplete_tail_detection
        PASS [   0.012s] ( 35/113) kiana-core exec::tests::matches_node_string_decoder_goldens
        PASS [   0.013s] ( 36/113) kiana-core exec::tests::splits_multibyte_characters_across_chunks
        PASS [   0.012s] ( 37/113) kiana-core file_lock::tests::lock_file_is_not_removed
        PASS [   0.010s] ( 38/113) kiana-core file_lock::tests::second_open_description_conflicts_and_release_unblocks
        PASS [   0.010s] ( 39/113) kiana-core file_read_cache::tests::dedupes_paths_and_keeps_newest
        PASS [   0.011s] ( 40/113) kiana-core file_read_cache::tests::fingerprint_matches_known_fnv_value
        PASS [   0.010s] ( 41/113) kiana-core file_read_cache::tests::per_file_and_total_budgets_are_enforced
        PASS [   0.013s] ( 42/113) kiana-core file_read_cache::tests::recent_orders_by_capture_time_not_insertion
        PASS [   0.013s] ( 43/113) kiana-core http_dispatcher::tests::concurrent_proxy_updates_publish_both_protocols_together
        PASS [   0.009s] ( 44/113) kiana-core http_dispatcher::tests::parses_no_proxy_entries_into_hostnames_and_ports
        PASS [   0.009s] ( 45/113) kiana-core http_dispatcher::tests::parses_no_proxy_entries_like_undici
        PASS [   0.028s] ( 46/113) kiana-core frontmatter::golden_tests::matches_yaml_package_on_corpus
        PASS [   0.009s] ( 47/113) kiana-core http_dispatcher::tests::proxy_cli_environment_and_fallback_precedence
        PASS [   0.009s] ( 48/113) kiana-core http_dispatcher::tests::proxy_urls_parse_and_validate_like_undici
        PASS [   0.030s] ( 49/113) kiana-core http_dispatcher::tests::matching_dispatcher_configuration_builds_once
        PASS [   0.010s] ( 50/113) kiana-core json_outline::tests::depth_limit_still_produces_valid_prefix
        PASS [   0.012s] ( 51/113) kiana-core json_outline::tests::every_entry_slices_valid_json
        PASS [   0.009s] ( 52/113) kiana-core json_outline::tests::invalid_json_is_rejected
        PASS [   0.009s] ( 53/113) kiana-core json_outline::tests::offsets_and_lengths_are_exact
        PASS [   0.010s] ( 54/113) kiana-core kiana_manifest::tests::accepts_lone_surrogate_escapes_like_json_parse
        PASS [   0.010s] ( 55/113) kiana-core kiana_manifest::tests::empty_array_is_kept_but_invalid_entries_omit_the_field
        PASS [   0.011s] ( 56/113) kiana-core kiana_manifest::tests::accepts_numeric_overflow_like_json_parse
        PASS [   0.051s] ( 57/113) kiana-core http_dispatcher::tests::proxy_changes_replace_client_only_after_success
        PASS [   0.012s] ( 58/113) kiana-core kiana_manifest::tests::empty_kiana_object_is_some_default
        PASS [   0.013s] ( 59/113) kiana-core kiana_manifest::tests::ignores_unknown_fields
        PASS [   0.012s] ( 60/113) kiana-core kiana_manifest::tests::missing_file_is_none
        PASS [   0.011s] ( 61/113) kiana-core kiana_manifest::tests::parses_like_json_parse_not_like_a_128_level_serde_limit
        PASS [   0.013s] ( 62/113) kiana-core kiana_manifest::tests::missing_or_non_object_kiana_is_none
        PASS [   0.010s] ( 63/113) kiana-core kiana_manifest::tests::reads_all_four_fields_in_order
        PASS [   0.011s] ( 64/113) kiana-core kiana_manifest::tests::strips_a_utf8_bom
        PASS [   0.013s] ( 65/113) kiana-core output_budget::tests::bash_cap_is_thirty_thousand_without_artifact
        PASS [   0.011s] ( 66/113) kiana-core output_budget::tests::middle_out_keeps_head_and_tail
        PASS [   0.019s] ( 67/113) kiana-core output_budget::tests::edit_cap_is_one_hundred_thousand
        PASS [   0.096s] ( 68/113) kiana-core json_outline::tests::large_json_outline_is_small
        PASS [   0.048s] ( 69/113) kiana-core output_budget::tests::default_shell_cap_remains_thirty_thousand
        PASS [   0.010s] ( 70/113) kiana-core output_budget::tests::small_output_is_untouched
        PASS [   0.049s] ( 71/113) kiana-core output_budget::tests::read_is_unbounded_but_spills_above_threshold
        PASS [   0.051s] ( 72/113) kiana-core output_budget::tests::secret_is_redacted_in_preview_and_artifact
        PASS [   0.012s] ( 73/113) kiana-core output_files::tests::created_files_live_in_the_node_tmpdir
        PASS [   0.047s] ( 74/113) kiana-core output_budget::tests::shell_override_caps_shell_tools_but_not_read
        PASS [   0.011s] ( 75/113) kiana-core output_files::tests::output_path_uses_node_path_join_normalization
        PASS [   0.012s] ( 76/113) kiana-core output_files::tests::tmpdir_follows_node_precedence_and_skips_empty_values
        PASS [   0.013s] ( 77/113) kiana-core output_files::tests::tmpdir_strips_exactly_one_trailing_separator
        PASS [   0.011s] ( 78/113) kiana-core output_files::tests::windows_tmpdir_matches_node_26
        PASS [   0.012s] ( 79/113) kiana-core paths::tests::encoded_separator_detection_covers_backslash
        PASS [   0.014s] ( 80/113) kiana-core paths::tests::canonicalize_path_matches_node_realpath_semantics
        PASS [   0.011s] ( 81/113) kiana-core paths::tests::file_url_to_path_matches_node_goldens
        PASS [   0.010s] ( 82/113) kiana-core paths::tests::file_url_to_path_returns_invalid_urls_unchanged
        PASS [   0.093s] ( 83/113) kiana-core output_budget::tests::spilled_json_includes_structural_outline_with_offsets
        PASS [   0.011s] ( 84/113) kiana-core paths::tests::posix_dirname_basename_match_node
        PASS [   0.014s] ( 85/113) kiana-core paths::tests::normalize_windows_shell_path_keeps_js_line_terminator_semantics
        PASS [   0.010s] ( 86/113) kiana-core paths::tests::posix_normalize_matches_node
        PASS [   0.009s] ( 87/113) kiana-core paths::tests::posix_relative_matches_node
        PASS [   0.008s] ( 88/113) kiana-core paths::tests::posix_resolve_matches_node
        PASS [   0.010s] ( 89/113) kiana-core paths::tests::win32_normalize_matches_node
        PASS [   0.010s] ( 90/113) kiana-core paths::tests::win32_join_and_absolute_match_node
        PASS [   0.010s] ( 91/113) kiana-core paths::tests::unicode_spaces_and_js_trim
        PASS [   0.010s] ( 92/113) kiana-core paths::tests::win32_resolve_strips_trailing_separators_like_node
        PASS [   0.010s] ( 93/113) kiana-core process::tests::current_process_is_alive_and_has_a_start_time_on_linux
        PASS [   0.012s] ( 94/113) kiana-core process::tests::invalid_pids_are_not_alive
        PASS [   0.010s] ( 95/113) kiana-core shell::tests::sanitize_binary_output_keeps_whitespace
        PASS [   0.013s] ( 96/113) kiana-core shell::tests::reserved_pids_never_reach_signal_or_spawn
        PASS [   0.016s] ( 97/113) kiana-core shell::tests::legacy_wsl_detection
        PASS [   0.011s] ( 98/113) kiana-core shell::tests::shell_env_prepends_the_bin_dir_and_keeps_key_casing
        PASS [   0.012s] ( 99/113) kiana-core shell::tests::windows_shell_config_injected
        PASS [   0.011s] (100/113) kiana-core slash_commands::tests::argument_hints_match_the_builtin_table
        PASS [   0.010s] (101/113) kiana-core slash_commands::tests::quit_uses_app_name_and_docs_commands_are_absent
        PASS [   0.009s] (102/113) kiana-core slash_commands::tests::table_has_the_49_builtin_entries_in_order
        PASS [   0.012s] (103/113) kiana-core source_info::tests::synthetic_path_only_checks_the_prefix
        PASS [   0.010s] (104/113) kiana-core source_info::tests::synthetic_source_uses_first_segment
        PASS [   0.010s] (105/113) kiana-core timings::tests::fills_missing_namespaces_like_a_reset_before_timing
        PASS [   0.010s] (106/113) kiana-core timings::tests::keeps_namespace_insertion_order_and_sums
        PASS [   0.010s] (107/113) kiana-core timings::tests::skips_groups_without_printable_timings_and_negative_entries
        PASS [   0.010s] (108/113) kiana-core timings::tests::renders_the_ts_layout_verbatim
        PASS [   0.009s] (109/113) kiana-core tools_manager::tests::formats_spawn_sync_errors_like_node
        PASS [   0.015s] (110/113) kiana-core tools_manager::tests::formats_spawn_failure_from_stderr_stdout_and_exit_status
        FAIL [   0.011s] (111/113) kiana-core tools_manager::tests::mismatched_published_checksum_removes_download
  stdout ───

    running 1 test
    test tools_manager::tests::mismatched_published_checksum_removes_download ... FAILED

    failures:

    failures:
        tools_manager::tests::mismatched_published_checksum_removes_download

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 112 filtered out; finished in 0.00s

  stderr ───

    thread 'tools_manager::tests::mismatched_published_checksum_removes_download' (1647) panicked at /home/ctyun/.cargo/registry/src/rsproxy.cn-e3de039b2554c837/wiremock-0.6.5/src/mock_server/builder.rs:107:46:
    Failed to bind an OS port for a mock server.: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.010s] (112/113) kiana-core zip::tests::dos_date_time_matches_js_formulas
        PASS [   2.709s] (113/113) kiana-core output_budget::tests::ten_megabyte_bash_output_wrapper_is_under_fifty_thousand_chars
────────────
     Summary [   3.054s] 113 tests run: 112 passed, 1 failed, 0 skipped
        FAIL [   0.011s] (111/113) kiana-core tools_manager::tests::mismatched_published_checksum_removes_download
error: test run failed
```

</details>

### 架构与 Serde 检查

```text
[PASS] ratchet (scanned_files=1806, baseline_entries=512, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1806)
Architecture checks: PASS (2/2)
```

### Frontmatter 集成测试

<details>
<summary>展开完整输出</summary>

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
    Finished `test` profile [unoptimized] target(s) in 49.73s
────────────
 Nextest run ID 0c8425dd-4a14-40c1-a240-a4ffcd4dc02d with nextest profile: default
    Starting 45 tests across 1 binary
        PASS [   0.013s] ( 1/45) kiana-core::frontmatter block_scalars_allow_tab_content
        PASS [   0.014s] ( 2/45) kiana-core::frontmatter anchors_aliases_and_tags_resolve_like_the_yaml_package
        PASS [   0.016s] ( 3/45) kiana-core::frontmatter block_scalars_keep_exact_trailing_newlines
        PASS [   0.018s] ( 4/45) kiana-core::frontmatter block_scalars_honor_explicit_indentation_indicators
        PASS [   0.008s] ( 5/45) kiana-core::frontmatter content_after_a_document_end_marker_is_a_multiple_documents_error
        PASS [   0.013s] ( 6/45) kiana-core::frontmatter block_scalars_reject_more_indented_leading_blank_lines
        PASS [   0.012s] ( 7/45) kiana-core::frontmatter duplicate_keys_are_an_error_like_the_yaml_package
        PASS [   0.011s] ( 8/45) kiana-core::frontmatter duplicate_keys_compare_yaml_values_not_object_keys
        PASS [   0.008s] ( 9/45) kiana-core::frontmatter empty_yaml_string_returns_empty_frontmatter
        PASS [   0.013s] (10/45) kiana-core::frontmatter duplicate_properties_alias_props_and_unknown_tag_handles_error
        PASS [   0.013s] (11/45) kiana-core::frontmatter error_snippets_include_the_previous_line_and_use_utf16_columns
        PASS [   0.013s] (12/45) kiana-core::frontmatter escape_errors_match_the_yaml_package
        PASS [   0.017s] (13/45) kiana-core::frontmatter explicit_block_keys_and_flow_collection_keys_parse_like_the_yaml_package
        PASS [   0.017s] (14/45) kiana-core::frontmatter explicit_float_tag_requires_a_dot_or_exponent
        PASS [   0.019s] (15/45) kiana-core::frontmatter flow_collections_span_lines_without_gaining_trailing_spaces
        PASS [   0.019s] (16/45) kiana-core::frontmatter flow_explicit_key_pairs_match_the_yaml_package
        PASS [   0.016s] (17/45) kiana-core::frontmatter malformed_shapes_that_the_yaml_package_rejects_are_errors
        PASS [   0.018s] (18/45) kiana-core::frontmatter integers_beyond_i64_range_stay_js_doubles
        PASS [   0.014s] (19/45) kiana-core::frontmatter multiline_implicit_keys_report_the_ts_error
        PASS [   0.014s] (20/45) kiana-core::frontmatter multiline_quoted_scalars_in_sequence_items_fold_like_the_yaml_package
        PASS [   0.014s] (21/45) kiana-core::frontmatter non_ascii_content_after_the_opening_marker_does_not_panic
        PASS [   0.014s] (22/45) kiana-core::frontmatter non_finite_keys_use_js_number_strings
        PASS [   0.014s] (23/45) kiana-core::frontmatter normalizes_newlines_and_handles_crlf
        PASS [   0.018s] (24/45) kiana-core::frontmatter overflowing_numeric_keys_stringify_like_js
        PASS [   0.014s] (25/45) kiana-core::frontmatter parses_pipe_multiline_yaml_syntax
        PASS [   0.015s] (26/45) kiana-core::frontmatter parses_keys_strips_quotes_and_returns_body
        PASS [   0.015s] (27/45) kiana-core::frontmatter parses_yaml_1_2_types_used_by_skills
        PASS [   0.013s] (28/45) kiana-core::frontmatter plain_scalars_cannot_start_with_flow_end_tokens
        PASS [   0.013s] (29/45) kiana-core::frontmatter plain_scalars_stop_at_document_end_marker
        PASS [   0.014s] (30/45) kiana-core::frontmatter plain_values_may_start_with_question_or_colon_when_not_followed_by_space
        PASS [   0.008s] (31/45) kiana-core::frontmatter returns_body_when_no_frontmatter_present
        PASS [   0.014s] (32/45) kiana-core::frontmatter property_only_sequence_items_do_not_swallow_the_next_item
        PASS [   0.012s] (33/45) kiana-core::frontmatter removes_frontmatter_and_trims_body
        PASS [   0.008s] (34/45) kiana-core::frontmatter returns_empty_object_for_empty_or_comment_only_frontmatter
        PASS [   0.009s] (35/45) kiana-core::frontmatter returns_original_content_when_frontmatter_is_missing_or_unterminated
        PASS [   0.009s] (36/45) kiana-core::frontmatter root_block_scalar_documents_degrade_to_empty_frontmatter
        PASS [   0.013s] (37/45) kiana-core::frontmatter surrogate_pair_escapes_decode_to_the_astral_character
        PASS [   0.014s] (38/45) kiana-core::frontmatter self_referential_aliases_are_an_error_not_a_panic
        PASS [   0.013s] (39/45) kiana-core::frontmatter tabs_inside_flow_collections_match_the_yaml_package
        PASS [   0.013s] (40/45) kiana-core::frontmatter tab_only_blank_lines_and_tab_indented_comments_are_allowed
        PASS [   0.013s] (41/45) kiana-core::frontmatter throws_on_invalid_yaml_frontmatter
        PASS [   0.017s] (42/45) kiana-core::frontmatter timestamp_fractional_seconds_are_truncated_not_added
        PASS [   0.014s] (43/45) kiana-core::frontmatter unterminated_flow_collections_report_the_ts_position
        PASS [   0.014s] (44/45) kiana-core::frontmatter unresolved_aliases_report_the_ts_error_without_a_position
        PASS [   0.013s] (45/45) kiana-core::frontmatter verbatim_tags_match_the_yaml_package
────────────
     Summary [   0.161s] 45 tests run: 45 passed, 0 skipped
```

</details>
