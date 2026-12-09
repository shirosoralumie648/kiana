# W12-S1 结果报告

## 实现

- 在 [`mesh_client.rs`](../../../crates/kiana-rpc-print/src/mesh_client.rs) 公开会话入口、配置、会话统计、执行器和可信 Step-Up 审批接口。配置的 `Debug` 将 Bearer token 固定显示为 `<redacted>`。
- [`live_loop.rs`](../../../crates/kiana-rpc-print/src/mesh_client/live_loop.rs) 通过 `MeshRelayEndpoint::connect` 发起带 Bearer 认证的出站连接，验证入站 `DeviceHello` 的设备 ID 和有效期，按协商周期发心跳。握手超时、心跳超时或连接断开时，清理活动任务并按配置退避重连。重试上限按初次连接之后的累计尝试次数计算。
- 入站任务交给 `MeshRelayBridge` 做本地权限和路径校验。权限不足、路径越界或 E2EE 校验未通过时，返回脱敏失败结果，执行器调用次数为零。当前会话入口对需要可信本机解密器的密文返回脱敏失败，并释放暂存记录。Step-Up 默认拒绝，忽略中继提供的审批决定。可信本机审批通过后，桥接层消费一次性 nonce 并重新校验路径，随后才允许执行。
- 审批和执行期间仍可处理心跳和取消帧。`TaskCancel` 释放对应的活动审批或执行，并回发 `cancelled`。会话取消后，释放活动工作，清空待审批和暂存密文，发送正常 WebSocket Close 帧并有界等待对端响应。
- 所有 Mesh 业务帧通过 `encode_mesh_frame` 编码。终态沿用 Worker 的 `task_terminal`，按需携带 `output` 和 `errorMessage`。有内容的执行结果同时先发 `stream_chunk`，供当前 Worker 保存。当前 Worker 记录 `completed` 和 `failed`，并在发出 `task_cancel` 前移除对应任务。
- 主循环文件共 439 行，最长函数 71 行，由仓库架构脚本的 Rust 行数扫描器测得。代码改动位于 `kiana-rpc-print`，依赖沿用已有清单，Git 仅用于只读核对。

两个新异步 trait 沿用了本 crate 对 `async-trait` 展开产生的 `double_must_use` 诊断的局部处理。严格 Clippy 最终退出码为 0，输出无告警。

## 测试覆盖

[`mesh_live_e2e.rs`](../../../crates/kiana-rpc-print/tests/mesh_live_e2e.rs) 对 TCP 和 `tokio::io::duplex` 复用同一组用例，通过 WebSocket 服务端握手回调检查 `Authorization`。覆盖 `DeviceHello`、心跳往返、只读结果与 Worker 可见输出、越界和未授权写入拦截、缺少 E2EE、缺少审批器时拒绝、伪造的中继审批、本机审批拒绝与批准、执行中取消及正常关闭。另有内存心跳超时用例，以及回环 TCP 超时后重连并重新认证的用例。

## 验收命令与实际输出

统一环境变量如下。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

### `cargo fmt -p kiana-rpc-print -- --check`

退出码 `0`。标准输出和标准错误均为空。

### `cargo check -p kiana-rpc-print --all-targets`

退出码 `0`。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-rpc-print v0.1.0 (/home/ctyun/code/kiana/crates/kiana-rpc-print)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 41.75s
```

### `cargo clippy -p kiana-rpc-print --lib --test mesh_client --test mesh_live_e2e --no-deps -- -D warnings`

退出码 `0`。

```text
    Blocking waiting for file lock on build directory
    Checking kiana-rpc-print v0.1.0 (/home/ctyun/code/kiana/crates/kiana-rpc-print)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 24.75s
```

### `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-rpc-print --no-deps`

退出码 `0`。

```text
    Blocking waiting for file lock on build directory
 Documenting kiana-rpc-print v0.1.0 (/home/ctyun/code/kiana/crates/kiana-rpc-print)
    Finished `dev` profile [unoptimized + debuginfo] target(s) in 24.45s
   Generated /data/cargo-target/doc/kiana_rpc_print/index.html
```

### `cargo nextest run -p kiana-rpc-print --test mesh_client --test mesh_live_e2e --test-threads 4`

退出码 `0`。

```text
    Blocking waiting for file lock on build directory
   Compiling kiana-ai v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ai)
   Compiling kiana-tui v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tui)
   Compiling kiana-sandbox v0.1.0 (/home/ctyun/code/kiana/crates/kiana-sandbox)
   Compiling kiana-chord v0.1.0 (/home/ctyun/code/kiana/crates/kiana-chord)
   Compiling kiana-memory v0.1.0 (/home/ctyun/code/kiana/crates/kiana-memory)
   Compiling kiana-agent-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-agent-core)
   Compiling kiana-durable v0.1.0 (/home/ctyun/code/kiana/crates/kiana-durable)
   Compiling kiana-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-core)
   Compiling kiana-session-core v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session-core)
   Compiling kiana-permissions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-permissions)
   Compiling kiana-hooks v0.1.0 (/home/ctyun/code/kiana/crates/kiana-hooks)
   Compiling kiana-config v0.1.0 (/home/ctyun/code/kiana/crates/kiana-config)
   Compiling kiana-compaction v0.1.0 (/home/ctyun/code/kiana/crates/kiana-compaction)
   Compiling kiana-theme v0.1.0 (/home/ctyun/code/kiana/crates/kiana-theme)
   Compiling kiana-ext-api v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ext-api)
   Compiling kiana-ui-kit v0.1.0 (/home/ctyun/code/kiana/crates/kiana-ui-kit)
   Compiling kiana-tools v0.1.0 (/home/ctyun/code/kiana/crates/kiana-tools)
   Compiling kiana-export v0.1.0 (/home/ctyun/code/kiana/crates/kiana-export)
   Compiling kiana-extensions v0.1.0 (/home/ctyun/code/kiana/crates/kiana-extensions)
   Compiling kiana-resources v0.1.0 (/home/ctyun/code/kiana/crates/kiana-resources)
   Compiling kiana-session v0.1.0 (/home/ctyun/code/kiana/crates/kiana-session)
   Compiling kiana-rpc-print v0.1.0 (/home/ctyun/code/kiana/crates/kiana-rpc-print)
    Finished `test` profile [unoptimized] target(s) in 5m 18s
────────────
 Nextest run ID 9c6cccbc-4f0c-4b07-9d6d-f29cf3103fec with nextest profile: default
    Starting 17 tests across 2 binaries
        PASS [   0.009s] ( 1/17) kiana-rpc-print::mesh_client dispatch_requires_an_authenticated_connection_for_the_bound_device
        PASS [   0.010s] ( 2/17) kiana-rpc-print::mesh_client ceiling_defaults_to_read_only_and_blocks_outside_workspace_paths
        PASS [   0.010s] ( 3/17) kiana-rpc-print::mesh_client cancelled_encrypted_dispatch_cannot_reach_the_host_opener
        PASS [   0.011s] ( 4/17) kiana-rpc-print::mesh_client ceiling_rechecks_symlink_destinations_against_canonical_workspace
        PASS [   0.008s] ( 5/17) kiana-rpc-print::mesh_client reconnect_delays_are_capped_and_heartbeat_timeout_is_inclusive
        PASS [   0.009s] ( 6/17) kiana-rpc-print::mesh_client guest_blocks_credential_storage_before_the_write_callback
        PASS [   0.008s] ( 7/17) kiana-rpc-print::mesh_client relay_endpoint_requires_tls_except_for_exact_test_loopbacks
        PASS [   0.010s] ( 8/17) kiana-rpc-print::mesh_client network_permission_requires_an_explicit_grant_and_step_up
        PASS [   0.008s] ( 9/17) kiana-rpc-print::mesh_client step_up_challenge_expires_before_dispatch
        PASS [   0.008s] (10/17) kiana-rpc-print::mesh_client step_up_uses_trusted_one_time_approval_and_adapts_to_rpc_prompt
        PASS [   0.008s] (11/17) kiana-rpc-print::mesh_client worker_frames_round_trip_with_javascript_json_bytes
        PASS [   0.009s] (12/17) kiana-rpc-print::mesh_client required_e2ee_rejects_plaintext_and_checks_authenticated_payload
        PASS [   0.008s] (13/17) kiana-rpc-print::mesh_live_e2e tcp_relay_reconnects_after_missing_heartbeat_ack
        PASS [   0.009s] (14/17) kiana-rpc-print::mesh_client worker_guest_file_write_fixture_dispatches_only_after_local_step_up
        PASS [   0.010s] (15/17) kiana-rpc-print::mesh_live_e2e tcp_relay_runs_authenticated_mesh_flow
        PASS [   0.150s] (16/17) kiana-rpc-print::mesh_live_e2e duplex_relay_runs_authenticated_mesh_flow
        PASS [   0.312s] (17/17) kiana-rpc-print::mesh_live_e2e duplex_times_out_without_heartbeat_ack
────────────
     Summary [   0.342s] 17 tests run: 17 passed, 0 skipped
```

### `python3 scripts/check_architecture.py --check-ratchet --check-serde`

退出码 `0`。

```text
[PASS] ratchet (scanned_files=1826, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1826)
Architecture checks: PASS (2/2)
```

## 沙箱验收边界

Nextest 汇报 17 项通过。其中 13 项既有测试和 2 项内存 WebSocket 用例实际执行了断言。2 项 TCP 用例在绑定回环监听时遇到 `EPERM`，按任务规定提前返回，因此也被 Nextest 计为通过。内存用例通过双向流完成 HTTP Upgrade、检查认证头，再以真实 `WebSocketStream` 验证共用收发循环和心跳超时。生产端点的真实 TCP 认证和超时重连由宿主机 Gate 12 复跑。

使用同一次构建生成的 E2E 测试二进制，以 `--nocapture --test-threads 1 tcp_relay` 单独运行了两项 TCP 用例，退出码为 0。原始输出如下。

```text
running 2 tests
test tcp_relay_reconnects_after_missing_heartbeat_ack ... loopback TcpListener denied by this environment (Operation not permitted (os error 1)); duplex tests cover WebSocket frames
ok
test tcp_relay_runs_authenticated_mesh_flow ... loopback TcpListener denied by this environment (Operation not permitted (os error 1)); duplex tests cover WebSocket frames
ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 2 filtered out; finished in 0.00s
```
