# Kiana 交互面契约（g1–g6 合并版）

> 来源：`/tmp/kplan/wf-ui/contract-g1.md` … `contract-g6.md`，其行号指向 `/tmp/kplan/work-design/modules/01…29-*.md` 的模块原文。引用格式 `模块 Dn Lx`；`gK §x` 指第 K 份契约文件。
> 约定：`建议` = 本合并稿的裁决，不是模块原文；`unverified` = 合并时未逐行复核的项；模块未定义 wire schema、屏幕、导航、布局，本文也不定义。
> 权威顺序（贯穿全文）：验收 gate 的 `AcceptanceDecision` > 回执/证据（15）> 各模块投影视图；审批、通知、调度视图都不是验收权威。

---

## §1 对象目录

### 1.1 先统一状态分层（UI 唯一允许的“完成”映射）

模块给出至少五套状态词表（06 `PlanTaskState` 11 值、07 `ChildState` 6 值、08 `WorkerPhase` 7+5 值、09 A2A 映射、10 `OccurrenceState` 9 值），且“完成”在每套里含义不同（g2 §6.1 L383；06 D7 L200-202；07 L735-744；08 D9 L187；09 L735-743；10 L1010-1020）。前台只允许按下列四层显示，不得合并成一个“完成”：

| 层 | 含义 | 权威对象与取值 | 来源 |
|---|---|---|---|
| L1 运行终态 | 一次 Run/Occurrence 结束 | 08 `Terminal{Success/Failed/TimedOut/Cancelled/Interrupted}`；10 `Settled{run_id,outcome}` | 08 D9 L187；10 L1015 |
| L2 回执已提交 | 子级认为交付物齐了，尚未验收 | 07 `ReceiptStatus Completed/Partial/Failed/Cancelled/Interrupted`；08 `WorkerReceipt.terminal` | 07 D5 L308-313；08 L428-445 |
| L3 验收 verdict | 独立 gate 的判定 | 06 `AcceptanceBinding.decision Accepted/Rejected/Unverified`；16 `Verdict Passed/Failed/Unverified` + `GateOutcome` | 06 D7 L200；16 L343-344/L731-737 |
| L4 Work 结算/释放 | Work 状态推进与额度释放 | 02 lifecycle `Accepted/UserAcceptedUnverified/Rejected/Closed`；10 显式 accept/abandon | 02 L266-283/L279；10 D16 L800 |

UI 文案建议：运行中 / 已提交待验收 / 已验收 / 已拒绝 / 未验证（用户接受）/ 已结算 / 已关闭；每处必须标注来源模块与版本号（g2 §6.8 L452）。

### 1.2 Work、会话、焦点与注意力

| 对象 | 关键字段 / 状态 | 必须显示 | 允许动作 | 来源 |
|---|---|---|---|---|
| `WorkHeader` | work_uid、work_id、title、lifecycle 10 态、contract ref、owner_epoch、parent、`WorkReference`、scheduling.pause | 生命周期、owner、引用类型、pause、`NeedsManualReconciliation` 徽标 | 打开、切换引用、归档、导出、修复、提交 | 02 L495/L266-283/L682；10 L1268；24 L436-451 |
| Work lifecycle | Open/Running/AwaitingApproval/Submitted/Accepted/UserAcceptedUnverified/NeedsManualReconciliation/Rejected/Closed/Archived | 状态变化来源（gate / 用户 / 系统） | 系统推进，UI 不直接写 | 02 L266-283/L279 |
| `RunRecord` | kind TopLevel/Worker/SubPm；state Pending/Running/AwaitingApproval/Terminal；run_id、attempt、owner_epoch | Run 类型与 attempt | 查看、取消、续跑 | 02 L526；08 D9 L187 |
| `ApprovalRef` | run_id、attempt、owner_epoch、request_digest | 绑定摘要与是否失效 | 跳转审批 | 02 L546/L202 |
| `CreateOutcome` | Created/Existing/InProgress/Conflict/WorkUidTaken | 冲突与已存在的区别 | 重试、改名 | 02 L592 |
| `LedgerError` | 类型化错误 | 错误码与可执行下一步 | 重试、修复 | 02 L633 |
| `WorkReference` | reference=read_only/detached/owned；ReadOnly/Detached | 引用类型、是否可写 | 切 owned、只读查看、detach | 02 L682 |
| `JournalRecord` | 账本记录字段 | 序号、时间、类型 | 只读 | 02 L152/L620 |
| `FocusMarkerV2` | Work 焦点标记 | 当前焦点 Work/会话 | 切换、清除 | 03 L258 |
| `FocusResolution` | None/Applied/Required/RepairRequired；`RepairReason` 6 值 | 修复原因与修复卡 | 修复、允许降级 | 03 L275/L283 |
| `FocusCandidate` | 候选 Work 与出现原因 | 候选列表、原因 | 点击预览（不自动切换） | 03 L303 |
| `ReturnView` | 回执 + 未完成项 + 环境差异 + 未决事实；零 model/token | 返回上下文，不重放全对话 | 续跑 | 03 L315；D5 L170 |
| `InboxItem` | id、work_uid、kind Receipt/Failure/NeedsUser/Approval、created、read、dedup_key、receipt | 四类、已读/未处理分离 | 读、ack、跳转 | 03 L325 |
| `ReceiptRef` | 指向 receipt | 回执摘要 | 打开回执 | 03 L335 |
| `EvidenceHandle`(03) | source_id、observed_version、selector、status Available/Moved/Stale/Missing | 四态与来源版本 | 下钻证据 | 03 L343/L207 |
| `WorkTimelineView` | 时间线条目 | 焦点 Work 的时间线 | 只读 | 03 L350 |
| `AttentionRequest` | 31 字段：kind、ask_class、phase、blocking、delivery_level、deadline_at、claimed_by/claim_epoch、on_silence、severity 等 | blocking、投递级别、期限、默认动作 | 认领、回答、稍后、转交 | 04 L247 |
| `AttentionKind` | Clarification/PlanApproval/AcceptanceReview/PermissionRef/TakeoverRequest/FailureEscalation/Proactive/ProgressDigest | 8 类不得只显示“需要你” | 按 kind 分流 | 04 L234 |
| `AskClass` | GoalConflict/IrreversibleAction/MissingAcceptance/BudgetExceeded/SafetyBoundary/Ambiguity/LowRiskConfirm | 7 类决定 UI 形态 | 只读 | 04 L238 |
| `Phase` | Clarify/Plan/Execute/Verify | 当前阶段 | 只读 | 04 L242 |
| `DeliveryLevel` | Passive/Inbox/Active/Immediate | 投递级别 | 按级别渲染 | 04 L245 |
| `AttentionStatus` | Open/Claimed/Snoozed/Answered/Superseded/Expired | 状态、claim 是否过期 | 重新认领 | 04 L295/L291 |
| `AttentionResponse` | outcome Accepted/Declined/Cancelled；answer Choice/Text/EditArgs | 回答与结果 | 回答 | 04 L285 |
| `ReadReceipt` | 读回执 | 已读 | 只读 | 04 L293 |
| `HandoffPacket` | 交接包字段 | 新 owner 与上下文 | 交接 | 04 L332 |
| `WorkHeaderV2` | + tenant_id、owner_principal_id、created_by_principal_id、visibility Private/Tenant、owner_epoch、identity_event_seq、migration_unattributed | 主体、可见性、epoch | 转移、改可见性 | 24 L436-451 |
| `WorkScopeHeader`/`ViewerAccess` | Owner/TenantRead/Granted | 访问级别 | 只读 | 24 L467-478 |
| `Principal`/`Tenant`/`IdentityLink` | 主体、租户、链接 | 身份与合并状态 | 合并、解绑 | 24 D3 L156 |
| `InstallIdentity` | 安装身份 | 单机安装主体（v1 每机一安装主体） | 绑定 | 24 D11 L245/R14 L694 |

### 1.3 目标、合同与计划

| 对象 | 关键字段 / 状态 | 必须显示 | 允许动作 | 来源 |
|---|---|---|---|---|
| `ContractRef` | contract_id、version、hash、status 6 值 Draft/AwaitingClarification/AwaitingApproval/Frozen/Superseded/Withdrawn | 版本、hash、状态 | 查看、比较 | 01 L698/L705 |
| `AcceptanceCriterion` | 字段集；`OracleKind` 6 值（None 不是 Gate）；`Decidability` 4 值 + LegacyUnstructured | 判定方式与可判定性 | 只读 | 01 L811/L283/L295/L843 |
| `CriterionOutcome` | Passed/Failed/Unverified + 五元组 + reused_from + 13 种 `UnverifiedReason` | 三态、原因、复用来源 | 只读 | 01 L913/L933 |
| `Assumption` | Open/Confirmed/Refuted/Waived | 四态与影响 | 确认、反驳、豁免 | 01 L794 |
| `ClarificationRequest` | T1–T6；1–3 问；2–4 选项；default_action ProceedWithAssumption/Stop/NoDefault | 问题、选项、默认动作 | 回答或停止 | 01 L956/D3 L232 |
| `ContractApproval` | approved_hash、approved_by、approved_at_ms、scope Freeze/Loosen/CapabilityExpansion/Waiver | 批准 hash 与范围 | 批准；撤销需新记录 | 01 L1155/L1208 |
| `ChangeRequest`/`ChangeDecision` | ChangeKind；decision Amend/Fork/Ask；requires_approval、affected、invalidates、recommended_option | 影响集与推荐项 | Amend/Fork/Ask | 01 L1008/D6 L364 |
| `ContractDriftEvent` | 漂移事件 | 旧批准失效、差异字段 | 重新审批 | 01 L1225 |
| `TerminationConditions` | 终止条件 | 何时终止 | 只读 | 01 L1079 |
| `PlanTaskState` | Planned/Ready/Running/WaitingInput/Submitted/Accepted/Rejected/Failed/Cancelled/Stale/Superseded | 状态与来源 | 见 §2.2 | 06 D7 L200-202；L429-432 |
| `PlanView` | graph_rev、graph_hash、approved、nodes、frontier、blocked | 修订号、是否批准、前沿、阻塞 | 批准、拒绝、改目标 | 06 L553-560 |
| `PlanNodeView` | task_id、title、kind deliverable/checkpoint/verify/merge/subplan/gate、status、blocked_reason、accountable、assigned_worker、budget_used_ratio、open_obligations | 责任人、阻塞原因、预算比 | 下钻 | 06 L541-551 |
| `ProgressView` | graph_rev、counts、frontier≤K、running、blocked、last_accepted、latest_failure、open_unknowns、budget、stall_count、triggers | 最新失败、未知、停滞 | 只读 | 06 L516-528；D12 L253 |
| `EvidenceRef`(06) | evidence_id、artifact_id、artifact_version、locator、scope、source、observed_at_ms、status Current/Historical/Unknown | 是否能支持当前产物版本 | 下钻 | 06 L461-470；D6 L192 |
| `AcceptanceBinding`(06) | task_instance、revision、attempt_epoch、artifact_versions、criteria_hash、verifier、report_id、checked_at_ms、decision Accepted/Rejected/Unverified | 绑定版本与 verdict | 查看 | 06 L482-492 |
| `ImpactReport` | graph_rev、must_reverify、reusable、unknown、stale_acceptances、blocked_frontier、reasons | 需要重验的范围 | 只读 | 06 L505-513 |
| `SubPlanProjection` | child_plan、objective_hash、exit_contract_hash、state_counts、frontier_len、accepted_artifacts、unknowns、budget_used_ratio、blockers、last_receipt_digest；detail Summary/Contract/Drilldown | 有界摘要；Drilldown 权限提示 | 下钻（审计） | 06 L562-573；D13 L261 |
| `PlanDocument` + `PlanGraph` | 叙述与结构化同 revision、同 graph_hash | 双表示同时展示 | 只读 | 06 D2 L153 |

### 1.4 委派、Worker 运行时与 Profile

| 对象 | 关键字段 / 状态 | 必须显示 | 允许动作 | 来源 |
|---|---|---|---|---|
| Work 树节点 | seq、role、state；父/子 Work | 只展示父级视图，可展开树 | 展开、task_* | 07 L161/L730-733；L1235 |
| `ChildState` | Open/Running/Interrupted/Submitted/Accepted/Cancelled(CloseReason) | 6 态；`Rejected/Unverified` 不是 Work 状态 | 只读 | 07 L735-744 |
| `CloseReason` | UserStop/ParentRevoke/GoalChanged/BudgetExhausted/Superseded | 关闭原因 | 只读 | 07 L746-753 |
| `DelegationEnvelope` | 14 类必填：身份 5 件、role/depth、goal、constraints、scope、interfaces、context、permission、budget、acceptance、report_schema、deadline/compensation、plan_rights、children | 缺失项 | 派工前校验 | 07 L757-780；D2 L178-193 |
| `GateDecision` | Deny{reasons}/AllowFlat{max_workers}/AllowSubPm{max_workers,min_estimated_savings} | 拒绝理由 | 只读 | 07 L1047-1051 |
| `PlanBoard` | revision、entries≤20/16KB、stalled_count | 停滞计数 | 审阅 | 07 L899-903 |
| 交付物表项 | 标题、criteria、写范围、blocked_by、状态 Pending/Ready/Claimed/Running/Submitted/Accepted/Rejected/Blocked/Cancelled、owner、lease、artifact_version | lease 剩余、owner、阻塞 | 认领、释放 | 07 D10 L492-493 |
| `ProgressBoard` | ≤20 条/16KB；kind Finding/Decision/Question/Blocker/Requirement/Status；证据引用与适用版本 | `available=false` 与空板区分 | 按需读，不轮询 | 07 D10 L495 |
| `WorkReceipt` | receipt_id、contract_id、work_uid、run_id、attempt_epoch、base、status、claims、deliverables、unknowns、needs_input、usage、plan、compensation、supersedes | 结论、未知、缺失项 | 打开、复核 | 07 L927-945 |
| `ClaimKind` | Verified/Given/ToLookUp/ToDerive/Guess | Guess 不可当事实 | 只读 | 07 L947-953 |
| `Admission` | Admit{receipt_id,coverage}/Reject{missing,stale,conflict,retryable}/Historical{reason} | 准入结果与原因 | 只读 | 07 L974-979 |
| `Revoke` | contract_id、scope Subtree/Leaf、reason、new_epoch；10s 宽限 | 范围与宽限倒计时 | 撤销 | 07 D9 L454-456 |
| `WorkerPhase` | Queued/Starting/Running/WaitingApproval/Cancelling/Salvaging/Terminal；终态 Success/Failed/TimedOut/Cancelled/Interrupted + reason/resumable/partial | 阶段、partial、可恢复性 | 取消、续跑、steer | 08 D9 L187 |
| `WorkerReceipt` | schema_version、work、run、contract_sha256、profile_hash、terminal、conclusion、claims、unknowns、stale_facts、artifacts、partial、permission_echo、usage、started/finished_at_ms | 结论、stale_facts、unknowns | 只读 | 08 L428-445 |
| `Claim`(08) | text、evidence、confidence、verification VerifiedByEvidence/Unverified | 每条断言的证据 | 只读 | 08 L447-452 |
| `ArtifactRef` | locator、sha256、kind Patch/File/Report/TestLog、version | hash、版本、类型 | 打开 | 08 L454-459 |
| `PartialInfo` | reason Timeout/Cancel/Crash/Budget/ToolFailure、completed_steps、missing、salvage | missing 清单 | 只读 | 08 L461-466 |
| `StartManifest` | contract_sha256、profile_hash、tool_table、permission、context_policy、git_baseline、fact_states、manifest_sha256 | 实际生效项 | 只读 | 08 L411-420 |
| `FactState`(08) | Fresh/Stale/Unknown + VersionAnchor | 事实是否失效 | steer 后重查 | 08 D8 L179 |
| `ProfilePin` | profile_id、revision、profile_hash、hash_schema、snapshot_ref | id@revision#hash | 只读；在途不可改 | 09 L898-904 |
| `ProfileLifecycle` | Active/Deprecated{since,replacement,grace_until}/Retired{since} | 弃用/退役提示 | allow_deprecated | 09 L476-481；D2 L217 |
| `ResolutionReport` | requested、resolved、source、shadowed、warnings、lifecycle | 解析结果与阴影 | `/profile why` | 09 D6 L485 |
| `ProfileDrift` | from、to、class、field_deltas、requires_reapproval；P0–P3 | 漂移级别与重审批要求 | 重新审批 | 09 D2 L207-217 |
| `CapabilityDescriptor` | 工具/能力表；tools/list_changed 去抖 | 能力可用性 | 只读 | 09 D7 L510/L532-534 |
| `WorkRequestV2` | envelope、objective、done_when、constraints、scope、acceptance_criteria≤20、output_contract、input_refs、cancel_scope | 验收冻结项 | 发起/只读 | 09 L948-958 |
| `WorkResultV2` | protocol、work_uid、run_id、call_id、terminal、receipt、conclusion、evidence、produced_against、unknowns、acceptance_report、usage、profile_pin、non_authoritative | non_authoritative=true | 只读 | 09 L969-986 |
| A2A 映射 | SUBMITTED/WORKING→Running；INPUT_REQUIRED→AwaitingInput(UserInput)；AUTH_REQUIRED→AwaitingInput(Auth)；COMPLETED→Verifying/Submitted；FAILED/REJECTED→Failed；CANCELED→Cancelled；UNSPECIFIED→ProtocolError | 远端状态与本地状态 | 只读 | 09 D10 L735-743 |

### 1.5 调度

| 对象 | 关键字段 / 状态 | 必须显示 | 允许动作 | 来源 |
|---|---|---|---|---|
| `PriorityBand` | Interactive/UserPinned/Normal/Scheduled/BestEffort；pin≤3；Interactive 不可 pin；审批等待不是带 | 当前带与 pin 数 | pin/unpin、deadline | 10 D2 L199-205/L222/L209 |
| `SchedulerView` | work_uid、lane、band、queue_position、eta、paused、active_run_id、last_occurrence_seq、scheduler_epoch | 带、队列、ETA 桶、暂停 | 只读 | 10 L911-921 |
| `WorkSchedulingRef` | schema(3)、trigger_ids、active_lane_id、last_occurrence_seq、last_launch_id、pause、scheduling_revision | pause 必须在 Work header 可见 | pause/resume | 10 L1256-1264/L1268 |
| `Occurrence` | occurrence_id、trigger_id、work_uid、lane、seq、scheduled_for_ms、fired_at_ms、source、dedupe_key、input_digest、state、merged_event_ids、launch、attempt、catch_up、terminal_at_ms、version | 补跑、合并次数 | 只读 | 10 L983-1001 |
| `OccurrenceState` | Pending/Ready/Launching/Running/Settled/Skipped/Missed/Unknown/Canceled | 9 态；Unknown 需对账 | reconcile | 10 L1010-1020 |
| `AdmissionDecision` | Admit/PartiallyAdmit/Degrade/Queue{ticket,position,eta,expires_at_ms}/Reject{reason,retry_after_ms,detail} | 拒绝原因与可执行选项 | 重试、排队 | 10 L1062-1088 |
| `EtaBucket` | Immediate/Short/Medium/Long/Unknown | 只显示桶 | 只读 | 10 L1090-1096 |
| `RejectReason` | QuotaExceeded/MemoryHardLimit/PoolUnavailable/QueueFull/DeadlineUnreachable/WorkNotRunnable/ParallelUnsupported/CapabilityDenied/SchedulerNotLeader | 原因码 | 只读 | 10 L1098-1108 |
| `DegradeAction` | ReduceWorkers{to}/DelayPrefetch/LowerModelClass{to} | 降级项 | 只读 | 10 L1110-1114 |
| `LaunchGrant` | grant_id、scheduler_epoch、work_uid、lane、occurrence_id、run_template_digest、owner_epoch、fence、executor、lease_expires_at_ms、idempotency_key、granted_at_ms | 无 grant 不启动 | 只读 | 10 L1116-1129 |
| `QueueTicket` | ticket_id、band、enqueued_at_ms 等 | 位置与过期 | 只读 | 10 L1131-1136 |
| `PauseRequest`/`PauseRef`/`PauseReason` | 安全点暂停；恢复前重校验 | 暂停原因 | pause/resume | 10 D7 L388-413；D14 L714 |
| `TriggerAction` | AppendRun/CreateWork/FactRefresh | 动作类型 | 配置 | 10 D9 L483-490 |
| 重叠策略 | Skip/Coalesce(默认)/Queue{max_pending}/Replace | 当前策略 | 每触发器配置 | 10 D10 L520-525 |
| `SchedulerDecisionRecord` | 决策与 explain | 决策理由 | `/scheduler explain` | 10 D16 L778-782 |

### 1.6 预算、上下文、事实与工作区

| 对象 | 关键字段 / 状态 | 必须显示 | 允许动作 | 来源 |
|---|---|---|---|---|
| `MicroUsd` | i64；硬闸 | 金额 | 只读 | 11 D1 L117-118/L121 |
| `Envelope` | id、parent、scope、limits、allocation、criticality、policy、created_at_ms；scope 8 值 | 层级与分配 | 只读 | 11 L644-663 |
| `Reservation` | 字段集；state Reserved→InFlight→Settled/Released；TTL 120s | 状态与过期 | 取消 | 11 L690-710；D3 L184-187 |
| `CostEstimate` | 估算字段；Unpriced + price_version | 是否未定价 | 只读 | 11 L675-689；D1 L117-118/D12 L494 |
| `BudgetBlocked` | 字段集；6 种原因；动作 TopUpTemporary/TopUpPermanent/AcceptPartial/Wait | 原因与四个选项 | top-up/partial/wait | 11 L745-757/D12 L494-496 |
| `WorkForecast` | 字段集 + guidance | 预测与建议 | 只读 | 11 L805-812 |
| 降级等级 | 0–6 级；15% 验证底线 | 当前级别 | 只读 | 11 D8 L351-360 |
| `BudgetSnapshot` | 快照字段；budget_unavailable | 是否不可用 | 只读 | 11 L922-923 |
| `WorkBudgetSummary`/`RunBudgetTerminal` | 汇总/终态 | 已用/剩余 | 只读 | 11 L840 |
| `BudgetTopUpRequest` | 申请字段 | 申请状态 | 申请 | 11 D12 L496 |
| `BurnCircuit` | 熔断状态 | 熔断与恢复 | 只读 | 11 D9 L391-392 |
| `DeadlineMillis` | 期限 | 到期与错过 | 设置 | 11 D10 L422-427 |
| `UsageRecord`/`CostBreakdown` | 用量/分项 | 成本分项 | 只读 | 11 L711-742 |
| `ScopeStatus` | LegacyChat/FocusRequired/Applied/Degraded | 上下文作用域状态 | 选择 Work | 12 D2 L176 |
| `CompiledRequest` | context、revision、attestation、report | attestation 是否有效 | 重新编译 | 12 L380-384 |
| `ContextRevision` | 17 字段 | 版本与来源 | 只读 | 12 L482-499 |
| `CompileReport` | 仅元数据 | 注入/裁剪摘要 | 只读 | 12 D12 L337-339；D10 L313 |
| `ContextCompileError` | 类型化 + next steps | 错误与下一步 | 重试 | 12 D2 L182/D9 L305 |
| `WorkerReceipt`(12 语义槽) | 5 个语义槽、≤2000 tokens | 语义摘要 | 只读 | 12 L444-454/D5 L237 |
| `EvidenceHandle`(12) | 9 字段 | 证据可用性 | 下钻 | 12 L436-444/D8 L289 |
| `TrustLabel`(12) | 标签字段 | 信任等级 | 只读 | 12 L456-479 |
| `WorkCheckpointV3` | 检查点字段 | 检查点时间/版本 | 恢复 | 12 D4 L207-215 |
| 压缩/窗口 | L0–L3；warn_at/compact_at 10% 滞回；pins 不裁剪 | 压缩级别与警告 | 只读 | 12 D3 L188-195/D6 L249-262 |
| `FactVersion` | 18 字段；`FactKind` Observed/Derived/Assumed；`FactState` Current/Historical/Unknown；`UnknownReason` 12；`Confidence` 5 | 置信度、未知原因 | 纠正/重查 | 13 L459-504 |
| `FactBinding`/`FactRecord` | fact_id、version、claim_digest；记录字段 | 绑定与来源 | 只读 | 13 L505-513 |
| `DecisionNode`/`DecisionState` | 7 态 Proposed/Ready/Executing/Done/NeedsReview/Superseded/Abandoned | NeedsReview 解释 | 重查 | 13 L527-548/D8 L272-278 |
| `ConflictSet`/`Resolution` | 冲突与解决 | 冲突原因 | 只读 | 13 L516-528 |
| `AdmissionEngine`/`AdmissionReport` | Admit/Annotate/Suppress/ForceReRead；报告字段 | 准入结果 | 只读 | 13 D7 L251-257；L626-629 |
| `InvalidationReport` | 失效影响集 | 影响范围 | 只读 | 13 D6 L225-245 |
| `FactGrant`/`FactCandidate` | 授权；候选隔离 | 是否隔离 | 审核/撤销 | 13 D11 L314-323/D12 L324-328 |
| `ModelState`/`ChangeSet` | 依赖；变更路径 | 依赖与变更 | 只读 | 13 D14 L350-356；L554-565 |
| `WorkspaceRevision`/`RevisionStamp` | schema、workspace、environment；无 +dirty | 版本与环境 | 只读 | 14 D1 L146-148/L485-493 |
| `RootSet`/`RootId` | 根集合 | 覆盖根 | 绑定 | 14 D5 L231-237 |
| `Coverage` | gaps/verified | gap 与已验证 | 只读 | 14 D3 L169-175 |
| `RevisionObservation` | Hint/Probe/Verify | 观察方式 | re-probe | 14 D2 L165-171 |
| `SearchScope` | 输入字段 | 搜索范围 | 设置 | 14 D15 L438-450 |
| `IsolationTier` | L0–L4，默认 L2；能力矩阵 | 隔离级别与能力 | 只读 | 14 D4 L205-219/R5 L977 |
| `EnvironmentIdentity` | tuple digest；tag 仅展示；ignored_fields/reproducible | digest | 只读 | 14 D6 L249-277 |
| `NetworkPolicy` | None/ProxyOnly/Full | 网络策略 | 只读 | 14 D7 L283-292 |
| secret 占位 | ksh:<handle>:<nonce>；SecretFile keyed_digest；secret_exposure_suspected | 占位符、曝光告警 | 查看占位 | 14 D8 L304-310 |
| `SetupPhase` | 阶段枚举 | 设置阶段 | 只读 | 14 D9 L323-330 |
| `WorkspaceLease`/`WriterToken` | 10 字段；single Writable | 当前写者与租约 | 获取/释放 | 14 D13 L403-406 |
| `MergeOutcome` | 不自动解决 | 冲突清单 | 人工解决 | 14 D13 L406/D11 L368 |
| `ArtifactManifest`/`ReleaseDisposition` | CAS/GC；释放处置 | 版本与处置 | GC | 14 D10 L342-347/D14 L420-426 |
| `BindingScope`/`BindingMismatch` | WholeWorkspace/DeclaredRoots/PathScope，只能收紧；MismatchKind 7 | 绑定范围与不匹配 | 收紧、重绑 | 14 D11 L363-367/L501-527 |
| `WorkspaceChangeEvent` | 字段 + ChangeClass 11 + WorkspaceHint | 变更与提示 | re-probe | 14 D12 L384-386 |

### 1.7 回执、证据、验收与集成

| 对象 | 关键字段 / 状态 | 必须显示 | 允许动作 | 来源 |
|---|---|---|---|---|
| `Receipt`(15) | 12 字段；`ConclusionKind` 7 值 Delivered/PartiallyDelivered/Blocked/NeedsInput/Failed/Reverted/Cancelled；claims 三分类；unknowns + unknown_search_evidence；blockers/needs；limitations 9 | 结论、未知、限制 | 只读 | 15 L552-586 |
| `EvidenceId` | sha256 内容寻址 | 地址与校验 | 只读 | 15 D3 L180-184 |
| `EvidenceManifest` | 16 字段；`CaptureStatus` Complete/Truncated/Partial/Opaque/Collected | 截断/不透明 | 只读 | 15 L459-482 |
| `EvidenceRecord` | 运行时 stamping | 采集时间与来源 | 只读 | 15 D1/D5 L224-238 |
| locator | 3 类定位器 | 定位方式 | 打开 | 15 D4 L192-212 |
| `WorkspaceFingerprint` | 字段 | 工作区指纹 | 只读 | 15 L452-457 |
| `EvidenceVerdict`/`ReceiptVerdict` | Verified/Mismatch/Unverifiable + 5 原因；Complete/Incomplete/Contradicted + findings | verdict 与原因 | 只读 | 15 L588-610 |
| 保留/导出 | PINNED→RETIRING→DELETING→COLLECTED；gc dry-run+24h grace；kiana.evidence-export.v1 raw/redacted | 保留状态 | 导出、gc | 15 D9 L324-327 |
| `AcceptanceKey` | 字段集 | 判定键 | 只读 | 16 L705-725 |
| `Verdict`/`GateOutcome` | Passed/Failed/Unverified；Accept/Reject/StaySubmitted/Superseded/NeedsManualReconciliation；Blocked 子类 | verdict 与 gate 结果 | 提交、对账 | 16 L343-344/L728/L731-737 |
| `AcceptanceDecision` | 字段集（含 historical）；`ReasonCode` 24；`Decider` Gate/UserOverride/ManualReconciliation | 决策者与原因 | 只读 | 16 L740-768/L771 |
| `UserAcceptedUnverified` | 记录字段 | 用户接受未验证 | 仅用户 | 16 L516-521 |
| `AcceptanceSnapshot` | 快照字段 | 验收概览 | 只读 | 16 L899 |
| `ComposedCandidate`/`MemberBinding` | 组合候选与成员绑定 | 成员版本 | 只读 | 16 L802-814；23 L212 |
| `Finding` | P0–P3 | 严重度 | 只读 | 16 L826-832 |
| `VerifyRunReceipt` | 验证运行回执 | 验证证据 | 只读 | 16 L783-796 |
| `CompositeManifest`/`CompositeRecord` | composite_id=sha256(canonical(manifest))；11 态状态机；CAS | 组合状态 | 只读（只由 gate 写终态） | 23 L101-113/L226-228 |
| `tested_sha`/`accepted_sha` | 两个版本 | 测试版本≠接受版本 | 只读 | 23 D8 L214 |
| `Conflict`/`ConflictKind`/`SemanticStatus` | 4 类冲突；Clean/Unknown/Conflict；“no known conflict” | 冲突与语义状态 | 只读 | 23 L405-415/D8 L220 |
| `ProvenanceEntry`/`SpanAttribution` | side table | 来源归因 | 只读 | 23 D6 L178-190 |
| `RepairRequest` | 5 字段 | 修复请求 | 发起 | 23 L426-434 |
| `IntegrationOutcome`/`IntegrationEvent` | 字段；7 事件 | 集成结果（不得写“完成/已接受”） | retry/explain | 23 L417-424/L532-540 |

### 1.8 信任、审批与恢复

| 对象 | 关键字段 / 状态 | 必须显示 | 允许动作 | 来源 |
|---|---|---|---|---|
| `TrustLabel`(18) | 完整性 5 级/权威 3 级/scope 2 级；`SourceKind` 12 | 三级标签 | 查看来源 | 18 L310-335 |
| `SourceEnvelope` | 信封字段 | 来源与标签 | 只读 | 18 L337-352 |
| `RenderedSection` | nonce 包裹 | nonce 可见性 | 只读 | 18 L346-350 |
| `CapabilityEnvelope`/`RuleOfTwo`/`McpServerPolicy` | 能力边界、二选一规则、MCP 策略 | 边界与策略 | 只读 | 18 L359-378 |
| `EgressVerdict` | Allow/Deny/Ask | 出网判定 | 审批 | 18 L383 |
| `UserGrant`/`TaintSet`/`DeclassifyGrant` | 授权字段；污点集合；降密授权 | 授权范围与污点 | 授予/撤销/降密 | 18 L403-419/D10 L293-296 |
| 降级通知 | degraded notice | 降级原因 | 只读 | 18 D4 L192 |
| `PermissionProfile`/`Disposition` | 3 档；Allow/Deny/Ask/… 4 值 | 权限档与处置 | 只读 | 19 L263-276 |
| `PolicySnapshot`/`Fingerprint` | 策略快照与指纹 | 指纹 | 只读 | 19 L278-291 |
| `ApprovalRequest` | 请求字段 | 请求动作与目标 | 审批 | 19 L300-308 |
| `ApprovalBinding` | 16 字段 | 绑定摘要 | 只读 | 19 L310-326 |
| `ApprovalDisplay` | 展示字段 | 风险/可逆/secret 用途 | 只读 | 19 L343-353 |
| `SecretUse` | 用途/范围，不含值 | 只显示用途 | 只读 | 19 L355-360 |
| `Reversibility` | 4 值 | 可逆性 | 只读 | 19 L362-367 |
| `ApprovalDecision`/`ApprovalStatus` | DecisionKind/Source；Pending/ApprovedPendingExecution/Executing/Executed/Failed/Denied/Expired/Invalidated/OutcomeUnknown | 9 态 | 批准/拒绝/重试 | 19 L369-405 |
| `ExecutionLease`/`ApprovalToken` | 执行租约与令牌 | 是否执行中 | 只读 | 19 L407-418 |
| `StandingGrant`/`GrantSubject`/`GrantResource`/`Preview` | TTL 上限；资源与预览 | 授权范围与到期 | 撤销 | 19 L420-451 |
| `SubagentPermissionProof` | 子代理权限证明 | 证明状态 | 只读 | 19 L453-461 |
| `ApprovalError`/`ApprovalViolation`/`ApprovalOutcome` | 9 类错误；违规；4 结果 | 错误与违规 | 处理 | 19 L463-483/L42-47 |
| `RecoveryFacts` | 字段集 | 恢复事实 | 只读 | 20 L619-628 |
| `RecoveryTrigger` | 4 类 | 触发原因 | 只读 | 20 L630-635 |
| `RecoveryPlan`/`RecoveryAction` | 9 动作 | 计划 | 应用 | 20 L637-653 |
| `SourceConflict`/`EffectClass` | 4 类冲突；5 类效果 | 冲突与效果级别 | 只读 | 20 L655-674 |
| `ExecutionKey`/`ExecutionPhase`/`ExecutionFact` | 字段集 | 执行事实 | 只读 | 20 L676-707 |
| `ErrorClass`/`FailureAttribution`/`RetryBudget` | 错误分类、归因、重试预算 | 归因与剩余重试 | 只读 | 20 L712-756 |
| `RecoveryProposal`/`ProposalAction` | 9 动作 | 建议动作 | apply | 20 L762-797 |
| `RecoveryDecision`/`RecoveryReport`/`WorkRecoverySummary` | 决策与报告字段 | 恢复结果 | 只读 | 20 L799-836 |
| `LateResultArchived`/`DeadLetter` | 迟到归档；死信 | 归档/死信 | 查看、清除 | 20 D3 L253/D9 L548-552 |
| `WorkContextCheckpointV3` | 检查点 | 检查点信息 | 恢复 | 20 D8 L481-497 |

### 1.9 记忆、审计、评测与数据生命周期

| 对象 | 关键字段 / 状态 | 必须显示 | 允许动作 | 来源 |
|---|---|---|---|---|
| `MemoryEntryV2` | 字段集；kind 5；scope 4 User/Project/Work/Shared；SourceClass 8；Trust 3；Status 4 Current/Historical/Unknown/Quarantined；Applicability；Validity；SourceReceipt；Confidence value_milli | 来源、信任、适用性、有效期 | 查看、纠正、删除 | 17 L383-443/L446-472 |
| `MemoryCandidate`/`Admission`/`Coverage`/`AdmissionReport` | 候选；4 种准入；覆盖率；报告 | 准入结果 | 审核 | 17 L488-529 |
| `MemoryProposal` | 提案字段 | 提案内容 | 批准/拒绝 | 17 L553-559 |
| `ConflictRecord` | 冲突记录 | 冲突原因（why） | 查看 | 17 D6 L235 |
| `TombstoneV2`/`Grant`/`DeletionReport` | 墓碑；授权；删除报告 | 删除状态与影响 | 删除、授权 | 17 L576-599/D12 L347 |
| `AuditEvent` | 15 字段；order Local/Causal/Unknown；`AuditEventKind` 封闭注册表 | 序号、时间、类型、顺序 | 查询 | 21 L328-347/D5 L185-189 |
| `DecisionRecord` | 字段 + verdict_source Human/ControlledTest/LlmJudge/Rule + verifier_separation.self_attested | 判定来源与自证标记 | 只读 | 21 L377-395 |
| `UsageRecord`(21) | cost_micro_usd Option（None=unpriced） | 是否未定价 | 只读 | 21 |
| `AuditQuery`/`AuditPage` | limit 默认 50、最大 200；opaque keyset，无 OFFSET | 分页位置 | 查询 | 21 D13 L253 |
| `VerifyReport` | ok；integrity Strong/Degraded/Unverifiable | 完整性 | 校验 | 21 L474-482 |
| `WorkAuditBundleV1`/`AuditArchiveV2`/`SegmentManifest`/`Checkpoint` | 导出与段清单 | 导出范围 | 导出 | 21 L452-498 |
| `ReplayPlan` | Projection/Execution；allow_model_calls=false、allow_external_side_effects=false | 重放模式与禁用项 | 重放 | 21 L503-510 |
| `CapabilityEntry` | status Unverified/EntryVerified/GateCertified/Stale | 能力状态 | 查看证据 | 22 L449-462 |
| `EntryPoint` | kind Cli/Tui/Rpc/E2eCase | 入口类型 | 只读 | 22 |
| `GateRecord`/`GateStatus`/`GateEvidence` | v2 字段；Pass/Fail/Unverified/Blocked + 派生 STALE/BLOCKED/EXPIRED | 门禁状态与证据 | 查看 | 22 L408-442/D9 L187 |
| `EvalReport`/`ContrastVerdict`/`TrialStatus` | 报告；4 对比结论；Passed/AgentFailed/InfraError/Invalid；pass^k None/UNVERIFIED | 结论与 pass^k | 只读 | 22 L392-401/D3 L137-143 |
| `StackInputs`/`RunIdentity`/`FlakeWaiver` | 输入栈；WORK_CONTEXT_POLICY_VERSION=2；豁免 | 运行身份 | 只读 | 22 D2 L129-135/D14 L227 |
| `StoreStamp`/`StampsFile`/`StoreState` | kiana.stamps.v1；epoch_id/previous_epoch/stores/last_plan/hash；Active/Migrating/Dirty | 存储状态 | doctor/migrate | 25 L763-777 |
| `MigrationPlan`/`Step`/`JournalLine`/`CompensationPolicy`/`JournalEvent` | 计划与日志；ForwardFixOnly/RestoreSnapshot；6 事件 | 迁移进度 | migrate | 25 L779-814 |
| `RetentionStamp`/`RetentionEventKind`/`Tombstone` | 8 事件；retain_until 只能延长；墓碑默认 10y | 保留期 | retention | 25 L822-895 |
| `GcPlan`/`GcCandidate` | 3 原因/3 阶段 | 可回收项 | gc | 25 L873-887 |
| `QuotaPolicy`/`Watermark`/`QuotaDecision` | soft 85/high 92/critical 97；4 水位；critical 不丢关键数据 | 水位与决策 | 只读 | 25 L901-928/D6 L437-483 |
| `BackupManifest`/`BackupObject`/`VerifyReport`(25) | kiana.backup.v1；root_id/epoch_id/objects/excluded/contains_credentials/contains_personal_data/chain_prev/total_hash | 备份范围与敏感标记 | backup/restore/verify | 25 L934-963 |
| `RepairRecord` | action Rebuild/Restore/Quarantine/Manual；LossEstimate | 修复动作与损失估计 | 修复 | 25 L503 |
| `StorageEvent` | root_id/seq/at_ms/store/reason_code | 事件原因 | 只读 | 25 L1018 |

### 1.10 模型、通知、组合与连接器

| 对象 | 关键字段 / 状态 | 必须显示 | 允许动作 | 来源 |
|---|---|---|---|---|
| `ModelFingerprint` | provider_id/model_id/version/api/request_shape_hash | 指纹 | 只读 | 26 D2 L149 |
| `PinQuality` | Unpinned/Provisional | 质量 | 只读 | 26 D2 L150 |
| `ModelCapabilityProfile`/`CapabilityClaim` | dimension×task_class×adaptation_hash → Supported/Degraded/Unsupported/Unknown | 能力与 Unknown | 只读 | 26 D1 L117 |
| `FitDecision` | 字段集；`ModelFitSubstitution`/`AdaptationPlan`；`ModelFitExhausted`/`ModelFitUnaffordable`/`ConstraintConflict`/`WeakModelDiversity` | 选择理由、替换、耗尽 | 只读 | 26 L566-577/D3 L184/D4 L215-219/D5 L251/D10 L417-431 |
| `NotificationRecord` | 字段集；state Pending/Inflight/Accepted/Failed/Superseded/Expired；Seen/Dismissed 不是行状态 | 投递状态、已读/忽略 | ack | 27 L769-805/D3 L274 |
| `DeliveryAttempt`/`DeliveryPlan`/`IntentKind` | 尝试；级别≤3+安静时段+override；6 意图 | 计划与意图 | 只读 | 27 L797-805/D-L751-756/L728 |
| `Endpoint`/`ChannelCapability` | 端点；各渠道最高级别 | 渠道能力 | 注册/禁用/撤销 | 27 L840-859/D3 L276-287 |
| `RecipientProjection` | 收件人投影 | 未读数 | 只读 | 27 L868-880 |
| `OutboundMessage` | actions 仅外部 Open；Approve/Deny 仅 in-app | 可用动作 | open | 27 L1007 |
| `AckFact`/`AckWatermark` | first-wins；unread 只由 Seen 消除；Dismissed 不减未读 | 已读水位 | ack | 27 D9 L506-508/L527 |
| `DeepLink`/`LinkResolution` | kiana://w/{work_uid}/r/{run_id}?n=&a=&v=&as_of=；Valid/Superseded/Expired/Forbidden/NotFound；外链 HTTPS 只读≤10min | 解析结果与过期 | 打开（preselect） | 27 D7 L428-439 |
| `AuditRecord`(27) | hash chain | 审计链 | 只读 | 27 D10 L543 |
| `PortfolioSnapshot`/`WorkPortfolioNode`/`ReadGap` | 快照字段；节点；读缺口 | 组合概览与缺口 | 只读 | 28 L557-589 |
| `WorkRelation` | 关系 2 类 | 关系 | relate/unrelate | 28 D2 L152-156/L451-491 |
| `ResourceClaim`/`ClaimWitness`/`OverlapVerdict` | 资源认领；见证；Compatible/Conflict/MergeCandidate/Unknown | 冲突与见证 | claim/release | 28 D3 L174/L428-445/L532-546 |
| `DependencyBinding`/`Eligibility` | 绑定；5 种可运行条件 | 依赖与可运行性 | 只读 | 28 D5 L203 |
| `ConflictConstraintSet` | 不含 priority/rank/eta/victim/blocked/pause | 约束集 | 只读 | 28 D12 L311-315 |
| `PortfolioCommand` | 11 命令 | 命令与结果 | relate/claim/pin 等 | 28 L739-751 |
| `MergeRequest`/`MergePlan`/`SplitRequest`/`InheritanceSnapshot` | 合并/拆分请求与快照 | 成员与继承 | 发起、审批 | 28 D7 L237-241/D8 L252-261 |
| `ConnectorInstallation` | 字段集；Uninstalled→Pending→Active/NeedsReauth/Disconnected/Revoked | 连接状态与错误 | install/reauth/disconnect | 29 L786-796/L1098-1118 |
| `CredentialRecord`/`DerivedCredential`/`SecretHandle` | 凭据记录；派生凭据 TTL≤15min；句柄 | 有效期与句柄 | step-up | 29 D2 L159-167/D3 L199/L849-856 |
| `BindingSession` | Pending/Authorized/Failed/Cancelled；600s；PKCE S256 loopback | 绑定进度 | 完成绑定 | 29 D5 L258-264/L858-874 |
| `WorkGrant`/`CapabilityGrant` | 1h/24h | 授权范围与到期 | 授予/撤销 | 29 L837-847/D6 L288-292 |
| `ConnectorHealth`/`ConnectorError` | 4 态；11 类错误，脱敏 | 健康与错误 | 重试 | 29 L949-1013 |
| `SubscriptionRecord` | 6 字段 + renew | 订阅与续订 | 续订 | 29 D14 L554-560 |
| `EffectJournalEntry`/`EffectClass` | Intent→Sent→Confirmed/Unconfirmed/FailedDefinitive/Compensated/NeedsManualReconciliation；5 类效果 | 效果状态 | reconcile | 29 D11 L443-453/D12 L486-496 |
| `AttentionItem`/`ConnectorStatusProjection` | 接口 | 连接器注意力与状态 | 只读 | 29 L1126-1127 |

---

## §2 操作目录

> 所有写操作必须走 §4 的统一信封与 `kiana-json`；所有“确认”指需要二次确认或显式确认；“撤销”指操作后的可逆路径，不存在时写“不可撤销”。

### 2.1 Work、会话、焦点与注意力

| 操作 | 前置条件 | 确认/撤销 | 冲突规则 | 协议命令/入口 | 来源 |
|---|---|---|---|---|---|
| 创建 Work | 目标、合同、预算已定 | 无确认；返回 `CreateOutcome` | work_uid 唯一；同 uid 返回 Conflict/WorkUidTaken | 会话/CLI | 02 L592；24 |
| 切换焦点 `/work use` | 目标必须是 root Work | 保留 `ReturnView`；切换需确认 | RepairRequired 先修复，不自动切 | `/work use` | 03 L315；07 L161 |
| 清除焦点 `/work clear` | 有焦点 | 无 | — | `/work clear` | 03 |
| 旧会话 `/work legacy` | 旧会话存在 | 无 | — | `/work legacy` | 03 |
| 点击候选 | 候选存在 | 只预览，不自动切换 | — | 候选列表 | 03 L303 |
| `fork --switch` | 有 fork | 需确认；新焦点 | RepairRequired 拒绝 | `fork --switch` | 03 |
| 焦点修复 | `FocusResolution::RepairRequired` | 显式修复；`allow_degraded` 可见 | 不得静默降级 | 修复卡 | 03 L275-283 |
| 收件箱读/ack | `InboxItem` 存在 | 读≠ack；ack 记录 | `dedup_key` 去重 | inbox read/ack | 03 L325 |
| 证据下钻 | `EvidenceHandle` 可读 | 只读 | Missing/Moved 提示 | evidence drilldown | 03 L343 |
| 认领注意力 | Open 或 Claimed 过期 | claim TTL 60s、心跳 20s | 过期可重认领 | `kiana.attention.claim` | 04 L291 |
| 回答注意力 | 已认领 | 记录 outcome | 冲突回答拒绝 | `kiana.attention.response` | 04 L285 |
| 稍后/静默 | `on_silence` 已定义 | 显示默认动作 | 不可对不可逆动作默认 Proceed | `kiana.attention.timeout` | 04 L243 |
| 转交 | `HandoffPacket` | 明确新 owner | 冲突 owner 拒绝 | handoff | 04 L332 |
| 归档 Work | 非终态不可归档 | 可恢复（archived≠tombstone） | 并发归档 CAS | `/work archive` | 02 L443 |
| 导出/修复 | `NeedsManualReconciliation` | 导出快照；修复需确认 | 不自动重放 | export/repair | 02 L185 |
| 转移 owner | 24 的八步流程 | 10s 内中止 active Run；待审批 Superseded | 旧 owner 失去读 | TransferOwner | 24 |
| 改可见性 | Private/Tenant | 两阶段确认 | 缺失默认 Private | visibility | 24 D5 L178 |
| 生成分享 | 有 Work | 剥离凭据 | — | `/share` | 24 |
| 身份合并/解绑 | 双方同意，或一方确认+另一方重认证 | 冲突返回 409 | 冲突显示 | merge/unlink | 24 D3 L156 |

### 2.2 合同与计划

| 操作 | 前置条件 | 确认/撤销 | 冲突规则 | 协议命令/入口 | 来源 |
|---|---|---|---|---|---|
| 回答澄清 | `ClarificationRequest` 有效 | 记录答案；默认动作必须可见 | 1–3 问、2–4 选项 | contract clarify | 01 L956 |
| 批准合同 | status AwaitingApproval；hash 匹配 | 绑定 `approved_hash`；撤销需新记录 | hash 不符拒绝 | contract approve | 01 L1155/L1208 |
| 发起变更 | 合同存在 | Amend/Fork/Ask；影响集 `invalidates` | 变更需重新审批 | change request | 01 L1008 |
| 批准计划 | graph_rev/graph_hash 匹配 | 高亮 diff；信封变化必须重审批 | CAS 失败重载 | plan approve | 06 D16 L285/L288 |
| 拒绝计划 | 计划存在 | 记录原因 | — | plan reject | 06 L693 |
| 改目标 | 计划存在 | 新修订+重审批 | 信封字段变化 | change goal | 06 L693/D16 L285 |
| force-accept | 超过 `max_revisions=8` | 仅返回“当前合法修订+degraded” | 不执行未审批高风险变更 | force-accept | 06 D8 L215/L218 |
| 子计划下钻 | 显式权限 | 审计；不返回 transcript | 越权拒绝 | `project_subplan` | 06 D13 L261 |
| 查看修订 diff | 两修订存在 | 只读 | — | plan diff | 06 D8 L218 |

### 2.3 委派、运行时、Profile 与调度

| 操作 | 前置条件 | 确认/撤销 | 冲突规则 | 协议命令/入口 | 来源 |
|---|---|---|---|---|---|
| `task_send` | 子 Work/Run 存在 | 记录指导 | 同 Work 串行 | task_send | 07 D13 L624 |
| `task_wait` | 可等待 | 超时返回 | 不轮询 | task_wait | 07 D13 L624 |
| `task_interrupt` | 运行中 | 清待审批；保留记录 | 不影响其他 Work | task_interrupt | 07 D13 L624 |
| `task_resume` | 可恢复且 epoch 当前 | 新 Run | 撤销/已验收不可 | task_resume | 07 D13 L624 |
| `task_status` | — | 只读 | — | task_status | 07 D13 L624 |
| 复核 Continue/RequestEvidence/RequestChange/Replan/Revoke/Reassign | 有回执 | 建议权；Revoke 需确认 | 不读子 transcript | review | 07 D13 L625/D5 L312 |
| 认领交付物 | Ready、依赖满足、写范围无冲突、lease 空 | CAS；10min/60s | 冲突重试 | claim | 07 D10 L493 |
| 释放交付物 | 有 lease | 立即释放 | — | release | 07 D10 L493 |
| 撤销 | 父级权限 | Subtree/Leaf + reason；10s 宽限 | epoch fencing | revoke | 07 D9 L454-456 |
| 取消 Worker | 运行中 | 两阶段+salvage；不可撤销终态 | 终态只发一次 | cancel | 08 D9 L187 |
| 续跑 Worker | 同 pin、snapshot 可用 | 使用 ReturnView | hash 漂移拒绝 | resume | 08 D11 L203 |
| Profile 变更后重启 | 显式 `restart_as_new_run` | 旧 Run 标 superseded | 不得原地改 pin | restart | 08 D4 L147/L150 |
| Steer | `FactStale` | 注入 SteerMessage | 回执列 stale_facts | steer | 08 D8 L179 |
| `/profile why` | Profile 存在 | 只读 | — | `/profile why` | 09 D6 L485 |
| `profile diff` | 两 revision | 只读 | — | `profile diff` | 09 D6 L550 |
| allow_deprecated | Deprecated | 显式标记 | Retired 拒绝 | dispatch flag | 09 D2 L217 |
| pin | ≤3；Interactive 不可 | 超出先取消一个 | 冲突提示 | `/work pin` | 10 D2 L222 |
| 设置 deadline | 最多提升一带 | 不得到 Interactive | 过期 DeadlineMissed | deadline | 10 D2 L207/L223 |
| pause/resume | 安全点 | expected_epoch/revision CAS | 工具执行中途禁止 | `set_run_control` | 10 D14 L703 |
| run_now | lane 空闲，或已运行 | AlreadyRunning 由用户选择排队/打断 | 不推进周期、不耗预算 | run_now | 10 D10 L526-529 |
| `/scheduler status/explain` | — | 只读 | — | `/scheduler` | 10 L1370 |
| accept/abandon | 等验收 | 用户显式 | 释放 Work 额度 | accept/abandon | 10 D16 L800 |
| Unknown 对账 | `Unknown` occurrence | 显示 run 证据+对账按钮 | 不自动重放 | reconcile | 10 D11 L592 |
| 配置触发器 | — | 显式 AppendRun/CreateWork/FactRefresh | 重叠策略每触发器 | trigger config | 10 D9 L483-490 |

### 2.4 预算、上下文、事实与工作区

| 操作 | 前置条件 | 确认/撤销 | 冲突规则 | 协议命令/入口 | 来源 |
|---|---|---|---|---|---|
| 查看预算 | 有 Work | 只读 | — | budget status | 11 L922 |
| TopUpTemporary/Permanent | `BudgetBlocked` | 需确认；记录来源 | 不得绕过硬闸 | top-up | 11 D12 L496 |
| AcceptPartial | 预算不足 | 明确将导致 Unverified | 不改验收结论 | accept-partial | 11 D12 L496 |
| Wait | `BudgetBlocked` | 稍后重试 | — | wait | 11 D12 L496 |
| 取消 reservation | 超时/取消 | Released | TTL 120s | release | 11 D3 L184-187 |
| `context_expand` | 有预算、2 次/回合、8k | 显式；记录 | 超限拒绝 | context_expand | 12 D8 L289-293 |
| 重新编译上下文 | attestation 过期/不匹配 | 需确认 | attestation 一次性 | recompile | 12 D9 L301-305 |
| 查看编译报告 | — | 元数据 | 不显示正文 | compile report | 12 D12 L337-339 |
| 事实纠正/标记 | `FactVersion` | 记录来源与 confidence | 不改历史版本 | fact correct | 13 |
| 查看失效报告 | — | 影响集 | — | invalidation report | 13 D6 L225-245 |
| FactGrant 授予/撤销 | 按 D12 | 显式、可撤销 | 范围限制 | grant | 13 D12 L324-328 |
| 候选审核 | 隔离的 `FactCandidate` | Admit/Annotate/Suppress/ForceReRead | 不静默注入 | candidate review | 13 D11 L314-323 |
| workspace bind | `RootSet`/`BindingScope` | 只能收紧 | mismatch 拒绝 | bind | 14 D11 L363-367 |
| 获取/释放 lease | 无写者或持有者 | WriterToken 唯一 | 冲突拒绝 | lease | 14 D13 L403-406 |
| merge | 持有 lease | 不自动解决；冲突需人 | 冲突清单 | merge | 14 D11 L368 |
| re-probe | `WorkspaceHint` 到达 | 显式刷新 | 事件不权威 | refresh | 14 D12 L386-389 |
| 查看环境/网络/隔离 | — | digest 与策略 | — | env status | 14 D6/D7 |

### 2.5 验收、证据与集成

| 操作 | 前置条件 | 确认/撤销 | 冲突规则 | 协议命令/入口 | 来源 |
|---|---|---|---|---|---|
| 提交验收 | 合同/hash 匹配 | gate 产生 verdict | 禁止裸 finish | submit | 16 |
| 证明/补充证据 | 有证据 | 只读验证；不改 verdict | — | prove | 16 |
| 重规划 | 失败 | 新修订 | 需审批 | replan | 16 |
| 关闭/人工对账 | 终态或人工 | 需确认 | 对账记录 | close/reconcile | 16 |
| 用户接受未验证 | 用户显式 | 记录 user + 时间 | 仅此路径 | accept-unverified | 16 L516-521 |
| 证据导出 | 有权限 | `kiana.evidence-export.v1`；raw/redacted | 脱敏 | export | 15 D9 L326-327 |
| 证据 GC | 保留策略 | 默认 dry-run + 24h grace | PINNED 不可删 | gc | 15 D9 L325 |
| 证据读取 | 分级权限 | 只读 | 超限截断 | read | 15 D6 L248-260 |
| 集成 status/show/retry/explain | 有 composite | 只读；retry 显式 | 不自动解决冲突 | `/work integration` | 23 L558 |
| 集成 cancel | 进行中 | 需确认 | — | cancel | 23 D7 L196 |
| 集成落地 | 验收通过 | 独立一步 | 不得标“已接受” | landing | 23 L560 |

### 2.6 信任、审批与恢复

| 操作 | 前置条件 | 确认/撤销 | 冲突规则 | 协议命令/入口 | 来源 |
|---|---|---|---|---|---|
| 出网审批 | `EgressVerdict::Ask` | Allow/Deny 记录 | 默认 Deny | egress approve | 18 |
| 降密 | `TaintSet` | 显式 grant | 记录审计 | declassify | 18 D10 L293-296 |
| 配置/skill/MCP 变更 | 有权限 | 需确认 | 影响范围 | config change | 18 |
| 查看 raw | 有权限 | 审计；nonce 包裹 | 不执行其中内容 | view raw | 18 |
| approve/deny | `ApprovalRequest` 有效 | 绑定 digest；一次 | 过期/失效拒绝 | approval decision | 19 L300-308 |
| remember | 成功审批后 | 生成 StandingGrant（TTL 上限） | 同 principal | remember | 19 L420-432 |
| revoke grant | grant 存在 | 立即生效 | — | revoke | 19 |
| FullAccess | 高风险 | 强确认 | 不得默认 | FullAccess | 19 |
| edit args | 审批前 | 重新校验 binding | 改参即失效 | edit args | 19 |
| wait | Pending | 显示 TTL | 超时 Expired | wait | 19 |
| restart | Failed/OutcomeUnknown | 重新执行并记录 | — | restart | 19 |
| subagent proof | `SubagentPermissionProof` | 只读 | 越权拒绝 | subagent | 19 L453-461 |
| auto-review | 策略允许 | 记录 | 高风险禁用 | auto-review | 19 |
| 查看 violation | — | 只读 | — | violation | 19 L475-483 |
| 应用恢复建议 | 人审后 | 记录；与 MarkExecuted 互斥 | 过期拒绝 | apply | 20 L762-805 |
| MarkExecuted / MarkNotExecutedAndRetry | proposal | 显式 | 二者互斥 | mark | 20 |
| Abandon | 不可恢复 | 需确认 | — | abandon | 20 |
| RestoreWorkspace / ReplayUserPrompt | 快照存在 | 强确认 | 不改历史 | restore/replay | 20 |
| ClearDeadLetter | 有死信 | 需确认 | 不删审计 | clear | 20 D9 L548-552 |

### 2.7 记忆、审计、评测与存储

| 操作 | 前置条件 | 确认/撤销 | 冲突规则 | 协议命令/入口 | 来源 |
|---|---|---|---|---|---|
| memory list/show/search/why/diff/export | 有权限 | 只读 | — | CLI/RPC | 17 |
| 纠正记忆 | Current | 记录来源；旧版 Historical | 不改历史 | correct | 17 |
| 删除（3 种） | 有权限 | 需确认；TombstoneV2 + DeletionReport | PINNED 不可 | delete | 17 L576-588 |
| suppress 候选 | 候选存在 | 显式 | — | suppress | 17 |
| 提案批准 | `MemoryProposal` | 人审 | 不得静默写 | approve | 17 L553-559 |
| grant | 按 scope | 记录范围 | — | grant | 17 L590-599 |
| 查看冲突 | `ConflictRecord` | why 解释 | — | why | 17 D6 L235 |
| 审计 query/status/verify/export | 有权限 | keyset 分页 | 不改写 | CLI | 21 D13 L253 |
| projection/execution replay | `ReplayPlan` | 执行重放无模型/副作用 | 只读 | replay | 21 L503-510 |
| 敏感查询 | 权限 | 审计 | — | query | 21 D14 L268 |
| eval run/record/check/ledger/evidence | 入口存在 | 记录不可篡改 | 不得自 PASS | CLI | 22 |
| storage status/doctor/verify/migrate/backup/restore/gc/compact/retention/explain_acceptance | 有权限 | migrate/restore 强确认 | journal 回放；不自动丢数据 | CLI | 25 L983-995 |

### 2.8 通知、组合与连接器

| 操作 | 前置条件 | 确认/撤销 | 冲突规则 | 协议命令/入口 | 来源 |
|---|---|---|---|---|---|
| ack Seen/Dismissed/Acted | 有通知 | 三者分离；unread 只由 Seen 消除 | Dismissed 不减未读 | notify ack | 27 D9 L506-508/L527 |
| 全部清除 | 有通知 | 需确认 | 不删审计 | clear all | 27 |
| 打开 deep link | `LinkResolution::Valid` | preselect，不自动切焦点 | 过期给 banner | open | 27 L441-442 |
| 端点 register/disable/revoke | 有权限 | revoke 立即 | — | endpoints | 27 |
| notify status/failed/audit/explain | — | 只读 | — | `notify.*` | 27 D10 L547-548 |
| portfolio relate/unrelate | 有 Work | 只改关系，不产生授权 | — | `/work relate` | 28 L825 |
| portfolio claim/release | 资源 | CAS/见证 | 冲突显示 | claim | 28 D3 L174 |
| portfolio pin/unpin/deadline/archive | 有 Work | pin 只改 overlay | 不影响 focus | `/work pin` | 28 D10 L284-291 |
| portfolio status/conflicts/explain | — | 只读 | — | `/portfolio` | 28 L834 |
| merge/split | 有成员 | 审批绑定 request_key+版本+watermark | 冲突拒绝 | merge/split | 28 D13 L329-333 |
| connector install | 未安装 | 需确认；PKCE | 600s 超时 | install | 29 D5 L258-264 |
| reauth/step-up | NeedsReauth | 显式 | 600s | reauth | 29 |
| 批准不可逆 | EffectClass 不可逆 | 一次性绑定 effect_id/intent_digest/approval_id | 过期失效 | approve | 29 D12 L486-496 |
| 对账效果 | NeedsManualReconciliation | 人工确认 | 不自动重放 | reconcile | 29 D11 L443-453 |
| disconnect（单 Work/全局） | 有连接 | 需确认；撤销 grant | 立即撤销 token | disconnect | 29 D17 L649-663 |
| provider revoke / kill switch | — | 强确认 | 全局生效 | revoke | 29 |
| connector audit export/retry | 有权限 | 只读/重试 | 不重复不可逆 | export/retry | 29 |

---

## §3 前台硬规则（R1–R102）

> 每条规则在 UI 上必须可验证（有可见状态、禁用理由或确认步骤）。来源可能是模块决策，也可能是契约文件 §6 的合并红线。

### A. 权威与状态

- **R1** “完成”按 §1.1 四层显示，禁止合并为单一“完成”。（g2 §6.3 L403；02 L266-283；15 D10 L343-345）
- **R2** `Accepted/Rejected` 只由 acceptance gate 写；`UserAcceptedUnverified` 只由用户写。（02 L279；06 D7 L200；16 L771）
- **R3** 审批不等于验收；批准计划不产生 `Accepted`。（06 D16 L285/L288；16 D14 L604）
- **R4** A2A `COMPLETED` 只能映射 `Verifying/Submitted`；远端结果不得直接 `Accepted`。（09 D10 L740）
- **R5** 不得用旧批准执行信封外变更；信封变化必须新修订 + 重审批。（06 D16 L285；01 L1208）
- **R6** epoch 变化后旧审批作废，UI 必须提示“需要重新确认”。（10 D14 L729；07 D9 L455）
- **R7** Markdown、`plan-mode`、叙述只是展示，不作执行权威；执行语义只读结构化字段。（06 L693/L714；06 D2 L153）
- **R8** 客户端不得回写派生视图（`ProgressView`、`ImpactReport` 等只读）。（06 D12 L253）
- **R9** 最新失败、未知、partial 不得隐藏；partial 必须列 missing。（06 D12 L256；08 D11 L203；13 L736）
- **R10** 状态词表不得跨模块直译；必须按 §1.1 映射并标注来源模块。（g2 §6.1 L383）
- **R11** `Unverified` 不得显示为 Accepted/Passed；保持 Submitted 并显式标记。（06 D7 L210；16 L728）
- **R12** 迟到/历史结果只能标 Historical/Superseded/Archived，不覆盖当前状态。（06 L698；20 D3 L253；07 D9 L455）

### B. 计划与合同

- **R13** `PlanDocument` 与结构化 `PlanGraph` 同时展示，绑定同一 `graph_hash`。（06 D2 L153；L553-560）
- **R14** 修订 diff 必须渲染并高亮；审批视图必须可读 diff。（06 D8 L218；D16 L288）
- **R15** 计划审批绑定 `graph_rev+graph_hash`；修订按 `expected_graph_rev` CAS。（06 D8 L215；D16 L285）
- **R16** force-accept 只返回“当前合法修订+degraded”，不自动执行未审批高风险变更；默认 `max_revisions=8`。（06 D8 L215/L218）
- **R17** 并行准入必须同时满足独立验收、写集两两不相交、跨分支接口冻结、收益大于协调成本、未超上限；Merge 节点在组合版本上验收。（06 D10 L231-237）
- **R18** 子计划默认有界；`Drilldown` 需显式权限并审计，不返回 transcript。（06 D13 L261）
- **R19** 合同批准绑定 `approved_hash`；hash 漂移必须显示 `ContractDriftEvent` 并使旧批准失效。（01 L1155/L1208/L1225）
- **R20** 澄清请求 1–3 问、2–4 选项、`default_action` 必显；`Assumption` 四态可见。（01 L956/L794）

### C. 委派、运行时与 Profile

- **R21** 子 Work 不进 focus 列表，只在 `/work tree` 与父 Work 下展示；`/work use` 仅 root。（07 L161）
- **R22** 子级最多 `Submitted`；`Accepted/Rejected/Unverified` 由独立验收门给出。（07 D5 L308-313）
- **R23** 子级无用户通道，回执不是答复；父级综合对外。（07 L1235）
- **R24** 子级权限只能收窄，不继承父审批；Sub-PM 不得代批。（07 D7 L377/L384/L410）
- **R25** 交付物认领必须 CAS；lease 10min、心跳 60s 可见。（07 D10 L493）
- **R26** 进度板 20 条/16KB、revision CAS；`available=false` 必须区别于空板。（07 D10 L495）
- **R27** 预算耗尽 → `Cancelled{BudgetExhausted}` + `Partial`，不记 Failed。（07 D8 L418）
- **R28** 撤销先增 epoch、取消 token、撤 capability、清待审批；10s 宽限；晚到回执标 superseded。（07 D9 L454-456）
- **R29** Worker 取消两阶段并 salvage；客户端断开只影响订阅，不取消后台 Run。（08 D9 L187）
- **R30** 通知固定字段：work_uid/work_id/run_id/profile_hash/terminal/reason/artifact_locators，不带原始输出。（08 D9 L187）
- **R31** `WorkerEvent` 是进程内 broadcast；跨进程推送前必须转可序列化信封。（08 L494-510；g2 §6.7 L442）
- **R32** Profile 显示 `id@revision#hash`；`ResolutionReport` 与 `/profile why` 必须可见。（09 D6 L485/L498/L499）
- **R33** 漂移 P0–P3：P2 旧 Run 标 Interrupted/Superseded，不标 failed，并提示重审批；纯收窄免重审批但必须新 Run。（09 D2 L207-215）
- **R34** Deprecated 新派发警告、Retired 拒绝；`allow_deprecated` 必须显式。（09 D2 L217）
- **R35** `latest/default` 只在创建新 Work 时解析一次；resume 永不重解析。（09 D6 L484）

### D. 调度

- **R36** accepted ≠ started；先返回 `Accepted{occurrence_id}`，启动通过事件/查询获得。（10 D14 L737/L705）
- **R37** 审批等待不是优先级带、不占 executor 槽；不得显示为抢占关系。（10 D2 L209）
- **R38** ETA 只显示桶，不显示倒计时承诺。（10 D6 L375）
- **R39** 拒绝必须给 `RejectReason` 与可执行选项；并行不支持时返回 `ParallelUnsupported`/`Degrade{allowed_workers=1}`。（10 D6 L374；L1098-1108；D15 L746-749）
- **R40** `Unknown` occurrence 必须显示“可能已执行，需要确认”+ run 证据+对账入口。（10 D11 L592）
- **R41** 补跑标 `catch_up` 与“补跑”标签并显示补跑次数；`Coalesce` 显示合并次数。（10 D12 L617/L629；D10 L542）
- **R42** band/queue/ETA 不入 Work header；`pause` 必须在 header 可见。（10 L1267/L1268）
- **R43** 首版只支持单机单进程派发；桌面 sidecar 仅 P2，不得未持锁派发。（10 D14 L715/L728）

### E. 预算、上下文、事实与工作区

- **R44** 预算是硬闸：`MicroUsd` i64；不足不得 dispatch；未定价 `Unpriced` 显示 `price_version`，不与定价预算直接比较。（11 D1 L117-118/L121；D12 L494）
- **R45** `effective_remaining` 取最紧祖先；UI 显示层级与来源，而不是单一数字。（11 D2 L147-155）
- **R46** 预算告警 0.5/0.8 各提示一次并给固定文案；telemetry 不含 work_uid 或用户文本。（11 D12 L495/L497/L499）
- **R47** 预算不足导致验收 `Unverified`，不得降级为 Passed；验证预留 15% 不得挪用。（11 D8 L359-360）
- **R48** 降级 0–6 级必须可见，不得静默降级。（11 D8 L351-358）
- **R49** 取消/超时须释放 reservation 并显示 Settled/Released；TTL 120s。（11 D3 L184-187；L705-710）
- **R50** 上下文 `attestation` 一次性；过期/不匹配必须重编译并显示错误与下一步。（12 D1 L164-166；D9 L301-305）
- **R51** `ScopeStatus` 4 态可见；`FocusRequired` 不落盘也要提示选择 Work。（12 D2 L176；g3 L612）
- **R52** `CompileReport` 只含元数据，不展示敏感正文。（12 D12 L337-339）
- **R53** 窗口 `warn_at/compact_at` 10% 滞回；pins 永不裁剪；压缩 L0–L3 可见。（12 D6 L249-262）
- **R54** WorkerReceipt 语义槽 ≤2000 tokens；`context_expand` 每回合 2 次/8k 限额可见。（12 D5 L237；D8 L289-293）
- **R55** `FactVersion` 必须显示 `Confidence` 与 `UnknownReason`；分数只用于排序，不显示为质量分。（13 L476-481/L500）
- **R56** `DecisionState::NeedsReview` 必须显示解释；冲突集必须可解释。（13 D8 L272-278；L516-528）
- **R57** 失效检查预算 T0/T1/T2：200/Work、20/decision、20k tokens、120s；超限显示“检查未完成”。（13 D9 L282-298）
- **R58** `FactCandidate` 必须隔离；`FactGrant` 必须可见并可撤销。（13 D11 L314-323；D12 L324-328）
- **R59** `WorkspaceRevision` 无 dirty 位；`Coverage` gap 与 Opaque≠checked 必须显示。（14 D1 L146-148；D3 L169-175）
- **R60** `IsolationTier`、`NetworkPolicy`、`EnvironmentIdentity` 必须显示；tag 仅展示，digest 才是身份。（14 D4 L205-219；D6 L249-255；D7 L283-292）
- **R61** secret 只显示 `ksh:<handle>:<nonce>`；`secret_exposure_suspected` 立即告警。（14 D8 L304-310）
- **R62** 写入唯一权威是 `WorkspaceLease`+`WriterToken`；`MergeOutcome` 不自动解决冲突。（14 D13 L403-406）
- **R63** `BindingScope` 只能收紧；`BindingMismatch` 7 类必须显示。（14 D11 L363-367；L501-527）
- **R64** `WorkspaceChangeEvent`/Hint 不权威，必须 re-probe 后才能更新 UI。（14 D12 L386-389）

### F. 证据、验收与集成

- **R65** Receipt 12 字段、`ConclusionKind` 7 值；Receipt 不是验收。（15 L574-586/L552-555；D10 L343-345）
- **R66** `EvidenceId` 内容寻址；旧证据不得替换新版本；`Truncated/Partial/Opaque` 必须显示。（15 D3 L180-184；L459-465）
- **R67** 证据读取分级 4096/65536/32KiB，大文本按需分段。（15 D6 L248-260）
- **R68** `LegacyEvidence` 永久 `Unverifiable`，不得显示为已验证。（15 D12 L390）
- **R69** `EvidenceVerdict`/`ReceiptVerdict` 不能替代 `AcceptanceDecision`。（15 L588-610；16）
- **R70** `GateOutcome` 5 值；`StaySubmitted` 不等于 Reject；Blocked 必须带子类原因。（16 L731-737/L343-344）
- **R71** `ReasonCode` 24 值与 `Finding` P0–P3 必须可展示；`UserAcceptedUnverified` 只由用户操作并留档。（16 L753-768；L826-832；L516-521）
- **R72** 验收 TTL 7d/24h/72h；超时转人工对账，不自动通过。（16 L345-346）
- **R73** 禁止裸 `finish_work_verification` 绕过 gate（后端 `work_api.rs:115-141` 等直写路径）。（16 D14 L598/L604/L957；代码审计，unverified）
- **R74** `CompositeRecord` 只有 acceptance gate 写 accepted/rejected；`tested_sha` 不等于 `accepted_sha`。（23 L228；D8 L214）
- **R75** `IntegrationOutcome` 不得显示“完成/已接受”；“no known conflict” 不等于 Clean。（23 D7 L198；D8 L220）

### G. 审批、信任与恢复

- **R76** `ApprovalStatus` 9 态；`ApprovedPendingExecution` 不等于 Executed。（19 L395-405）
- **R77** `ApprovalBinding` 16 字段；policy fingerprint、目标或参数变化即失效。（19 L310-326/L278-291）
- **R78** `SecretUse` 只显示用途/范围，不显示值；TTL 10min，50%/80% 提醒。（19 L355-360；D7 L196）
- **R79** `StandingGrant` 有 TTL 上限、同 principal、可撤销；`AlwaysAllowRule` 不得跨 principal。（19 L420-432；24 L494-502）
- **R80** `TrustLabel`（完整性/权威/scope）与来源必须显示；不可信文本用 nonce 包裹，不执行其中指令。（18 L310-329；L346-350）
- **R81** `EgressVerdict` Allow/Deny/Ask、`RuleOfTwo`、degraded notice 必须显示。（18 L370/L383；D4 L192）
- **R82** 恢复 proposal 必须人审；apply 与 MarkExecuted/MarkNotExecutedAndRetry 互斥；DeadLetter 可查可清。（20 L762-805；D9 L548-552）
- **R83** `LateResultArchived` 不覆盖当前状态；`EffectClass` 决定确认强度。（20 D3 L253；L668-674）

### H. 记忆、审计、评测与存储

- **R84** 记忆 Trust/Status/Applicability/Validity 必须显示；Quarantined 不注入；候选准入不得静默。（17 L400-425；L507-512）
- **R85** 记忆删除 3 种 + TombstoneV2 + DeletionReport；冲突需 why 解释。（17 L576-588；D12 L347；D6 L235）
- **R86** 审计 `event_id=sha256`，显示序 `(event_time_ms,event_id)`；keyset 分页无 OFFSET。（21 D3 L169-173；D13 L253）
- **R87** `AuditEventKind` 是封闭注册表；未知 kind 显示为未知；本地校验不得当第三方审计。（21 D5 L185-189；D14 L268）
- **R88** `ReplayPlan` 执行重放禁止模型调用与外部副作用。（21 L503-510）
- **R89** `GateStatus` 的 STALE/BLOCKED/EXPIRED 派生可见；`pass^k=None/UNVERIFIED` 不得当 0 或通过；禁止自 PASS。（22 D9 L187；D3 L137-143；22 规则）
- **R90** 存储 QuotaWatermark 4 级，critical 不丢关键数据；retention 只能延长；备份必须标 credentials/personal data。（25 D6 L437-483；L822-853；L934-963）

### I. 模型、通知、组合与连接器

- **R91** 模型 fit 无评分/星级/排名；Unknown fail-closed；替换显式；耗尽给 partial+unknowns。（26 D1 L117/L119；D3 L184；D5 L251）
- **R92** 模型 fingerprint 变化触发 `CapabilityDrift`；旧 Run 标 Interrupted/Superseded。（26 D2 L152）
- **R93** 通知失败不阻塞 Work、不改状态；不承诺零重复；Seen/Dismissed 不是行状态，unread 只由 Seen 消除。（27 D1 L217-218；D4 L325；D3 L274；D9 L506-508）
- **R94** 外部渠道只读 Open，Approve/Deny 仅 in-app；deep link 只 preselect，不自动切焦点，过期给 banner。（27 L1007/L441-442）
- **R95** 通知字段白名单/长度上限，无敏感内容；进度合并 30s/5min/max20，非进度不合并。（27 D8 L471-479；D5 L355-357）
- **R96** Portfolio pin ≠ focus；pin 为 per-principal overlay；`ConflictConstraintSet` 不含 priority/rank/eta/victim/blocked/pause。（28 D10 L284-291；D12 L311-315）
- **R97** 连接器 6 态；NeedsReauth/Disconnected 必须可操作；`ConnectorError` 11 类脱敏展示。（29 L1098-1118；L968-1013）
- **R98** 不可逆效果必须绑定 `effect_id/intent_digest/approval_id` 且一次性；`NeedsManualReconciliation` 必须人工对账；kill switch 可用。（29 D12 L486-496；D11 L443-453；D17 L649-663）

### J. 协议与工程约束

- **R99** 所有落盘/协议/模型 JSON 走 `kiana-json`；事件/快照必须版本化并带 seq/watermark。（工程硬约束；03 L360；g1 §7 L504-515）
- **R100** 取消沿 `CancellationToken` 传递，不用轮询/超时替代；单线程 `LocalSet` 不变。（08 L588；g2 §6.13 L497）
- **R101** 新增依赖须同步 `ARCHITECTURE.md` 附录 A；不升级版本；`tauri` 不进根 workspace。（工程硬约束）
- **R102** 每个面板显示来源版本（`graph_rev`/`PlanBoard.revision`/`scheduler_epoch`/`manifest_sha256`/`ProfilePin`），禁止跨版本拼接。（g2 §6.8 L452，建议）

---

## §4 推送事件与快照字段清单

### 4.1 唯一已定义的快照/增量协议：03 前台协议

| 消息 | 字段 | 说明 | 来源 |
|---|---|---|---|
| `ForegroundSnapshot` | `schema_version`、`session_id`、`watermark_seq`、`focus`、`candidates`、`inbox_counts`、`work_views`、`incomplete` | 前台首次/重连的全量视图；`focus` 是必填 `FocusResolution`（`None` 为 `{"resolution":"none"}`，不得为 null）；`work_views` 是 `WorkForegroundView[]`（11 字段，含元素级 `incomplete`；`WorkTimelineView[]` 已废止，见 WP21 §6.5.1）；顶层 `incomplete` 表示裁剪或未知枚举 | 03 L360；wire 形状以 WP21 v2 §6.5 为准 |
| `ForegroundDelta` | `from_seq`、`to_seq`、`events[]` | 增量；客户端用 `watermark_seq` 对齐，缺口需重新拉快照 | 03 L369 |
| `ForegroundEvent` | `focus_changed` / `entry_appended` / `inbox_added` / `inbox_read` / `receipt_status_changed` | 五类事件（v3 wire 为 snake_case）；`receipt_status_changed` 与后台回执共用 | 03 L371；WP21 §6.6 |
| `Lane` | UserInput=0 / Foreground=1 / Background=2 | 会话通道优先级，不是投递级别 | 03 L380 |
| 自定义事件 | `kiana.foreground.inbox_read`、`kiana.foreground.attribution_fix`；回执复用 `kiana.background-task`（带 `workUid`/`receiptId`） | 事件名与字段 | 03 L396 |

03 没有 schema version（03 L226）；02 也缺客户端 delta schema（02 L155）。v3 由 WP21 §6.5 统一补齐 `schema_version`、顶层与元素级 `incomplete`、`FocusResolution` 必填形状；本表上行已按 v3 更正，03 的原始字段名只作溯源（见 4.2 的统一信封）。

### 4.2 统一事件信封（建议，基于 g1 §7）

模块各自定义事件名，但没有统一 wire schema（g2 §6.7 L442；g3 L859-873；g4 §7）。建议所有推送使用下列信封，字段名沿用 g1 §7 L504-515：

| 字段 | 必填 | 语义 | 来源 |
|---|---|---|---|
| `schema_version` | 是 | 信封版本 | g1 §7 |
| `kind` | 是 | 事件/快照类型 | g1 §7 |
| `work_uid` | 是 | 归属 Work | g1 §7；07 L1057-1069 |
| `contract_version` / `contract_hash` | 是 | 合同绑定 | g1 §7 |
| `revision` | 是 | 对象修订（plan/graph 等） | g1 §7 |
| `owner_epoch` | 是 | owner fencing | g1 §7；24 |
| `seq` / `watermark` | 是 | Work 内单调序号/水位 | g1 §7；03 L360；09 L960-967 |
| `origin{device_id, client_session_id}` | 是 | 来源设备与会话 | g1 §7；24 |
| `request_id` / `receipt_id` / `evidence_id` / `run_id` / `task_id` / `approval_id` | 按需 | 关联 id | g1 §7 |
| `status` / `blocking` / `delivery_level` / `deadline_at` / `claimed_by` / `claim_epoch` / `on_silence` / `severity` | 按需 | 注意力/审批语义 | g1 §7；04 L247 |
| `invalidates[]` | 按需 | 本事件使哪些视图失效 | g1 §7 |
| `evidence_refs[]` | 按需 | 证据引用 | g1 §7 |

编码必须走 `kiana-json`；枚举值只能来自模块原文，不得新增（g1 §7）。`schema_version` 与 `seq` 是所有模块接入的前置条件。

### 4.3 模块事件清单

| 模块 | 事件名 | 传输/备注 | 来源 |
|---|---|---|---|
| 01 goal-contract | `ContractChanged`、`ContractDriftEvent`、`AssumptionRefuted`、`ClarificationRequest`、`ContractApproval`、`ApprovalRecord` | 只有事件名，无 payload schema | 01 L1202/L1225/L1210/L1207/L1208 |
| 02 work-ledger | `JournalRecord`（账本记录） | 无客户端 delta schema | 02 L152/L620；L155 |
| 03 conversation-focus | `ForegroundSnapshot`、`ForegroundDelta`、`ForegroundEvent` 5 类 + 自定义 2 个 | 唯一完整快照协议；无 schema version | 03 L360-396/L226 |
| 04 human-attention | `AttentionRequested`、`Answered`、`Claimed`、`TakeoverChanged`；自定义 `kiana.attention.request/response/claim/timeout/takeover` | 无统一快照 | 04 L363/L228-232/L294 |
| 05 pm-orchestrator | 无事件 schema | 仅有 PM 轮次/决策对象 | 05 L362-367 |
| 06 plan-task-graph | `PlanRevisionAppended`、`TaskAttemptStarted/Finished`、`TaskSubmitted`、`TaskAccepted/Rejected`、`TaskInvalidated`、`TaskSuperseded`、`ReplanSuggested`、`PlanApproved`、`SubPlanProjected` | 走 Work 事件协议版本门控；旧消费者忽略未知 type | 06 L696 |
| 07 worker-delegation | `DelegationRequested/Denied/Created`、`ChildRunStarted/Finished`、`PlanPatchApplied`、`PlanReviewRequested`、`ReceiptSubmitted/Rejected`、`DeliverableClaimed/Released/Blocked`、`ContractChangeRequested`、`DelegationRevoked`、`GoalChanged`、`BudgetReserved/Refunded/Exhausted` | 均带 `parent_work_uid/contract_id/epoch` | 07 L1057-1069 |
| 08 worker-runtime | `Started{manifest_sha256}`、`TurnStarted{turn}`、`ToolFinished{tool,evidence,status}`、`FactStale{facts,checked_at_ms}`、`ApprovalRequested{request_id,tool}`、`BudgetWarning{used,limit,kind}`、`Salvaged{partial}`、`Terminal{receipt}` | 进程内 broadcast，不可直接跨进程 | 08 L501-510 |
| 09 agent-profile-sdk | `WorkEventV2{seq,at_ms,run_id,call_id,stream_id,kind}` | 有 seq/stream；`GetRun` 返回 last_seq/terminal | 09 L960-967/L338 |
| 10 work-scheduler | `TriggerMissed`、`WorkRejected`、`WorkPaused`、`UnknownOccurrence` → human-attention；`RunTerminal{run_id,outcome,usage}`、`OwnerChanged{work_uid,epoch}`、`ApprovalExpired` | 只发事件不投递；谁推送客户端未定义 | 10 L1287/L1276 |
| 11 budget-governor | `BudgetEvent`（12 类） | — | 11 L820-831 |
| 12 context-compiler | 无事件定义 | 只有报告/错误 | 12 |
| 13 fact-version-graph | `FactEvent`（11 类） | — | 13 L582-593 |
| 14 workspace-environment | `WorkspaceChangeEvent`（+ ChangeClass 11 + WorkspaceHint） | 事件不权威，需 re-probe | 14 D12 L384-389 |
| 15 receipt-evidence | 无事件定义 | — | 15 L663 |
| 16 acceptance-gate | `AcceptanceEvent`（7 类）+ attention 5 类 | 快照 `AcceptanceSnapshot` | 16 L911-919/L900/L899 |
| 17 memory-rag | 无事件枚举 | — | 17 L232 |
| 18 trust-boundary | 事件在 L320-327（名称未逐条复核，`unverified`） | — | 18 L320-327 |
| 19 approval-center | `approval.pending` / `approval.resolved` / `approval.expired` | — | 19 L523 |
| 20 recovery-failure | work/recovery 事件（L332，名称未逐条复核，`unverified`） | — | 20 L332 |
| 21 audit-trace | 无 push 事件；`EventFeed` 不是审计存储 | — | 21 L572 |
| 22 eval-and-gates | 无 push 事件 | — | 22 |
| 23 change-integration | `IntegrationEvent`（7 类） | 无 client push | 23 L532-540 |
| 24 identity-continuity | 无 push 事件 | — | 24 |
| 25 data-lifecycle | `StorageEvent{root_id,seq,at_ms,store,reason_code}` | — | 25 L1018 |
| 26 model-capability-fit | `ModelFitSelected`、`Substitution`、`AdaptationApplied`、`Degraded`、`Exhausted`、`ConstraintConflict` | 无 payload/快照；无 UI landing | 26 D8 L356 |
| 27 notification-delivery | `notify.attempt_failed`、`notify.parked`、`notify.expired`、`notify.acked` | 无 `notify.created`/`superseded`；无 in-app 中心 | 27 D10 L549 |
| 28 work-portfolio | schema 名 `portfolio.snapshot.v1`、`portfolio.event.v1` | 只有 schema 名，无字段表 | 28 L345-351 |
| 29 connector-lifecycle | 无事件/RPC/快照定义 | 仅 kiana-host webhook 落地 | 29 |

### 4.4 模块快照/视图清单

| 模块 | 快照/视图 | 关键字段 | 来源 |
|---|---|---|---|
| 03 | `ForegroundSnapshot` | 见 4.1 | 03 L360 |
| 04 | 无统一快照 | `AttentionRequest` 单条 | 04 L294 |
| 06 | `PlanView` / `ProgressView` / `SubPlanProjection` / `ImpactReport` / `AcceptanceBinding` | 见 §1.3 | 06 L505-573 |
| 07 | Work 树 / `PlanBoard` / 交付物表 / `ProgressBoard` / `WorkReceipt` | 见 §1.4 | 07 L730-945 |
| 08 | `WorkerReceipt` / `StartManifest` / `PartialInfo` / `ArtifactRef` | 见 §1.4 | 08 L411-466 |
| 09 | `ProfilePin` / `ResolutionReport` / `ProfileDrift` / `WorkResultV2` | 见 §1.4 | 09 L898-986 |
| 10 | `SchedulerView` / `Occurrence` / `LaunchGrant` / `QueueTicket` / `WorkSchedulingRef` | 见 §1.5 | 10 L911-1264 |
| 11 | `BudgetSnapshot` / `WorkBudgetSummary` / `RunBudgetTerminal` | 见 §1.6 | 11 L840/L922 |
| 12 | `CompiledRequest` / `ContextRevision` / `CompileReport` | 见 §1.6 | 12 L380-499 |
| 13 | `FactVersion` / `DecisionNode` / `AdmissionReport` / `InvalidationReport` | 见 §1.6 | 13 L483-629 |
| 14 | `WorkspaceRevision` / `RootSet` / `BindingMismatch` / `ArtifactManifest` | 见 §1.6 | 14 L485-527 |
| 15 | `EvidenceManifest` / `EvidenceRecord` / `Receipt` | 见 §1.7 | 15 L467-586 |
| 16 | `AcceptanceSnapshot` | 见 §1.7 | 16 L899 |
| 17 | `MemoryEntryV2` / `AdmissionReport` | 见 §1.9 | 17 L446-529 |
| 18 | `SourceEnvelope` / `TrustLabel` | 见 §1.8 | 18 L310-352 |
| 19 | `ApprovalDisplay` / `PolicySnapshot` | 见 §1.8 | 19 L278-353 |
| 20 | `RecoveryReport` / `WorkRecoverySummary` | 见 §1.8 | 20 L811-836 |
| 21 | `AuditEvent` / `WorkAuditBundleV1` | 见 §1.9 | 21 L328-498 |
| 22 | `GateRecord` / `EvalReport` | 见 §1.9 | 22 L394-442 |
| 23 | `CompositeRecord` / `IntegrationOutcome` | 见 §1.7 | 23 L226-424 |
| 24 | `WorkHeaderV2` / `WorkScopeHeader` | 见 §1.2 | 24 L436-478 |
| 25 | `StoreStamp` / `GcPlan` / `QuotaDecision` / `BackupManifest` | 见 §1.9 | 25 L763-963 |
| 26 | `FitDecision` | 见 §1.10 | 26 L566-577 |
| 27 | `RecipientProjection` | 见 §1.10 | 27 L868-880 |
| 28 | `PortfolioSnapshot` | 见 §1.10 | 28 L572-582 |
| 29 | `ConnectorStatusProjection` / `EffectJournalEntry` | 见 §1.10 | 29 L1126-1127/L443-453 |

### 4.5 watermark、重放与一致性

1. `ForegroundSnapshot.watermark_seq` 是客户端唯一可用的重放锚点；`ForegroundDelta.from_seq/to_seq` 必须连续，缺口重新拉快照（03 L360-369）。
2. 09 的 `WorkEventV2.seq` 与 `GetRun.last_seq/terminal` 可用于 Run 级对账；事件可能丢失，终态+账本才是权威（09 L338）。
3. 10 每个 lane 单调 `seq`；`Occurrence` 的 `dedupe_key`/`idempotency_key` 用于去重（10 L988；L1116-1129）。
4. 21 的显示序是 `(event_time_ms,event_id)`；与 Work 内 `seq` 不是同一序，UI 不得混用（21 D3 L169-173）。
5. 建议（非模块原文）：每个事件带 `work_uid + seq`，客户端按 `(work_uid, seq)` 去重/排序；快照带 `schema_version`；08 的 broadcast 先序列化再推送（g2 §6.14 L508；g1 §7）。
6. 没有全局 schema version（03 L226）、没有桌面 wire schema（g2 §6.11 L473）、08 事件不可跨进程（g2 §6.7 L442）——这三点是 TUI/Desktop 设计必须先补的空白。

### 4.6 通知渠道能力与 ack

- 渠道最高级别：TUI/OSC `Accepted`、system/toast `Accepted`、email `Accepted`、Push `Sent`、IM `Sent`、in-app panel `Seen`、`Delivered` 未使用（27 D3 L276-287）。
- `DeliveryPlan` 级别 ≤3，叠加 quiet hours 与 override（27 D-L751-756）；`IntentKind` 6 值（27 L728）。
- `AckFact`/`AckWatermark` first-wins；unread 只由 Seen 消除，Dismissed 不减未读（27 D9 L506-508/L527）。
- `DeepLink` 解析 `Valid/Superseded/Expired/Forbidden/NotFound`；外部 HTTPS 只读 ≤10min（27 D7 L428-439）。
- 通知失败不阻塞 Work、不改状态；不承诺零重复（27 D1 L217-218；D4 L325）。

---

## §5 模块间矛盾与空白（裁决建议）

> 每条给“冲突/空白 → 裁决 → 理由”。裁决只约束交互面，不改模块内部实现；需要改实现的条目单列。

### 5.1 对象与状态

**M1 收件箱模型：03 四类 `InboxItem` vs 04 八种 `AttentionKind` vs 27 通知记录。**
裁决：唯一 UI 收件箱用 03 `InboxItem`（Receipt/Failure/NeedsUser/Approval，带 `dedup_key`/`read`）；04 `AttentionRequest` 是“需要人处理”的传输与阻塞语义，映射到 NeedsUser 或 Approval；27 `NotificationRecord`/`RecipientProjection` 是投递与未读账本，不作为收件箱条目。
理由：只有 03 定义了 read/ack/dedup 的收件箱语义（03 L325）；04 明确没有统一快照（04 L294）；27 明确 Seen/Dismissed 不是行状态（27 D3 L274）。三者的持久化边界因此清晰：收件箱=读模型，attention=请求，notification=投递日志。

**M2 投递枚举：01 Info/ActionNeeded/Blocked vs 03 Lane vs 04 DeliveryLevel。**
裁决：唯一“该不该打扰用户”的枚举用 04 `DeliveryLevel`（Passive/Inbox/Active/Immediate）；01 三元组只作为阻塞/严重度语义；03 `Lane` 是会话通道优先级，不用于通知。
理由：04 是注意力模块，定义了 `delivery_level` 与 `on_silence` 的组合（04 L243-247）；03 的 Lane 是 0/1/2 通道（03 L380），与打扰级别正交。

**M3 审批层级：合同/计划/权限/验收/记忆/出网/恢复各自有审批。**
裁决：保留一个 `ApprovalRequest`（19）+ `ApprovalBinding`，用 `kind` 区分领域；合同/计划/验收的“批准”是领域决策，不进入 19 的审批队列；记忆/出网/恢复若需人确认，必须生成 19 的请求并在同一 Approval Center 展示。
理由：19 已定义 16 字段绑定、9 态与执行租约（19 L310-326/L395-405），是唯一完整的审批生命周期；其他模块只定义“需要批准”的语义（06 D16；16；17；18；20），没有执行与失效模型。

**M4 回执/证据多模型：05 Receipt、07 WorkReceipt、08 WorkerReceipt、12 semantic slots、15 Receipt/EvidenceManifest、03/04/06 的 evidence ref。**
裁决：持久化只认 15 `Receipt` + `EvidenceManifest`/`EvidenceRecord`；07/08/12 是运行期回执投影，必须引用 `receipt_id`/`evidence_id`；03/04/06 的 evidence ref 必须补 `digest` 与 `trust` 并指向 `EvidenceId`。
理由：15 是唯一内容寻址、带保留状态与导出格式的定义（15 D3 L180-184；D9 L324-327）；其余模块的“回执”字段互相冲突（g2 §6.6 L432），直接消费会导致同一证据多种 id。

**M5 验收三态命名：06/16 `Accepted/Rejected/Unverified` vs 16 `Passed/Failed/Unverified` + `GateOutcome`。**
裁决：criterion 层固定 `Verdict` 三值 Passed/Failed/Unverified；决策层固定 `GateOutcome` 五值；`Blocked` 只作为 `GateOutcome`/reason 子类，不作为第四种 verdict；Work 层用 `Accepted/UserAcceptedUnverified/Rejected`。
理由：16 明确把 `Verdict` 与 `GateOutcome` 分开（16 L343-344/L731-737）；06 的 `AcceptanceBinding.decision` 是同一 verdict 的绑定形式（06 L482-492）。只有分开，UI 才能显示“未验证但用户接受”而不伪造通过。

**M6 状态词表 ≥5 套。**
裁决：采用 §1.1 四层模型；`PlanTaskState`、`ChildState`、`WorkerPhase`、A2A 映射、`OccurrenceState` 只作为各面板的“来源状态”，必须与四层同时显示，禁止单独显示“完成”。
理由：g2 §6.1 L383 已给出映射需求；每套状态机都有不同 owner 与 CAS 语义（06 D7；07 D9；08 D9；09 D10；10 D11），合并会破坏 fencing。

**M7 深度/并发数字不一致：06 D9 L223（max_depth=2、max_nodes=64、fanout_cap=6）、06 D13 L261（v1 max_depth=1）、07 D6 L344/L349（Sub-PM 层=1、root 并发 3、子 Work 4/8、链 12）、10 D15 L745（max_workers_per_work=1、授权 3、只读研究 5、Sub-PM 深度 2）。**
裁决：v1 生效值取“最保守且由权威模块给出”的一组：计划侧按 06 D13 `max_depth=1`；派工侧按 07 `max_sub_pm_layers=1`，root 并发 3、每 Sub-PM 子 Work 4、root 总子 Work 8、链 12；调度侧按 10 的 `max_workers_per_work=1`（授权后 3）。UI 按“计划深度/派工数/同 Work Worker 数/调度并发”四栏显示并标注来源，不拼成单一“最大并行”。
理由：D13 是 06 的 v1 明确收口；07 是委派权威；10 是调度执行上限；三者在不同维度，数值冲突只发生在“深度”一词上。

**M8 Sub-PM 承载：02 “child run” vs 07 “子 Work”。**
裁决：按 09 L1137 的统一口径——独立预算、独立回执、可独立验收的 Sub-PM 用子 Work；同一 Work 内的并行 attempt 用 child run；一个 plan node 只能选一种，用 `contract_id` 关联；UI 必须显示节点 `kind`（child Work vs child Run）。
理由：这是唯一跨模块裁定（09 L1137）；不标 kind 会让树视图把两种实体混在一起（g2 §6.5 L423）。

**M9 `NeedsManualReconciliation` 三用：02 Work 状态、16 `GateOutcome`、29 `EffectJournalEntry` 状态。**
裁决：保留同名但分命名空间显示：Work 面板标“Work 需人工对账”，验收面板标“验收需人工对账”，连接器面板标“副作用需人工对账”；三者各自有独立入口与记录，禁止用一个“对账”按钮处理全部。
理由：三处对象、owner、可执行动作不同（02 L185；16 L731-737；29 D11 L443-453），合并会越过验收或副作用确认边界。

**M10 `blocked` 冲突：28 的纯函数派生 vs 29 `Blocked{ConnectorDisconnected}`。**
裁决：28/06 的 `blocked` 只作为派生 UI 状态，不持久化、不作为 Work 状态；29 的连接器 `Blocked` 是连接器健康状态，必须在 Work 上显示为“阻塞原因：连接器断开”，但不自动把 Work 置为 blocked，除非策略显式允许。
理由：06 明确 `blocked` 不持久化（06 D7 L203）；28 明确约束集不含 `blocked`（28 D12 L311-315）；29 的 Blocked 属于连接器状态机（29 L1098-1118）。三者层级不同。

**M11 focus vs pin vs preselect。**
裁决：focus 只有一个（03 `FocusMarkerV2`/`FocusResolution`）；pin 是调度优先级（10 `PriorityBand::UserPinned`，≤3）；portfolio pin 是 per-principal UI overlay（28 D10 L284-291）；deep-link preselect 只高亮，不自动切焦点（27 L441-442）。
理由：四者语义不同，且 28 明确 pin ≠ focus；27 明确 preselect 不自动切换。

**M12 两套“预算”：执行预算（11 MicroUsd）与注意力/等待成本（04 的 deadline/on_silence，无单位）。**
裁决：执行预算是唯一硬闸；注意力没有预算对象，不得伪造“注意力预算”数值；04 的 deadline/on_silence 只作为时限与默认动作显示。
理由：11 定义 `MicroUsd`、reservation、envelope、blocked（11 D1/D2/D3）；04 没有任何成本/预算字段（04 L247），g5/g6 也没有注意力预算（unverified）。把等待折算成钱需要新模型，不应在交互层发明。

**M13 授权模型至少五套：17 `Grant`、18 `UserGrant`/`DeclassifyGrant`、19 `StandingGrant`、24 `AlwaysAllowRule`、29 `WorkGrant`/`CapabilityGrant`。**
裁决：统一为一个 `GrantEnvelope`（subject、scope、resource、TTL、principal、可撤销、来源审批 id）；各模块的 grant 是它的领域投影；UI 只做一个“已授权能力”列表，按来源分组，禁止跨 principal 复用。
理由：五套都要求 TTL/撤销/绑定（17 L590-599；18 L403-419；19 L420-432；24 L494-502；29 L837-847），重复展示会导致用户撤销错对象。`WorkGrant`/`CapabilityGrant` 的 1h/24h 与 `StandingGrant` 的 TTL 上限必须统一到同一时钟（见 M15）。

**M14 历史模型：21 审计追加、15 证据保留、25 墓碑、13 `Historical` 事实。**
裁决：四层分开：审计是 append-only 事实源；证据有 PINNED→…→COLLECTED 保留态；墓碑表示删除；`FactState::Historical` 只是事实版本状态。UI 分“审计/保留/已删除/历史事实”四个视图，不能用一个“历史”列表。
理由：21 是审计链（21 D3/D5）；15 是证据生命周期（15 D9 L324-327）；25 是数据生命周期与墓碑（25 L822-895）；13 是事实版本（13 L471-475）。合并会破坏各自的保留/删除语义。

**M15 多个定时器：04 claim 60s/心跳 20s、11 reservation 120s、07 lease 10min/60s、16 验收 7d/24h/72h、19 审批 10min、29 BindingSession 600s、10 queue TTL、27 退避。**
裁决：所有期限由服务端生成绝对 `deadline_at` 并随事件下发；UI 只显示“剩余时间”与“默认动作”，不自行计时决定状态；禁止把 ETA 与 deadline 混用。
理由：各模块 TTL 不同且都以服务端为准（04 L291；11 D3；07 D10；16 L345-346；19 D7；29 D5）；客户端本地计时会在休眠/断线后失真。

### 5.2 操作与权限

**M16 `ApprovedPendingExecution` 的双 owner：19 审批状态 vs 29 效果日志 Intent/Sent。**
裁决：19 拥有审批生命周期；29 拥有效果执行生命周期；UI 用 `approval_id`+`effect_id` join；“已批准待执行”只在 19 状态为 `ApprovedPendingExecution` 时显示，执行后以 29 的 `Sent/Confirmed` 为准。
理由：19 的 9 态包含执行（19 L395-405）；29 的 `EffectJournalEntry` 有自己的 7 态（29 D11 L443-453）。两者时间线不同，不能用一个状态覆盖。

**M17 secrets 与原始不可信文本：14 占位符、18 raw view、19 SecretUse、26/27 禁止敏感内容。**
裁决：统一 `SecretHandle`（ksh 占位）+ 中央脱敏管线；任何事件/快照/通知在离开后端前脱敏；`view raw` 是显式、受审计的动作，只对 18 的不可信文本开放，不对 secret 开放；`SecretUse` 只显示用途/范围。
理由：14 定义占位符（14 D8 L304-310）；18 要求 nonce 包裹（18 L346-350）；19 要求不显示值（19 L355-360）；27 要求无敏感内容（27 D8 L479）。分散实现必然漏一处。

**M18 后端绕过 `finish_work_verification`：`crates/kiana-session/src/agent_session/work_api.rs:115-141`，被 `crates/kiana-rpc-print/src/rpc_mode.rs:333/1501` 与 `.../panel_commands.rs:284` 调用。**
裁决：交互面不得暴露“直接完成验证”动作；后端该路径必须改为走 AcceptanceGate 或删除；在修复前，UI 对相关结果只显示 `Unverified/StaySubmitted`，不得显示 `Accepted`。
理由：16 明确禁止 bare `finish_work_verification`（16 D14 L598/L604/L957）；该直写路径会让 gate 的 verdict、证据与审计全部失真。代码行号来自审计记录，合并时未逐行复核（`unverified`），但设计裁决不依赖行号。

**M19 v1 一机一安装主体 vs 24 的 tenant/principal/多设备。**
裁决：v1 UI 隐藏 tenant 切换与多用户管理，只显示单安装主体；`tenant_id`/`visibility` 字段存在但只读；跨设备/多 principal 的入口标“未启用”，不得给出可点击的假入口。
理由：24 定义 tenant/visibility/identity link（24 L436-478/D3 L156），但安装身份是单机单主体（24 D11 L245/R14 L694）；提前暴露会产生无法满足的权限承诺。

**M20 G12 渲染净化未验证。**
裁决：TUI/Desktop 共用一套渲染净化（Markdown/ANSI/OSC/控制字符/超长行），在渲染层统一处理；不可信文本不得进入 OSC 标题、通知标题或 deep-link 参数；该结论需在实现前验证（`unverified`，来源仅 g1–g6 的 G12 提示）。
理由：18 要求 nonce 包裹（18 L346-350），27 要求字段白名单与长度上限（27 D8 L471-476）；但 g1–g6 没有给出净化实现与测试，不能声称已覆盖。

### 5.3 协议与事件

**M21 没有统一推送/订阅协议。**
裁决：以 03 的 `ForegroundSnapshot`/`ForegroundDelta` 为唯一前台协议，扩展 g1 §7 信封；所有模块事件在进入客户端前映射为 `schema_version/kind/work_uid/seq/...`；未定义的模块（05/12/15/17/21/22/24/29）必须补事件名或明确“只读快照”。
理由：03 是唯一完整定义快照+增量+水位的模块（03 L360-369）；其余模块多为只有事件名（06 L696；07 L1057-1069；23 L532-540）或明确无事件（15 L663；21/22/24）。不统一信封，客户端无法重放与去重（g2 §6.7 L442）。

**M22 没有桌面 wire schema / sidecar IPC。**
裁决：桌面不自行发明协议；`kiana-host` sidecar 走 stdio JSONL，消息体复用 §4.2 信封与 `kiana-json`；`tauri` 依赖不进根 workspace；首版只支持单机单进程（10 D14 L715）。
理由：10 明确桌面 sidecar 是 P2（10 D14 L715/L728）；g2 §6.11 L473 明确五个模块没有任何桌面架构；外部硬约束禁止 tauri 进根 workspace。

**M23 TUI 渠道 vs in-app surface / 通知中心缺失。**
裁决：TUI 只消费 `ForegroundSnapshot` 与 `notify.*` 事件，OSC 通知按 27 的能力表；桌面 in-app 面板是同一读模型（收件箱+通知记录）的另一个视图；不新建第二套未读状态。
理由：27 定义 TUI/OSC = Accepted、in-app panel = Seen（27 D3 L276-287），但没有定义中心（27 空白）；03 的收件箱是唯一读模型（03 L325）。若各端自建，未读数会分叉。

**M24 审批界面契约缺失。**
裁决：新增一个 Approval Center 视图：队列按 `deadline_at`/severity 排序；每条显示 `ApprovalBinding` 摘要、`Reversibility`、`SecretUse` 用途、TTL、拒绝理由输入；批量只允许 Deny，不允许批量 Approve；审批只在此处发生，通知/deep-link 只跳转。
理由：08 L26、09 L27/L1196 都把审批 UI 交给 approval-center，但 06–10 与 19 都没有界面契约（g2 §6.10 L466）；19 提供了全部数据字段（19 L300-353），缺的只是屏幕与批量规则。

**M25 事件序号/顺序不统一。**
裁决：Work 内以 `seq` 为唯一全序；09 的 `stream_id` 作为子流；10 的 lane `seq` 映射到 Work `seq`；21 的审计序只用于审计视图；客户端按 `(work_uid, seq)` 排序、去重、补洞。
理由：03 有 watermark（03 L360），09 有 seq/stream（09 L960-967），10 有 lane seq（10 L988），06/07 只有事件名（06 L696；07 L1057-1069），21 又是另一种序（21 D3）。不指定全序就无法做统一重放。

**M26 写冲突权威不统一：08 单写者租约、14 WriterToken、23 composite CAS、28 资源 claim。**
裁决：`WorkspaceLease`+`WriterToken` 是写权限唯一权威；23 的 composite CAS 与 28 的 claim 是上层协议，必须在持有 WriterToken 时执行；冲突时先失败关闭，再显示“谁持有写权限”。
理由：14 是工作区写入模型（14 D13 L403-406）；08 的单写者约束是跨模块约束（08 D5 L155）；23/28 只有 CAS/claim，没有底层租约（23 L228；28 D3 L174）。不指定权威会出现双重写入。

### 5.4 呈现与空白

**M27 `focus vs pin vs preselect` 的呈现（与 M11 同一裁决的 UI 部分）。**
裁决：三个独立控件：焦点切换器（单选）、调度 pin（最多 3，带“为什么被 pin”）、deep-link 高亮（临时、可关闭）；不得把 deep-link 当成切换焦点。
理由：03/10/28/27 各自定义，且 27 明确“preselect never auto-switch”（27 L441-442）；28 明确 pin ≠ focus（28 D10 L291）。

**M28 入口/落地空白：大量模块没有 CLI/desktop 入口。**
裁决：在 TUI/Desktop 设计中显式补齐入口：12 无 desktop（12 L264）、13 无 CLI（13 L390）、14 无 CLI（14 L488）、15 无事件（15 L663）、17 无事件枚举（17 L232）、18 无 desktop（18 L316）、20 无 desktop（20 L568）、26 无 UI landing、29 只有 webhook（29 L1141/L1183）。补齐前，这些对象只能通过只读快照或 CLI 查看，不得在 UI 中伪造可操作入口。
理由：各模块原文明确写了空白（行号如上）；g5/g6 也把“落地条目”单列。伪造入口会让用户以为可以操作，实际没有协议。

**M29 审批/注意力/通知三套 ack 语义并存。**
裁决：`ReadReceipt`（04）表示“看过注意力请求”；`InboxItem.read/ack`（03）表示收件箱读/处理；`AckFact/Seen/Dismissed/Acted`（27）表示通知投递后的确认。三者分别存储、分别显示；任何一处不得推导另一处。
理由：三处定义不同（04 L293；03 L325；27 D9 L506-508），且 27 明确 Dismissed 不减未读。合并会造成“已读但未处理”的误判。

**M30 预算/注意力/调度三套“等待”没有统一 SLA 呈现。**
裁决：统一显示“等待对象 + 等待原因 + deadline/默认动作 + 谁在等”；预算等待用 11 `BudgetBlocked`，验收等待用 16 TTL，审批等待用 19 TTL，调度等待用 10 queue/ETA；不合并成一个“等待中”。
理由：11/16/19/10 各自的等待对象与动作不同（11 L745-757；16 L345-346；19 D7；10 L1131-1136）；10 D16 L800 明确“等待验收不是完成”。统一展示会掩盖不同的可执行动作。

---

### 未验证与待补

- 18、20 的事件名称未逐条复核（仅确认事件段落存在）；26 的 `DynamicEnvelope` 具体上限、09 的 `CancelMode` 行号来自前次摘要，`unverified`。
- `finish_work_verification` 的代码行号来自审计记录，本次未逐行复核；设计裁决（R73/M18）不依赖行号。
- 28 的 `portfolio.snapshot.v1`/`portfolio.event.v1` 只有 schema 名，无字段表；不能据此实现。
- 29 没有事件/RPC/快照定义；连接器 UI 需先补协议。
- 所有“建议”字段（统一信封、四层状态、GrantEnvelope、Approval Center）不是任何模块原文，落地前需 owner 确认。
