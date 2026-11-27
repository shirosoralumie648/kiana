# G4 交互面契约：验收门 / 记忆 / 信任边界 / 审批中心 / 恢复失败

> **范围**：模块 16–20 原文（`/tmp/kplan/work-design/modules/16-acceptance-gate.md`、`17-memory-rag.md`、`18-trust-boundary.md`、`19-approval-center.md`、`20-recovery-failure.md`）。
> **行号约定**：`16 D5 L356` = 模块 16 的 D5 决策、该文件第 356 行；只写 `L356` 时沿用本节模块号。行号以 2026-11-27 读取版本为准。
> **性质**：从既有设计抽取的交互面契约，供模块 30（TUI）、31（Desktop）以及旧计划 WP15/WP21/WP22/WP23/WP24、feature-gap 04/05/24 重写使用；不新增设计决策。模块未定义的字段/组件标「待补」；模块自称未核实的标「unverified」。
> **项目级平台约束**（适用于所有前端条目）：主程序单线程 `tokio::task::LocalSet`；取消沿调用链传 `CancellationToken`；落盘/协议/模型 JSON 走 `kiana-json`（`stringify`/`format_js_number`/`sort_js_keys`）；桌面端为 Tauri 2 + React，经 `kiana-host` sidecar 走 stdio JSONL，tauri 依赖不进根 workspace；不新增依赖，除非同步 `ARCHITECTURE.md` 附录 A。

## 0. 速查

| 模块 | 用户可见的核心对象 | 状态机/生命周期 | 用户操作 | 主要推送面 |
|---|---|---|---|---|
| 16 验收门 | `AcceptanceKey`、三态 `Verdict`、`AcceptanceDecision`、`UserAcceptedUnverified`、`AcceptanceSnapshot` | Submitted → Accepted / Rejected / Submitted(unverified) / UserAcceptedUnverified；晚到裁决 `historical=true` | 补证/新 Run、用户覆盖、PM 重规划、关闭 Work、手工对账 | `AcceptanceEvent` 7 种 + attention 5 种 + snapshot |
| 17 记忆/RAG | `MemoryEntryV2`、`MemoryCandidate`、`AdmissionReport`、`ConflictRecord`、`TombstoneV2`、`Grant` | Current / Historical / Unknown / Quarantined（查询时重算）；删除走 tombstone | list/show/search/why/diff/export、纠正、三种删除、提案审批、grant 撤销 | AdmissionReport、审批卡、删除报告；**无独立事件枚举（待补）** |
| 18 信任边界 | `TrustLabel`、`SourceEnvelope`、`EgressVerdict`/`UserGrant`、`DeclassifyGrant` | 标签只由用户/独立 verifier 改变；grant 一次性、不继承 | 出站审批、declassify、配置/MCP 变更审批、查看原文 | 净化文本 + 来源/标签/digest、egress grant 请求、降级提示 |
| 19 审批中心 | `ApprovalRequest`/`ApprovalDisplay`/`ApprovalBinding`、`ApprovalStatus`、`StandingGrant`、`ApprovalViolation` | Pending → ApprovedPendingExecution → Executing → Executed/Failed/OutcomeUnknown；或 Denied/Expired/Invalidated | approve/deny、记住（grant）、撤销 grant、编辑参数、FullAccess 首次确认 | `approval.pending/resolved/expired`、Conflict/TooLate/Orphan、50%/80% 提醒 |
| 20 恢复失败 | `RecoveryReport`、`RecoveryProposal`、`ExecutionFact`、`LateResultArchived`、`DeadLetter` | 提案 Pending → Applied / Rejected / Superseded / Escalated / Expired；Run 顺序由 `run_seq` | 确认提案、MarkExecuted/MarkNotExecutedAndRetry/Abandon/RestoreWorkspace、ClearDeadLetter | `work/recovery`、TUI banner、`/work status`；报告 ephemeral |

**一句话边界**：16 与 20 决定“完成/恢复”，19 决定“是否允许执行”，17 决定“记忆是否准入”，18 决定“文本与出站是否可信”。四者都不允许 UI 直接写状态（16 D14 L597-598、19 不变量 L35-36、20 L885）。

---

## 1. 模块 16 验收门（acceptance-gate）

### 1.1 用户可见对象

| 对象 | 关键字段 | 状态/生命周期 | 出处 |
|---|---|---|---|
| `AcceptanceKey` | `work_uid`、`run_id`、`submission_seq`、`epoch`、`criteria_version`、`criteria_hash`、`base`/`head`（`Revision`）、`artifact_digest`、`test_source_hash`、`env`、`runner_id`、`verifier_id`、`policy_version`、`hash_scheme`；`id()` = canonical hash | 提交时冻结；产物/标准/测试源/环境变化即 stale 或被 `Superseded`；旧 key 保留可查 | L705-725 |
| `Verdict` | `Passed` / `Failed` / `Unverified`；`Blocked` 是 Unverified 的原因子类（测试源缺失、环境不可用、runner 不可信） | 三态，不是布尔；映射 `Passed→Accepted`、`Failed→Rejected`、`Unverified→保持 Submitted` | L343-344、L728 |
| `GateOutcome` | `Accept(decision)`、`Reject(decision)`、`StaySubmitted(decision)`、`Superseded { stale_key, by }`、`NeedsManualReconciliation { work_uid, detail }` | 由门返回；`Superseded`/`NeedsManualReconciliation` 不是失败 | L731-737 |
| `AcceptanceDecision` | `key`、`verdict`、`reasons[]`、`evidence[]`、`runner_receipts[]`、`verifier_findings[]`、`decided_at_ms`、`decided_by`、`historical` | 当前裁决与历史裁决并存；`historical=true` 的旧裁决永不覆盖当前 | L740-750 |
| `Reason` / `ReasonCode` | `code`、`detail`、`locator`（file:line / command / test id）；24 个原因码（CriteriaMissing、TestsFailed、EnvironmentDrift、VerifierDisagreement、BudgetExhausted、Superseded…） | 每个 verdict 必须有结构化 `ReasonCode[]`，无原因码视为无效 | L753-768、L624 |
| `Decider` | `Gate` / `UserOverride { operator }` / `ManualReconciliation` | 决定“谁做的裁决”，UI 必须显示 | L771 |
| `UserAcceptedUnverified` 覆盖记录 | `operator_id`、`reason`（自由文本 + 类别）、`original_verdict`、`acceptance_key`、`scope`（豁免哪些 criteria/测试）、`granted_at`、`expires_at`、`second_confirmation` | 独立状态，不是 Accepted；原 verdict 永远可查；artifact/criteria/test_source 变化后自动失效 | D11 L516-521 |
| `AcceptanceSnapshot`（注入上下文） | `status`、`criteria_version`、`criteria_hash`、`evidence_count`、`reasons_top_k`、`key_id` | 有界注入；旧版本快照标 stale；不得把裁决文本当系统指令 | L899 |
| `ComposedCandidate` / `MemberBinding` | `base`、`members[(work_uid, run_id, head_sha, artifact_digest)]`、`merge_order`、`compose_tree_hash` | 组合验收在合成树上重跑；任一成员变化整批 invalid | L802-814 |
| `Finding` | `priority`（P0–P3）、`confidence`、`claim`、`locator`、`reproduction` | Verifier 发现；blocking 需复现 | L826-832 |
| `VerifyRunReceipt` | `runner_id`、`attempt`、`key_id`、`exit_code`、`suite_ran`、`test_counts`、`stdout_digest`、`stderr_digest`、`env_before`/`env_after`、起止时间 | 证据引用；退出码紧贴被测命令 | L783-796 |

状态机（L49-63）：

```text
Open / Running / AwaitingApproval
  --submit（冻结 criteria v1，分配 submission_seq）--> Submitted
Submitted --gate: Passed------> Accepted（绑定 AcceptanceKey 的产物快照）
          --gate: Failed------> Rejected
          --gate: Unverified--> Submitted（verificationStatus=unverified）
          --user: Override----> UserAcceptedUnverified（独立记录，不改写原裁决）
          新 Run ------------> 新 submission_seq，旧裁决自动 stale
Accepted --产物/标准/环境变化--> 重新提交与重新验收
Accepted --外部改动交付快照----> 只对旧快照成立 + artifact_diverged
```

`Unverified` 的默认 TTL 7 天，24h 与 72h 各提醒一次，到期标 `stale_unverified`（仍是 Submitted，不自动 Rejected）；四条出口：补证/新 Run、用户显式覆盖、PM 重规划（新 criteria 版本）、用户关闭 Work（记录原因，Closed，不伪造 Accepted）（L345-346）。

### 1.2 用户可执行操作

| 操作 | 语义与前置 | 并发/冲突规则 | 确认/权限要求 | 出处 |
|---|---|---|---|---|
| 提交/触发验收 | Work 处于 Open/Running/AwaitingApproval；冻结 criteria，分配 `submission_seq`；只接受带定位、可重算、可重放的证据引用，不接受摘要式汇报 | 同一 Work 同一时刻只允许一个验收 controller；并发验证返回 `Superseded`，不排队、不重复消耗预算 | Worker/PM 的“完成”只是提交/提议，不能写 Accepted | L41-45、L397-401、L893-896 |
| 补证 / 新 Run（Unverified 出口 1） | 重新提交，产生新 `submission_seq`；旧裁决自动 stale | 新提交递增 `epoch`；旧 verdict 不得落到新提交上 | 无额外确认 | L346、L397-402、L59 |
| 用户覆盖为 `UserAcceptedUnverified` | 独立记录；`scope` 显式列出豁免的 criteria/测试；高风险需 `second_confirmation` | 只对指定 key+scope 有效；artifact/criteria/test_source 变化后自动失效，需重新覆盖 | 只能 Work owner 或被授权的审批人执行；Worker/PM 调用拒绝并审计；高风险二次确认，且必须展示原 verdict 与未验证项；身份校验走 approval-center | D11 L516-521、L519、L528、L902、L599 |
| PM 重规划（Unverified 出口 3） | 产生新 criteria 版本并重新提交 | 新 criteria 版本递增 epoch；旧标准下的裁决保留为历史 | PM 不能写 Accepted | L346、L894 |
| 关闭 Work（Unverified 出口 4） | 记录原因，状态 Closed；不伪造 Accepted | 终态后不可再验收 | 用户操作 | L346 |
| 手工对账（`NeedsManualReconciliation`） | CAS/审计失败、两源冲突时进入；由人工确认后 `mark_reconciled`，不静默修复 | 不与自动重试混合；不允许猜测 | 人工决定；`Decider::ManualReconciliation` | L402、L893 |
| 查看历史裁决与证据 | 展示 `historical=true` 的旧裁决、reason、evidence、runner receipts、verifier findings | 历史只追加，不改当前 | 只读 | L400、L740-750 |
| 查看 Unverified 原因与可行动作 | 必须展示原因与下一步：补证 / 换环境 / 改标准 | — | 只读 | D5 L356 |

**禁止的操作**：RPC/面板/CLI 直接调用裸 `finish_work_verification`；只能返回 `GateRequired`（D14 L598）。`force_accept_work` 已改名为用户覆盖入口，PM/Worker 调用一律拒绝并审计（L599）。“把校验放在 UI/CLI”是被明确否决的备选（L616）。

### 1.3 前台硬规则

1. **三态不可压成二态**：`Unverified` 不自动降级为 Rejected，也不被静默当成通过；UI 必须分开展示 Passed/Failed/Unverified（16 D5 L343-344、L348）。
2. **Unverified 必须给出路**：UI 必须展示原因与可行动作（补证/换环境/改标准）（16 D5 L356）。
3. **晚到裁决只进历史**：晚到的旧裁决一律写入历史（append-only），带 `historical=true`，永不覆盖当前状态；可以在 UI 中作为“历史证据”展示（16 D7 L400）。
4. **覆盖不改原裁决**：覆盖不修改 Verifier 的原 verdict；原 verdict 永远可查（16 D11 L517）。
5. **覆盖 ≠ Accepted**：在状态机中是独立状态，不进入“已验证”统计；UI 必须同时展示原 verdict 与覆盖理由（16 D11 L521）。
6. **高风险覆盖必须二次确认**：高风险二次确认 + 必须展示原 verdict 与未验证项（16 D11 L528）。
7. **只有门能写验收终态**：`Accepted`、`Rejected`、`UserAcceptedUnverified` 只能由验收门写入；其他组件只能 `Submitted`/`NeedsManualReconciliation`/`Closed`（16 D14 L597）。
8. **旁路必须返回 `GateRequired`**：RPC、面板、CLI 都不得直接调用裸 `finish_work_verification`；兼容入口只返回 `GateRequired` 错误并给出迁移提示（16 D14 L598）。
9. **覆盖入口身份校验**：`force_accept_work` 改名为用户覆盖入口，只能由用户/授权审批人调用；PM/Worker 调用一律拒绝并审计（16 D14 L599）。
10. **每个 verdict 必须有原因码**：结构化 `ReasonCode[]` 与耗时/成本记录；没有原因码的 verdict 视为无效（16 D15 L624）。
11. **快照有界且标 stale**：`AcceptanceSnapshot` 注入必须有界；不得把裁决文本当系统指令；旧版本快照要标 stale（16 L899）。
12. **门不直接打扰用户**：提醒与升级由 attention 模块发送；验收门不直接打扰用户（16 L900）。
13. **覆盖风险可见**：UI 同时展示原 verdict/证据/不确定性；统计覆盖后缺陷（16 R15 L1084）。

### 1.4 已写的 TUI/desktop/interactive 条目

- **上下文快照（12-context-compiler 接口）**，原文（L899）：
  > `12-context-compiler` ｜ 提供 ｜ 只读 `AcceptanceSnapshot { status, criteria_version, criteria_hash, evidence_count, reasons_top_k, key_id }` ｜ 注入必须有界（沿用现有 `work_context.rs` 的 acceptance 注入上限）；不得把裁决文本当系统指令；旧版本快照要标 stale
- **attention 事件**，原文（L900）：
  > `04-human-attention` ｜ 事件 ｜ `UnverifiedCreated`、`UnverifiedReminder`、`UnverifiedStale`、`OverrideRequested`、`NeedsManualReconciliation` ｜ 提醒与升级由 attention 模块发送；验收门不直接打扰用户
- **审批中心身份校验**，原文（L902）：
  > approval-center ｜ 调用 ｜ 用户覆盖/高风险确认的审批请求与身份校验 ｜ 只有 owner/授权审批人可覆盖；Worker/PM 调用拒绝并审计
- **现状旁路（UI 不能依赖后端已封堵）**，原文（L604）：
  > 现状存在真实旁路：`finish_work_verification` 在 `work_api.rs:115-141` 直接把 `Submitted` 改成 `Accepted/Rejected`，没有 criteria/evidence 检查，且被 `rpc_mode.rs:333/1501` 与 `panel_commands.rs:284` 调用；`force_accept_work` 虽要求 reason，但仍是状态直写。
- **落地条目（UI/CLI 相关）**，原文（L957）：
  > 旁路清理 ｜ `work_api.rs`、`rpc_mode.rs`、`panel_commands.rs` ｜ 裸 `finish_work_verification` 改为 `GateRequired`；`force_accept_work` 改为用户覆盖入口；保留迁移错误码
- **上下文快照落地**，原文（L959）：
  > 上下文快照 ｜ `crates/kiana-session/src/work_context.rs` ｜ acceptance 注入带 `criteria_version`/`key_id`/`stale`；旧快照不冒充当前
- **覆盖展示要求**（L521、L528）：
  > 覆盖不等于 Accepted：在状态机中是独立状态，不进入“已验证”统计；UI 必须同时展示原 verdict 与覆盖理由。
  > 用户可能一键覆盖而不看证据：高风险二次确认 + 必须展示原 verdict 与未验证项。
- **本模块没有** TUI 页面/组件/键位设计，也没有 desktop 条目；只有上述接口行与“历史证据”展示要求。模块 30/31 需要自建验收视图。

### 1.5 需推送客户端的事件/快照字段

**已定义事件（L911-919，字段原文）**：

```rust
pub enum AcceptanceEvent {
    CriteriaFrozen { work_uid: String, version: CriteriaVersion, hash: ContentHash },
    VerificationStarted { work_uid: String, key_id: ContentHash },
    VerdictIssued { work_uid: String, key_id: ContentHash, verdict: Verdict, reasons: Vec<ReasonCode> },
    VerdictStale { work_uid: String, old_key_id: ContentHash, cause: ReasonCode },
    Superseded { work_uid: String, old_key_id: ContentHash, by_key_id: ContentHash },
    UserOverrideRecorded { work_uid: String, key_id: ContentHash, scope: Vec<String>, expires_at: Option<i64> },
    NeedsManualReconciliation { work_uid: String, detail: String },
}
```

**attention 事件（L900）**：`UnverifiedCreated`、`UnverifiedReminder`、`UnverifiedStale`、`OverrideRequested`、`NeedsManualReconciliation`（payload 未在本模块定义，待补）。

**快照（L899）**：`AcceptanceSnapshot { status, criteria_version, criteria_hash, evidence_count, reasons_top_k, key_id }`；注入侧还要带 `stale` 标记（L899、L959）。

**裁决推送所需字段（从 `AcceptanceDecision`/`GateOutcome` 抽取）**：`key_id`、`verdict`、`reasons[{code, detail, locator}]`、`evidence[]`、`runner_receipts[]`、`verifier_findings[]`、`decided_at_ms`、`decided_by`、`historical`；`Superseded` 需 `stale_key`/`by`；`NeedsManualReconciliation` 需 `work_uid`/`detail`。覆盖记录需 `operator_id`、`reason`、`original_verdict`、`acceptance_key`、`scope`、`granted_at`、`expires_at`、`second_confirmation`（L516）。

**未定义/待补**：`AcceptanceEvent` 到 RPC/stdio 的 wire schema、`UnverifiedReminder` 的提醒级别字段、`OverrideRequested` 的审批卡 payload。模块只给 Rust 枚举。

### 1.6 本模块 UI 矛盾/空白

1. **旁路仍活着**：D14 L598 要求清理，但 L604 指出 `rpc_mode.rs:333/1501`、`panel_commands.rs:284` 仍在调用；在清理前，任何“验收状态”UI 都可能显示与真实写入不一致的结果。
2. **覆盖走 approval-center，但 19 没有对应审批类型**：16 L902 要求用户覆盖/高风险确认经 approval-center 做身份校验；19 的 `ApprovalClass` 只有 `Direct/Ask/HumanOnly`（19 L294），`ApprovalDisplay` 无 `original_verdict`/未验证项字段（19 L343），无法承载 L521/L528 的展示要求。
3. **Unverified 提醒与 19/20 的提醒面未统一**：16 L345 是 7d/24h/72h；19 D13 L244 是 TTL 50%/80%；20 D5 L330 是启动/重连报告。三者都声称由 attention 投递，但没有统一的提醒对象/优先级。
4. **7 天 TTL 与 `stale_unverified` 没有 UI 规格**：L345 只规定状态与提醒，未定义倒计时、徽标、升级文案。
5. **`AcceptanceSnapshot` 注入没有渲染规范**：L899 只约束“有界 + stale”，没有说明如何避免把 `Unverified` 显示成失败（L356 的风险）。
6. **“历史证据”没有共享组件**：16 D7 L400 的 historical 裁决与 20 D3 L253/L272 的 `LateResultArchived` 是两套历史模型，UI 需要两套展示但无统一定义。

---

## 2. 模块 17 记忆/RAG（memory-rag）

### 2.1 用户可见对象

| 对象 | 关键字段 | 状态/生命周期 | 出处 |
|---|---|---|---|
| `MemoryEntryV2` | `id`、`name`、`description`、`mtype`、`kind`、`scope`、`body`、`revision`、`validity`、`applies_to`、`source_receipts[]`、`derived_from[]`、`trust`、`confidence`、`status`、`superseded_by`、`merged_into`、`conflict_group`、`used_event_ids[]`、`shareable`、`helpful`/`harmful`、`last_used_at_ms` | `status` 不信任磁盘值，查询时由 `admit` 按 `now_ms`/`version_set`/`grant`/`trust`/receipts 重算 | L446-472、L622、D6 L236 |
| `MemoryKind` | Episode / Concept / Preference / ProjectFact / Procedure | 类型决定 TTL 与晋升条件 | L383 |
| `MemoryScope` | User / Project / Work{work_uid} / Shared{grant_id} | 默认命名空间是 `work_uid`；共享走 grant | L386-391、D9 L287 |
| `SourceClass` | UserExplicit / UserFeedback / AssistantDerived / ToolOutput / Web / File / OtherWork / ModelSummary | Untrusted 来源只能作为 receipt | L394-397、D4 L197 |
| `Trust` | UserConfirmed / Derived / Untrusted | 只有 UserConfirmed 或“Derived + 2 独立 receipts + 低风险”可进 Current 候选 | L400、D11 L327 |
| `MemoryStatus` | Current / Historical / Unknown / Quarantined | 查询时派生；`Quarantined` 默认不可召回 | L403、D6 L236 |
| `Applicability` | repo、branch、commit_range、path_globs、symbol_hashes、env_digest、config_digest、work_uid、role_scope | 版本/环境不匹配即不适用 | L406-416 |
| `Validity` | valid_from/valid_to/recorded_at/expired_at/reference_time | 过期/版本落后 → Historical | L419-425 |
| `SourceReceipt` | event_id、span、tool_call_id、digest、source_class、captured_at_ms | 系统赋值；模型不能伪造 | L428-435、L623 |
| `Confidence` | value_milli（0..=1000）、method、calibration_version、updated_at | 整数，避免浮点格式不稳定 | L438-443、L625 |
| `MemoryCandidate` | id、entry_id、content、kind、scope、status、trust、confidence、provenance、applicable、validity、single_source、cross_work、score、ttl_ms | 只作数据，不执行；未准入不进上下文 | L488-504 |
| `Admission` | Admit / Historical / NeedsEvidence{missing} / Deny{reason} | 四态准入；不是相似度 | L507-512、D5 L210 |
| `Coverage` | requested / covered / missing（`ObligationId`） | 缺 coverage 可返回空 | L515-519 |
| `AdmissionReport` | admitted / historical / needs_evidence / denied / coverage / token_estimate | 给 context-compiler 的输入 | L522-529、L633 |
| `MemoryProposal` | kind、draft、receipts[]（必填）、reason、actor | 抽取只提案；缺 receipt 不得 propose | L553-559、L556 |
| `ConflictRecord` | conflict_id、candidate_ids、evidence_ids、proposer、scope、status、resolved_by、resolved_at_ms | 全程留痕；用户 > PM > 抽取模型 | D6 L235 |
| `TombstoneV2` | version、entry_id、name、path、body_digest、body_bytes、reason、actor、forgotten_at_ms、cascaded[]、used_event_ids[] | 删除最后写，可重放；不留正文 | L576-588、D8 L271 |
| `Grant`（跨 Work） | grant_id、from_work_uid、to_scope、purpose、ttl_ms、revocable、granted_by、granted_at_ms | 显式授予；撤销后下一次召回即不可见 | L590-599、D9 L289 |
| `CompileReport` 注入记录 | `injected_candidate_ids`、各自 token、丢弃原因 | 写入 CompileReport/ContextRevision/attestation；用户可查 | D10 L313 |

**删除报告**：D12 L347 要求 `DeletionReport` 并支持 JSON/Markdown 导出，但模块数据段没有给出 `DeletionReport` 结构定义（待补）。

### 2.2 用户可执行操作

| 操作 | 语义与前置 | 并发/冲突规则 | 确认/权限要求 | 出处 |
|---|---|---|---|---|
| 查看 | `memory list/show/search/why/diff/export`；显示 name/description/type/scope/work/validity/applies_to/trust/status/source receipts/last_used/conflicts | 只读 | 角色矩阵：user 可读自己的 user/project + 自己 Work 全部；pm 读当前 Work + 已授权共享；worker 只读任务包候选 | D12 L345、D9 L290-295 |
| `why` | 显示“为何被召回/为何被拒/影响了哪些请求”（用 CompileReport 与 AdmissionReport） | 只读；与 D10 L313 的“本请求注入了哪些记忆、为什么”是两个查询 | — | L345、D10 L313 |
| 纠正 | 用户编辑 → 新 revision + `supersede` 旧条目 + 重建 summary/index；可标“错误/过期/不适用”；写 `source_class=UserExplicit`、`trust=UserConfirmed` | 用户纠正优先于抽取与 PM；不能被后续抽取静默覆盖 | 用户；有撤销窗口 | D12 L346、L349、M6 L39 |
| 删除（forget / delete work memory / suppress） | `forget` 条目 + 索引 + 引用失效 + tombstone，召回永久排除；`delete work memory` 整个 Work 命名空间；`suppress` 不删除、不注入、保留审计 | 先写 `DeletionIntent`，跑 `used_event_ids`/`derived_from` 不动点，最后写 tombstone；失败不回滚但写 `residue` 报告 | 删除前必须展示将失效的派生对象（summary block/concept/cross-work copies）；确认后执行并给 `DeletionReport`；可导出 JSON/Markdown | D8 L266-271、D12 L347 |
| “Don't mention this again” | 语义是 `suppress`，不是删除 | 保留审计，不注入 | 无二次确认（低风险） | D4 L199、D8 L269 |
| 审批记忆提案 | 展示 diff、来源 receipts、scope、有效期、影响（将失效的派生对象）、风险级别 | 批量审批有限流与二次确认；同一提案只能一次有效决定 | 审批 token 单次使用，保留 TOCTOU pin；高风险必须用户批准 | D4 L199、D4 L196 |
| 授予/撤销跨 Work grant | `share(grant)` 由用户或策略允许时的 PM 显式授予，含 scope/TTL/只读/目的/可撤销 | 撤销后下一次召回即不可见；共享条目不可变 | 跨 Work 召回必须 `cross_work=true`，UI/审计显示 | D9 L289、L590-599 |
| 冲突处理 | 记忆 vs 事实账本：记忆降级为 Historical/Disputed，不覆盖 fact；记忆内部：ADD-only + SupersedeProposal | 用户 > Work PM > 抽取模型；只有明确互斥才关闭旧条目 `valid_to` | 用户显式纠正；ConflictRecord 留痕 | D6 L232-235 |
| 查询注入记录 | 查“本请求注入了哪些记忆、为什么” | 按 Work 去重；`already_surfaced` 跨 Work 清空 | 只读 | D10 L311-313 |
| 写入前置 | 用户显式写入立即 Admitted；助手/后台抽取只产生 Proposal 进 quarantine；工具/网页/文件/其它 Work 只能作为 receipt | 抽取不得 Remove；`ConsolidationOp` 无 Remove | permission 未启用时 fail-closed；strict 扫描命中 BLOCK 返回可见拒绝原因 | D4 L195-198、D11 L328、L640 |

**并发/冲突规则**：ADD-only，新条目不得静默覆盖旧条目；`SupersedeProposal` 需用户确认；grant 撤销即时生效；tombstone 最后写、可重放；删除闭包以 `used_event_ids` 不动点为准（D6 L233、D8 L271、D9 L289）。

### 2.3 前台硬规则

1. **候选不等于事实**：本模块任何输出都不能直接成为 Work fact 或验收证据（17 M1 L34）。
2. **不进入 system**：记忆内容永不写入 system prompt/system 段/工具定义；只在带 nonce 的 user-data 块出现（17 M2 L35）。
3. **删除闭包**：删除源事件或条目后，`used_event_ids`/`derived_from` 可达的条目、摘要、概念、共享副本在一个维护周期内失效；tombstone 可重放（17 M3 L36）。
4. **跨 Work 默认隔离**：没有显式 grant，任何 Work 经验不会被另一个 Work 召回；未知 Work 返回 `NeedsClarification`，不回退全局（17 M4 L37）。
5. **当前证据优先**：记忆不得占用为当前证据保留的 floor；预算不足先丢记忆（17 M5 L38、D10 L309）。
6. **用户可纠正**：用户对记忆的纠正、抑制、删除是最高优先级来源，不得被后续抽取静默覆盖（17 M6 L39）。
7. **抽取不得删除/静默替换**：只允许 `Add`、`SupersedeProposal`、`Patch`（仅非语义字段）；禁止 `Remove`（17 D4 L198）。
8. **审批卡内容**：展示 diff、来源 receipts、scope、有效期、影响（将失效的派生对象）、风险级别；批量审批有限流与二次确认；`Don't mention this again` = `suppress`，不是删除；审批 token 单次使用，保留 TOCTOU pin（17 D4 L199）。
9. **冲突不覆盖事实**：记忆与 Current fact 冲突时标 `conflict_group` + `Historical/Disputed`；召回时 Current fact 优先，记忆候选标注“与事实账本冲突，已降级”，并上报 PM/用户（17 D6 L232）。
10. **解释旧结论**：UI 用时间与来源解释“为什么这里给的是旧结论”（17 D6 L242）。
11. **跨 Work 必须可见**：跨 Work 召回必须 `cross_work=true`，在 UI/审计显示；共享经验不进入 system，不自动提升为事实（17 D9 L289）。
12. **注入块形态**：`<memory-context>` 放在当前证据之后、单一 user-data 块、固定说明，逐条带来源/时间/状态/信任标签，不与当前证据交错（17 D10 L310）。
13. **注入可审计**：`injected_candidate_ids`、各自 token、丢弃原因写入 CompileReport/ContextRevision/attestation；用户可查（17 D10 L313）。
14. **扫描拒绝可见**：strict 扫描命中 BLOCK 返回可见拒绝原因；渲染时 sanitize/redact，ANSI/控制字符/双向覆盖字符按 18 的渲染规则剥离（17 D11 L328-329）。
15. **UI 基线**：TUI 卡片 + CLI；默认显示 trust/status 徽标；敏感内容默认折叠；不把内部推理/隐私写入 memory；删除/纠正有撤销窗口（软删除可恢复，`suppress`/`forget` 区分）（17 D12 L349）。
16. **最小卡片 + 详情展开**：默认最小卡片（名称/类型/状态/来源/删除），详细页再展开；低风险条目提供“一键全部清除本 Work 记忆”（17 D12 L355）。
17. **渲染入口唯一**：`content` 的渲染必须经过 `render_memory_block`，带 nonce 边界与固定说明；不得包含可闭合标签的原文（L624）。

### 2.4 已写的 TUI/desktop/interactive 条目

- **UI 总要求**，原文（L349）：
  > **UI**：TUI 卡片 + CLI；默认显示 trust/status 徽标；敏感内容默认折叠；不把内部推理/隐私写入 memory；删除/纠正有撤销窗口（软删除可恢复，`suppress`/`forget` 区分）。
- **卡片降级方案**，原文（L355）：
  > UI 复杂、打扰、用户不愿管理；删除确认可能吓阻用户。应对：默认最小卡片（名称/类型/状态/来源/删除），详细页再展开；对低风险条目提供“一键全部清除本 Work 记忆”；撤销窗口；把“用户纠正率/删除后残留”作为指标；不做“模型代用户确认”。
- **提案审批卡**，原文（L199）：
  > **审批**：展示 diff、来源 receipts、scope、有效期、影响（将失效的派生对象）、风险级别；批量审批有限流与二次确认；`Don't mention this again` = `suppress`，不是删除；审批 token 单次使用，保留现有 TOCTOU pin。
- **注入块**，原文（L310）：
  > **顺序**：system 规则（非记忆） > 当前证据（工具输出/文件/事实） > Work 事实 > memory 候选；`<memory-context>` 放在当前证据之后、单一 user-data 块，固定说明，逐条带来源/时间/状态/信任标签；**不与当前证据交错**。
- **渲染约束**，原文（L624）：
  > `content` 的渲染必须经过 `render_memory_block`，带 nonce 边界与固定说明；不得包含可闭合标签的原文。
- **接口行**：context-compiler 接 `AdmissionReport { admitted, historical, needs_evidence, coverage }`/`MemoryCandidate`（L633）；`kiana-permissions` 提供读/写/删/遗忘四类权限与角色矩阵（L640）；`18-trust-boundary` 负责信任语义与候选晋升（L641）。
- **本模块没有** desktop 条目，也没有 TUI 具体页面/键位；只有“卡片 + CLI”。桌面端需要自行展开卡片层级与详情页。

### 2.5 需推送客户端的事件/快照字段

- **`AdmissionReport`（L522-529）**：`admitted[]`、`historical[]`、`needs_evidence[]`、`denied[(CandidateId, DenyReason)]`、`coverage{requested, covered, missing}`、`token_estimate`。
- **卡片字段（L345）**：name、description、type、scope、work、validity、applies_to、trust、status、source receipts、last_used、conflicts。
- **`MemoryCandidate`（L488-504）**：供“为什么召回/为什么拒绝”与降级标注：`entry_id`、`content`、`kind`、`scope`、`status`、`trust`、`confidence`、`provenance`、`applicable`、`validity`、`single_source`、`cross_work`、`score`、`ttl_ms`。
- **`ConflictRecord`（D6 L235）**：`conflict_id`、`candidate_ids`、`evidence_ids`、`proposer`、`scope`、`status`、`resolved_by`、`resolved_at_ms`。
- **删除预览与 `TombstoneV2`（L576-588）**：删除前派生对象列表；删除后 `version/entry_id/name/path/body_digest/body_bytes/reason/actor/forgotten_at_ms/cascaded[]/used_event_ids[]`。`DeletionReport` 结构待补。
- **提案审批卡**：diff、receipts、scope、validity、影响（将失效派生对象）、风险级别、批量限流状态、TOCTOU/token 一次性标记。
- **Grant（L590-599）**：grant_id、from_work_uid、to_scope、purpose、ttl_ms、revocable、granted_by、granted_at_ms；UI 需 `cross_work` 标记。
- **CompileReport 注入记录（D10 L313）**：`injected_candidate_ids`、每条 token、丢弃原因。
- **徽标**：trust（UserConfirmed/Derived/Untrusted）、status（Current/Historical/Unknown/Quarantined）、`single_source`、`cross_work`、conflicts。
- **未定义/待补**：本模块数据段（L379-600）没有独立 `MemoryEvent` 枚举；删除/纠正通知只在 D8 L272 以文字列出（fact-version-graph、receipt-evidence、召回索引/缓存、Work checkpoint），客户端事件 schema 需补。

### 2.6 本模块 UI 矛盾/空白

1. **记忆审批卡与 19 的卡模型不兼容**：17 D4 L199 要求 diff/来源 receipts/影响（将失效派生对象）/风险；19 `ApprovalDisplay`（L343）只有 `action_lines`/`full_payload_ref`/`secret_uses`/`reversibility`/`policy_reason`/`rule_text`/`grant_preview`/`untrusted_labels`，没有 memory diff 与派生失效预览，也没有批量审批语义。
2. **记忆正文是不可信文本，但 17 只写“TUI 卡片 + CLI”**：18 D8 L258 要求进入 TUI 前净化；17 D12 L349 没有引用该约束（只在 D11 L329 提到渲染）。18 G12 L515/L517 又说 `kiana-interactive` 渲染路径净化未核实——记忆卡片的净化路径目前是空白。
3. **两套授权模型**：17 `Grant`（L590，from_work_uid/to_scope/purpose/ttl/revocable）与 19 `StandingGrant`（L420，subject/resource/actions/maxUses/used/revoked）字段与语义不同；UI 若都用“记住/授权”文案会混淆。
4. **三种删除语义需要三种 UI 动作，但 D12 L349 只说“撤销窗口（软删除可恢复）”**：`forget` 会写 tombstone 永久排除、`delete_events` 做不动点、`suppress` 保留审计；三者的不可逆程度不同，撤销窗口对 `forget` 是否成立未说明——需要产品补规则。
5. **`why` 两个查询没有区分入口**：D12 L345 的 `why`（条目为何召回/被拒/影响哪些请求）与 D10 L313 的“本请求注入了哪些记忆”是不同对象，UI 需要两个入口，但模块只给了一个命令名。
6. **Quarantined 的展示规则缺失**：`MemoryStatus::Quarantined`（L403）与 `Admission::Deny`（L507）都可能“不召回”，但前者是条目状态、后者是候选准入结果，卡片如何区分未定义。
7. **批量审批**：17 D4 L199 要求限流与二次确认，但 19 的审批队列按 `(work_uid, run_id, tool_call_id)` 单条 CAS（19 D6 L188），没有批量对象；需要新增批量视图或明确禁止批量。
8. **跨 Work 召回标记没有展示位置**：D9 L289 要求 UI 显示 `cross_work=true`，但卡片/注入块/审批卡都没有指定该字段放在哪里。

---

## 3. 模块 18 信任边界（trust-boundary）

### 3.1 用户可见对象

| 对象 | 关键字段 | 状态/生命周期 | 出处 |
|---|---|---|---|
| `TrustLabel` | `integrity`（Trusted/TrustedConfig/VerifierData/UserData/Untrusted）、`authority`（System/Developer/None）、`scope`（Work(work_uid)/Global）；`join_summary` 取最小完整性、最大作用域、Authority=None；`join_reference` 不升权 | 模型自称不改变标签；只有用户 `DeclassifyGrant` 或独立 verifier 可改变 | L310-329、D1 L136 |
| `SourceKind` | System/Developer/User/WorkLedger/ToolResult/File/Web/Memory/Summary/Verifier/Extension/Hook | 决定渲染角色与来源说明 | L331-335 |
| `SourceEnvelope` | `id`、`kind`、`label`、`origin_digest`、`derived_from[]`、`transform`（truncate/redact/summarize/normalize） | 每个 section 必须带信封；`render_section` 的角色由信封决定，内容不能改变 | L337-352、D2 L151 |
| `RenderedSection` | `role`、`boundary_nonce[16]`、`text` | 渲染结果；nonce 边界防闭合 | L346-350 |
| `CapabilityEnvelope` | principal、fs_read/fs_write、net（Deny/Hosts/Any）、exec、secrets、delegate、rule_of_two | 启动时 + 执行前重算 | L359-368 |
| `RuleOfTwo` | Ok / Violation{properties} / NeedsSplit(principal kinds) | 高危组合判定；不满足即拒 | L370、D3 L169 |
| `McpServerPolicy` | server_id、tier（LocalTrusted/LocalUntrusted/Remote）、definition_digest、allowed_tools | 定义摘要变化使旧审批失效 | L372-378、D3 L170-171 |
| `EgressVerdict` | Allow / Deny(reason) / Ask(UserGrantRequest) | 默认 Deny；Ask 只能由用户 grant 解决 | L383、D4 L186 |
| `UserGrant` | grant_id、host、resolved_addrs[]、port、work_uid、purpose、expires_at_ms、one_shot、audit_id | 一次性放行用后即焚；不继承、不写持久 allow、不跨 Work | L403-411、D4 L190 |
| `TaintSet` / `TaintedValue` | 污点集合/值 | 高危 sink 检查；污点不能创建持久 allow | L418-419、D7 L240-242 |
| `MemoryCandidate` / `FactProvenance` | content/provenance/trust/derived_from/applicable_work/applicable_version/ttl/kind；sources/labels/version_anchor/checked_at | 候选不进 system；事实只经用户或独立 verifier | L425-445、D6 L223-224 |
| `DeclassifyGrant` | 用户授权降密；绑定 toolCallId+argsDigest+resourceScope+policyVersion+profileHash；可撤销 | 只有用户或独立 verifier；配置/skill/规则变化后旧审批失效 | D10 L293-296（数据段未给结构，待补） |
| 降级提示 | `/status` 与 doctor 显式提示缺失项（如 DNS pinning、沙箱网络） | 任一缺失即降级，不静默放行 | D4 L192 |

### 3.2 用户可执行操作

| 操作 | 语义与前置 | 并发/冲突规则 | 确认/权限要求 | 出处 |
|---|---|---|---|---|
| 出站审批（egress Ask） | `EgressVerdict::Ask(UserGrantRequest)` → 用户 grant `{host, resolved_addrs, port, purpose, work_uid, expires_at_ms, one_shot, audit_id}` | 每个新连接逐地址复核并 pin；每跳 redirect 复核；一次性 grant 用后即焚 | 用户显式授权；不继承子 agent、不写持久 allow、不跨 Work；loopback 仅显式本地代理/hook 且带端口+路径白名单 | D4 L188-190、L403-411 |
| Declassify | 用户 `DeclassifyGrant` 或独立 verifier 降密 | 绑定 toolCallId+argsDigest+resourceScope+policyVersion+profileHash；旧审批不重用 | 用户或独立 verifier；可撤销；审计可导出但不含正文 | D10 L293-296 |
| 配置/skill/MCP 变更审批 | 任何对 `.git`/`.kiana`/AGENTS.md/CLAUDE.md/.mcp.json/.vscode/settings.json/技能/hook/权限规则的写，以及 MCP/hook/技能注册变更，都必须审批 | 审批绑定内容摘要；应用后旧审批失效 | 永不自动应用；高风险强确认并展示 diff 与来源 | D6 L226-227、D3 L171、D10 L294 |
| 查看原文 | 审批摘要/通知/终端标题默认净化纯文本；原始输出只在用户显式「查看原文」时展示，且标记来源与风险 | 不自动加载图片/链接/远端资源；预览与 DNS 解析视为 egress | 显式 opt-in；可信渲染器与不可信文本路径分开 | D8 L259-261 |
| 查看来源与标签 | 审批摘要/通知显示来源与标签；审批 UI 展示来源与 digest | — | 只读 | D8 L260、接口 L489/L491 |
| 查看降级状态 | `/status` 与 doctor 显式提示缺失的 egress/沙箱能力 | 失败即拒绝（fail-closed） | 只读 | D4 L192 |
| 权限/技能变更 | skill 分两层：用户技能目录 TrustedConfig 可进 system 但必须转义；Work/Worker/第三方技能只能候选，需用户批准并绑定内容摘要 | 技能正文中的“工具说明”不是权限来源 | 用户批准 | D6 L225 |

**前置与失败语义**：策略不可用、解析器异常、超时、无法判断地址族 → Deny；不得“无法判断就放行”（D4 L191）。MCP `readOnlyHint` 只能收紧，不能放宽（D3 L172）。工具定义摘要变化使旧 pending/grant 失效并重新询问（D3 L171）。

### 3.3 前台硬规则

1. **标签不因模型自称改变**：模型自称可信不改变 label；只有用户 `DeclassifyGrant` 或独立 verifier 能改变（18 D1 L136）。
2. **渲染角色由信封决定**：`render_section` 的 role 由 `SourceEnvelope` 决定，内容不能改变；规范化 NFKC/Cf/伪标签（18 D2 L151-152）。
3. **MCP 分级与摘要**：MCP 按 tier + 定义摘要；`readOnlyHint` 只收紧；定义变化使旧审批失效（18 D3 L170-172）。
4. **egress 默认拒绝**：`EgressGate` 默认 Deny；出站面清单化；检查顺序 URL 规范化 → 域名/IP 分类 → 连接时逐地址 pin → 每跳 redirect 复核（18 D4 L186-188）。
5. **grant 不继承**：用户 grant 不继承给子 agent、不写入持久 allow、不可跨 Work 复用；一次性放行用后即焚（18 D4 L190）。
6. **fail-closed**：策略不可用、解析器异常、超时、无法判断地址族 → Deny（18 D4 L191）。
7. **降级必须显式**：应用层 egress 与沙箱兜底任一缺失就降级，并在 `/status` 与 doctor 中显式提示（18 D4 L192）。
8. **候选不等于事实**：记忆/RAG 只产生候选；进入 Work fact 只有用户显式确认或独立 verifier 在绑定产物/版本上复核（18 D6 L223-224）。
9. **能力承载路径默认 Deny 写**：`.git`、`.kiana`、`AGENTS.md`、`CLAUDE.md`、`.mcp.json`、`.vscode/settings.json`、技能目录、hook 配置、权限规则文件（18 D6 L226）。
10. **配置变更永不自动应用**：审批绑定内容摘要；应用后旧审批失效（18 D6 L227）。
11. **污点与高危 sink**：taint 到 token；高危 sink 检查；污点不能创建持久 allow；回执/证据继承标签，PM receipt 是数据（18 D7 L240-244）。
12. **展示边界统一净化**：模型输出、工具输出、文件/网页/记忆内容进入 TUI、日志、通知、审批摘要前一律视为不可信文本：剥离/转义 ANSI CSI/OSC（含 OSC 8、OSC 52、标题设置）、C0/C1 控制字符、双向覆盖字符（Trojan Source 类）（18 D8 L258）。
13. **不自动加载不可信资源**：不自动加载图片/链接/远端；预览与 DNS 解析视为 egress，需要审批或白名单（18 D8 L259）。
14. **审批摘要/通知净化**：使用净化后的纯文本，并显示来源与标签；原始输出只在用户显式「查看原文」时展示，且标记来源与风险（18 D8 L260）。
15. **可信渲染器独立**：Kiana 自己生成的进度条/颜色可保留 ANSI，但必须与不可信文本净化路径分开；`strip_ansi` 只是工具，不能当策略（18 D8 L261）。
16. **Declassify 绑定与失效**：只有用户或独立 verifier；绑定工具调用/摘要/资源/策略版本/profile 哈希；旧审批不重用；可撤销；审计可导出但不含正文（18 D10 L293-296）。

### 3.4 已写的 TUI/desktop/interactive 条目

- **approval-center 接口行**，原文（L489）：
  > approval-center ｜ `DeclassifyGrant`/`UserGrant` schema、审批绑定字段、审计事件 ｜ 旧审批不重用；grant 可撤销；UI 展示来源与 digest
- **human-attention 接口行**，原文（L491）：
  > human-attention ｜ `sanitize_untrusted`、来源/标签展示格式 ｜ 通知与审批摘要使用净化文本；不自动加载不可信资源
- **G12（渲染净化现状）**，原文（L515）：
  > G12 ｜ 渲染净化不统一：`strip_ansi` 存在，但工具/网页文本的净化策略未核实 ｜ `kiana-core/src/ansi.rs:3`；`kiana-interactive` 渲染路径 ｜ T14 可能仍是展示欺骗/剪贴板外泄
- **未核实声明**，原文（L517）：
  > 说明：G12 的「渲染路径是否统一净化」本次**未核实**，落地前必须先做一次渲染审计；其余 G1–G11 均已在代码或文档中定位。
- **落地阶段 P3**，原文（L545）：
  > 渲染净化审计与接入（G12）；`kiana-evals` 注入回归与发布门禁。
- **测试 T14 类断言**，原文（L573）：
  > `render_neutralizes_osc_and_c1` ｜ OSC 8/52、CSI、C0/C1、双向覆盖字符被净化；可信渲染器不受影响 ｜ `kiana-interactive` + `kiana-trust`
- **「查看原文」**，原文（D8 L260）：
  > 审批摘要、通知、终端标题使用净化后的纯文本，并显示来源与标签；原始输出只在用户显式「查看原文」时展示，且标记来源与风险。
- **本模块没有**具体 TUI 组件或 desktop 条目；只有净化/来源展示的接口约束与“渲染审计”落地项。`kiana-trust` 是拟新增 crate（L521-529），不在根 workspace 之外新增 tauri 依赖。

### 3.5 需推送客户端的事件/快照字段

- **每个渲染 section**：`SourceEnvelope { id, kind, label{integrity, authority, scope}, origin_digest, derived_from, transform }` + `RenderedSection { role, boundary_nonce, text }`（L337-350）。客户端展示来源、标签、digest；不展示 raw 除非用户显式查看。
- **审批/通知摘要**：净化后的纯文本 + 来源/标签 + `raw_available`/风险标记（D8 L260）；原始输出需要单独请求并在风险标记下展示。
- **egress Ask 请求**：`UserGrantRequest`/`UserGrant` 字段：host、resolved_addrs[]、port、purpose、work_uid、expires_at_ms、one_shot、audit_id（L403-411、D4 L190）；UI 需要显示解析地址与 pin 状态。
- **降级状态**：`/status` 与 doctor 的缺失项（egress 闸门、DNS pinning、沙箱网络强制等）（D4 L192）——payload schema 未定义，待补。
- **配置/MCP 变更审批**：内容摘要、来源、diff、旧审批失效原因（D6 L227、D3 L171）。
- **secret**：只推 `SecretUse { name, source, destination, purpose }`（19 L355）；永不推值（18 D5、19 D10）。
- **DeclassifyGrant**：grant 字段与失效条件（D10 L293-296）；结构未在数据段定义，待补。
- **未定义/待补**：`EgressVerdict::Ask` 到 approval-center `ApprovalRequest` 的映射没有给出；`/status` 降级结构没有给出。

### 3.6 本模块 UI 矛盾/空白

1. **G12 渲染净化未核实（L515/L517）**：这是本批所有前端文本展示的前置阻塞项。16/17/19/20 都要求展示工具输出/记忆/命令/网页文本，但 `kiana-interactive` 是否统一净化未核实；在审计前不能承诺“安全渲染”。
2. **egress grant 没有审批卡模型**：18 D4 L190 定义了 `UserGrant`，D4 L383 有 `Ask(UserGrantRequest)`，但 19 `ApprovalClass`（L294）没有 egress 类别，`ApprovalDisplay`（L343）没有 host/resolved_addrs/port/one_shot 字段；需要扩展 19 或新增“出站授权卡”。
3. **DeclassifyGrant 没有 UI 流程**：18 D10 L293-296 要求可撤销、绑定字段、审计导出，但 19 没有对应审批类型，18 数据段也没有结构定义；UI 无法实现。
4. **“查看原文”与“永不显示秘密”是两条不同策略**：18 D8 L260 允许用户显式查看原始不可信文本；19 D10 L220 禁止任何“显示秘密”按钮。UI 必须区分“不可信原文”与“秘密值”，但两个模块没有给出统一组件边界。
5. **`/status` 降级提示没有结构**：18 D4 L192 要求显示，但没有 snapshot/事件字段；桌面端状态栏无法稳定消费。
6. **可信渲染器与不可信净化路径分开（D8 L261）是架构要求**：现有 TUI 渲染管线是否支持两条路径未说明；模块 30/31 必须把它作为渲染层的第一等约束。
7. **标签继承与验收证据**：18 D7 L244 要求回执/证据继承标签，PM receipt 是数据；16 的 evidence 展示（L744）没有提标签，验收 UI 可能把不可信证据显示为普通证据。

---

## 4. 模块 19 审批中心（approval-center）

### 4.1 用户可见对象

| 对象 | 关键字段 | 状态/生命周期 | 出处 |
|---|---|---|---|
| `PermissionProfile` | ReadOnly / WorkspaceWrite / FullAccess | 产品只暴露三个；旧 Default/AcceptEdits 为 legacy，不静默映射到更高权限 | L263-267、D2 L156 |
| `Disposition` | Direct / PreApproved(GrantId) / Ask / HumanOnly | 与 profile 正交；HumanOnly 不能被任何 profile 取消 | L271-276、D2 L156 |
| `PolicySnapshot` / `PolicyFingerprint` | profile、rules、network、mcp、grants、workspace_roots；policy_hash/policy_seq | seq 单调递增并持久化；有效变化才递增 | L278-291 |
| `ApprovalRequest` | binding、display（不含秘密明文）、reason（机器可读 + 模型声称分开）、class、risk、created_at_ms、expires_at_ms | pending 由 append-only 事实 fold；不是可变行 | L300-308、D7 L196 |
| `ApprovalBinding` | approval_id、work_uid/work_id/run_id、tool_call_id、principal、tool{name,builtin,source,fingerprint}、requested_args_digest、executed_args_digest、resource_scope_digest、policy_hash/seq、profile_hash、permission_mode、grant_id | 任一字段不匹配旧审批失效；用户编辑参数是唯一允许 `executedArgsDigest != requestedArgsDigest` 的路径 | L310-326、D5 L180 |
| `ApprovalDisplay` | tool、action_lines[]（完整 payload 规范化，可分页）、full_payload_ref、secret_uses[]、reversibility、policy_reason、rule_text、grant_preview、untrusted_labels[] | 展示层；`resource_scope_digest` 必须基于完整 payload，不能基于截断展示行 | L343-353、L511 |
| `SecretUse` | name、source、destination、purpose | 只描述用途/去向，不含值 | L355-360 |
| `Reversibility` | ReadOnly / Reversible{how} / Irreversible / Unknown | 影响是否提供“记住” | L362-367、D10 L220 |
| `DecisionKind` / `DecisionSource` | Approved/Denied/Expired/Invalidated；User{actor_id}/AutoReview{reviewer_model,prompt_hash,reviewer_decision_id}/Policy{reason} | 来源必须可区分；PM/Worker 的“同意”不是用户同意 | L369-384、L47 |
| `ApprovalDecision` | approval_id、decision_seq、kind、source、decided_at_ms、reason | 单调 decisionSeq；first-decision-wins；重复幂等；冲突返回 `Conflict`；过期/终态后 `TooLate` | L386-393、D6 L188 |
| `ApprovalStatus` | Pending / ApprovedPendingExecution / Executing / Executed / Failed / Denied / Expired / Invalidated / OutcomeUnknown | 队列状态机；`OutcomeUnknown` 与 `Failed` 不同 | L395-405、D6 L188 |
| `ExecutionLease` | approval_id、execution_seq、tool_call_id、expires_at_ms | 防重复 dispatch；结果按 `(approvalId, toolCallId)` 去重 | L407-412、D6 L188 |
| `ApprovalToken` | binding + lease；不实现 Clone/Copy | 单次消费；执行后只留 execution 事实 | L414-418、L510 |
| `StandingGrant` | grant_id、source_approval_id、subject、resource、actions、created_at/expires_at、max_uses/used、policy_seq_at_issue、revoked_at | TTL：Session ≤24h；Work 默认 24h/上限 7d；Project 默认 7d/上限 30d；UserGlobal 默认 24h/上限 7d；永不过期不允许；maxUses 默认 50/上限 1000；只读 grant 在 TTL≤24h 时可无限次 | L420-432、D4 L172 |
| `GrantSubject` / `GrantResource` / `GrantPreview` | UserGlobal / Work(workUid)；tool、command_prefix、exact_command、path_prefix、domain、mcp_server；grant + rule_text | 审批卡“记住”必须预览精确规则文本，而不是“允许这个工具” | L434-451、D4 L172 |
| `SubagentPermissionProof` | parent/requested/effective profile hashes、policy seq、dimensions[]、grant_subset witnesses | 任一维度无法交集即拒绝 spawn；PM→Sub-PM→Worker 最多三层 | L453-461、D9 L212 |
| `ApprovalError` | Conflict{current}、TooLate{status}、Orphan、BindingMismatch、PolicyChanged、GrantRevoked、Unavailable、ReviewerUnavailable、Internal | 客户端需按类型刷新/提示 | L463-473 |
| `ApprovalViolation` | kind、approval_id、principal、expected/actual digest、policy_seq、severity；不含秘密 | 3 次连续违规暂停 Work；fail-closed | L475-483、D11 L228 |
| `ApprovalOutcome` | Approved / Denied / Expired / Unavailable | `Unavailable` 必须 fail-closed，不能当“继续” | L42-47 |

队列状态机（D6 L188）：

```text
Pending → ApprovedPendingExecution → Executing → Executed | Failed | OutcomeUnknown
Pending → Denied | Expired
策略变化 → Invalidated
Deny 例外：ApprovedPendingExecution 尚未取得 execution lease 前，显式 Deny 取消批准（deny-wins）；
        执行开始后，迟到 Deny 只记录审计，不回滚已发生的副作用。
```

TTL/提醒：默认 10 分钟（`DEFAULT_APPROVAL_TTL_MS=600_000`），可配置 1–60 分钟；50%/80% 发提醒，100% 写 `Expired`；同一 Run 进入失败；绝不自动批准；deadline 由 `kiana-durable` 持久作业执行，TUI 关闭也落 `expired` 事实（D7 L196）。

### 4.2 用户可执行操作

| 操作 | 语义与前置 | 并发/冲突规则 | 确认/权限要求 | 出处 |
|---|---|---|---|---|
| Approve / Deny | `DecisionCommand { approval_id, expected_status, expected_decision_seq, idempotency_key, decision, source }`；只在 PermissionEngine 返回 `Ask` 后产生请求 | CAS 期望 `Pending`；first-decision-wins；重复同种决定幂等；第二种决定返回 `Conflict{current}` 不覆盖；未知 approvalId 拒绝；过期/终态后 `TooLate`；执行 lease 防重复 dispatch | 只有人类或受限 auto-review 能产生 Approved；PM/Worker/Sub-PM 不能批准任何审批（含自己的） | L188-192、L498-505、D13 L244 |
| 记住（创建 StandingGrant） | 从“总是允许”或管理员配置创建；绑定精确资源/动作/TTL/maxUses/subject/policySeq；审批卡预览精确规则文本 | 子 agent 只能继承子集；不能延长 TTL/增加次数/扩大资源；撤销写墓碑、下一次评估立即失效 | 默认 scope 当前 Work；跨 Work/global 必须显式选择并二次确认，默认关闭；HumanOnly/不可逆动作不提供“记住” | D4 L172、D10 L220 |
| 撤销 grant | 写 append-only 墓碑；`policySeq` 递增；下次评估立即失效，不重写 settings | 撤销后不可恢复；到期提醒与 `doctor` 列表 | 用户/管理员 | D4 L172-175 |
| 首次切换 FullAccess | 显式危险确认 | 不提供“关闭所有检查”的开关；每次 FullAccess 下 Deny/Ask 写审计 | UI 明确写“仍会拦截 Deny/灾难命令/受保护路径” | D2 L159 |
| 用户编辑参数 | 前端编辑 → 重新做 shell/path/domain 分析 → 生成新 `ApprovalRequest`（可复用 approvalId 的“修订”事实，但不能复用旧令牌） | 唯一允许 `executedArgsDigest != requestedArgsDigest` 的路径；模型改参数一律视为不匹配 | 用户显式编辑 | D5 L180 |
| 等待/超时 | TUI 可显示倒计时；TTL 100% 过期；deadline 即使 UI 关闭也生效 | 同一 Work 的 active Run 停在 AwaitingApproval；其他 Work 继续；同 Work 只允许只读/取消/补证，不允许新写/执行分支 | 绝不自动批准；无人值守/通道不可用 = `Unavailable`，绑定工具拒绝 | D7 L196、D13 L244 |
| 重启恢复 | pending 重建队列并可见；`ApprovedPendingExecution` 无执行事实 → 重新校验绑定/策略后只自动继续一次；有 dispatch 无 result → `outcome_unknown` + Work `NeedsManualReconciliation`；有 result 只对账不重跑 | 自动继续仅一次；不得自动重放所有 ApprovedPendingExecution | 系统执行；UI 展示恢复结果 | D7 L196-199 |
| 子 Agent 审批 | Headless → Deny；Interactive → 父 broker，principal 是子 Agent；Sub-PM 不能批准 Worker | 子 Agent 之间审批隔离，不能共享 ApprovalToken；Run 结束后嵌套调用 fail-closed | 只有人类/受限 auto-review 能批 | D9 L212 |
| 自动审核（用户无操作） | 三态 `ApproveOnce`/`Reject`/`Abstain`；只处理 Tier A 低风险只读；不同模型家族；无工具/无秘密 | 不能覆盖 Deny，不能创建 grant，不能满足 HumanOnly，不能批准不可逆/删除/覆盖/权限变更/秘密/网络外发/新域名/MCP destructive/open-world/workspace 外写；连续 3 次或累计 20 次拒绝熔断 | 默认关闭；记录 reviewer model/prompt hash/decision id | D8 L204 |
| 处理违规 | 写 `kiana.approval.violation`；执行路径 fail-closed；同一 Work 连续 3 次违规暂停 Work，要求人工 | 审计写入失败不能反向放行 | 观察 + 人工 | D11 L228 |

**禁止**：UI 直接写审批状态；attention 写 `approval.decision`；把 PM/Worker 的“同意”当用户同意；fork 复制 pending（D13 L244）。

### 4.3 前台硬规则

1. **Deny 永远优先**：审批通过不能覆盖 Deny、安全地板、内容级 Ask、受保护目录、凭据地板（19 不变量 1 L35）。
2. **没有决定就不执行**：沉默、超时、无人值守、通道不可用只能导致拒绝/过期/暂停，不能导致批准（19 不变量 2 L36）。
3. **一次审批只授权一次执行**：令牌不可克隆、不可跨 toolCallId/Work/principal；执行后失效（19 不变量 3 L37）。
4. **审批只能收窄**：任何授权继承、子 Agent、Sub-PM、自动审核只能取交集（19 不变量 4 L38）。
5. **Agent 不能给自己盖章**：PM/Worker/Sub-PM/auto-review 都不能批准自己的请求；只有人类或受限 auto-review 能产生 Approved，且来源可区分（19 不变量 6 L40）。
6. **审批绑定 Ask 是 attention 静默的例外**：审批超时按 `Expired`，同一 Run 失败；非审批 ask 才可用 `no_responder`/`timed_out`（19 L46）。
7. **PM/Worker 的“同意”不是用户同意**：只能补证据、缩小范围、请求人类决定（19 L47）。
8. **FullAccess 不是全放行**：UI 明确写“仍会拦截 Deny/灾难命令/受保护路径”；首次切换需要显式危险确认；不提供“关闭所有检查”的开关（19 D2 L159）。
9. **HumanOnly 不可被 profile 取消**：grant、auto-review、PM/Sub-PM 都不能满足（19 D2 L156）。
10. **“记住”必须预览精确规则文本**：不是“允许这个工具”（19 D4 L172）。
11. **grant 不允许永不过期**：TTL/maxUses 上限；跨 Work/global 默认关闭并二次确认（19 D4 L172）。
12. **用户编辑参数必须重新分析**：只有这条路径允许 `executedArgsDigest != requestedArgsDigest`；生成新 ApprovalRequest，复用 approvalId 修订事实但不能复用旧令牌（19 D5 L180）。
13. **冲突 UI 必须说明**：显示“已由谁在何时决定”，提供刷新；重复点击幂等；乱序不覆盖（19 D6 L191）。
14. **空 TTL 绝不自动批准**：50%/80% 提醒，100% Expired，同一 Run 失败；deadline 关 TUI 也生效；调度器失败 fail-closed（19 D7 L196）。
15. **等待时 Work 连续**：同一 Work 只停写/执行，只允许只读查询/取消/补证据；其他 Work 继续；fork 不复制 pending（19 D7 L196、D13 L244）。
16. **自动审核边界**：只 Tier A；不能覆盖 Deny/创建 grant/满足 HumanOnly/批准不可逆/外发/秘密等；连续 3 次或累计 20 次拒绝熔断（19 D8 L204）。
17. **子 Agent 只减不增**：PM→Sub-PM→Worker 最多三层；Sub-PM 不能批准 Worker；Headless Ask→Deny；子 Agent 不能共享 token（19 D9 L212）。
18. **审批卡必须完整可审**：完整可执行 payload；长内容分页/滚动；不允许省略号替代唯一可审内容；高风险必须先展开完整视图才能批准；终端无法展示时导出文件/编辑器并记录“已查看完整内容”（19 D10 L220）。
19. **秘密隔离**：`SecretUse` 只给 name/source/destination/purpose；值永不进入模型上下文/卡片/审计/Work context；参数用 `SecretRef`；回显脱敏；未知但像秘密显示“已隐藏 N 项”；**不提供“显示秘密”按钮**（19 D10 L220）。
20. **不可信文本转义**：工具描述、模型理由、文件内容加来源标签并转义 ANSI/控制字符/bidi，显示原始与转义两种形式；不允许隐藏超链接或零宽字符伪装（19 D10 L220）。
21. **HumanOnly/不可逆不提供“记住”**；跨 Work/global 二次确认（19 D10 L220）。
22. **策略/工具变更失效**：`ApprovalPolicyFingerprint` 替换常量；pending 携带旧 hash/seq；`tools/list_changed` 或工具指纹变化使 pending 和 grant 失效并重新询问；策略文件完整性不匹配 fail-closed（19 D12 L236）。
23. **违规 fail-closed**：`approval.violation` 不含秘密；连续 3 次暂停 Work；审计不是安全边界，强制在 PermissionEngine/ApprovalCenter 执行前检查（19 D11 L228）。
24. **通知分工**：提醒由 attention 按 TTL 50%/80% 发送；审批中心只负责到期写 `Expired`（19 D13 L244）。
25. **审批不等于验收**：审批通过不等于验收通过；执行结果仍进入独立验证；deny/expire 不自动改判为批准，Work 保持可恢复（19 D13 L244）。

### 4.4 已写的 TUI/desktop/interactive 条目

- **kiana-interactive 接口行**，原文（L527）：
  > `kiana-interactive` ｜ `ApprovalCard::render_for`、`PermissionCardChoice`、完整 payload 全视图 ｜ 无法展示完整 payload → 高风险不允许批准；危险动作默认焦点 Reject [R45]
- **已有资产**，原文（L544、L547）：
  > append-only 审批事实、first-request/first-decision、10 分钟 TTL、同一 Run 恢复、`/work approve|deny`、危险卡默认拒绝、`outcome_unknown` 对账，都是正确方向 [R34][R38][R39][R54]。
  > 卡片的危险动作默认焦点 Reject、Enter 不批准、ANSI/宽度处理已有，D10 在此基础上补全视图、指纹、grant 预览和 `SecretRef` [R45]。
- **work_context 的 pending 摘要**，原文（L548）：
  > `work_context` 已有 Work header/objective/constraints/acceptance/run state，D13 只增加一个紧凑的 pending 审批摘要，不重复 attention 的收件箱 [R46]。
- **差距（审批卡）**，原文（L564）：
  > 审批卡 ｜ 现有 `ApprovalCard`、危险默认拒绝、按 key 名脱敏、args 截 500 字符、写预览 40 行 [R45] ｜ 无完整 payload 视图、toolFingerprint、grant 预览、`SecretRef`、反 bidi/ANSI 的系统性保证 ｜ `kiana-interactive/src/render_core/approval.rs` ｜ A4
- **TUI 覆盖缺口**，原文（L567）：
  > RPC/入口 ｜ `/work approve|deny` 已有 [R56]；typed RPC 仍未实现（按 [R34] §2.7） ｜ 非 Work 的 Ask 没有统一路由；TUI 卡未覆盖所有 Ask ｜ `kiana-session` + `kiana-rpc-*`/`kiana-coding-agent` 入口 ｜ A4
- **三条关键时序**，原文（L536-538）：
  > 1. **请求**：工具调用 → PermissionEngine `Ask` → `ApprovalCenter::request` 写 `kiana.approval.request` → Work CAS `Running → AwaitingApproval` → attention 发提醒 → 等待决定/取消/TTL。
  > 2. **决定**：TUI/RPC/auto-review → `decide` CAS `Pending` → 写 `kiana.approval.decision`（`decisionSeq`）→ 若 Approve：Work `AwaitingApproval → Running`，签发 `ApprovalToken`；若 Deny/Expired：同一 Run `Failed`，Work 保留可恢复。执行前重新评估；通过后写 `dispatch`，执行完写 `result`。
  > 3. **恢复**：启动扫描 pending → fold 请求/决定/执行 → 未决定：重建队列并显示；已批准未执行：重新校验后只自动继续一次；已 dispatch 未 result：写 `outcome_unknown` + `NeedsManualReconciliation`；已有 result：只对账不重跑。
- **测试（客户端必须满足）**：T13 `restart_pending_visible`（重启后 pending 出现在 `/work approvals`，L602）；T31 `secret_never_serialized`（L620）；T32 `bidi_ansi_escaped`（L621）；T33 `full_payload_available_no_silent_truncation`（L622）；T34 `dangerous_default_reject`（L623）；T38 `approval_does_not_imply_acceptance`（L627）。
- **桌面端相关**，原文（L580）：
  > **是否新建 crate**：首版不新建。……只有当桌面端/独立 RPC host 需要脱离 `kiana-session` 复用审批队列时，再提取 `kiana-approval`，且只提取纯类型 + store trait，不复制状态机。
- **本模块没有** TUI 页面/键位/布局设计与 desktop 条目；只有卡片的渲染接口、默认焦点/Enter 语义与 full view 要求。

### 4.5 需推送客户端的事件/快照字段

- **`ApprovalRequest`（L300-308）**：binding、display、reason（机器可读 + 模型声称分开）、class、risk、created_at_ms、expires_at_ms。
- **`ApprovalDisplay`（L343-353）**：tool、action_lines[]（完整 payload 的规范化展示行，可分页）、full_payload_ref、secret_uses[]、reversibility、policy_reason、rule_text、grant_preview、untrusted_labels[]；**不含秘密明文**。
- **binding（L310-326）**：approval_id、work_uid/work_id/run_id、tool_call_id、principal、tool{name,builtin,source,fingerprint}、requested_args_digest、executed_args_digest、resource_scope_digest、policy_hash/seq、profile_hash、permission_mode、grant_id。
- **状态/决定**：`ApprovalStatus`、`decision_seq`、`ApprovalDecision{kind, source, decided_at_ms, reason}`、`ExecutionLease{execution_seq, expires_at_ms}`；错误 `Conflict{current}`/`TooLate{status}`/`Orphan`/`BindingMismatch`/`PolicyChanged`/`GrantRevoked`/`Unavailable`。
- **事件名（attention 接口 L523）**：`approval.pending`、`approval.resolved`、`approval.expired`；提醒 50%/80% 由 attention 发送。
- **grant 列表**：`StandingGrant` 全部字段 + `GrantPreview.rule_text`；到期提醒、`doctor` 列表（D4 L175）。
- **违规**：`ApprovalViolation{kind, approval_id, principal, expected/actual digest, policy_seq, severity}`；不含秘密（L475-483）。
- **策略指纹**：`PolicyFingerprint{policy_hash, policy_seq}`；`tools/list_changed`、grant 撤销/过期递增 seq（D12 L236）。
- **auto-review 决定**：`DecisionSource::AutoReview{reviewer_model, prompt_hash, reviewer_decision_id}`，UI 必须可与用户决定区分（L376-384）。
- **未定义/待补**：`approval.pending/resolved/expired` 的具体 payload schema、`/work approvals` 列表分页/排序协议、通知⇄审批中心的统一回执。

### 4.6 本模块 UI 矛盾/空白

1. **TUI 卡未覆盖所有 Ask（L567）**：非 Work 的 Ask 没有统一路由；A4 只改 `render_core/approval.rs`。
2. **`work_context` 紧凑 pending 摘要只有要求（L548）**，没有设计：字段、条数、刷新频率、与 attention 收件箱的去重都未定义。
3. **跨 Work/global 二次确认没有交互设计**：D4 L172 只规定“必须显式选择并二次确认”，没有卡片/弹窗/输入确认形式。
4. **本模块卡片模型无法承载 16/17/18 的非工具审批**：16 用户覆盖（L902）、17 记忆提案（L199）、18 egress `UserGrant`（L190/L383）都没有 `ApprovalClass` 与 `ApprovalDisplay` 字段；直接复用会丢关键信息。
5. **三种 grant 模型**：19 `StandingGrant`（L420）、17 `Grant`（L590）、18 `UserGrant`（L403）语义不同，UI 不能统一叫“记住/授权”。
6. **批量审批缺失**：17 D4 L199 要求批量限流 + 二次确认；19 队列按单 tool_call CAS（D6 L188），没有 batch 对象。
7. **违规暂停 Work 的 UI 未定义**：D11 L228 只说连续 3 次暂停并要求人工，没有横幅/恢复入口/申诉。
8. **fork 后 pending 的展示未定义**：D13 L244 规定 fork 不复制 pending；新 Work 的审批视图应显示什么、旧 Work pending 如何提示未定义。
9. **auto-review 的可解释性**：`DecisionSource` 有 reviewer model/prompt hash/decision id，但 UI 是否展示、如何展示“自动批准”未规定；L204 还要求记录 reviewer model 等，可能进入审计而非卡片。
10. **秘密/不可信原文两套策略**（同 18.6）：19 禁止显示秘密，18 允许显式查看原文；卡片需要明确“不可信原文可查看、秘密不可查看”。

---

## 5. 模块 20 恢复与失败（recovery-failure）

### 5.1 用户可见对象

| 对象 | 关键字段 | 状态/生命周期 | 出处 |
|---|---|---|---|
| `RecoveryFacts` | now_ms、trigger、approvals[]、executions[]、runs[]、transcript、background[]、lease | `RecoveryEngine::plan` 的强制输入；不再提供只给 transcript 的生产入口 | L619-628、L153 |
| `RecoveryTrigger` | Startup{process_lost} / Reconnect{network_lost} / UserResume{work_uid} / BackgroundSweep | 启动、重连、`/work resume` 都只调用一个 `run(trigger)` | L630-635、L145 |
| `RecoveryPlan` / `RecoveryAction` | classification、actions[]、conflicts[]、report；HoldPendingApproval、ResumeApprovedExecution、MarkOutcomeUnknown、SynthesizeToolResult、FinalizeRun、ArchiveLateResult、RebuildContext、Propose | 四阶段串行不可换序；apply 只能按 actions 顺序执行 | L637-653、L145-149 |
| `SourceConflict` | ApprovalVsLedger / LedgerVsTranscript / ExecutionVsTranscript / LeaseConflict | 两源冲突不选边：`NeedsManualReconciliation` + 冻结新写入 + 提案 | L655-660、L151 |
| `EffectClass` | PureRead / IdempotentWrite / Compensable / UnsafeToRetry / Unknown（按 UnsafeToRetry） | 决定崩溃后动作；MCP hint 只作提示 | L668-674、D2 L187-197 |
| `ExecutionKey` / `ExecutionPhase` / `ExecutionFact` | work_uid/work_id/run_id/tool_call_id/args_digest；Dispatched{effect,tool,resource_scope}、Result{status succeeded|failed|unknown, output_digest, result_ref}、OutcomeUnknown{reason}；approval_id、at_ms、policy_version | 两阶段事实；dispatch 先于副作用；result 写失败不改写成 failed | L676-707、D2 L198-202 |
| `ErrorClass` | Spec / Orchestration / Verification / Tool(Transient|Deterministic|UnknownOutcome) / Environment(Transient|Permanent) / Unknown | 决定是否可重试 | L712-719、D6 L377-387 |
| `FailureAttribution` | class、run_id、step_id、role、tool、first_bad_event_id、evidence_locator、confidence、source(Deterministic|ModelHypothesis) | 确定性定位优先；Unknown 显式；模型假设不是证据 | L721-731、D7 L441-449 |
| `RetryBudget` / `RetryAction` / `ExternalSignal` | max/used step retries、run attempts、replans、consecutive_failures、next_earliest_ms；RetryStep/SwitchStrategy/SwitchWorker/Escalate/Stop；signal kind/event_ids/digest | 持久化；门控四条；阶梯；单层重试 | L733-756、D6 L389-400 |
| `RecoveryProposal` | proposal_id、mode、action、work_uid/work_id/run_id/run_seq/terminal_seq/epoch/plan_hash、evidence[]、created_at_ms、state | Pending → Applied/Rejected/Superseded/Escalated/Expired；Applied 终态；绑定字段变化 → Superseded | L762-797、D5 L323 |
| `ProposalAction` | Resume、RetryStep、MarkExecuted、MarkNotExecutedAndRetry、Abandon、RestoreWorkspace、ReviewLateResult、Defer、Escalate | 安全动作不生成提案，自动执行并写报告 | L778-788、D5 L324 |
| `RecoveryDecision` | proposal_id、expected_plan_hash、decision(Apply/Reject/Defer/Escalate)、decided_by(User|HostPolicy)、at_ms | 第一个有效决策生效；重复幂等并审计；系统永不自批准 | L799-805、D5 L323-324 |
| `RecoveryReport` | report_id、session_id、trigger、started/finished、partial、works[]、auto_actions[]、proposals[]、conflicts[]、skipped[]、dead_letters[]、diagnostics[] | 启动/重连输出；ephemeral 附件，不写对话历史、不持久化、不含密钥 | L811-825、D5 L330-332 |
| `WorkRecoverySummary` | work_uid、work_id、run_id、run_seq、observed(Live|Terminal|Interrupted|Unknown)、verdict(Continue|HoldApproval|NeedsHuman|Archived|SkipLive)、last_good_event_id、needs[] | 每个 Work 的恢复摘要 | L827-836 |
| `LateResultArchived` | work_uid、work_id、run_id、run_seq、terminal、archived_at_ms、reason(stale_run|duplicate_terminal|stale_epoch)、evidence_ref | 只追加历史；`/work status` 与审计可见；不改变当前 Run/header/验收 | D3 L253 |
| `DeadLetter` | signature、attempts、first_seen_ms、last_seen_ms、evidence_ref、remediation | `recovery_attempts` 达 2 或同一 crash_signature 连续 2 次；Work → NeedsManualReconciliation，不再自动恢复；只能用户 `ClearDeadLetter` | D9 L548-552 |
| `WorkContextCheckpointV3` | 绑定 Run/基线/digest；见 D8 L481-492 | 恢复也校验 tool_schema_hash/binary_version；只恢复 agent 写过的文件 | D8 L481-497 |

### 5.2 用户可执行操作

| 操作 | 语义与前置 | 并发/冲突规则 | 确认/权限要求 | 出处 |
|---|---|---|---|---|
| 确认/应用恢复提案 | `RecoveryDecision`：Apply / Reject / Defer / Escalate；提案绑定 `(proposal_id, work_uid, run_id, run_seq, terminal_seq, epoch, plan_hash)` | 第一个有效决策生效；重复幂等并审计；绑定字段变化 → Superseded，旧提案不生效；Applied 是终态，不可重复应用 | 用户；宿主策略只能在用户预先授权范围内代为应用，并记录授权来源；系统永不自批准 | D5 L322-324、L799-805 |
| MarkExecuted | 记录“已发生” + 用户证据 → Run 以 `Interrupted` 终态化（不是成功）→ 不自动提交验收；用户可再开新 Run 观察外部状态 | 与 MarkNotExecutedAndRetry 互斥，第一个有效决策生效 | 用户人工确认 | D5 L326 |
| MarkNotExecutedAndRetry | 写 resolution 事实 → 允许同 Work 追加新 Run（`retried_from`）→ 走准入 | 不能绕过准入；不能重复副作用 | 用户人工确认 | D5 L327 |
| Abandon | Work → Closed/Rejected，保留证据 | — | 用户人工确认 | D5 L328 |
| RestoreWorkspace | 显式恢复文件 checkpoint，需用户确认；恢复后 Run 仍按“已中断”处理，不自动重跑工具 | 不是回滚副作用；不是自动重放 | 用户显式确认 | D4 L288、D5 L322 |
| ReplayUserPrompt | 仅用于 `InterruptedPrompt`，把用户最后一条消息作为一次新的 model turn 重放；必须写 intent + dispatched 标记，只允许一次；`InterruptedTurn` 永不走此模式 | 同一 entry_id 只重放一次；标记先 intent 后 dispatched | 用户触发；离线只读调试重放另行允许 | D4 L289-292 |
| ClearDeadLetter | 清除死信、重置计数并记录审计 | 不得自动清除；清除后 Work 才可继续 | 只能用户 `RecoveryDecision` | D9 L551 |
| 查看恢复报告 | 启动/重连输出 `RecoveryReport`：触发原因、自动动作、需人工提案、跳过项、死信、冲突证据 | 报告 ephemeral；不写对话历史；不含密钥 | 只读 | D5 L330-332 |
| 查看 `/work status` | 每个 Work 的 Run 序号、最后好事件、未知结果、归档迟到结果 | 只读 | 只读 | D5 L331 |
| 查看死信 | 显示 `signature/attempts/first_seen/last_seen/evidence_ref/remediation`；`attempts` 与 `recovery_attempts` 分开显示 | 只读 | 只读 | D9 L549-552 |
| 接收 `work/recovery` / banner | RPC 事件 + TUI banner；报告作为 ephemeral 附件 | 不持久化；不自己发通知（提案走 04 收件箱） | 只读 | D5 L332-333 |

**禁止**：UI 直接写状态（L885）；恢复重放决策/执行（D4 L290）；系统自批准（D5 L324）；自动清除死信（D9 L551）。

### 5.3 前台硬规则

1. **四阶段串行不可换序**：Phase A 审批事实 → B Run 对账 → C 悬挂调用修复 → D 上下文重建；A–C 落定前不写新 checkpoint（20 D1 L145-149）。
2. **三源分工固定**：审批事实回答“允许吗/批了吗/派发了吗/有结果吗”；Work 账本回答“谁拥有、是否活着、是否终态、顺序与版本”；transcript 回答“模型看到了什么”；无 execution fact 时 transcript 只是弱证据（20 D1 L150）。
3. **冲突不选边**：两源冲突 → `NeedsManualReconciliation` + 冻结该 Work 新写入 + 提案；报告列出冲突两条证据（20 D1 L151）。
4. **已批准未派发固定处理**：TTL 未过期 + 原 Run 非终态 + 绑定重校验通过 → 同一 Run 执行且只执行一次；TTL 过期 → Expired 不执行；原 Run 终态/无法续跑/绑定失败 → 不执行，生成 Resume 或 Escalate 提案（20 D1 L154-157）。
5. **unknown 不是 failed**：`result.status` 只能是 `succeeded|failed|unknown`；网络错误、超时、进程丢失默认 unknown；合成工具结果用 `outcomeUnknown:true` + `effectClass` + “不要重试，向用户报告”；验收侧看到 unknown 不得判通过（20 D2 L201-209）。
6. **dispatch 先于副作用**：`dispatch` 必须在副作用发生前 durable 写入；写失败则不执行；`result` 写失败不得把已产生结果改成失败，只留诊断（20 D2 L198-202）。
7. **迟到结果只归档**：`LateResultArchived` 只追加历史，不改变当前 Run、Work header、验收结论；在 `/work status` 与审计可见（20 D3 L253）。
8. **UI 显示 `run_seq` 与“已归档”标识，文案不承诺时间顺序**（20 D3 L272）。
9. **恢复向前续跑，不做决策级重放**：`ResumeForward` 默认；禁止 `ReplayDecision`/`ReplayExecution`；`ReplayUserPrompt` 仅 InterruptedPrompt 一次；调试重放只读、带 `replay_schema_version`，无法重放标 `Unreplayable`（20 D4 L285-292）。
10. **提案状态机与绑定**：Pending → Applied/Rejected/Superseded/Escalated/Expired；Applied 终态；绑定字段变化 → Superseded；第一个有效决策生效（20 D5 L322-323）。
11. **谁可应用**：用户；宿主策略只在用户预先授权范围内代为应用并记录授权来源；系统永不自批准；安全动作自动执行并写报告（20 D5 L324）。
12. **NeedsManualReconciliation 三种出口**：MarkExecuted → Interrupted（不是成功）；MarkNotExecutedAndRetry → resolution + 新 Run `retried_from` → 准入；Abandon → Closed/Rejected；当前只能 `close_work`，`resolve_reconciliation` 待补（20 D5 L325-328）。
13. **可见性**：启动/重连 `RecoveryReport`；`/work status` 每个 Work 的 Run 序号、最后好事件、未知结果、归档迟到结果；RPC `work/recovery`；TUI banner；报告不写对话历史、ephemeral、不含密钥（20 D5 L329-332）。
14. **提案走 04 收件箱**：恢复不自己发通知（20 D5 L333）。
15. **重试是门控**：四条同时满足（错误类别可重试、有新外部信号且 digest 不同、预算足够、动作指纹不同）；反思文本不是证据；阶梯 RetryStep→SwitchStrategy→SwitchWorker→Escalate；预算持久化；单层重试；跨重启退避 clamp（20 D6 L389-401）。
16. **死信上界**：`recovery_attempts` 达 2 或同一 `crash_signature` 连续 2 次 → DeadLetter + NeedsManualReconciliation，不再自动恢复；启动总预算默认 30s，超出输出 partial 报告；死信只能用户 `ClearDeadLetter` 清除；`attempts` 与 `recovery_attempts` 分开展示（20 D9 L548-552）。
17. **UI 禁止直接写状态**：TUI/RPC/print 只提供报告、提案、状态查询；渲染与确认入口；禁止“UI 直接写状态”（20 L885）。
18. **平台约束**：恢复编排在 `kiana-session`；纯类型在 `kiana-session-core::recovery`；UI/RPC 在 `kiana-interactive` + 现有 RPC/print；LocalSet；CancellationToken；所有 JSON 走 kiana-json；不新建 `kiana-recovery` crate（20 D10 L581-587）。

### 5.4 已写的 TUI/desktop/interactive 条目

- **TUI/RPC/print 接口行**，原文（L885）：
  > TUI/RPC/print ｜ `RecoveryReport`、提案、状态查询 ｜ 渲染与确认入口 ｜ UI 直接写状态
- **可见性要求**，原文（L329-333）：
  > 1. 启动/重连输出 `RecoveryReport`，包含触发原因、自动动作、需要人工的提案、跳过项、死信、冲突证据；
  > 2. `/work status` 显示每个 Work 的 Run 序号、最后好事件、未知结果、归档的迟到结果；
  > 3. RPC 发 `work/recovery` 事件；TUI 显示 banner；报告不写进对话历史，作为 ephemeral 附件（I6），不持久化、不含密钥；
  > 4. 提案通过 04 的收件箱投递；恢复不自己发通知。
- **报告示例（用户可见）**，原文（L336-346）：
  ```text
  恢复报告（会话 abc）
  触发：进程在 03:12 非正常退出
  自动完成：3 个 Work 终态化；2 个后台任务通知补发；1 个审批按过期处理
  需要你确认：
    W-7 / run r-3：已批准并已派发，但结果未知（bash，03:10:22 派发）
       → /work recover mark-executed r-3  或  /work recover retry r-3
    W-9 / run r-1：轨迹与账本的终态冲突（账本 Running，轨迹已完成）
       → /work recover reconcile r-1
  未重试：1 个 unsafe-to-retry 调用；0 个重复副作用
  ```
- **迟到结果展示**，原文（D3 L253、L272）：
  > 3. 迟到/重复结果的处理是 `LateResultArchived { work_uid, work_id, run_id, run_seq, terminal, archived_at_ms, reason: stale_run | duplicate_terminal | stale_epoch, evidence_ref }`：只追加历史，不改变当前 Run、不改变 Work header、不改变验收结论；在 `/work status` 与审计里可见。
  > 4. 用户可能期望「最新完成的就是最新状态」。应对：UI 明确显示 `run_seq` 与「已归档」标识；文案不承诺时间顺序。
- **死信展示**，原文（D9 L551-552）：
  > 死信的清除只能由用户 `RecoveryDecision` 执行（`ClearDeadLetter`），清除后重置计数并记录审计；不得自动清除。
  > 恢复尝试计数与 Run 的 `attempts` 分开：`attempts` 是业务续跑次数，`recovery_attempts` 是崩溃循环计数；二者都展示。
- **差距（没有 UI）**，原文（L917-918）：
  > G8 ｜ 无类型化提案/决策；`WorkRecoveryReport` 只在内部 ｜ `work_store.rs:1128` [9] ｜ 用户看不到、无法处理 ｜ `recovery_protocol.rs` + 报告事件 + UI/RPC ｜ P1
  > G9 ｜ `NeedsManualReconciliation` 只能 `close_work`，不能「确认未执行后重试」 ｜ `work_api.rs:450-495` [50] ｜ 未知结果 Work 永久卡住 ｜ 请 02 提供 `resolve_reconciliation`；本模块出提案 ｜ P1（依赖 02）
- **现有资产**：`WorkRecoveryReport` 已有 terminalized/resumable/skipped_live/awaiting_approval/needs_reconciliation 字段（L903），但只在内部；A5/A7 才落 UI/RPC。
- **本模块没有** TUI 页面/键位/布局设计与 desktop 条目；只有报告、banner、`/work status`、提案确认入口的要求。

### 5.5 需推送客户端的事件/快照字段

- **`RecoveryReport`（L811-825，完整字段）**：report_id、session_id、trigger、started_at_ms、finished_at_ms、partial、works[]、auto_actions[]、proposals[]、conflicts[]、skipped[]、dead_letters[]、diagnostics[]。
- **`WorkRecoverySummary`（L827-836）**：work_uid、work_id、run_id、run_seq、observed、verdict、last_good_event_id、needs[]。
- **`RecoveryProposal`（L762-776）**：proposal_id、mode、action、work_uid/work_id/run_id/run_seq/terminal_seq/epoch/plan_hash、evidence[]、created_at_ms、state。
- **`ExecutionFact`（L700-707）**：key、approval_id、phase{Dispatched/Result/OutcomeUnknown}、at_ms、policy_version；`Result` 带 status/output_digest/result_ref。
- **`FailureAttribution`（L721-731）**：class、run_id、step_id、role、tool、first_bad_event_id、evidence_locator、confidence、source。
- **`LateResultArchived`（D3 L253）**：work_uid、work_id、run_id、run_seq、terminal、archived_at_ms、reason、evidence_ref。
- **`DeadLetter`（D9 L549）**：signature、attempts、first_seen_ms、last_seen_ms、evidence_ref、remediation。
- **`work/recovery` 事件**：名称由 D5 L332 规定；payload 未定义（待补）。TUI banner 内容建议直接取 `RecoveryReport` 的 trigger/auto_actions/proposals/dead_letters。
- **`NeedsManualReconciliation`**：在 Work 状态/`/work status` 展示；`detail`/冲突证据来自 `SourceConflict`。
- **重试状态**：`RetryBudget` 的 used/max/next_earliest_ms、退避剩余时间、重试流量占比（D6 L396-399）**没有 UI 字段/事件定义**——待补；否则用户只看到“卡住”。
- **部分报告**：`partial=true` 表示启动预算 30s 耗尽，未处理 Work 保持非终态，允许显式继续（D9 L550）；客户端必须显示“部分恢复”。

### 5.6 本模块 UI 矛盾/空白

1. **报告 ephemeral 与死信持久可见矛盾**：D5 L332 说 `RecoveryReport` 不持久化；D9 L549-552 的死信需要跨重启可见、可清除。死信列表必须有独立 durable 查询面，而不是只存在于 ephemeral report。
2. **提案双通道**：D5 L333 说提案通过 04 收件箱投递；L885 又要求 TUI 提供“渲染与确认入口”。谁是确认入口、两处如何避免重复确认/重复应用未定义。
3. **G8/G9（L917-918）**：无类型化提案/决策，`NeedsManualReconciliation` 只能 close；UI 目前没有可实现的“恢复提案卡”与“对账出口”。
4. **`work/recovery` payload 未定义**：只有事件名；桌面端无法稳定订阅。
5. **重试预算/退避没有展示面**：用户会看到长时间停顿但不知道在退避/预算耗尽；D6 只给内部预算。
6. **`RestoreWorkspace` 的“用户确认”没有审批模型**：不是 19 的 ApprovalRequest，也没有第二确认/身份绑定；与“系统永不自批准”的关系未说明。
7. **`MarkExecuted` 语义易误解**：终态是 `Interrupted` 不是成功，但命名与常见“标记完成”接近；UI 文案必须显式说明，模块没有给文案。
8. **死信清除与审批中心**：`ClearDeadLetter` 是安全动作还是需要审批？D9 L551 只要求用户 `RecoveryDecision`；是否走 19 的 CAS/审计未说明。

---

## 6. 跨模块 UI 矛盾与空白

| # | 涉及模块 | 矛盾/空白 | 证据 | 对模块 30/31 的影响 |
|---|---|---|---|---|
| X1 | 18 → 16/17/19/20 | 所有不可信文本的渲染净化未核实；`kiana-interactive` 是否统一净化未知 | 18 D8 L258-262、G12 L515、L517、L573 | 所有工具输出/记忆/命令/网页展示的安全前提未成立；必须先做渲染审计 |
| X2 | 16/17/18/20 → 19 | 19 的 `ApprovalClass`/`ApprovalDisplay`/`ApprovalBinding` 只覆盖工具审批；缺 16 用户覆盖、17 记忆 diff、18 egress grant、20 ClearDeadLetter 的类型化 payload | 16 L902/L516；17 L199；18 L190/L383；20 L551；19 L294/L343/L310 | 审批卡宿主必须是“多 payload 变体”而非单一工具卡；否则关键字段丢失 |
| X3 | 17/18/19 | 三种 grant/remember 语义：`StandingGrant`（19 L420）、`Grant`（17 L590）、`UserGrant`（18 L403）；字段、有效期、撤销、展示都不同 | 19 D4 L172；17 D9 L289；18 D4 L190 | UI 不能统一用“记住/授权”；需三种对象与三种确认文案 |
| X4 | 16/17/19/20 | 提醒与计时器至少四套：16 Unverified 7d/24h/72h（L345）；19 approval 10min 50%/80%（D7 L196、D13 L244）；17 validity/TTL（L419）；20 恢复报告/死信（D9） | 16 L900；19 L523；17 D8 L272；20 L333 | 需要一个 attention 统一收件箱/优先级模型；模块 04 尚未重写 |
| X5 | 16/20 | 两套“历史”模型：`AcceptanceDecision.historical`（16 D7 L400）与 `LateResultArchived`（20 D3 L253/L272）；都要求“历史证据/已归档”展示 | 16 L400；20 L253、L272 | 需要共享“历史/归档”徽标与时间线组件，否则同一 Work 出现两种历史语义 |
| X6 | 16/19/20 | `NeedsManualReconciliation` 一词三用：16 `GateOutcome`（L736）、19 重启/Work 状态（D7 L196-199）、20 恢复提案/Work 状态（D5 L325-328）；对象、出口、责任人不同 | 16 L736；19 D7 L196；20 L325-328 | UI 不能只显示一个“需人工”泛化状态；需显示来源模块与可执行出口 |
| X7 | 19/20 | `approved-pending-execution` 自动续跑双所有者：19 D7 L196-199 说重新校验后只自动继续一次；20 D1 L154-157 也规定同一 Run 执行且只执行一次。两者若各自实现，存在双重执行风险 | 19 D7 L196-199；20 D1 L154-157 | 必须指定唯一执行者（建议 RecoveryEngine 消费审批事实并只发 ResumeApprovedExecution），UI 只展示一个“已恢复执行一次”的事实 |
| X8 | 16 → 前端 | 16 D14 L598 要求封堵，但现状 `rpc_mode.rs:333/1501`、`panel_commands.rs:284` 仍有旁路；UI 可能读到直写的 Accepted/Rejected | 16 L598、L604、L957 | 验收 UI 上线前必须完成后端旁路清理与迁移窗口 |
| X9 | 18/19 | “原始不可信文本可显式查看”（18 D8 L260）与“永不显示秘密、无显示秘密按钮”（19 D10 L220）是两套 raw 策略 | 18 D8 L260；19 D10 L220 | 需要区分“不可信原文查看器”与“秘密值不可见”；不能共用一个“查看原文”按钮 |
| X10 | 17/19 | “跨 Work”出现两种语义：17 跨 Work 召回（`cross_work=true`，D9 L289）与 19 跨 Work grant（D4 L172，二次确认） | 17 D9 L289；19 D4 L172 | UI 必须使用不同术语/徽标，避免把“召回”误当“授权” |
| X11 | 16/19/20 | 三处“禁止 UI 写状态”没有统一实现约束：16 D14 L597-598、19 不变量 L35-36、20 L885；客户端若做乐观更新，需明确回滚/对账协议 | 16 L597；19 L35-36；20 L885 | 30/31 必须采用“命令 + 事件 fold”架构，所有本地状态可由 `decisionSeq`/CAS 结果对账 |
| X12 | 16/19/20 | “审核”三义：16 Verifier 验收、19 auto-review 自动审批、20 恢复提案人工确认；都以“确认/approve”出现 | 16 L818-832；19 D8 L204；20 D5 L322-334 | UI 文案必须区分“验收裁决/自动审批/恢复决定”，否则用户会把三种同意混为一谈 |
| X13 | 16/19/20 | `work_context` 注入三处：16 AcceptanceSnapshot（L899）、19 pending 审批摘要（L548）、20 recovery ephemeral（L330-332）；边界与优先级未统一 | 16 L899；19 L548；20 L330-332 | 需要统一的上下文注入预算/顺序；否则恢复摘要、验收快照、审批摘要互相挤占 |
| X14 | 17 | 记忆模块没有事件枚举与 `DeletionReport` 结构；删除/纠正/准入结果只靠命令返回值或文字描述 | 17 L379-600、D8 L272、D12 L347 | 桌面端无法订阅记忆状态变化；需在 30/31 前补事件 schema |
| X15 | 18 | `DeclassifyGrant`、`/status` 降级、`EgressVerdict::Ask` 到审批卡的映射均未定义结构 | 18 D10 L293-296、D4 L192、L383 | egress/declassify 的 UI 无法实现；需补类型与事件 |
| X16 | 20 | `work/recovery` payload、死信查询、重试预算展示均未定义 | 20 L332、L549-552、D6 L396-399 | 桌面端只能显示粗略 banner；需补 schema |
| X17 | 全部 | 16–20 都没有 desktop 条目；只写 `kiana-interactive`/RPC/print。Tauri sidecar JSONL 的映射、事件订阅、重连恢复语义未定义 | 16 L899-902；19 L527；20 L885 | 模块 31 需要新增协议适配层；不能假设 TUI 的渲染模型可直接复用 |

---

## 7. 对模块 30/31 的必守契约摘要

1. **只读模型 + 命令**：所有状态由事件 fold 得到；UI 不写任何状态。审批用 `DecisionCommand`（含 `expected_status`/`expected_decision_seq`/`idempotency_key`），恢复用 `RecoveryDecision`（含 `expected_plan_hash`）。乐观更新必须用 `decisionSeq`/CAS 结果对账（16 L597-598、19 L498-505、20 L799-805/L885）。
2. **统一不可信渲染器**：所有模型/工具/文件/网页/记忆文本进入 TUI/通知/审批摘要前走 `sanitize_untrusted`（ANSI CSI/OSC 8/52/标题、C0/C1、bidi），可信渲染器走独立路径；`strip_ansi` 不是策略（18 D8 L258-262）。上线前完成 G12 渲染审计（18 L515/L517）。
3. **审批卡宿主必须类型化多 payload**：工具审批、记忆提案、egress grant、验收覆盖、死信清除分别有字段模型；不能强行塞进 `ApprovalDisplay.action_lines`（19 L343；16 L902；17 L199；18 L190；20 L551）。
4. **三态与历史徽标**：Passed/Failed/Unverified 分开；`historical`/`LateResultArchived`/`stale_unverified` 用不同徽标与文案；不承诺时间顺序（16 L343-356/L400；20 L272）。
5. **提醒从服务端 deadline 派生**：客户端只显示服务端 `expires_at_ms` 与 reminder 事件，不自行改变“过期/自动批准”语义；50%/80% 与 7d/24h/72h 都由 attention 统一调度（19 D7 L196、16 L345）。
6. **grant 三种对象分开**：`StandingGrant`/memory `Grant`/`UserGrant` 不共用“记住”；HumanOnly/不可逆不提供记住（19 D10 L220）。
7. **秘密永不出现**：卡片/审计/Work context/通知都不含秘密值；只显示 `SecretUse{name,source,destination,purpose}` 与“已隐藏 N 项”；没有“显示秘密”按钮（19 D10 L220、18 D5）。
8. **恢复报告 ephemeral，死信 durable**：报告不写对话历史、不含密钥；提案走 04 收件箱；死信必须可跨重启查询与用户清除（20 L329-333、L549-552）。
9. **协议/序列化**：所有事件、快照、持久化字段走 `kiana-json`；Tauri 侧通过 sidecar stdio JSONL，tauri 依赖不进根 workspace；LocalSet/`CancellationToken` 约束不变（项目 CLAUDE.md、20 D10 L586-587）。
10. **未完成清单（前端不得假装已具备）**：
    - 16 旁路清理未完成（L604/L957）；
    - 17 无事件枚举与 `DeletionReport` 结构；
    - 18 `DeclassifyGrant`/egress Ask/`/status` 降级无结构；
    - 19 `approval.pending/resolved/expired` payload 与 batch 审批未定义；
    - 20 `work/recovery` payload、死信查询、重试预算展示未定义；
    - 所有模块都缺 desktop 协议映射。

---

**文档状态**：基于模块 16–20 原文（2026-11-27 读取）抽取；`unverified`/`待补` 项需在模块 30/31 设计前回填，不得在前端实现中自行假设。
