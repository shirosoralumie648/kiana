# W11-S3 桌面同步与远控状态验收报告

已完成 `kiana-desktop-core` 的同步与远控状态投影。六条指定验收命令最终均退出 0，严格 Clippy 和 Rustdoc 零警告，nextest 全部 37 项通过。

## 状态投影

- `kiana_desktop_core::sync_status::MeshStatusSnapshot::project` 接收配置同步引擎的 `ConfigSyncPlan`、账号信封、设备设置和最新合并结果。账号层提供修订号、更新时间和顶层字段数，设备层提供顶层字段数。合并结果区分已应用、无变化和冲突，并提供冲突修订号、变更字段数和回滚可用状态。
- 配对状态覆盖空闲、待审批、授权中、已批准、已拒绝和已过期。待审批及授权中的流程在截止毫秒进入过期状态。
- 临时会话按调用方提供的当前时间计算 `remainingMs`。期限到达时剩余值为零，服务端确认撤销后立即归零并标记已踢出。踢出操作可用性由会话状态、当前主控权限和临时模式决定，仍有效且具备权限的会话可重试失败的请求。
- JSON 由 `kiana_json::js_object::stringify` 生成，使用 camelCase 字段和 snake_case 状态值。超出 JavaScript 安全整数范围的修订号、时间戳和倒计时使用十进制字符串。投影通过固定字段和类型约束排除设置键值、回滚原文、来源设备 ID、配对码、令牌、底层错误及本机绝对路径。会话使用现有撤销接口认可的公开 UUID。
- 本切片交付公开 Rust 类型及可供 Tauri 和 `desktop/ui` 传输的 JSON 契约，运行期 UI 接入和实际撤销调用在调用方完成。`remainingMs` 是生成时刻的剩余值，调用方可以随刷新重新投影。撤销授权由动作接入方再次校验。

## 结构上限

用仓库架构扫描器计算生产函数的起止行，并单独核对全部生产文件的物理行数。

| 生产文件 | 物理行数 | 生产行数 | 最长生产函数行数 |
| --- | ---: | ---: | ---: |
| `deep_link.rs` | 9 | 9 | 3 |
| `desktop_state.rs` | 90 | 90 | 18 |
| `host_link.rs` | 512 | 512 | 73 |
| `lib.rs` | 63 | 30 | 0 |
| `mesh_bridge.rs` | 450 | 450 | 37 |
| `protocol.rs` | 255 | 255 | 40 |
| `redact.rs` | 214 | 214 | 65 |
| `sidecar.rs` | 591 | 591 | 86 |
| `sync_status.rs` | 296 | 296 | 28 |
| `update_policy.rs` | 356 | 356 | 41 |

全部 10 个生产文件符合 600 行上限，生产函数符合 120 行上限，新增模块符合 300 行上限。

## 集成测试

新增 `crates/kiana-desktop-core/tests/sync_status.rs` 的 7 个用例覆盖空快照、双层配置与 CAS 结果、账号设置传输策略与真实引擎的一致性、配对截止边界、会话倒计时与撤销状态、主控权限与临时模式，以及浏览器整数精度。脱敏用例覆盖账户和设备设置、冲突字段、回滚内容、凭据标记、来源设备 ID、Unix 和 Windows 路径。

## 指定验收

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-desktop-core -- --check` | 0 | 格式通过，命令无输出 |
| `cargo check -p kiana-desktop-core --all-targets` | 0 | 全目标编译检查通过 |
| `cargo clippy -p kiana-desktop-core --all-targets --no-deps -- -D warnings` | 0 | 全目标严格 Clippy 通过，零警告 |
| `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-desktop-core --no-deps` | 0 | 严格 Rustdoc 通过，零警告 |
| `cargo nextest run -p kiana-desktop-core --test-threads 4` | 0 | 37 项通过，0 项跳过 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 全仓 ratchet 和 serde 两项均通过 |

首次严格 Clippy 退出 101。既有 `tests/mesh_bridge.rs` 的 `mesh_timing_requires_positive_intervals_and_caps_reconnect_backoff` 在 `Default::default()` 之后单独赋值，触发 `field_reassign_with_default`。改为在结构体初始化中设置 `allow_write`，复跑格式、全目标检查和严格 Clippy 均通过。

实现改动位于 `crates/kiana-desktop-core`，交付文档为本报告。仓库范围内比对了 42 份 `Cargo.toml` 和 `Cargo.lock` 的实施前后 SHA-256，全部一致。依赖增量为零，Git 操作用于读取状态与差异。

### 最终验收的实际输出

#### `cargo fmt -p kiana-desktop-core -- --check`

标准输出与标准错误均为空。

#### `cargo check -p kiana-desktop-core --all-targets`

```text
    Blocking waiting for file lock on build directory
    Checking kiana-desktop-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-desktop-core)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 30.49s
```

#### `cargo clippy -p kiana-desktop-core --all-targets --no-deps -- -D warnings`

```text
    Checking kiana-desktop-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-desktop-core)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.83s
```

#### `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-desktop-core --no-deps`

```text
    Blocking waiting for file lock on build directory
 Documenting kiana-desktop-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-desktop-core)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 11s
   Generated /data/cargo-target/doc/kiana_desktop_core/index.html
```

#### `cargo nextest run -p kiana-desktop-core --test-threads 4`

```text
   Compiling kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
   Compiling kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
   Compiling kiana-desktop-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-desktop-core)
    Finished `test` profile [unoptimized] target(s) in 46.88s
────────────
 Nextest run ID f36112ca-8238-4b5b-96b2-2d686e324e71 with nextest profile: default
    Starting 37 tests across 5 binaries
        PASS [   0.009s] ( 1/37) kiana-desktop-core redact::removes_refresh_credentials_and_secret_handles
        PASS [   0.014s] ( 2/37) kiana-desktop-core tests::public_types_are_send
        PASS [   0.013s] ( 3/37) kiana-desktop-core::host_link_and_sidecar_test live_host_handshake_snapshot_busy_and_shutdown_when_available
        PASS [   0.014s] ( 4/37) kiana-desktop-core::host_link_and_sidecar_test unix::cancellation_interrupts_handshake_and_closes_pipes
        PASS [   0.025s] ( 5/37) kiana-desktop-core::host_link_and_sidecar_test unix::cancellation_of_written_request_preserves_connection
        PASS [   0.065s] ( 6/37) kiana-desktop-core::host_link_and_sidecar_test unix::stderr_tail_is_bounded_and_keeps_recent_records
        PASS [   0.079s] ( 7/37) kiana-desktop-core::host_link_and_sidecar_test unix::stdio_correlates_reordered_responses_and_shuts_down_cleanly
        PASS [   0.011s] ( 8/37) kiana-desktop-core::mesh_bridge ceiling_denial_json_is_structured_and_deterministic
        PASS [   0.011s] ( 9/37) kiana-desktop-core::mesh_bridge control_url_allows_wss_and_literal_ipv4_loopback_ws
        PASS [   0.012s] (10/37) kiana-desktop-core::mesh_bridge control_url_rejects_plaintext_remote_and_malformed_authorities
        PASS [   0.011s] (11/37) kiana-desktop-core::mesh_bridge dispatch_hard_denies_excess_permissions_and_capacity
        PASS [   0.013s] (12/37) kiana-desktop-core::mesh_bridge dispatch_requires_each_workspace_under_an_allowed_root
        PASS [   0.012s] (13/37) kiana-desktop-core::mesh_bridge dispatch_resolves_symlinks_before_admitting_a_workspace
        PASS [   0.015s] (14/37) kiana-desktop-core::mesh_bridge ephemeral_session_keeps_all_three_sinks_in_memory_until_exit
        PASS [   0.010s] (15/37) kiana-desktop-core::mesh_bridge mesh_timing_requires_positive_intervals_and_caps_reconnect_backoff
        PASS [   0.034s] (16/37) kiana-desktop-core::mesh_bridge persistent_session_uses_normal_backends_and_canonical_json
        PASS [   0.009s] (17/37) kiana-desktop-core::mesh_bridge step_up_allows_only_one_concurrent_consumer
        PASS [   0.009s] (18/37) kiana-desktop-core::mesh_bridge step_up_checks_monotonic_expiry_at_the_exact_deadline
        PASS [   0.011s] (19/37) kiana-desktop-core::mesh_bridge step_up_only_queues_write_requests_and_rejection_is_final
        PASS [   0.009s] (20/37) kiana-desktop-core::protocol_replay_and_state_test deep_links_allow_only_the_projection_route_and_query
        PASS [   0.027s] (21/37) kiana-desktop-core::protocol_replay_and_state_test desktop_preferences_migrate_and_persist_only_whitelisted_fields
        PASS [   0.009s] (22/37) kiana-desktop-core::protocol_replay_and_state_test diagnostics_strip_controls_and_redact_credentials
        PASS [   0.024s] (23/37) kiana-desktop-core::protocol_replay_and_state_test operation_whitelist_and_ui_error_mapping
        PASS [   0.023s] (24/37) kiana-desktop-core::protocol_replay_and_state_test projection_preserves_snapshot_on_gap_and_tracks_unknown_events
        PASS [   0.411s] (25/37) kiana-desktop-core::host_link_and_sidecar_test unix::stop_kills_the_process_group_after_grace
        PASS [   0.009s] (26/37) kiana-desktop-core::protocol_replay_and_state_test updates_verify_policy_digest_and_signature_before_staging
        PASS [   0.202s] (27/37) kiana-desktop-core::protocol_replay_and_state_test replay_every_fixture
        PASS [   0.086s] (28/37) kiana-desktop-core::protocol_replay_and_state_test verified_update_replaces_and_rolls_back
        PASS [   0.582s] (29/37) kiana-desktop-core::host_link_and_sidecar_test unix::retries_then_fails_and_stderr_is_redacted
        PASS [   0.010s] (30/37) kiana-desktop-core::sync_status empty_snapshot_reports_private_device_and_idle_pairing
        PASS [   0.014s] (31/37) kiana-desktop-core::sync_status pairing_projects_approval_and_expiry_at_the_exact_deadline
        PASS [   0.068s] (32/37) kiana-desktop-core::sync_status browser_wire_preserves_large_revisions_and_remaining_time
        PASS [   0.009s] (33/37) kiana-desktop-core::sync_status temporary_sessions_require_authority_to_kick_out_or_retry
        PASS [   0.010s] (34/37) kiana-desktop-core::sync_status temporary_sessions_show_countdown_and_kick_out_progress
        PASS [   0.083s] (35/37) kiana-desktop-core::sync_status config_layers_and_cas_outcomes_include_metadata_without_payloads
        PASS [   0.061s] (36/37) kiana-desktop-core::sync_status sync_availability_matches_the_engine_across_policy_and_session_modes
        PASS [   0.900s] (37/37) kiana-desktop-core::host_link_and_sidecar_test unix::handshake_errors_fail_closed
────────────
     Summary [   0.918s] 37 tests run: 37 passed, 0 skipped
```

#### `python3 scripts/check_architecture.py --check-ratchet --check-serde`

```text
[PASS] ratchet (scanned_files=1822, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1822)
Architecture checks: PASS (2/2)
```

### 首次严格 Clippy 的实际输出

```text
    Blocking waiting for file lock on build directory
    Checking kiana-desktop-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-desktop-core)
error: field assignment outside of initializer for an instance created with Default::default()
  --> crates/kiana-desktop-core/tests/mesh_bridge.rs:81:5
   |
81 |     policy.allow_write = true;
   |     ^^^^^^^^^^^^^^^^^^^^^^^^^^
   |
note: consider initializing the variable with `kiana_desktop_core::mesh_bridge::DesktopLocalCeiling { allow_write: true, ..Default::default() }` and removing relevant reassignments
  --> crates/kiana-desktop-core/tests/mesh_bridge.rs:80:5
   |
80 |     let mut policy = DesktopLocalCeiling::default();
   |     ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
   = help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#field_reassign_with_default
   = note: `-D clippy::field-reassign-with-default` implied by `-D warnings`
   = help: to override `-D warnings` add `#[allow(clippy::field_reassign_with_default)]`

error: could not compile `kiana-desktop-core` (test "mesh_bridge") due to 1 previous error
warning: build failed, waiting for other jobs to finish...
```
