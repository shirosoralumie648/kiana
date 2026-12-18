# ADR-015: Kiana Native Architecture and Pi Bootstrap Exit Strategy

- 状态：Accepted（用户决策，2026-11-11）
- 取代：本文件中列出的 Pi 兼容条款；`ARCHITECTURE-ADR.md` ADR-010 第 5 条
- 影响面：Spec、`CLAUDE.md`、Session/Work/Context/Approval/Gate 设计
- 决策级别：最高优先级，高于此前所有“与 Pi/TS 参考实现逐行为一致”的要求

## 1. Pi 作为 MVP Bootstrap 的历史定位

Kiana 的初始实现以 Mario Zechner 的 Pi agent harness（v1.4.0，MIT）为
bootstrap：会话 JSONL v3、Agent Loop、流式模型调用、工具执行、RPC/JSON wire 与
部分 SDK 接口由 Pi 派生（仓库中的 `@earendil-works/pi-*` 名称被机械重命名为
`kiana`）。`reference_project/oh-my-pi`（v18.17.0，MIT）是另一个下游 fork，仅用于
机制参考；两者都不再是长期架构的上游。

Pi 的价值是“快速得到一个可运行的 coding agent”，不是定义 Kiana 的产品模型。

## 2. Kiana 原生平台的长期目标

Work-Centric Heterogeneous Agent Platform：

- **Work**：用户长期工作的权威业务对象。
- **Agent**：具有独立能力、权限、上下文与生命周期的执行单元。
- **Run**：Work 的一次具体执行尝试。
- **Context**：针对 Work/Agent 动态生成的推理视图，而不是完整线性历史。
- **Event**：可追踪、可验证、可恢复的状态变化。

Conversation 是交互界面，不是工作状态的权威来源。Agent Runtime 不决定 Work
Domain；Orchestration 不被某一种 Coding Agent 的内部模型限制。

## 3. 依赖 Pi 内部假设的模块（影响分析）

| 模块 | Pi 假设 | 处理 |
|---|---|---|
| `kiana-session-core` 会话 JSONL | v3 条目类型、键序、迁移链 | **保留为数据格式**（已有迁移与测试）；不再要求新增字段与 Pi 一致 |
| `kiana-agent-core` Agent Loop / `AgentEvent` | 内部事件与 turn 语义 | 保留实现；允许为 native Run/Worker 生命周期扩展事件 |
| `kiana-session` `AgentSessionEvent` | Pi 事件名/键序、RPC 契约 | 保留现有事件；新增 Kiana 事件时以协议版本门控，不强行塞进 Pi 联合 |
| `kiana-ai` providers / stream | Pi 的 provider 形状 | 保留；允许按 Kiana 请求编译器需要增加边界 |
| 工具 wire 名（8 个内建） | 与 Pi 同名 | 保留名称（产品兼容），但语义由 Kiana 权限/验收定义 |
| 虚拟模块/扩展加载 | `pi-*` 命名空间兼容 | **不承诺** drop-in Pi 扩展兼容；保留 kiana 命名空间 |
| `CLAUDE.md` 行为保真硬约束 | 文案/事件/键序逐字一致 | **修订**：改为“历史参考 + 显式契约” |
| ADR-004/005/010 | 以 TS `transformContext`/parity 为裁决依据 | 设计理由保留；兼容性不再是否决理由 |
| Work/WorkStore/WorkGraph/`/work` | 无 Pi 对应 | Kiana 自定义，按本 ADR 与 V1.1 文档定义 |

## 4. 取消的兼容约束

1. 不再要求与上游 TypeScript Pi 逐行为一致（错误文案、事件顺序、JSON 键序等）。
2. 不再冻结 Pi 的 Session/Context 模型；允许新增 Work-scoped context checkpoint。
3. 不再冻结 Pi Agent Loop 的内部接口；允许为 Run/Approval 扩展。
4. 不再为兼容上游保留不合理中间层或未使用 shim。
5. 不把 Work/Cluster 等新能力强行适配到旧 Coding Agent 工作模型。
6. 旧 Pi 对照测试保留为历史回归/参考，但**不能阻止**已通过 ADR 的新设计。

## 5. 值得保留的现有实现

- 会话原子写、writer lease、恢复顺序、execution claim（I-01/I-02）。
- Agent Loop、流式 provider 抽象、工具执行与权限引擎（可局部改造）。
- 会话 JSONL v1→v3 迁移与大量兼容测试。
- Durable 文档存储（`DurableSessionStore`）与 Work 账本底座（升级为 v2）。
- 现有测试夹具、faux provider、CLI/RPC 启动路径。

## 6. 需要逐步替换/重构的模块

| 目标 | 现状 | 迁移方向 |
|---|---|---|
| Work 域 | `WorkRecord` = 一次 Run，resume 分配新 WorkId | v2：稳定 Work header + 多 Run（同一 `kiana.work_records` 文档） |
| Context 强制路径 | 仅 `prepare_request` 做 scope；overflow/compact 绕过 | 单一 `compile_request_view` + dispatch attestation |
| 审批 | Headless Ask→Deny；无持久审批 | 会话级 Approval Broker（append-only custom entries） |
| 验证 | task 默认 ReportOnly；`verify_work` 未被产品调用 | Submitted→独立 Verifier→Accepted/Rejected |
| 后台 | Queued 仅进程内；重启 Interrupted | 明确“不可自动重放”，审批/恢复状态可观察 |
| SDK | Pi 导出面为主 | Kiana-native Work/Run/Approval API，旧面 deprecated |

## 7. 数据与 API 迁移

- **Work 账本 v1→v2**：同一 durable 文档升级，`records[workId]` 迁移为
  `works[workId]` + `runs[workId][runId]`；一次性、fail-closed、保留旧 JSON 只读
  兼容窗口；回滚依赖迁移前导出（见 `MIGRATION-AND-COMPATIBILITY.md`）。
- **Session JSONL**：保持 v3；新增 Work context/approval 条目使用 custom entry，
  不改变已有条目语义。Fork/Import：`fork_copy`（默认）生成新 `workUid` +
  `forkedFrom`；`fork_reference` 显式只读共享 owner 的 Work；owner 不可读 → detached。
- **事件**：现有事件不改名；新增 Kiana 事件使用新 `type` 并在 RPC 能力握手中声明。
- **SDK**：旧 `WorkRecord` API 保留一个 release 作为适配器；新 API 以
  `Work`/`Run`/`Verifier`/`Approval` 命名，禁止双写两套账本。

## 8. 避免重复体系

- 一个 Agent Runtime（现有 `Agent`/`SubagentRuntime`）。
- 一个 durable Work 账本（`DurableWorkStore` 文档 v2，不新建 WorkStore）。
- 一个 Context Compiler（`compile_request_view`）。
- 一个 Approval Broker（会话级，不新建审批数据库）。
- 一个 Gate checker（脚本 + 静态图，不新建调度器）。
- 不新增通用 DAG 引擎、远程集群或第二套 Scheduler。

## 9. 每阶段真实产品验收条件

| 阶段 | 验收（必须可执行） |
|---|---|
| P0 基线 | 检查点 commit + 指纹；全量回归；审计证据绑定 commit |
| P1 Work 域 | 用户 `/work create`；一 Work 多 Run/多 Agent；重启后 WorkId 稳定；v1 账本可迁移 |
| P2 Context | 强制压缩/超窗口/多分支下 scope 不丢失；revision 对应最终 payload；隔离失败 fail-closed |
| P3 审批 | Worker NeedsApproval 持久化→通知→批准→同一 Work 继续；拒绝/超时可观察 |
| P4 验证 | Worker 只能 Submitted；独立 Verifier 决定 Accepted/Rejected；不可信日志/hash 不通过 |
| P5 产品 E2E | 真实二进制 + 确定性 provider 跑通创建/委派/切换/压缩/审批/验收/SIGKILL/Fork |
| P6 评测 | 三场景 × 三臂基线报告；真实模型指标未授权则标 UNVERIFIED |

## 10. 许可证与归属

- Pi v1.4.0：MIT；oh-my-pi v18.17.0：MIT（Copyright 2025 Mario Zechner,
  2025-2026 Can Bölük, 2026 Stencil Labs, Inc.）。
- 仓库保留 `reference_project/*/LICENSE`；`reference_project` 被 `.gitignore` 忽略，
  不随分发。
- 若未来复用上游代码片段，必须在 `NOTICE`/源文件头保留版权与 MIT 文本；当前
  V1.1 不新增复制代码。
- 本 ADR 不构成法律意见；发布前由发布负责人复核归属清单。

## 旧 ADR 处置

- `ARCHITECTURE-ADR.md` ADR-010 第 5 条（行为保真优先）标记 **Superseded by
  ADR-015**；安全修复仍需记录理由与测试。
- ADR-004/005/011 中“与 TS 差异需 parity”措辞改为“历史差异记录”，不再作为
  否决依据。
- [早期 Work 编排记录](work-orchestration.md)中的 Work 单记录模型标记 **Superseded by
  `WORK-DOMAIN-MODEL.md`**（迁移在该文档定义）。

## 后果

- 正面：解除上游行为对 Work-Centric 设计的否决权；允许统一 Context/Approval/
  Verification 路径；减少兼容 shim。
- 负面：失去 drop-in Pi 扩展兼容承诺；需要门控事件协议与 SDK 迁移；旧账本迁移
  是一次性不可逆操作（需备份）。
- 不改变：安全边界、原子写、单写者、恢复顺序、证据纪律。
