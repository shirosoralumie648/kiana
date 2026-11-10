# Kiana v1 — Dependency & Work Package Plan

> 版本：2026-11-10。依据 `docs/specs/02_KIANA_IMPLEMENTATION_PLAN.md` 与 8 域只读审查 +
> 2 份独立反证。所有工作包以 `ARCHITECTURE-ADR.md` 的裁决为前提。

## 1. 依赖图（实施顺序）

```
G0 数据面与可靠性
  I-01 会话原子写 + 单写者租约 ──┬──> I-02 恢复顺序/重放/claim 指纹
  I-04 唯一请求路径 ─────────────┤
  I-05 daemon 事件契约 ──────────┤
  I-03 Stage 1 安全地板 ─────────┘
        │
        ▼
G1 委派与验证
  W-01 task 工具垂直切片 ───────> W-04 验证门禁/Reviewer
        │                              │
        ▼                              ▼
G2 Work 上下文
  W-02 Work 作用域请求 ─────────> W-06 /work,/context 与切换
        │
        ▼
G3 后台与恢复
  W-03 有界后台 Worker ─────────> W-05 Work/checkpoint 恢复
        │
        ▼
G4 产品 E2E
  真实入口创建 Work / 委派 / A→B→A / 验证 / 重启恢复 / 回归
```

硬依赖：

- I-02 依赖 I-01 的 lease/identity 原语（恢复修复必须在持锁后写）。
- W-01 依赖 I-02（claim 先于 spawn）与 I-04（请求策略一致）。
- W-02/W-06 依赖 W-01（必须有真实 Work 才能切换）。
- W-03 依赖 W-01（后台 Work 需要产品入口）与 W-05（resumer 需要 Work 账本）。
- W-04 依赖 W-01（staged Work 的产品入口）与 I-04（reviewer 请求走同一路径）。
- G4 依赖 G1–G3 全部。

## 2. 工作包

### I-01 会话原子写与单写者租约（G0，P0）

| 项 | 内容 |
|---|---|
| 文件所有权 | `crates/kiana-core/src/file_lock.rs`（新）、`crates/kiana-session-core/src/session_writer_lease.rs`（新）、`session_manager.rs`、`Cargo.toml`（无新依赖，复用 libc） |
| 变更 | 临时文件+fsync+rename+目录 fsync；sidecar flock；内存变更前取锁；dev/ino/len 校验；去掉 append `create(true)`；读取不再补换行；手写 `Clone` |
| 测试 | `kiana-session-core/tests/session_atomic_write.rs`、`session_writer_lease.rs`；扩展 `session_manager_file_operations.rs`、`session_manager_migration.rs` |
| 退出标准 | rewrite 成功字节不变；失败旧文件不变；第二个 writer Busy 且文件零变化；删除后的文件不被复活；迁移/分支测试全绿 |
| 风险 | 与 fork/branch 的 lease 切换；同进程双 manager 测试语义；Windows fallback |

### I-02 恢复顺序、重放标记、claim 指纹（G0，P0）

| 项 | 内容 |
|---|---|
| 文件所有权 | `agent_session.rs`（Core::new/replay）、`sdk.rs`（元数据顺序）、`execution.rs`、`continuity.rs`、`kiana-core/src/process.rs`（新）、`cron/store.rs`（改为复用） |
| 变更 | claim 先于修复；metadata 后移；intent/dispatched 两阶段；`ExecutionClaim.start_time`；pid=None 可回收；子代理 resume 修复（W-05 前置） |
| 测试 | `kiana-session/tests/recovery_ordering.rs`；扩展 `continuity_wiring.rs`、`execution.rs` 单测 |
| 退出标准 | Busy 会话零恢复写；重放失败后可重试；pid 复用不误判；旧 claim JSON 可解码 |
| 风险 | 既有恢复测试依赖旧顺序；sdk 元数据顺序变化；Windows 无 `/proc` |

### I-04 唯一请求路径（G0，P0）

| 项 | 内容 |
|---|---|
| 文件所有权 | `agent_session.rs`（prepare_run/prepare_request/stream wrappers/Core::projection 不变）、`sdk.rs`（stream_fn 包装）、`memory` 注入点 |
| 变更 | typed per-run memory overlay；两分支注入；统一 policy 包装；transform/listener 失败回退；请求级捕获测试 |
| 测试 | `request_context_overlay.rs`、`memory_wiring_integration.rs`、`context_report_wiring.rs`；扩展 `sdk` 测试 |
| 退出标准 | 捕获的 provider request 含 memory；无 memory 时字节不变；SDK/CLI 两条路径 policy 一致；transform 失败不清空 |
| 风险 | cache breakpoint 位置；hook context 顺序；SDK stream_fn `Arc::ptr_eq` |

### I-05 daemon 事件契约（G0，P1）

| 项 | 内容 |
|---|---|
| 文件所有权 | `kiana-coding-agent/src/app.rs`、`kiana-rpc-print/src/daemon.rs`、`event_feed.rs`、`json_event.rs` |
| 变更 | `value["type"]` 或 typed kind；精确 channel；kiana-json 编码；EventFeed 持久化/seq 恢复；dispose 两条退出路径 |
| 测试 | `daemon.rs` 单测 + loopback 集成；`cli_smoke` 增加 `--serve`；json 字节 parity |
| 退出标准 | 事件 type 不再是 `"type"`；streaming 事件 Volatile；重启 seq 连续；SIGINT 走 dispose |
| 风险 | 客户端兼容；fsync 阻塞事件循环；无 HTTP 提交入口 |

### I-03 Stage 1 安全地板（G0，P0）

| 项 | 内容 |
|---|---|
| 文件所有权 | `kiana-permissions`、`kiana-sandbox`、`kiana-tools`（read/bash/apply_patch）、`kiana-resources`（context trust）、`kiana-mcp` |
| 变更 | 凭据路径 denylist；敏感环境变量剥离；apply_patch 分类；MCP hint 只收紧；拒绝审计 |
| 测试 | `execution_policy_gate.rs`、`shell_analysis.rs`、`read_boundary.rs`、`env_scrub.rs`、`apply_patch_classification.rs` |
| 退出标准 | 默认配置下读不到 SSH/AWS 凭据；bash 看不到敏感 env；apply_patch 受写策略约束；MCP hint 不提升权限 |
| 风险 | 行为兼容；TS parity；Windows 路径 |

### W-01 task 工具垂直切片（G1，P0）

| 项 | 内容 |
|---|---|
| 文件所有权 | `subagent/task_tool.rs`（新）、`subagent/mod.rs`、`agent_session.rs`、`subagent/work.rs`、`subagent/runtime.rs`、`subagent/transcript.rs`、`sdk_exports.rs` |
| 变更 | `task` 定义默认关闭；LocalSet 桥；parent_turn_id；spawn 条目；profile hash；drift 拒绝；递归排除；SDK 导出 |
| 测试 | `task_tool.rs`、`subagent_work_durable.rs`、`subagent_stages.rs`、`sdk_surface.rs` |
| 退出标准 | faux provider 下模型可调用 task；Work 账本有 hash/parent；父会话有 spawn 条目；子代理无 task |
| 风险 | tool 默认集合测试；Send 桥；durable 注入；schema ADR |

### W-04 验证门禁（G1，P0）

| 项 | 内容 |
|---|---|
| 文件所有权 | `subagent/work.rs`、`acceptance.rs`、`subagent/stages.rs`、`agent_session.rs`、`agent_definition/mod.rs` |
| 变更 | RequirePassed 收紧 + AllowUnverified；review severity 门禁；只读 reviewer；workdir 记录；verify_work（证据足够时） |
| 测试 | `verification_gate.rs`、`verify_work.rs`、扩展 `acceptance.rs`/`subagent_stages.rs` |
| 退出标准 | Unverified 在 RequirePassed 下失败；error finding 失败；reviewer 只读；旧 Work JSON 可解码 |
| 风险 | 破坏性行为变化；review JSON 可注入；无产品入口时仅 SDK |

### W-02 Work 作用域上下文 / W-06 切换（G2）

| 项 | 内容 |
|---|---|
| 文件所有权 | `agent_session.rs`（prepare_request/active work）、`session_manager.rs` 只读辅助、`panel_commands.rs`、`interactive_mode/commands/panels.rs`、`rpc_mode.rs` |
| 变更 | active Work custom entry；请求副本过滤 + turn 对齐；request-only Work memory；`/work`、`/context`；RPC list/switch |
| 测试 | `work_context_projection.rs`、`request_snapshot.rs`、`panel_commands.rs`、`e2e_work_rpc.rs` |
| 退出标准 | A→B→A 捕获请求字节一致；无 Work 字节不变；切换后 active Work 正确；重启恢复 active |
| 风险 | cache 前缀；compaction 摘要污染；条目增长 |

### W-03 有界后台 Worker（G3）

| 项 | 内容 |
|---|---|
| 文件所有权 | `background/mod.rs`、`background/journal.rs`、`background/durable.rs`、`continuity.rs`、`agent_session.rs` |
| 变更 | 进程级 Semaphore；Queued 持久化；resumer；通知携带 acceptance/workId/runId；跨会话恢复开关 |
| 测试 | `background_concurrency.rs`、`background_resumer.rs`、扩展 `background_durable.rs` |
| 退出标准 | 第 N+1 个 Queued；重启后 Queued→terminal 一次；Work-backed 由账本关闭 |
| 风险 | 旧 journal 解码；LocalSet waiter；默认并发 |

### W-05 Work/checkpoint 恢复（G3）

| 项 | 内容 |
|---|---|
| 文件所有权 | `subagent/runtime.rs`、`subagent/transcript.rs`、`subagent/runner.rs`、`checkpoint/*`、`agent_session.rs`、`interactive_mode/commands/panels.rs` |
| 变更 | 子代理 resume 修复；profile drift 前置；checkpoint 失败阻断/去重；触发与 ledger 对齐；`/restore` 需确认 |
| 测试 | `subagent_recovery.rs`、`checkpoint.rs`、`continuity_wiring.rs`、`interactive_mode_commands.rs` |
| 退出标准 | 悬挂 tool_call 不进入 provider；drift 不写账本；失败 checkpoint 不污染 dedup；restore 有确认 |
| 风险 | 子代理 canonical 写入；restore 非原子；同步 git 阻塞 LocalSet |

## 3. 文件所有权与冲突

共享热点文件：`agent_session.rs`（I-02/I-04/W-01/W-02/W-04/W-05/W-06）、`work.rs`
（W-01/W-04）、`continuity.rs`（I-02/W-03/W-05）、`sdk.rs`（I-02/I-04/W-01）。

规则：

1. **同一阶段同一文件只有一个写者**；跨阶段按上表顺序串行。
2. 后续并行写入阶段使用独立 worktree；合并顺序 = 依赖图拓扑序。
3. 只读 reviewer 可共享工作树；写入 worker 不共享。
4. 合并前检查 `git diff --stat` 与文件所有权，冲突则回到协调者重新排期。
5. 只有一个重型 Cargo/Nextest 协调线；写入 worker 不得运行全量 workspace 构建。

## 4. 测试矩阵（G0 优先）

| 层 | 测试 | 目的 |
|---|---|---|
| 单元 | `kiana-core::file_lock` | flock Busy/释放/非 unix fallback |
| 单元 | `session_manager` 迁移/分支 | rewrite 字节与状态 |
| 集成 | `session_atomic_write.rs` | 崩溃窗口、temp 忽略、旧文件保留 |
| 集成 | `session_writer_lease.rs` | 第二 writer Busy、零写入、释放后成功 |
| 集成 | `recovery_ordering.rs` | claim 前不修复、Busy 零写 |
| 集成 | `request_context_overlay.rs` | memory 进入真实请求、无 memory 不变 |
| 集成 | `daemon_contract.rs` | type/channel/seq/dispose/kiana-json |
| 集成 | `security_floor.rs` | 凭据路径、env、apply_patch、MCP |
| 进程 | `cli_smoke.rs` / `sdk_surface.rs` | 产品入口与导出面 |
| E2E | `e2e_*`（G4） | 创建 Work、委派、A→B→A、验证、重启 |

## 5. 运营计划

| 资源 | 配置 |
|---|---|
| CPU/RAM | 16 vCPU / 32 GiB |
| Cargo | `CARGO_BUILD_JOBS=4` |
| Nextest | `--test-threads 4`（G0）；全量前确认磁盘 ≥ 30G |
| 并发 Agent | 当前阶段 1 个写者；后续最多 2–3 个独立 worktree 写者 |
| 重型流水线 | 1 条；`cargo check -p` → 单 crate nextest → 全量 gate |
| 证据 | 每次命令写 `TEST-LEDGER.md`；Gate 写 `EVIDENCE-MATRIX.md` |

## 6. 变更控制

- 新增/修改依赖：先改 `ARCHITECTURE.md` 附录 A；本计划不新增依赖。
- 行为变化：先写 ADR/测试；默认安全语义变化必须单独提交并可回滚。
- 任何 `UNVERIFIED` 项不得在 Gate 中计为通过；E2E 必须从真实产品入口执行。
