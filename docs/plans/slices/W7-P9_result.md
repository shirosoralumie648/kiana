# W7-P9 中文结果报告

已基于开工时磁盘中的 1,351 行版本，将 `crates/kiana-memory/src/extract.rs` 拆为 `src/extract/` 目录模块。旧文件已移除，原有 5 项内联单元测试迁入 `extract/tests.rs`。任务指定的六条验收命令最终均退出 0，Nextest 通过 90 项。

## 实现与兼容性

| 文件 | 职责 | 文件总行数 | 最长生产函数行数 |
| --- | --- | ---: | ---: |
| `mod.rs` | 模块文档、公开类型和契约、候选过滤、每日预算检查和时间换算 | 522 | 37 |
| `state.rs` | 状态缺省值、文件锁、租约领取与释放、水位线及预算提交、状态文件读写 | 261 | 68 |
| `job.rs` | 抽取运行编排、两阶段会话处理、脱敏、摘要写入和结果组装 | 386 | 106 |
| `batch.rs` | 整合结果转写入批次、按 `source_key` 定位条目及分配 ID | 98 | 70 |
| `tests.rs` | 原内联模块的 5 项单元测试 | 172 | 测试文件豁免 |

- 公开类型、trait、常量和自由函数仍定义在 `extract` 根模块，`kiana_memory::extract::*` 和 `kiana_memory::*` 下原有可访问项的签名保持一致。对照磁盘快照核对了 215 行注释和 110 项公开声明（含公开字段和方法），其中 32 项为模块级公开声明。原文件的 `pub(crate)` 声明为 0。
- 将 229 行的 `ExtractionJob::run_at` 分为 56 行的入口、106 行的 `run_claimed` 和 102 行的 `process_sessions`。原有的租约和预算检查、候选处理、摘要写入及状态提交顺序保持一致。崩溃注入仍在应用后、提交前退出，保留租约以供过期接管。
- `FileExtractionStore::write_state` 逐字保留开工时未提交的 `kiana_json::stringify_pretty(&serde_json::to_value(state)?, 2).into_bytes()`。禁用的 `serde_json` 写接口扫描结果为 0。
- 本次写入局限于原 `extract.rs` 的移除、`extract/` 下的 5 个文件和本报告。工作区根 `Cargo.toml`、根 `Cargo.lock`、`kiana-memory/Cargo.toml` 和 `kiana-memory/src/lib.rs` 的开工前后 SHA-256 一致。新增依赖为 0，Git 操作均为只读。

## 验收结果

六条命令均在仓库根目录使用任务指定的环境变量。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 命令 | 退出码 | 实际结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-memory -- --check` | 0 | 输出为空，零格式差异 |
| `cargo check -p kiana-memory --all-targets` | 0 | 所有目标完成编译检查 |
| `cargo clippy -p kiana-memory --all-targets -- -D warnings` | 0 | 零警告 |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-memory --no-deps` | 0 | 文档生成成功，零警告及断链 |
| `cargo nextest run -p kiana-memory --test-threads 4` | 0 | 10 个测试二进制，90 项通过，0 项跳过 |
| `python3 scripts/check_architecture.py --check-ratchet` | 0 | 全仓检查通过 |

Nextest 通过了全部 5 项迁移的单元测试和 9 项抽取集成测试，覆盖两阶段脱敏、每日预算、会话过滤、过期租约接管、幂等重跑、状态 revision 冲突及失败后的释放和退避。跨进程租约测试也通过。

首轮全仓架构检查扫描到 `kiana-mcp` 正在迁移的 `streamable_http.rs`，随后读取该旧路径时返回 `ENOENT`。目录迁移后原命令复跑通过。保留公开类型的原定义路径时，曾漏掉 `FileLock` 在模块文档中的解析作用域，严格 Rustdoc 因此退出 101。将该导入放回文档所在模块并由状态实现复用后，六条验收命令均已重新运行。

## 验收命令原始输出

以下为最终运行合并后的标准输出和标准错误。格式检查退出码为 0，标准输出和标准错误均为空。

<details>
<summary><code>cargo check -p kiana-memory --all-targets</code>（退出码 0）</summary>

```text
    Blocking waiting for file lock on build directory
    Checking kiana-memory v0.1.0 (/home/ctyun/code/kiana/crates/kiana-memory)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 22.25s
```

</details>

<details>
<summary><code>cargo clippy -p kiana-memory --all-targets -- -D warnings</code>（退出码 0）</summary>

```text
    Blocking waiting for file lock on build directory
    Checking kiana-memory v0.1.0 (/home/ctyun/code/kiana/crates/kiana-memory)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 7.72s
```

</details>

<details>
<summary><code>RUSTDOCFLAGS=&quot;-D warnings&quot; cargo doc -p kiana-memory --no-deps</code>（退出码 0）</summary>

```text
    Blocking waiting for file lock on build directory
 Documenting kiana-memory v0.1.0 (/home/ctyun/code/kiana/crates/kiana-memory)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 44.96s
   Generated /data/cargo-target/doc/kiana_memory/index.html and 1 other file
```

</details>

<details>
<summary><code>cargo nextest run -p kiana-memory --test-threads 4</code>（退出码 0）</summary>

```text
   Compiling kiana-memory v0.1.0 (/home/ctyun/code/kiana/crates/kiana-memory)
    Finished `test` profile [unoptimized] target(s) in 2.44s
────────────
 Nextest run ID a1a2faa4-7d3d-44b5-b1d7-a3d6a0a38fb7 with nextest profile: default
    Starting 90 tests across 10 binaries
        PASS [   0.008s] ( 1/90) kiana-memory entry::tests::json_string_has_stable_escaping_and_round_trips
        PASS [   0.010s] ( 2/90) kiana-memory entry::tests::markdown_emphasis_labels_are_accepted
        PASS [   0.010s] ( 3/90) kiana-memory entry::tests::feedback_requires_why_and_how
        PASS [   0.010s] ( 4/90) kiana-memory entry::tests::file_bytes_round_trip
        PASS [   0.008s] ( 5/90) kiana-memory entry::tests::slug_is_stable_and_bounded
        PASS [   0.008s] ( 6/90) kiana-memory extract::tests::plan_filters_current_subagent_and_too_new
        PASS [   0.008s] ( 7/90) kiana-memory extract::tests::same_batch_source_key_collision_targets_the_new_unique_id
        PASS [   0.007s] ( 8/90) kiana-memory extract::tests::watermark_uses_session_tiebreak
        PASS [   0.008s] ( 9/90) kiana-memory index::tests::empty_index_round_trips
        PASS [   0.008s] (10/90) kiana-memory index::tests::entry_lines_are_bounded
        PASS [   0.008s] (11/90) kiana-memory index::tests::future_version_is_reported
        PASS [   0.008s] (12/90) kiana-memory index::tests::noncanonical_index_is_rejected
        PASS [   0.018s] (13/90) kiana-memory index::tests::truncation_has_exactly_one_warning_and_respects_caps
        PASS [   0.038s] (14/90) kiana-memory extract::tests::stale_lease_is_taken_over
        PASS [   0.010s] (15/90) kiana-memory recall::delimiter_tests::memory_fields_cannot_introduce_context_delimiters
        PASS [   0.062s] (16/90) kiana-memory extract::tests::commit_keeps_the_existing_session_tiebreak_when_none_is_provided
        PASS [   0.022s] (17/90) kiana-memory redact::tests::ordinary_words_are_untouched
        PASS [   0.029s] (18/90) kiana-memory redact::tests::common_secrets_are_redacted
        PASS [   0.068s] (19/90) kiana-memory lock::tests::lock_times_out_when_already_held
        PASS [   0.039s] (20/90) kiana-memory service::tests::denied_write_creates_audit_and_no_entry
        PASS [   0.054s] (21/90) kiana-memory service::tests::audit_failure_is_not_silently_ignored
        PASS [   0.033s] (22/90) kiana-memory service::tests::forget_store_error_is_audited
        PASS [   0.038s] (23/90) kiana-memory service::tests::rejected_maintenance_operations_are_audited
        PASS [   0.027s] (24/90) kiana-memory store::tests::atomic_write_leaves_no_temp_files
        PASS [   0.010s] (25/90) kiana-memory store::tests::corrupt_index_is_backed_up_and_refused
        PASS [   0.063s] (26/90) kiana-memory service::tests::write_redacts_secret_before_disk
        PASS [   0.046s] (27/90) kiana-memory store::tests::batch_failure_leaves_store_unchanged
        PASS [   0.116s] (28/90) kiana-memory store::tests::failed_index_switch_restores_every_topic
        PASS [   0.315s] (29/90) kiana-memory service::tests::concurrent_audit_appends_stay_well_formed
        PASS [   0.010s] (30/90) kiana-memory::extraction auto_extract_is_disabled_by_default
        PASS [   0.161s] (31/90) kiana-memory::concurrency two_processes_writing_concurrently_do_not_corrupt_the_index
        PASS [   0.061s] (32/90) kiana-memory::extraction commit_rejects_a_stale_revision
        PASS [   0.031s] (33/90) kiana-memory::extraction current_subagent_and_too_new_sessions_are_skipped
        PASS [   0.383s] (34/90) kiana-memory::concurrency losing_writer_times_out_and_winner_entry_is_parseable
        PASS [   0.013s] (35/90) kiana-memory::extraction load_failure_after_claim_releases_the_lease
        PASS [   0.192s] (36/90) kiana-memory::extraction crashed_consolidation_is_retried_after_stale_lease_without_duplicates
        PASS [   0.152s] (37/90) kiana-memory::extraction daily_budget_stops_further_runs_on_the_same_day
        PASS [   0.057s] (38/90) kiana-memory::extraction provider_failure_releases_lease_and_keeps_watermark
        PASS [   0.142s] (39/90) kiana-memory::extraction persistent_scan_failures_enter_retry_backoff
        PASS [   0.114s] (40/90) kiana-memory::extraction two_phase_extraction_redacts_everything_and_advances_watermark
        PASS [   0.082s] (41/90) kiana-memory::governance every_operation_gets_one_audit_record
        PASS [   0.027s] (42/90) kiana-memory::governance hostile_gate_blocks_write_and_audits_the_rejection
        PASS [   0.151s] (43/90) kiana-memory::governance approval_pins_full_entry_bytes_and_rejects_toctou_changes
        PASS [   0.063s] (44/90) kiana-memory::governance snapshot_is_frozen_mid_session_and_refreshes_after_compaction
        PASS [   0.144s] (45/90) kiana-memory::governance forget_writes_body_scrubbed_tombstones_and_cascades_derived_entries
        PASS [   0.009s] (46/90) kiana-memory::index_and_validation every_rendered_entry_line_is_bounded_even_for_huge_fields
        PASS [   0.065s] (47/90) kiana-memory::governance staging_is_read_only_and_approval_is_the_gated_write
        PASS [   0.027s] (48/90) kiana-memory::index_and_validation feedback_missing_how_to_apply_returns_field_error_and_leaves_files_untouched
        PASS [   0.028s] (49/90) kiana-memory::index_and_validation feedback_missing_why_returns_field_error_and_leaves_files_untouched
        PASS [   0.017s] (50/90) kiana-memory::index_and_validation five_hundred_entries_index_stays_within_caps_with_one_warning
        PASS [   0.075s] (51/90) kiana-memory::governance two_approvals_based_on_the_same_pinned_bytes_cannot_both_apply
        PASS [   0.021s] (52/90) kiana-memory::lock_timeout kernel_releases_lock_when_holder_is_killed
        PASS [   0.009s] (53/90) kiana-memory::lock_timeout open_existing_leaves_uninitialized_paths_unmodified
        PASS [   0.010s] (54/90) kiana-memory::lock_timeout read_summary_handles_missing_blank_and_versioned_text
        PASS [   0.053s] (55/90) kiana-memory::index_and_validation valid_feedback_with_markdown_labels_is_written
        PASS [   0.009s] (56/90) kiana-memory::lock_timeout read_summary_truncates_at_a_unicode_character_boundary
        PASS [   0.093s] (57/90) kiana-memory::index_and_validation rebuilding_an_index_from_five_hundred_topic_files_stays_within_caps
        PASS [   0.065s] (58/90) kiana-memory::recall already_surfaced_entries_are_not_reinjected
        PASS [   0.136s] (59/90) kiana-memory::lock_timeout rebuild_index_with_tolerates_corruption_and_is_idempotent
        PASS [   0.081s] (60/90) kiana-memory::recall deleted_file_is_dropped_and_other_selection_survives
        PASS [   0.053s] (61/90) kiana-memory::recall mtime_mismatch_is_dropped
        PASS [   0.053s] (62/90) kiana-memory::recall provider_error_falls_back_to_heuristic
        PASS [   0.260s] (63/90) kiana-memory::lock_timeout write_lock_timeout_does_not_touch_disk
        PASS [   0.009s] (64/90) kiana-memory::recall stale_system_time_does_not_panic
        PASS [   0.092s] (65/90) kiana-memory::recall provider_timeout_falls_back_to_heuristic_without_blocking
        PASS [   0.055s] (66/90) kiana-memory::recall zero_selection_produces_no_message
        PASS [   0.011s] (67/90) kiana-memory::sync_layers all_four_layers_follow_the_default_and_enabled_policy_matrix
        PASS [   0.014s] (68/90) kiana-memory::sync_layers envelope_json_round_trips_full_width_versions_and_timestamps
        PASS [   0.010s] (69/90) kiana-memory::sync_layers envelope_json_uses_canonical_escaping_and_preserves_all_fields
        PASS [   0.016s] (70/90) kiana-memory::sync_layers inbound_merge_rejects_private_layers_and_malformed_content
        PASS [   0.013s] (71/90) kiana-memory::sync_layers merge_is_idempotent_and_applies_the_direct_successor_even_with_the_same_content
        PASS [   0.013s] (72/90) kiana-memory::sync_layers merge_reports_competing_stale_and_skipped_revisions
        PASS [   0.012s] (73/90) kiana-memory::sync_layers merge_requires_the_same_entry_layer_and_project
        PASS [   0.018s] (74/90) kiana-memory::sync_layers outbound_batch_detects_absolute_paths_across_platforms
        PASS [   0.017s] (75/90) kiana-memory::sync_layers outbound_batch_does_not_leak_paths_through_wire_metadata
        PASS [   0.015s] (76/90) kiana-memory::sync_layers outbound_batch_keeps_only_the_authorized_layers_and_projects
        PASS [   0.009s] (77/90) kiana-memory::sync_layers project_authorization_is_exact_and_independent_of_user_global
        PASS [   0.216s] (78/90) kiana-memory::recall token_budget_is_respected
        PASS [   0.013s] (79/90) kiana-memory::sync_layers tombstone_sync_keeps_its_revision_and_prevents_a_stale_restore
        PASS [   0.030s] (80/90) kiana-memory::write_contract byte_budget_exceeded_leaves_store_unchanged
        PASS [   0.319s] (81/90) kiana-memory::recall selects_at_most_five_and_renders_one_fenced_message
        PASS [   0.033s] (82/90) kiana-memory::write_contract corrupt_index_is_backed_up_and_never_overwritten
        PASS [   0.030s] (83/90) kiana-memory::write_contract corrupt_topic_file_is_backed_up_and_never_overwritten
        PASS [   0.090s] (84/90) kiana-memory::write_contract batch_is_atomic_and_reports_budget_usage
        PASS [   0.032s] (85/90) kiana-memory::write_contract manifest_scan_is_capped_at_two_hundred_files
        PASS [   0.068s] (86/90) kiana-memory::write_contract stale_revision_is_rejected_without_writes
        PASS [   0.112s] (87/90) kiana-memory::write_contract remove_then_add_same_slug_in_one_batch_keeps_the_new_file
        PASS [   0.142s] (88/90) kiana-memory::write_contract patch_requires_unique_span_and_remove_works
        PASS [   1.563s] (89/90) kiana-memory::concurrency simultaneous_extraction_claim_has_exactly_one_winner
        PASS [   0.096s] (90/90) kiana-memory::write_contract successful_writes_leave_no_temp_files
────────────
     Summary [   1.782s] 90 tests run: 90 passed, 0 skipped
```

</details>

<details>
<summary><code>python3 scripts/check_architecture.py --check-ratchet</code>（退出码 0）</summary>

```text
[PASS] ratchet (scanned_files=1664, baseline_entries=526, data_table_exempt_files=0, data_table_prod_lines=0)
Architecture checks: PASS (1/1)
```

</details>

## 中间失败的原始输出

<details>
<summary>首次全仓架构检查（退出码 1）</summary>

```text
[FAIL] ratchet
  [Errno 2] No such file or directory: '/home/ctyun/code/kiana/crates/kiana-mcp/src/transports/streamable_http.rs'
Architecture checks: FAIL (0/1)
```

</details>

<details>
<summary>调整模块布局后的首次严格 Rustdoc（退出码 101）</summary>

```text
    Blocking waiting for file lock on build directory
 Documenting kiana-memory v0.1.0 (/home/ctyun/code/kiana/crates/kiana-memory)
error: unresolved link to `FileLock`
   --> crates/kiana-memory/src/extract/mod.rs:343:15
    |
343 | /// 所有读改写都在 [`FileLock`] 内完成；文件本身用 temp+rename 原子替换。
    |                      ^^^^^^^^ no item named `FileLock` in scope
    |
    = help: to escape `[` and `]` characters, add '\' before them like `\[` or `\]`
    = note: `-D rustdoc::broken-intra-doc-links` implied by `-D warnings`
    = help: to override `-D warnings` add `#[allow(rustdoc::broken_intra_doc_links)]`

error: could not document `kiana-memory`
```

</details>
