# W6-S1 实施与验收结果

已将 `kiana-session-core` 中原有的 7,485 行 `src/session_manager.rs` 拆为 26 个生产文件和 1 个单元测试文件。7 条指定命令全部执行，5 条通过。严格 Clippy 和架构检查因工作区其他 crate 的诊断返回非零。

## 拆分与兼容性

- 拆分以磁盘上的现有文件为准。首次写盘仍在同目录用 `NamedTempFile` 暂存，经 `sync_all` 后调用 `persist_noclobber`。追加失败仍依次移除新建的 `by_id` 条目、弹出末尾记录并恢复原 leaf。这两处原有本地修改的函数体经对比一致。Nextest 通过了原有的 `failed_first_publication_preserves_the_previous_leaf` 回归测试。
- `session_manager/mod.rs` 显式保留原有公开和 crate 内的导入入口，crate 根的 `lib.rs` 与 `index.rs` 无改动。静态核对匹配了 75 个模块入口、100 个公开或 crate 可见的函数签名、127 个公开字段和常量声明以及 14 个 trait 实现声明。12 个标记类型的宏定义与调用逐字一致。
- 对比原文件和新目录的函数词法内容。仅列表摘要扫描、树构建、会话分支生成这三个超长函数提取了私有辅助逻辑，分别拆出摘要字段推导、树子节点索引与排序，以及分支路径重连和记录组装。保留了原有分支及调用次序。其余函数的签名和函数体除跨模块可见性与格式外一致。原有 JSONL 写出、未知字段和键序保留、文件错误文案与错误传递路径沿用原逻辑。
- 原有四个内联单元测试迁入 `session_manager/tests.rs`，测试函数体及运行路径保持一致。保留了原注释文本，迁移后的文档链接补充了解析路径，并补了两处列表后的段落空行。同一 crate 内的 `compaction_support.rs` 另外修复了基线已有的两条 Rustdoc 断链，变更限于链接目标。
- 扫描确认拆分范围符合 600 行生产文件、120 行生产函数限制，未出现任务禁用的 `serde_json` 序列化调用。未新增依赖，执行前后的工作区 `Cargo.toml`、`Cargo.lock` 与本 crate 的 `Cargo.toml` SHA-256 一致。Git 仅用于读取状态和差异。

## 文件分布

下表路径相对于 `crates/kiana-session-core/src/session_manager/`。函数长度按仓库 Ratchet 脚本口径统计，包含函数签名和闭合花括号。最长生产文件为 `entry_types.rs`，535 行。最长生产函数为 `listing_info.rs` 的 `build_session_info_inner`，114 行。

| 文件 | 文件行数 | 最长生产函数行数 | 职责 |
| --- | ---: | ---: | --- |
| `discovery.rs` | 242 | 46 | 会话头扫描、默认目录和最近会话发现 |
| `doctor.rs` | 510 | 105 | 会话体检、扫描和带备份的修复 |
| `entry.rs` | 462 | 45 | 条目联合类型、解析和 JSONL 写出入口 |
| `entry_ids.rs` | 61 | 17 | 会话 ID 生成、校验和条目 ID 分配 |
| `entry_types.rs` | 535 | 3 | 条目结构、类型标记和反序列化字段约定 |
| `error.rs` | 226 | 64 | 管理器、列表错误和 Node 风格文件错误映射 |
| `file_backup.rs` | 111 | 29 | 迁移备份及修复用的原子文件替换 |
| `js.rs` | 401 | 34 | JavaScript 值、日期、数字和宽松反序列化语义 |
| `jsonl.rs` | 204 | 60 | JSONL 流式读取及跨块 UTF-8 解码 |
| `listing.rs` | 319 | 73 | 列表并发、候选文件发现、排序与进度发布 |
| `listing_info.rs` | 395 | 114 | 会话列表摘要提取和换行扫描 |
| `manager/append.rs` | 480 | 65 | 追加条目、上下文编辑、标签和追加事务回滚 |
| `manager/branch.rs` | 339 | 85 | 分支切换、路径重连与分支会话生成 |
| `manager/construction.rs` | 420 | 67 | 管理器构造、打开、文件切换和 fork |
| `manager/index.rs` | 79 | 64 | 加载条目、迁移调度和内存索引重建 |
| `manager/listing.rs` | 271 | 110 | 管理器的列表 API 和精确 ID 查找 |
| `manager/mod.rs` | 209 | 19 | 管理器状态、文件身份、Clone 和只读接口 |
| `manager/persistence.rs` | 398 | 71 | 外部文件冲突检测、原子写入和追加 |
| `manager/query.rs` | 388 | 35 | 只读访问、分支查询和投影入口 |
| `manager/tree.rs` | 150 | 68 | 会话树索引、排序与迭代构建 |
| `migration.rs` | 180 | 31 | typed 与原始视图的 v1→v2→v3 迁移 |
| `mod.rs` | 187 | 3 | 原入口、常量、测试探针和模块文档 |
| `paths.rs` | 34 | 6 | 路径解析与拼接 |
| `projection.rs` | 403 | 45 | 路径、上下文投影与有效模型及 thinking 设置 |
| `projection_messages.rs` | 459 | 94 | 投影消息、原始内容及替换规则 |
| `stored_entry.rs` | 281 | 48 | typed／原始条目存储和标签状态 |
| `tests.rs` | 63 | — | 四项原有单元测试 |

## 指定验收

各命令使用任务指定的增量编译环境。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-session-core -- --check` | 0 | 通过，输出为空 |
| `cargo check -p kiana-session-core --all-targets` | 0 | 通过，零警告 |
| `cargo clippy -p kiana-session-core --all-targets -- -D warnings` | 101 | `kiana-ai` 和 `kiana-tui` 的诊断阻塞 |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-session-core --no-deps` | 0 | 通过，零警告 |
| `cargo nextest run -p kiana-session-core --test-threads 4` | 0 | 367 项运行，367 项通过，0 项跳过（临时 agent 目录重跑） |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 1 | Ratchet 通过，工作区 Serde 检查失败 |
| `python3 scripts/check_wasm_portability.py --strict-all` | 0 | 通过，脚本覆盖的 7 个 crate 均为 `blockers=0` |

首次 Nextest 运行有 366 项通过，迁移回归测试在 fork 写入默认 agent 目录时收到 `EROFS`，命令退出 100。保留四项任务环境变量，把 `KIANA_CODING_AGENT_DIR` 指向本次在 `/tmp` 创建的临时目录后，原样重跑命令并通过全部测试。两次原始输出均附下。

严格 Clippy 在拆分前后均报告 `kiana-ai/build.rs` 的三处 `clippy::disallowed_methods`，以及 `kiana-tui` 的 `clippy::chunks_exact_to_as_chunks` 和 `clippy::type_complexity` 各三处。补充限制 Clippy 到本 crate 的全部目标，并让诊断以警告继续输出，确认本次新增及修改的 Rust 文件均无 Clippy 诊断。本 crate 的补充检查仍报告既有的 `src/recovery.rs:246` 枚举大小差异与 `tests/work_protocol_contract.rs:621` 固定分块大小警告。

工作区 Serde 检查在拆分前后均报告 `crates/kiana-interactive/src/interactive_mode/commands/export_import_share.rs:495` 和 `crates/kiana-interactive/src/render_core/approval.rs:1249` 的 `serde_json::to_string`。这些工作区诊断超出本切片可修改的范围。

## 命令原始输出

<details>
<summary><code>cargo fmt -p kiana-session-core -- --check</code>，退出码 0</summary>

原始输出为空。

</details>

<details>
<summary><code>cargo check -p kiana-session-core --all-targets</code>，退出码 0</summary>

```text
    Blocking waiting for file lock on build directory
    Checking kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 52.51s
```

</details>

<details>
<summary><code>cargo clippy -p kiana-session-core --all-targets -- -D warnings</code>，退出码 101</summary>

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
    Checking kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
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
error: using `chunks_exact` with a constant chunk size
   --> crates/kiana-tui/src/components/editor/paste_store.rs:247:37
    |
247 |     let blocks = content.as_bytes().chunks_exact(64);
    |                                     ^^^^^^^^^^^^^^^^
    |
help: consider using `as_chunks::<64>()` instead
   --> crates/kiana-tui/src/components/editor/paste_store.rs:247:37
    |
247 |     let blocks = content.as_bytes().chunks_exact(64);
    |                                     ^^^^^^^^^^^^^^^^
    = note: you can access the chunks using `blocks.0.iter()`, and the remainder using `blocks.1`
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#chunks_exact_to_as_chunks
    = note: `-D clippy::chunks-exact-to-as-chunks` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(clippy::chunks_exact_to_as_chunks)]`

error: using `chunks_exact` with a constant chunk size
   --> crates/kiana-tui/src/components/editor/paste_store.rs:256:48
    |
256 |     for block in blocks.chain(tail[..tail_len].chunks_exact(64)) {
    |                                                ^^^^^^^^^^^^^^^^
    |
help: consider using `as_chunks::<64>()` instead
   --> crates/kiana-tui/src/components/editor/paste_store.rs:256:48
    |
256 |     for block in blocks.chain(tail[..tail_len].chunks_exact(64)) {
    |                                                ^^^^^^^^^^^^^^^^
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#chunks_exact_to_as_chunks

error: using `chunks_exact` with a constant chunk size
   --> crates/kiana-tui/src/components/editor/paste_store.rs:258:57
    |
258 |         for (word, bytes) in words.iter_mut().zip(block.chunks_exact(4)) {
    |                                                         ^^^^^^^^^^^^^^^
    |
help: consider using `as_chunks::<4>()` instead
   --> crates/kiana-tui/src/components/editor/paste_store.rs:258:57
    |
258 |         for (word, bytes) in words.iter_mut().zip(block.chunks_exact(4)) {
    |                                                         ^^^^^^^^^^^^^^^
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#chunks_exact_to_as_chunks

error: very complex type used. Consider factoring parts into `type` definitions
   --> crates/kiana-tui/src/terminal.rs:741:15
    |
741 |     stdin_rx: Option<std::rc::Rc<std::sync::mpsc::Receiver<(Instant, Vec<u8>)>>>,
    |               ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#type_complexity
    = note: `-D clippy::type-complexity` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(clippy::type_complexity)]`

error: very complex type used. Consider factoring parts into `type` definitions
   --> crates/kiana-tui/src/tui.rs:967:36
    |
967 |     fn with_children(&mut self, f: &mut dyn FnMut(&mut Vec<Box<dyn Component>>)) {
    |                                    ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#type_complexity

error: very complex type used. Consider factoring parts into `type` definitions
    --> crates/kiana-tui/src/tui.rs:1052:14
     |
1052 |     pending: RefCell<std::collections::VecDeque<Box<dyn FnOnce(&mut dyn Tui)>>>,
     |              ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
     |
     = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#type_complexity

error: could not compile `kiana-tui` (lib) due to 6 previous errors
```

</details>

<details>
<summary><code>RUSTDOCFLAGS=&quot;-D warnings&quot; cargo doc -p kiana-session-core --no-deps</code>，退出码 0</summary>

```text
    Blocking waiting for file lock on build directory
 Documenting kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 20.74s
   Generated /data/cargo-target/doc/kiana_session_core/index.html
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-session-core --test-threads 4</code>，退出码 100</summary>

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
    Finished `test` profile [unoptimized] target(s) in 1m 32s
────────────
 Nextest run ID 58cd422e-b2bd-4f8b-a53b-ef30cfa30dc3 with nextest profile: default
    Starting 367 tests across 42 binaries
        PASS [   0.009s] (  1/367) kiana-session-core compaction_support::tests::rollback_helper_restores_entries_and_leaf
        PASS [   0.009s] (  2/367) kiana-session-core compaction_support::tests::snapshot_tracks_appends
        PASS [   0.009s] (  3/367) kiana-session-core compaction_support::tests::multi_append_transaction_rolls_back_everything
        PASS [   0.010s] (  4/367) kiana-session-core compaction_support::tests::concurrent_modification_is_rejected
        PASS [   0.009s] (  5/367) kiana-session-core session_manager::tests::incomplete_utf8_suffix_detection
        PASS [   0.010s] (  6/367) kiana-session-core session_manager::tests::trims_like_javascript
        PASS [   0.011s] (  7/367) kiana-session-core compaction_support::tests::successful_commit_appends_exactly_one_entry
        PASS [   0.011s] (  8/367) kiana-session-core session_manager::tests::validates_session_ids_like_the_ts_regex
        PASS [   0.010s] (  9/367) kiana-session-core::cache_stats collect_cache_misses::maps_counted_misses_to_their_assistant_messages_by_reference
        PASS [   0.012s] ( 10/367) kiana-session-core::cache_stats cache_miss_math_propagates_nan_like_javascript
        PASS [   0.009s] ( 11/367) kiana-session-core::cache_stats compute_cache_waste::counts_misses_caused_by_model_switches
        PASS [   0.009s] ( 12/367) kiana-session-core::cache_stats compute_cache_waste::accumulates_missed_tokens_and_cost_across_turns
        PASS [   0.010s] ( 13/367) kiana-session-core::cache_stats compute_cache_waste::counts_nothing_for_healthy_sessions
        PASS [   0.034s] ( 14/367) kiana-session-core session_manager::tests::backup_names_get_a_sequence_suffix_on_collision
        PASS [   0.009s] ( 15/367) kiana-session-core::cache_stats compute_cache_waste::skips_providers_that_report_no_cache_activity
        PASS [   0.008s] ( 16/367) kiana-session-core::cache_stats compute_cache_waste::skips_the_turn_after_a_compaction_reset
        PASS [   0.009s] ( 17/367) kiana-session-core::cache_stats counts_cache_misses_on_lenient_custom_assistant_messages
        PASS [   0.010s] ( 18/367) kiana-session-core::cache_stats detect_cache_miss_tests::detects_a_miss_on_a_just_completed_message_with_idle_time
        PASS [   0.008s] ( 19/367) kiana-session-core::cache_stats detect_cache_miss_tests::flags_model_switches_on_detected_misses
        PASS [   0.008s] ( 20/367) kiana-session-core::cache_stats detect_cache_miss_tests::returns_undefined_for_healthy_turns
        PASS [   0.008s] ( 21/367) kiana-session-core::cache_stats detect_cache_miss_tests::returns_undefined_for_the_first_turn_of_a_session
        PASS [   0.011s] ( 22/367) kiana-session-core::cache_stats detect_cache_miss_tests::uses_only_cache_warm_usage_entries_as_cache_refreshes
        PASS [   0.009s] ( 23/367) kiana-session-core::cost_summary totals_match_session_stats_in_file_order
        PASS [   0.013s] ( 24/367) kiana-session-core::cache_stats malformed_compaction_and_branch_summary_entries_reset_the_scan
        PASS [   0.009s] ( 25/367) kiana-session-core::cost_summary_lines counts_plus_minus
        PASS [   0.009s] ( 26/367) kiana-session-core::cost_summary_lines missing_patch_is_unknown
        PASS [   0.009s] ( 27/367) kiana-session-core::fork_compaction_label_boundary preserves_compaction_context_when_a_fork_removes_the_boundary_label
        PASS [   0.008s] ( 28/367) kiana-session-core::gate_regressions compaction_missing_summary_omits_key_and_renders_undefined
        PASS [   0.028s] ( 29/367) kiana-session-core::gate_regressions branched_session_omits_missing_label_timestamp
        PASS [   0.030s] ( 30/367) kiana-session-core::gate_regressions branched_session_preserves_non_string_label_timestamp
        PASS [   0.031s] ( 31/367) kiana-session-core::gate_regressions find_most_recent_session_empty_cwd_does_not_filter
        PASS [   0.011s] ( 32/367) kiana-session-core::gate_regressions nested_call_recorder_counts_raw_argument_bytes
        PASS [   0.026s] ( 33/367) kiana-session-core::gate_regressions id_less_object_tail_makes_leaf_undefined_and_omits_parent_id
        PASS [   0.010s] ( 34/367) kiana-session-core::gate_regressions nested_call_recorder_keeps_raw_arguments
        PASS [   0.022s] ( 35/367) kiana-session-core::gate_regressions non_string_id_entry_is_counted_and_raw_id_preserved
        PASS [   0.015s] ( 36/367) kiana-session-core::gate_regressions non_string_summary_uses_raw_value
        PASS [   0.018s] ( 37/367) kiana-session-core::gate_regressions null_id_entry_keeps_null_leaf
        PASS [   0.014s] ( 38/367) kiana-session-core::gate_regressions partial_cache_warm_usage_sets_previous_request_baseline
        PASS [   0.013s] ( 39/367) kiana-session-core::gate_regressions usage_breakdown_reads_raw_message_of_unknown_entry
        PASS [   0.023s] ( 40/367) kiana-session-core::gate_regressions raw_non_object_tail_makes_leaf_undefined_and_omits_parent_id
        PASS [   0.011s] ( 41/367) kiana-session-core::gate_review_round3 cache_warm_usage_entry_model_key_uses_raw_provider_and_model
        PASS [   0.012s] ( 42/367) kiana-session-core::gate_review_round3 compaction_system_message_keeps_extra_keys_from_raw_entry
        PASS [   0.011s] ( 43/367) kiana-session-core::gate_review_round3 custom_message_omits_absent_display_and_custom_type
        PASS [   0.011s] ( 44/367) kiana-session-core::gate_review_round3 custom_message_projects_loose_custom_type_and_display
        PASS [   0.012s] ( 45/367) kiana-session-core::gate_review_round3 get_latest_compaction_entry_accepts_malformed_fields
        PASS [   0.009s] ( 46/367) kiana-session-core::gate_review_round3 usage_breakdown_interpolates_missing_provider_and_model_as_undefined
        PASS [   0.012s] ( 47/367) kiana-session-core::gate_review_round3 non_string_first_kept_entry_id_does_not_match_string_entry_id
        PASS [   0.009s] ( 48/367) kiana-session-core::lax_message_content compaction_projection_skips_lenient_system_messages
        PASS [   0.009s] ( 49/367) kiana-session-core::lax_message_content context_edit_string_replacement_on_lenient_assistant_messages
        PASS [   0.009s] ( 50/367) kiana-session-core::lax_message_content context_messages_preserve_extra_keys_of_file_loaded_standard_messages
        PASS [   0.011s] ( 51/367) kiana-session-core::lax_message_content context_settings_reads_models_from_lenient_assistant_messages
        PASS [   0.009s] ( 52/367) kiana-session-core::lax_message_content keeps_valid_message_content_untouched_when_loading_session_entries
        PASS [   0.009s] ( 53/367) kiana-session-core::lax_message_content normalizes_null_content_when_loading_custom_message_entries
        PASS [   0.009s] ( 54/367) kiana-session-core::messages bash_execution_to_text_covers_output_exit_code_and_truncation
        PASS [   0.012s] ( 55/367) kiana-session-core::lax_message_content normalizes_null_or_missing_content_when_loading_session_message_entries
        PASS [   0.011s] ( 56/367) kiana-session-core::messages convert_to_llm_drops_excluded_bash_and_unknown_roles
        PASS [   0.010s] ( 57/367) kiana-session-core::messages convert_to_llm_maps_custom_roles_to_user_text
        PASS [   0.013s] ( 58/367) kiana-session-core::messages convert_to_llm_keeps_messages_with_malformed_fields
        PASS [   0.009s] ( 59/367) kiana-session-core::messages convert_to_llm_passes_standard_messages_through
        PASS [   0.012s] ( 60/367) kiana-session-core::messages convert_to_llm_retains_lenient_standard_role_messages
        PASS [   0.011s] ( 61/367) kiana-session-core::messages create_branch_summary_message_matches_the_session_shape
        PASS [   0.010s] ( 62/367) kiana-session-core::messages create_compaction_summary_message_matches_the_session_shape
        PASS [   0.187s] ( 63/367) kiana-session-core::cost_summary json_contract
        PASS [   0.010s] ( 64/367) kiana-session-core::messages summary_constants_match_the_typescript_templates
        PASS [   0.010s] ( 65/367) kiana-session-core::messages custom_message_conversions_round_trip
        PASS [   0.014s] ( 66/367) kiana-session-core::messages create_custom_message_matches_the_session_shape
        PASS [   0.008s] ( 67/367) kiana-session-core::messages text_blocks_keep_the_typescript_shape
        PASS [   0.016s] ( 68/367) kiana-session-core::nested_tool_calls nested_call_recorder::caps_the_total_argument_size_and_marks_unfinished_calls_incomplete
        PASS [   0.011s] ( 69/367) kiana-session-core::nested_tool_calls nested_tool_call_runner::records_calls_of_nested_tools_on_the_model_issued_call
        PASS [   0.012s] ( 70/367) kiana-session-core::nested_tool_calls nested_tool_call_runner::assigns_ids_below_the_caller_emits_events_with_the_parent_id_and_records_the_calls
        PASS [   0.019s] ( 71/367) kiana-session-core::nested_tool_calls nested_call_recorder::omits_oversized_arguments_and_drops_calls_beyond_the_limit
        PASS [   0.011s] ( 72/367) kiana-session-core::nested_tool_calls nested_tool_call_runner::sums_the_usage_of_nested_results_at_every_depth
        PASS [   0.009s] ( 73/367) kiana-session-core::recovery clean_tail_with_assistant_text_is_not_treated_as_interrupted
        PASS [   0.014s] ( 74/367) kiana-session-core::recovery classification_and_plan_are_read_only
        PASS [   0.009s] ( 75/367) kiana-session-core::recovery historical_dangling_call_is_closed_in_request_view_only
        PASS [   0.010s] ( 76/367) kiana-session-core::recovery kill_between_tool_calls_and_results_synthesizes_failed_results_without_reexecution
        PASS [   0.009s] ( 77/367) kiana-session-core::recovery kill_between_user_prompt_and_assistant_replays_tail_user_once_without_new_entry
        PASS [   0.010s] ( 78/367) kiana-session-core::recovery orphan_tool_result_is_removed_from_request_view_but_kept_in_canonical_transcript
        PASS [   0.009s] ( 79/367) kiana-session-core::recovery repair_request_view_keeps_real_results_and_synthesizes_only_missing_ones
        PASS [   0.035s] ( 80/367) kiana-session-core::nested_tool_calls nested_tool_call_runner::serializes_concurrent_calls_to_sequential_tools
        PASS [   0.014s] ( 81/367) kiana-session-core::recovery repair_request_view_of_a_clean_conversation_is_identity
        PASS [   0.010s] ( 82/367) kiana-session-core::recovery synthetic_result_id_and_error_length_are_stable_and_bounded
        PASS [   0.009s] ( 83/367) kiana-session-core::session_atomic_write failed_rewrite_leaves_the_old_file_byte_identical
        PASS [   0.011s] ( 84/367) kiana-session-core::session_context_edit keeps_edits_branch_relative
        PASS [   0.011s] ( 85/367) kiana-session-core::session_context_edit applies_post_compaction_edits_to_retained_pre_compaction_entries
        PASS [   0.026s] ( 86/367) kiana-session-core::session_atomic_write stale_temp_files_are_reclaimed_on_rewrite
        PASS [   0.026s] ( 87/367) kiana-session-core::session_atomic_write successful_rewrite_is_line_complete_and_leaves_no_temp
        PASS [   0.013s] ( 88/367) kiana-session-core::session_context_edit normalizes_string_replacements_for_array_only_assistant_and_tool_result_roles
        PASS [   0.013s] ( 89/367) kiana-session-core::session_context_edit normalizes_imported_string_replacements_while_projecting_array_only_roles
        PASS [   0.011s] ( 90/367) kiana-session-core::session_context_edit omits_a_target_only_from_model_projection
        PASS [   0.010s] ( 91/367) kiana-session-core::session_context_edit replaces_only_content_and_lets_the_latest_edit_win
        PASS [   0.009s] ( 92/367) kiana-session-core::session_context_edit supports_repeated_retain_none_compactions
        PASS [   0.010s] ( 93/367) kiana-session-core::session_context_edit uses_a_self_referencing_compaction_to_retain_no_preceding_entries
        PASS [   0.010s] ( 94/367) kiana-session-core::session_context_edit uses_only_the_newest_summary_when_a_repeated_compaction_retains_entries_before_the_older_compaction
        PASS [   0.009s] ( 95/367) kiana-session-core::session_context_edit validates_replacements_and_targets_in_typescript_order
        PASS [   0.013s] ( 96/367) kiana-session-core::session_cwd detects_missing_session_cwd_from_persisted_sessions
        PASS [   0.011s] ( 97/367) kiana-session-core::session_cwd supports_overriding_the_effective_cwd_when_opening_a_session
        PASS [   0.014s] ( 98/367) kiana-session-core::session_cwd throws_a_controlled_error_before_runtime_creation_when_the_stored_cwd_is_missing
        PASS [   0.012s] ( 99/367) kiana-session-core::session_discovery_symlink discovers_a_session_through_a_directory_link_and_preserves_the_alias_path
        PASS [   0.010s] (100/367) kiana-session-core::session_discovery_symlink ignores_links_to_files
        PASS [   0.010s] (101/367) kiana-session-core::session_discovery_symlink ignores_a_broken_directory_link_without_hiding_valid_sessions
        PASS [   0.009s] (102/367) kiana-session-core::session_export json_line_serializes_like_json_stringify
        PASS [   0.010s] (103/367) kiana-session-core::session_export export_session_to_jsonl_writes_the_serialized_branch
        PASS [   0.009s] (104/367) kiana-session-core::session_export serialize_session_branch_appends_trailing_entries
        PASS [   0.009s] (105/367) kiana-session-core::session_export serialize_session_branch_writes_a_linearized_branch
        PASS [   0.010s] (106/367) kiana-session-core::session_info_modified_timestamp build_session_info_matches_typescript_on_malformed_files
        PASS [   0.021s] (107/367) kiana-session-core::session_export export_and_branched_session_preserve_raw_entries
        PASS [   0.012s] (108/367) kiana-session-core::session_info_modified_timestamp build_session_info_matches_typescript_for_unvalidated_message_content
        PASS [   0.012s] (109/367) kiana-session-core::session_info_modified_timestamp build_session_info_stringifies_raw_id_and_parent_session
        PASS [   0.010s] (110/367) kiana-session-core::session_manager_build_context context_settings_read_non_string_thinking_level_and_model_change
        PASS [   0.012s] (111/367) kiana-session-core::session_info_modified_timestamp build_session_info_uses_js_date_coercion_for_created
        PASS [   0.012s] (112/367) kiana-session-core::session_manager_build_context edge_cases::uses_last_entry_when_leaf_id_not_found
        PASS [   0.013s] (113/367) kiana-session-core::session_manager_build_context edge_cases::handles_orphaned_entries_gracefully
        PASS [   0.012s] (114/367) kiana-session-core::session_manager_build_context trivial_cases::empty_entries_returns_empty_context
        PASS [   0.009s] (115/367) kiana-session-core::session_manager_build_context trivial_cases::tracks_model_from_assistant_message
        PASS [   0.010s] (116/367) kiana-session-core::session_manager_build_context trivial_cases::single_user_message
        PASS [   0.012s] (117/367) kiana-session-core::session_manager_build_context trivial_cases::simple_conversation
        PASS [   0.039s] (118/367) kiana-session-core::session_info_modified_timestamp uses_last_user_assistant_message_timestamp_instead_of_file_mtime
        PASS [   0.012s] (119/367) kiana-session-core::session_manager_build_context trivial_cases::tracks_model_from_model_change_entry
        PASS [   0.012s] (120/367) kiana-session-core::session_manager_build_context trivial_cases::tracks_thinking_level_changes
        PASS [   0.012s] (121/367) kiana-session-core::session_manager_build_context with_branches::complex_tree_with_multiple_branches_and_compaction
        PASS [   0.012s] (122/367) kiana-session-core::session_manager_build_context with_branches::follows_path_to_specified_leaf
        PASS [   0.012s] (123/367) kiana-session-core::session_manager_build_context with_branches::includes_branch_summary_in_path
        PASS [   0.011s] (124/367) kiana-session-core::session_manager_build_context with_compaction::handles_compaction_keeping_from_first_message
        PASS [   0.011s] (125/367) kiana-session-core::session_manager_build_context with_compaction::build_context_entries_returns_compaction_aware_entries_including_custom_entries
        PASS [   0.010s] (126/367) kiana-session-core::session_manager_build_context with_compaction::includes_summary_before_kept_messages
        PASS [   0.012s] (127/367) kiana-session-core::session_manager_build_context with_compaction::multiple_compactions_uses_latest
        PASS [   0.013s] (128/367) kiana-session-core::session_manager_build_context with_compaction::keeps_settings_from_the_full_path_after_compaction
        PASS [   0.013s] (129/367) kiana-session-core::session_manager_compaction append_compaction_captures_the_current_system_message
        PASS [   0.012s] (130/367) kiana-session-core::session_manager_compaction append_compaction_omits_the_system_message_when_there_is_none
        PASS [   0.009s] (131/367) kiana-session-core::session_manager_custom_session_id session_manager_new_session_with_custom_id::allows_alphanumeric_session_ids_with_interior_punctuation
        PASS [   0.013s] (132/367) kiana-session-core::session_manager_compaction append_usage_returns_the_entry_and_omits_falsy_notes
        PASS [   0.017s] (133/367) kiana-session-core::session_manager_compaction compaction_system_message_preserves_tools_added_before_timestamp
        PASS [   0.010s] (134/367) kiana-session-core::session_manager_custom_session_id session_manager_new_session_with_custom_id::generates_a_uuidv7_id_when_constructed_without_an_explicit_id
        PASS [   0.010s] (135/367) kiana-session-core::session_manager_custom_session_id session_manager_new_session_with_custom_id::generates_a_uuidv7_id_when_creating_a_branched_session
        PASS [   0.008s] (136/367) kiana-session-core::session_manager_custom_session_id session_manager_new_session_with_custom_id::generates_a_uuidv7_id_when_options_is_provided_without_id
        PASS [   0.010s] (137/367) kiana-session-core::session_manager_custom_session_id session_manager_new_session_with_custom_id::generates_a_uuidv7_id_when_no_id_is_provided
        PASS [   0.022s] (138/367) kiana-session-core::session_manager_custom_session_id session_manager_new_session_with_custom_id::generates_a_uuidv7_id_when_forking_from_another_session_file
        PASS [   0.038s] (139/367) kiana-session-core::session_manager_custom_session_id session_manager_fork_from::copies_all_entries_unchanged_into_the_forked_session
        PASS [   0.009s] (140/367) kiana-session-core::session_manager_custom_session_id session_manager_new_session_with_custom_id::includes_the_custom_id_in_the_session_header
        PASS [   0.008s] (141/367) kiana-session-core::session_manager_custom_session_id session_manager_new_session_with_custom_id::rejects_invalid_custom_session_ids
        PASS [   0.009s] (142/367) kiana-session-core::session_manager_custom_session_id session_manager_new_session_with_custom_id::uses_the_provided_id_instead_of_generating_one
        PASS [   0.010s] (143/367) kiana-session-core::session_manager_custom_session_id session_manager_new_session_with_custom_id::uses_the_provided_id_when_creating_a_persisted_session
        PASS [   0.009s] (144/367) kiana-session-core::session_manager_custom_session_id session_manager_new_session_with_custom_id::uses_the_provided_id_when_creating_an_in_memory_session
        PASS [   0.011s] (145/367) kiana-session-core::session_manager_file_operations find_most_recent_session::ignores_jsonl_files_without_valid_session_header
        PASS [   0.012s] (146/367) kiana-session-core::session_manager_file_operations find_most_recent_session::ignores_non_jsonl_files
        PASS [   0.030s] (147/367) kiana-session-core::session_manager_custom_session_id session_manager_new_session_with_custom_id::uses_the_provided_id_when_forking_from_another_session_file
        PASS [   0.023s] (148/367) kiana-session-core::session_manager_file_operations find_most_recent_session::filters_most_recent_session_by_cwd
        PASS [   0.014s] (149/367) kiana-session-core::session_manager_file_operations find_most_recent_session::returns_null_for_empty_directory
        PASS [   0.021s] (150/367) kiana-session-core::session_manager_file_operations find_most_recent_session::returns_most_recently_modified_session
        PASS [   0.011s] (151/367) kiana-session-core::session_manager_file_operations find_most_recent_session::returns_null_for_non_existent_directory
        PASS [   0.010s] (152/367) kiana-session-core::session_manager_file_operations find_most_recent_session::returns_single_valid_session_file
        PASS [   0.010s] (153/367) kiana-session-core::session_manager_file_operations load_entries_from_file::does_not_modify_an_unterminated_malformed_final_fragment_on_load
        PASS [   0.010s] (154/367) kiana-session-core::session_manager_file_operations load_entries_from_file::does_not_modify_an_unterminated_non_session_file
        PASS [   0.012s] (155/367) kiana-session-core::session_manager_file_operations find_most_recent_session::skips_oversized_corrupt_files_and_returns_a_valid_session
        PASS [   0.021s] (156/367) kiana-session-core::session_manager_file_operations find_most_recent_session::skips_invalid_files_and_returns_valid_one
        PASS [   0.010s] (157/367) kiana-session-core::session_manager_file_operations load_entries_from_file::loads_valid_session_file
        PASS [   0.011s] (158/367) kiana-session-core::session_manager_file_operations load_entries_from_file::does_not_modify_an_unterminated_valid_record_on_load
        PASS [   0.010s] (159/367) kiana-session-core::session_manager_file_operations load_entries_from_file::reads_cwd_from_a_session_with_leading_blank_lines
        PASS [   0.012s] (160/367) kiana-session-core::session_manager_file_operations load_entries_from_file::reads_cwd_from_a_session_with_a_multi_buffer_header
        PASS [   0.010s] (161/367) kiana-session-core::session_manager_file_operations load_entries_from_file::reads_cwd_from_a_session_with_leading_malformed_lines
        PASS [   0.009s] (162/367) kiana-session-core::session_manager_file_operations load_entries_from_file::returns_empty_array_for_empty_file
        PASS [   0.009s] (163/367) kiana-session-core::session_manager_file_operations load_entries_from_file::returns_empty_array_for_malformed_json
        PASS [   0.012s] (164/367) kiana-session-core::session_manager_file_operations load_entries_from_file::returns_empty_array_for_file_without_valid_session_header
        PASS [   0.009s] (165/367) kiana-session-core::session_manager_file_operations load_entries_from_file::returns_empty_array_for_non_existent_file
        PASS [   0.009s] (166/367) kiana-session-core::session_manager_file_operations load_entries_from_file::skips_malformed_lines_but_keeps_valid_ones
        PASS [   0.045s] (167/367) kiana-session-core::session_manager_file_operations session_manager_custom_flat_session_directory::rejects_a_cancelled_session_listing
        PASS [   0.010s] (168/367) kiana-session-core::session_manager_file_operations session_manager_list_directory_errors::list_propagates_default_session_directory_creation_errors
        PASS [   0.055s] (169/367) kiana-session-core::session_manager_file_operations session_manager_custom_flat_session_directory::scopes_current_folder_apis_by_cwd_while_listing_all_flat_sessions
        PASS [   0.035s] (170/367) kiana-session-core::session_manager_file_operations session_manager_session_file_creation::appends_later_entries_to_the_file_without_rewriting_earlier_ones
        PASS [   0.040s] (171/367) kiana-session-core::session_manager_file_operations session_manager_session_file_creation::append_repairs_missing_trailing_newline_under_lease
        PASS [   0.010s] (172/367) kiana-session-core::session_manager_file_operations session_manager_session_file_creation::does_not_create_a_file_for_a_session_with_only_setup_entries
        PASS [   0.017s] (173/367) kiana-session-core::session_manager_file_operations session_manager_session_file_creation::creates_the_file_when_the_first_user_message_is_appended
        PASS [   0.021s] (174/367) kiana-session-core::session_manager_file_operations session_manager_session_file_creation::failed_first_publication_preserves_the_previous_leaf
        PASS [   0.028s] (175/367) kiana-session-core::session_manager_file_operations session_manager_set_session_file_with_corrupted_files::preserves_explicit_session_file_path_when_recovering_from_corrupted_file
        PASS [   0.023s] (176/367) kiana-session-core::session_manager_file_operations session_manager_set_session_file_with_corrupted_files::subsequent_loads_of_initialized_empty_file_work_correctly
        PASS [   0.011s] (177/367) kiana-session-core::session_manager_file_operations session_manager_set_session_file_with_corrupted_files::throws_and_preserves_non_empty_file_without_valid_header
        PASS [   0.011s] (178/367) kiana-session-core::session_manager_file_operations session_manager_set_session_file_with_corrupted_files::throws_and_preserves_non_session_jsonl_files
        PASS [   0.021s] (179/367) kiana-session-core::session_manager_file_operations session_manager_set_session_file_with_corrupted_files::truncates_and_rewrites_empty_file_with_valid_header
        PASS [   0.024s] (180/367) kiana-session-core::session_manager_find_by_id filters_exact_ids_by_cwd_in_a_custom_session_directory
        PASS [   0.024s] (181/367) kiana-session-core::session_manager_find_by_id reopens_an_exact_id_from_a_renamed_session_file
        PASS [   0.010s] (182/367) kiana-session-core::session_manager_invalid_file prints_a_friendly_error_and_preserves_non_session_file_content
        PASS [   0.010s] (183/367) kiana-session-core::session_manager_invalid_file rejects_a_file_whose_first_parsed_line_is_not_a_session_header
        PASS [   0.011s] (184/367) kiana-session-core::session_manager_labels clears_labels_with_undefined
        PASS [   0.010s] (185/367) kiana-session-core::session_manager_labels labels_are_not_included_in_build_session_context
        PASS [   0.012s] (186/367) kiana-session-core::session_manager_labels labels_are_included_in_tree_nodes
        PASS [   0.013s] (187/367) kiana-session-core::session_manager_labels labels_are_preserved_in_create_branched_session
        PASS [   0.014s] (188/367) kiana-session-core::session_manager_labels labels_not_on_path_are_not_preserved_in_create_branched_session
        PASS [   0.012s] (189/367) kiana-session-core::session_manager_labels last_label_wins
        PASS [   0.014s] (190/367) kiana-session-core::session_manager_labels labels_read_unvalidated_values_and_falsy_clears
        PASS [   0.010s] (191/367) kiana-session-core::session_manager_labels rewires_children_of_removed_labels_when_forking
        PASS [   0.010s] (192/367) kiana-session-core::session_manager_labels sets_and_gets_labels
        PASS [   0.010s] (193/367) kiana-session-core::session_manager_labels throws_when_labeling_non_existent_entry
        PASS [   0.010s] (194/367) kiana-session-core::session_manager_load_entries load_entries_from_file_rejects_a_non_object_first_line
        PASS [   0.009s] (195/367) kiana-session-core::session_manager_load_entries parse_session_entries_keeps_non_object_values
        PASS [   0.009s] (196/367) kiana-session-core::session_manager_load_entries session_manager_in_memory_with_preloaded_entries::adopts_entries_verbatim
        PASS [   0.009s] (197/367) kiana-session-core::session_manager_load_entries session_manager_in_memory_with_preloaded_entries::creates_a_header_from_the_options_when_the_entries_carry_none
        PASS [   0.010s] (198/367) kiana-session-core::session_manager_load_entries session_manager_in_memory_with_preloaded_entries::adopts_headerless_entries_as_current_version_without_migrating_them
        PASS [   0.010s] (199/367) kiana-session-core::session_manager_load_entries session_manager_in_memory_with_preloaded_entries::generates_a_session_id_when_the_options_carry_none
        PASS [   0.010s] (200/367) kiana-session-core::session_manager_load_entries session_manager_in_memory_with_preloaded_entries::keeps_the_loaded_leaf_so_appends_continue_the_conversation
        PASS [   0.009s] (201/367) kiana-session-core::session_manager_load_entries session_manager_in_memory_with_preloaded_entries::migrates_entries_restored_with_an_older_header
        PASS [   0.012s] (202/367) kiana-session-core::session_manager_load_entries session_manager_in_memory_with_preloaded_entries::never_mints_an_id_that_collides_with_a_loaded_entry
        PASS [   0.009s] (203/367) kiana-session-core::session_manager_load_entries session_manager_in_memory_with_preloaded_entries::rebuilds_labels
        PASS [   0.360s] (204/367) kiana-session-core::session_manager_file_operations load_entries_from_file::opens_compatible_sessions_beyond_the_discovery_scan_limit
        PASS [   0.009s] (205/367) kiana-session-core::session_manager_load_entries session_manager_in_memory_with_preloaded_entries::rebuilds_the_branch_structure_rather_than_a_flat_chain
        PASS [   0.009s] (206/367) kiana-session-core::session_manager_load_entries session_manager_in_memory_with_preloaded_entries::resolves_a_compaction_against_the_entry_it_was_written_against
        PASS [   0.009s] (207/367) kiana-session-core::session_manager_load_entries session_manager_in_memory_with_preloaded_entries::starts_an_empty_session_when_the_entries_are_empty
        PASS [   0.009s] (208/367) kiana-session-core::session_manager_load_entries session_manager_in_memory_with_preloaded_entries::stays_off_the_filesystem
        PASS [   0.011s] (209/367) kiana-session-core::session_manager_load_entries session_manager_in_memory_with_preloaded_entries::takes_the_session_identity_from_a_header_among_the_entries
        PASS [   0.040s] (210/367) kiana-session-core::session_manager_migration boolean_version_runs_both_migrations_like_typescript
        PASS [   0.042s] (211/367) kiana-session-core::session_manager_migration non_numeric_version_runs_no_field_migration_like_typescript
        PASS [   0.012s] (212/367) kiana-session-core::session_manager_migration should_add_id_and_parent_id_to_v1_entries
        FAIL [   0.042s] (213/367) kiana-session-core::session_manager_migration rewrite_preserves_unknown_fields_and_key_order_like_typescript
  stdout ───

    running 1 test
    test rewrite_preserves_unknown_fields_and_key_order_like_typescript ... FAILED

    failures:

    failures:
        rewrite_preserves_unknown_fields_and_key_order_like_typescript

    test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 6 filtered out; finished in 0.03s

  stderr ───

    thread 'rewrite_preserves_unknown_fields_and_key_order_like_typescript' (4846) panicked at crates/kiana-session-core/tests/session_manager_migration.rs:153:87:
    called `Result::unwrap()` on an `Err` value: Io(Custom { kind: ReadOnlyFilesystem, error: "EROFS: read-only file system, open '/home/ctyun/.kiana/agent/sessions/--tmp-fixture--/2026-12-02T06-56-04-736Z_01a23589-fa80-7334-b0d3-1d649a429414.jsonl'" })
    note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

        PASS [   0.010s] (214/367) kiana-session-core::session_manager_migration should_be_idempotent_skip_already_migrated
        PASS [   0.009s] (215/367) kiana-session-core::session_manager_paths create_uses_the_env_agent_dir_for_the_default_session_dir
        PASS [   0.009s] (216/367) kiana-session-core::session_manager_paths creates_the_default_session_dir_when_missing
        PASS [   0.010s] (217/367) kiana-session-core::session_manager_paths encodes_the_cwd_into_the_default_session_dir
        PASS [   0.039s] (218/367) kiana-session-core::session_manager_migration v1_migration_keeps_a_non_numeric_first_kept_entry_index
        PASS [   0.011s] (219/367) kiana-session-core::session_manager_repair backup_failure_aborts_migration_and_preserves_the_original
        PASS [   0.041s] (220/367) kiana-session-core::session_manager_migration v1_migration_rewrites_raw_objects_in_place
        PASS [   0.012s] (221/367) kiana-session-core::session_manager_repair doctor_reports_per_file_health
        PASS [   0.052s] (222/367) kiana-session-core::session_manager_repair backup_rotation_keeps_only_the_five_most_recent_backups
        PASS [   0.041s] (223/367) kiana-session-core::session_manager_repair migration_creates_a_backup_of_the_original_file
        PASS [   0.076s] (224/367) kiana-session-core::session_manager_repair each_migration_run_creates_its_own_backup
        PASS [   0.035s] (225/367) kiana-session-core::session_manager_repair repair_drops_malformed_lines_from_a_loadable_file
        PASS [   0.035s] (226/367) kiana-session-core::session_manager_repair repair_prepends_a_header_and_preserves_messages
        PASS [   0.026s] (227/367) kiana-session-core::session_manager_repair repair_reports_unrepairable_files_and_keeps_the_backup
        PASS [   0.039s] (228/367) kiana-session-core::session_manager_repair repair_replaces_an_invalid_session_header
        PASS [   0.049s] (229/367) kiana-session-core::session_manager_repair repair_preserves_restrictive_permissions_and_serializes_with_an_active_manager
        PASS [   0.010s] (230/367) kiana-session-core::session_manager_save_entry custom_entry_uses_the_typescript_key_order
        PASS [   0.030s] (231/367) kiana-session-core::session_manager_repair repair_truncates_a_corrupted_header_prefix
        PASS [   0.027s] (232/367) kiana-session-core::session_manager_repair repair_writes_a_header_for_an_empty_file
        PASS [   0.019s] (233/367) kiana-session-core::session_manager_save_entry entry_jsonl_fixture_round_trips_byte_exactly
        PASS [   0.015s] (234/367) kiana-session-core::session_manager_save_entry save_custom_entry::saves_custom_entries_and_includes_them_in_tree_traversal
        PASS [   0.011s] (235/367) kiana-session-core::session_manager_session_info append_session_info_collapses_newlines_and_trims
        PASS [   0.011s] (236/367) kiana-session-core::session_manager_session_info get_session_name_reads_the_latest_entry_and_trims_loaded_names
        PASS [   0.011s] (237/367) kiana-session-core::session_manager_tree_traversal append_operations::append_compaction_integrates_into_tree
        PASS [   0.011s] (238/367) kiana-session-core::session_manager_tree_traversal append_operations::append_custom_entry_integrates_into_tree
        PASS [   0.018s] (239/367) kiana-session-core::session_manager_session_info new_session_does_not_delete_the_previous_file
        PASS [   0.013s] (240/367) kiana-session-core::session_manager_tree_traversal append_operations::append_message_creates_entry_with_correct_parent_id_chain
        PASS [   0.010s] (241/367) kiana-session-core::session_manager_tree_traversal append_operations::append_model_change_integrates_into_tree
        PASS [   0.009s] (242/367) kiana-session-core::session_manager_tree_traversal append_operations::append_thinking_level_change_integrates_into_tree
        PASS [   0.010s] (243/367) kiana-session-core::session_manager_tree_traversal branch::moves_leaf_pointer_to_specified_entry
        PASS [   0.012s] (244/367) kiana-session-core::session_manager_tree_traversal append_operations::leaf_pointer_advances_after_each_append
        PASS [   0.011s] (245/367) kiana-session-core::session_manager_tree_traversal branch::new_appends_become_children_of_branch_point
        PASS [   0.013s] (246/367) kiana-session-core::session_manager_tree_traversal branch::throws_for_non_existent_entry
        PASS [   0.012s] (247/367) kiana-session-core::session_manager_tree_traversal branch_with_summary::inserts_branch_summary_with_the_source_and_destination_and_advances_leaf
        PASS [   0.013s] (248/367) kiana-session-core::session_manager_tree_traversal branch_with_summary::throws_for_non_existent_entry
        PASS [   0.015s] (249/367) kiana-session-core::session_manager_tree_traversal build_session_context_with_branches::returns_messages_from_current_branch_only
        PASS [   0.016s] (250/367) kiana-session-core::session_manager_tree_traversal create_branched_session::creates_new_session_with_path_to_specified_leaf_in_memory
        PASS [   0.013s] (251/367) kiana-session-core::session_manager_tree_traversal create_branched_session::extracts_correct_path_from_branched_tree
        PASS [   0.012s] (252/367) kiana-session-core::session_manager_tree_traversal create_branched_session::throws_for_non_existent_entry
        PASS [   0.049s] (253/367) kiana-session-core::session_manager_tree_traversal create_branched_session::does_not_duplicate_entries_when_forking_from_before_the_first_user_message
        PASS [   0.009s] (254/367) kiana-session-core::session_manager_tree_traversal get_children_and_entry_count_follow_the_index_order
        PASS [   0.011s] (255/367) kiana-session-core::session_manager_tree_traversal get_entry::returns_entry_by_id
        PASS [   0.056s] (256/367) kiana-session-core::session_manager_tree_traversal create_branched_session::preserves_tool_and_summary_usage_across_a_file_backed_reload
        PASS [   0.011s] (257/367) kiana-session-core::session_manager_tree_traversal get_entry::returns_undefined_for_non_existent_id
        PASS [   0.014s] (258/367) kiana-session-core::session_manager_tree_traversal get_leaf_entry::returns_current_leaf_entry
        PASS [   0.047s] (259/367) kiana-session-core::session_manager_tree_traversal create_branched_session::writes_file_immediately_when_forking_at_a_user_message
        PASS [   0.012s] (260/367) kiana-session-core::session_manager_tree_traversal get_leaf_entry::returns_undefined_for_empty_session
        PASS [   0.011s] (261/367) kiana-session-core::session_manager_tree_traversal get_path::returns_empty_array_for_empty_session
        PASS [   0.011s] (262/367) kiana-session-core::session_manager_tree_traversal get_path::returns_full_path_from_root_to_leaf
        PASS [   0.010s] (263/367) kiana-session-core::session_manager_tree_traversal get_path::returns_path_from_specified_entry_to_root
        PASS [   0.015s] (264/367) kiana-session-core::session_manager_tree_traversal get_path::returns_single_entry_path
        PASS [   0.013s] (265/367) kiana-session-core::session_manager_tree_traversal get_tree::handles_deep_branching
        PASS [   0.017s] (266/367) kiana-session-core::session_manager_tree_traversal get_tree::handles_multiple_branches_at_same_point
        PASS [   0.012s] (267/367) kiana-session-core::session_manager_tree_traversal get_tree::returns_single_root_for_linear_session
        PASS [   0.014s] (268/367) kiana-session-core::session_manager_tree_traversal get_tree::returns_empty_array_for_empty_session
        PASS [   0.015s] (269/367) kiana-session-core::session_manager_tree_traversal get_tree::returns_tree_with_branches_after_branch
        PASS [   0.011s] (270/367) kiana-session-core::session_retention changed_file_is_skipped_and_direct_mode_unlinks
        PASS [   0.019s] (271/367) kiana-session-core::session_retention cancellation_retains_completed_move
        PASS [   0.009s] (272/367) kiana-session-core::session_retention dry_run_does_not_create_locks_or_change_mtimes
        PASS [   0.014s] (273/367) kiana-session-core::session_retention maintenance_and_writer_locks_are_non_blocking
        PASS [   0.010s] (274/367) kiana-session-core::session_retention retention_plans_by_age_and_project_cap_and_protects_names
        PASS [   0.016s] (275/367) kiana-session-core::session_retention retention_apply_rolls_back_on_trash_collision
        PASS [   0.015s] (276/367) kiana-session-core::session_retention retention_rejects_symlinks_in_sources_locks_and_trash
        PASS [   0.013s] (277/367) kiana-session-core::session_retention settings_defaults_partial_and_disabled
        PASS [   0.010s] (278/367) kiana-session-core::session_retention settings_reject_invalid_fields
        PASS [   0.010s] (279/367) kiana-session-core::session_writer_lease child_writer_attempt
        PASS [   0.017s] (280/367) kiana-session-core::session_retention trash_manifest_restore_and_repeat_apply
        PASS [   0.021s] (281/367) kiana-session-core::session_writer_lease cross_process_writer_gets_busy_without_touching_the_file
        PASS [   0.020s] (282/367) kiana-session-core::session_writer_lease deleted_session_file_is_not_resurrected
        PASS [   0.009s] (283/367) kiana-session-core::stats excessive_json_nesting_is_counted_as_corrupt
        PASS [   0.011s] (284/367) kiana-session-core::stats missing_directory_and_cancelled_scan
        PASS [   0.029s] (285/367) kiana-session-core::session_writer_lease same_process_managers_share_one_lease_and_adopt_foreign_entries
        PASS [   0.015s] (286/367) kiana-session-core::stats filters_dates_model_and_project
        PASS [   0.016s] (287/367) kiana-session-core::stats scans_grouped_and_flat_sessions_skips_corruption
        PASS [   0.011s] (288/367) kiana-session-core::stats_cache future_version_not_destroyed
        PASS [   0.026s] (289/367) kiana-session-core::stats_cache corrupt_cache_is_rebuilt_and_cancellation_leaves_cache_in_place
        PASS [   0.010s] (290/367) kiana-session-core::stats_cache no_cache_mode_touches_nothing
        PASS [   0.017s] (291/367) kiana-session-core::stats_cache lock_held_falls_back_to_scan
        PASS [   0.045s] (292/367) kiana-session-core::stats_cache cache_reuses_hits_and_invalidates_mtime_size_and_missing_files
        PASS [   0.026s] (293/367) kiana-session-core::stats_cache v1_partial_migrates_matches_full_scan
        PASS [   0.042s] (294/367) kiana-session-core::stats_cache v0_or_missing_version_backed_up_and_rebuilt
        PASS [   0.010s] (295/367) kiana-session-core::usage_summary matches_cost_helpers
        PASS [   0.011s] (296/367) kiana-session-core::usage_totals breakdown_reads_lenient_custom_assistant_messages
        PASS [   0.013s] (297/367) kiana-session-core::usage_totals breakdown_includes_partial_usage_objects_with_nan_tokens
        PASS [   0.013s] (298/367) kiana-session-core::usage_totals marks_the_combined_total_as_provider_reported_only_when_both_totals_are
        PASS [   0.012s] (299/367) kiana-session-core::virtual_models create_virtual_model_builds_the_catalog_entry
        PASS [   0.010s] (300/367) kiana-session-core::virtual_models find_latest_response_skips_failed_responses
        PASS [   0.011s] (301/367) kiana-session-core::virtual_models find_latest_response_includes_lenient_assistant_messages
        PASS [   0.011s] (302/367) kiana-session-core::virtual_models get_branch_selection_reads_lenient_custom_assistant_messages
        PASS [   0.013s] (303/367) kiana-session-core::virtual_models get_branch_selection_falls_back_when_the_virtual_model_is_unregistered
        PASS [   0.011s] (304/367) kiana-session-core::virtual_models get_virtual_model_state_reads_the_latest_matching_entry
        PASS [   0.011s] (305/367) kiana-session-core::virtual_models unrouted_stream_reports_the_exact_error_message
        PASS [   0.012s] (306/367) kiana-session-core::virtual_models uses_the_last_model_change_without_responses_after_it
        PASS [   0.040s] (307/367) kiana-session-core::virtual_models looks_up_only_the_last_model_change
        PASS [   0.013s] (308/367) kiana-session-core::virtual_models uses_the_latest_physical_response_without_a_model_change
        PASS [   0.013s] (309/367) kiana-session-core::virtual_models with_virtual_models_delegates_image_and_classifier_support
        PASS [   0.017s] (310/367) kiana-session-core::virtual_models with_virtual_models_merges_catalogs_and_delegates
        PASS [   0.013s] (311/367) kiana-session-core::virtual_models with_virtual_models_without_a_provider_lists_only_virtual_models
        PASS [   0.013s] (312/367) kiana-session-core::work_d6_recovery_planner completion_evidence_blocks_an_undispatched_approval
        PASS [   0.011s] (313/367) kiana-session-core::work_d6_recovery_planner denied_and_expired_approval_results_mean_not_executed
        PASS [   0.013s] (314/367) kiana-session-core::work_d6_recovery_planner effect_registry_distinguishes_trusted_tools_from_advisory_hints
        PASS [   0.013s] (315/367) kiana-session-core::work_d6_recovery_planner execution_key_collision_never_runs_either_argument_version
        PASS [   0.010s] (316/367) kiana-session-core::work_d6_recovery_planner f10_unowned_stale_holder_and_stale_run_emit_audit_and_zero_writes
        PASS [   0.013s] (317/367) kiana-session-core::work_d6_recovery_planner explicit_modes_and_debug_replay_preserve_replay_boundary
        PASS [   0.189s] (318/367) kiana-session-core::usage_summary json_contract
        PASS [   0.009s] (319/367) kiana-session-core::work_d6_recovery_planner f11_provider_exhaustion_interrupts_and_allows_a_forward_resume
        PASS [   0.009s] (320/367) kiana-session-core::work_d6_recovery_planner f13_and_f14_background_loss_and_notification_deduplication
        PASS [   0.008s] (321/367) kiana-session-core::work_d6_recovery_planner f15_resume_and_pending_approval_fail_closed_on_binding_drift
        PASS [   0.008s] (322/367) kiana-session-core::work_d6_recovery_planner f16_crash_loop_survives_restart_and_only_user_can_clear_dead_letter
        PASS [   0.009s] (323/367) kiana-session-core::work_d6_recovery_planner f1_pending_approval_is_folded_before_dangling_repair
        PASS [   0.009s] (324/367) kiana-session-core::work_d6_recovery_planner f2_approval_resumes_once_only_with_ttl_live_run_and_binding
        PASS [   0.007s] (325/367) kiana-session-core::work_d6_recovery_planner f4_and_f5_use_durable_result_and_completion_evidence
        PASS [   0.009s] (326/367) kiana-session-core::work_d6_recovery_planner f3_and_f12_dispatched_approvals_and_unsafe_tools_go_unknown_without_retry
        PASS [   0.008s] (327/367) kiana-session-core::work_d6_recovery_planner f6_checkpoint_read_validates_coverage_and_v2_is_hint_only
        PASS [   0.009s] (328/367) kiana-session-core::work_d6_recovery_planner f7_and_f8_durability_failure_preserves_side_effect_semantics
        PASS [   0.008s] (329/367) kiana-session-core::work_d6_recovery_planner f9_late_receipts_use_sequences_and_preserve_current_run
        PASS [   0.008s] (330/367) kiana-session-core::work_d6_recovery_planner failure_locator_walks_only_same_run_causal_ancestors_after_checkpoint
        PASS [   0.008s] (331/367) kiana-session-core::work_d6_recovery_planner proposals_supersede_on_each_binding_change_and_apply_at_most_once
        PASS [   0.009s] (332/367) kiana-session-core::work_d6_recovery_planner recovery_json_uses_js_number_and_key_order_and_report_has_no_raw_evidence
        PASS [   0.009s] (333/367) kiana-session-core::work_d6_recovery_planner resolved_historical_outcome_unknown_does_not_freeze_next_run
        PASS [   0.010s] (334/367) kiana-session-core::work_d6_recovery_planner retry_gate_needs_all_four_conditions_and_persists_budget
        PASS [   0.009s] (335/367) kiana-session-core::work_d6_recovery_planner stale_current_receipt_is_rejected_before_any_approval_dispatch
        PASS [   0.009s] (336/367) kiana-session-core::work_d6_recovery_planner three_source_conflict_cites_each_contradiction_and_freezes_the_work
        PASS [   0.025s] (337/367) kiana-session-core::work_protocol envelope_fields
        PASS [   0.026s] (338/367) kiana-session-core::work_protocol event_variants
        PASS [   0.028s] (339/367) kiana-session-core::work_protocol golden_roundtrip
        PASS [   0.022s] (340/367) kiana-session-core::work_protocol_contract command_result_error_envelope_shapes
        PASS [   0.008s] (341/367) kiana-session-core::work_protocol_contract deep_link_resolution_is_read_only
        PASS [   0.079s] (342/367) kiana-session-core::work_d6_recovery_planner sha256_covers_empty_two_padding_blocks_and_multiple_input_blocks
        PASS [   0.009s] (343/367) kiana-session-core::work_protocol_contract evidence_paths_and_wire_display_sanitization
        PASS [   0.024s] (344/367) kiana-session-core::work_protocol_contract dynamic_contract_projections_roundtrip_and_validate
        PASS [   0.022s] (345/367) kiana-session-core::work_protocol_contract envelope_event_required_fields
        PASS [   0.009s] (346/367) kiana-session-core::work_protocol_contract focus_params_are_required_and_identity_is_connection_owned
        PASS [   0.008s] (347/367) kiana-session-core::work_protocol_contract framing_edge_cases_and_byte_stability
        PASS [   0.023s] (348/367) kiana-session-core::work_protocol_contract four_leases_are_independent
        PASS [   0.031s] (349/367) kiana-session-core::work_protocol_contract hello_negotiation_and_limit_clamping
        PASS [   0.031s] (350/367) kiana-session-core::work_protocol_contract independent_acknowledgements_and_read_projections
        PASS [   0.027s] (351/367) kiana-session-core::work_protocol_contract legacy_manifest_agrees_with_rpc_sources_and_goldens
        PASS [   0.024s] (352/367) kiana-session-core::work_protocol_contract legacy_surface_and_deprecated_methods
        PASS [   0.049s] (353/367) kiana-session-core::work_protocol_contract protocol_methods_and_events_have_fixtures
        PASS [   0.077s] (354/367) kiana-session-core::work_protocol_contract protocol_manifest_matches_committed_files
        PASS [   0.027s] (355/367) kiana-session-core::work_protocol_contract schema_v4_is_read_only
        PASS [   0.027s] (356/367) kiana-session-core::work_protocol_contract security_and_message_key_registry
        PASS [   0.028s] (357/367) kiana-session-core::work_protocol_contract ui_error_eight_fields_and_recovery_actions
        PASS [   0.014s] (358/367) kiana-session-core::work_protocol_replay delta_coalescing_preserves_refs_and_fact_barriers
        PASS [   0.026s] (359/367) kiana-session-core::work_protocol_replay future_focus_resolution_and_schema_remain_read_only
        PASS [   0.024s] (360/367) kiana-session-core::work_protocol_replay lanes_order_cross_work_and_dedupe_by_work_and_seq
        PASS [   0.032s] (361/367) kiana-session-core::work_protocol_replay malformed_delta_is_atomic_and_recovery_requires_snapshot
        PASS [   0.031s] (362/367) kiana-session-core::work_protocol_replay malformed_dynamic_payload_does_not_consume_its_sequence
        PASS [   0.053s] (363/367) kiana-session-core::work_protocol_replay snapshot_delta_convergence_200_events
        PASS [   0.028s] (364/367) kiana-session-core::work_protocol_replay unknown_receipt_state_and_heartbeat_do_not_imply_success
        PASS [   0.524s] (365/367) kiana-session-core::work_protocol_contract framing_boundaries_and_recovery
        PASS [   0.571s] (366/367) kiana-session-core::work_protocol_replay replay_all_jsonl_fixtures
        PASS [  24.168s] (367/367) kiana-session-core::session_manager_file_operations load_entries_from_file::opens_session_files_larger_than_nodes_max_string_length
────────────
     Summary [  24.717s] 367 tests run: 366 passed, 1 failed, 0 skipped
        FAIL [   0.042s] (213/367) kiana-session-core::session_manager_migration rewrite_preserves_unknown_fields_and_key_order_like_typescript
error: test run failed
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-session-core --test-threads 4</code>，退出码 0</summary>

```text
    Finished `test` profile [unoptimized] target(s) in 0.51s
────────────
 Nextest run ID 91202b63-abb6-43a1-a5af-9674821721f9 with nextest profile: default
    Starting 367 tests across 42 binaries
        PASS [   0.009s] (  1/367) kiana-session-core compaction_support::tests::rollback_helper_restores_entries_and_leaf
        PASS [   0.009s] (  2/367) kiana-session-core compaction_support::tests::snapshot_tracks_appends
        PASS [   0.009s] (  3/367) kiana-session-core compaction_support::tests::concurrent_modification_is_rejected
        PASS [   0.010s] (  4/367) kiana-session-core compaction_support::tests::multi_append_transaction_rolls_back_everything
        PASS [   0.008s] (  5/367) kiana-session-core session_manager::tests::incomplete_utf8_suffix_detection
        PASS [   0.007s] (  6/367) kiana-session-core session_manager::tests::trims_like_javascript
        PASS [   0.009s] (  7/367) kiana-session-core compaction_support::tests::successful_commit_appends_exactly_one_entry
        PASS [   0.008s] (  8/367) kiana-session-core::cache_stats cache_miss_math_propagates_nan_like_javascript
        PASS [   0.010s] (  9/367) kiana-session-core session_manager::tests::validates_session_ids_like_the_ts_regex
        PASS [   0.009s] ( 10/367) kiana-session-core::cache_stats collect_cache_misses::maps_counted_misses_to_their_assistant_messages_by_reference
        PASS [   0.008s] ( 11/367) kiana-session-core::cache_stats compute_cache_waste::accumulates_missed_tokens_and_cost_across_turns
        PASS [   0.025s] ( 12/367) kiana-session-core session_manager::tests::backup_names_get_a_sequence_suffix_on_collision
        PASS [   0.008s] ( 13/367) kiana-session-core::cache_stats compute_cache_waste::counts_misses_caused_by_model_switches
        PASS [   0.008s] ( 14/367) kiana-session-core::cache_stats compute_cache_waste::counts_nothing_for_healthy_sessions
        PASS [   0.008s] ( 15/367) kiana-session-core::cache_stats compute_cache_waste::skips_the_turn_after_a_compaction_reset
        PASS [   0.009s] ( 16/367) kiana-session-core::cache_stats compute_cache_waste::skips_providers_that_report_no_cache_activity
        PASS [   0.011s] ( 17/367) kiana-session-core::cache_stats detect_cache_miss_tests::detects_a_miss_on_a_just_completed_message_with_idle_time
        PASS [   0.012s] ( 18/367) kiana-session-core::cache_stats counts_cache_misses_on_lenient_custom_assistant_messages
        PASS [   0.008s] ( 19/367) kiana-session-core::cache_stats detect_cache_miss_tests::returns_undefined_for_healthy_turns
        PASS [   0.009s] ( 20/367) kiana-session-core::cache_stats detect_cache_miss_tests::flags_model_switches_on_detected_misses
        PASS [   0.008s] ( 21/367) kiana-session-core::cache_stats detect_cache_miss_tests::uses_only_cache_warm_usage_entries_as_cache_refreshes
        PASS [   0.008s] ( 22/367) kiana-session-core::cache_stats detect_cache_miss_tests::returns_undefined_for_the_first_turn_of_a_session
        PASS [   0.010s] ( 23/367) kiana-session-core::cache_stats malformed_compaction_and_branch_summary_entries_reset_the_scan
        PASS [   0.007s] ( 24/367) kiana-session-core::cost_summary totals_match_session_stats_in_file_order
        PASS [   0.008s] ( 25/367) kiana-session-core::cost_summary_lines counts_plus_minus
        PASS [   0.008s] ( 26/367) kiana-session-core::cost_summary_lines missing_patch_is_unknown
        PASS [   0.010s] ( 27/367) kiana-session-core::fork_compaction_label_boundary preserves_compaction_context_when_a_fork_removes_the_boundary_label
        PASS [   0.011s] ( 28/367) kiana-session-core::gate_regressions compaction_missing_summary_omits_key_and_renders_undefined
        PASS [   0.021s] ( 29/367) kiana-session-core::gate_regressions branched_session_omits_missing_label_timestamp
        PASS [   0.022s] ( 30/367) kiana-session-core::gate_regressions branched_session_preserves_non_string_label_timestamp
        PASS [   0.015s] ( 31/367) kiana-session-core::gate_regressions id_less_object_tail_makes_leaf_undefined_and_omits_parent_id
        PASS [   0.008s] ( 32/367) kiana-session-core::gate_regressions nested_call_recorder_counts_raw_argument_bytes
        PASS [   0.008s] ( 33/367) kiana-session-core::gate_regressions nested_call_recorder_keeps_raw_arguments
        PASS [   0.030s] ( 34/367) kiana-session-core::gate_regressions find_most_recent_session_empty_cwd_does_not_filter
        PASS [   0.013s] ( 35/367) kiana-session-core::gate_regressions non_string_id_entry_is_counted_and_raw_id_preserved
        PASS [   0.009s] ( 36/367) kiana-session-core::gate_regressions non_string_summary_uses_raw_value
        PASS [   0.008s] ( 37/367) kiana-session-core::gate_regressions partial_cache_warm_usage_sets_previous_request_baseline
        PASS [   0.016s] ( 38/367) kiana-session-core::gate_regressions null_id_entry_keeps_null_leaf
        PASS [   0.008s] ( 39/367) kiana-session-core::gate_regressions usage_breakdown_reads_raw_message_of_unknown_entry
        PASS [   0.019s] ( 40/367) kiana-session-core::gate_regressions raw_non_object_tail_makes_leaf_undefined_and_omits_parent_id
        PASS [   0.009s] ( 41/367) kiana-session-core::gate_review_round3 cache_warm_usage_entry_model_key_uses_raw_provider_and_model
        PASS [   0.009s] ( 42/367) kiana-session-core::gate_review_round3 compaction_system_message_keeps_extra_keys_from_raw_entry
        PASS [   0.009s] ( 43/367) kiana-session-core::gate_review_round3 custom_message_omits_absent_display_and_custom_type
        PASS [   0.009s] ( 44/367) kiana-session-core::gate_review_round3 custom_message_projects_loose_custom_type_and_display
        PASS [   0.008s] ( 45/367) kiana-session-core::gate_review_round3 get_latest_compaction_entry_accepts_malformed_fields
        PASS [   0.012s] ( 46/367) kiana-session-core::gate_review_round3 non_string_first_kept_entry_id_does_not_match_string_entry_id
        PASS [   0.009s] ( 47/367) kiana-session-core::gate_review_round3 usage_breakdown_interpolates_missing_provider_and_model_as_undefined
        PASS [   0.009s] ( 48/367) kiana-session-core::lax_message_content compaction_projection_skips_lenient_system_messages
        PASS [   0.009s] ( 49/367) kiana-session-core::lax_message_content context_edit_string_replacement_on_lenient_assistant_messages
        PASS [   0.008s] ( 50/367) kiana-session-core::lax_message_content context_settings_reads_models_from_lenient_assistant_messages
        PASS [   0.009s] ( 51/367) kiana-session-core::lax_message_content context_messages_preserve_extra_keys_of_file_loaded_standard_messages
        PASS [   0.009s] ( 52/367) kiana-session-core::lax_message_content keeps_valid_message_content_untouched_when_loading_session_entries
        PASS [   0.009s] ( 53/367) kiana-session-core::lax_message_content normalizes_null_content_when_loading_custom_message_entries
        PASS [   0.011s] ( 54/367) kiana-session-core::lax_message_content normalizes_null_or_missing_content_when_loading_session_message_entries
        PASS [   0.008s] ( 55/367) kiana-session-core::messages bash_execution_to_text_covers_output_exit_code_and_truncation
        PASS [   0.008s] ( 56/367) kiana-session-core::messages convert_to_llm_drops_excluded_bash_and_unknown_roles
        PASS [   0.010s] ( 57/367) kiana-session-core::messages convert_to_llm_keeps_messages_with_malformed_fields
        PASS [   0.009s] ( 58/367) kiana-session-core::messages convert_to_llm_maps_custom_roles_to_user_text
        PASS [   0.009s] ( 59/367) kiana-session-core::messages convert_to_llm_passes_standard_messages_through
        PASS [   0.009s] ( 60/367) kiana-session-core::messages convert_to_llm_retains_lenient_standard_role_messages
        PASS [   0.008s] ( 61/367) kiana-session-core::messages create_branch_summary_message_matches_the_session_shape
        PASS [   0.008s] ( 62/367) kiana-session-core::messages create_compaction_summary_message_matches_the_session_shape
        PASS [   0.009s] ( 63/367) kiana-session-core::messages create_custom_message_matches_the_session_shape
        PASS [   0.008s] ( 64/367) kiana-session-core::messages custom_message_conversions_round_trip
        PASS [   0.008s] ( 65/367) kiana-session-core::messages summary_constants_match_the_typescript_templates
        PASS [   0.008s] ( 66/367) kiana-session-core::messages text_blocks_keep_the_typescript_shape
        PASS [   0.010s] ( 67/367) kiana-session-core::nested_tool_calls nested_call_recorder::caps_the_total_argument_size_and_marks_unfinished_calls_incomplete
        PASS [   0.011s] ( 68/367) kiana-session-core::nested_tool_calls nested_call_recorder::omits_oversized_arguments_and_drops_calls_beyond_the_limit
        PASS [   0.008s] ( 69/367) kiana-session-core::nested_tool_calls nested_tool_call_runner::assigns_ids_below_the_caller_emits_events_with_the_parent_id_and_records_the_calls
        PASS [   0.008s] ( 70/367) kiana-session-core::nested_tool_calls nested_tool_call_runner::records_calls_of_nested_tools_on_the_model_issued_call
        PASS [   0.009s] ( 71/367) kiana-session-core::nested_tool_calls nested_tool_call_runner::sums_the_usage_of_nested_results_at_every_depth
        PASS [   0.180s] ( 72/367) kiana-session-core::cost_summary json_contract
        PASS [   0.010s] ( 73/367) kiana-session-core::recovery classification_and_plan_are_read_only
        PASS [   0.011s] ( 74/367) kiana-session-core::recovery clean_tail_with_assistant_text_is_not_treated_as_interrupted
        PASS [   0.010s] ( 75/367) kiana-session-core::recovery historical_dangling_call_is_closed_in_request_view_only
        PASS [   0.011s] ( 76/367) kiana-session-core::recovery kill_between_tool_calls_and_results_synthesizes_failed_results_without_reexecution
        PASS [   0.010s] ( 77/367) kiana-session-core::recovery kill_between_user_prompt_and_assistant_replays_tail_user_once_without_new_entry
        PASS [   0.011s] ( 78/367) kiana-session-core::recovery orphan_tool_result_is_removed_from_request_view_but_kept_in_canonical_transcript
        PASS [   0.034s] ( 79/367) kiana-session-core::nested_tool_calls nested_tool_call_runner::serializes_concurrent_calls_to_sequential_tools
        PASS [   0.012s] ( 80/367) kiana-session-core::recovery repair_request_view_keeps_real_results_and_synthesizes_only_missing_ones
        PASS [   0.010s] ( 81/367) kiana-session-core::recovery repair_request_view_of_a_clean_conversation_is_identity
        PASS [   0.010s] ( 82/367) kiana-session-core::recovery synthetic_result_id_and_error_length_are_stable_and_bounded
        PASS [   0.010s] ( 83/367) kiana-session-core::session_atomic_write failed_rewrite_leaves_the_old_file_byte_identical
        PASS [   0.009s] ( 84/367) kiana-session-core::session_context_edit keeps_edits_branch_relative
        PASS [   0.013s] ( 85/367) kiana-session-core::session_context_edit applies_post_compaction_edits_to_retained_pre_compaction_entries
        PASS [   0.023s] ( 86/367) kiana-session-core::session_atomic_write stale_temp_files_are_reclaimed_on_rewrite
        PASS [   0.010s] ( 87/367) kiana-session-core::session_context_edit normalizes_imported_string_replacements_while_projecting_array_only_roles
        PASS [   0.024s] ( 88/367) kiana-session-core::session_atomic_write successful_rewrite_is_line_complete_and_leaves_no_temp
        PASS [   0.012s] ( 89/367) kiana-session-core::session_context_edit normalizes_string_replacements_for_array_only_assistant_and_tool_result_roles
        PASS [   0.010s] ( 90/367) kiana-session-core::session_context_edit replaces_only_content_and_lets_the_latest_edit_win
        PASS [   0.011s] ( 91/367) kiana-session-core::session_context_edit omits_a_target_only_from_model_projection
        PASS [   0.009s] ( 92/367) kiana-session-core::session_context_edit supports_repeated_retain_none_compactions
        PASS [   0.010s] ( 93/367) kiana-session-core::session_context_edit uses_a_self_referencing_compaction_to_retain_no_preceding_entries
        PASS [   0.009s] ( 94/367) kiana-session-core::session_context_edit validates_replacements_and_targets_in_typescript_order
        PASS [   0.008s] ( 95/367) kiana-session-core::session_cwd detects_missing_session_cwd_from_persisted_sessions
        PASS [   0.011s] ( 96/367) kiana-session-core::session_context_edit uses_only_the_newest_summary_when_a_repeated_compaction_retains_entries_before_the_older_compaction
        PASS [   0.009s] ( 97/367) kiana-session-core::session_cwd supports_overriding_the_effective_cwd_when_opening_a_session
        PASS [   0.009s] ( 98/367) kiana-session-core::session_cwd throws_a_controlled_error_before_runtime_creation_when_the_stored_cwd_is_missing
        PASS [   0.009s] ( 99/367) kiana-session-core::session_discovery_symlink ignores_a_broken_directory_link_without_hiding_valid_sessions
        PASS [   0.010s] (100/367) kiana-session-core::session_discovery_symlink discovers_a_session_through_a_directory_link_and_preserves_the_alias_path
        PASS [   0.010s] (101/367) kiana-session-core::session_discovery_symlink ignores_links_to_files
        PASS [   0.009s] (102/367) kiana-session-core::session_export json_line_serializes_like_json_stringify
        PASS [   0.010s] (103/367) kiana-session-core::session_export export_session_to_jsonl_writes_the_serialized_branch
        PASS [   0.008s] (104/367) kiana-session-core::session_export serialize_session_branch_appends_trailing_entries
        PASS [   0.009s] (105/367) kiana-session-core::session_export serialize_session_branch_writes_a_linearized_branch
        PASS [   0.012s] (106/367) kiana-session-core::session_info_modified_timestamp build_session_info_matches_typescript_for_unvalidated_message_content
        PASS [   0.023s] (107/367) kiana-session-core::session_export export_and_branched_session_preserve_raw_entries
        PASS [   0.010s] (108/367) kiana-session-core::session_info_modified_timestamp build_session_info_matches_typescript_on_malformed_files
        PASS [   0.010s] (109/367) kiana-session-core::session_info_modified_timestamp build_session_info_stringifies_raw_id_and_parent_session
        PASS [   0.009s] (110/367) kiana-session-core::session_manager_build_context context_settings_read_non_string_thinking_level_and_model_change
        PASS [   0.011s] (111/367) kiana-session-core::session_info_modified_timestamp build_session_info_uses_js_date_coercion_for_created
        PASS [   0.010s] (112/367) kiana-session-core::session_manager_build_context edge_cases::handles_orphaned_entries_gracefully
        PASS [   0.009s] (113/367) kiana-session-core::session_manager_build_context trivial_cases::empty_entries_returns_empty_context
        PASS [   0.011s] (114/367) kiana-session-core::session_manager_build_context edge_cases::uses_last_entry_when_leaf_id_not_found
        PASS [   0.009s] (115/367) kiana-session-core::session_manager_build_context trivial_cases::simple_conversation
        PASS [   0.010s] (116/367) kiana-session-core::session_manager_build_context trivial_cases::single_user_message
        PASS [   0.010s] (117/367) kiana-session-core::session_manager_build_context trivial_cases::tracks_model_from_assistant_message
        PASS [   0.008s] (118/367) kiana-session-core::session_manager_build_context trivial_cases::tracks_model_from_model_change_entry
        PASS [   0.036s] (119/367) kiana-session-core::session_info_modified_timestamp uses_last_user_assistant_message_timestamp_instead_of_file_mtime
        PASS [   0.010s] (120/367) kiana-session-core::session_manager_build_context trivial_cases::tracks_thinking_level_changes
        PASS [   0.010s] (121/367) kiana-session-core::session_manager_build_context with_branches::complex_tree_with_multiple_branches_and_compaction
        PASS [   0.010s] (122/367) kiana-session-core::session_manager_build_context with_branches::follows_path_to_specified_leaf
        PASS [   0.009s] (123/367) kiana-session-core::session_manager_build_context with_branches::includes_branch_summary_in_path
        PASS [   0.009s] (124/367) kiana-session-core::session_manager_build_context with_compaction::build_context_entries_returns_compaction_aware_entries_including_custom_entries
        PASS [   0.009s] (125/367) kiana-session-core::session_manager_build_context with_compaction::handles_compaction_keeping_from_first_message
        PASS [   0.009s] (126/367) kiana-session-core::session_manager_build_context with_compaction::includes_summary_before_kept_messages
        PASS [   0.010s] (127/367) kiana-session-core::session_manager_build_context with_compaction::keeps_settings_from_the_full_path_after_compaction
        PASS [   0.008s] (128/367) kiana-session-core::session_manager_build_context with_compaction::multiple_compactions_uses_latest
        PASS [   0.012s] (129/367) kiana-session-core::session_manager_compaction append_compaction_captures_the_current_system_message
        PASS [   0.009s] (130/367) kiana-session-core::session_manager_compaction append_compaction_omits_the_system_message_when_there_is_none
        PASS [   0.008s] (131/367) kiana-session-core::session_manager_compaction append_usage_returns_the_entry_and_omits_falsy_notes
        PASS [   0.009s] (132/367) kiana-session-core::session_manager_compaction compaction_system_message_preserves_tools_added_before_timestamp
        PASS [   0.008s] (133/367) kiana-session-core::session_manager_custom_session_id session_manager_new_session_with_custom_id::allows_alphanumeric_session_ids_with_interior_punctuation
        PASS [   0.007s] (134/367) kiana-session-core::session_manager_custom_session_id session_manager_new_session_with_custom_id::generates_a_uuidv7_id_when_constructed_without_an_explicit_id
        PASS [   0.009s] (135/367) kiana-session-core::session_manager_custom_session_id session_manager_new_session_with_custom_id::generates_a_uuidv7_id_when_creating_a_branched_session
        PASS [   0.007s] (136/367) kiana-session-core::session_manager_custom_session_id session_manager_new_session_with_custom_id::generates_a_uuidv7_id_when_no_id_is_provided
        PASS [   0.008s] (137/367) kiana-session-core::session_manager_custom_session_id session_manager_new_session_with_custom_id::generates_a_uuidv7_id_when_options_is_provided_without_id
        PASS [   0.008s] (138/367) kiana-session-core::session_manager_custom_session_id session_manager_new_session_with_custom_id::includes_the_custom_id_in_the_session_header
        PASS [   0.029s] (139/367) kiana-session-core::session_manager_custom_session_id session_manager_fork_from::copies_all_entries_unchanged_into_the_forked_session
        PASS [   0.022s] (140/367) kiana-session-core::session_manager_custom_session_id session_manager_new_session_with_custom_id::generates_a_uuidv7_id_when_forking_from_another_session_file
        PASS [   0.008s] (141/367) kiana-session-core::session_manager_custom_session_id session_manager_new_session_with_custom_id::rejects_invalid_custom_session_ids
        PASS [   0.009s] (142/367) kiana-session-core::session_manager_custom_session_id session_manager_new_session_with_custom_id::uses_the_provided_id_instead_of_generating_one
        PASS [   0.009s] (143/367) kiana-session-core::session_manager_custom_session_id session_manager_new_session_with_custom_id::uses_the_provided_id_when_creating_a_persisted_session
        PASS [   0.009s] (144/367) kiana-session-core::session_manager_custom_session_id session_manager_new_session_with_custom_id::uses_the_provided_id_when_creating_an_in_memory_session
        PASS [   0.008s] (145/367) kiana-session-core::session_manager_file_operations find_most_recent_session::ignores_non_jsonl_files
        PASS [   0.010s] (146/367) kiana-session-core::session_manager_file_operations find_most_recent_session::ignores_jsonl_files_without_valid_session_header
        PASS [   0.019s] (147/367) kiana-session-core::session_manager_custom_session_id session_manager_new_session_with_custom_id::uses_the_provided_id_when_forking_from_another_session_file
        PASS [   0.021s] (148/367) kiana-session-core::session_manager_file_operations find_most_recent_session::filters_most_recent_session_by_cwd
        PASS [   0.009s] (149/367) kiana-session-core::session_manager_file_operations find_most_recent_session::returns_null_for_empty_directory
        PASS [   0.009s] (150/367) kiana-session-core::session_manager_file_operations find_most_recent_session::returns_null_for_non_existent_directory
        PASS [   0.021s] (151/367) kiana-session-core::session_manager_file_operations find_most_recent_session::returns_most_recently_modified_session
        PASS [   0.013s] (152/367) kiana-session-core::session_manager_file_operations find_most_recent_session::returns_single_valid_session_file
        PASS [   0.014s] (153/367) kiana-session-core::session_manager_file_operations find_most_recent_session::skips_oversized_corrupt_files_and_returns_a_valid_session
        PASS [   0.009s] (154/367) kiana-session-core::session_manager_file_operations load_entries_from_file::does_not_modify_an_unterminated_non_session_file
        PASS [   0.010s] (155/367) kiana-session-core::session_manager_file_operations load_entries_from_file::does_not_modify_an_unterminated_malformed_final_fragment_on_load
        PASS [   0.023s] (156/367) kiana-session-core::session_manager_file_operations find_most_recent_session::skips_invalid_files_and_returns_valid_one
        PASS [   0.012s] (157/367) kiana-session-core::session_manager_file_operations load_entries_from_file::does_not_modify_an_unterminated_valid_record_on_load
        PASS [   0.011s] (158/367) kiana-session-core::session_manager_file_operations load_entries_from_file::loads_valid_session_file
        PASS [   0.012s] (159/367) kiana-session-core::session_manager_file_operations load_entries_from_file::reads_cwd_from_a_session_with_a_multi_buffer_header
        PASS [   0.009s] (160/367) kiana-session-core::session_manager_file_operations load_entries_from_file::reads_cwd_from_a_session_with_leading_blank_lines
        PASS [   0.009s] (161/367) kiana-session-core::session_manager_file_operations load_entries_from_file::reads_cwd_from_a_session_with_leading_malformed_lines
        PASS [   0.008s] (162/367) kiana-session-core::session_manager_file_operations load_entries_from_file::returns_empty_array_for_empty_file
        PASS [   0.009s] (163/367) kiana-session-core::session_manager_file_operations load_entries_from_file::returns_empty_array_for_file_without_valid_session_header
        PASS [   0.008s] (164/367) kiana-session-core::session_manager_file_operations load_entries_from_file::returns_empty_array_for_malformed_json
        PASS [   0.008s] (165/367) kiana-session-core::session_manager_file_operations load_entries_from_file::returns_empty_array_for_non_existent_file
        PASS [   0.008s] (166/367) kiana-session-core::session_manager_file_operations load_entries_from_file::skips_malformed_lines_but_keeps_valid_ones
        PASS [   0.045s] (167/367) kiana-session-core::session_manager_file_operations session_manager_custom_flat_session_directory::rejects_a_cancelled_session_listing
        PASS [   0.012s] (168/367) kiana-session-core::session_manager_file_operations session_manager_list_directory_errors::list_propagates_default_session_directory_creation_errors
        PASS [   0.057s] (169/367) kiana-session-core::session_manager_file_operations session_manager_custom_flat_session_directory::scopes_current_folder_apis_by_cwd_while_listing_all_flat_sessions
        PASS [   0.029s] (170/367) kiana-session-core::session_manager_file_operations session_manager_session_file_creation::appends_later_entries_to_the_file_without_rewriting_earlier_ones
        PASS [   0.037s] (171/367) kiana-session-core::session_manager_file_operations session_manager_session_file_creation::append_repairs_missing_trailing_newline_under_lease
        PASS [   0.016s] (172/367) kiana-session-core::session_manager_file_operations session_manager_session_file_creation::creates_the_file_when_the_first_user_message_is_appended
        PASS [   0.009s] (173/367) kiana-session-core::session_manager_file_operations session_manager_session_file_creation::does_not_create_a_file_for_a_session_with_only_setup_entries
        PASS [   0.015s] (174/367) kiana-session-core::session_manager_file_operations session_manager_session_file_creation::failed_first_publication_preserves_the_previous_leaf
        PASS [   0.024s] (175/367) kiana-session-core::session_manager_file_operations session_manager_set_session_file_with_corrupted_files::preserves_explicit_session_file_path_when_recovering_from_corrupted_file
        PASS [   0.011s] (176/367) kiana-session-core::session_manager_file_operations session_manager_set_session_file_with_corrupted_files::throws_and_preserves_non_empty_file_without_valid_header
        PASS [   0.024s] (177/367) kiana-session-core::session_manager_file_operations session_manager_set_session_file_with_corrupted_files::subsequent_loads_of_initialized_empty_file_work_correctly
        PASS [   0.010s] (178/367) kiana-session-core::session_manager_file_operations session_manager_set_session_file_with_corrupted_files::throws_and_preserves_non_session_jsonl_files
        PASS [   0.020s] (179/367) kiana-session-core::session_manager_file_operations session_manager_set_session_file_with_corrupted_files::truncates_and_rewrites_empty_file_with_valid_header
        PASS [   0.025s] (180/367) kiana-session-core::session_manager_find_by_id filters_exact_ids_by_cwd_in_a_custom_session_directory
        PASS [   0.009s] (181/367) kiana-session-core::session_manager_invalid_file prints_a_friendly_error_and_preserves_non_session_file_content
        PASS [   0.019s] (182/367) kiana-session-core::session_manager_find_by_id reopens_an_exact_id_from_a_renamed_session_file
        PASS [   0.008s] (183/367) kiana-session-core::session_manager_invalid_file rejects_a_file_whose_first_parsed_line_is_not_a_session_header
        PASS [   0.008s] (184/367) kiana-session-core::session_manager_labels clears_labels_with_undefined
        PASS [   0.008s] (185/367) kiana-session-core::session_manager_labels labels_are_not_included_in_build_session_context
        PASS [   0.009s] (186/367) kiana-session-core::session_manager_labels labels_are_included_in_tree_nodes
        PASS [   0.009s] (187/367) kiana-session-core::session_manager_labels labels_not_on_path_are_not_preserved_in_create_branched_session
        PASS [   0.010s] (188/367) kiana-session-core::session_manager_labels labels_are_preserved_in_create_branched_session
        PASS [   0.011s] (189/367) kiana-session-core::session_manager_labels last_label_wins
        PASS [   0.016s] (190/367) kiana-session-core::session_manager_labels labels_read_unvalidated_values_and_falsy_clears
        PASS [   0.010s] (191/367) kiana-session-core::session_manager_labels rewires_children_of_removed_labels_when_forking
        PASS [   0.009s] (192/367) kiana-session-core::session_manager_labels sets_and_gets_labels
        PASS [   0.009s] (193/367) kiana-session-core::session_manager_labels throws_when_labeling_non_existent_entry
        PASS [   0.010s] (194/367) kiana-session-core::session_manager_load_entries load_entries_from_file_rejects_a_non_object_first_line
        PASS [   0.011s] (195/367) kiana-session-core::session_manager_load_entries parse_session_entries_keeps_non_object_values
        PASS [   0.009s] (196/367) kiana-session-core::session_manager_load_entries session_manager_in_memory_with_preloaded_entries::adopts_entries_verbatim
        PASS [   0.017s] (197/367) kiana-session-core::session_manager_load_entries session_manager_in_memory_with_preloaded_entries::adopts_headerless_entries_as_current_version_without_migrating_them
        PASS [   0.011s] (198/367) kiana-session-core::session_manager_load_entries session_manager_in_memory_with_preloaded_entries::creates_a_header_from_the_options_when_the_entries_carry_none
        PASS [   0.009s] (199/367) kiana-session-core::session_manager_load_entries session_manager_in_memory_with_preloaded_entries::generates_a_session_id_when_the_options_carry_none
        PASS [   0.008s] (200/367) kiana-session-core::session_manager_load_entries session_manager_in_memory_with_preloaded_entries::keeps_the_loaded_leaf_so_appends_continue_the_conversation
        PASS [   0.008s] (201/367) kiana-session-core::session_manager_load_entries session_manager_in_memory_with_preloaded_entries::migrates_entries_restored_with_an_older_header
        PASS [   0.011s] (202/367) kiana-session-core::session_manager_load_entries session_manager_in_memory_with_preloaded_entries::never_mints_an_id_that_collides_with_a_loaded_entry
        PASS [   0.009s] (203/367) kiana-session-core::session_manager_load_entries session_manager_in_memory_with_preloaded_entries::rebuilds_labels
        PASS [   0.009s] (204/367) kiana-session-core::session_manager_load_entries session_manager_in_memory_with_preloaded_entries::rebuilds_the_branch_structure_rather_than_a_flat_chain
        PASS [   0.008s] (205/367) kiana-session-core::session_manager_load_entries session_manager_in_memory_with_preloaded_entries::resolves_a_compaction_against_the_entry_it_was_written_against
        PASS [   0.008s] (206/367) kiana-session-core::session_manager_load_entries session_manager_in_memory_with_preloaded_entries::stays_off_the_filesystem
        PASS [   0.009s] (207/367) kiana-session-core::session_manager_load_entries session_manager_in_memory_with_preloaded_entries::starts_an_empty_session_when_the_entries_are_empty
        PASS [   0.010s] (208/367) kiana-session-core::session_manager_load_entries session_manager_in_memory_with_preloaded_entries::takes_the_session_identity_from_a_header_among_the_entries
        PASS [   0.375s] (209/367) kiana-session-core::session_manager_file_operations load_entries_from_file::opens_compatible_sessions_beyond_the_discovery_scan_limit
        PASS [   0.041s] (210/367) kiana-session-core::session_manager_migration boolean_version_runs_both_migrations_like_typescript
        PASS [   0.034s] (211/367) kiana-session-core::session_manager_migration non_numeric_version_runs_no_field_migration_like_typescript
        PASS [   0.015s] (212/367) kiana-session-core::session_manager_migration should_add_id_and_parent_id_to_v1_entries
        PASS [   0.012s] (213/367) kiana-session-core::session_manager_migration should_be_idempotent_skip_already_migrated
        PASS [   0.040s] (214/367) kiana-session-core::session_manager_migration rewrite_preserves_unknown_fields_and_key_order_like_typescript
        PASS [   0.012s] (215/367) kiana-session-core::session_manager_paths create_uses_the_env_agent_dir_for_the_default_session_dir
        PASS [   0.011s] (216/367) kiana-session-core::session_manager_paths creates_the_default_session_dir_when_missing
        PASS [   0.034s] (217/367) kiana-session-core::session_manager_migration v1_migration_keeps_a_non_numeric_first_kept_entry_index
        PASS [   0.010s] (218/367) kiana-session-core::session_manager_paths encodes_the_cwd_into_the_default_session_dir
        PASS [   0.037s] (219/367) kiana-session-core::session_manager_migration v1_migration_rewrites_raw_objects_in_place
        PASS [   0.010s] (220/367) kiana-session-core::session_manager_repair backup_failure_aborts_migration_and_preserves_the_original
        PASS [   0.011s] (221/367) kiana-session-core::session_manager_repair doctor_reports_per_file_health
        PASS [   0.029s] (222/367) kiana-session-core::session_manager_repair backup_rotation_keeps_only_the_five_most_recent_backups
        PASS [   0.046s] (223/367) kiana-session-core::session_manager_repair migration_creates_a_backup_of_the_original_file
        PASS [   0.031s] (224/367) kiana-session-core::session_manager_repair repair_drops_malformed_lines_from_a_loadable_file
        PASS [   0.059s] (225/367) kiana-session-core::session_manager_repair each_migration_run_creates_its_own_backup
        PASS [   0.030s] (226/367) kiana-session-core::session_manager_repair repair_prepends_a_header_and_preserves_messages
        PASS [   0.025s] (227/367) kiana-session-core::session_manager_repair repair_replaces_an_invalid_session_header
        PASS [   0.038s] (228/367) kiana-session-core::session_manager_repair repair_preserves_restrictive_permissions_and_serializes_with_an_active_manager
        PASS [   0.015s] (229/367) kiana-session-core::session_manager_repair repair_reports_unrepairable_files_and_keeps_the_backup
        PASS [   0.010s] (230/367) kiana-session-core::session_manager_save_entry custom_entry_uses_the_typescript_key_order
        PASS [   0.027s] (231/367) kiana-session-core::session_manager_repair repair_truncates_a_corrupted_header_prefix
        PASS [   0.025s] (232/367) kiana-session-core::session_manager_repair repair_writes_a_header_for_an_empty_file
        PASS [   0.016s] (233/367) kiana-session-core::session_manager_save_entry entry_jsonl_fixture_round_trips_byte_exactly
        PASS [   0.012s] (234/367) kiana-session-core::session_manager_save_entry save_custom_entry::saves_custom_entries_and_includes_them_in_tree_traversal
        PASS [   0.009s] (235/367) kiana-session-core::session_manager_session_info append_session_info_collapses_newlines_and_trims
        PASS [   0.012s] (236/367) kiana-session-core::session_manager_session_info get_session_name_reads_the_latest_entry_and_trims_loaded_names
        PASS [   0.011s] (237/367) kiana-session-core::session_manager_tree_traversal append_operations::append_compaction_integrates_into_tree
        PASS [   0.016s] (238/367) kiana-session-core::session_manager_session_info new_session_does_not_delete_the_previous_file
        PASS [   0.009s] (239/367) kiana-session-core::session_manager_tree_traversal append_operations::append_message_creates_entry_with_correct_parent_id_chain
        PASS [   0.009s] (240/367) kiana-session-core::session_manager_tree_traversal append_operations::append_custom_entry_integrates_into_tree
        PASS [   0.012s] (241/367) kiana-session-core::session_manager_tree_traversal append_operations::append_model_change_integrates_into_tree
        PASS [   0.010s] (242/367) kiana-session-core::session_manager_tree_traversal append_operations::leaf_pointer_advances_after_each_append
        PASS [   0.011s] (243/367) kiana-session-core::session_manager_tree_traversal append_operations::append_thinking_level_change_integrates_into_tree
        PASS [   0.010s] (244/367) kiana-session-core::session_manager_tree_traversal branch::moves_leaf_pointer_to_specified_entry
        PASS [   0.008s] (245/367) kiana-session-core::session_manager_tree_traversal branch::new_appends_become_children_of_branch_point
        PASS [   0.008s] (246/367) kiana-session-core::session_manager_tree_traversal branch::throws_for_non_existent_entry
        PASS [   0.009s] (247/367) kiana-session-core::session_manager_tree_traversal branch_with_summary::inserts_branch_summary_with_the_source_and_destination_and_advances_leaf
        PASS [   0.009s] (248/367) kiana-session-core::session_manager_tree_traversal branch_with_summary::throws_for_non_existent_entry
        PASS [   0.009s] (249/367) kiana-session-core::session_manager_tree_traversal build_session_context_with_branches::returns_messages_from_current_branch_only
        PASS [   0.009s] (250/367) kiana-session-core::session_manager_tree_traversal create_branched_session::extracts_correct_path_from_branched_tree
        PASS [   0.010s] (251/367) kiana-session-core::session_manager_tree_traversal create_branched_session::creates_new_session_with_path_to_specified_leaf_in_memory
        PASS [   0.008s] (252/367) kiana-session-core::session_manager_tree_traversal create_branched_session::throws_for_non_existent_entry
        PASS [   0.048s] (253/367) kiana-session-core::session_manager_tree_traversal create_branched_session::does_not_duplicate_entries_when_forking_from_before_the_first_user_message
        PASS [   0.047s] (254/367) kiana-session-core::session_manager_tree_traversal create_branched_session::preserves_tool_and_summary_usage_across_a_file_backed_reload
        PASS [   0.010s] (255/367) kiana-session-core::session_manager_tree_traversal get_children_and_entry_count_follow_the_index_order
        PASS [   0.043s] (256/367) kiana-session-core::session_manager_tree_traversal create_branched_session::writes_file_immediately_when_forking_at_a_user_message
        PASS [   0.008s] (257/367) kiana-session-core::session_manager_tree_traversal get_entry::returns_undefined_for_non_existent_id
        PASS [   0.009s] (258/367) kiana-session-core::session_manager_tree_traversal get_entry::returns_entry_by_id
        PASS [   0.009s] (259/367) kiana-session-core::session_manager_tree_traversal get_leaf_entry::returns_current_leaf_entry
        PASS [   0.009s] (260/367) kiana-session-core::session_manager_tree_traversal get_leaf_entry::returns_undefined_for_empty_session
        PASS [   0.009s] (261/367) kiana-session-core::session_manager_tree_traversal get_path::returns_empty_array_for_empty_session
        PASS [   0.011s] (262/367) kiana-session-core::session_manager_tree_traversal get_path::returns_full_path_from_root_to_leaf
        PASS [   0.010s] (263/367) kiana-session-core::session_manager_tree_traversal get_path::returns_single_entry_path
        PASS [   0.010s] (264/367) kiana-session-core::session_manager_tree_traversal get_path::returns_path_from_specified_entry_to_root
        PASS [   0.010s] (265/367) kiana-session-core::session_manager_tree_traversal get_tree::handles_deep_branching
        PASS [   0.008s] (266/367) kiana-session-core::session_manager_tree_traversal get_tree::returns_empty_array_for_empty_session
        PASS [   0.009s] (267/367) kiana-session-core::session_manager_tree_traversal get_tree::handles_multiple_branches_at_same_point
        PASS [   0.009s] (268/367) kiana-session-core::session_manager_tree_traversal get_tree::returns_single_root_for_linear_session
        PASS [   0.009s] (269/367) kiana-session-core::session_manager_tree_traversal get_tree::returns_tree_with_branches_after_branch
        PASS [   0.015s] (270/367) kiana-session-core::session_retention cancellation_retains_completed_move
        PASS [   0.009s] (271/367) kiana-session-core::session_retention changed_file_is_skipped_and_direct_mode_unlinks
        PASS [   0.010s] (272/367) kiana-session-core::session_retention dry_run_does_not_create_locks_or_change_mtimes
        PASS [   0.011s] (273/367) kiana-session-core::session_retention retention_plans_by_age_and_project_cap_and_protects_names
        PASS [   0.015s] (274/367) kiana-session-core::session_retention maintenance_and_writer_locks_are_non_blocking
        PASS [   0.021s] (275/367) kiana-session-core::session_retention retention_apply_rolls_back_on_trash_collision
        PASS [   0.009s] (276/367) kiana-session-core::session_retention settings_defaults_partial_and_disabled
        PASS [   0.010s] (277/367) kiana-session-core::session_retention retention_rejects_symlinks_in_sources_locks_and_trash
        PASS [   0.009s] (278/367) kiana-session-core::session_retention settings_reject_invalid_fields
        PASS [   0.010s] (279/367) kiana-session-core::session_writer_lease child_writer_attempt
        PASS [   0.016s] (280/367) kiana-session-core::session_retention trash_manifest_restore_and_repeat_apply
        PASS [   0.020s] (281/367) kiana-session-core::session_writer_lease cross_process_writer_gets_busy_without_touching_the_file
        PASS [   0.018s] (282/367) kiana-session-core::session_writer_lease deleted_session_file_is_not_resurrected
        PASS [   0.011s] (283/367) kiana-session-core::stats excessive_json_nesting_is_counted_as_corrupt
        PASS [   0.016s] (284/367) kiana-session-core::stats filters_dates_model_and_project
        PASS [   0.033s] (285/367) kiana-session-core::session_writer_lease same_process_managers_share_one_lease_and_adopt_foreign_entries
        PASS [   0.012s] (286/367) kiana-session-core::stats missing_directory_and_cancelled_scan
        PASS [   0.012s] (287/367) kiana-session-core::stats scans_grouped_and_flat_sessions_skips_corruption
        PASS [   0.012s] (288/367) kiana-session-core::stats_cache future_version_not_destroyed
        PASS [   0.028s] (289/367) kiana-session-core::stats_cache corrupt_cache_is_rebuilt_and_cancellation_leaves_cache_in_place
        PASS [   0.016s] (290/367) kiana-session-core::stats_cache lock_held_falls_back_to_scan
        PASS [   0.010s] (291/367) kiana-session-core::stats_cache no_cache_mode_touches_nothing
        PASS [   0.044s] (292/367) kiana-session-core::stats_cache cache_reuses_hits_and_invalidates_mtime_size_and_missing_files
        PASS [   0.029s] (293/367) kiana-session-core::stats_cache v1_partial_migrates_matches_full_scan
        PASS [   0.009s] (294/367) kiana-session-core::usage_summary matches_cost_helpers
        PASS [   0.043s] (295/367) kiana-session-core::stats_cache v0_or_missing_version_backed_up_and_rebuilt
        PASS [   0.010s] (296/367) kiana-session-core::usage_totals breakdown_includes_partial_usage_objects_with_nan_tokens
        PASS [   0.010s] (297/367) kiana-session-core::usage_totals breakdown_reads_lenient_custom_assistant_messages
        PASS [   0.009s] (298/367) kiana-session-core::usage_totals marks_the_combined_total_as_provider_reported_only_when_both_totals_are
        PASS [   0.009s] (299/367) kiana-session-core::virtual_models create_virtual_model_builds_the_catalog_entry
        PASS [   0.009s] (300/367) kiana-session-core::virtual_models find_latest_response_includes_lenient_assistant_messages
        PASS [   0.009s] (301/367) kiana-session-core::virtual_models find_latest_response_skips_failed_responses
        PASS [   0.009s] (302/367) kiana-session-core::virtual_models get_branch_selection_reads_lenient_custom_assistant_messages
        PASS [   0.010s] (303/367) kiana-session-core::virtual_models get_branch_selection_falls_back_when_the_virtual_model_is_unregistered
        PASS [   0.009s] (304/367) kiana-session-core::virtual_models get_virtual_model_state_reads_the_latest_matching_entry
        PASS [   0.010s] (305/367) kiana-session-core::virtual_models unrouted_stream_reports_the_exact_error_message
        PASS [   0.010s] (306/367) kiana-session-core::virtual_models uses_the_last_model_change_without_responses_after_it
        PASS [   0.030s] (307/367) kiana-session-core::virtual_models looks_up_only_the_last_model_change
        PASS [   0.009s] (308/367) kiana-session-core::virtual_models uses_the_latest_physical_response_without_a_model_change
        PASS [   0.008s] (309/367) kiana-session-core::virtual_models with_virtual_models_delegates_image_and_classifier_support
        PASS [   0.009s] (310/367) kiana-session-core::virtual_models with_virtual_models_without_a_provider_lists_only_virtual_models
        PASS [   0.010s] (311/367) kiana-session-core::virtual_models with_virtual_models_merges_catalogs_and_delegates
        PASS [   0.010s] (312/367) kiana-session-core::work_d6_recovery_planner completion_evidence_blocks_an_undispatched_approval
        PASS [   0.011s] (313/367) kiana-session-core::work_d6_recovery_planner denied_and_expired_approval_results_mean_not_executed
        PASS [   0.008s] (314/367) kiana-session-core::work_d6_recovery_planner execution_key_collision_never_runs_either_argument_version
        PASS [   0.010s] (315/367) kiana-session-core::work_d6_recovery_planner effect_registry_distinguishes_trusted_tools_from_advisory_hints
        PASS [   0.009s] (316/367) kiana-session-core::work_d6_recovery_planner f10_unowned_stale_holder_and_stale_run_emit_audit_and_zero_writes
        PASS [   0.009s] (317/367) kiana-session-core::work_d6_recovery_planner explicit_modes_and_debug_replay_preserve_replay_boundary
        PASS [   0.009s] (318/367) kiana-session-core::work_d6_recovery_planner f13_and_f14_background_loss_and_notification_deduplication
        PASS [   0.009s] (319/367) kiana-session-core::work_d6_recovery_planner f11_provider_exhaustion_interrupts_and_allows_a_forward_resume
        PASS [   0.009s] (320/367) kiana-session-core::work_d6_recovery_planner f15_resume_and_pending_approval_fail_closed_on_binding_drift
        PASS [   0.009s] (321/367) kiana-session-core::work_d6_recovery_planner f16_crash_loop_survives_restart_and_only_user_can_clear_dead_letter
        PASS [   0.008s] (322/367) kiana-session-core::work_d6_recovery_planner f1_pending_approval_is_folded_before_dangling_repair
        PASS [   0.008s] (323/367) kiana-session-core::work_d6_recovery_planner f2_approval_resumes_once_only_with_ttl_live_run_and_binding
        PASS [   0.183s] (324/367) kiana-session-core::usage_summary json_contract
        PASS [   0.008s] (325/367) kiana-session-core::work_d6_recovery_planner f4_and_f5_use_durable_result_and_completion_evidence
        PASS [   0.010s] (326/367) kiana-session-core::work_d6_recovery_planner f3_and_f12_dispatched_approvals_and_unsafe_tools_go_unknown_without_retry
        PASS [   0.009s] (327/367) kiana-session-core::work_d6_recovery_planner f7_and_f8_durability_failure_preserves_side_effect_semantics
        PASS [   0.011s] (328/367) kiana-session-core::work_d6_recovery_planner f6_checkpoint_read_validates_coverage_and_v2_is_hint_only
        PASS [   0.009s] (329/367) kiana-session-core::work_d6_recovery_planner f9_late_receipts_use_sequences_and_preserve_current_run
        PASS [   0.008s] (330/367) kiana-session-core::work_d6_recovery_planner failure_locator_walks_only_same_run_causal_ancestors_after_checkpoint
        PASS [   0.009s] (331/367) kiana-session-core::work_d6_recovery_planner proposals_supersede_on_each_binding_change_and_apply_at_most_once
        PASS [   0.009s] (332/367) kiana-session-core::work_d6_recovery_planner recovery_json_uses_js_number_and_key_order_and_report_has_no_raw_evidence
        PASS [   0.009s] (333/367) kiana-session-core::work_d6_recovery_planner retry_gate_needs_all_four_conditions_and_persists_budget
        PASS [   0.012s] (334/367) kiana-session-core::work_d6_recovery_planner resolved_historical_outcome_unknown_does_not_freeze_next_run
        PASS [   0.011s] (335/367) kiana-session-core::work_d6_recovery_planner stale_current_receipt_is_rejected_before_any_approval_dispatch
        PASS [   0.012s] (336/367) kiana-session-core::work_d6_recovery_planner three_source_conflict_cites_each_contradiction_and_freezes_the_work
        PASS [   0.031s] (337/367) kiana-session-core::work_protocol envelope_fields
        PASS [   0.032s] (338/367) kiana-session-core::work_protocol event_variants
        PASS [   0.023s] (339/367) kiana-session-core::work_protocol_contract command_result_error_envelope_shapes
        PASS [   0.032s] (340/367) kiana-session-core::work_protocol golden_roundtrip
        PASS [   0.011s] (341/367) kiana-session-core::work_protocol_contract deep_link_resolution_is_read_only
        PASS [   0.111s] (342/367) kiana-session-core::work_d6_recovery_planner sha256_covers_empty_two_padding_blocks_and_multiple_input_blocks
        PASS [   0.028s] (343/367) kiana-session-core::work_protocol_contract dynamic_contract_projections_roundtrip_and_validate
        PASS [   0.030s] (344/367) kiana-session-core::work_protocol_contract envelope_event_required_fields
        PASS [   0.009s] (345/367) kiana-session-core::work_protocol_contract focus_params_are_required_and_identity_is_connection_owned
        PASS [   0.011s] (346/367) kiana-session-core::work_protocol_contract evidence_paths_and_wire_display_sanitization
        PASS [   0.016s] (347/367) kiana-session-core::work_protocol_contract framing_edge_cases_and_byte_stability
        PASS [   0.028s] (348/367) kiana-session-core::work_protocol_contract four_leases_are_independent
        PASS [   0.024s] (349/367) kiana-session-core::work_protocol_contract hello_negotiation_and_limit_clamping
        PASS [   0.032s] (350/367) kiana-session-core::work_protocol_contract independent_acknowledgements_and_read_projections
        PASS [   0.032s] (351/367) kiana-session-core::work_protocol_contract legacy_manifest_agrees_with_rpc_sources_and_goldens
        PASS [   0.025s] (352/367) kiana-session-core::work_protocol_contract legacy_surface_and_deprecated_methods
        PASS [   0.048s] (353/367) kiana-session-core::work_protocol_contract protocol_methods_and_events_have_fixtures
        PASS [   0.022s] (354/367) kiana-session-core::work_protocol_contract schema_v4_is_read_only
        PASS [   0.090s] (355/367) kiana-session-core::work_protocol_contract protocol_manifest_matches_committed_files
        PASS [   0.027s] (356/367) kiana-session-core::work_protocol_contract security_and_message_key_registry
        PASS [   0.012s] (357/367) kiana-session-core::work_protocol_replay delta_coalescing_preserves_refs_and_fact_barriers
        PASS [   0.031s] (358/367) kiana-session-core::work_protocol_contract ui_error_eight_fields_and_recovery_actions
        PASS [   0.033s] (359/367) kiana-session-core::work_protocol_replay future_focus_resolution_and_schema_remain_read_only
        PASS [   0.033s] (360/367) kiana-session-core::work_protocol_replay lanes_order_cross_work_and_dedupe_by_work_and_seq
        PASS [   0.023s] (361/367) kiana-session-core::work_protocol_replay malformed_dynamic_payload_does_not_consume_its_sequence
        PASS [   0.024s] (362/367) kiana-session-core::work_protocol_replay malformed_delta_is_atomic_and_recovery_requires_snapshot
        PASS [   0.071s] (363/367) kiana-session-core::work_protocol_replay snapshot_delta_convergence_200_events
        PASS [   0.023s] (364/367) kiana-session-core::work_protocol_replay unknown_receipt_state_and_heartbeat_do_not_imply_success
        PASS [   0.511s] (365/367) kiana-session-core::work_protocol_contract framing_boundaries_and_recovery
        PASS [   0.498s] (366/367) kiana-session-core::work_protocol_replay replay_all_jsonl_fixtures
        PASS [  23.835s] (367/367) kiana-session-core::session_manager_file_operations load_entries_from_file::opens_session_files_larger_than_nodes_max_string_length
────────────
     Summary [  24.314s] 367 tests run: 367 passed, 0 skipped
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

<details>
<summary><code>python3 scripts/check_wasm_portability.py --strict-all</code>，退出码 0</summary>

```text
[PASS] kiana-json (enforced, blockers=0)
[PASS] kiana-telemetry (enforced, blockers=0)
[PASS] kiana-ai (enforced, blockers=0)
[PASS] kiana-agent-core (enforced, blockers=0)
[PASS] kiana-compaction (enforced, blockers=0)
[PASS] kiana-session-core (enforced, blockers=0)
[PASS] kiana-sdk (enforced, blockers=0)
WASM portability checks: PASS (strict-all)
```

</details>

<details>
<summary><code>cargo clippy -p kiana-session-core --all-targets --no-deps -- -D warnings --cap-lints warn</code>，退出码 0</summary>

```text
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
    Checking kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
    Checking kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
    Checking kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
    Checking kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
warning: large size difference between variants
   --> crates/kiana-session-core/src/recovery.rs:246:1
    |
246 | /   pub enum RecoveryContinuation {
247 | |       /// `InterruptedPrompt`：把尾部 user 原样重放一次。
248 | | /     ReplayUser {
249 | | |         /// 尾部 user 的条目 id；调用方用它做去重（同一个 id 只允许重放一次）。
250 | | |         entry_id: String,
251 | | |         /// 原消息。
252 | | |         message: AgentMessage,
253 | | |     },
    | | |_____- the largest variant contains at least 616 bytes
254 | |       /// `InterruptedTurn`：把合成的 failed tool result 作为下一轮输入。
255 | | /     SyntheticToolResults {
256 | | |         /// 合成结果（顺序与悬挂调用一致）。
257 | | |         messages: Vec<AgentMessage>,
258 | | |     },
    | | |_____- the second-largest variant contains at least 24 bytes
259 | |   }
    | |___^ the entire enum is at least 616 bytes
    |
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#large_enum_variant
    = note: `-D clippy::large-enum-variant` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(clippy::large_enum_variant)]`
    = note: the `clippy::large_enum_variant` lint ignores `-D warnings`
help: consider boxing the large fields or introducing indirection in some other way to reduce the total size of the enum
    |
252 -         message: AgentMessage,
252 +         message: Box<AgentMessage>,
    |

warning: `kiana-session-core` (lib) generated 1 warning
warning: `kiana-session-core` (lib test) generated 1 warning (1 duplicate)
warning: using `chunks_exact` with a constant chunk size
   --> crates/kiana-session-core/tests/work_protocol_contract.rs:621:59
    |
621 |     for ((name, spec), pair) in methods.iter().zip(frames.chunks_exact(2)) {
    |                                                           ^^^^^^^^^^^^^^^
    |
help: consider using `as_chunks::<2>()` instead
   --> crates/kiana-session-core/tests/work_protocol_contract.rs:621:59
    |
621 |     for ((name, spec), pair) in methods.iter().zip(frames.chunks_exact(2)) {
    |                                                           ^^^^^^^^^^^^^^^
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#chunks_exact_to_as_chunks
    = note: `-D clippy::chunks-exact-to-as-chunks` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(clippy::chunks_exact_to_as_chunks)]`
    = note: the `clippy::chunks_exact_to_as_chunks` lint ignores `-D warnings`

warning: `kiana-session-core` (test "work_protocol_contract") generated 1 warning
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 25.55s
```

</details>
