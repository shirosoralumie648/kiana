# Slice `W18-S1`: `kiana-session` P0 桥接/跨平台锁修复 + 子代理压缩重试 + L3 独立 Critic + ClaimRecord 冲突聚合 + OAP 工具回执

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-session/**` 与结果报告 `docs/plans/slices/W18-S1_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件（注意：`ed25519-dalek = "=3.0.0"` 已预置在 `crates/kiana-session/Cargo.toml` 中，直接使用即可！）；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string` 等（统一用 `kiana-json`）。
- **前置依赖**：Waves 14–17 全部上游（`kiana-tools`、`kiana-extensions`、`kiana-builtin-extensions`、`kiana-resources`、`kiana-compaction`、`kiana-permissions`、`kiana-config`、`kiana-hooks`、`kiana-theme`、`kiana-export`、`kiana-memory`）均已完成；可阅读 `reports/crate-gap-audit/kiana-session.md` 与 `reports/crate-gap-audit/01-frontier-papers-and-new-repos.md`（`2610.34577` Verification Harnesses L3 Critic、`2611.22245` Multi-Agent Memory Inconsistency `ClaimRecord`、`2603.20953` OAP Signed `ToolReceipt`）。

## 2. 核心整改清单（P0 全清 + 高 ROI P1 + 3 项 2026 顶会论文落地）
1. **`KS-01` [P0 Correctness] 消除 `BRIDGE_LOCAL` 静默清空上下文与 `park_timeout` 死锁风险**：
   - 修复 `crates/kiana-session/src/agent_session/agent_events.rs` 中两处 `transform_context` 钩子的 `.unwrap_or_default()`：严禁在 `dispatch_local` 异常/取消时返回空 `Vec` 静默清空上下文！必须 fail-closed 返回错误或安全保留原消息上下文（并区分驱动宕机/task panic 与正常 `None`，返回结构化 `Result<T, BridgeError>`）。
   - 修复 `crates/kiana-session/src/agent_session/session_thread.rs`：引入显式绑定会话线程的 `mpsc::UnboundedSender<LocalTask>` 桥接通道替代脆弱的纯 `thread_local!` 盲投递；消除 `run_local_blocking` 中无限 `std::thread::park_timeout(100ms)` 死锁循环（改为有界超时 + 取消感知 + 明确错误返回）。
2. **`KS-02` [P0 Platform Compat] 跨平台真实目录锁与 `process_is_alive` + `process_start_token`**：
   - 替换 `crates/kiana-session/src/durable_store.rs`、`subagent/isolation.rs`、`background/mod.rs` 中 `#[cfg(not(unix))]` 恒返回 `false` 导致 Windows 活工作区被误删、并发写锁失效的缺陷：
     - 文件锁统一升级为 Rust 1.97 原生 `std::fs::File::try_lock()`（零外部依赖、Unix/Windows 均由内核自动释放崩溃进程锁）；
     - 跨平台 `process_is_alive`：Unix 用 `kill(pid, 0)` + 校验进程启动令牌，非 Unix/Windows 下采用保守判活或复用 `kiana-core` / Win32 探测（绝不在无法确认死亡时无脑返回 `false` 误删活工作区！）；
     - 为 `WorkspaceOwnership` / `owner.json` / 后台任务元数据增加向后兼容的 `#[serde(default)] pub process_start_token: Option<String>`，防范 PID 复用误判。
3. **`KS-04` & `KS-05` [P1 Functionality] 子代理压缩/重试/技能正文注入/终态续聊**：
   - 为 `subagent/runner.rs` 接入上下文溢出预检/压缩与有界退避重试（支持 `CancellationToken`），退出时清理该子代理关联的后台任务，补齐后台派生的 `record_spawn_in_parent`；并在子代理工具执行链路通过 `kiana_tools::with_read_scope` 传入子代理独立会话身份（避免与父会话共享 `ReadStateRegistry`，联动 `TOOLS-001`）且透传 `tools.read` 配置。
   - 解除 `tool_bridge.rs` 中启用会话预算时直接返回 `worker_budget_unavailable` 的硬阻断（支持共享父预算账本扣减），并在 `SubagentRuntime::prepare` 注入 `definition.skills` 技能正文而非仅列出名字。
   - 允许 `task_resume` / `task_send` 对可恢复终态 Work 追加 continuation run，并在 `task` 返回结构中输出 `isolation`（`path`/`backend`/`retained`）。
4. **2026 前沿论文 1 — Verification Harnesses (`2610.34577`) L3 独立只读沙箱 Critic**：
   - 新增独立模块 `crates/kiana-session/src/verification/critic.rs`（≤ 360 生产行）：
     - 实现 L3 独立 Critic 编排原语：`CriticInput { task_summary, git_diff, touched_files, test_output_summary }`（仅传递 Task + Diff，严格隔离主 Agent 推理轨迹避免锚定偏见）；
     - 支持 `1..=4` 路并行只读 Critic 评审（工具集硬编码限定为只读视图，绝不赋予写/改文件权限），产出结构化 `CriticVerdict { verdict: Approve | Revise, findings: Vec<CriticFinding>, confidence }` 与多 Critic 多数/严苛聚合器，约束最多触发 `max_revisions = 1` 轮定向修订。
5. **2026 前沿论文 2 — Multi-Agent Memory Inconsistency (`2611.22245`) `ClaimRecord` 结构化交接与冲突聚合器**：
   - 新增独立模块 `crates/kiana-session/src/subagent/claims.rs`（≤ 300 生产行）：
     - 定义 `ClaimRecord { worker_id, scope_path, symbol, assertion, evidence_hash, timestamp_ms, confidence }` 与 `OverlapPolicy::{Optional, Required}`（默认 `Optional`：保留并行工作独立性同时精确捕获冲突）；
     - 实现跨 Worker `ClaimConflictAggregator`：检测不同 Worker 对同一 `(scope_path, symbol)` 的矛盾断言或过时基线，生成结构化 `ConflictReport` 供父会话/Orchestrator 决策仲裁。
6. **2026 前沿论文 3 — OAP (`2603.20953`) Ed25519 签名 `ToolReceipt`**：
   - 新增独立模块 `crates/kiana-session/src/receipt.rs`（≤ 240 生产行），使用预置的 `ed25519-dalek = "=3.0.0"`：
     - 定义 `ToolReceipt { receipt_id, session_id, tool_name, args_sha256, output_sha256, decision_digest, timestamp_ms, signer_key_id, signature_hex }`；
     - 通过 `kiana-json` 规范序列化签名前荷载，支持 `sign_tool_receipt` 与 `verify_tool_receipt`（篡改任意字段必验签失败），为企业审计链路提供不可否认的工具执行凭证。

## 3. 测试与验收（全部必须通过）
- 补充全面单测与安全测试：
  1. `KS-01`：`transform_context` 桥接失败时绝不静默返回空上下文；`run_local_blocking` 超时/取消不死锁；
  2. `KS-02`：并发 `try_lock_directory` 互斥且释放后可重新加锁；`process_start_token` 不匹配或存活状态下不误删工作区；
  3. `KS-04/05`：子代理溢出重试、预算共享、技能正文注入、终态续聊及 `isolation` 回报；
  4. `L3 Critic`：1..4 路并行只读 Critic 聚合、只读约束校验、最多 1 轮修订收敛测试；
  5. `ClaimRecord`：`Optional` 重叠下冲突检测与非冲突合并测试；
  6. `ToolReceipt`：Ed25519 签名生成、合法验签通过、篡改参数/输出/时间戳验签失败测试。
- 架构与代码规范：严格遵守 `.config/arch-ratchet.json`（优先新增独立紧凑子模块，勿膨胀既有大文件）；零 Clippy 告警。
- 必须执行并记录退出码：
  ```bash
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-session -- --check
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-session --all-targets -- -D warnings
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-session --test-threads 4
  python3 scripts/check_architecture.py --check-ratchet --check-serde
  ```
- 将完整中文结果报告写入 `docs/plans/slices/W18-S1_result.md`。
