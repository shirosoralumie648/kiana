# Work 设计模块交互面契约（TUI / 桌面端设计输入）

日期：2026-11-27
来源：`/tmp/kplan/work-design/modules/01-goal-contract.md`、`02-work-ledger.md`、`03-conversation-focus.md`、`04-human-attention.md`、`05-pm-orchestrator.md`，五个文件均逐行读完。

引用约定：

- `01 D2 L186` = 模块 01 的决策 D2，起始行 186。
- `05 PI-3 L57` = 模块 05 的硬不变量 PI-3，行 57。
- 只写模块原文有依据的内容；模块没有定义的字段一律标「未定义」，不补造。
- 任务要求的第 6 项（跨模块 UI 矛盾/空白）统一放在第 6 节，避免在每个模块里重复。

总体判断：五个模块把「内部真相」定义得远细于「前台投影」。明确的 UI 落地条目很少：01 只有接口表和两三条卡片行为，02 只有 owner 进程规则、只读 CLI 与 `<work-context>`，03 有较完整的视图模型与 P2/P3/P4 计划，04 有 `/inbox`、两种 AskUserDialog、交接卡与 A1–A5，05 只有接口约束与「真实 CLI/TUI/RPC 入口」验收门槛。事件/快照 schema 只在 03、04 较完整。因此 UI 设计的第一步不是照抄字段，而是先补一层「客户端投影契约」。

---

## 1 模块 01 目标契约（goal-contract）

定位：契约是不可变、可哈希、版本化的验收基准。用户只面对三类协议对象（澄清、契约批准、权限批准）、契约卡片与 diff，不面对规格向导。PM 是内部读者，不直接面对用户。

### 1.1 用户可见对象

- **`ContractRef`（契约版本指针）**：`contract_id`、`version`、`hash`、`status`（L698）。`ContractStatus` 六值：`Draft / AwaitingClarification / AwaitingApproval / Frozen / Superseded / Withdrawn`（L705）。契约不可变，版本单调，`supersedes` 指向前一版，条款 ID 不复用，删除有 tombstone。UI 只显示当前版和最近一次 diff（L174），历史默认保留最近 64 版（D10 L541）。契约卡片默认折叠（L64）。
- **`AcceptanceCriterion`（验收项）**：`id`、`statement`、`nl_source`、`gate`（Gate|Advisory）、`oracle`、`decidability`、`check`、`evidence`、`expected`、`calibration`、`artifact_selector`、`depends_on`、`fingerprint`（L811）。`OracleKind`：ExactValue、ExecutableAssertion、FormalSpec、Metamorphic、HumanReview、None；`None` 不能作 Gate（L283）。`Decidability`：Decidable、NeedsClarification{request_id}、Assumed{assumption_id}、Blocked{reason}，另有 LegacyUnstructured（L295、L843）。
- **`CriterionOutcome`（判定记录）**：追加写、永不修改；`verdict` 为 Passed / Failed / Unverified；带五元组摘要与 `reused_from`；`UnverifiedReason` 共 13 种（L913、L933）。同一条款的新结果产生新记录，不改旧记录。
- **`Assumption`（假设）**：`confidence`、`review_trigger`、`status` 为 Open / Confirmed / Refuted / Waived（L794）；必须在契约卡片和 PM 视图中可见（L37）。
- **`ClarificationRequest`（澄清卡）**：`request_id`、`trigger` T1–T6、问题、选项、`blocking`、`default_action`（ProceedWithAssumption / Stop / NoDefault）、影响面/不确定性/不可逆性/可回答性（L956）。形态是 1–3 问、2–4 个互斥选项、推荐项在前、自由文本恒可用（D3 L232）。
- **`ContractApproval`（契约批准卡）**：`approved_hash`、`approved_by`、`approved_at_ms`、`scope`（Freeze / Loosen / CapabilityExpansion / Waiver）（L1155）。批准是哈希绑定 + CAS：必须匹配待批准草案；过期/不匹配拒绝（L1208）。
- **`ChangeRequest` / `ChangeDecision`（变更卡）**：`ChangeKind`、`decision`（Amend / Fork / Ask）、`requires_approval`、`affected`、`invalidates`、`recommended_option`（L1008）。UI 卡要展示 diff、受影响条款、需重新验证的证据、推荐项（D6 L364）。
- **`ContractDriftEvent`（漂移提示）**：规则码 + 证据引用 + 等级。假设被反驳后，相关条款标 `Refuted`，受影响 Gate 条款变 `Blocked` 或 `NeedsClarification`，已有 outcome 保留但不再满足当前契约（D9 L493、L513）。
- **`TerminationConditions`（终止条件）**：契约一等字段（L1079）；建议在契约卡片中展示，但模块没有明确 UI 条目。
- 用户可见性总结：低风险任务走快速通道；契约卡默认折叠；只有冻结、放松验收、扩大能力、歧义阻塞时才打扰用户（L64）。

### 1.2 用户可执行操作

- **编辑草案**：批准前用户可直接改草案（L589；D11 L579 小节）。
- **批准契约**：按 scope 批准；哈希 CAS；`AwaitingApproval` 期间阻塞有副作用的 Run（L590）；`CapabilityExpansion` 批准不能替代工具授权（L1207）。
- **回答澄清**：选选项、自由文本、按默认继续、稍后回答、不再问这类（D3 L232 小节、L248）。约束：同一时刻只问 1 个阻塞问题；每个契约版本最多 3 个阻塞问题；每个 Work 最多 8 个；不允许语义指纹重复。
- **处理变更**：在「修订当前 Work / 新建 Work」内联卡上选择 Amend / Fork / Ask；放松验收或扩大能力需批准；PM 不能代替用户决定（D6 L364）。
- **处理漂移**：用户可停止当前 Run，或让其完成并作为历史（L379）；高风险审计发现需要用户 Waiver（D9 L493 小节）。
- **查看**：契约卡片、当前版与最近 diff、changelog；模块明确不提供「统一确认按钮」，三类协议对象各有独立 schema 与 UI（D11 L579）。

前置条件与冲突规则：

- 批准是哈希 CAS，草案变化后旧批准失效。
- 新契约版本只在下一个 Run 边界生效；当前 Run 结果按旧版本判定，不能追溯套新版本（L379）。
- 澄清一次一个阻塞问题；批准期间不得启动有副作用 Run（L590）。
- 变更分类由确定性规则表决定，模型只能提议（D6 L364）。

### 1.3 前台必须遵守的硬规则

- **01 D2 L186**：模型只能提议，不能冻结；两段式编译 + 确定性审计；批准哈希匹配防止 TOCTOU。
- **01 D3 L232**：澄清有预算、有形态：1–3 问、2–4 选项、推荐项在前、自由文本、必须说明理由与默认；同一会话内联，不做规格向导。
- **01 D4 L274**：没有默认通过；`Unverified` 绝不映射为 Passed；13 个原因码必须能显示。
- **01 D5 L325**：证据是五元组；跨版本复用只看绑定是否未变；UI 提示「复用了 v1 的证据，绑定未变」；Worker 不能提供 oracle/expected/verdict。
- **01 D6 L364**：变更分类由规则表决定；UI 用内联卡片展示 diff、受影响验收项、需重验证据；PM 不能决定。
- **01 D7 L409**：Hard 非目标必须编译成能力规则，否则审计为 Critical；Advisory 必须标注「仅提示，不强制」。
- **01 D8 L453**：中止等于 Unverified，不是 Failed；UI 显示「未完成/未验证」+原因，不得使用完成措辞。
- **01 D9 L493**：通知分 Info / ActionNeeded / Blocked；只有后两者打断，Info 批处理。
- **01 D10 L541 + L174**：保留最近 64 版；UI 只展示当前版与最近一次 diff；旧版转只读归档引用。
- **01 D11 L579**：澄清、契约批准、权限批准是三个独立协议对象，独立 schema/UI，不提供统一确认按钮；草案用户可编辑；`AwaitingApproval` 阻塞有副作用 Run；全部内联在同一会话（L590、L591）。
- **01 D12 L617 + L642**：影子模式起步，只对新 Work 生效；UI 必须明确标注模式；旧 Work 可手动升级；指标按模式分组。

### 1.4 模块已写的 TUI/desktop/interactive 落地条目（原文）

- L1216：`| `kiana-interactive` / `rpc-print` | contract → UI | 三类协议对象、契约卡片、diff、changelog | UI 不实现业务规则；同一会话内联；不新增规格向导 |`
- L64：「设计上必须保持低仪式感：低风险任务快速通道，契约卡片默认折叠，只有冻结、放松验收、扩大能力、歧义阻塞时才打扰用户。」
- L174：「用户卡片只显示当前版和最近一次 diff。」
- L1222（创建时序摘录）：「若有阻塞歧义则 `ClarificationRequest`（同一会话）→ 若需批准则 `ContractApproval` → `freeze`（哈希校验）」。
- L1202/L1207/L1208/L1210（接口表）：`ContractChanged`、`ClarificationRequest`、`ContractApproval`、`ApprovalRecord`、`AssumptionRefuted` 的跨模块流向。

### 1.5 需要推送给客户端的事件/快照字段

模块没有定义客户端事件 schema，只给出跨模块事件名与流向：

- 事件：`ContractChanged`（L1202）、`ContractDriftEvent`（L1225）、`AssumptionRefuted`（L1210）、`ClarificationRequest` / `ContractApproval`（L1207）、`ApprovalRecord`（L1208）。
- 快照字段（从对象派生，模块未给统一 envelope）：`work_uid`、`contract_id`、`version`、`hash`、`status`、Gate/Advisory 条款、`decidability`、假设及其状态、终止条件、当前版与最近 diff、待回答澄清、待批准契约、漂移标记。
- 缺失：无 `schema_version`、无事件序号/水位、无 ack/已读、无脱敏规则、无「卡片 TTL/claim」定义。

### 1.6 本模块内的 UI 空白

- 只有接口表级描述，没有卡片线格式、按钮语义、确认二次确认规则。
- 契约 diff 只看当前版与上一版，缺少「为什么改」的审计展示。
- 01 不处理 `UserAcceptedUnverified`，该终端状态在 02，但用户感知在 UI，需要跨模块补。

---

## 2 模块 02 Work 账本（work-ledger）

定位：Work 的身份、生命周期、Run、审批引用与持久化账本；所有界面必须把 header 当唯一权威，把事件当派生流。

### 2.1 用户可见对象

- **`WorkHeader`**：`work_uid`、身份、`owner_epoch`、`revision`、`run_seq`、`active_run_id`、`state`、`objective`、`acceptance`、`forked_from`、`imported_from`、`parent_work_uid`、`created_by`、`retention`、`finalizers`、`runs`（L495）。`work_uid` 是规范身份与创建幂等键。
- **Work 生命周期 10 态**：`Open / Running / AwaitingApproval / Submitted / Accepted / UserAcceptedUnverified / NeedsManualReconciliation / Rejected / Closed / Archived`（L264）；完整转移表与授权写者见 L266–283。关键授权：`Accepted/Rejected` 只能由 acceptance gate 写；`UserAcceptedUnverified` 只能由用户写（L279）；人工对账由用户处理。
- **RunRecord**：`kind` 为 TopLevel / Worker / SubPm，含 `parent_run_id`、`depth`、`parent_close_policy`（Cancel / Abandon / Await）、`state`（Pending / Running / AwaitingApproval / Terminal）、`approval`、`result`、`terminal_seq`、`session_file`（L526）。一个 Work 只允许一个顶层非终态 Run；child run/attempt 可并行（D3 L194）。
- **`ApprovalRef`**：绑定 `(run_id, attempt, owner_epoch, request_digest)`；Run 进入终态即过期（L546、L202）。
- **`WorkReference`**：ReadOnly 或 Detached（D7 L345）；`<work-context>` 中 `reference=read_only|detached|owned`（L682）。
- **`CreateOutcome`**：Created / Existing / InProgress{request_id} / Conflict{existing, mismatched} / WorkUidTaken（L592）。
- **`LedgerError`**：typed 错误（L633），UI 需要能显示拒绝码而不是泛化「失败」。
- **特殊可见状态**：`NeedsManualReconciliation` 必须在 UI 可见，并提供导出/修复入口，不能静默卡住（L185）；零 Run Work 在列表显示「未开始」（L285）；约 30 天无活动视为 stale（L285）；Archived 与 tombstone 在 UI/CLI 必须区分（L443）。

### 2.2 用户可执行操作

- **创建 Work**：必须带预注册 `request_id`，幂等；用户显式创建可来自 CLI/TUI/desktop/RPC，记 `created_via=user`（L123、L456）；冲突返回 `Conflict{existing, mismatched}`，UI 需展示不匹配字段。
- **开始/结束 Run**：CAS；`ActiveRunExists`、`LateResultArchived` 是正常 typed 结果。
- **提交验收**：只能由 PM/gate 路径进入 `Submitted`；用户不能直接把 Work 写 Accepted。
- **用户强制接受**：`UserAcceptUnverified` 仅用户可写，必须记录风险确认与 actor（L279、L300）。
- **人工对账**：`ResolveReconciliation` 仅用户；提供证据导出/修复（L185）。
- **Fork**：以 `through_run_id`（含）或 `before_run_id`（不含）为边界，边界必须终态；生成新 `work_uid`；批准清空（L349–357）。继续已终结 Work 用 `fork_copy`（L286）。
- **Archive / Close**：归档与 tombstone 区分；finalizer 卡住不能自动跳过；显式 `ForceClose` 必须审计（D9 L420）。
- **只读 CLI**：`kiana work list/show/check/audit --json`，退出码 0–6，不抢 owner lease；发现另一个活进程持锁时 exit 3（L676、L319）。
- **ClaimOwner**：epoch 认领；客户端不得自行创建第二个可写 owner。

前置条件与冲突规则：

- 单写者：desktop / CLI / TUI / RPC 必须走同一个 owner 进程；不做多副本可写（L319、L320）。
- 创建幂等；重复请求返回 Existing/InProgress，不重复建 Work。
- 一个 Work 只有一个顶层非终态 Run；并行必须用 child run/attempt。
- 旧 revision 的迟到结果不得作为当前证据；验收显式拒绝 `LateResultArchived`。

### 2.3 前台必须遵守的硬规则

- **02 D2 L148**：header 是唯一权威；事件 `WorkEventSink` 不是权威，可丢可重发；UI 必须读 header/快照，不能靠事件重建状态。
- **02 D2 L185**：`NeedsManualReconciliation` 必须在 UI 可见，带导出/修复；不能静默卡住。
- **02 D4 L227 + L250**：迟到结果归档，`archived_reason=late`；UI 折叠在「历史」区，验收路径显式拒绝。
- **02 D5 L260**：零 Run Work 合法，列表显示「未开始」，约 30 天无活动标 stale；Accepted/Rejected 是 Work 级终态；继续用 `fork_copy`；`UserAcceptedUnverified` 不是绿色通过，必须显示风险确认人（L300）。
- **02 D6 L311 + L319**：单写 owner/epoch；desktop/CLI/TUI/RPC 共用同一个 owner 进程；只读 CLI 不抢 lease，冲突 exit 3；不做多副本可写（L320）。
- **02 D7 L345**：ReadOnly 引用只读；Detached 不注入；只有 `reference=owned` 才能把约束当可执行上下文（L689–691）。
- **02 D9 L420**：Archived 与 tombstone 在 UI/CLI 区分；finalizer 卡住不自动跳过；`ForceClose` 显式审计。
- **02 D3 L194**：顶层 Run 唯一，child run/attempt 才可并行；UI 不应把一个 Work 画成多个并列顶层 Run。

### 2.4 模块已写的 TUI/desktop/interactive 落地条目（原文）

- L319：「**desktop / CLI / TUI / RPC 必须走同一个 owner 进程**（daemon 或带 flock 的单一入口）。只读 CLI（`kiana work list/show`）不抢 owner lease，直接读快照；发现另一个活进程持锁时 exit 3（对齐 WP24）。」
- L676（接口表）：`| `kiana-work` CLI（WP24） | 只读 `list/show/check/audit`、`--json` | 退出码 0–6 | 抢 owner lease；创建目录 |`
- L456：「**用户显式创建**（CLI/TUI/desktop/RPC）：基线允许，记 `created_via=user`」。
- L682–L691（`<work-context>` 属性扩展，上下文投影，不是客户端视图，但 UI 的 Work 头字段应与之对齐）：

```text
<work-context
  workId="..." workUid="..." status="..." profile="..."
  source="user_data"
  owner="conv_xxx"            <!-- 新增：owner conversation -->
  revision="42"               <!-- 新增：header revision -->
  reference="read_only|detached|owned"  <!-- 新增 -->
  acceptanceStatus="...">
```

### 2.5 需要推送给客户端的事件/快照字段

- **JournalRecord**：`work_uid`、`revision`、`prev_revision`、`op`、`actor`、`owner_epoch`、`at_ms`、`payload_hash`（L152、L620）。它是审计/对账记录，不是 UI 重放源。
- **事件语义**：`WorkEventSink` 非权威、best-effort（L170）；UI 必须容忍丢事件与重复事件，并在重连时重新拉 header 快照。
- **快照最小字段**：`work_uid`、`state`、`acceptanceStatus`、`revision`、`owner_epoch`、`active_run_id`、runs（含 kind/state/terminal_seq）、`reference`、`parent_work_uid`、`forked_from`、`retention`、finalizer 状态、`needs_reconciliation`、archived/tombstone 标记、owner lock 状态（exit 3 语义）。
- **缺失**：没有面向客户端的 delta/事件 schema；03 的前台 delta 只覆盖会话视图，不覆盖账本变更；没有 archive 查看器字段。

### 2.6 本模块内的 UI 空白

- 没有 desktop 端任何面板/交互定义，只有「必须走同一个 owner 进程」。
- `CreateOutcome` 的 Conflict/WorkUidTaken、`ActiveRunExists`、`LateResultArchived` 只有错误码，没有卡片/对话框。
- finalizer 进度、ForceClose、archive manifest 没有 UI 规格。

---

## 3 模块 03 会话与焦点（conversation-focus）

定位：一个会话一个焦点；账本是权威，焦点标记是可重建索引；后台结果进收件箱但不抢焦点；返回视图零模型调用。

### 3.1 用户可见对象

- **`FocusMarkerV2`**：`work_uid`（权威）、`work_id`（兼容）、`owner_conversation_id`、`origin{device_id, client_session_id}`、`seq`、`at_ms`、`policy_version`（L258）。
- **`FocusResolution`**：None / Applied(marker) / Required{candidates} / RepairRequired{reason, observed}（L275）。`RepairReason`：MarkerPrunedFromProjection、OwnerMismatch、WorkMissing、LedgerUnavailable、LegacyAmbiguous、ForkDangling（L283）。
- **`FocusCandidate`**：`work_uid`、`work_id`、`title`、`state`、`waiting_on_user`、`open_obligations`、`unseen_receipts`、`last_activity_ms`、`evidence_staleness`（Current / Stale / Unknown）（L303）。
- **`ReturnView`**：`work`、`objective`、`acceptance`、`last_decision`、`unseen_receipts`、`stale_facts`、`generated_at_ms`（L315）。完全派生，零模型调用、零 token（D5 L170）。
- **`InboxItem`**：`id`、`work_uid`、`kind`（Receipt / Failure / NeedsUser / Approval）、`created_at_ms`、`read_at_ms`、`dedup_key`（`(task_id, terminal_seq)` 或 `(run_id, receipt_seq)`）、`receipt`（L325）。
- **`ReceiptRef`**：`run_id`、`conclusion`、`evidence[]`、`applies_to`（VersionSet）、`unknowns[]`（L335）。
- **`EvidenceHandle`**：`source_id`、`observed_version`、`selector`、`status`（Available / Moved / Stale / Missing）；状态在使用时检查，不是缓存事实（L343、L207）。
- **`WorkTimelineView`**：`work_uid`、`head_entry_id`、`included_entry_ids`、`folded_segments`、`work_view_digest`（仅用于 UI 失效）、`rebuilt_at_ms`（L350）。
- **`ForegroundSnapshot` / `ForegroundDelta` / `ForegroundEvent`**：见 3.5；`Lane` 为 UserInput=0 / Foreground=1 / Background=2（L380）。

### 3.2 用户可执行操作

- **`/work use <id>`、`/work clear`、`/work legacy on|off`**：显式焦点写入口；`/work list` 给候选编号与点击（D6 L188 小节）。
- **候选点击**：只写焦点，不发送消息、不触发模型请求（D2 L122）。
- **`fork --switch`**：fork 后显式切换；默认 fork/import 保持源焦点，新 Work 只进候选（D9 L238）。
- **修复卡**：选择 Work、重建焦点、查看 ledger 错误、显式开启 legacy（D9 L238）。
- **收件箱**：读/ack；ack 在持久化之后（D4 L158）。
- **证据下钻**：侧栏只读展开，不回注日志；证据不可用时显示「无法核实」，依赖结论标未验证（D7 L200）。
- **按会话显式降级**：`allow_degraded` 仅会话级、显式开启（D9 L238）。

前置条件与冲突规则：

- 焦点只能由用户动作写；`UserActor` 只能由命令/UI handler 构造（D6 L188）。
- 后台/迟到结果写到产出它的 `workUid`，不得抢焦点（D4 L158）。
- 焦点未解决时，普通聊天不阻塞，但发送要 fail-closed（D9 L238）。
- 多端焦点单写者，写带 `origin + seq`；快照后增量，水位缺口要重新快照（D8 L219）。

### 3.3 前台必须遵守的硬规则

- **03 D1 L110**：单一追加式规范时间线；每 Work 视图可重建；折叠只是显示，不等于删除。
- **03 D2 L122**：每会话单值焦点；只有用户显式动作能切换；切换本身不产生模型请求，只改变下一次编译作用域；状态栏必须说明焦点不影响后台执行；A 有 pending approval 时切换仍允许，但显示「A 有 1 个待审批」，不阻塞。
- **03 D3 L134**：`workUid` 权威，`workId` 只兼容；账本权威，标记可重建；带 `origin/seq`。
- **03 D4 L158**：后台与迟到结果写入产出 `workUid`，绝不抢焦点；只有 `workUid == 当前焦点` 且（用户提到或受限收件箱摘要）才进入请求；其他 Work 回执不进入；NeedsUser/Failure 可升级到状态行但不切焦点；幂等键 `(task_id, terminal_seq)`；落盘后 ack。
- **03 D5 L170**：ReturnView 完全派生、零模型调用、零 token；排序 `(waiting_on_user DESC, open_obligations DESC, last_activity_ms DESC, work_id ASC)`；不自动注入请求。
- **03 D6 L188**：`UserActor` 只能由命令/UI handler 构造；V1 不做模型识别 Work；V1.2 只做「模型提议 + 用户确认 + 确定性校验」。
- **03 D7 L200**：回执四元组；证据句柄使用时检查状态；下钻只读；不可用显示「无法核实」，依赖结论 unverified；原始日志不进入请求。
- **03 D8 L219**：账本/收件箱/回执多端共享；焦点单写者带 origin+seq；先快照后增量，watermark 缺口重新快照；read-your-writes；view_pin 本地；离线只读并标 stale；无离线写、无 CRDT。
- **03 D9 L238**：RepairRequired → typed error + 修复卡；`allow_degraded` 仅会话级显式；fork/import 默认保持源焦点；新 Work 进候选；不自动选最近 Work；修复卡不阻塞普通聊天，但发送 fail-closed。

### 3.4 模块已写的 TUI/desktop/interactive 落地条目（原文）

- L408：`| interactive / TUI | 视图模型、候选、修复卡、收件箱 | 用户动作（选择、展开、下钻、切换） | UI 不自行推断作用域；不把折叠当删除 |`
- L409：`| RPC / app-server | snapshot + delta、焦点写拒绝、read-your-writes | 连接生命周期、重连水位 | 无 snapshot 不增量；无水位不猜 |`
- L432：「**P2（`kiana-interactive`）**：焦点栏、`/work` 候选列表、收件箱徽标、返回视图、修复卡；custom renderer 注册；折叠只影响渲染。」
- L433：「**P3（`kiana-rpc-print` + 宿主入口）**：快照/增量协议、单写者租约、写拒绝；真实 TUI/RPC 冒烟。」
- L434：「**P4（证据查看）**：`EvidenceHandle` 状态检查 + 侧栏只读查看器；验收绑定版本。」
- L460：「每个场景至少一条经真实 TUI/RPC 入口的冒烟（`/work use`、候选点击、收件箱徽标、修复卡），不能只用单元测试或历史回归总数替代。」

### 3.5 需要推送给客户端的事件/快照字段

- **`ForegroundSnapshot`**：`session_id`、`watermark_seq`、`focus`、`candidates`、`inbox_counts`、`work_views`（L360）。
- **`ForegroundDelta`**：`from_seq`、`to_seq`、`events`（L369）。
- **`ForegroundEvent`**：FocusChanged / EntryAppended / InboxAdded / InboxRead / ReceiptStatusChanged（L371）。
- **custom entry**：`kiana.foreground.inbox_read`（阅读状态）、`kiana.foreground.attribution_fix`（显式重新归属）；回执复用 `kiana.background-task`，`details` 增加 `workUid`、`receiptId`（L396）。
- **归属规则**：按 L389–394 的确定性规则归属，不靠模型猜。
- **缺失**：snapshot 没有 schema 版本；`InboxItem` 只有 4 种 kind，未覆盖 04 的 8 种 attention kind；没有 ACK 协议细节（只有落盘后 ack 语义）。

### 3.6 本模块内的 UI 空白

- 桌面端没有落地条目；P3 只写 `kiana-rpc-print` + 宿主入口。
- 修复卡只有动作枚举，没有卡片线格式与错误文案。
- 收件箱与 04 的 attention 收件箱是否同一列表未定义（见 G1）。

---

## 4 模块 04 人类注意力（human-attention）

定位：把审批弹窗、计划确认、后台通知、TUI 里的「问人/等人/换人」收敛成一层可持久化、可重放、可评测的注意力策略；UI 是展示与输入层，通知渠道实现属于平台/UI。

### 4.1 用户可见对象

- **`AttentionRequest`**：`request_id`、`protocol`、`policy_version`、`work_uid`、`work_id`、`run_id`、`subagent_run_id`、`tool_call_id`、`approval_id`（只引用）、`subject_key`、`kind`、`class`、`phase`、`blocking`、`safety_bypass`、`prompt`、`reason`、`slots`、`options`（2..=5）、`default_option`、`evidence_refs`、`on_silence`、`created_at_ms`、`remind_at_ms`、`deadline_at_ms`（非阻塞才可为 None）、`invalidates`、`budget_units`（L247）。
- **枚举**：`AttentionKind`：Clarification / PlanApproval / AcceptanceReview / PermissionRef / TakeoverRequest / FailureEscalation / Proactive / ProgressDigest（L234）。`AskClass`：GoalConflict / IrreversibleAction / MissingAcceptance / BudgetExceeded / SafetyBoundary / Ambiguity / LowRiskConfirm（L238）。`Phase`：Clarify / Plan / Execute / Verify（L242）。`OnSilence`：ProceedWithPlan / ProceedWithAssumptions / Pause / Deny / Escalate（L243）。`SilenceOutcome`：Declined / TimedOut / NoResponder / Expired（L244）。`DeliveryLevel`：Passive / Inbox / Active / Immediate（L245）。`AttentionStatus`：Open / Claimed{device_id, epoch} / Snoozed / Answered / Superseded / Expired（L295）。
- **`AttentionResponse`**：`request_id`、`claim_epoch`、`outcome`（Accepted / Declined / Cancelled）、`answer`（Choice / Text / EditArgs）、`answered_by`、`device_id`、`at_ms`（L285）。
- **`AttentionClaim`**：`request_id`、`device_id`、lease/epoch（L291）；TTL 60s、心跳 20s；只有当前 epoch 的第一个有效回答被接受。
- **`ReadReceipt`**：`request_id`、`device_id`、`read_at_ms`（L293）。
- **`HandoffPacket`**：`work_uid`、`source_version`、`severity`、`summary`、`done[]`、`not_done[]`、`risks[]`、`next_actions[]`、`unknowns[]`、`assumptions[]`、`evidence[]`、`do_nothing`、`receiver_synthesis`（L332）。
- **`EvidenceRef`**：`kind`、`locator`、`applicable_version`、`digest`、`trust`（L279）。
- 生命周期要点：回答/取消/过期/被取代都进追加事实；过期保留用于去重；snooze 只延后提醒，不改 deadline；claim 过期可被新 epoch 接管。

### 4.2 用户可执行操作

- **回答 ask**：选项、自由文本、编辑参数；自由文本可以关闭任何 ask；回答必须带 claim epoch（L285、D4 L143）。
- **取消 ≠ 拒绝**：cancel 与 decline 是两个 outcome；模块要求 UI 区分（D4 L143 小节）。
- **认领**：60s TTL、20s 心跳；claim 成功才可回答；stale claim 返回 `StaleClaim` 并重放状态（D10 L191）。
- **Snooze**：只延后提醒租约，deadline 不变（D10 L191）。
- **接管/交还/停止**：接管粒度 Work / Run / tool-call；交还继续/改向/关闭，必须给一行理由并回显系统确认；stop/pause/cancel/deny/expire 五态区分；stop 立即、不自动恢复、作为证据不可协商（D11 L199）。
- **`/inbox` 面板**：读、ack、展开、下钻；折叠用「已折叠 N 条」汇总（D7 L167、L388）。
- **计划审批**：approve / revise（自由文本）/ cancel；卡片必须列出已澄清项、剩余未知、采用的默认、验收标准、预算（D13 L215）。
- 前置条件：1–3 问、2–5 互斥选项、自由文本/Other 恒可用、必须带 reason/slots/default/deadline；服务端拒绝控制字符/零宽/bidi（D4 L143）。

### 4.3 前台必须遵守的硬规则

- **04 D1 L119**：注意力是追加事实 + 纯折叠，绝不自己写审批决定；消费 `ApprovalOutcome`，不可用（Unavailable）fail-closed。
- **04 D2 L127**：ACT/ASK/DEFER 由运行时强制；固定强制 ASK 类别：目标冲突、不可逆动作、验收标准缺失、预算/期限超限、安全边界；模型不能自行升级；每个 ASK 必须带 slots 与检索过的证据，否则 DEFER。
- **04 D3 L135**：只有 plan/verify 阶段与不可逆/安全动作默认可阻塞；执行阶段默认非阻塞；同一 subject 最多 3 个未决非阻塞 ask；回答推翻分支时取消该分支 `CancellationToken` 并把已完成步骤写进交接。
- **04 D4 L143**：1–3 问、2–5 选项、自由文本恒可用；必须带 reason/slots/default/deadline；拒绝控制字符/零宽/bidi。
- **04 D5 L151**：静默四态；逐请求 `on_silence`；不可逆/安全只允许 pause|deny|escalate；`expired` 不直接把 Work 变 Failed；超时以 `system:attention` 唤醒 PM；验收静默保持 Submitted/Unverified；继续必须标注「按 X 版计划/假设继续」。
- **04 D6 L159**：交接包固定 schema、确定性生成、默认不由 LLM 叙事；一分钟视图五段：状态/严重度、摘要、待办、风险、下一步；unknowns/do_nothing/done-evidence 必填；接收者要复述。
- **04 D7 L167**：收件箱是事件投影，不是通知表；合并键 `(work_uid, kind, subject_key)`；优先级、deadline、invalidates、折叠、last_event_seq；排序：安全/不可逆 > 阻塞 plan/acceptance > 阻塞澄清 > 非阻塞限时 > 用户跟进 > 主动 > 进度；snooze 只延后提醒；过期保留去重；硬上限（Proactive 20、mention 30 天/50），阻塞类不被挤压；启动时从持久事件重建折叠；不跨 Work 合并；上限产生「已折叠 N 条」。
- **04 D8 L175**：四档投递由确定性表决定（类别、静默时段、acked、deadline）；安全/不可逆默认 Immediate；`safety_bypass` 只能由 Work 创建者/配置声明，默认关闭并审计；静默时段默认 22:00–08:00 本地，非安全降一档，deadline 落在静默内按提醒点投递，deadline 早于静默结束保持 Active，静默开始时未 ack 的 Active 升一档；「需要权限」不是打断标准；阻塞至少 Active。
- **04 D9 L183**：注意力预算单位：Immediate=4、Active=1、Inbox/Passive=0；用户默认 24/天，每 Work 8/天；每个阻塞请求预留 1 单位；耗尽时非安全降级，安全穿透；无安全步骤则停在最后安全点并派生 waiting_human；冲突顺序固定：安全/不可逆 > approval broker TTL 到期 > 用户 deadline > 阻塞 plan/acceptance > 其他阻塞澄清 > 非阻塞 > 主动；deadline <1h 的阻塞豁免预算；v1 不自动调阈值。
- **04 D10 L191**：lease + epoch；只有当前 epoch 的第一个有效回答被接受；stale 返回 `StaleClaim` 并重放状态；同一调用不同回答返回冲突且不覆盖；每设备 read 合并；snooze 只延后提醒；客户端不得持有权威 pending set。
- **04 D11 L199**：接管三级粒度；必须生成并展示交接、重建 SA（目标、已完成/未完成、在飞动作、风险、下一步）；冻结范围内新动作；默认收缩为只读或显式授权直到交还；五态区分；stop 立即、不自动恢复、是证据不可协商；stop 回执必须在同一交互或下一次打开时给出。
- **04 D12 L207**：任何回答/编辑先落成 `AttentionAnswer` 事实，再落 typed fact，带 provenance=user/scope/created_at/supersedes/applies_to_version；参数编辑重算 `args_digest/resource_scope/policy_version/profile_hash`，可能需要重新批准；目标/约束/验收编辑提交到 goal-contract；冲突的在飞 Worker 输出标 stale 并取消分支；验收回答只是授权，不是验收证据。
- **04 D13 L215**：计划审批独立 kind，绑定 `plan_revision + steps_digest`；选项 approve/revise/cancel；卡片列出已澄清项、剩余未知、采用的默认、验收标准、预算；静默默认 keep_planning fail-closed；任何计划变化递增 revision 并使旧批准失效；批准后只允许该 revision 执行；偏离需要新批准/attention。

### 4.4 模块已写的 TUI/desktop/interactive 落地条目（原文）

- L364：`| UI / RPC（`kiana-interactive`、`kiana-rpc-print`、app-server） | 展示与输入 | 新增 `/inbox` 面板、阻塞/非阻塞两种 AskUserDialog、交接卡片；TUI 的 `notify(title, body)` 只作为投递通道；自由文本回答必须能关闭任何 ask [R57] |`
- L388：「**A1 收件箱投影**：`attention/inbox.rs`；`kiana-interactive/src/interactive_mode/commands/panels.rs` 新增 `/inbox`；`kiana-rpc-print` 事件渲染；`attention/waiting.rs` 派生等待视图。」
- L389：「**A2 询问形态**：`attention/ask.rs`；`AskUserQuestion` 接线（阻塞/非阻塞两态）；`modal.rs` 增加非阻塞提交与 cancel 语义；`attention/gate.rs` 在候选入队前强制三态。」
- L391：「**A4 交接与接管**：`attention/handoff.rs`、`attention/takeover.rs`；`work_context.rs` 注入等待/假设；TUI 交接卡片；stop 回执。」
- L392：「**A5 多端与预算**：`attention/claim.rs`、`attention/budget.rs`；`kiana-config` 的 `attention` schema；A/B 配置开关。」
- L383（命名冲突）：「`kiana-durable` 的 `kiana.inbox` 是用户输入提交队列（steer/followUp/write）……不能把 attention 收件箱塞进同名结构……UI 叫「收件箱」但内部不复用 `kiana.inbox`。」
- L21（边界）：「通知渠道（桌面通知、Webhook、IM、声音）的具体实现 → 平台/UI 层。」

### 4.5 需要推送给客户端的事件/快照字段

- **`AgentSessionEvent`**：`AttentionRequested`、`AttentionAnswered`、`AttentionClaimed`、`AttentionTakeoverChanged`；脱敏、无 secret 明文；取消用 `CancellationToken` 沿调用链传递（L363）。
- **custom type**：`kiana.attention.request`、`.response`、`.claim`、`.timeout`、`.takeover`（L228–232）。
- **请求字段**：4.1 的 `AttentionRequest` 全部字段，尤其 `kind/class/phase/blocking/safety_bypass/prompt/reason/slots/options/default_option/evidence_refs/on_silence/remind_at_ms/deadline_at_ms/invalidates/budget_units`。
- **状态字段**：`AttentionStatus`、claim 的 device/epoch、read 的 device/at_ms、delivery level、静默结果、折叠计数、last_event_seq。
- **缺失**：没有统一的客户端 snapshot/delta（04 只给事件与类型）；`AttentionRequest` 与 03 `InboxItem` 的字段映射未定义。

### 4.6 本模块内的 UI 空白

- 桌面通知/声音/IM 只写「平台/UI 层」，没有 Tauri/桌面端落地条目。
- 两种 AskUserDialog 只有形态名，没有线格式、按钮顺序、超时文案。
- 交接卡有 schema，没有卡片布局与折叠规则。

---

## 5 模块 05 PM 编排器（pm-orchestrator）

定位：PM 是内部决策器，不是更强的执行 Agent；用户始终感觉在和同一个助手说话（U1 L70）。因此本模块几乎没有直接面向用户的新对象，主要是「内部对象如何投影成前台可读的报告/升级卡」，以及前台不得越权的约束。

### 5.1 用户可见对象（经前台投影）

- **`TeamDecision`**：`sizing`（None / One / Parallel(u8) / SubPm）、`deliverables`、`disjoint_write_sets_claimed`、`dependency_free_claimed`、`critical_path`、`expected_wall_clock_saving`、`expected_cost_multiplier`、`isolation_required`、`rationale`（L466）。runtime 会复核实际写域/DAG，不信任这些布尔值（D3 L174）。
- **`PmDecision` / `PmRoundRecord`**：`schema_version`、`action`、`rationale`（≤300 字，不作为事实）、`referenced_fact_ids`、`team`；轮次记录含 `work_uid`、`round`、`policy_version`、`packet_hash`、`packet_tokens`、`budget_before/after`、`model_id`、`outcome`、`created_at_ms`（L478、L486）。
- **`PmAction`**：NoDispatch / DispatchOne / DispatchParallel / SpawnSubPm / Cancel / RequestRevalidation / SubmitForAcceptance / Replan / StopWithGaps / EscalateToUser（L437）。
- **`Receipt`**：`status`（Completed / Failed / Cancelled / TimedOut / PollingTimedOut / RejectedCapacity / Interrupted）、`stop_reason`、`conclusion`（≤200 token）、`evidence[]`、`applicable_revision`、`unknowns[]`、`implicit_decisions[]`、`coverage[]`、`usage`、`frozen_at_ms`（L372）。`CriterionCoverage`：Holds / DoesNotHold / Unverified（L396）。`ReceiptDigest` 是进 packet 的摘要（L360）。
- **`FactView`**：`validity`（Current / Historical / Unknown）、`valid_from/valid_to`、`deps[]`、`evidence[]`、`source`（Runtime / WorkerReceipt / Verifier / User）（L336）。
- **`BudgetLedger`**：`work_total`、`pm_used`、`slices`、`verifier_reserve`（L500）；`remaining_for_dispatch` 不包含 verifier 预留（L511）。
- **`PlanView` / `SituationPacket`**：计划图 revision/前沿/阻塞；packet 是 PM 输入，不是用户对象；PM 只能看 packet，不能读全量历史/Transcript（PI-3 L57）。
- 用户实际看到的不是这些结构，而是：升级问题、进度、缺口报告（L570）；以及「为什么招人/为什么停」的可回放审计（L17）。

### 5.2 用户可执行操作

本模块不定义任何 TUI 按钮或命令，只给出用户权力边界：

- **暂停/取消/改目标永远高于 PM**（PI-8 L62；接口表 L570）。
- **用户强制接受**：保留独立路径并标记 `UserAcceptedUnverified`（L613）；不能与 Gate 的 Accepted 混用。
- **升级选项由 PM 提供、用户决定**；PM 只给选项与证据，不冒充用户（L570）。
- **预算/权限/验收标准/策略/工具面属于 runtime/用户所有权**，PM 不能改（PI-8 L62）。
- 并发/冲突：有未处理回执时禁止新派工（D2 L156 小节）；同一请求非法决策允许同预算修正一次，再非法 → Replan，replan 用尽 → Escalate（D7 L238）；每轮最多 2 次 `evidence.read`（D2 L156）。

### 5.3 前台必须遵守的硬规则

- **05 PI-1 L55**：PM 不能执行工具、写文件、改代码、运行测试。
- **05 PI-2 L56**：PM 不能写 `Accepted`，不能调用裸状态转换；验收只由 acceptance-gate 产生。
- **05 PI-3 L57**：PM 输入只能是 `SituationPacket`；不能读会话历史、Work 全量 JSONL 或 Worker transcript。
- **05 PI-4 L58**：派工必须有冻结验收、写域、预算、依赖、输出格式；「基于你的发现去改」不是合法 brief。
- **05 PI-5 L59**：进入 packet 的事实必须有来源、版本、依赖键；过期事实不得以 Current 出现。
- **05 PI-6 L60**：Sub-PM 最多一层；不能扩权、自批、继续 spawn。
- **05 PI-7 L61**：所有决策必须是 typed JSON；自由文本只能出现在 `rationale`，不能产生副作用。
- **05 PI-8 L62**：PM 不能改验收标准、预算、权限、策略或自己的工具面；用户暂停/取消/改目标永远优先。
- **05 D1 L148**：packet 固定布局 S0–S6，起始 8–16K token；验收标准、最新失败证据、当前版本、预算、决策问题不可裁；摘要只能作索引，不能作事实。
- **05 D2 L156**：封闭动作集 + 确定性优先级阶梯；每轮最多 2 次 evidence.read；每个 batch 后必须重估。
- **05 D3 L174**：编码/终端类默认单 Worker 串行；并行/Sub-PM 仅在结构条件满足时允许；PM 必须写 TeamDecision；runtime 从实际写域/DAG/预算复核。
- **05 D4 L192**：PM 填 6 项（目标/done_when、边界、接口依赖、冻结验收、预算、输出格式），runtime 注入 8 项并校验；缺项/写域冲突/上下文缺失 → 拒绝派工，零副作用。
- **05 D5 L209**：Receipt 是 status × stop_reason 两维；`completed + token_capped` 是部分覆盖；行动声明无 evidence → UNVERIFIED；Unverified 只能补证、重派或升级，不能映射通过。
- **05 D6 L223**：失败触发分解，默认不预分解；叶子必须可执行、验收可机械判定、写域独立、预算足够；深度 ≤1 层 Sub-PM（总 2 层），并行分支 ≤4。
- **05 D7 L238**：计划与决策由 runtime 校验；首次非法结构化错误 + 同预算修正一次；PlanDelta 只由 plan-task-graph 应用；rationale 中未登记为 fact 的断言不进入事实层。
- **05 D8 L246**：事实三态 + 版本门控；旧回执不能作为新 revision 的当前证据；绑定不上当前 revision 的验收一律 Unverified；PM 不能写事实；PM/Verifier 硬分离。
- **05 D9 L254**：降级阶梯固定（缩团队 → 单 Worker 串行 → Replan → StopWithGaps → Escalate）；重启可 adopt 则 adopt，否则标 interrupted 并取消；不重放副作用；每次降级写事件并向用户可见地报告（L264）。
- **05 D10 L270**：Sub-PM 继承冻结目标/约束/验收，拿有上限预算切片，`depth=1`，不能扩权/自批/再 spawn；只返回计划级回执。
- **05 D11 L278**：PM 不得原样转述 Worker 结论、不得编造/预测、不得在无新证据时要求改判；挑战成对记录；Verifier 对作者身份与 PM 偏好盲化。
- **05 D12 L286**：并行与 Sub-PM 默认关闭，只有过预注册评测门槛才开；任何「架构正确但无收益」的模块不保留。

### 5.4 模块已写的 TUI/desktop/interactive 落地条目（原文）

- L570（接口表）：`| 前台 assistant / TUI / RPC | 升级问题、进度、缺口报告 | 冒充用户、替用户做不可逆决定 | 用户暂停/取消/改目标永远优先；PM 只给选项与证据 |`
- L603：「`finish_work_verification(work_id, accepted)` 是裸状态转换，且经 `kiana-rpc-print/src/rpc_mode.rs:333` 暴露；`panel_commands.rs:284` 也直接调用。PM 若拿到该入口就能绕过证据门。必须把它降为 Verifier/管理员能力，PM 角色不可调用。」
- L613：「`kiana-rpc-print`：把 `finishWorkVerification` 从普通 RPC 收紧为 Verifier 能力；PM 会话不注册该能力。用户强制接受保留独立路径并标记 `UserAcceptedUnverified`。」
- L622（P1 退出条件）：「真实 CLI/TUI/RPC 入口的 A→B→A 通过；旧证据不能验收新版本；重启不重放副作用」。
- L609–L615（落地 crate）：建议新增纯 crate `kiana-pm`；`kiana-session` 新增 `agent_session/pm/`；`kiana-rpc-print` 收紧验收能力；`kiana-evals` 新增三臂 harness；`ARCHITECTURE.md` 附录 A 增加依赖边。

### 5.5 需要推送给客户端的事件/快照字段

模块没有定义客户端事件 schema，只给出必须可观察的内部记录与原则：

- **`PmRoundRecord`**：round、policy_version、packet_hash、packet_tokens、action、rationale、referenced_fact_ids、team_decision、budget_before/after、model_id、outcome（L486）。
- **事件语义**：`ReentryReconciliation`（重入对账，D8 L246 小节）；每次降级写事件并向用户可见地报告（D9 L264）；`StopWithGaps` 的 gaps、`EscalateToUser` 的 reason、`TeamDecision`、ReceiptDigest、BudgetSnapshot 都应能被前台读取，但字段结构未定义（`Gap`、`EscalationReason` 在代码草图中未展开）。
- **Work 级状态**：仍以 02 的 header 为准；05 不能直接改 Work 状态（接口表 L569）。
- **缺失**：没有事件名、没有 snapshot/delta、没有审计查看器字段、没有「内部 packet 是否可见」的脱敏规则。

### 5.6 本模块内的 UI 空白

- 没有 PM 进度面板、团队树、预算账本、StopWithGaps 报告卡、EscalateToUser 卡的 UI 规格。
- L17 要求「为什么招人/为什么停」可回放，但没有用户可见的审计视图。
- 升级与 04 的 AttentionRequest 没有映射（见 G13）。

---

## 6 跨模块 UI 矛盾与空白

### 6.0 同一概念的多套名字（UI 必须先做映射）

| 概念 | 01 | 02 | 03 | 04 | 05 |
|---|---|---|---|---|---|
| 契约 | ContractRef/ContractVersion | header 引用 | — | 计划审批引用 plan revision | ProgramContractView |
| 回执 | CriterionOutcome | RunRecord.result | ReceiptRef | — | Receipt / ReceiptDigest |
| 证据 | evidence + 五元组 | EvidenceBinding | EvidenceHandle | EvidenceRef | EvidenceRef / EvidenceKind |
| 验收状态 | Passed / Failed / Unverified | Accepted / Rejected / UserAcceptedUnverified / NeedsManualReconciliation | — | AcceptanceReview kind | Holds / DoesNotHold / Unverified |
| 审批 | ContractApproval | ApprovalRef | InboxItem kind=Approval | AttentionKind PermissionRef / PlanApproval | — |
| 收件箱 | — | — | InboxItem | D7 事件投影 | — |
| 预算 | — | — | — | attention budget units | BudgetLedger / BudgetSnapshot |
| 焦点 | — | reference | FocusMarkerV2 | — | — |

「—」表示该模块未定义，不是不存在。

### 6.1 对象/数据模型类

**G1 收件箱双轨，客户端不知道渲染哪一份。**
03 定义 `InboxItem`（L325）与 `kiana.foreground.inbox_read`（L396），`ForegroundSnapshot.inbox_counts`（L360）；04 定义收件箱是事件投影（D7 L167），有合并键 `(work_uid, kind, subject_key)`、优先级、deadline、invalidates、折叠与硬上限，并要求 `/inbox` 面板（L364、L388）与 `kiana.attention.*`（L228–232）。两边都有「未读/已读/折叠」，字段与 kind 集合不同（03 只有 4 种，04 有 8 种）。
建议：客户端只保留一个「收件箱」视图，以 04 的投影为列表模型，03 的 `InboxItem.kind=Receipt` 作为其中一类；03 的 `inbox_read` 事件并入 04 的 read/ack 语义。需要一份合并后的 kind 枚举与去重键。

**G2 通知/打断分级有三套，且没有映射表。**
01 D9 L493 是 Info / ActionNeeded / Blocked；03 是 Lane UserInput=0 / Foreground=1 / Background=2（L380）；04 是 DeliveryLevel Passive / Inbox / Active / Immediate（L245）并叠加注意力预算（D9 L183）。同一件事（例如验收失败）在三个体系里应落到哪一档，没有定义。
建议：以 04 的四档作为唯一投递枚举，另两套只作为内部来源标签；补一张确定性映射表：Blocked/ActionNeeded → 至少 Active，Info → Inbox/Passive，安全/不可逆 → Immediate。

**G3 审批对象四层，UI 容易混成一个「批准」按钮。**
01 的 `ContractApproval`（L1155）、04 的 `AttentionKind::PlanApproval/PermissionRef`（L234）、02 的 `ApprovalRef`（L546）、03 的 `InboxItem.kind=Approval`（L325）是不同层：契约批准绑定哈希与 scope；计划审批绑定 `plan_revision+steps_digest`（04 D13 L215）；权限批准只被引用、不复制（04 L247 `approval_id` 只引用）；02 的 ApprovalRef 绑定 run/attempt/epoch 并在 Run 终态过期。
建议：卡片类型必须显式区分「契约 / 计划 / 权限 / 验收」，每类展示自己的绑定键与过期条件；不得共用一个「确认」按钮（01 D11 L579）。

**G4 证据/回执有四套模型，状态词不兼容。**
01 是 `CriterionOutcome` + 五元组摘要（L913）；03 是 `ReceiptRef` + `EvidenceHandle`，状态 Available / Moved / Stale / Missing（L335、L343）；04 是 `EvidenceRef`，带 kind/locator/applicable_version/digest/trust（L279）；05 是 `Receipt` + `EvidenceRef/EvidenceKind` + `FactView`（L372、L347、L336）。同一证据在四处的可用性判断不同。
建议：UI 统一用 03 的 `EvidenceHandle` 作为「可点击句柄」，点击后按来源解析到 01/04/05 的具体证据；侧栏只读，状态不可用显示「无法核实」（03 D7 L200）。

**G5 验收三态命名不一致，且 Work 级状态混入。**
01 的 `CriterionVerdict` 是 Passed / Failed / Unverified（L933）；05 的 `CriterionCoverage` 是 Holds / DoesNotHold / Unverified（L396）；02 的 Work 级是 Accepted / Rejected / UserAcceptedUnverified / NeedsManualReconciliation（L264）。UI 很容易把 `Holds` 与 `Accepted`、`Unverified` 与「未开始」混用。
建议：保留一套 UI 词汇：单条 = 通过 / 未通过 / 未验证；Work = 已接受 / 已拒绝 / 用户接受未验证 / 待人工对账。`Holds` 映射「通过」，`DoesNotHold` 映射「未通过」。任何回执的 `Completed` 不得直接渲染为「完成」。

**G6 预算账本没有 UI，且与注意力预算是两套。**
05 的 `BudgetLedger` 是 token/turn/deadline 切片 + Verifier 预留（L500）；04 的注意力预算是 Immediate=4 / Active=1 / Inbox=0，用户 24/天、每 Work 8/天（D9 L183）。两者都叫「预算」，但单位、归属、耗尽行为不同；01/02 没有预算对象。
建议：桌面/TUI 显示两个独立 meter：「执行预算（token/turn/时间）」与「注意力预算（打断单位/天）」，不要合并成一个百分比；执行预算耗尽对应 05 的 StopWithGaps，注意力耗尽对应 04 的降级/停在安全点。

**G7 PM 升级没有绑定到 AttentionRequest，StopWithGaps 也没有绑定交接包。**
05 的 `EscalateToUser`（L447）与降级阶梯（D9 L254）要求「向用户可见地报告」，但没有给出 kind/class/slots/options/default/on_silence/deadline；04 的 `AttentionRequest` 要求这些字段齐全（L247），否则无法进入注意力管线。05 的 `StopWithGaps{gaps}` 也没有映射到 04 的 `HandoffPacket`（L332），尽管两者都是「状态 + 未完成 + 风险 + 下一步」。
建议：`EscalateToUser` 必须生成一个 `AttentionRequest`（class 取 GoalConflict / BudgetExceeded / IrreversibleAction 等），`StopWithGaps` 必须生成一个 `HandoffPacket`；UI 用交接卡展示，不再新造一种「PM 报告」控件。

**G8 团队/并行结构不可见。**
05 定义 `TeamDecision`、Sub-PM、Receipt 批（L466、D10 L270），但 02 是一个 Work 一个顶层非终态 Run（D3 L194），05 自己指出并行需要「顶层编排 Run + 子 TaskAttempt」的结构（L601），而 UI 没有 Work → Run → TaskAttempt 的树模型；03 的候选只到 Work 级（L303）。
建议：桌面端预留一个只读的团队树：Work → 顶层编排 Run → Worker/Sub-PM Run → TaskAttempt；状态来自 RunRecord 与 Receipt；不要用 03 的候选列表承载并行分支。

**G9 用户强制接受的 UI 流程缺失。**
02 要求 `UserAcceptedUnverified` 只能用户写、不能显示为绿色通过、必须显示风险确认人（L279、L300）；05 要求保留独立路径（L613）；但 03/04 没有对应的确认卡、事件或收件箱种类。用户可能在 TUI 里看到「接受」却不知道这是风险接受。
建议：单独的琥珀色终端卡，展示未验证原因、风险文本、确认人、时间；与 Gate 的 Accepted 使用不同图标/文案；不进入「已完成」统计。

**G10 迟到结果的「历史」与「收件箱」归属冲突。**
02 D4 L250 说 UI 折叠在「历史」区；03 D4 L158 说迟到结果写到产出 workUid 的收件箱；04 D7 L167 又把收件箱定义为注意力事件投影。三处都合理，但合并规则未定义。
建议：收件箱只放一条「迟到结果已归档」的可读项，正文进「历史」；去重键复用 `(task_id, terminal_seq)`；历史列表按 `run_seq/terminal_seq` 排序，不按墙钟。

**G11 契约审批与计划审批的先后/层级未定义。**
01 D11 L579 要求契约批准独立；04 D13 L215 要求计划审批绑定 revision + steps_digest；02 的生命周期只有一个 `AwaitingApproval`（L264），无法区分是等契约还是等计划。05 的 packet 又要求冻结契约（D1 L148）。
建议：顺序固定为「契约冻结 → 计划审批 → 执行」；`AwaitingApproval` 增加 reason 字段（contract/plan/permission）；UI 在 Work 头显示当前等待对象。

**G12 零 Run / NoDispatch 的呈现不明。**
02 D5 L260 允许零 Run Work，列表显示「未开始」；05 D2 L156 的 `NoDispatch` 与 `StopWithGaps` 会让 Work 长期没有 Run，但 PM 可能已经过多轮决策。UI 若只显示「未开始」，用户会误以为系统没动。
建议：增加一个派生标记「PM 已评估 / 未派工」或「已停止（带缺口）」，来自 `PmRoundRecord`/`StopWithGaps`，不新增 Work 状态；与「未开始」并列展示。

**G13 契约版本/hash 在焦点栏与返回视图不可见。**
01 D10 L541 + L174 只让 UI 展示当前版与最近 diff；03 的 `ReturnView` 没有 contract version/hash 字段（L315）；05 的 packet 与验收都按契约版本判定（D1 L148、D8 L246）。用户看不到当前证据绑的是哪一版。
建议：焦点栏/Work 头增加「契约 vN · hash 前 8 位 · Frozen」徽标；返回视图加一行「验收绑定版本」；diff 入口从徽标展开。

**G14 单问与批量回答的策略冲突。**
01 D3 L232 规定同一时刻只问 1 个阻塞问题；04 的收件箱可同时存在多个 ask（D7 L167），且 04 没有定义批量回答阻塞问题的协议。UI 若把多个阻塞 ask 一起展示，会违反 01。
建议：阻塞 ask 一次只在会话内联展示一个；收件箱可列出多个但「回答」按钮只对当前一个生效；非阻塞项可批量已读，不可批量批准。

### 6.2 交互/呈现类

**G15 inline / modal / toast 三种形态没有统一策略。**
01 D11 L591 要求三类协议对象全部内联在同一会话，不做规格向导；04 L364 要求 `/inbox` 面板 + 阻塞/非阻塞两种 `AskUserDialog`（modal.rs）；04 D8 L175 又允许 Active/Immediate 打断；03 D9 L238 要求修复卡不阻塞普通聊天。三者对「什么时候弹模态、什么时候内联、什么时候只发通知」没有统一规则。
建议：阻塞且与当前焦点 Work 相关 → 会话内联卡；非阻塞或非当前 Work → 收件箱 + 状态行/徽标；只有安全/不可逆且 `DeliveryLevel=Immediate` 才允许模态或系统通知；TUI 的 `notify` 只作为投递通道，不承载回答。

**G16 卡片 TTL / claim / deadline 状态机不统一。**
04 有 claim 60s TTL/20s 心跳、deadline、snooze、epoch（D5 L151、D10 L191）；01 有澄清预算与默认动作；03 有收件箱 read/ack。UI 需要一张卡片同时显示「谁认领、何时过期、静默后怎样」，但没有共享状态机。
建议：定义统一卡片头：`status / claimed_by / claim_epoch / deadline_at / on_silence / delivery_level`；正文按模块不同；过期后保留只读并显示结果（expired/declined/timed_out）。

**G17 焦点写、接管写、账本写的权限模型没有合并。**
03 D6 L188 只允许命令/UI handler 构造 `UserActor`；04 D11/D12 允许接管/编辑生成版本化事实并可能收缩权限（L199、L207）；02 D6 L311 要求单 owner + epoch；05 PI-8 L62 说用户暂停/取消/改目标最高。客户端做一次写操作时，需要同时满足哪些条件没有定义。
建议：所有写请求带 `origin{device_id, client_session_id}`、`expected_revision`、`owner_epoch`、`claim_epoch`（如适用）；服务端返回 typed conflict；客户端只做乐观展示，不做本地权威。

**G18 多端同步有两套机制，组合契约缺失。**
03 D8 L219 是 foreground snapshot + delta + watermark；04 D10 L191 是 attention claim lease + epoch；02 D6 L311 是账本 owner lease。三套都有「谁当前有效」的概念，但没有一个连接级状态说明「我能否写、我能写什么、我看到的是否最新」。
建议：连接建立时一次返回 `{ledger_owner, foreground_watermark, attention_claims, writable_scopes}`；任何一项缺失则客户端只读；重连必须重新快照。

**G19 只读/离线/降级状态没有统一横幅。**
03 D8 L219 要求离线只读并标 stale；02 D7 L345 有 read_only/detached/owned；05 只允许 owned 的约束可执行；04 有 claim 失效与 `allow_degraded`。用户可能同时处于「账本只读 + 焦点可写 + 注意力被别的设备认领」。
建议：顶部统一「可写性」横幅，四输入：ledger owner、work reference、focus origin、attention claim；分别显示原因，不用一个灰色图标概括。

**G20 不可逆/安全标记没有跨卡片共享。**
04 D8 L175 有 `safety_bypass`（默认关闭、审计）与安全/不可逆默认 Immediate；01 D7 L409 有 Hard 非目标；05 PI-8 L62 有用户最高权。卡片上如何显示「这一步不可逆」没有统一字段。
建议：统一风险徽标：`irreversible / safety / capability_expansion / budget_exceeded`；来源可以是 04 的 `safety_bypass`、01 的 scope、05 的 AskClass；不可逆卡片的确认按钮不得使用默认焦点。

### 6.3 事件/同步类

**G21 事件命名与权威性不统一。**
02 的 `WorkEventSink` 明确非权威（L170）；03 的 `ForegroundEvent` 与 custom entry 是派生流（L371、L396）；04 的 `AgentSessionEvent` 与 `kiana.attention.*` 是事实/事件混合（L363、L228）；01 只有接口表事件名。客户端无法用一套规则判断「收到事件后要不要重新拉快照」。
建议：所有事件带 `authoritative: bool` 与 `watermark`；非权威事件只做提示，权威变更以 snapshot/header 为准；03 的 watermark 缺口重拉规则扩展到全部 Work 事件。

**G22 桌面端入口整体空白。**
02 D6 L319 要求 desktop 走同一个 owner 进程；03 P3 L433 只写 `kiana-rpc-print` + 宿主入口；04 A1 L388 只列 TUI/RPC；05 P1 L622 的验收入口只有 CLI/TUI/RPC。五个模块都没有桌面面板、桌面通知、桌面多窗口的落地条目。
建议：桌面端按「同一 host/owner + 03 snapshot/delta + 04 卡片」设计，不新增写路径；桌面只作为 03/04 的另一个 renderer；通知走 04 的投递级别，不直接调用 OS 通知。

**G23 审计可见性层级未定义。**
05 的 `PmRoundRecord` 含 packet_hash、rationale、budget（L486）；L17 要求可回放「为什么招人/为什么停」；D9 L264 要求降级可见；但 packet 本身含 Worker 证据与事实，PI-3 又限制 PM 输入，不等于用户可见。03 的 `ReturnView.last_decision` 只有一个字段（L315）。
建议：审计分三层：Work 头一句话决策；轮次列表（action/round/budget/outcome）；展开后的 rationale 与证据引用。默认不显示 packet 原文与 Worker transcript；敏感字段脱敏。

### 6.4 落地/验证类

**G24 「真实入口」验收与 UI 设计脱节。**
03 L460 要求每个场景至少一条真实 TUI/RPC 冒烟（`/work use`、候选点击、收件箱徽标、修复卡）；05 L622 要求 P1 的真实 CLI/TUI/RPC A→B→A；但 UI 侧没有对应的测试 ID、fixture 或 golden 快照规范。01/02 的 UI 行为也没有列入测试。
建议：UI 设计交付时同时给出 5 条冒烟脚本：焦点切换、收件箱折叠、澄清卡回答、交接卡、UserAcceptedUnverified 风险确认；每条绑定 03/04/05 的验收项。

**G25 现有 TUI 的 `/work accept|reject` 与新账本权限冲突。**
03 L421 提到现有 `/work accept|reject`（作为现状/差距的一部分）；02 D5 L260 规定 Accepted/Rejected 只能由 acceptance gate 写，UserAcceptedUnverified 只能用户写；05 L603 要求收紧 `finish_work_verification`。如果 TUI 保留直接 accept，就绕过了 Gate。
建议：TUI 的 accept/reject 改为「提交验收 / 查看 Gate 结果 / 用户接受未验证」三个不同动作；直接写 Accepted 的旧命令必须移除或降为 Verifier 能力。

---

## 7 给 UI 设计的最小公共信封（建议，非模块原文）

五个模块的对象无法直接拼成一个客户端协议。建议 TUI 与桌面端共用以下信封，字段全部来自已读模块，只有组合方式是本文建议：

- `schema_version`、`kind`、`work_uid`、`contract_version`/`contract_hash`。
- `revision`（header revision）、`owner_epoch`、`seq`/`watermark`、`origin{device_id, client_session_id}`。
- `request_id`、`receipt_id`、`evidence_id`、`run_id`、`task_id`、`approval_id`。
- `status`、`blocking`、`delivery_level`、`deadline_at`、`claimed_by`/`claim_epoch`、`on_silence`。
- `severity`（Info/ActionNeeded/Blocked 或安全/不可逆）、`invalidates[]`、`evidence_refs[]`。
- 所有枚举值必须来自模块原文；未定义的值不新增，先映射到现有值。

最终建议：先由 UI 设计补一份「客户端投影契约」（信封 + 对象映射 + 卡片状态机），再让 TUI 与桌面端分别实现；否则五个模块的字段会在两端各自解释，收件箱、审批、验收三处最先分叉。
