# Kiana V1.1 — Approval Broker 与独立验证

> 历史快照：以下状态、接口清单与“未实现”结论反映 2026-11-10 至 2026-11-11 的审计。它们不描述当前实现。当前行为见[历史实现记录索引](README.md)中的主题页。

- 状态：设计裁决；P3 核心已实现（`867fdff`），P4 待实施
- 证据：审计 F-03（headless Ask→Deny，无持久审批）、F-04（默认 ReportOnly）

## 1. 原则

1. **PermissionEngine 仍是唯一裁决者**：Allow/Deny/Ask 由现有策略产生；Broker 只
   消费 Ask，不重新评估、不绕过安全地板、不提供全局 bypass。
2. **审批是持久、可观察、可恢复的**：pending/decision 写入会话 custom entry，
   经过 writer lease；进程重启后仍可见。
3. **验证与执行分离**：Worker 只能把 Work 置为 Submitted；Accepted 只能由独立
   Verifier 写入。
4. **不可信证据不通过**：Worker 写入的日志、哈希、测试摘要不能单独作为通过依据。
5. **私人内容外传需再确认**：任务读过工作区外/敏感文件、个人/项目记忆或邮件/聊天 MCP 后，联网或写外部服务必须再次询问；这次批准只对当前调用生效，不能持久记住，子代理与父会话共享标记。当前实现见 [`private_content.rs`](../../../../crates/kiana-session/src/agent_session/private_content.rs)，不构成逐字段的数据来源追踪。

## 2. Approval Broker

### 2.1 状态与记录

```json
{"type":"custom","customType":"kiana.approval.request",
 "data":{"approvalId":"uuid","workUid":"...","workId":"1","runId":"run-...",
         "toolCallId":"call-...","tool":"bash","request":{...},
         "reason":"...","createdAtMs":0,"expiresAtMs":0}}
{"type":"custom","customType":"kiana.approval.decision",
 "data":{"approvalId":"uuid","decision":"approved|denied|expired",
         "decidedBy":"user|policy","decidedAtMs":0,"reason":"..."}}
```

- append-only；fold 规则：同一 approvalId 第一个 decision 生效（first-wins）。
- `request` 保存 PermissionRequest 的结构化字段（工具名、路径、命令摘要），
  不保存敏感正文；用于 UI 展示与审计。
- 过期由编译器/恢复扫描判定并写 `expired` decision。

### 2.2 流程

1. `PermissionEngine` 返回 Ask。
2. Broker 创建 `approval.request`，Work/Run 置 `awaiting_approval`，emit
   `WorkEvent::ApprovalRequested` + `AgentSessionEvent::PermissionRequested`。
3. 后台任务通过现有 notifier 通知父会话；RPC 客户端收到事件；TUI 显示审批卡。
4. 用户 `/work approve <id>` / `/work deny <id>` 或 RPC `work.approve` 写 decision。只读跟随窗口（同一会话正在另一窗口使用）不能提交审批，需先接手；原写者降级为只读后也拒绝新的审批写入。
5. 批准 → **同一个 Run** 从 `AwaitingApproval` 回到 `Running`；执行前重新校验绑定，
   把决定作为该 `toolCallId` 的单次 permission token 注入工具执行，安全地板仍重新
   检查；工具结果写入 transcript 后继续 agent loop。**不创建 continuation Run**，
   因此不会违反“一个 Work 最多一个非终态 Run”。
6. 拒绝/过期 → 同一 Run 进入 `Failed`（approval_denied/expired）；工具不执行；
   transcript 保留。

### 2.3 重启顺序与跨存储一致性

- 启动恢复顺序必须是：**pending approval 扫描 → RecoveryPlan → dangling tool 修复**。
  否则悬挂 toolCall 会被合成为失败结果，pending 审批被吞掉。
- 审批事件与 Work 状态属于不同持久化对象（Session JSONL vs Work 账本），**不假设
  跨存储事务原子性**。采用事件重放 + 幂等状态更新：
  1. `approval.request` / `approval.decision` 是 append-only 事实；
  2. Work/Run 的 `awaiting_approval`/`running`/`failed` 是派生状态；
  3. 启动时按 approvalId 折叠最新 decision，重新计算派生状态并写回；
  4. 写入使用 `approvalId` 作为幂等键；重复应用无副作用。
- 若 decision=approved 但工具尚未执行：恢复后在同一 Run 上执行一次；若工具已执行
  但结果未写入 transcript：以 `(approvalId, toolCallId)` 去重，不重复执行副作用；
  无法判定时进入 `NeedsManualReconciliation`（可观察），不自动重试。
- 恢复后 `awaiting_approval`/待对账状态保持可见；不自动批准、不自动重放。

### 2.4 授权绑定（不可被模型替换）

一次批准必须绑定：

| 字段 | 说明 |
|---|---|
| `approvalId` | 唯一审批 id |
| `workUid` / `workId` / `runId` | 所属 Work/Run |
| `toolCallId` | 原始工具调用 id |
| `argsDigest` | 规范化参数（`kiana-json` 键序/数字规则）的 sha256 |
| `resourceScope` | 工作区根/路径/命令摘要等权限请求范围 |
| `policyVersion` | 产生 Ask 的策略版本 |
| `profileHash` | 子代理行为指纹 |

执行前逐项重算/重读并比对；任一项不匹配 → 拒绝执行并要求新的审批。模型不得在批准
后替换命令、路径或工作区范围。

### 2.5 策略继承

- 子代理只能继承/收窄父策略；Broker 不扩大权限。
- `WorkApproval::Interactive` 解禁并映射到 Broker；`Headless` 仍可用于明确不需要
  审批的自动化（Ask 仍拒绝）。
- 不做全局 bypass；紧急人工操作走显式策略配置并留审计。

### 2.6 产品入口

```
/work approvals [--all]
/work approve <approvalId>
/work deny <approvalId> [--reason ...]
```

print 模式：无交互 UI 时 `/work approve` 本身是显式用户动作；后台 RPC 使用
`extension_ui_response` 或 `work.approve` 方法。测试必须覆盖批准、拒绝、过期、
重启后仍 pending 四种路径。

## 2.7 实施状态（2026-11-11，`867fdff`）

已实现：

- `kiana.approval.request` / `kiana.approval.decision` append-only custom entry；
  按 `approvalId` first-request/first-decision wins。
- 绑定字段：`approvalId`、`workUid`（账本可用时）/`workId`/`runId`、`toolCallId`、
  `argsDigest`（kiana-json 数字规则 + sha256）、`resourceScope`、`policyVersion`、
  `profileHash`、`permissionMode`。执行前重算 `argsDigest`，不匹配即拒绝并要求新审批。
- 子代理 `WorkApproval::Interactive` 的 Ask：持久化请求 → Work `awaiting_approval` →
  事件通知 → 等待决定；批准后同一 Run 继续、绑定的 tool call 只执行一次；拒绝/过期
  同一 Run `failed`（`approval_denied`/`approval_expired`），工具不执行，无 continuation Run。
- TTL 过期（默认 10 分钟，`set_approval_ttl_ms` 可调）；过期写 `expired` 决定。
- 恢复：`recover_work` 先折叠审批；未决保留 `awaiting_approval`，派生的过期补写决定，
  已拒绝/过期幂等落定 Run 终态；不自动批准、不自动重放。
- 产品入口：`/work approvals [--all]`、`/work approve <id>`、`/work deny <id> [--reason ...]`；
  SDK：`pending_approvals`、`approve_work`、`deny_work`、`set_approval_ttl_ms`。
- 审批未决时 `resume_work` 被拒绝（`3ce3520`），不能通过 resume 终结原 Run 并新建
  continuation Run。
- 默认委派保持 `WorkApproval::Headless`（Ask→Deny）；`Interactive` 必须显式选择且
  Broker 缺失时 fail-closed。无全局 bypass。

未实现 / 保持 UNVERIFIED：

- typed RPC 方法 `work.approve` / `work.deny`（当前 RPC 传输没有审批通道；需扩展
  wire 契约或共享 pending map）。
- 重启后“已批准未执行”的同一 Run 自动继续（当前保持可见，需人工对账；属 P5）。
- TUI 审批卡（当前用 `/work approvals` 文本视图）；`WorkEvent` 专用事件（当前用
  `AgentSessionEvent::PermissionRequested/Decided` 的 `approvalId`）。
- 主会话（非 Work）的 Ask 继续走现有即时 UI/headless deny 路径，不进入 Broker。

## 3. 独立验证

### 3.1 状态

```
Run terminal ──submit──> Submitted ──verify──> Accepted | Rejected
                                  └─ Unverified 保持 Submitted（可补充证据）
```

- 默认委托路径：`acceptance_criteria` 必填，policy=`RequirePassed`；没有 criteria
  的 Work 允许创建但只能 `Unverified`，不得 Accepted。
- `WorkResult.terminal=Success` 只是 Worker 声明，不是验收结论。

### 3.2 Verifier

Verifier 必须与执行者上下文独立（不同会话/不同 Agent 实例；记录 reviewer id 与
context id）。输入：

1. 固定规则（`file:`/`file_written:`/`tests_passed:`）——运行时的 `ExecutionRecord`
   必须 `verify()` 通过（重算 hash）。
2. 独立测试执行（由 Verifier 自己运行，不看 Worker 声称的退出码）。
3. 工作区 diff / 实际产物（有界读取；符号链接/目录拒绝）。
4. 工具执行收据（runtime-stamped，重算 digest）。
5. 只读 Reviewer 的 structured findings（severity: error 阻断；warning 需确认）。

**证据隔离（V1.1 评审补充）**

- 验收标准在 Work 创建/提交时**冻结**：保存 criteria 列表与 hash；Worker 不得修改。
- Verifier 使用**受保护的测试来源**：从 base revision 读取测试/CI/验收脚本，或在
  只读快照中执行；不直接信任 Worker 工作区里被改过的测试。
- 检测 Worker 对 `tests/`、CI 配置、验收脚本的修改：与声明的 base revision 比较；
  未经策略允许的修改使验证失败（至少标记 `test_source_modified`）。
- 验证结果绑定 `workspaceRevision`（git tree 或完整 diff digest）与每个产物的
  `artifactDigest`；任一不匹配 → `Unverifiable`。
- 独立模型不是信任来源；真正的信任来自受控执行环境 + 独立证据 + 版本绑定。

禁止：直接信任 Worker 写入的日志、hash、测试摘要；`verify_work` 仅凭 hash 的条目
返回 `Unverifiable`，不能计入通过。

### 3.3 产品门禁

- `task` 工具：schema 新增 `acceptance_criteria: string[]`（必填）与
  `target_work_id`（可选）；默认 `RequirePassed`；后台完成通知携带 workUid/runId。
- `/work verify <id>`：调用同一 Verification Gate，输出 `Accepted/Rejected/
  Unverified` 与证据摘要。
- 后台 Work 完成：task 记录终态 → Work 状态 Submitted → 通知父会话可验证；通知
  不冒充 Accepted。
- Review error findings 使验证失败；warning 需用户确认后才可 Accepted。

### 3.4 测试

| 场景 | 期望 |
|---|---|
| 规则全通过 + 独立复跑 | Accepted |
| 测试失败 | Rejected |
| 无证据/不可判定 | Unverified（保持 Submitted） |
| Worker 伪造输出/哈希 | Mismatch/Unverified，不得 Accepted |
| reviewer error | Rejected |
| reviewer warning | 需确认；未确认保持 Submitted |
| 独立 Verifier 复用 Worker 上下文 | 测试/审计拒绝（context id 相同） |
| 审批后继续 | 同一 Run 恢复；原 toolCall 只执行一次 |
| 批准后替换命令/路径 | 绑定校验失败，拒绝执行 |
| decision 已写、Run 未更新 | 重启重放幂等收敛，不重复执行 |
| Worker 修改测试/CI | 验证失败或需显式策略，结果绑定 base revision |
| 产物/工作区在验证后变化 | digest 不匹配 → Unverifiable |
