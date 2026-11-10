# Kiana V1.1 — Approval Broker 与独立验证

- 状态：设计裁决；实现见 P3/P4
- 证据：审计 F-03（headless Ask→Deny，无持久审批）、F-04（默认 ReportOnly）

## 1. 原则

1. **PermissionEngine 仍是唯一裁决者**：Allow/Deny/Ask 由现有策略产生；Broker 只
   消费 Ask，不重新评估、不绕过安全地板、不提供全局 bypass。
2. **审批是持久、可观察、可恢复的**：pending/decision 写入会话 custom entry，
   经过 writer lease；进程重启后仍可见。
3. **验证与执行分离**：Worker 只能把 Work 置为 Submitted；Accepted 只能由独立
   Verifier 写入。
4. **不可信证据不通过**：Worker 写入的日志、哈希、测试摘要不能单独作为通过依据。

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
4. 用户 `/work approve <id>` / `/work deny <id>` 或 RPC `work.approve` 写 decision。
5. 批准 → 在同一 Work 下启动 continuation Run：`parentRunId` 指向原 Run，
   `approvalId` 绑定；把决定作为该 `toolCallId` 的 permission token 注入工具执行
   （仅该次调用、单次有效），安全地板仍重新检查。
6. 拒绝/过期 → 原 Run 以 `Failed`（原因 approval_denied/expired）终态；工具不得
   执行；transcript 保留。

### 2.3 重启顺序

- 启动恢复顺序必须是：**pending approval 扫描 → RecoveryPlan → dangling tool 修复**。
  否则悬挂 toolCall 会被合成为失败结果，pending 审批被吞掉。
- 恢复后 `awaiting_approval` 的 Work/Run 保持可观察；不自动批准、不自动重放。
- 批准后的 continuation Run 使用新的 run_id；原 Run 保持其终态/等待状态，审计链
  完整。

### 2.4 策略继承

- 子代理只能继承/收窄父策略；Broker 不扩大权限。
- `WorkApproval::Interactive` 解禁并映射到 Broker；`Headless` 仍可用于明确不需要
  审批的自动化（Ask 仍拒绝）。
- 不做全局 bypass；紧急人工操作走显式策略配置并留审计。

### 2.5 产品入口

```
/work approvals [--all]
/work approve <approvalId>
/work deny <approvalId> [--reason ...]
```

print 模式：无交互 UI 时 `/work approve` 本身是显式用户动作；后台 RPC 使用
`extension_ui_response` 或 `work.approve` 方法。测试必须覆盖批准、拒绝、过期、
重启后仍 pending 四种路径。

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
| 审批后继续 | 同一 Work 新 Run；原 toolCall 只执行一次 |
