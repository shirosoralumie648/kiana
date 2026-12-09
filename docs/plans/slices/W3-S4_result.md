# W3-S4 结果报告

## 实现

- `DesktopMeshConfig` 校验控制面 URL，仅允许 `wss://` 或主机严格等于 `127.0.0.1` 的 `ws://`。心跳周期必须为正，重连使用有上限的指数退避。
- `evaluate_remote_dispatch` 对每个请求工作区检查绝对路径、`..`、目录存在性和符号链接解析结果，并按路径组件核对允许根目录。它硬拒绝关闭沙箱、并发已满、超出写入或 Shell 权限，以及未满足强制 E2EE 的派工。拒绝原因使用 `kiana_json` 输出结构化 JSON。
- `DesktopStepUpQueue` 把一次性审批 ID 绑定到访客写请求，在同一把锁内检查单调时钟的有效期并消费 ID。批准、拒绝和超时都会使该 ID 失效，并发提交只有首次生效。
- `EphemeralDesktopGuard` 识别 `--ephemeral`，把桌面状态、历史会话索引和凭据留在当前会话的内存中，并跳过磁盘与凭据持久化后端。销毁守卫即释放会话状态。普通模式使用桌面状态写入接口、原子索引写入和调用方提供的凭据后端。
- 新增 12 个确定性集成测试，覆盖 URL 与退避、派工门禁、符号链接越界、审批到期及并发防重放、临时会话退出清理、普通模式持久化和规范 JSON。

## 切片边界

本次交付覆盖 `kiana-desktop-core` 的桥接逻辑和持久化入口。Tauri 二进制的参数解析位于任务书的文件所有权之外，当前仍会拒绝 `--ephemeral`。端到端接入还涉及 Tauri/sidecar 调用方提供已验证的 E2EE 状态，在派工时原子占用任务名额，并在实际 I/O 上施加沙箱约束。

## 验收结论

任务书中的七条验收命令均以退出码 0 完成。Nextest 共运行 30 项，30 项通过、0 项跳过，包含全部 12 项新增测试。生产文件 450 行，最长函数 37 行，生产目录的禁用 JSON 调用零命中。Cargo 清单、锁文件和验收状态中三个已有本地修改的源码文件，在验收前后的 SHA-256 一致。

## 验收命令及原始输出

以下命令使用任务书指定的增量编译环境。每项输出均为该命令的原始标准输出和标准错误。格式检查成功时无输出。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

### 1. 生产文件行数

```bash
wc -l crates/kiana-desktop-core/src/mesh_bridge.rs
```

退出码 `0`。

```text
450 crates/kiana-desktop-core/src/mesh_bridge.rs
```

### 2. JSON 输出禁用项

```bash
rg -n "serde_json::to_string" crates/kiana-desktop-core/src/ || echo "CLEAN: zero hits"
```

退出码 `0`。

```text
CLEAN: zero hits
```

### 3. 格式检查

```bash
cargo fmt --check -p kiana-desktop-core
```

退出码 `0`。

```text
```

### 4. 所有目标编译检查

```bash
cargo check -p kiana-desktop-core --all-targets
```

退出码 `0`。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-sandbox v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sandbox)
    Checking kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
    Checking kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
    Checking kiana-desktop-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-desktop-core)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 24.69s
```

### 5. 严格 Clippy

```bash
cargo clippy -p kiana-desktop-core --no-deps -- -D warnings
```

退出码 `0`。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-json v0.1.0 (/home/ctyun/code/kiana/crates/kiana-json)
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
    Checking kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
    Checking kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
    Checking kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
    Checking kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
    Checking kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
    Checking kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
    Checking kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
    Checking kiana-desktop-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-desktop-core)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 33.75s
```

### 6. Nextest 测试

```bash
cargo nextest run -p kiana-desktop-core --test-threads 4
```

退出码 `0`。

```text
    Blocking waiting for file lock on build directory
   Compiling tokio-util v0.7.20
   Compiling tower v0.5.3
   Compiling async-compression v0.4.51
   Compiling tokio-tungstenite v0.30.0
   Compiling kiana-sandbox v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sandbox)
   Compiling h2 v0.4.20
   Compiling tower-http v0.6.11
   Compiling kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
   Compiling hyper v1.12.0
   Compiling hyper-util v0.1.21
   Compiling hyper-rustls v0.27.10
   Compiling reqwest v0.13.5
   Compiling kiana-telemetry v0.1.0 (/home/ctyun/code/kiana/crates/kiana-telemetry)
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
   Compiling kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
   Compiling kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
   Compiling kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
   Compiling kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
   Compiling kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
   Compiling kiana-desktop-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-desktop-core)
    Finished `test` profile [unoptimized] target(s) in 3m 57s
────────────
 Nextest run ID e65e4ed5-e004-4673-a170-41c6b06b0ab4 with nextest profile: default
    Starting 30 tests across 4 binaries
        PASS [   0.008s] ( 1/30) kiana-desktop-core redact::removes_refresh_credentials_and_secret_handles
        PASS [   0.008s] ( 2/30) kiana-desktop-core tests::public_types_are_send
        PASS [   0.010s] ( 3/30) kiana-desktop-core::host_link_and_sidecar_test live_host_handshake_snapshot_busy_and_shutdown_when_available
        PASS [   0.010s] ( 4/30) kiana-desktop-core::host_link_and_sidecar_test unix::cancellation_interrupts_handshake_and_closes_pipes
        PASS [   0.032s] ( 5/30) kiana-desktop-core::host_link_and_sidecar_test unix::cancellation_of_written_request_preserves_connection
        PASS [   0.069s] ( 6/30) kiana-desktop-core::host_link_and_sidecar_test unix::stderr_tail_is_bounded_and_keeps_recent_records
        PASS [   0.087s] ( 7/30) kiana-desktop-core::host_link_and_sidecar_test unix::stdio_correlates_reordered_responses_and_shuts_down_cleanly
        PASS [   0.010s] ( 8/30) kiana-desktop-core::mesh_bridge ceiling_denial_json_is_structured_and_deterministic
        PASS [   0.011s] ( 9/30) kiana-desktop-core::mesh_bridge control_url_allows_wss_and_literal_ipv4_loopback_ws
        PASS [   0.011s] (10/30) kiana-desktop-core::mesh_bridge control_url_rejects_plaintext_remote_and_malformed_authorities
        PASS [   0.014s] (11/30) kiana-desktop-core::mesh_bridge dispatch_hard_denies_excess_permissions_and_capacity
        PASS [   0.012s] (12/30) kiana-desktop-core::mesh_bridge dispatch_requires_each_workspace_under_an_allowed_root
        PASS [   0.009s] (13/30) kiana-desktop-core::mesh_bridge dispatch_resolves_symlinks_before_admitting_a_workspace
        PASS [   0.011s] (14/30) kiana-desktop-core::mesh_bridge ephemeral_session_keeps_all_three_sinks_in_memory_until_exit
        PASS [   0.012s] (15/30) kiana-desktop-core::mesh_bridge mesh_timing_requires_positive_intervals_and_caps_reconnect_backoff
        PASS [   0.039s] (16/30) kiana-desktop-core::mesh_bridge persistent_session_uses_normal_backends_and_canonical_json
        PASS [   0.010s] (17/30) kiana-desktop-core::mesh_bridge step_up_allows_only_one_concurrent_consumer
        PASS [   0.009s] (18/30) kiana-desktop-core::mesh_bridge step_up_checks_monotonic_expiry_at_the_exact_deadline
        PASS [   0.009s] (19/30) kiana-desktop-core::mesh_bridge step_up_only_queues_write_requests_and_rejection_is_final
        PASS [   0.008s] (20/30) kiana-desktop-core::protocol_replay_and_state_test deep_links_allow_only_the_projection_route_and_query
        PASS [   0.022s] (21/30) kiana-desktop-core::protocol_replay_and_state_test desktop_preferences_migrate_and_persist_only_whitelisted_fields
        PASS [   0.011s] (22/30) kiana-desktop-core::protocol_replay_and_state_test diagnostics_strip_controls_and_redact_credentials
        PASS [   0.027s] (23/30) kiana-desktop-core::protocol_replay_and_state_test operation_whitelist_and_ui_error_mapping
        PASS [   0.025s] (24/30) kiana-desktop-core::protocol_replay_and_state_test projection_preserves_snapshot_on_gap_and_tracks_unknown_events
        PASS [   0.407s] (25/30) kiana-desktop-core::host_link_and_sidecar_test unix::stop_kills_the_process_group_after_grace
        PASS [   0.010s] (26/30) kiana-desktop-core::protocol_replay_and_state_test updates_verify_policy_digest_and_signature_before_staging
        PASS [   0.553s] (27/30) kiana-desktop-core::host_link_and_sidecar_test unix::retries_then_fails_and_stderr_is_redacted
        PASS [   0.073s] (28/30) kiana-desktop-core::protocol_replay_and_state_test verified_update_replaces_and_rolls_back
        PASS [   0.230s] (29/30) kiana-desktop-core::protocol_replay_and_state_test replay_every_fixture
        PASS [   0.902s] (30/30) kiana-desktop-core::host_link_and_sidecar_test unix::handshake_errors_fail_closed
────────────
     Summary [   0.912s] 30 tests run: 30 passed, 0 skipped
```

### 7. crate 工作树状态

```bash
git status --short -- crates/kiana-desktop-core/
```

退出码 `0`。

```text
 M crates/kiana-desktop-core/src/host_link.rs
 M crates/kiana-desktop-core/src/lib.rs
 M crates/kiana-desktop-core/src/redact.rs
 M crates/kiana-desktop-core/src/sidecar.rs
?? crates/kiana-desktop-core/src/mesh_bridge.rs
?? crates/kiana-desktop-core/tests/mesh_bridge.rs
```
