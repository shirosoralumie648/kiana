# Kiana V1.1 — 历史设计修订记录

> 本文记录移植阶段的一组设计修订。原设计基线与实现报告已移出当前仓库，下面的版本号、阶段顺序和待办描述属于历史快照。当前产品契约见 [ADR-015](../../decisions/ADR-015-KIANA-NATIVE-PI-EXIT.md)、对应的主题页、源码和迁移测试。

- 历史基线：`v1.1-baseline` 检查点 `f902564`；证据基线 `3772dae`
- 性质：对移植阶段产品规格的修订；原始产品规格不在当前 Wiki 中维护
- 状态：保留用于历史追溯；不表示本文描述的实现顺序仍有效

## 0. 最高优先级修订：取消 Pi 长期兼容约束

自 2026-11-11 起，Kiana 是独立的 Work-Centric Heterogeneous Agent Platform，
不是 Pi 的兼容移植项目。历史产品规格中的“Preserve investment / 保持 Pi 行为”
与旧版开发规则中的行为保真要求由 ADR-015 取代。

- 保留：Pi 派生的会话 JSONL v3、Agent Loop、provider/tool 执行、原子写与恢复实现，
  作为**实现资产**。
- 取消：逐行为一致、Session/Context 模型冻结、Agent Loop 接口冻结、为兼容保留的
  shim、把 Work 强行塞进旧 Coding Agent 模型。
- 旧 Pi 对照测试降级为历史回归；不得否决已通过 ADR 的新契约。
- 数据兼容仍强制：旧 session/Work 账本必须有迁移、版本管理与回滚方案。

## 1. 领域定义（覆盖 01 §2.2）

| 概念 | 定义 | 权威所有者 |
|---|---|---|
| Conversation | 用户交互时间线；可关联多个 Work | SessionManager（消息/焦点） |
| **Work** | 长期业务对象：目标、约束、验收标准、生命周期 | Work 账本 header（唯一权威） |
| **Run** | Work 的一次执行尝试；可换 Agent/模型 | Work 账本 run 记录 |
| Agent | 能力/权限/上下文的执行单元（定义 + 运行时实例） | AgentDefinition + SubagentRuntime |
| Context | 针对 Work/Agent 的请求视图 | Context Compiler（每次请求） |
| Event | 状态变化的可追踪投影 | Work 事件 + 会话事件 |

WorkId 必须稳定：同一 Work 的所有 Run 共享 WorkId；`workUid` 是规范身份。
**同一 work_uid 只有一个可写权威账本（ownerConversationId）**；其它会话只能只读
引用。fork 默认 `fork_copy`（新 workUid + forkedFrom），共享同一 Work 必须显式
`fork_reference`。RunId 每次尝试唯一。详见 `WORK-DOMAIN-MODEL.md`。

## 2. 用户直接创建 Work

新增产品命令（print/TUI/RPC 共用语义）：

```
/work create <objective> --accept <criterion> [--accept ...] [--profile <agent>]
/work list
/work status [<id>]
/work use <id>
/work runs [<id>]
/work submit <id>
/work verify <id>
/work close <id> [--archive]
/work clear
```

- `create` 只写 Work header，零 Run；返回 `workId` 与 `workUid`。
- 旧 `/work list|use|clear` 保留；`list` 变为 Work 维度并显示 Run 数/最新状态。
- 无验收标准的 Work 允许创建，但 `verify` 结果必须是 `Unverified`，不能进入
  `Accepted`。

## 3. Work/Run 生命周期（覆盖 01 §3.1）

```
Open ──begin_run──> Running ──needs_approval──> AwaitingApproval
  ^                    │                              │
  │                    ├──run terminal───────────────┘
  │                    v
  └──new run──── Submitted ──verify──> Accepted | Rejected
Open/Submitted/Rejected ──user close──> Closed ──archive──> Archived
```

- Worker 完成声明只能进入 **Submitted**；不得直接 Accepted。
- Run 终态（Success/Failed/Cancelled/TimedOut）不等于 Work 验收结果。
- `Accepted` 只能由独立 Verifier 在读取持久化证据后写入。
- `AwaitingApproval` 是同一个 Run 的非终态子状态；批准后同一 Run 回到 `Running`
  并执行绑定的 tool_call_id，不创建 continuation Run（避免一个 Work 出现两个非终态
  Run）。拒绝/超时使同一 Run 失败。
- 终态 Run 不自动关闭 Work；用户显式 `close`/`archive`。
- 旧 v1 账本中每个 WorkRecord 迁移为一个单 Run Work；历史 resume 链保持为独立
  Work（`legacyResumedFrom` 记录），新 resume 不再更换 WorkId。

## 4. 动态上下文不变量（覆盖 01 §4）

1. 所有 provider 请求必须经过唯一 Context Compiler；任何旁路（prepare、overflow、
   compact、subagent、reviewer、custom stream_fn）都不得直接发送完整投影。
2. 活动 Work 的请求只包含：可信系统约束、当前用户消息、该 Work 的片段、必要的
   即时引用、Work 状态/证据摘要；无关 Work 片段只从请求副本排除，JSONL 不变。
3. 自动压缩/超窗口后必须重新作用域；不得回退到未过滤全量历史。
4. `ContextRevision` 必须对应最终 provider payload；失败/降级必须显式标记，
   不得虚报 `focusApplied=true`。
5. 请求级 ephemeral（memory/hook/recovery/work context）必须在每次重建后重新附加，
   且不得持久化。
6. 不可信数据（工具输出、文件、外部文档）不得提升为 system 指令；Work context
   只来自账本可信字段并做 XML 转义。
7. Fork/Import/旧消息关联必须显式处理；无法归属时脱钩并可见，不得猜测。
8. 作用域失败必须 fail-closed：返回 typed 错误/要求用户选择，不得静默发送全量。
9. 压缩摘要若跨 Work，必须按 Work 隔离或显式标注为共享基线并禁止进入其它 Work
   请求；V1.1 采用 Work-scoped context checkpoint（见 `CONTEXT-INVARIANTS.md`）。
10. 会话已有 Work 但无 active focus 时，返回 `WorkFocusRequired`，不得把完整历史
    当作已隔离；`legacy` 只能是用户显式打开的会话开关。
11. Work objective/用户粘贴资料/外部文档摘要即使来自账本也是 `user_data` 或
    `untrusted`，不得提升为 system 指令；XML 转义不等于解决指令权威混淆。

## 5. 安全与审批（覆盖 01 §5）

- 统一 Policy Enforcement：PermissionEngine 仍是唯一 Allow/Deny/Ask 裁决者；
  Approval Broker 只消费 Ask，不重新裁决，不提供全局 bypass。
- Worker（含后台）遇到 Ask 必须：持久化 pending 审批 → 通知父会话/用户 →
  `AwaitingApproval` → 批准/拒绝后继续/失败；超时与重启后仍可观察。
- 审批记录 append-only、幂等、first-decision-wins；禁止把拒绝伪装成工具成功。
- 默认安全边界不可因后台执行而降级；正常授权操作必须可成功，越权必须被阻止。
- 威胁模型与测试矩阵见 `THREAT-MODEL.md`。

## 6. 独立验证（覆盖 01 §6 / VER-01）

- `WorkRequest` 必须包含非空验收标准才能声明 `RequirePassed`；默认委托路径不得
  使用 `ReportOnly` 作为“已完成”依据。
- Verifier 来源：固定规则、独立测试执行、工作区 diff、产物、工具收据、只读
  Reviewer findings。Worker 写入的日志/哈希/测试结果不可无条件信任。
- `Unverified ≠ Passed`；`Failed` 与 `Unverified` 在严格模式下都拒绝 Accepted。
- 产品路径（`task`、`/work verify`、后台完成）必须经过同一 Verification Gate。
- 验收标准与测试来源在提交前冻结；Verifier 使用受保护来源并绑定 workspace revision
  与 artifact digest；Worker 对测试/CI/验收脚本的修改必须被检测。
- 详见 `APPROVAL-AND-VERIFICATION.md`。

## 7. 生命周期区分（覆盖 01 §3.3）

| 生命周期 | 所有者 | 持久化 | 进程重启语义 |
|---|---|---|---|
| Conversation | SessionManager | JSONL + lease | 可恢复/可 import/fork |
| Work | Work 账本 header | durable store | 稳定 WorkId，可继续新 Run |
| Run | Work 账本 run | durable store | Running→Interrupted 分类；显式 resume |
| Worker 进程 | 子会话 + execution claim | session + claim | kill 后不自动重放有副作用操作 |
| 后台服务 | Background journal | durable journal | Queued 不跨进程重放，终态可观察 |

进程内队列不得宣称跨进程持久执行；不可安全自动重试的操作必须进入可观察、可人工
协调的状态。详见 `WORK-DOMAIN-MODEL.md` 与 `MIGRATION-AND-COMPATIBILITY.md`。

## 8. 用户场景（新增）

- **J1 多软件任务**：用户创建 Work A（修复登录）、Work B（重构计费）；分别委派
  Worker；在 A/B 间切换；各自验收；重启后继续 B。
- **J2 开发→研究→返回**：A 实现中切换到研究 Work R，查询外部资料；返回 A 时
  请求只含 A 的事实，R 的独有内容不进入 A；完整时间线保留。
- **J3 长期后台中断**：后台 Worker 执行长任务，进程崩溃；重启后状态可见、
  不重复副作用；用户批准后继续并最终由 Verifier 验收。

每个场景的可执行断言见 `PRODUCT-E2E-PLAN.md`；量化指标见 `BASELINE-EVALUATION.md`。

### 8.1 自然语言 Work 识别路线（V1.2，不在 V1.1）

- V1.1：显式 `/work use` / `/work create`；无焦点时 `WorkFocusRequired`。
- V1.2：只读候选 Work 列表 + 检索摘要 + 预算；模型提议焦点，必须由确定性策略或
  用户确认后生效；禁止静默切换。
- 评测：候选召回率、误切换率、上下文污染率；不达标不启用。

## 9. 量化效果（先基线，后目标）

必须测量并在报告中给出：完成率、上下文污染率、必需信息遗漏率、token 总消耗、
延迟、每成功 Work 成本、中断恢复正确率。V1.1 **不预设提升数字**；先跑三臂基线
（线性会话、线性+压缩、Work-Centric），再据实设定目标。真实模型指标未获授权时
标 UNVERIFIED；确定性 harness 的结论必须注明“非真实模型”。

## 10. 版本与兼容

- Session JSONL：保持 v3；新增 custom entry（Work context checkpoint、approval）
  不改变旧条目语义。
- Work 账本：v1→v2 一次性迁移，保留只读兼容窗口；回滚需迁移前导出。
- 事件/API：新增 Kiana 事件以协议版本门控；旧 SDK `WorkRecord` API 保留一个
  release 作为适配器；禁止双写两套账本。
- Pi 兼容面：仅保留“数据可读 + 工具名 + 基础 wire”；不再承诺 drop-in 扩展。
- Gate Checker 必须成为 CI/合并流程的强制检查（`scripts/run_gate_check.sh` +
  `.github/workflows/gate-check.yml`）；本地自觉运行不算门禁。
- 详见 `GATE-CONTRACT.md` 与 `MIGRATION-AND-COMPATIBILITY.md`。

## 11. 对审查 5 个问题的回答

1. **哪些问题是 Pi 兼容造成的？** Session/Context 模型冻结导致 Work 只能是 Run
   信封；Agent Loop 接口冻结导致审批只能返回错误；事件键序/行为保真导致新事件
   不敢扩展；为兼容保留的 transform/prepare 层让 scope 被压缩路径绕过。
2. **取消 Pi 兼容后的合理解法？** 稳定 Work header + 多 Run；单一 Context
   Compiler + dispatch attestation；会话级 Approval Broker；Submitted/Accepted
   分离；上述均在现有 Runtime/Store 上演进，不新建第二套。
3. **哪些代码可复用？** 会话原子写/租约/恢复、Agent Loop、provider/tool 执行、
   durable store、permission engine、faux/CLI/RPC 测试夹具。
4. **哪些抽象必须重新设计？** Work 域（header/run）、Context 强制点、审批状态、
   验证状态、Gate 记录格式、fork/import 的 Work 身份。
5. **如何不破坏现有成果地迁移？** 检查点 `f902564` 保护现状；账本 v2 迁移
   fail-closed + 导出回滚；旧 API 适配器；分阶段 P0–P6，每阶段独立 Gate 与
   产品 E2E，不允许一次性全仓重写。

## 12. 2026-11-11 评审补充裁决

1. **G0 死锁**：新增 `P0-SECURITY-BASELINE` 工作包（默认 PermissionEngine、默认
   沙箱/读边界、子进程 env、Extension/MCP 边界、审批前置），在 P1 之前实施；G0
   不再依赖未分配的阶段。
2. **Work 所有权**：`work_uid` 规范身份，单一 owner 账本；fork 默认新 uid，
   `fork_reference` 显式共享；禁止两个可写权威副本。
3. **审批状态**：同一 Run 的 `Running→AwaitingApproval→Running|Failed`；审批决定
   事件重放 + 幂等；授权绑定 toolCallId/argsDigest/resourceScope/policyVersion/
   profileHash，执行前重验。
4. **无焦点策略**：已有 Work 的会话无 focus → `WorkFocusRequired`；自然语言自动
   识别推迟到 V1.2 并给出路线；Work 字段按 `user_data/untrusted` 处理，不提升为
   system。
5. **验证独立性**：冻结 criteria、保护测试来源、检测测试/CI 修改、绑定 workspace
   revision 与 artifact digest；独立模型不是信任来源。
6. **Gate 执行**：Checker 进入 CI/合并流程；FAIL 是本地判定，BLOCKED 是依赖派生，
   文档分列显示。

## 13. 非目标

- 不新增第二套 Runtime/WorkStore/Scheduler/通用 DAG。
- 不在本阶段实现远程 Agent 集群、语义焦点分类器、大规模知识图谱。
- 不删除旧测试；先分类（保护真实产品能力 vs 仅上游行为），再迁移。
