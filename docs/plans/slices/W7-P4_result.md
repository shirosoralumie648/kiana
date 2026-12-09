# W7-P4 中文结果报告

已将 `crates/kiana-memory/src/store.rs` 的 1,422 行磁盘版本拆为 `src/store/` 目录模块。旧文件已移除，原有 4 项内联测试已迁移到 `store/tests.rs`。

## 结构与兼容性

| 文件 | 职责 | 文件总行数 | 最长生产函数行数 |
| --- | --- | ---: | ---: |
| `mod.rs` | 模块文档、公开类型和常量、原路径的导出、作用域打开和加锁 | 417 | 13 |
| `entries.rs` | 单条读取、主题文件枚举与损坏条目备份 | 103 | 50 |
| `index.rs` | 快照、索引解析、重建与排序 | 168 | 49 |
| `manifest.rs` | 召回清单扫描、文件头读取与时间计算 | 145 | 66 |
| `summary.rs` | 摘要读取、版本检查和写入 | 57 | 34 |
| `forget.rs` | 遗忘级联、墓碑读写及索引更新 | 150 | 89 |
| `persistence.rs` | 文件备份、同目录临时文件写入、同步与重命名 | 61 | 40 |
| `write_batch.rs` | 批次校验、操作应用、主题提交与失败回滚 | 353 | 98 |
| `tests.rs` | 原内联模块的 4 项单元测试 | 115 | 测试文件豁免 |

- 对照开工前的磁盘快照，核对了全部 143 行注释、47 个公开或 `pub(crate)` 声明及 56 个公开字段。原公开类型和常量仍定义在 `store`，移动的函数通过原路径可达，crate 根导出和 Wave 4 的 `sync_layers` 保持兼容。跨子模块调用的私有辅助方法仅在 `store` 模块树内可见。
- 批次仍在同一把跨进程锁内重读 revision、按输入顺序应用内存操作并核验预算。主题文件更新成功后才尝试切换索引。切换失败时，按逆序尝试恢复已覆盖的主题并删除新增主题。待删除的旧主题在索引切换成功后才移除。原故障注入测试随代码迁移。
- 摘要的版本兼容、单文件的同步与原子重命名、损坏文件备份、墓碑序列化均沿用磁盘版本的实现。禁用的四种 `serde_json` 写接口扫描结果为 0。
- 本次工作涉及原 `store.rs`、`store/`、`tests/governance.rs` 的序列化调用、`tests/sync_layers.rs` 的策略夹具和本报告。根 `Cargo.toml`、根 `Cargo.lock` 和 `kiana-memory/Cargo.toml` 的开工前后 SHA-256 校验一致。未引入依赖，Git 操作均为只读。

## 验收结果

六条命令均使用任务指定的环境变量。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 验收命令 | 退出码 | 实际结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-memory -- --check` | 0 | 通过，输出为空 |
| `cargo check -p kiana-memory --all-targets` | 0 | 通过，全目标完成编译检查 |
| `cargo clippy -p kiana-memory --all-targets -- -D warnings` | 0 | 通过，零警告 |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-memory --no-deps` | 0 | 通过，生成文档，零警告 |
| `cargo nextest run -p kiana-memory --test-threads 4` | 0 | 通过，10 个测试二进制，90 项通过，0 项跳过 |
| `python3 scripts/check_architecture.py --check-ratchet` | 0 | 通过，扫描 1,610 个文件，使用 533 条基线记录 |

前两次严格 Clippy 均退出 101，依次报告两个既有测试诊断。将 `tests/governance.rs:248` 的禁用序列化调用改为已有的 `kiana_json::stringify` 和 `serde_json::to_value`，保留墓碑隐私断言。将 `tests/sync_layers.rs` 的测试夹具改为直接构造同样的策略值，保留全部断言和生产同步接口。两处修改完成后复跑了表中的全部六条命令。

Nextest 通过了索引失败回滚测试 `store::tests::failed_index_switch_restores_every_topic`，并通过了 Wave 4 的全部 12 项 `sync_layers` 集成测试。生成的 Rustdoc 中也核对了 crate 根、`store` 模块及 `MemoryService::rebuild_index_with` 的文档链接。

## 命令原始输出

以下合并记录各命令的标准输出和标准错误。最终的 `cargo fmt` 退出码为 0，输出为空。

<details>
<summary><code>cargo check -p kiana-memory --all-targets</code>（退出码 0）</summary>

```text
    Blocking waiting for file lock on build directory
    Checking kiana-memory v0.1.0 (/home/ctyun/code/kiana/crates/kiana-memory)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 17s
```

</details>

<details>
<summary><code>cargo clippy -p kiana-memory --all-targets -- -D warnings</code>（退出码 0）</summary>

```text
    Blocking waiting for file lock on build directory
    Checking kiana-memory v0.1.0 (/home/ctyun/code/kiana/crates/kiana-memory)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 17s
```

</details>

<details>
<summary><code>RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-memory --no-deps</code>（退出码 0）</summary>

```text
    Blocking waiting for file lock on build directory
 Documenting kiana-memory v0.1.0 (/home/ctyun/code/kiana/crates/kiana-memory)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 43s
   Generated /data/cargo-target/doc/kiana_memory/index.html and 1 other file
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-memory --test-threads 4</code>（退出码 0）</summary>

```text
    Blocking waiting for file lock on build directory
    Finished `test` profile [unoptimized] target(s) in 50.79s
────────────
 Nextest run ID 0976f3e2-94b7-40c3-b34e-1ffbe2bc656f with nextest profile: default
    Starting 90 tests across 10 binaries
        PASS [   0.009s] ( 1/90) kiana-memory entry::tests::markdown_emphasis_labels_are_accepted
        PASS [   0.010s] ( 2/90) kiana-memory entry::tests::file_bytes_round_trip
        PASS [   0.010s] ( 3/90) kiana-memory entry::tests::json_string_has_stable_escaping_and_round_trips
        PASS [   0.012s] ( 4/90) kiana-memory entry::tests::feedback_requires_why_and_how
        PASS [   0.010s] ( 5/90) kiana-memory extract::tests::plan_filters_current_subagent_and_too_new
        PASS [   0.011s] ( 6/90) kiana-memory entry::tests::slug_is_stable_and_bounded
        PASS [   0.013s] ( 7/90) kiana-memory extract::tests::same_batch_source_key_collision_targets_the_new_unique_id
        PASS [   0.012s] ( 8/90) kiana-memory extract::tests::watermark_uses_session_tiebreak
        PASS [   0.016s] ( 9/90) kiana-memory index::tests::empty_index_round_trips
        PASS [   0.009s] (10/90) kiana-memory index::tests::entry_lines_are_bounded
        PASS [   0.008s] (11/90) kiana-memory index::tests::future_version_is_reported
        PASS [   0.010s] (12/90) kiana-memory index::tests::noncanonical_index_is_rejected
        PASS [   0.021s] (13/90) kiana-memory index::tests::truncation_has_exactly_one_warning_and_respects_caps
        PASS [   0.061s] (14/90) kiana-memory extract::tests::stale_lease_is_taken_over
        PASS [   0.012s] (15/90) kiana-memory recall::delimiter_tests::memory_fields_cannot_introduce_context_delimiters
        PASS [   0.090s] (16/90) kiana-memory extract::tests::commit_keeps_the_existing_session_tiebreak_when_none_is_provided
        PASS [   0.038s] (17/90) kiana-memory redact::tests::ordinary_words_are_untouched
        PASS [   0.069s] (18/90) kiana-memory lock::tests::lock_times_out_when_already_held
        PASS [   0.042s] (19/90) kiana-memory redact::tests::common_secrets_are_redacted
        PASS [   0.041s] (20/90) kiana-memory service::tests::denied_write_creates_audit_and_no_entry
        PASS [   0.038s] (21/90) kiana-memory service::tests::forget_store_error_is_audited
        PASS [   0.074s] (22/90) kiana-memory service::tests::audit_failure_is_not_silently_ignored
        PASS [   0.028s] (23/90) kiana-memory store::tests::atomic_write_leaves_no_temp_files
        PASS [   0.047s] (24/90) kiana-memory service::tests::rejected_maintenance_operations_are_audited
        PASS [   0.009s] (25/90) kiana-memory store::tests::corrupt_index_is_backed_up_and_refused
        PASS [   0.083s] (26/90) kiana-memory service::tests::write_redacts_secret_before_disk
        PASS [   0.057s] (27/90) kiana-memory store::tests::batch_failure_leaves_store_unchanged
        PASS [   0.126s] (28/90) kiana-memory store::tests::failed_index_switch_restores_every_topic
        PASS [   0.349s] (29/90) kiana-memory service::tests::concurrent_audit_appends_stay_well_formed
        PASS [   0.011s] (30/90) kiana-memory::extraction auto_extract_is_disabled_by_default
        PASS [   0.201s] (31/90) kiana-memory::concurrency two_processes_writing_concurrently_do_not_corrupt_the_index
        PASS [   0.077s] (32/90) kiana-memory::extraction commit_rejects_a_stale_revision
        PASS [   0.036s] (33/90) kiana-memory::extraction current_subagent_and_too_new_sessions_are_skipped
        PASS [   0.407s] (34/90) kiana-memory::concurrency losing_writer_times_out_and_winner_entry_is_parseable
        PASS [   0.009s] (35/90) kiana-memory::extraction load_failure_after_claim_releases_the_lease
        PASS [   0.190s] (36/90) kiana-memory::extraction daily_budget_stops_further_runs_on_the_same_day
        PASS [   0.244s] (37/90) kiana-memory::extraction crashed_consolidation_is_retried_after_stale_lease_without_duplicates
        PASS [   0.178s] (38/90) kiana-memory::extraction persistent_scan_failures_enter_retry_backoff
        PASS [   0.061s] (39/90) kiana-memory::extraction provider_failure_releases_lease_and_keeps_watermark
        PASS [   0.121s] (40/90) kiana-memory::extraction two_phase_extraction_redacts_everything_and_advances_watermark
        PASS [   0.094s] (41/90) kiana-memory::governance every_operation_gets_one_audit_record
        PASS [   0.032s] (42/90) kiana-memory::governance hostile_gate_blocks_write_and_audits_the_rejection
        PASS [   0.178s] (43/90) kiana-memory::governance approval_pins_full_entry_bytes_and_rejects_toctou_changes
        PASS [   0.065s] (44/90) kiana-memory::governance snapshot_is_frozen_mid_session_and_refreshes_after_compaction
        PASS [   0.182s] (45/90) kiana-memory::governance forget_writes_body_scrubbed_tombstones_and_cascades_derived_entries
        PASS [   0.085s] (46/90) kiana-memory::governance staging_is_read_only_and_approval_is_the_gated_write
        PASS [   0.012s] (47/90) kiana-memory::index_and_validation every_rendered_entry_line_is_bounded_even_for_huge_fields
        PASS [   0.038s] (48/90) kiana-memory::index_and_validation feedback_missing_why_returns_field_error_and_leaves_files_untouched
        PASS [   0.105s] (49/90) kiana-memory::governance two_approvals_based_on_the_same_pinned_bytes_cannot_both_apply
        PASS [   0.043s] (50/90) kiana-memory::index_and_validation feedback_missing_how_to_apply_returns_field_error_and_leaves_files_untouched
        PASS [   0.021s] (51/90) kiana-memory::index_and_validation five_hundred_entries_index_stays_within_caps_with_one_warning
        PASS [   0.022s] (52/90) kiana-memory::lock_timeout kernel_releases_lock_when_holder_is_killed
        PASS [   0.010s] (53/90) kiana-memory::lock_timeout open_existing_leaves_uninitialized_paths_unmodified
        PASS [   0.010s] (54/90) kiana-memory::lock_timeout read_summary_handles_missing_blank_and_versioned_text
        PASS [   0.065s] (55/90) kiana-memory::index_and_validation valid_feedback_with_markdown_labels_is_written
        PASS [   0.011s] (56/90) kiana-memory::lock_timeout read_summary_truncates_at_a_unicode_character_boundary
        PASS [   0.096s] (57/90) kiana-memory::index_and_validation rebuilding_an_index_from_five_hundred_topic_files_stays_within_caps
        PASS [   0.063s] (58/90) kiana-memory::recall already_surfaced_entries_are_not_reinjected
        PASS [   0.179s] (59/90) kiana-memory::lock_timeout rebuild_index_with_tolerates_corruption_and_is_idempotent
        PASS [   0.109s] (60/90) kiana-memory::recall deleted_file_is_dropped_and_other_selection_survives
        PASS [   0.053s] (61/90) kiana-memory::recall mtime_mismatch_is_dropped
        PASS [   0.077s] (62/90) kiana-memory::recall provider_error_falls_back_to_heuristic
        PASS [   0.275s] (63/90) kiana-memory::lock_timeout write_lock_timeout_does_not_touch_disk
        PASS [   0.010s] (64/90) kiana-memory::recall stale_system_time_does_not_panic
        PASS [   0.092s] (65/90) kiana-memory::recall provider_timeout_falls_back_to_heuristic_without_blocking
        PASS [   0.070s] (66/90) kiana-memory::recall zero_selection_produces_no_message
        PASS [   0.012s] (67/90) kiana-memory::sync_layers all_four_layers_follow_the_default_and_enabled_policy_matrix
        PASS [   0.017s] (68/90) kiana-memory::sync_layers envelope_json_round_trips_full_width_versions_and_timestamps
        PASS [   0.012s] (69/90) kiana-memory::sync_layers envelope_json_uses_canonical_escaping_and_preserves_all_fields
        PASS [   0.018s] (70/90) kiana-memory::sync_layers inbound_merge_rejects_private_layers_and_malformed_content
        PASS [   0.018s] (71/90) kiana-memory::sync_layers merge_is_idempotent_and_applies_the_direct_successor_even_with_the_same_content
        PASS [   0.014s] (72/90) kiana-memory::sync_layers merge_reports_competing_stale_and_skipped_revisions
        PASS [   0.017s] (73/90) kiana-memory::sync_layers merge_requires_the_same_entry_layer_and_project
        PASS [   0.022s] (74/90) kiana-memory::sync_layers outbound_batch_detects_absolute_paths_across_platforms
        PASS [   0.249s] (75/90) kiana-memory::recall token_budget_is_respected
        PASS [   0.017s] (76/90) kiana-memory::sync_layers outbound_batch_does_not_leak_paths_through_wire_metadata
        PASS [   0.009s] (77/90) kiana-memory::sync_layers project_authorization_is_exact_and_independent_of_user_global
        PASS [   0.015s] (78/90) kiana-memory::sync_layers outbound_batch_keeps_only_the_authorized_layers_and_projects
        PASS [   0.017s] (79/90) kiana-memory::sync_layers tombstone_sync_keeps_its_revision_and_prevents_a_stale_restore
        PASS [   0.032s] (80/90) kiana-memory::write_contract byte_budget_exceeded_leaves_store_unchanged
        PASS [   1.564s] (81/90) kiana-memory::concurrency simultaneous_extraction_claim_has_exactly_one_winner
        PASS [   0.343s] (82/90) kiana-memory::recall selects_at_most_five_and_renders_one_fenced_message
        PASS [   0.042s] (83/90) kiana-memory::write_contract corrupt_index_is_backed_up_and_never_overwritten
        PASS [   0.042s] (84/90) kiana-memory::write_contract corrupt_topic_file_is_backed_up_and_never_overwritten
        PASS [   0.038s] (85/90) kiana-memory::write_contract manifest_scan_is_capped_at_two_hundred_files
        PASS [   0.112s] (86/90) kiana-memory::write_contract batch_is_atomic_and_reports_budget_usage
        PASS [   0.085s] (87/90) kiana-memory::write_contract stale_revision_is_rejected_without_writes
        PASS [   0.104s] (88/90) kiana-memory::write_contract successful_writes_leave_no_temp_files
        PASS [   0.130s] (89/90) kiana-memory::write_contract remove_then_add_same_slug_in_one_batch_keeps_the_new_file
        PASS [   0.158s] (90/90) kiana-memory::write_contract patch_requires_unique_span_and_remove_works
────────────
     Summary [   2.017s] 90 tests run: 90 passed, 0 skipped
```

</details>

<details>
<summary><code>python3 scripts/check_architecture.py --check-ratchet</code>（退出码 0）</summary>

```text
[PASS] ratchet (scanned_files=1610, baseline_entries=533, data_table_exempt_files=0, data_table_prod_lines=0)
Architecture checks: PASS (1/1)
```

</details>

<details>
<summary>首次严格 Clippy（退出码 101）</summary>

```text
    Blocking waiting for file lock on build directory
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
    Checking kiana-memory v0.1.0 (/home/ctyun/code/kiana/crates/kiana-memory)
error: use of a disallowed method `serde_json::to_string`
   --> crates/kiana-memory/tests/governance.rs:248:22
    |
248 |     let serialized = serde_json::to_string(&tombstones).unwrap();
    |                      ^^^^^^^^^^^^^^^^^^^^^
    |
    = note: Use kiana-json for stable JSON serialization (CLAUDE.md, hard constraint #3).
    = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#disallowed_methods
    = note: `-D clippy::disallowed-methods` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(clippy::disallowed_methods)]`

error: could not compile `kiana-memory` (test "governance") due to 1 previous error
warning: build failed, waiting for other jobs to finish...
```

</details>

<details>
<summary>第二次严格 Clippy（退出码 101）</summary>

```text
    Blocking waiting for file lock on build directory
    Checking kiana-memory v0.1.0 (/home/ctyun/code/kiana/crates/kiana-memory)
error: field assignment outside of initializer for an instance created with Default::default()
  --> crates/kiana-memory/tests/sync_layers.rs:13:5
   |
13 |     policy.allow_user_global_sync = true;
   |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
   |
note: consider initializing the variable with `kiana_memory::sync_layers::MemorySharingPolicy { allow_user_global_sync: true, ..Default::default() }` and removing relevant reassignments
  --> crates/kiana-memory/tests/sync_layers.rs:12:5
   |
12 |     let mut policy = MemorySharingPolicy::default();
   |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#field_reassign_with_default
   = note: `-D clippy::field-reassign-with-default` implied by `-D warnings`
   = help: to override `-D warnings` add `#[allow(clippy::field_reassign_with_default)]`

error: could not compile `kiana-memory` (test "sync_layers") due to 1 previous error
```

</details>
