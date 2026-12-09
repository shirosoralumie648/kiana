# W16-S6 整改结果

本次完成 `kiana-desktop-core` 的 DC-01、DC-02、DC-03、DC-04、DC-05 和 DC-07。实施前完整阅读了任务文件、桌面核心审计报告和本次工作区指令。变更范围为 `crates/kiana-desktop-core` 与本报告。根 `Cargo.toml` 和 `Cargo.lock` 的 SHA-256 在实施前后保持一致。Git 仅用于只读查询。 [任务](W16-S6_task.md) · [审计报告](../../../reports/crate-gap-audit/kiana-desktop-core.md)

## 实现与回归

- **DC-01 · Ed25519 更新验签与回滚**。使用 `ed25519-dalek` 严格校验 32 字节公钥和十六进制编码的 64 字节签名。调用方可同时配置多把可信公钥，清单以签名覆盖的 `key_id` 选择公钥。签名覆盖版本、来源、SHA-256、关闭开关、目标三元组、组件和密钥 ID。旧清单仍可反序列化，安装前必须具备绑定字段并与本地策略匹配。`file://` 支持路径中的空格和 `%20`，解析后的文件须位于配置的可信根目录内。安装在目标目录原子发布暂存文件，先写回滚备份。健康检查和安装后摘要校验均通过才提交版本记录。安装与恢复共用目标锁，过期的并发候选无法覆盖已提交的新版本。回归覆盖密钥轮换、字段和产物篡改、非法签名和密钥、来源校验、并发安装、健康检查失败与中断恢复。 [更新策略](../../../crates/kiana-desktop-core/src/update_policy.rs) · [安装事务](../../../crates/kiana-desktop-core/src/update_policy/install.rs) · [测试](../../../crates/kiana-desktop-core/tests/update_policy.rs)
- **DC-02 · HostLink 取消与背压**。单请求取消可以跳过尚未开始写入的帧。`write_all` 和 `flush` 一旦开始，只处理链路级取消。事件缓冲从 64 扩至 256 条，满载后保留已入队事件，将丢失事件合并为一条标准 `Overflow`，携带最早丢失序号并触发快照恢复。即使后续没有任何入站帧，通知也能被消费。回归覆盖写入半帧时取消、事件积压期间继续应答，以及读完溢出通知后恢复投递。 [链路](../../../crates/kiana-desktop-core/src/host_link.rs) · [事件缓冲](../../../crates/kiana-desktop-core/src/host_link/event_buffer.rs) · [测试](../../../crates/kiana-desktop-core/tests/host_link_transport.rs)
- **DC-03 · Sidecar 重试预算**。连续 `Ready` 达到可配置阈值后，重试计数归零，默认阈值为 30 秒。连续短时失败仍会耗尽重试额度。状态历史保留最近 64 条，避免长期反复重连时持续增长。替身进程测试验证稳定运行后的五次断连均能恢复。 [监管逻辑](../../../crates/kiana-desktop-core/src/sidecar.rs) · [测试](../../../crates/kiana-desktop-core/tests/host_link_and_sidecar_test.rs)
- **DC-04 · 前台回放门禁**。`receive` 和 `receive_line` 在等待重新同步时直接忽略普通事件，保留快照、游标和回放统计。有效快照重新开放回放，`server.heartbeat` 与作为心跳处理的 `server.connected` 仍更新活性。回归覆盖截断、超长帧、随后到达的增量和有效快照恢复。 [状态引擎](../../../crates/kiana-desktop-core/src/protocol.rs) · [测试](../../../crates/kiana-desktop-core/tests/protocol_replay_and_state_test.rs)
- **DC-05 · 深链五态解析**。移除了把任意可解析深链直接标为 `Valid` 的 `parse_link` 入口。`resolve_link` 接受 `kiana://w/{work_uid}/r/{run_id}` 和协议规定的 `n`、`a`、`v`、`as_of` 参数。路由、字符、重复参数和序号先经语法校验，预选目标仅在调用方的权限和时效查询返回 `Valid` 时提供。回归覆盖五种解析结果，以及非法动作、重复参数、控制权限参数和越界序号。 [深链入口](../../../crates/kiana-desktop-core/src/deep_link.rs) · [测试](../../../crates/kiana-desktop-core/tests/protocol_replay_and_state_test.rs)
- **DC-07 · 审批队列和重连抖动**。Step-Up 队列默认最多保留 64 项，最长 TTL 为 5 分钟，两个上限均可设置。查询、撤销和决策会清理已到期请求，审批只能消费一次。提供 `list_pending()`、`peek()` 和 `cancel_by_task()`。Mesh 重连在指数退避值附近加入最多 25% 的随机抖动，限制在配置的最小和最大时延内。 [Mesh 核心](../../../crates/kiana-desktop-core/src/mesh_bridge.rs) · [测试](../../../crates/kiana-desktop-core/tests/mesh_bridge.rs)

## 验收命令

所有指定命令均在仓库根目录执行，使用任务指定的环境变量。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 指定命令 | 退出码 | 结果 |
|---|---:|---|
| `cargo fmt -p kiana-desktop-core -- --check` | 0 | 通过，无输出 |
| `cargo check -p kiana-desktop-core --all-targets` | 0 | 通过 |
| `cargo clippy -p kiana-desktop-core --all-targets --no-deps -- -D warnings` | 0 | 通过 |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-desktop-core --no-deps` | 0 | 通过，生成 crate 文档 |
| `cargo nextest run -p kiana-desktop-core --test-threads 4` | 0 | 51 项通过，其中一项真实宿主用例因缺少二进制而提前返回 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 通过，扫描 1956 个 Rust 文件，两项检查均通过 |

首轮执行发现更新代码的格式差异和 Clippy `collapsible_if`，以及旧超长帧夹具仍要求重同步期间把水位从 0 推进到 5。格式和 Clippy 问题已修复，夹具现断言丢弃增量后水位保持 0。表中数据与下方输出取自修改后的完整复跑。

## 验证边界

- Linux Nextest 的 51 个通过项含一个条件式宿主集成用例。单独重跑确认默认路径缺少 `kiana-host`，该用例未进入真实宿主握手。部分帧取消、满队列和 Sidecar 重连分别由内存管道和替身进程验证。
- 补充执行了 `cargo check --locked -p kiana-desktop-core --target x86_64-pc-windows-msvc --all-targets`，退出码为 101。构建在 `zstd-sys` 和 `aws-lc-sys` 停止，日志报告该目标不支持当前 GNU 编译器，且 NASM 不可用。Windows 上停止目标程序后替换与断电恢复仍未实机验证。
- 更新调用方负责提供可信公钥、预期目标与组件、当前版本和可信安装目录。本切片验证了桌面核心库入口，桌面壳中的发布更新流程未做端到端验证。

## 指定命令原始输出

`cargo fmt -p kiana-desktop-core -- --check` 无标准输出或标准错误。

<details>
<summary>cargo check -p kiana-desktop-core --all-targets</summary>

```text
    Blocking waiting for file lock on build directory
    Checking kiana-desktop-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-desktop-core)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 6.59s
```

</details>

<details>
<summary>cargo clippy -p kiana-desktop-core --all-targets --no-deps -- -D warnings</summary>

```text
    Checking kiana-desktop-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-desktop-core)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 2.64s
```

</details>

<details>
<summary>RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-desktop-core --no-deps</summary>

```text
 Documenting kiana-desktop-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-desktop-core)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 5.91s
   Generated /data/cargo-target/doc/kiana_desktop_core/index.html
```

</details>

<details>
<summary>cargo nextest run -p kiana-desktop-core --test-threads 4</summary>

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-desktop-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-desktop-core)
    Finished `test` profile [unoptimized] target(s) in 5.55s
────────────
 Nextest run ID b4583d9d-d804-48e5-b27b-07d965bcc795 with nextest profile: default
    Starting 51 tests across 7 binaries
        PASS [   0.008s] ( 1/51) kiana-desktop-core tests::public_types_are_send
        PASS [   0.008s] ( 2/51) kiana-desktop-core redact::removes_refresh_credentials_and_secret_handles
        PASS [   0.010s] ( 3/51) kiana-desktop-core::host_link_and_sidecar_test unix::cancellation_interrupts_handshake_and_closes_pipes
        PASS [   0.011s] ( 4/51) kiana-desktop-core::host_link_and_sidecar_test live_host_handshake_snapshot_busy_and_shutdown_when_available
        PASS [   0.026s] ( 5/51) kiana-desktop-core::host_link_and_sidecar_test unix::cancellation_of_written_request_preserves_connection
        PASS [   0.068s] ( 6/51) kiana-desktop-core::host_link_and_sidecar_test unix::stderr_tail_is_bounded_and_keeps_recent_records
        PASS [   0.077s] ( 7/51) kiana-desktop-core::host_link_and_sidecar_test unix::stdio_correlates_reordered_responses_and_shuts_down_cleanly
        PASS [   0.551s] ( 8/51) kiana-desktop-core::host_link_and_sidecar_test unix::retries_then_fails_and_stderr_is_redacted
        PASS [   0.409s] ( 9/51) kiana-desktop-core::host_link_and_sidecar_test unix::stop_kills_the_process_group_after_grace
        PASS [   0.030s] (10/51) kiana-desktop-core::host_link_transport cancelling_during_a_partial_write_preserves_the_frame_and_connection
        PASS [   0.008s] (11/51) kiana-desktop-core::mesh_bridge ceiling_denial_json_is_structured_and_deterministic
        PASS [   0.010s] (12/51) kiana-desktop-core::mesh_bridge control_url_allows_wss_and_literal_ipv4_loopback_ws
        PASS [   0.012s] (13/51) kiana-desktop-core::mesh_bridge control_url_rejects_plaintext_remote_and_malformed_authorities
        PASS [   0.015s] (14/51) kiana-desktop-core::mesh_bridge dispatch_hard_denies_excess_permissions_and_capacity
        PASS [   0.014s] (15/51) kiana-desktop-core::mesh_bridge dispatch_requires_each_workspace_under_an_allowed_root
        PASS [   0.067s] (16/51) kiana-desktop-core::host_link_transport full_event_queue_coalesces_overflow_and_keeps_requests_live
        PASS [   0.012s] (17/51) kiana-desktop-core::mesh_bridge dispatch_resolves_symlinks_before_admitting_a_workspace
        PASS [   0.011s] (18/51) kiana-desktop-core::mesh_bridge ephemeral_session_keeps_all_three_sinks_in_memory_until_exit
        PASS [   0.018s] (19/51) kiana-desktop-core::mesh_bridge mesh_timing_requires_positive_intervals_and_caps_reconnect_backoff
        PASS [   0.011s] (20/51) kiana-desktop-core::mesh_bridge step_up_allows_only_one_concurrent_consumer
        PASS [   0.011s] (21/51) kiana-desktop-core::mesh_bridge step_up_bounds_admission_and_releases_expired_slots
        PASS [   0.050s] (22/51) kiana-desktop-core::mesh_bridge persistent_session_uses_normal_backends_and_canonical_json
        PASS [   0.009s] (23/51) kiana-desktop-core::mesh_bridge step_up_cancels_all_live_requests_for_the_task_only
        PASS [   0.010s] (24/51) kiana-desktop-core::mesh_bridge step_up_checks_monotonic_expiry_at_the_exact_deadline
        PASS [   0.009s] (25/51) kiana-desktop-core::mesh_bridge step_up_default_queue_limits_guest_requests
        PASS [   0.009s] (26/51) kiana-desktop-core::mesh_bridge step_up_only_queues_write_requests_and_rejection_is_final
        PASS [   0.010s] (27/51) kiana-desktop-core::protocol_replay_and_state_test deep_links_allow_only_the_projection_route_and_query
        PASS [   0.015s] (28/51) kiana-desktop-core::protocol_replay_and_state_test diagnostics_strip_controls_and_redact_credentials
        PASS [   0.032s] (29/51) kiana-desktop-core::protocol_replay_and_state_test desktop_preferences_migrate_and_persist_only_whitelisted_fields
        PASS [   0.031s] (30/51) kiana-desktop-core::protocol_replay_and_state_test operation_whitelist_and_ui_error_mapping
        PASS [   0.036s] (31/51) kiana-desktop-core::protocol_replay_and_state_test projection_preserves_snapshot_on_gap_and_tracks_unknown_events
        PASS [   0.025s] (32/51) kiana-desktop-core::protocol_replay_and_state_test resync_gate_preserves_the_replay_until_a_new_snapshot
        PASS [   0.010s] (33/51) kiana-desktop-core::protocol_replay_and_state_test updates_verify_policy_digest_and_signature_before_staging
        PASS [   0.890s] (34/51) kiana-desktop-core::host_link_and_sidecar_test unix::handshake_errors_fail_closed
        PASS [   0.889s] (35/51) kiana-desktop-core::host_link_and_sidecar_test unix::stable_sidecars_recover_the_retry_budget_after_each_disconnect
        PASS [   0.077s] (36/51) kiana-desktop-core::protocol_replay_and_state_test verified_update_replaces_and_rolls_back
        PASS [   0.010s] (37/51) kiana-desktop-core::sync_status empty_snapshot_reports_private_device_and_idle_pairing
        PASS [   0.011s] (38/51) kiana-desktop-core::sync_status pairing_projects_approval_and_expiry_at_the_exact_deadline
        PASS [   0.157s] (39/51) kiana-desktop-core::protocol_replay_and_state_test replay_every_fixture
        PASS [   0.013s] (40/51) kiana-desktop-core::sync_status temporary_sessions_require_authority_to_kick_out_or_retry
        PASS [   0.064s] (41/51) kiana-desktop-core::sync_status config_layers_and_cas_outcomes_include_metadata_without_payloads
        PASS [   0.012s] (42/51) kiana-desktop-core::sync_status temporary_sessions_show_countdown_and_kick_out_progress
        PASS [   0.071s] (43/51) kiana-desktop-core::sync_status browser_wire_preserves_large_revisions_and_remaining_time
        PASS [   0.028s] (44/51) kiana-desktop-core::update_policy ed25519_rejects_invalid_key_sets_and_signatures
        PASS [   0.071s] (45/51) kiana-desktop-core::sync_status sync_availability_matches_the_engine_across_policy_and_session_modes
        PASS [   0.009s] (46/51) kiana-desktop-core::update_policy legacy_manifests_deserialize_but_cannot_bypass_binding
        PASS [   0.009s] (47/51) kiana-desktop-core::update_policy local_sources_allow_spaces_inside_the_configured_root
        PASS [   0.092s] (48/51) kiana-desktop-core::update_policy ed25519_accepts_rotating_keys_and_rejects_payload_tampering
        PASS [   0.084s] (49/51) kiana-desktop-core::update_policy recovery_keeps_a_committed_update_and_restores_a_missing_target
        PASS [   0.136s] (50/51) kiana-desktop-core::update_policy invalid_published_bytes_roll_back_and_failed_restore_retains_the_backup
        PASS [   0.204s] (51/51) kiana-desktop-core::update_policy installs_serialize_and_reject_a_staged_release_older_than_the_commit
────────────
     Summary [   1.176s] 51 tests run: 51 passed, 0 skipped
```

</details>

<details>
<summary>python3 scripts/check_architecture.py --check-ratchet --check-serde</summary>

```text
[PASS] ratchet (scanned_files=1956, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1956)
Architecture checks: PASS (2/2)
```

</details>

## 补充验证输出摘录

```text
warning: zstd-sys@2.1.2+zstd.1.5.7: GNU compiler is not supported for this target
error: failed to run custom build command for `zstd-sys v2.1.2+zstd.1.5.7`
warning: aws-lc-sys@0.46.0: NASM command not found or failed to execute.
error: failed to run custom build command for `aws-lc-sys v0.46.0`
```

```text
Host binary unavailable: /data/cargo-target/debug/kiana-host
```
