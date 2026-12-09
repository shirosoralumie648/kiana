# Slice W12-S1: `kiana-rpc-print` — 打通真实出站 WSS Mesh 帧收发主循环（`mesh_client/live_loop.rs`）+ 真实本地 WebSocket 端到端测试 + Clippy 清零

## 背景与范围
- 负责 crate：`crates/kiana-rpc-print`（**严禁修改任何其他 crate 或 `Cargo.toml`/`Cargo.lock`**；`tokio-tungstenite`、`futures`、`tokio`、`kiana-json` 均已在 `Cargo.toml` 中，零新增外部依赖！）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **严禁**使用 `serde_json::to_string` / `to_string_pretty` / `to_vec` / `to_writer`；所有线上帧序列化必须走 `encode_mesh_frame`（`kiana_json`）。

## 必须完成的 2 项具体任务

### 任务 1：实现真实出站 WSS Mesh 帧收发主循环 `crates/kiana-rpc-print/src/mesh_client/live_loop.rs`（≤ 450 行，单函数 ≤ 90 行）
- 在 `crates/kiana-rpc-print/src/mesh_client.rs` 挂载 `mod live_loop;` 并公开导出核心类型与运行入口：
  - `MeshTaskExecutionOutput`（`status: MeshTaskStatus`、`output: serde_json::Value`、`error_message: Option<String>`）；
  - `#[async_trait] pub trait MeshTaskExecutor: Send + Sync`：接收已通过 `MeshLocalCeiling` 与（若需要）Step-Up 校验的 `MeshControlRequest`，执行并返回 `MeshTaskExecutionOutput`（天然可接入本机 WP21 v3 / RPC 宿主或受限沙箱执行器！）；
  - `#[async_trait] pub trait MeshStepUpApprover: Send + Sync`：当入站任务触发 `MeshBridgeAction::StepUp(challenge)` 时，向本机可信审批通道请求决定（默认 fail-closed 拒绝，绝不接受中继自批！）；
  - `MeshLiveSessionConfig`（`endpoint: MeshRelayEndpoint`、`device_id: String`、`bearer_token: String`（自定义 `Debug` 强制 `<redacted>`！）、`ceiling: MeshLocalCeiling`、`ephemeral_guest: bool`、`reconnect: MeshReconnectPolicy`、`max_reconnect_attempts: Option<u32>`）；
  - `run_mesh_live_session(config, executor, approver, cancel: CancellationToken) -> Result<MeshSessionSummary, MeshClientError>`：
    1. 调 `endpoint.connect(&bearer_token)` 建立真实 `tokio-tungstenite` 出站 WebSocket 连接（`wss://` 或显式本地回环 `ws://127.0.0.1`）；
    2. 进入 `tokio::select!` 事件循环：等待入站 `DeviceHello` 完成 `Authenticated` 握手；按 `heartbeat_interval()` 周期发 `Heartbeat` 帧；检测 `heartbeat_timed_out` 触发断线重连（按 `MeshReconnectPolicy` 指数退避）；
    3. 收到 `TaskDispatch` → 经 `MeshRelayBridge::handle_inbound` 执行本地策略天花板校验：
       - 越权/越界/缺 E2EE → 立即回发脱敏 `TaskResult { status: Rejected/Failed, ... }`，绝不调用 `executor`；
       - 需 Step-Up → 调用 `approver`，通过 `bridge.decide_step_up` 消费一次性 nonce 并二次路径校验后才调用 `executor`；
       - 直接放行 → 调用 `executor` 并将结果编码为 `TaskResult` 帧写回 WebSocket；
    4. 收到 `TaskCancel` → 取消对应任务回发取消状态；收到 `cancel.cancelled()` → `begin_draining()` 优雅发 Close 帧退出并清零待审状态！
- 新增端到端测试 `crates/kiana-rpc-print/tests/mesh_live_e2e.rs`：
  - 启动真实本地 `tokio::net::TcpListener` + `tokio_tungstenite::accept_async` 模拟 Worker `DeviceMeshHub`，验证：
    1. 出站认证握手（校验 `Authorization: Bearer ...` 头）→ 收到 `DeviceHello` → 心跳往返；
    2. 合规只读任务穿过 `MeshLocalCeiling` 调度 `MeshTaskExecutor` 并收到真 `TaskResult` 帧；
    3. 越界路径/未授权写任务被本机天花板拦截回发错误且 `executor` 调用次数 = 0；
    4. 写任务触发 `StepUp`：审批拒绝则拦截，审批批准（一次性 nonce）则执行；
    5. 优雅取消（`CancellationToken`）正常关闭连接。
  （注：沙箱内若 `TcpListener::bind` 报 `EPERM`，请在报告中如实说明并补充纯内存双向 `tokio::io::duplex` WebSocket 流测试使沙箱内也能 100% 跑通真实 `WebSocketStream` 帧收发，宿主机 Gate 12 会复跑真 TCP 测试！）

### 任务 2：检查并清零 `kiana-rpc-print --lib` 全部 Clippy `-D warnings` 告警
- 运行 `cargo clippy -p kiana-rpc-print --lib --test mesh_client --test mesh_live_e2e --no-deps -- -D warnings` 确保 **退出码 0（零警告）**！

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-rpc-print -- --check
cargo check -p kiana-rpc-print --all-targets
cargo clippy -p kiana-rpc-print --lib --test mesh_client --test mesh_live_e2e --no-deps -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-rpc-print --no-deps
cargo nextest run -p kiana-rpc-print --test mesh_client --test mesh_live_e2e --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W12-S1_result.md`。
