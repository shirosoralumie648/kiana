# Work 设计模块 06–10 交互面契约（供 TUI / Desktop 设计）

> 范围：`/tmp/kplan/work-design/modules/` 下 06-plan-task-graph.md（879 行）、07-worker-delegation.md（1294 行）、08-worker-runtime.md（733 行）、09-agent-profile-sdk.md（1402 行）、10-work-scheduler.md（1609 行）。五个文件均已分段读完；下文行号均指这五个文件的当前版本。
> 引用格式：`06 D7 L200` 表示 06 模块 D7 决策、第 200 行；没有 D 编号的条目直接写 `07 L24`。
> 只写模块原文能支撑的内容。模块没写的 TUI/desktop 规格一律标「空白」；跨模块推断标「建议」或 `unverified`。伪代码字段名以模块为准，最终 wire schema 五个模块都没有定义。
> 全局硬约束（本任务给定，模块内也有对应表述）：主程序单线程 `LocalSet`；取消用 `CancellationToken`；落盘/协议/模型 JSON 走 `kiana-json`；不升级依赖；不新增依赖除非同步 `ARCHITECTURE.md` 附录 A；`tauri` 依赖不进根 workspace。模块内对应处：06 D15 L277、07 D2 L176、08 接口表 L588、09 D12 L825、10 L843。

---

## 0. 五个模块在交互面上的角色（先给结论）

| 模块 | 用户看到的主对象 | 用户能做的主操作 | 给客户端的核心数据 |
|---|---|---|---|
| 06 plan-task-graph | 计划图、节点状态、进度视图 | 批准/拒绝计划、改目标、看 diff、看缺口、下钻子计划 | `PlanView`、`ProgressView`、`PlanNodeView`、`SubPlanProjection`、`ImpactReport`、`AcceptanceBinding`；9 类计划事件 |
| 07 worker-delegation | Work 树（父/子）、交付物表、进度板、回执 | 父级控制族 `task_send/task_wait/task_interrupt/task_resume/task_status`；复核输出；撤销；认领/释放交付物 | Work 树（`ChildState`）、`PlanBoard`、`WorkReceipt`、交付物表；15 类委派事件 |
| 08 worker-runtime | Worker 阶段、回执、证据、partial | 取消（两阶段）、续跑、steer；审批由 approval-center 呈现 | `WorkerPhase`、`WorkerReceipt`、`PartialInfo`、`StartManifest`、8 类 `WorkerEvent` |
| 09 agent-profile-sdk | Profile 身份、解析报告、漂移、远端映射 | 查 `/profile why`、`profile diff`、P2 重新审批、弃用/退役提示 | `ProfilePin`、`ResolutionReport`、`ProfileDrift`、`WorkEventV2`/`WorkResultV2`、A2A 状态映射 |
| 10 work-scheduler | 优先级带、队列/ETA、暂停、occurrence、准入拒绝 | pin、deadline、pause/resume、run_now、`accept/abandon`、`/scheduler status|explain`、Unknown 对账 | `SchedulerView`、`AdmissionDecision`、`Occurrence`、`LaunchGrant`、`WorkSchedulingRef`；决策记录 |

一句话：06 管「计划是否合法、验收是否绑定」，07 管「谁归谁、谁在做什么」，08 管「一次 Worker 执行到了哪」，09 管「身份与授权是否漂移」，10 管「能不能开跑、排第几、何时被暂停」。五者各自有状态机和 revision，**没有统一的 UI 状态词表，也没有统一的客户端事件信封**（详见 §6）。

---

## 1. 模块 06 plan-task-graph

### 1.1 用户可见对象

| 对象 | 字段/取值 | 生命周期与状态机 | 行号 |
|---|---|---|---|
| `PlanTaskState` | `Planned, Ready, Running, WaitingInput, Submitted, Accepted, Rejected, Failed, Cancelled, Stale, Superseded`（11 值） | Worker/attempt 完成只写 `Submitted`；`Accepted/Rejected` 只由 `acceptance-gate` 写；终态不可原地改 | 06 D7 L200-202；枚举 L429-432 |
| `blocked` | 不持久化，由 `frontier` 计算并给原因 | 派生量，随前沿变化；不能当布尔存 | 06 D7 L203 |
| `Stale` | `Accepted` 遇证据/接口/定义变化 → 追加失效事件，投影为 `Stale`，旧 `AcceptanceBinding` 保留 | 不是质量判断，不能误当 `Rejected` | 06 D7 L204、L210 |
| `Superseded` | 修订删除/替换节点 → `Superseded { by_revision, by_task }` | 不可复活旧实例 | 06 D7 L205 |
| `WaitingInput` | 必须带结构化问题与「需要谁回答」 | 非终态 | 06 D7 L206 |
| `PlanView` | `graph_rev, graph_hash, approved, nodes, frontier, blocked` | 每次修订重算；审批绑定 `graph_hash` | L553-560 |
| `PlanNodeView` | `task_id, title, kind, status, blocked_reason, accountable, assigned_worker, budget_used_ratio, open_obligations` | `kind` 取值 deliverable/checkpoint/verify/merge/subplan/gate | L541-551 |
| `ProgressView` | `graph_rev, counts, frontier(≤K), running, blocked, last_accepted, latest_failure, open_unknowns, budget, stall_count, triggers` | 确定性投影，不写状态、不产生修订 | L516-528；D12 L253 |
| `EvidenceRef` | `evidence_id, artifact_id, artifact_version, locator, scope, source, observed_at_ms, status ∈ Current|Historical|Unknown` | 旧证据可保留历史，不能支持新产物版本验收 | L461-470；D6 L192 |
| `AcceptanceBinding` | `task_instance, revision, attempt_epoch, artifact_versions, criteria_hash, verifier, report_id, checked_at_ms, decision ∈ Accepted|Rejected|Unverified` | `Accepted` 必带；版本变化即失效 | L482-492；D6 L192 |
| `ImpactReport` | `graph_rev, must_reverify, reusable, unknown, stale_acceptances, blocked_frontier, reasons` | 影响集计算后展示「哪些要重验、哪些可复用」 | L505-513 |
| `SubPlanProjection` | `child_plan, objective_hash, exit_contract_hash, state_counts, frontier_len, accepted_artifacts, unknowns, budget_used_ratio, blockers, last_receipt_digest` | `detail=Summary|Contract|Drilldown`；`Drilldown` 需显式权限并审计，不返回 transcript | L562-573；D13 L261 |
| 计划双表示 | `PlanDocument`（叙述）+ `PlanGraph`（结构化）同修订生成、同 `graph_hash` 绑定 | `narrative` 有长度上限、不参与调度；执行语义只读结构化字段 | 06 D2 L153 |

### 1.2 用户可执行的操作

- **批准 / 拒绝计划、改目标**：接口表明确前台职责是「用户批准/拒绝/改目标；展示进度与缺口」（06 L693）。批准绑定 `graph_rev + graph_hash`；审批信封包含目标、硬约束、冻结验收、写域上限、预算上限、允许接口（06 D16 L285）。
- **看修订 diff**：`PlanDelta` 由 UI 渲染 diff（06 D8 L218）；UI 高亮 diff（06 D16 L288）。
- **force-accept**：只在超过修订预算时返回「当前合法修订 + degraded 标记」，不自动执行未审批的高风险变更（06 D8 L218）。前置：`max_revisions=8` 默认（06 D8 L215）。
- **下钻子计划**：`project_subplan(scope, detail)`；`Drilldown` 需显式权限并审计，返回节点与证据 locator，不返回 transcript（06 D13 L261）。v1 `max_depth=1`，Sub-PM 不能扩大写域/权限、不能自批 `Accepted`、不能再 spawn（06 D13 L261）。
- **确认规则**：改变审批信封（目标、约束、验收、写域、预算上限、关键接口）必须新修订并重新审批，旧批准自动失效（06 D16 L285）；高风险动作（删除/大范围写/新增权限）强制重新审批（06 D16 L288）。
- **并发/冲突**：修订按 `expected_graph_rev` CAS（06 D8 L215）。并行准入必须同时满足独立验收、写集两两不相交、跨分支接口冻结、并行收益大于协调成本、未超 `max_running`（默认 3）/`fanout_cap`/预算（06 D10 L231-236）；`Merge` 节点必须声明输入与合并产物，验收在组合版本上执行（06 D10 L237）。
- **审批不等于验收**：审批只影响执行授权，不产生 `Accepted`；`Accepted` 仍由验收 gate 产生（06 D16 L285、L288）。

### 1.3 前台必须遵守的硬规则

1. **双表示同时展示**：`narrative` 与结构化字段都要给用户看，不能只渲染 Markdown（06 D2 L153「UI 对比时同时展示两者」）。
2. **状态着色**：UI 用颜色区分「未验收/失效/失败」；`Unverified` 不映射为 `Accepted`，保持 `Submitted` 并显式标记（06 D7 L210）。
3. **diff 必须可读**：`PlanDelta` 由 UI 渲染 diff（06 D8 L218）；审批时 UI 高亮 diff（06 D16 L288）。
4. **进度视图不可裁**：上下文按 token 裁剪时，冻结验收、最新失败、当前版本、预算、待决问题**不可裁**（06 D12 L253）；UI 可另做展示文案，但 PM 输入只用投影；始终包含失败/未知，不隐藏（06 D12 L256）。
5. **父级视图有界**：默认只给子目标哈希、状态计数、前沿长度（≤3）、已接受产物及版本、未决义务/未知、预算、阻塞原因、最近回执摘要；下钻需权限+审计（06 D13 L261）。
6. **审批绑定哈希**：修订只改信封内执行细节可继续；一旦改信封必须新修订+重新审批（06 D16 L285）；不得用旧批准执行信封外变更，不得把 Markdown 当执行权威（06 L693）。
7. **plan-mode 只是展示**：`plan-mode` custom entry「只是展示状态」，作为 `PlanDocument` 的渲染/审批视图，「不作为权威」（06 L714）。
8. **JSON 规则**：所有计划 JSON 的规范化与哈希走 `kiana-json`；`graph_hash = sha256(canonical(PlanRevision 去掉运行时字段))`（06 D15 L277）。
9. **恢复语义**：tip 指向不存在修订或 `graph_hash` 不匹配 → fail-closed 标 `NeedsReconciliation`，不自动重放；迟到 Attempt 只记 `Historical`，不能覆盖当前 `Accepted`（06 L698）。

### 1.4 模块已写的 TUI/desktop/interactive 落地条目（原文摘录 + 行号）

- L153：「UI 对比时同时展示两者」。
- L210：「UI 用颜色区分“未验收/失效/失败”」。
- L218：「`PlanDelta` 由 UI 渲染 diff」。
- L256：「UI 层可另做展示文案，但 PM 输入只用投影」。
- L288：「信封字段固定、UI 高亮 diff」。
- L693（接口表整行）：「前台 assistant / TUI / RPC | `PlanView`、`PlanDocument` 渲染、diff、审批绑定 | 用户批准/拒绝/改目标；展示进度与缺口 | 用旧批准执行信封外变更；把 Markdown 当执行权威」。
- L714：「plan-mode custom entry：最后一个 entry 生效；只是展示状态」；「作为 `PlanDocument` 的渲染/审批视图，不作为权威」。

### 1.5 需推送给客户端的事件/快照字段

- **事件**（06 L696）：`PlanRevisionAppended`、`TaskAttemptStarted/Finished`、`TaskSubmitted`、`TaskAccepted/Rejected`、`TaskInvalidated`、`TaskSuperseded`、`ReplanSuggested`、`PlanApproved`、`SubPlanProjected`。事件走 Work 事件协议版本门控；写入前经 `kiana-json`；旧消费者忽略未知 type（06 L696）。
- **快照**：`PlanView`（L553-560）、`PlanNodeView`（L541-551）、`ProgressView`（L516-528）、`SubPlanProjection`（L562-573）、`ImpactReport`（L505-513）、`AcceptanceBinding`（L482-492）、`EvidenceRef`（L461-470）。
- **注意**：`ProgressView` 是确定性投影（06 D12 L253），客户端应把它当只读派生视图，不能回写。

### 1.6 与其他模块的 UI 矛盾/空白（摘要，详见 §6）

- 06 的 11 值 `PlanTaskState` 与 07/08/09/10 的状态词表均不同（C1）；`Verifying` 在 06 中不存在，但 09 的 A2A 映射会产生它（C1/C9）。
- 06 内部深度口径不一致：D9 默认 `max_depth=2`（L223），D13 又说 v1 `max_depth=1`（L261）（C4）。
- `PlanView` 不含队列/ETA/暂停，`SchedulerView` 不含计划节点（C10）；客户端必须自行 join，模块未定义一致性规则。
- 06 允许 UI 另做展示文案（L256），但没有文案表；只有 10 给了少量固定 UI 文案（C17）。

---

## 2. 模块 07 worker-delegation

### 2.1 用户可见对象

| 对象 | 字段/取值 | 生命周期与状态机 | 行号 |
|---|---|---|---|
| Work 树 | 父 Work + 子 Work；节点含 `seq, role, state` | 子 Work 默认不出现在用户 focus 列表，只在 `/work tree` 和父 Work 下展示；`/work use` 只允许 root | L161、L730-733 |
| `ChildState` | `Open, Running, Interrupted, Submitted, Accepted, Cancelled(CloseReason)`（6 值） | `Rejected/Unverified` 是回执/产物验收结果，不是 Work 状态 | L735-744 |
| `CloseReason` | `UserStop, ParentRevoke, GoalChanged, BudgetExhausted, Superseded`（5 值） | 撤销/关闭原因；`Interrupted` 非终态、可恢复 | L746-753；D9 L455-456 |
| `DelegationEnvelope` | 14 类必填：身份 5 件、role/depth、goal、constraints、scope、interfaces、context、permission、budget、acceptance、report_schema、deadline/compensation、plan_rights、children | 缺失即拒绝派工；未知字段进 `extra`，不参与权限/预算/验收判断 | L757-780；D2 L178-193 |
| `GateDecision` | `Deny{reasons}`, `AllowFlat{max_workers}`, `AllowSubPm{max_workers, min_estimated_savings}` | Sub-PM 准入默认拒绝，由可判定 gate 决定「不派/单 Worker/扁平并行/Sub-PM」 | L1047-1051；D3 L219、L234 |
| `PlanBoard` | `revision, entries(≤20 条/16KB), stalled_count` | revision CAS；入口白名单 8 类 `PlanPatch` | L899-903；L905-914 |
| 交付物表 | root Work header 唯一权威：标题、criteria、写范围、`blocked_by`、状态 `Pending/Ready/Claimed/Running/Submitted/Accepted/Rejected/Blocked/Cancelled`、owner、lease、artifact_version | 认领 CAS；lease 默认 10 分钟、心跳 60 秒 | D10 L492-493 |
| `ProgressBoard` | ≤20 条/16KB，revision CAS；条目 kind `Finding|Decision|Question|Blocker|Requirement|Status`，带证据引用与适用版本 | `available=false` 表示暂无结果，与空板区分 | D10 L495 |
| `WorkReceipt` | `receipt_id, contract_id, work_uid, run_id, attempt_epoch, base, status, claims, deliverables, unknowns, needs_input, usage, plan, compensation, supersedes` | `ReceiptStatus ∈ Completed|Partial|Failed|Cancelled|Interrupted`；`Completed` 只表示子级认为交付物齐了 | L927-945；D5 L308 |
| `ClaimKind` | `Verified, Given, ToLookUp, ToDerive, Guess` | `Guess` 不能当事实 | L947-953 |
| `Admission` | `Admit{receipt_id, coverage}`, `Reject{missing, stale, conflict, retryable}`, `Historical{reason}` | 回执准入；Submitted≠Accepted | L974-979；D5 L308-313 |
| 预算 | 多维：tokens/model_calls/tool_calls/turns/wall_clock_ms/cost_usd_micros；软阈值默认 80%，硬限 100%；Sub-PM 另有 max_workers/max_concurrent | 父级原子预留、终态退未用；预算耗尽 → `Cancelled{BudgetExhausted}` + `Partial`，不记 Failed | D8 L416-418 |
| 撤销/关闭 | `Revoke{contract_id, scope: Subtree|Leaf, reason, new_epoch}`；宽限期默认 10s；epoch fencing | 先增 epoch、取消 token、撤 capability、清待审批 → 10s 内交 Partial → 强制终止并合成 Partial → 补偿 → `Cancelled{reason}`；晚到回执标 superseded | D9 L454-456 |

### 2.2 用户可执行的操作

- **父级控制族**（07 D13 L624）：`task_send`（向同一子 Work/Run 追加指导/追问，保留上下文）、`task_wait`（可选阻塞等待，带超时，替代轮询）、`task_interrupt`（取消当前 Run、清待审批、保留 Work 记录）、`task_resume`（同一 Work 新 Run，仅在可恢复且 epoch 当前时）、`task_status`（只读状态/用量）。Worker 无控制族；Sub-PM 只能对其 depth 2 子 Work 使用，不能 resume 已撤销/已验收的 Work（07 D13 L624）。
- **父级复核输出**（07 D13 L625）：`Continue`、`RequestEvidence`、`RequestChange`、`Replan`、`Revoke`、`Reassign`。复核是建议权，不是最终裁决权（07 D5 L312）。
- **续派 vs 重派**（07 D13 L626-628）：同一交付物修正/补证、base 兼容、未撤销、epoch 当前 → 同一 Work 新 Run；目标/范围/接口/验收变化或 base 关键失效 → 新 Work/新 contract/新 epoch，旧结果只作历史。父级必须记录选择理由。
- **撤销**：`Revoke` 带 `scope: Subtree|Leaf` 与 `reason`，10s 宽限后强制终止并产 Partial（07 D9 L455）；关闭原因见 L456。
- **认领交付物**：`claim_deliverable` 事务内 CAS：交付物必须 Ready、依赖全部 Accepted/满足、写范围无冲突、owner 为空或租约过期；成功写 owner + lease（默认 10 分钟/心跳 60 秒）（07 D10 L493）。
- **审阅进度板**：父级按需读板，不轮询；要细节按 evidence ref 拉小段，不读子级 transcript；需要解释时发 `task_send`，不自己接管（07 D10 L496）。
- **确认/权限**：子级权限只能收窄；审批按 Run 绑定（`ApprovalBinding` 含 work_uid/work_id/run_id/profile_hash/contract_id…）（07 D7 L383）；子级权限不足只能发 `NeedsPermission { action, reason, scope }` 给父级/审批中心（07 D7 L384）；Sub-PM 代批被明确否决（07 D7 L410）。
- **并发/冲突**：同一可写路径同一时刻只允许一个写者（08 D5 L155，跨模块约束）；root 并发最多 3（默认）、每 Sub-PM 直接子 Work 最多 4、root 总子 Work 最多 8、同一 root 派工链最多 12 次请求（07 D6 L349）；depth 常量 PM=0/SUB_PM=1/WORKER=2，`max_sub_pm_layers=1`（07 D6 L344）。
- **是否需确认**：撤销、重派、契约变更（`ContractChangeRequest` L916-923）需要父级/用户确认；`task_interrupt` 保留记录但清待审批（07 D13 L624）。

### 2.3 前台必须遵守的硬规则

1. **UI 不拥有委派逻辑**：「不负责 UI；TUI/desktop/RPC 只消费 Work 树、进度板、回执摘要和撤销事件。」（07 L24）。
2. **子 Work 不进 focus 列表**：只在 `/work tree` 和父 Work 下展示；`/work use` 只允许 root（07 L161）。
3. **父级只读视图**：receipt + board + deliverable 状态；不读子级 transcript（07 D10 L496、D13 L625）；「UI 只展示父级视图（可展开树）」（07 L1235）。
4. **提交不等于接受**：子级最多 `Submitted`；`Accepted/Rejected/Unverified` 只由独立验收门给出；子级没有 `accept` 工具（07 D5 L308-313）。
5. **回执不是答复**：「子级无用户通道；父级综合并对外；回执不是答复」（07 L1235）；子级不能直接对用户答复（07 D13 L629）。
6. **进度板有界**：20 条/16KB、revision CAS；阻塞/冲突/需决策优先保留；`available=false` 与空板区分（07 D10 L495）。
7. **撤销/关闭语义**：显式取消 → 终态 `Cancelled`；宿主关闭/等待输入/审批 → 非终态 `Interrupted`（可恢复），不冒充失败（07 D9 L456）；`HostShutdown` 时标 `Interrupted{resumable:true}`（07 D9 L459）。
8. **审批不继承**：子级不能复用父审批；审批按 Run 绑定，子级被拒不能转交父级重试（07 D7 L377、L383-384）。
9. **预算与失败区分**：预算耗尽 → `Cancelled{BudgetExhausted}` + `Partial`，不记 Failed（07 D8 L418）。

### 2.4 模块已写的 TUI/desktop/interactive 落地条目（原文摘录 + 行号）

- L24：「不负责 UI；TUI/desktop/RPC 只消费 Work 树、进度板、回执摘要和撤销事件。」
- L161：「子 Work 默认不出现在用户 focus 列表，只在 `/work tree` 和父 Work 下展示；`owner_conversation_id` 继承 root；`/work use` 只允许 root」。
- L1119：「等 CLI/desktop/RPC 需要共享 schema 时，再把纯类型抽到 `kiana-delegation-types`（不在 v1）」。
- L1235：「子级无用户通道；父级综合并对外；回执不是答复；UI 只展示父级视图（可展开树）。」

### 2.5 需推送给客户端的事件/快照字段

- **事件**（07 L1057-1069，均带 `parent_work_uid/contract_id/epoch`）：`DelegationRequested`、`DelegationDenied`、`DelegationCreated`、`ChildRunStarted/Finished`、`PlanPatchApplied`、`PlanReviewRequested`、`ReceiptSubmitted`、`ReceiptRejected`、`DeliverableClaimed/Released/Blocked`、`ContractChangeRequested`、`DelegationRevoked`、`GoalChanged`、`BudgetReserved/Refunded/Exhausted`。
- **快照**：Work 树节点（`seq, role, state`，L730-733）、`PlanBoard`（L899-903）、交付物表（D10 L492）、`ProgressBoard`（D10 L495）、`WorkReceipt`（L927-943）、`GateDecision`（L1047-1051）、`Admission`（L974-979）。

### 2.6 与其他模块的 UI 矛盾/空白（摘要，详见 §6）

- `CloseReason` 枚举只有 5 值（L746-753），但 D9 正文要求 `HostShutdown`（L456）；客户端无法从枚举区分宿主关闭（C1）。
- 07 明确「不负责 UI」（L24），却定义了 Work 树/板/回执的消费方式，没有屏幕、导航、空态、错误态规格（C13/G1）。
- 07 的 `ChildState` 与 06 `PlanTaskState`、08 `WorkerPhase`、10 `OccurrenceState` 并存（C1）；`Submitted`/`Completed`/`Settled` 都像「完成」但不是同一件事（C3）。
- 07 的 `WorkReceipt` 与 08 的 `WorkerReceipt` 字段重叠，09 又裁定复用 07 回执（09 L1138），客户端不知道消费哪一份（C6）。

---

## 3. 模块 08 worker-runtime

### 3.1 用户可见对象

| 对象 | 字段/取值 | 生命周期与状态机 | 行号 |
|---|---|---|---|
| `WorkerPhase` | `Queued, Starting, Running, WaitingApproval, Cancelling, Salvaging, Terminal` | 终态 `Success|Failed|TimedOut|Cancelled|Interrupted`，附 `reason, resumable, partial` | 08 D9 L187 |
| `WorkerReceipt` | `schema_version, work, run, contract_sha256, profile_hash, terminal, conclusion, claims, unknowns, stale_facts, artifacts, partial, permission_echo, usage, started_at_ms, finished_at_ms` | 终态统一写回执；非成功终态不是空字符串 | L428-445；D9 L187 |
| `Claim` | `text, evidence, confidence, verification ∈ VerifiedByEvidence|Unverified` | 成功断言至少一条证据，或标 Unverified | L447-452 |
| `ArtifactRef` | `locator, sha256, kind ∈ Patch|File|Report|TestLog, version` | 内容哈希优先；旧版本不能替换新版本 | L454-459 |
| `PartialInfo` | `reason ∈ Timeout|Cancel|Crash|Budget|ToolFailure, completed_steps, missing, salvage` | partial 是一等结果；默认缺失项为空才可 Passed | L461-466；D11 L203 |
| `StartManifest` | `contract_sha256, profile_hash, tool_table, permission, context_policy, git_baseline, fact_states, manifest_sha256` | 启动时物化；Manifest 记录实际生效项 | L411-420 |
| `FactState` | `Fresh | Stale | Unknown` + `VersionAnchor` | turn 边界与工具后检查；失效注入数据注释 + SteerMessage，不杀 Worker | D8 L179 |
| 内置 Profile | `researcher`（只读、默认禁网、可并行）、`implementer`（可写授权路径、单写者）、`tester`、`reviewer`（只读、独立上下文）、`general-purpose` | 同一可写路径同一时刻一个写者；租约 TTL，Run 终态释放 | D5 L155 |
| 通知 | 固定携带 `work_uid/work_id/run_id/profile_hash/terminal/reason/artifact_locators`，不携带原始输出 | 消息边界或 turn 结束投递 | D9 L187 |
| 审计 | 第一层 append-only 轨迹；第二层 `WorkerReceipt` | PM 只拿回执与证据指针；证据按 locator + hash 按需取，hash 不符失败关闭 | D10 L195 |

### 3.2 用户可执行的操作

- **取消**：两阶段——先停止新工具、允许当前工具在短 grace 内完成并记录；再中断并抢救（08 D9 L187）。取消沿 `CancellationToken` 传递（08 接口表 L588）。
- **续跑**：`resume`（WorkerRuntime trait 成员，L477-491）；续跑使用 return view（回执 + 未完成项 + 环境差异 + 未决事实），不重放全部对话（08 D11 L203）。
- **Profile 变更后重启**：显式 `restart_as_new_run`，旧 Run 保留并标 `superseded`；续跑 hash 漂移在写账本前拒绝（08 D4 L147、L150）。
- **审批**：本模块只发 `ApprovalRequest` 并严格执行答复；何时问、问谁、如何展示由 `approval-center` 决定（08 L26）。headless 审批失败关闭（08 D6? L163「headless 审批失败关闭」；D9 同）。
- **Steer / 事实失效**：`FactStale` 后给 Worker 一条 `SteerMessage`，Worker 可继续，但回执必须列 `stale_facts` 与 `unknowns`（08 D8 L179）。
- **并发/冲突**：单写者租约；同路径同一时刻一个写者（08 D5 L155）；取消/超时走 salvage，不硬杀（08 D11 L201-203）。
- **是否需确认**：审批由 approval-center 负责（08 L26）；本模块不定义确认 UI。

### 3.3 前台必须遵守的硬规则

1. **审批展示不归 Worker Runtime**：「不负责审批策略与交互：`approval-center` 决定何时问、问谁、如何展示；本模块发起 `ApprovalRequest` 并严格执行答复（含 headless 失败关闭）。」（08 L26）。
2. **事件走端口，不直连父 UI**：「审批与事件走端口而不是父 UI 直连」（08 L126）。
3. **断开≠取消**：「客户端断开（disconnect）只影响前台订阅，不取消已受理的后台 Run；事件继续落账，重连按 seq 重放」（08 D9 L187）；代码注释「Disconnect, // 前台订阅断开；后台 Run 默认不取消」（08 L331）。
4. **通知字段固定**：「通知固定携带 `work_uid/work_id/run_id/profile_hash/terminal/reason/artifact_locators`，不携带原始输出」（08 D9 L187）。
5. **事实三态**：`Fresh/Stale/Unknown`；回执必须列 `stale_facts` 与 `unknowns`；旧 Worker 迟到回执只能作为历史，不覆盖当前 Work 状态（08 D8 L179）。
6. **回执是不可信数据**：PM 看到的是带 provenance envelope 的不可信数据，不是 system；证据正文按 locator + 期望 hash 按需取，hash 不符失败关闭（08 D10 L195）。
7. **partial 必须显式**：`partial=true` 可交验收，但默认「缺失项为空」才可 Passed；回执附 missing 清单（08 D11 L203）。
8. **终态只发一次**：终态统一清理（释放写者租约、撤销临时凭据、停止子进程、按需保留隔离工作区并产出 patch/diff locator，不自动合并）（08 D9 L187）；接口表要求 Terminal 只发一次（08 L580）。
9. **LocalSet / 取消硬约束**：接口表「取消沿链传递；不用轮询/超时替代取消；LocalSet 单线程约束不变」（08 L588）。
10. **默认能力收紧**：网络默认 Deny、写必须合同显式列路径、headless 审批失败关闭、默认 `delegation.allowed=false`（08 D6 L163）。

### 3.4 模块已写的 TUI/desktop/interactive 落地条目（原文摘录 + 行号）

- L26：「不负责审批策略与交互：`approval-center` 决定何时问、问谁、如何展示；本模块发起 `ApprovalRequest` 并严格执行答复（含 headless 失败关闭）。」
- L126：「审批与事件走端口而不是父 UI 直连。」
- L187：「客户端断开（disconnect）只影响前台订阅，不取消已受理的后台 Run；事件继续落账，重连按 seq 重放」；「通知固定携带 `work_uid/work_id/run_id/profile_hash/terminal/reason/artifact_locators`，不携带原始输出」。
- L331：「Disconnect,  // 前台订阅断开；后台 Run 默认不取消」。
- L615（P0 清单）：「通知补 Work 身份」。

### 3.5 需推送给客户端的事件/快照字段

- **`WorkerEvent`**（08 L501-510）：`Started { manifest_sha256 }`、`TurnStarted { turn }`、`ToolFinished { tool, evidence, status }`、`FactStale { facts, checked_at_ms }`、`ApprovalRequested { request_id, tool }`、`BudgetWarning { used, limit, kind }`、`Salvaged { partial }`、`Terminal { receipt }`。
- **`WorkerHandle`**（L494-499）：`run, work, profile_hash, events: broadcast::Receiver<WorkerEvent>`。
- **快照**：`WorkerReceipt`（L428-445）、`StartManifest`（L411-420）、`PartialInfo`（L461-466）、`ArtifactRef`（L454-459）。
- **注意**：`WorkerEvent` 是进程内 `tokio::sync::broadcast`，不是可跨进程/跨语言的客户端协议；模块未定义序列化信封（§6 C11）。

### 3.6 与其他模块的 UI 矛盾/空白（摘要，详见 §6）

- `WaitingApproval`（08 D9 L187）与 09 `AwaitingInput(Auth)`（09 L739）、07 `NeedsPermission`（07 L384）是三套「等审批」表达；10 又说审批等待不是优先级带（10 D2 L209）（C2）。
- `WorkerEvent` 是 broadcast，而 06/07/09/10 的事件都带账本 seq；客户端无法用同一套重放/去重逻辑处理（C11）。
- 08 定义 `WorkerReceipt`，07 定义 `WorkReceipt`，09 裁定复用 07（09 L1138）；三份字段不一致（C6）。
- 08 的通知投递时机（消息边界/turn 结束，D9 L187）与 10 的 human-attention「只发事件，不投递」（10 L1287）、07 的异步复核通知（D13 L625）没有统一策略（C9）。

---

## 4. 模块 09 agent-profile-sdk

### 4.1 用户可见对象

| 对象 | 字段/取值 | 生命周期与状态机 | 行号 |
|---|---|---|---|
| `ProfilePin` | `profile_id, revision, profile_hash, hash_schema, snapshot_ref` | 写入 WorkRequestV2、RunRecord、ApprovalBinding；在途 Run 永不修改 pin | L898-904；D2 L214；L173 |
| 身份 | `(id, revision, profile_hash)`；`name` 只是别名/展示 | 改名触发 P1；对外承诺「alias 是查询，pin 是身份」 | D6 L484、L499；L173 |
| `ProfileLifecycle` | `Active, Deprecated{since, replacement, grace_until}, Retired{since}` | Deprecated 新派发警告（策略可拒绝）；Retired 新派发拒绝；已 pinned Run 在 grace 内可收尾 | L476-481；D2 L217；D6 L483 |
| `ResolutionReport` | `requested, resolved, source, shadowed: Vec<ShadowedProfile>, warnings, lifecycle` | 解析结果；TUI/RPC 显示 + `/profile why <name>` | D6 L485 |
| `ProfileDrift` | `from, to, class, field_deltas, requires_reapproval` | P2 在安全边界停止旧 Run，标 `Interrupted/Superseded`，不标 failed | D2 L214 |
| 漂移分级 P0–P3 | P0 外观（哈希不变）；P1 行为非授权（哈希变，在途 pin，不重审批）；P2 授权/安全（安全边界停，新 Run + 重审批）；P3 身份/退役（不可解析） | P2 仅放宽/新增/权限/隔离/策略需重审批；纯收窄新 Run 但免重审批 | D2 L207-212、L215 |
| 能力 | `CapabilityDescriptor`；MCP `tools/list_changed` → 去抖/限流后重新 `tools/list` → 失效联动；未知能力派发前 `CapabilityUnavailable` | fail-closed，不回退同名/最新 | D7 L510、L532-534 |
| `WorkRequestV2` | `envelope, objective, done_when, constraints, scope, acceptance_criteria(冻结 ≤20), output_contract, input_refs, cancel_scope` | 结果永远不是授权 | L948-958；D3 L242 |
| `WorkResultV2` | `protocol, work_uid, run_id, call_id, terminal, receipt, conclusion, evidence, produced_against, unknowns, acceptance_report, usage, profile_pin, started_at_ms, finished_at_ms, non_authoritative` | `non_authoritative` 恒 true；回执复用 07 | L969-986；L1138 |
| `OrchestrationPolicy` | `Sequential`, `Parallel{max_parallel}`, `Dag`, `ReviewLoop{max_rounds, producer_not_verifier}`, `Dynamic(DynamicEnvelope)` | 是 06 `PlanRevision` 的字段，不新建 Plan 对象；DAG/ReviewLoop/Dynamic opt-in | D9 L631-646、L670；L1053-1085 |
| A2A 映射 | `SUBMITTED/WORKING → Running`；`INPUT_REQUIRED → AwaitingInput(UserInput)`；`AUTH_REQUIRED → AwaitingInput(Auth)`；`COMPLETED → Verifying/Submitted`；`FAILED/REJECTED → Failed`；`CANCELED → Cancelled`；`UNSPECIFIED → ProtocolError` | 远端结果绝不直接 Accepted | D10 L735-743 |

### 4.2 用户可执行的操作

- **查解析报告**：`ResolutionReport` 在 TUI/RPC 显示；`/profile why <name>` 解释为什么解析到这个定义（09 D6 L485）。
- **看变更差异**：`profile diff` 显示变更（09 D6 L550，原文「`profile diff` 显示变更」）。
- **P2 重新审批**：P2 后旧审批自动 `Stale`，新 Run 需要新审批；纯收窄不要求重审批但必须新 Run，旧审批不得复用（09 D2 L215）。
- **弃用/退役处理**：Deprecated 需 `allow_deprecated=true`（策略可拒绝）；Retired 新派发拒绝，pinned Run 在 grace 内可收尾（09 D2 L217；D6 L483）。
- **别名解析**：`latest`/`default` 只允许在「创建新 Work」时解析一次，resume 永不重新解析（09 D6 L484）。
- **远端入站**：Kiana 作为 A2A server 时，把远端请求转本地 Work，返回 `Submitted/Verifying` 而不是 `COMPLETED=Accepted`；本地验收后再更新 A2A 状态；不接受远端直接写本地账本（09 D10 L747）。
- **确认规则**：P2 重审批只覆盖受影响的授权面（`ApprovalBinding` 含 profile_pin/tool_call_id/args_digest/resource_scope/policy_version）（09 D2 L215）；P0 不改哈希（09 D2 L209）。
- **并发/冲突**：一个 Work 至多一个非终态顶层 Run；并行 attempt 用 child run，独立交付/Sub-PM 用 child Work（09 D12 L823）；resume 只允许同 pin + snapshot 可用，或 Rebase 新 Run + `supersedes=old_run_id`（09 D12 L819-821）。

### 4.3 前台必须遵守的硬规则

1. **解析报告必须可见**：`ResolutionReport` 在 TUI/RPC 显示；`/profile why` 解释（09 D6 L485）；UI 默认显示解析后的名字与 revision（09 D6 L498）。
2. **身份显示规范**：错误信息/文档统一 `id@revision#hash`；`name` 只是别名（09 D6 L499）。
3. **漂移不冒充失败**：P1/P2 只影响新 Run；P2 旧 Run 在安全边界停止，标 `Interrupted/Superseded`，不标 failed（09 D2 L214）；需要重审批的必须明确提示（09 D2 L215）。
4. **退役状态必须提示**：Deprecated 新派发警告，Retired 新派发拒绝（09 D2 L217；D6 L483）。
5. **COMPLETED 不是 Accepted**：A2A `COMPLETED` 映射 `Verifying/Submitted`，必须本地验收，绝不直接 Accepted（09 D10 L740）。
6. **事件只用于进度**：事件可能丢；终态 + 账本对账；`GetRun` 返回 `last_seq/terminal`；事件不作为验收依据（09 L338）。
7. **UI 外观不进哈希**：UI 颜色/图标被排除在 profile 哈希之外（09 D5 L436）；UI 可自由渲染，但不得把颜色/图标当行为差异。
8. **审批 UI 不在本模块**：「不在本模块实现具体 Worker 执行循环、审批 UI、调度策略；只提供类型/校验/契约。」（09 L1196）；approval-center 负责审批 UI（09 L27）。
9. **协议复用**：`kiana-work-protocol` 可被 CLI/RPC/evals/第三方 SDK 复用（09 L777）；所有规范 JSON 走 `kiana-json`（09 D5 L433）。

### 4.4 模块已写的 TUI/desktop/interactive 落地条目（原文摘录 + 行号）

- L485：「解析报告：`ResolutionReport { requested, resolved, source, shadowed: Vec<ShadowedProfile>, warnings, lifecycle }`；TUI/RPC 显示；`/profile why <name>` 解释为什么解析到这个定义。」
- L498：「UI 默认显示解析后的名字与 revision。」
- L499：「`/profile why` 解释。」
- L550：「`profile diff` 显示变更」。
- L436：「排除：secret 值（只存名称/引用）、时间戳、解析耗时、UI 颜色/图标、非授权 `extensions`、运行时预算…」。
- L27（接口表）：「approval-center（04） | 审批 UI、权限判定、审批记录」。
- L715：「A2A card.version 是字符串，仅展示」。
- L777：「…可被 CLI/RPC/evals/第三方 SDK 复用。」
- L1196：「不在本模块实现具体 Worker 执行循环、审批 UI、调度策略；只提供类型/校验/契约。」

### 4.5 需推送给客户端的事件/快照字段

- **`WorkEventV2`**（09 L960-967）：`seq, at_ms, run_id, call_id, stream_id, kind`。
- **`WorkResultV2`**（L969-986）：见上表；`non_authoritative` 恒 true。
- **快照**：`ProfilePin`（L898-904）、`ResolutionReport`（D6 L485）、`ProfileDrift`（D2 L214）、`ProfileLifecycle`（L476-481）、`WorkRequestV2`（L948-958）、A2A 状态映射表（L735-743）。
- **对账**：`GetRun` 返回 `last_seq/terminal`（09 L338）。

### 4.6 与其他模块的 UI 矛盾/空白（摘要，详见 §6）

- 09 引入 `Verifying` 与 `AwaitingInput(Auth)` 两个状态，06/07/08/10 都没有对应值；客户端需要新映射（C1/C2）。
- 09 的 `kind` 有 `Remote/Verifier/HumanGate`（D6 L486），07 的 `role` 只有 `Worker|SubPm`，06 的节点 `kind` 又是另一套；实体类型不统一（C1）。
- 09 说回执复用 07（L1138），但 08 有自己的 `WorkerReceipt`；客户端要合并三份字段（C6）。
- 审批 UI 明确归 approval-center（09 L27、L1196），该模块不在 06–10 范围，审批交互契约是空白（C12）。

---

## 5. 模块 10 work-scheduler

### 5.1 用户可见对象

| 对象 | 字段/取值 | 生命周期与状态机 | 行号 |
|---|---|---|---|
| `PriorityBand` | `Interactive, UserPinned, Normal, Scheduled, BestEffort` | Interactive 只由前台回合产生、不可被抢占；UserPinned 最多 3；审批等待不是带 | D2 L199-205；L222；L863-869 |
| 优先级信号 | 用户可设 `deadline_ms`（最多提升一带，不能到 Interactive）；PM `PmUrgency` 只用于同带内 +1 子级 | 带外提升写 `SchedulerDecisionRecord` 可审计 | D2 L207-210 |
| `SchedulerView` | `work_uid, lane, band, queue_position, eta, paused, active_run_id, last_occurrence_seq, scheduler_epoch` | 查询视图；band/队列/ETA/容量**不写入 Work header** | L911-921；L1267 |
| `WorkSchedulingRef` | `schema(3), trigger_ids, active_lane_id, last_occurrence_seq, last_launch_id, pause, scheduling_revision` | `pause` 必须在 Work header 可见；调度器通过 `set_run_control` 写 | L1256-1264；L1268 |
| `Occurrence` | `occurrence_id, trigger_id, work_uid, lane, seq, scheduled_for_ms, fired_at_ms, source, dedupe_key, input_digest, state, merged_event_ids, launch, attempt, catch_up, terminal_at_ms, version` | 每 lane 单调 seq；occurrence 只产生一个 launch；launch 只对应一个 Run | L983-1001；D9 L490 |
| `OccurrenceState` | `Pending, Ready, Launching, Running{run_id}, Settled{run_id,outcome}, Skipped{reason}, Missed{reason}, Unknown{reason,evidence_digest}, Canceled{by}`（9 值） | 状态机 + 幂等键 + intent 先于 dispatch + settle CAS | L1010-1020；D11 L560-572 |
| `AdmissionDecision` | `Admit`, `PartiallyAdmit`, `Degrade`, `Queue{ticket,position,eta,expires_at_ms}`, `Reject{reason,retry_after_ms,detail}` | Admit→Degrade→Queue→Reject；拒绝给可执行选项 | L1062-1088；D6 L349-354、L374 |
| `EtaBucket` | `Immediate, Short, Medium, Long, Unknown` | UI 不显示倒计时承诺 | L1090-1096；D6 L375 |
| `RejectReason` | `QuotaExceeded, MemoryHardLimit, PoolUnavailable, QueueFull, DeadlineUnreachable, WorkNotRunnable, ParallelUnsupported, CapabilityDenied, SchedulerNotLeader` | 拒绝原因必须可转述 | L1098-1108 |
| `DegradeAction` | `ReduceWorkers{to}`, `DelayPrefetch`, `LowerModelClass{to}` | 只允许不改变验收契约的降级；改模型档需契约允许 | L1110-1114；D6 L373 |
| `LaunchGrant` | `grant_id, scheduler_epoch, work_uid, lane, occurrence_id, run_template_digest, owner_epoch, fence, executor, lease_expires_at_ms, idempotency_key, granted_at_ms` | 无 grant 不得启动；旧 epoch/owner 必须拒绝 | L1116-1129；D14 L695 |
| `QueueTicket` | `ticket_id, band, enqueued_at_ms, …` | 队列 64、每 Work pending 1；交互 5s、后台 15min 上限 | L1131-1136；D6 L356-358 |
| 暂停 | `PauseRequest`/`PauseRef`/`PauseReason`；安全点暂停/resume | 恢复前重新校验事实与工作区；审批等待保持 owner lease 心跳、不占 executor 槽 | D7 L388-413；D14 L714 |
| `TriggerAction` | `AppendRun`（默认）, `CreateWork`（显式）, `FactRefresh`（受限只读 Job） | 一次触发只产生一个 occurrence | D9 L483-490 |
| 重叠策略 | `Skip`, `Coalesce`（默认）, `Queue{max_pending}`, `Replace` | 同一 `(work_uid, lane_id)` 串行；Replace 只对 Refresh 且先 checkpoint | D10 L520-525 |
| 决策记录 | `SchedulerDecisionRecord` + explain | 按 Work 审计；`/scheduler explain` | D16 L778-782；L1334 |

### 5.2 用户可执行的操作

- **pin**：最多 3 个 `UserPinned`，超出需先取消一个；`Interactive` 不允许 pin，只由前台回合产生（10 D2 L222）。
- **deadline_ms**：进入 `deadline_window` 最多提升一个带，不能提升到 `Interactive`；到期未完成记 `DeadlineMissed`，不无限插队（10 D2 L207、L223）。
- **pause / resume**：`set_run_control(work_uid, lane, pause|resume, expected_epoch, expected_revision)`（10 D14 L703）；暂停只在安全点，不在工具执行中途（10 禁止事项 L1316）；恢复前重新校验事实/workspace（D7 L407-413）。
- **run_now**：创建 `source=Manual, extra=true` 的 occurrence，不推进周期、不消耗 `max_runs`/周期预算；若 lane 空闲按交互/用户 pin 带立即准入；若已有 Run 返回 `AlreadyRunning{run_id, can_interrupt}`，由用户显式选择「排队/打断」（10 D10 L526-529）。
- **`/scheduler status|explain`**（10 L1370）：查看调度视图与拒绝/降级原因；决策记录可按 Work 审计（D16 L778-782）。
- **显式 accept / abandon**：验收慢、Work 额度被占用时，用户可显式 `accept`/`abandon`；额度满时 UI 提示哪些 Work 在等验收（10 D16 L800）。
- **Unknown 对账**：UI 显示「可能已执行，需要确认」，给出 run 证据与对账按钮（10 D11 L592）。
- **配置触发器**：`TriggerAction` 必须显式选 `AppendRun`/`CreateWork`/`FactRefresh`（10 D9 L483-487）；重叠策略每触发器可选（D10 L520-524）。
- **确认规则**：`Replace` 先 checkpoint、旧 Run 产物归档（D10 L524）；`AlreadyRunning` 由用户显式选择（D10 L528）；epoch 变化后旧审批作废，UI 明确提示「需要重新确认」（D14 L729）。
- **并发/冲突**：同一 `(work_uid, lane_id)` 串行，lane 之间可并行（10 D15 L743-744）；v1 默认 `max_workers_per_work=1`，授权后默认 3，只读研究最多 5，Sub-PM 深度最多 2（10 D15 L745）；ledger 未支持 lane 前，需要并行返回 `Reject{ParallelUnsupported}` 或 `Degrade{allowed_workers=1}`，不假装并行（10 D15 L746-749）。

### 5.3 前台必须遵守的硬规则

1. **不显示倒计时承诺**：ETA 误差大，标注 `Unknown` 比假精度好；UI 不显示倒计时承诺（10 D6 L375）。
2. **拒绝要给可执行选项**：队列满时交互请求优先抢占后台；拒绝时给出可执行选项，而不是只报错（10 D6 L374）。
3. **合并次数可见**：`Coalesce` 时 UI 显示被合并的次数（10 D10 L542）。
4. **Unknown 必须人工对账**：UI 显示「可能已执行，需要确认」，给出 run 证据与对账按钮（10 D11 L592）。
5. **补跑标签**：catch-up occurrence 标 `catch_up=true`，预算按一次计；用户可见「补跑」标签（10 D12 L617）；`Window` 策略显示补跑次数（10 D12 L629）。
6. **审批等待不是优先级**：`AwaitingApproval` 不占 executor 槽；批准后原带 + `ApprovalResume` 提升（10 D2 L209）；审批在 epoch 变化后作废，UI 明确提示「需要重新确认」（10 D14 L729）。
7. **accepted ≠ started**：不能把 accepted 当 started，否则用户以为任务已在跑、实际还在排队（10 D14 L737）；对外 API 返回 `Accepted{occurrence_id}` 后立即返回，`started{run_id}` 通过事件/查询获得（10 D14 L705）。
8. **等待验收不是完成**：额度满时 UI 提示哪些 Work 在等验收；用户可显式 `accept`/`abandon`（10 D16 L800）。
9. **并行不假装**：ledger 未支持 lane 前返回 `ParallelUnsupported` 或 `Degrade{allowed_workers=1}`（10 D15 L746-749）。
10. **调度状态不入 Work header**：`band`、队列位置、ETA、容量通过 `SchedulerView` 查询，避免双写（10 L1267）；`pause` 必须在 Work header 可见（10 L1268）。
11. **禁止项**：PM 直接 dispatch/begin_run；Runtime 无 grant 启动；调度器直接改 Work `state`/`active_run_id`/acceptance；预算未 reserve 就 dispatch；工具执行中途 pause/preempt；用「judge 说完成」代替 `AcceptanceDecision` 释放 Work 额度（10 L1312-1317）。
12. **JSON 规则**：所有落盘 JSON 走 `kiana-json`（10 L843）。

### 5.4 模块已写的 TUI/desktop/interactive 落地条目（原文摘录 + 行号）

- L375：「ETA 误差大：标注 `Unknown` 比给假精度好；UI 不显示倒计时承诺。」
- L542：「Coalesce 会丢失每个时间片的独立结果：需要逐片结果的触发器显式设为 `Queue`/`Once + Window`；UI 显示被合并的次数。」
- L592：「`Unknown` 需要人工，产品上不完美：UI 显示“可能已执行，需要确认”，给出 run 证据与对账按钮；这是诚实的最低成本。」
- L617：「catch-up 的 occurrence 标记 `catch_up=true`，预算按一次计，不按错过次数计；用户可见“补跑”标签。」
- L629：「用户可能希望每次日报都补：把策略开放为 `Window`，并显示补跑次数；默认仍保守。」
- L715：「首版只支持单机单进程派发；跨进程/桌面 sidecar 只作为 P2，通过同一 scheduler 文档 + owner 进程 dispatch 端口扩展。」
- L728：「…重启后按 D12 补跑。桌面端可用前台进程的 timer 作为 fallback，但不得在未持锁时派发。」
- L729：「审批在 epoch 变化后作废：用户体验差，但比旧审批放行到新 Run 安全；UI 明确提示“需要重新确认”。」
- L800：「验收可能很慢，Work 额度被长期占用：验收模块应有 SLA；用户可显式 `accept`/`abandon`；额度满时 UI 提示哪些 Work 在等验收。」
- L1339：「调度器必须能在没有 TUI/会话的情况下运行（未来 daemon、host、测试）」。
- L1370：「`crates/kiana-interactive/.../commands/`：`/work pause|resume|pin|run-now`、`/scheduler status|explain`。」

### 5.5 需推送给客户端的事件/快照字段

- **快照**：`SchedulerView`（L911-921）、`Occurrence`（L983-1001）、`OccurrenceState`（L1010-1020）、`LaunchIntent`/`LaunchPhase`（L1022-1038）、`AdmissionDecision`（L1062-1088）、`EtaBucket`（L1090-1096）、`RejectReason`（L1098-1108）、`DegradeAction`（L1110-1114）、`LaunchGrant`（L1116-1129）、`QueueTicket`（L1131-1136）、`WorkSchedulingRef`（L1256-1264）。
- **事件**：`TriggerMissed`、`WorkRejected`、`WorkPaused`、`UnknownOccurrence` → human-attention（10 L1287，只发事件不投递）；账本侧 `RunTerminal{run_id,outcome,usage}`、`OwnerChanged{work_uid,epoch}`、`ApprovalExpired`（10 L1276）。
- **决策日志**：`SchedulerDecisionRecord` + explain（10 D16 L778-782），可按 Work 审计（10 D2 L210）。
- **注意**：调度器只发布事件、不负责投递（10 L30、L1287）；谁推送客户端未定义（C9）。

### 5.6 与其他模块的 UI 矛盾/空白（摘要，详见 §6）

- `OccurrenceState` 9 值自成一套，与 06/07/08/09 状态并存（C1）；`Settled` 与 `Accepted`/`Submitted` 的关系未定义（C3）。
- 10 D15 的 worker/depth 上限（L745）与 06 D9 L223、06 D13 L261、07 D6 L344/L349 数值口径不一致（C4）。
- 10 说审批等待不是带（D2 L209），但 08 有 `WaitingApproval`、09 有 `AwaitingInput(Auth)`、07 有 `NeedsPermission`；UI 需要统一「等审批」视图（C2）。
- 10 的 `SchedulerView` 不含计划节点/Worker 回执；06 的 `PlanView` 不含队列/ETA/暂停；没有合成快照（C10）。
- 桌面 sidecar 仅是 P2（L715），与当前桌面设计目标存在时序差（C13）。

---

## 6. 跨模块 UI 矛盾与空白（合并）

### 6.1 状态词表：至少五套，必须先做映射（C1）

| 来源 | 状态/阶段 | 证据 |
|---|---|---|
| 06 计划 | `PlanTaskState` 11 值：Planned/Ready/Running/WaitingInput/Submitted/Accepted/Rejected/Failed/Cancelled/Stale/Superseded | 06 D7 L200；L429-432 |
| 07 子 Work | `ChildState` 6 值：Open/Running/Interrupted/Submitted/Accepted/Cancelled(CloseReason) | 07 L737-744 |
| 08 Worker | `WorkerPhase` 7 值 + 终态 5 值：Queued/Starting/Running/WaitingApproval/Cancelling/Salvaging/Terminal；Success/Failed/TimedOut/Cancelled/Interrupted | 08 D9 L187 |
| 09 Profile/远端 | `AwaitingInput(UserInput|Auth)`、`Verifying/Submitted`、`ProtocolError` 等（A2A 映射）；ProfileLifecycle Active/Deprecated/Retired | 09 L735-743；L476-481 |
| 10 调度 | `OccurrenceState` 9 值：Pending/Ready/Launching/Running/Settled/Skipped/Missed/Unknown/Canceled；`LaunchPhase` 4 值 | 10 L1010-1020；L1033-1038 |

结论：同一个「完成」在 06 是 `Accepted`（且需 `AcceptanceBinding`）、07 是 `Submitted` 或 `Accepted`、08 是 `Success` + `ReceiptStatus::Completed`、09 是 `Verifying/Submitted`、10 是 `Settled` 或「等验收」。**客户端不得自行把任一状态直接显示为「完成」**；至少需要一张由设计侧维护的映射表（建议见 §6.6）。

### 6.2 五套「等审批」表达（C2）

- 08 `WorkerPhase::WaitingApproval`（08 D9 L187）。
- 09 A2A `AUTH_REQUIRED → AwaitingInput(Auth)`；`INPUT_REQUIRED → AwaitingInput(UserInput)`（09 L738-739）。
- 07 子级权限不足 `NeedsPermission { action, reason, scope }`（07 D7 L384）。
- 10 明确「审批等待不是带」，不占 executor 槽，批准后原带 + `ApprovalResume`（10 D2 L209）。
- 08 与 09 又都说审批 UI/展示归 `approval-center`（08 L26；09 L27、L1196）。

空白：approval-center 不在 06–10 五个模块内，**审批界面（何时弹、弹什么、如何批量、如何显示风险）没有契约**；五个模块只给「等审批」的四种状态位。

### 6.3 「已提交 / 已验收 / 已结算 / 已完成」混用（C3）

- 07 D5：`Completed` 只表示子级认为交付物齐了，不等于 `Accepted`；`Accepted/Rejected/Unverified` 由独立验收门给出（07 D5 L308-313）。
- 06 D7：Worker/attempt 完成只写 `Submitted`；`Accepted/Rejected` 只接受 acceptance-gate verdict（06 D7 L200-202）。
- 08 `WorkerReceipt.terminal` 是 `WorkTerminal`（成功/失败等），`ReceiptStatus::Completed` 是回执状态（08 L428-445，L945 为 07 的 ReceiptStatus）。
- 10 `OccurrenceState::Settled{run_id,outcome}` 表示调度结算，与验收无关（10 L1015）；10 D16 明确「等待验收」不等于完成（10 D16 L800）。
- 09 `WorkResultV2.non_authoritative` 恒 true（09 L985）。

结论：UI 的「完成」至少应拆成四层：**运行终态（08/10）→ 回执已提交（07/08）→ 验收 verdict（06/07/09）→ Work 额度释放（10 D16）**。模块没有给出这张四层视图。

### 6.4 深度/并发上限口径不一致（C4）

| 来源 | 上限 |
|---|---|
| 06 D9 L223 | 默认 `max_depth=2`（根计划 + 一级 Sub-PM）、`max_nodes=64`、`fanout_cap=6` |
| 06 D13 L261 | v1 `max_depth=1`，Sub-PM 不能再 spawn |
| 07 D6 L344 | PM=0 / SUB_PM=1 / WORKER=2，`max_sub_pm_layers=1` |
| 07 D6 L349 | 同一 root 派工链最多 12 次请求；每个 Sub-PM 直接子 Work 最多 4；root 总子 Work 最多 8；root 并发最多 3（默认，配置化） |
| 09 D9 L649-657 | `DynamicEnvelope`（内含动态扩展上限；本次未逐字段复核，具体数值 unverified） |
| 10 D15 L745 | v1 `max_workers_per_work=1`；授权后默认 3；只读研究最多 5；Sub-PM 深度最多 2 |

UI 不能把这些数字拼成一个「最大并行」标签；必须按「计划深度 / Work 派工数 / 同 Work Worker 数 / 调度并发」分栏显示，并注明来源模块。

### 6.5 Sub-PM/并行的承载不一致（C5）

- 02 D3 写「Worker 与 Sub-PM 是 child run」，07 D1 写「Sub-PM 是子 Work」；09 的跨模块裁定给出统一口径：**独立预算/独立回执/可独立验收的 Sub-PM 用 07 的子 Work；同一 Work 内的并行 attempt 用 02 的 child run；一个 plan node 只能选一种，`contract_id` 关联**（09 L1137）。
- 10 D15 又规定并行落点是 lane/子 Run，不是多个顶层 Run（10 D15 L743-744）；06 D10 的并行准入按 plan 节点（06 D10 L231-237）。

结论：UI 上「子代理」可能是两种实体；必须有 `kind` 标识（child Work vs child Run），否则树视图会把两种节点混在一起。

### 6.6 回执/结果的三份定义（C6）

- 07 `WorkReceipt`（L927-943）：`receipt_id, contract_id, work_uid, run_id, attempt_epoch, base, status, claims, deliverables, unknowns, needs_input, usage, plan, compensation, supersedes`。
- 08 `WorkerReceipt`（L428-445）：`schema_version, work, run, contract_sha256, profile_hash, terminal, conclusion, claims, unknowns, stale_facts, artifacts, partial, permission_echo, usage, started_at_ms, finished_at_ms`。
- 09 `WorkResultV2`（L969-986）：`receipt` 复用 07，另有 `conclusion/evidence/produced_against/unknowns/acceptance_report/usage/profile_pin/non_authoritative`。
- 09 L1138 裁定：`WorkResultV2.receipt` 直接复用 07，`conclusion/evidence/produced_against/unknowns` 是协议层投影，不是第二份回执。

空白：08 仍定义了自己的 `WorkerReceipt`，且字段与 07 不同（`permission_echo`、`stale_facts`、`artifacts`、`partial`）；客户端应该消费哪一份、如何合并，模块未给规则。

### 6.7 事件信封/序号不统一（C11）

- 06：事件走 Work 事件协议版本门控，未知 type 忽略（06 L696）。
- 07：事件追加到现有 Event 枚举，均带 `parent_work_uid/contract_id/epoch`（07 L1054）。
- 08：`WorkerEvent` 是进程内 `broadcast::Receiver`（08 L494-510），无 seq 字段。
- 09：`WorkEventV2` 有 `seq/stream_id`（09 L960-967）。
- 10：occurrence 每 lane 单调 `seq`（10 L988），但调度事件本身没有定义统一 seq。

空白：**没有面向 TUI/desktop 的统一客户端事件信封**（schema_version、work_uid、seq、at_ms、type、payload、revision/epoch）。客户端只能按模块分别订阅，且 08 的广播事件无法直接跨进程。协议 JSON 必须走 `kiana-json`（06 D15 L277；07 D2 L176；10 L843），但信封 schema 本身未定义。

### 6.8 快照/版本不一致（C10）

- 06：`graph_rev` + `graph_hash`（06 L553-560）。
- 07：`PlanBoard.revision` + `attempt_epoch`（07 L899-903、L934）。
- 08：`manifest_sha256` + `profile_hash`（08 L411-420）。
- 09：`ProfilePin` + `WorkEventV2.seq`（09 L898-904、L960-967）。
- 10：`scheduler_epoch` + occurrence `seq` + `scheduling_revision`（10 L911-921、L1256-1264）。

空白：没有「合成视图版本」。当计划修订、调度 epoch、Worker manifest 同时变化时，UI 无法判断哪些面板是同一时刻的一致快照。建议客户端显示每个面板的版本号，并禁止跨版本拼接（这是建议，不是模块原文）。

### 6.9 通知/打扰策略分裂（C9）

- 08：通知在消息边界或 turn 结束投递，固定携带身份字段，不带原始输出（08 D9 L187）。
- 10：human-attention「只发事件，不投递」（10 L30、L1287），事件包括 `TriggerMissed/WorkRejected/WorkPaused/UnknownOccurrence`。
- 07：父级默认异步通知，只有阻塞/冲突/需决策才打断 PM（07 D13 L625、L648 附近）。
- 09：`/profile why`、解析报告需要用户可查（09 D6 L485）。

空白：没有统一的「通知中心」模型：哪些事件进系统通知、哪些只进列表、哪些必须弹窗、是否去重/聚合，五个模块都没有定义。

### 6.10 审批 UI 归属空白（C12）

- 08 L26、09 L27/L1196 都把审批 UI 交给 `approval-center`（04）；06 的审批是「计划批准/拒绝/改目标」（06 L693、D16 L285）；07 的审批按 Run 绑定（07 D7 L383-384）；10 说审批等待不是带（10 D2 L209）。
- 结论：五个模块只定义了审批的**数据与失效规则**，没有定义审批的**界面契约**。这是 TUI/desktop 设计必须补的最大空白。

### 6.11 桌面/跨进程空白（C13）

- 10：首版只支持单机单进程派发；跨进程/桌面 sidecar 只作为 P2（10 D14 L715）；桌面端可用前台进程 timer 作为 fallback，但不得未持锁派发（10 D14 L728）；风险表写「桌面 sidecar 尚未在 workspace 内」「桌面端为规划」（10 L1509、L1603）。
- 07：等 CLI/desktop/RPC 需要共享 schema 时再抽 `kiana-delegation-types`（07 L1119）。
- 09：协议 crate 可被 CLI/RPC/evals/第三方 SDK 复用（09 L777）。
- 结论：五个模块**没有桌面架构、进程边界、IPC 协议、窗口/导航**的任何设计；`tauri` 依赖不进根 workspace 是外部硬约束。桌面设计需另行定义 sidecar/IPC，不能从这五个模块推导。

### 6.12 其他空白（C14–C20）

- **C14 空态/未知态**：07 区分 `available=false` 与空板（07 D10 L495）；08 有 `FactState::Unknown`（08 D8 L179）；09 有 `Unverified`（09 D4 L381）；10 有 `EtaBucket::Unknown`（10 L1095）。没有统一的「未知」视觉/文案规范。
- **C15 错误/拒绝文案**：10 有 `RejectReason` 9 值（L1098-1108）与「给可执行选项」（D6 L374）；06 有 `blocked` 原因（D7 L203）；07 有 `GateDecision::Deny{reasons}`（L1047-1051）与 `Admission::Reject{missing,stale,conflict}`（L976-977）。没有统一错误码/文案表。
- **C16 用户 pin 的 UI**：10 规定最多 3 个、超出需先取消一个（D2 L222），但没有 pin 按钮/冲突提示/取消流程的界面契约；06/07 不知道 pin 的存在。
- **C17 UI 文案**：只有 10 给出固定文案「可能已执行，需要确认」「补跑」「需要重新确认」（10 L592、L617、L729）；06 允许 UI 另做展示文案（06 D12 L256）；没有中央文案表。
- **C18 进度板/计划的下钻权限 UX**：06 D13 L261 要求 `Drilldown` 显式权限 + 审计；07 D13 L625 父级复核只读、不读 transcript；08 D10 L195 证据按需取、hash 失败关闭。三处的授权/审计入口没有统一设计。
- **C19 队列/ETA 与计划进度合并**：`SchedulerView` 有 queue/ETA/paused（10 L911-921），`PlanView` 有 frontier/blocked（06 L553-560），`ProgressView` 有 counts/stall（06 L516-528）；三者没有外键关系（都只有 `work_uid` 或 `graph_rev`），UI 需要自行关联。
- **C20 取消语义在 UI 的呈现**：08 两阶段取消 + salvage（08 D9 L187）、07 撤销 10s 宽限（07 D9 L455）、10 的 `Canceled{by}`（10 L1019）、09 的 `CancelMode Interrupt|Stop`（09 D3 L291-294，来自摘要，具体行号未逐行复核）。UI 至少要区分「立即 stop」「宽限 interrupt」「撤销子树」「宿主关闭」四种，模块未给统一按钮语义。

### 6.13 合并后的前台红线（跨模块）

1. 不得把 `accepted` 当 `started`（10 D14 L737）。
2. 不得把审批当验收（06 D16 L288）；不得用 judge 说完成代替 `AcceptanceDecision`（10 L1317）。
3. 不得把 A2A `COMPLETED` 直接映射为 `Accepted`（09 D10 L740）。
4. 不得用旧批准执行信封外变更（06 L693）；epoch 变化后旧审批必须提示重新确认（10 D14 L729）。
5. 不得把 Markdown 计划/plan-mode 当执行权威（06 L693、L714）。
6. 不得在父级视图读子级 transcript（06 D13 L261；07 D13 L625；08 D10 L195）。
7. 不得隐藏最新失败/未知（06 D12 L256）；partial 必须显示 missing（08 D11 L203）。
8. 通知必须带固定身份字段，不带原始输出（08 D9 L187）。
9. Unknown occurrence 必须显示「可能已执行，需要确认」+ 对账入口（10 D11 L592）。
10. 审批等待不得显示为优先级/抢占关系（10 D2 L209）；ETA 只显示桶，不显示倒计时（10 D6 L375）。
11. 客户端/协议 JSON 必须走 `kiana-json`（06 D15 L277；07 D2 L176；10 L843）；取消沿 `CancellationToken`（08 L588；09 D12 L825）；主程序单线程 `LocalSet`（08 L588）。
12. 依赖不升级；新增依赖须同步 `ARCHITECTURE.md` 附录 A；`tauri` 不进根 workspace（外部硬约束，五个模块未涉及）。

### 6.14 给 TUI/Desktop 的最小数据面（建议，非模块原文）

> 以下是设计侧建议的聚合方式，不是任何模块已定义的 schema；字段名以模块伪代码为准，最终 wire schema 未定义（unverified）。

- **Work 级**：`work_uid`、`WorkSchedulingRef`（10 L1256-1264）、`PlanView`（06 L553-560）、`SchedulerView`（10 L911-921）、`ProgressView`（06 L516-528）。
- **节点/交付物级**：`PlanNodeView`（06 L541-551）、交付物表项（07 D10 L492）、`WorkReceipt`（07 L927-943）。
- **Run/Worker 级**：`WorkerPhase`（08 D9 L187）、`WorkerReceipt`（08 L428-445）、`PartialInfo`（08 L461-466）、`ProfilePin`（09 L898-904）。
- **调度级**：`Occurrence` + `OccurrenceState`（10 L983-1020）、`AdmissionDecision`（10 L1062-1088）、`EtaBucket`（10 L1090-1096）、`RejectReason`（10 L1098-1108）。
- **事件级**：每个事件至少带 `work_uid`、`seq`（或模块内等价序号）、`at_ms`、`type`、`revision/epoch`；6/7/9 的协议事件必须经 `kiana-json` 编码；08 的 `WorkerEvent` 需要先转成可序列化信封（建议，模块未定义）。
- **一致性**：每个面板显示其来源版本（`graph_rev`/`PlanBoard.revision`/`scheduler_epoch`/`manifest_sha256`/`ProfilePin`），跨版本不拼接（建议）。

---

## 附：本次引用的模块文件

- `/tmp/kplan/work-design/modules/06-plan-task-graph.md`（879 行）
- `/tmp/kplan/work-design/modules/07-worker-delegation.md`（1294 行）
- `/tmp/kplan/work-design/modules/08-worker-runtime.md`（733 行）
- `/tmp/kplan/work-design/modules/09-agent-profile-sdk.md`（1402 行）
- `/tmp/kplan/work-design/modules/10-work-scheduler.md`（1609 行）

未验证项（明确标注）：
- 09 `DynamicEnvelope` 的具体上限数值未逐字段复核（仅确认存在该类型与 opt-in 语义，09 D9 L643-646、L670）。
- 09 `CancelMode Interrupt|Stop` 的具体行号来自前次通读摘要，本次未逐行复核；使用时以 09 D3 原文为准。
- 五个模块均未定义面向 TUI/desktop 的 wire schema、屏幕清单、导航、窗口布局；任何具体界面结构都需设计侧新增，不能声称来自这些模块。
