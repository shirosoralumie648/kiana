# W4-S2 执行结果

## 交付与结论

任务书指定的 7 条验收命令全部退出 0。Nextest 共运行 90 项测试，全部通过，其中包含 12 项新增同步集成测试。生产模块共 249 行，最长函数 26 行，新增测试最长函数 56 行。生产源码中的禁用 JSON 调用为零。[同步模块](../../../crates/kiana-memory/src/sync_layers.rs) · [集成测试](../../../crates/kiana-memory/tests/sync_layers.rs)

| 记忆层 | 本机持久化 | 出站同步 |
| --- | --- | --- |
| `UserGlobal` | 允许 | 默认关闭，须明确开启，且条目归属账号全局范围 |
| `ProjectShared` | 允许 | 默认无授权，须精确匹配非空项目 ID 白名单 |
| `DeviceLocal` | 允许 | 始终禁止，权限只读 |
| `EphemeralSession` | 禁止 | 始终禁止，仅保留会话内存状态 |

- 出站批次按策略、条目有效性和路径检查筛选，保留原顺序并填入发送设备 ID。载荷和实际发出的标识字段均参与路径检测，覆盖 POSIX、Windows 盘符和根路径、UNC、文件 URI、常见百分号编码及紧连编译参数的路径。带本机环境信息的条目归入 `DeviceLocal`。
- 入站首次接收可应用任意有效的非零修订快照。已有记录按层、项目和条目标识比较，严格只应用下一修订。同修订、同 SHA-256、同墓碑状态的重放返回 `Unchanged`。修订分歧或标识不一致返回包含两侧修订号的 `Conflict`，无效信封返回 `Rejected`。
- 删除以无载荷墓碑同步，沿用已获准共享记录的内容指纹并保留修订号。旧快照无法覆盖墓碑。信封经 `kiana_json::js_object::stringify` 导出，JavaScript 安全范围内的整数使用 JSON 数字，范围外使用十进制字符串，全宽 `u64` 可无损往返。
- 本次交付覆盖 `kiana-memory` 同步核心。宿主负责验证入站身份和共享范围、原子提交合并结果、保留墓碑及接入跨设备传输与会话存储。当前信封携带当前版本的摘要，设备若独立生成同号修订，宿主须先解决分叉，再应用后续版本。
- 生产模块复用现有依赖，`src/lib.rs` 仅增加模块导出，原有的九个受保护文件均通过执行前后的 SHA-256 校验。下方 Git 状态包含任务启动前工作区已有的修改。

## 验收命令原始输出

以下命令按任务书顺序执行，使用统一增量编译环境。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

### 1. `wc -l crates/kiana-memory/src/sync_layers.rs`

退出码 `0`。

```text
249 crates/kiana-memory/src/sync_layers.rs
```

### 2. `rg -n "serde_json::to_string" crates/kiana-memory/src/ || echo "CLEAN: zero hits"`

退出码 `0`。

```text
CLEAN: zero hits
```

### 3. `cargo fmt --check -p kiana-memory`

退出码 `0`。标准输出和标准错误均为空。

```text
```

### 4. `cargo check -p kiana-memory --all-targets`

退出码 `0`。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-memory v0.1.0 (/home/ctyun/code/kiana/crates/kiana-memory)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 8.35s
```

### 5. `cargo clippy -p kiana-memory --no-deps -- -D warnings`

退出码 `0`。

```text
    Blocking waiting for file lock on build directory
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 5.95s
```

### 6. `cargo nextest run -p kiana-memory --test-threads 4`

退出码 `0`。

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-memory v0.1.0 (/home/ctyun/code/kiana/crates/kiana-memory)
    Finished `test` profile [unoptimized] target(s) in 1.16s
────────────
 Nextest run ID 6a382477-6c35-4041-83f4-9f31a682aed8 with nextest profile: default
    Starting 90 tests across 10 binaries
        PASS [   0.008s] ( 1/90) kiana-memory entry::tests::feedback_requires_why_and_how
        PASS [   0.009s] ( 2/90) kiana-memory entry::tests::json_string_has_stable_escaping_and_round_trips
        PASS [   0.010s] ( 3/90) kiana-memory entry::tests::file_bytes_round_trip
        PASS [   0.010s] ( 4/90) kiana-memory entry::tests::markdown_emphasis_labels_are_accepted
        PASS [   0.009s] ( 5/90) kiana-memory extract::tests::same_batch_source_key_collision_targets_the_new_unique_id
        PASS [   0.009s] ( 6/90) kiana-memory extract::tests::plan_filters_current_subagent_and_too_new
        PASS [   0.011s] ( 7/90) kiana-memory entry::tests::slug_is_stable_and_bounded
        PASS [   0.009s] ( 8/90) kiana-memory index::tests::empty_index_round_trips
        PASS [   0.010s] ( 9/90) kiana-memory extract::tests::watermark_uses_session_tiebreak
        PASS [   0.008s] (10/90) kiana-memory index::tests::future_version_is_reported
        PASS [   0.009s] (11/90) kiana-memory index::tests::entry_lines_are_bounded
        PASS [   0.012s] (12/90) kiana-memory index::tests::noncanonical_index_is_rejected
        PASS [   0.019s] (13/90) kiana-memory index::tests::truncation_has_exactly_one_warning_and_respects_caps
        PASS [   0.009s] (14/90) kiana-memory recall::delimiter_tests::memory_fields_cannot_introduce_context_delimiters
        PASS [   0.057s] (15/90) kiana-memory extract::tests::stale_lease_is_taken_over
        PASS [   0.024s] (16/90) kiana-memory redact::tests::common_secrets_are_redacted
        PASS [   0.091s] (17/90) kiana-memory extract::tests::commit_keeps_the_existing_session_tiebreak_when_none_is_provided
        PASS [   0.027s] (18/90) kiana-memory redact::tests::ordinary_words_are_untouched
        PASS [   0.073s] (19/90) kiana-memory lock::tests::lock_times_out_when_already_held
        PASS [   0.044s] (20/90) kiana-memory service::tests::audit_failure_is_not_silently_ignored
        PASS [   0.036s] (21/90) kiana-memory service::tests::denied_write_creates_audit_and_no_entry
        PASS [   0.034s] (22/90) kiana-memory service::tests::forget_store_error_is_audited
        PASS [   0.040s] (23/90) kiana-memory service::tests::rejected_maintenance_operations_are_audited
        PASS [   0.030s] (24/90) kiana-memory store::tests::atomic_write_leaves_no_temp_files
        PASS [   0.010s] (25/90) kiana-memory store::tests::corrupt_index_is_backed_up_and_refused
        PASS [   0.080s] (26/90) kiana-memory service::tests::write_redacts_secret_before_disk
        PASS [   0.048s] (27/90) kiana-memory store::tests::batch_failure_leaves_store_unchanged
        PASS [   0.112s] (28/90) kiana-memory store::tests::failed_index_switch_restores_every_topic
        PASS [   0.333s] (29/90) kiana-memory service::tests::concurrent_audit_appends_stay_well_formed
        PASS [   0.011s] (30/90) kiana-memory::extraction auto_extract_is_disabled_by_default
        PASS [   0.158s] (31/90) kiana-memory::concurrency two_processes_writing_concurrently_do_not_corrupt_the_index
        PASS [   0.054s] (32/90) kiana-memory::extraction commit_rejects_a_stale_revision
        PASS [   0.041s] (33/90) kiana-memory::extraction current_subagent_and_too_new_sessions_are_skipped
        PASS [   0.385s] (34/90) kiana-memory::concurrency losing_writer_times_out_and_winner_entry_is_parseable
        PASS [   0.015s] (35/90) kiana-memory::extraction load_failure_after_claim_releases_the_lease
        PASS [   0.230s] (36/90) kiana-memory::extraction crashed_consolidation_is_retried_after_stale_lease_without_duplicates
        PASS [   0.179s] (37/90) kiana-memory::extraction daily_budget_stops_further_runs_on_the_same_day
        PASS [   0.061s] (38/90) kiana-memory::extraction provider_failure_releases_lease_and_keeps_watermark
        PASS [   0.172s] (39/90) kiana-memory::extraction persistent_scan_failures_enter_retry_backoff
        PASS [   0.145s] (40/90) kiana-memory::extraction two_phase_extraction_redacts_everything_and_advances_watermark
        PASS [   0.097s] (41/90) kiana-memory::governance every_operation_gets_one_audit_record
        PASS [   0.028s] (42/90) kiana-memory::governance hostile_gate_blocks_write_and_audits_the_rejection
        PASS [   0.165s] (43/90) kiana-memory::governance approval_pins_full_entry_bytes_and_rejects_toctou_changes
        PASS [   0.066s] (44/90) kiana-memory::governance snapshot_is_frozen_mid_session_and_refreshes_after_compaction
        PASS [   0.074s] (45/90) kiana-memory::governance staging_is_read_only_and_approval_is_the_gated_write
        PASS [   0.144s] (46/90) kiana-memory::governance forget_writes_body_scrubbed_tombstones_and_cascades_derived_entries
        PASS [   0.012s] (47/90) kiana-memory::index_and_validation every_rendered_entry_line_is_bounded_even_for_huge_fields
        PASS [   0.032s] (48/90) kiana-memory::index_and_validation feedback_missing_how_to_apply_returns_field_error_and_leaves_files_untouched
        PASS [   0.034s] (49/90) kiana-memory::index_and_validation feedback_missing_why_returns_field_error_and_leaves_files_untouched
        PASS [   0.019s] (50/90) kiana-memory::index_and_validation five_hundred_entries_index_stays_within_caps_with_one_warning
        PASS [   0.089s] (51/90) kiana-memory::governance two_approvals_based_on_the_same_pinned_bytes_cannot_both_apply
        PASS [   0.022s] (52/90) kiana-memory::lock_timeout kernel_releases_lock_when_holder_is_killed
        PASS [   0.010s] (53/90) kiana-memory::lock_timeout open_existing_leaves_uninitialized_paths_unmodified
        PASS [   0.051s] (54/90) kiana-memory::index_and_validation valid_feedback_with_markdown_labels_is_written
        PASS [   0.012s] (55/90) kiana-memory::lock_timeout read_summary_handles_missing_blank_and_versioned_text
        PASS [   0.011s] (56/90) kiana-memory::lock_timeout read_summary_truncates_at_a_unicode_character_boundary
        PASS [   0.091s] (57/90) kiana-memory::index_and_validation rebuilding_an_index_from_five_hundred_topic_files_stays_within_caps
        PASS [   0.065s] (58/90) kiana-memory::recall already_surfaced_entries_are_not_reinjected
        PASS [   0.148s] (59/90) kiana-memory::lock_timeout rebuild_index_with_tolerates_corruption_and_is_idempotent
        PASS [   0.089s] (60/90) kiana-memory::recall deleted_file_is_dropped_and_other_selection_survives
        PASS [   0.050s] (61/90) kiana-memory::recall mtime_mismatch_is_dropped
        PASS [   0.056s] (62/90) kiana-memory::recall provider_error_falls_back_to_heuristic
        PASS [   0.273s] (63/90) kiana-memory::lock_timeout write_lock_timeout_does_not_touch_disk
        PASS [   0.011s] (64/90) kiana-memory::recall stale_system_time_does_not_panic
        PASS [   0.106s] (65/90) kiana-memory::recall provider_timeout_falls_back_to_heuristic_without_blocking
        PASS [   0.060s] (66/90) kiana-memory::recall zero_selection_produces_no_message
        PASS [   0.009s] (67/90) kiana-memory::sync_layers all_four_layers_follow_the_default_and_enabled_policy_matrix
        PASS [   0.015s] (68/90) kiana-memory::sync_layers envelope_json_round_trips_full_width_versions_and_timestamps
        PASS [   0.010s] (69/90) kiana-memory::sync_layers envelope_json_uses_canonical_escaping_and_preserves_all_fields
        PASS [   0.017s] (70/90) kiana-memory::sync_layers inbound_merge_rejects_private_layers_and_malformed_content
        PASS [   0.014s] (71/90) kiana-memory::sync_layers merge_is_idempotent_and_applies_the_direct_successor_even_with_the_same_content
        PASS [   0.014s] (72/90) kiana-memory::sync_layers merge_reports_competing_stale_and_skipped_revisions
        PASS [   0.014s] (73/90) kiana-memory::sync_layers merge_requires_the_same_entry_layer_and_project
        PASS [   0.019s] (74/90) kiana-memory::sync_layers outbound_batch_detects_absolute_paths_across_platforms
        PASS [   0.016s] (75/90) kiana-memory::sync_layers outbound_batch_does_not_leak_paths_through_wire_metadata
        PASS [   0.019s] (76/90) kiana-memory::sync_layers outbound_batch_keeps_only_the_authorized_layers_and_projects
        PASS [   0.011s] (77/90) kiana-memory::sync_layers project_authorization_is_exact_and_independent_of_user_global
        PASS [   0.239s] (78/90) kiana-memory::recall token_budget_is_respected
        PASS [   0.018s] (79/90) kiana-memory::sync_layers tombstone_sync_keeps_its_revision_and_prevents_a_stale_restore
        PASS [   0.325s] (80/90) kiana-memory::recall selects_at_most_five_and_renders_one_fenced_message
        PASS [   0.032s] (81/90) kiana-memory::write_contract byte_budget_exceeded_leaves_store_unchanged
        PASS [   0.039s] (82/90) kiana-memory::write_contract corrupt_index_is_backed_up_and_never_overwritten
        PASS [   0.038s] (83/90) kiana-memory::write_contract corrupt_topic_file_is_backed_up_and_never_overwritten
        PASS [   0.095s] (84/90) kiana-memory::write_contract batch_is_atomic_and_reports_budget_usage
        PASS [   0.035s] (85/90) kiana-memory::write_contract manifest_scan_is_capped_at_two_hundred_files
        PASS [   1.568s] (86/90) kiana-memory::concurrency simultaneous_extraction_claim_has_exactly_one_winner
        PASS [   0.080s] (87/90) kiana-memory::write_contract stale_revision_is_rejected_without_writes
        PASS [   0.121s] (88/90) kiana-memory::write_contract remove_then_add_same_slug_in_one_batch_keeps_the_new_file
        PASS [   0.089s] (89/90) kiana-memory::write_contract successful_writes_leave_no_temp_files
        PASS [   0.156s] (90/90) kiana-memory::write_contract patch_requires_unique_span_and_remove_works
────────────
     Summary [   1.891s] 90 tests run: 90 passed, 0 skipped
```

### 7. `git status --short -- crates/kiana-memory/`

退出码 `0`。

```text
 M crates/kiana-memory/Cargo.toml
 M crates/kiana-memory/src/entry.rs
 M crates/kiana-memory/src/extract.rs
 M crates/kiana-memory/src/lib.rs
 M crates/kiana-memory/src/lock.rs
 M crates/kiana-memory/src/recall.rs
 M crates/kiana-memory/src/service.rs
 M crates/kiana-memory/src/store.rs
 M crates/kiana-memory/tests/lock_timeout.rs
?? crates/kiana-memory/src/sync_layers.rs
?? crates/kiana-memory/tests/sync_layers.rs
```
