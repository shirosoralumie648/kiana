# W9-S5 执行结果

已完成 `kiana-memory` 的四层跨设备同步引擎、原生存储接入和集成测试。任务书指定的 7 条验收命令全部通过，包括 Windows MSVC 目标检查、严格 Clippy、严格 Rustdoc 及全仓架构检查。Nextest 共运行 103 项测试，全部通过，其中包括本切片新增的 13 项。

## 交付内容

| 要求 | 实现与验证 |
| --- | --- |
| 四层共享边界 | `Account` 对应 `UserGlobal`，授权项目对应 `ProjectShared`。出站筛选拒绝 `DeviceLocal`、`EphemeralSession`、未授权项目，以及载荷或实际传输标识中的本机绝对路径和已知密钥。文件路径检测沿用 Wave 4 规则，密钥检测复用记忆脱敏规则。 |
| 运行模式 | `Offline` 和 `KIANA_OFFLINE=1` 均在调用传输前短路，集成测试分别断言拉取和推送次数为 0。`EphemeralReadOnly` 与 `ProposeOnly` 只按获授权的作用域拉取内存视图，并可生成待审正文提议。 |
| 增量同步与 CAS | `sync_once` 拉取作用域增量、合并本地存储、再按逐条预期修订进行 CAS 推送。作用域游标与条目修订独立。内存中继为每个作用域保存确定性的最新条目头，CAS 失败写入审计并保留本地内容供下轮重试。原生存储持久化已确认的基线，重建引擎时从远端重新读取最新条目头，并用基线区分本地变更和远端变更。 |
| 冲突与遗忘 | 支持 `KeepLocal`、`KeepRemote`、`MergePreferNewer`。`MergePreferNewer` 先比较毫秒时间戳，同毫秒按 SHA-256 内容指纹排序。墓碑优先于正文，已忘条目在本地持久化，在中继上也无法以更新修订复活。入站遗忘复用原生级联删除，并在推送前复查拟发正文，防止发送同轮已经被级联遗忘的条目。 |
| 访客审批 | 提议仅存入由宿主持有的内存队列。受信的主设备在对应作用域重新核验提议的本地基线，经存储 CAS 写入固定内容后消费提议。拒绝会移除提议，等待审批期间正文变化会保留提议并阻止写入。 |
| 审计 JSON | `SyncCycleReport::to_json()` 调用 `kiana_json::js_object::stringify`。报告包含拉取、应用、推送、拒绝计数、游标和冲突元数据。修订和游标超过 JavaScript 安全整数范围时以十进制字符串保留精度。 |

[同步引擎](../../../crates/kiana-memory/src/sync_engine.rs) · [存储接入](../../../crates/kiana-memory/src/store/sync.rs) · [持久基线](../../../crates/kiana-memory/src/store/sync_checkpoint.rs) · [集成测试](../../../crates/kiana-memory/tests/sync_engine.rs)

宿主负责提供账号认证、将项目 ID 绑定到对应的本地存储、调度同步及交接提议队列。本切片通过独立磁盘存储模拟两台设备，使用确定性内存中继验证传输契约。真实网络服务和宿主接线未参与验收。跨设备永久删除以原生治理入口 `forget` 生成的墓碑为准。

## 范围检查

- `src/lib.rs` 按字母序导出 `pub mod sync_engine;`。`sync_engine.rs` 实测 450 行，最长函数 62 行。仓库架构解析器测得新增的同步源码中最长函数为 68 行。新增测试均位于 `tests/sync_engine.rs`。
- 对 `crates/kiana-memory` 的 Rust 源码扫描，四种禁用的 `serde_json` 输出调用均为 0。
- 变更位于 `crates/kiana-memory` 与本报告。根 `Cargo.toml`、`Cargo.lock`、crate `Cargo.toml` 的实施前后 SHA-256 一致。零新增外部依赖，未执行 Git 写操作。
- 实施前对当时的共享工作树运行同一架构命令，ratchet 在 `kiana-env` 和 `kiana-tui` 共报告 4 处超限。最终验收所见工作树的 ratchet 和 Serde 子项均通过。

## 验收命令与原始输出

以下命令按照任务书顺序运行，使用统一的增量编译环境。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

### 1. `cargo fmt -p kiana-memory -- --check`

退出码 `0`。

标准输出与标准错误均为空。

### 2. `cargo check -p kiana-memory --all-targets`

退出码 `0`。

```text
    Checking kiana-memory v0.1.0 (/home/ctyun/code/kiana/crates/kiana-memory)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2.14s
```

### 3. `cargo check -p kiana-memory --target x86_64-pc-windows-msvc`

退出码 `0`。

```text
    Checking windows-sys v0.61.2
    Checking memchr v2.8.3
    Checking aho-corasick v1.1.5
    Checking serde_json v1.0.154
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
    Checking regex-automata v0.4.18
    Checking regex v1.13.1
    Checking mio v1.2.4
    Checking dirs-sys v0.5.0
    Checking socket2 v0.6.5
    Checking dirs v6.0.0
    Checking tokio v1.54.1
    Checking kiana-memory v0.1.0 (/home/ctyun/code/kiana/crates/kiana-memory)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 10.98s
```

### 4. `cargo clippy -p kiana-memory --all-targets --no-deps -- -D warnings`

退出码 `0`。

```text
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
    Checking kiana-memory v0.1.0 (/home/ctyun/code/kiana/crates/kiana-memory)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 3.09s
```

### 5. `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-memory --no-deps`

退出码 `0`。

```text
 Documenting kiana-memory v0.1.0 (/home/ctyun/code/kiana/crates/kiana-memory)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 7.31s
   Generated /data/cargo-target/doc/kiana_memory/index.html and 1 other file
```

### 6. `cargo nextest run -p kiana-memory --test-threads 4`

退出码 `0`。

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-memory v0.1.0 (/home/ctyun/code/kiana/crates/kiana-memory)
    Finished `test` profile [unoptimized] target(s) in 7.23s
────────────
 Nextest run ID 9c91640a-c4a6-4793-9a38-dc382a063fea with nextest profile: default
    Starting 103 tests across 11 binaries
        PASS [   0.009s] (  1/103) kiana-memory entry::tests::json_string_has_stable_escaping_and_round_trips
        PASS [   0.009s] (  2/103) kiana-memory entry::tests::file_bytes_round_trip
        PASS [   0.010s] (  3/103) kiana-memory entry::tests::feedback_requires_why_and_how
        PASS [   0.011s] (  4/103) kiana-memory entry::tests::markdown_emphasis_labels_are_accepted
        PASS [   0.008s] (  5/103) kiana-memory extract::tests::plan_filters_current_subagent_and_too_new
        PASS [   0.007s] (  6/103) kiana-memory extract::tests::same_batch_source_key_collision_targets_the_new_unique_id
        PASS [   0.012s] (  7/103) kiana-memory entry::tests::slug_is_stable_and_bounded
        PASS [   0.010s] (  8/103) kiana-memory extract::tests::watermark_uses_session_tiebreak
        PASS [   0.009s] (  9/103) kiana-memory index::tests::empty_index_round_trips
        PASS [   0.008s] ( 10/103) kiana-memory index::tests::entry_lines_are_bounded
        PASS [   0.008s] ( 11/103) kiana-memory index::tests::future_version_is_reported
        PASS [   0.010s] ( 12/103) kiana-memory index::tests::noncanonical_index_is_rejected
        PASS [   0.021s] ( 13/103) kiana-memory index::tests::truncation_has_exactly_one_warning_and_respects_caps
        PASS [   0.048s] ( 14/103) kiana-memory extract::tests::stale_lease_is_taken_over
        PASS [   0.012s] ( 15/103) kiana-memory recall::delimiter_tests::memory_fields_cannot_introduce_context_delimiters
        PASS [   0.071s] ( 16/103) kiana-memory extract::tests::commit_keeps_the_existing_session_tiebreak_when_none_is_provided
        PASS [   0.032s] ( 17/103) kiana-memory redact::tests::common_secrets_are_redacted
        PASS [   0.027s] ( 18/103) kiana-memory redact::tests::ordinary_words_are_untouched
        PASS [   0.071s] ( 19/103) kiana-memory lock::tests::lock_times_out_when_already_held
        PASS [   0.033s] ( 20/103) kiana-memory service::tests::denied_write_creates_audit_and_no_entry
        PASS [   0.058s] ( 21/103) kiana-memory service::tests::audit_failure_is_not_silently_ignored
        PASS [   0.031s] ( 22/103) kiana-memory service::tests::forget_store_error_is_audited
        PASS [   0.021s] ( 23/103) kiana-memory store::tests::atomic_write_leaves_no_temp_files
        PASS [   0.046s] ( 24/103) kiana-memory service::tests::rejected_maintenance_operations_are_audited
        PASS [   0.016s] ( 25/103) kiana-memory store::tests::corrupt_index_is_backed_up_and_refused
        PASS [   0.076s] ( 26/103) kiana-memory service::tests::write_redacts_secret_before_disk
        PASS [   0.047s] ( 27/103) kiana-memory store::tests::batch_failure_leaves_store_unchanged
        PASS [   0.112s] ( 28/103) kiana-memory store::tests::failed_index_switch_restores_every_topic
        PASS [   0.299s] ( 29/103) kiana-memory service::tests::concurrent_audit_appends_stay_well_formed
        PASS [   0.011s] ( 30/103) kiana-memory::extraction auto_extract_is_disabled_by_default
        PASS [   0.170s] ( 31/103) kiana-memory::concurrency two_processes_writing_concurrently_do_not_corrupt_the_index
        PASS [   0.077s] ( 32/103) kiana-memory::extraction commit_rejects_a_stale_revision
        PASS [   0.032s] ( 33/103) kiana-memory::extraction current_subagent_and_too_new_sessions_are_skipped
        PASS [   0.395s] ( 34/103) kiana-memory::concurrency losing_writer_times_out_and_winner_entry_is_parseable
        PASS [   0.010s] ( 35/103) kiana-memory::extraction load_failure_after_claim_releases_the_lease
        PASS [   0.196s] ( 36/103) kiana-memory::extraction crashed_consolidation_is_retried_after_stale_lease_without_duplicates
        PASS [   0.164s] ( 37/103) kiana-memory::extraction daily_budget_stops_further_runs_on_the_same_day
        PASS [   0.064s] ( 38/103) kiana-memory::extraction provider_failure_releases_lease_and_keeps_watermark
        PASS [   0.165s] ( 39/103) kiana-memory::extraction persistent_scan_failures_enter_retry_backoff
        PASS [   0.135s] ( 40/103) kiana-memory::extraction two_phase_extraction_redacts_everything_and_advances_watermark
        PASS [   0.094s] ( 41/103) kiana-memory::governance every_operation_gets_one_audit_record
        PASS [   0.165s] ( 42/103) kiana-memory::governance approval_pins_full_entry_bytes_and_rejects_toctou_changes
        PASS [   0.036s] ( 43/103) kiana-memory::governance hostile_gate_blocks_write_and_audits_the_rejection
        PASS [   0.067s] ( 44/103) kiana-memory::governance snapshot_is_frozen_mid_session_and_refreshes_after_compaction
        PASS [   0.162s] ( 45/103) kiana-memory::governance forget_writes_body_scrubbed_tombstones_and_cascades_derived_entries
        PASS [   0.011s] ( 46/103) kiana-memory::index_and_validation every_rendered_entry_line_is_bounded_even_for_huge_fields
        PASS [   0.076s] ( 47/103) kiana-memory::governance staging_is_read_only_and_approval_is_the_gated_write
        PASS [   0.030s] ( 48/103) kiana-memory::index_and_validation feedback_missing_why_returns_field_error_and_leaves_files_untouched
        PASS [   0.034s] ( 49/103) kiana-memory::index_and_validation feedback_missing_how_to_apply_returns_field_error_and_leaves_files_untouched
        PASS [   0.020s] ( 50/103) kiana-memory::index_and_validation five_hundred_entries_index_stays_within_caps_with_one_warning
        PASS [   0.088s] ( 51/103) kiana-memory::governance two_approvals_based_on_the_same_pinned_bytes_cannot_both_apply
        PASS [   0.022s] ( 52/103) kiana-memory::lock_timeout kernel_releases_lock_when_holder_is_killed
        PASS [   0.010s] ( 53/103) kiana-memory::lock_timeout open_existing_leaves_uninitialized_paths_unmodified
        PASS [   0.013s] ( 54/103) kiana-memory::lock_timeout read_summary_handles_missing_blank_and_versioned_text
        PASS [   0.067s] ( 55/103) kiana-memory::index_and_validation valid_feedback_with_markdown_labels_is_written
        PASS [   0.013s] ( 56/103) kiana-memory::lock_timeout read_summary_truncates_at_a_unicode_character_boundary
        PASS [   0.103s] ( 57/103) kiana-memory::index_and_validation rebuilding_an_index_from_five_hundred_topic_files_stays_within_caps
        PASS [   0.081s] ( 58/103) kiana-memory::recall already_surfaced_entries_are_not_reinjected
        PASS [   0.180s] ( 59/103) kiana-memory::lock_timeout rebuild_index_with_tolerates_corruption_and_is_idempotent
        PASS [   0.100s] ( 60/103) kiana-memory::recall deleted_file_is_dropped_and_other_selection_survives
        PASS [   0.051s] ( 61/103) kiana-memory::recall mtime_mismatch_is_dropped
        PASS [   0.086s] ( 62/103) kiana-memory::recall provider_error_falls_back_to_heuristic
        PASS [   0.290s] ( 63/103) kiana-memory::lock_timeout write_lock_timeout_does_not_touch_disk
        PASS [   0.013s] ( 64/103) kiana-memory::recall stale_system_time_does_not_panic
        PASS [   0.108s] ( 65/103) kiana-memory::recall provider_timeout_falls_back_to_heuristic_without_blocking
        PASS [   0.073s] ( 66/103) kiana-memory::recall zero_selection_produces_no_message
        PASS [   0.234s] ( 67/103) kiana-memory::recall token_budget_is_respected
        PASS [   0.347s] ( 68/103) kiana-memory::recall selects_at_most_five_and_renders_one_fenced_message
        PASS [   1.572s] ( 69/103) kiana-memory::concurrency simultaneous_extraction_claim_has_exactly_one_winner
        PASS [   0.144s] ( 70/103) kiana-memory::sync_engine approval_preserves_an_edit_made_after_the_visitor_view
        PASS [   0.017s] ( 71/103) kiana-memory::sync_engine environment_offline_overrides_online_mode
        PASS [   0.066s] ( 72/103) kiana-memory::sync_engine explicit_offline_makes_zero_transport_calls
        PASS [   0.364s] ( 73/103) kiana-memory::sync_engine applying_a_remote_edit_records_the_base_for_the_next_pull
        PASS [   0.037s] ( 74/103) kiana-memory::sync_engine outbound_filters_private_layers_paths_secrets_and_unapproved_projects
        PASS [   0.073s] ( 75/103) kiana-memory::sync_engine proposals_require_primary_approval_to_enter_the_store_or_relay
        PASS [   0.096s] ( 76/103) kiana-memory::sync_engine push_cas_race_reports_a_conflict_and_retries_without_losing_the_local_edit
        PASS [   0.291s] ( 77/103) kiana-memory::sync_engine durable_tombstone_wins_against_local_changes_and_old_or_rebased_packets
        PASS [   0.142s] ( 78/103) kiana-memory::sync_engine readonly_views_respect_sharing_and_keep_the_project_store_unchanged
        PASS [   0.332s] ( 79/103) kiana-memory::sync_engine remote_forget_never_pushes_cascading_descendants_from_the_stale_snapshot
        PASS [   0.274s] ( 80/103) kiana-memory::sync_engine restarting_keeps_the_base_for_an_unchanged_local_entry
        PASS [   0.009s] ( 81/103) kiana-memory::sync_layers all_four_layers_follow_the_default_and_enabled_policy_matrix
        PASS [   0.012s] ( 82/103) kiana-memory::sync_layers envelope_json_uses_canonical_escaping_and_preserves_all_fields
        PASS [   0.281s] ( 83/103) kiana-memory::sync_engine two_account_devices_sync_incrementally_with_independent_entry_revisions
        PASS [   0.029s] ( 84/103) kiana-memory::sync_layers envelope_json_round_trips_full_width_versions_and_timestamps
        PASS [   0.029s] ( 85/103) kiana-memory::sync_layers inbound_merge_rejects_private_layers_and_malformed_content
        PASS [   0.030s] ( 86/103) kiana-memory::sync_layers merge_is_idempotent_and_applies_the_direct_successor_even_with_the_same_content
        PASS [   0.031s] ( 87/103) kiana-memory::sync_layers merge_reports_competing_stale_and_skipped_revisions
        PASS [   0.027s] ( 88/103) kiana-memory::sync_layers merge_requires_the_same_entry_layer_and_project
        PASS [   0.033s] ( 89/103) kiana-memory::sync_layers outbound_batch_detects_absolute_paths_across_platforms
        PASS [   0.029s] ( 90/103) kiana-memory::sync_layers outbound_batch_does_not_leak_paths_through_wire_metadata
        PASS [   0.010s] ( 91/103) kiana-memory::sync_layers project_authorization_is_exact_and_independent_of_user_global
        PASS [   0.033s] ( 92/103) kiana-memory::sync_layers outbound_batch_keeps_only_the_authorized_layers_and_projects
        PASS [   0.029s] ( 93/103) kiana-memory::sync_layers tombstone_sync_keeps_its_revision_and_prevents_a_stale_restore
        PASS [   0.038s] ( 94/103) kiana-memory::write_contract byte_budget_exceeded_leaves_store_unchanged
        PASS [   0.056s] ( 95/103) kiana-memory::write_contract corrupt_index_is_backed_up_and_never_overwritten
        PASS [   0.043s] ( 96/103) kiana-memory::write_contract corrupt_topic_file_is_backed_up_and_never_overwritten
        PASS [   0.044s] ( 97/103) kiana-memory::write_contract manifest_scan_is_capped_at_two_hundred_files
        PASS [   0.148s] ( 98/103) kiana-memory::write_contract batch_is_atomic_and_reports_budget_usage
        PASS [   0.078s] ( 99/103) kiana-memory::write_contract stale_revision_is_rejected_without_writes
        PASS [   0.127s] (100/103) kiana-memory::write_contract remove_then_add_same_slug_in_one_batch_keeps_the_new_file
        PASS [   0.175s] (101/103) kiana-memory::write_contract patch_requires_unique_span_and_remove_works
        PASS [   0.081s] (102/103) kiana-memory::write_contract successful_writes_leave_no_temp_files
        PASS [   1.080s] (103/103) kiana-memory::sync_engine concurrent_revisions_resolve_with_all_strategies
────────────
     Summary [   2.826s] 103 tests run: 103 passed, 0 skipped
```

### 7. `python3 scripts/check_architecture.py --check-ratchet --check-serde`

退出码 `0`。

```text
[PASS] ratchet (scanned_files=1777, baseline_entries=518, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1777)
Architecture checks: PASS (2/2)
```
