# Slice W7-S5: `kiana-rpc-print` — `src/rpc_mode.rs` 纯结构拆分 + `src/mesh_client.rs`（CLOUD-W6 免 SSH 出站 WSS 远控适配层）

## 背景与范围
- 负责 crate：`crates/kiana-rpc-print`（**严禁修改任何其他 crate 或 `Cargo.toml`/`Cargo.lock`**；`crates/kiana-rpc-print/Cargo.toml` 已有 `tokio-tungstenite`、`kiana-json`、`kiana-headless-protocol`、`uuid`、`futures`、`serde`、`thiserror`，零新增依赖）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。工作区中 `crates/kiana-rpc-print` 有若干既有未提交修改（`daemon.rs`、`lib.rs`、`v3_control/*` 等），**严禁破坏或回退**。
- **严禁**使用 `serde_json::to_string` / `to_string_pretty` / `to_vec` / `to_writer`；所有协议 JSON 序列化必须走 `kiana_json`。

## 必须完成的 2 项具体任务

### 任务 1：纯结构拆分 `crates/kiana-rpc-print/src/rpc_mode.rs`（3,912 行 → 子模块目录）
- 将 `crates/kiana-rpc-print/src/rpc_mode.rs` 转为目录模块 `crates/kiana-rpc-print/src/rpc_mode/`（删除旧单文件 `src/rpc_mode.rs`，创建 `src/rpc_mode/mod.rs` 及按职责拆分的清晰子模块；内联 `#[cfg(test)] mod tests` 移至 `src/rpc_mode/tests.rs`）。
- 严格遵守架构红线：
  - 所有新建生产子模块（含 `mod.rs`）均 ≤ **600 行**（不含纯测试文件 `tests.rs`），每个生产函数 ≤ **120 行**；
  - 100% 保持 `kiana_rpc_print::rpc_mode::*` 公开与 `pub(crate)` API、stdin/stdout 字节级 wire 契约、信号退出码与测试行为不变；
  - 零 `rustfmt` 差异，零 `rustdoc` 断链警告。

### 任务 2：新增 `crates/kiana-rpc-print/src/mesh_client.rs`（CLOUD-W6 免 SSH 出站 WSS 远控中继适配层）
- 与 `crates/kiana-sdk/src/mesh.rs` 和 `cloud/kiana-worker/src/mesh-hub.ts` 对齐（不新增 `kiana-sdk` 依赖，在 `kiana-rpc-print` 内自包含实现免 SSH 出站 WSS 远控控制面客户端）：
  - 在 `crates/kiana-rpc-print/src/lib.rs` 按字母序添加 `pub mod mesh_client;`。
  - 新文件 `crates/kiana-rpc-print/src/mesh_client.rs`（严格 ≤ **450 行**，单函数 ≤ **90 行**，0 `serde_json::to_string`，单元测试放 `crates/kiana-rpc-print/tests/mesh_client.rs`）：
    - `MeshRelayEndpoint`：解析并校验中继 URL，强制 `wss://`（仅显式允许 `ws://127.0.0.1` / `ws://localhost` / `ws://[::1]` 用于本地测试），拒绝非回环明文 `ws://` 与内嵌 userinfo。
    - `MeshLocalCeiling`（fail-closed 默认只读/无执行权限）：配置 `allow_read`, `allow_write`, `allow_execute`, `allow_network`, `allowed_workspace_roots: Vec<PathBuf>`, `require_step_up_for_writes: bool`, `require_e2ee: bool`；提供 `validate_task_request(&MeshTaskDispatch)`：校验请求权限不超过本机天花板、目标路径规范化后位于允许的根目录内（拒绝 `..` 遍历）、如开启 `require_e2ee` 则拒绝未加密明文负载、如触发高危操作返回需要 Step-up Approval 的判定。
    - `MeshWireFrame`（enum：`DeviceHello`, `Heartbeat`, `TaskDispatch`, `TaskResult`, `StepUpChallenge`, `StepUpDecision`, `E2eeCiphertext`, `ControlError`），提供 `encode_mesh_frame(&MeshWireFrame) -> Result<String, MeshClientError>`（使用 `kiana_json::js_object::stringify` 序列化）与 `decode_mesh_frame(&str) -> Result<MeshWireFrame, MeshClientError>`。
    - `MeshReconnectPolicy`：指数退避（含上限与确定性 jitter 参数）+ 心跳超时判定。
    - `MeshRelayBridge`：状态机（`Disconnected` / `Connecting` / `Authenticated` / `Draining`），处理入站控制帧、执行 `MeshLocalCeiling` 裁剪/拦截、跟踪 pending step-up challenge（一次性 nonce 防重放）、将批准后的指令转换为标准 WP21 v3 / RPC 控制面请求，并支持 `ephemeral_guest: bool` 零落盘约束标记（guest 模式下拒绝写入任何持久化设备凭据）。
  - 新增集成测试 `crates/kiana-rpc-print/tests/mesh_client.rs`（覆盖 `wss://` 校验与明文 `ws://` 拒绝、fail-closed 本地策略天花板裁剪与路径穿越拦截、`require_e2ee` 强制校验、step-up 一次性 nonce 防重放、`kiana_json` 帧编解码往返、指数退避上限、ephemeral guest 拒绝持久化凭据）。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-rpc-print -- --check
cargo check -p kiana-rpc-print --all-targets
cargo clippy -p kiana-rpc-print --lib --test mesh_client -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-rpc-print --no-deps
cargo nextest run -p kiana-rpc-print --test mesh_client --test rpc_ui_parity --test protocol_v3_leases_and_cas --lib --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```
（注意：沙箱内禁止部分本机 socket 绑定，如 `daemon` 或部分 v3 HTTP/WS 测试在沙箱内报 `EPERM` 请如实记录，Gate 7B 会在宿主机全量复跑；`--lib` 与 `--test mesh_client` 必须 100% 通过。）

完成后将详细的中文结果报告写入 `docs/plans/slices/W7-S5_result.md`。
