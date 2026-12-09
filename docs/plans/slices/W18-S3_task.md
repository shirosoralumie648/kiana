# Slice `W18-S3`: `kiana-rpc-print` P0 HTTP `/rpc` 取消竞态/v3 事件黑洞/Daemon 安全加固 + 标准 ACP v1/v2 适配器

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-rpc-print/**` 与结果报告 `docs/plans/slices/W18-S3_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件（注意：`agent-client-protocol = "=5.6.1"` 与 `agent-client-protocol-schema = "=1.22.0"` 已预置在 `crates/kiana-rpc-print/Cargo.toml` 中，直接使用即可！）；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string` 等（统一用 `kiana-json`）。
- **前置依赖**：`kiana-session`（`W18-S1`）、`kiana-headless-protocol`（`W14-S10`）、`kiana-sdk`（`W15-S3`）均已完成；可阅读 `reports/crate-gap-audit/kiana-rpc-print.md`、`reports/crate-gap-audit/01-frontier-papers-and-new-repos.md`（§1–2 ACP 章节）与 `reference_project/acp-rust-sdk/`。

## 2. 核心整改清单（P0 全清 + 高 ROI P1 + 标准 ACP 适配器）
1. **`RPC-PRINT-001` [P0 Correctness] 修复 HTTP `/rpc` `session.prompt` 取消令牌竞态 & 并发控制面派发**：
   - 彻底解耦 HTTP 请求取消令牌（仅保护请求解析/鉴权/入队）与后台 Turn 执行生命周期取消令牌（由会话自身 turn lifecycle token 控制，仅 `session.interrupt` 或关停时触发）！
   - 修复 `v3_control/live_adapter.rs` 中 `session.prompt` 的 `let _ = session.prompt(...).await` 静默吞错：捕获错误并向 `Fanout` 发布结构化 `run.failed` 事件；返回真实单调 `accepted_seq`/`interrupt_seq`（不再硬编码 `0`）。
   - 修复 `daemon.rs` 的 `with_live_control` 串行阻塞派发与 `gateway: None` 下的 `.now_or_never()` 反模式，改为有界并发 `spawn_local` + 信号量派发。
   - 暴露清晰的 `DaemonControlOptions` / `bind_daemon_with_control` API 供 `W18-S4`（`kiana-coding-agent --serve`）直接接线；当未启用控制面时，不暴露 `/pair` 且不打印无效配对码！
2. **`RPC-PRINT-002` [P0 Functionality] 打通 WP21 v3 事件流桥接并杜绝 Legacy 帧污染 stdout**：
   - 修复 `rpc_mode/server/extensions.rs` 在 v3 模式下直接 `return` 丢弃全部 `AgentSessionEvent` 的黑洞：建立 `AgentSessionEvent` → WP21 v3 `Fanout` 专用事件桥接器，将 `MessageStart/MessageUpdate`（增量 delta）、`ToolExecution*`、`PermissionRequested`、`TurnEnd`、`AgentEnd` 统一投影为单调递增 `seq` 的 v3 事件推送！
   - 当连接协商为 v3（`schema >= SCHEMA_VERSION`）时，严格禁止 `extension_error`/`extension_ui_request` 等 legacy 帧直写 stdout，统一映射为 v3 `attention`/事件帧或重定向至诊断日志。
   - 补齐 `LiveAdapter` 对 `session.prompt` 附件传递、作用域审批与 `hello.features` 诚实能力位声明。
   - 同时为 `kiana-host` (`W19-S2`) 提供无副作用宿主入口（接收注入的流、`CancellationToken`、`register_signals: bool`），为消除双管道桥接做好接口准备；并在 `src/headless_stream.rs` 接入 `W14-S10` 新增的一等 `StreamInputMessage::ControlCancelRequest` 取消分支（替代旧 `Unknown { msg_type: "control_cancel_request" }` 匹配），恢复外部 stdio 取消转发！
3. **`RPC-PRINT-003` [P0 Security] HTTP Daemon 全面安全加固（认证/Host/CORS/抗 DoS/UDS）**：
   - 强制校验 HTTP `Host` 头（仅允许匹配绑定回环主机，防 DNS Rebinding），对 `GET /events` 与 `/events/latest` 同样实施 `Host` 校验。
   - 废弃长期 `?token=` 查询参数鉴权（或默认拒绝并改为短 TTL 30s 单次 `POST /events/ticket` 票据换取 SSE），支持可配置 Origin 白名单（默认包含 `tauri://localhost`、`https://tauri.localhost`）及标准 `OPTIONS` CORS 预检响应（不再返回 `405`）。
   - 为 `serve()` 增加最大并发连接数 `Semaphore`、HTTP/1 header 与 body 读超时、按客户端/源限流及定期清理过期 `state.clients`；若配置非回环监听且无认证/TLS 则 fail-closed 拒绝启动。
   - Unix 下新增 `0o600` 权限校验的 Unix Domain Socket（UDS）监听/传输选项，从根本上消除本地 TCP 攻击面。
4. **`RPC-PRINT-004` [P1 Performance] 消除 `EventFeed` 50ms 忙轮询**：
   - 用 `tokio::sync::Notify` / `broadcast` 信号替代 `EventFeed` 50ms 固定周期轮询，空闲时零轮询唤醒。
5. **2026 前沿项目落地 — 标准 ACP (Agent Client Protocol) 适配器（基于预置 `agent-client-protocol` + `agent-client-protocol-schema`）**：
   - 新增独立模块 `crates/kiana-rpc-print/src/acp/mod.rs`（及必要子文件，每文件 ≤ 450 生产行）：
     - 参考 `reference_project/acp-rust-sdk/`，将 Kiana 的 `AgentSession` / 事件流适配到标准 `agent-client-protocol` trait 与 JSON-RPC stdio 传输（覆盖 `initialize`、`new_session`、`prompt`、`cancel`、`session_notification` 文本/工具状态流式通知及权限请求桥接）；
     - 暴露 `pub async fn run_acp_stdio(...)` 公共入口供 `kiana-coding-agent`（`W18-S4`）与 `kiana-host`（`W19-S2`）直接启用，并配套完整内存双工端到端协议测试！

## 3. 测试与验收（全部必须通过）
- 补充全面单测、安全红队测试与协议 E2E 测试：
  1. `RPC-PRINT-001`：HTTP `/rpc` `session.prompt` 请求返回后后台 Turn 继续执行不被 DropGuard 取消；失败时发布 `run.failed`；未启控制面不暴露 `/pair`；
  2. `RPC-PRINT-002`：v3 模式下完整收到 `AgentSessionEvent` 投影事件且 stdout 零 legacy 帧污染；
  3. `RPC-PRINT-003`：恶意 `Host: evil.com` 返回 403/400、`OPTIONS` 预检返回 204/200 允许 Tauri Origin、非回环无认证拒绝启动、`POST /events/ticket` 一次性票据生效且二次复用拒绝、UDS `0o600` 绑定（Linux 实机验证）；
  4. `ACP`：使用 `agent-client-protocol` 标准帧走完 `initialize` → `new_session` → `prompt`（含流式 chunk + 工具调用通知）→ `cancel` 全链路往返测试；
  5. 既有 `mesh_live_e2e` 与 `rpc_ui_parity` 全部保持 100% PASS。
- 架构与代码规范：遵守 `.config/arch-ratchet.json`；零 Clippy 告警。
- 必须执行并记录退出码：
  ```bash
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-rpc-print -- --check
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-rpc-print --all-targets -- -D warnings
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-rpc-print --test-threads 4
  python3 scripts/check_architecture.py --check-ratchet --check-serde
  ```
- 将完整中文结果报告写入 `docs/plans/slices/W18-S3_result.md`。
