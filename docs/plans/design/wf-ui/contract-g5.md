# 模块 21–25 交互面契约提取（供 TUI 30 / Desktop 31）

> 提取日期：2026-11-27。
> 来源：`/tmp/kplan/work-design/modules/21-audit-trace.md`（783 行）、`22-eval-and-gates.md`（685 行）、`23-change-integration.md`（708 行）、`24-identity-continuity.md`（769 行）、`25-data-lifecycle.md`（1196 行）。五份文件均已完整读过；下文行号以当前文件为准。
> 口径：只提取「用户能看到什么、能做什么、前台必须怎么表现、模块已经写了什么 TUI/Desktop 落地、需要推什么字段、模块之间哪里互相打架或留白」，不设计布局。
> 工程约束前提：主程序单线程 `LocalSet`；取消用 `CancellationToken`；落盘/协议/模型 JSON 走 `kiana-json`；不升级依赖；不新增依赖除非同步 `ARCHITECTURE.md` 附录 A；tauri 依赖不进根 workspace。

## 0. 一页结论

1. 五个模块都只产出**数据与命令契约**，不产出界面：21 明确把 UI 排除在范围外（21 边界表 L40）；23 只给 `/work integration status|show|retry|explain` 四个命令名（23 L558）；25 只给 `kiana storage ...` CLI（25 L983-995）；22 只要求 TUI 作为真实入口被 E2E 覆盖（22 L207、L456）；24 定义了入口身份、能力与可见性，但界面表现只给规则不给布局（24 L15、L190、L604）。
2. **没有任何模块定义服务端到客户端的推送/订阅协议**。21 的结论最硬：TUI/RPC/desktop 只能调 `AuditStore::query`/`verify`（21 L551、L561）；现成的 `EventFeed` 被明确标注「不是审计存储」（21 L572）。30/31 需要自建 snapshot+delta 通道，但拿不到上游事件 schema，这是本轮最大的交互面空白（见 §6 G1）。
3. 交互面的共同硬边界是**不伪造通过、不伪造干净、不伪造精确**：审计缺失要显示 gap/degraded（21 L47、D14 L264）；本地 gate 只能 UNVERIFIED（22 D9 L187）；组合语义只能写「no known conflict」（23 D8 L220）；归属歧义不能装精确（23 风险 L632）；存储损坏不能当空（25 D7 L502）。
4. 权限面只有 24 给了可执行规则：UI 只拿服务端下发的 capability 标志隐藏按钮，服务端每条写路径独立复核（24 D6 L190）；未授权统一 `NotFound`（24 D5 L178）；每个真实入口有自己的 client 与 token（24 D7 L201、L604）。21/22/23/25 都没有把自己的动作映射到 24 的 `read/control/administer`，这是设计 30/31 时必须补的（见 §6 C5）。
5. 涉及「停止/取消」的对象语义各不相同：23 取消后不发候选、不写 `composed`（23 D7 L196）；25 取消停在可续跑点、不是回滚（25 D2 L242、L1021）；24 transfer 先中止 active Run 且有界等待 10s（24 D4 L167）。UI 不能用一个「取消」按钮覆盖全部（见 §6 C8）。

---

## 1. 模块 21：audit-trace

### 1.1 用户可见对象

| 对象 | 字段（以模块结构为准） | 状态/取值 | 生命周期 |
|---|---|---|---|
| `AuditEvent` | `schema`、`event_id`、`work_uid?`、`run_id?`、`task_id?`、`agent_id?`、`attempt_id?`、`actor`、`trace?`、`payload_digest`、`kind`、`producer`、`producer_seq`、`producer_epoch`、`occurred_at_ms`、`order`、`prev_event_digest?`、`extensions`（21 伪代码 L328-347） | `order: Local \| Causal \| Unknown`；`occurred_at_ms` 只是观察时间，不是全序（L343-344） | 追加后封口不可改、不可删；删除只发生在保留策略允许的载荷上，并留 tombstone（21 硬规则 1，L45） |
| `AuditEventKind` | 封闭注册表：`work.created/state_changed`、`run.started/finished/failed`、`task.assigned/completed`、`approval.requested/decided`、`acceptance.granted/rejected`、`context.revision_bound`、`evidence.produced/read/verdict`、`usage.recorded`、`decision.recorded`、`access.recorded`、`retention.tombstoned`、`export.sealed`、`audit.gap`、`replay.started/finished`、`policy.decided`、`unknown`（21 D5 L185-189；枚举 L301-326） | 未知事件 `Unknown { vendor, schema, raw_canonical, digest }` | 注册表封闭；扩展只能走 `x-<vendor>.<name>`（D5） |
| `DecisionRecord` | `decision_id`、`actor`、`work_uid`、`run_id?`、`task_id?`、`context?`、`context_unavailable_reason?`、`evidence_refs`、`inputs_digest`、`verdict_source`、`verifier_separation`、`reason_digest?`（21 伪代码 L377-390） | `verdict_source: Human \| ControlledTest \| LlmJudge \| Rule`；`verifier_separation { independent, self_attested }`，`self_attested` 必须显式为 true/false（L392-395） | 随事件追加；决策者不能同时是唯一验证者（21 D6 L193-197） |
| `UsageRecord` | `attempt_id`、`provider`、`model_id`、`query_source`、input/output tokens、cache_read、cache_write_5m/1h/unknown tokens 等（21 L397 起；D8 L209-213） | `query_source: Main \| Subagent \| Auxiliary`；`cost_micro_usd: Option`，`None` = 不可定价，**不得显示为 0**；`status: recorded \| unreported \| partial` | 按 attempt 追加；未上报单独计数（D14 status 含 unreported usage） |
| `AuditQuery` / `AuditPage` | `work_uid?`、`run_id?`、`kinds`、`actor_id?`、`from_ms?`、`to_ms?`、`limit`；返回 `events`、`next_cursor?`、`has_more`（L434-450） | `limit` 默认 50、最大 200；游标不透明，禁止 offset（D13 L253） | 查询本身写 `access.recorded`（D13；L561） |
| `VerifyReport` | `ok`、`integrity`、`chain_broken_at?`、`first_bad_event?`、`checked_segments`、`checked_events`、`anchor_status`（L474-482） | `integrity: Strong \| Degraded \| Unverifiable` | 每次 verify 生成；不自动修复历史（D14 L264） |
| `WorkAuditBundleV1` / `AuditArchiveV2` | v1：`bundle_version=1`、`digest`、`payload`；v2：`manifest`、`segments`、`checkpoints`、`unknown_events`、`integrity`（L485-498） | v1 单包；v2 分段归档 | 导出物；重复导出必须逐字节一致（D9 L217-221） |
| `SegmentManifest` / `Checkpoint` | `segment_seq`、首末 append_seq、`event_count`、首末 event_id、`prev_segment_digest`、`segment_digest`、`empty_ranges`、`unknown_kinds`、`truncations`；checkpoint 的 Merkle root/prev/anchor（L452-472） | 空段是显式事实，不是缺段；有 anchor/无 anchor | 封段后不可改；checkpoint 周期生成 |
| `ReplayPlan` | `mode`、`source_digest`、`projection_version?`、`step_outputs_dir?`、`allow_model_calls=false`、`allow_external_side_effects=false`（L503-510） | `Projection \| Execution`；执行 replay 缺记录即 `unreplayable` | 不改 live 状态；恢复执行归 20（D13 L255） |

### 1.2 用户可执行的操作

| 操作 | 语义 | 前置条件 | 并发/冲突 | 确认 |
|---|---|---|---|---|
| 查时间线 | `AuditStore::query(AuditQuery) -> AuditPage`；按事件类型/actor/时间窗过滤（D13 L253） | 对目标 Work 有读权（21 L684 + 24 D5） | keyset 游标在并发追加下不重不漏；禁止 OFFSET（D13 L253） | 无；但查询本身写 `access.recorded`，敏感查询按 C0（L561） |
| 查状态 | `kiana audit status --json`：最后段/checkpoint、链状态、gap 数、unknown 数、unreported usage、retention pending、outbox 积压（D14 L264） | 本地账本可读 | 只读 | 无 |
| 校验 | `kiana audit verify <bundle\|ledger> --json`：段链、事件链、Merkle/consistency、空段、digest、锚状态（D14 L264） | 有包或账本；可选外部 anchor | 只读；发现断链不自动修复 | 无 |
| 导出 | `kiana audit export <work> --stdout` / `kiana work audit <id> --out <path> [--force]`（21 CLI 草图 L519-525；D9 L217-221） | 读权；输出路径权限 0600 | 两包并发导出互不影响；重复导出字节一致 | `--force` 覆盖已有文件；默认不覆盖 |
| 投影 replay | 纯函数重建时间线/状态视图/成本汇总，必须带 `projection_version`（D13 L254） | 同事件+同版本 | 输出 hash 稳定；无副作用、不调模型 | 无 |
| 执行 replay | 只从已记录 step outputs 重放，沙箱内，模型/外部副作用均 false（D13 L255） | 有完整记录；跨设备 `order_unknown` 拒绝 | 缺记录 → `unreplayable`，不补造 | 模块未定义确认；建议按高危操作处理（推导） |
| 敏感查询 | 查询决策/证据等敏感面 | 权限 + 脱敏（L684） | 查询按 C0 记录 | 模块只写「敏感查询 C0」，未定义二次确认 |

**已明确不提供的操作**：强制修复断链、把 replay 结果写回 live、用 offset 翻页、把本地自检说成第三方审计（21 D14 L268）。

### 1.3 前台必须遵守的硬规则

1. **UI 不在本模块范围内，只能查询。**「UI 呈现 | conversation-focus / TUI / desktop | 只提供查询 API；不定义布局与交互」（21 边界表 L40）。
2. **只追加、不改写。** 审计事件封口后不可修改、不可删除；原始会话 JSONL、`kiana.work_records`、证据文件都不因审计被重写（21 硬规则 L45）。
3. **审计不是第二状态权威。** Work/Run 状态只由 02 的 header CAS 写；事件缺失只报告 gap，不猜状态（21 L46）。
4. **「没记录」不等于「没发生」。** 丢失、截断、未知事件、未知顺序都显式写 `AuditGap`/`truncated`/`unknownKinds`；导出宁可 `integrity: degraded`（exit 2）也不伪装干净（21 L47、D14 L264）。
5. **事件 id 与排序确定。** `event_id = sha256(schema|version|work_uid|event_kind|producer_id|producer_seq|payload_digest)`；展示排序 `(event_time_ms, event_id)`；分页游标不透明，禁止 OFFSET（D3 L169-173）。
6. **未知事件保留但不参与语义。**「保留但不用」：未知事件不参与时间线语义、不参与状态推导，只计数并原样导出（D4 L177-181）。
7. **决策记录必须能区分验证独立性。** 决策者不能是唯一验证者；`self_attested` 必须显式标注；上下文不可用写 null binding + reason（D6 L193-197）。
8. **成本不得伪造。** `cost_micro_usd=None` 表示不可定价，永远不能显示为 0（D8 L209-213）。
9. **导出确定性。** `bundleVersion:1` 信封、固定字段序、`sort_js_keys`、sha256(payload 字节)=digest；不写导出时间/主机名/用户名/绝对路径/pid；重复导出逐字节一致（D9 L217-221）。
10. **校验结论分三档且区分原因。** `Strong | Degraded | Unverifiable`；要能区分断链/空段/未封口/未锚定；v1 无签名（D10 L225-229）。
11. **写入语义按等级。** C0 与业务同事务、失败关闭（typed `AuditUnavailable`）；C1 outbox 至少一次、失败写 `audit.gap`；C2 诊断 fail-open；写结果 `Committed | NotCommitted | Unknown`，只有 `NotCommitted` 可重试，`Unknown` 隔离（D11 L233-241、L236）。
12. **内容采集默认关闭。** 采集前脱敏；保留矩阵与 crypto-shredding；tombstone 事件；导出标 `shredded=true`；哈希不是匿名化（D12 L245-249）。
13. **查询与 replay 是只读 API。** 所有 UI/CLI/RPC 只调 `AuditStore::query`/`verify`，不直接读 `main.jsonl`、`kiana.work_records`、证据文件；查询写 `access.recorded`（L561）。
14. **状态/校验/导出三件套。** `status` 显示 gap/unknown/outbox/retention；`verify` 支持外部锚；三源对账不一致冻结为 `NeedsManualReconciliation`；本地自检不是第三方审计（D14 L264-268）。

### 1.4 模块已写的 TUI/desktop/interactive 落地条目

- 「UI 呈现 | conversation-focus / TUI / desktop | 只提供查询 API；不定义布局与交互」（L40）。
- 「审计不进入对话主路径；TUI/CLI 只读查询，失败不阻塞对话」（L55）。
- 「TUI/RPC/desktop | 查询请求 | `AuditPage`/`AuditStatus`/`VerifyReport` | 只读查询 API；不直接读账本文件」（L551）。
- 「所有 UI/CLI/RPC 只调用 `AuditStore::query`/`verify`；不直接读 `main.jsonl`、`kiana.work_records`、证据文件。查询本身写 `access.recorded`；敏感查询 C0，普通查询 C1。」（L561）。
- P0：「`bundleVersion:1` 确定性审计包；只读投影 work doc + session JSONL；8 MiB 有界扫描；原子写/0600/覆盖保护；**TUI/CLI 共用 builder**」（L598）。
- P1：「`crates/kiana-interactive` 查询面板」（L599）。
- P3：「跨设备 trace、RPC/desktop 查询、SIEM 导出、可选签名」（L601）。
- 风险：「审计查询的访问控制 | 本地文件权限不足，审计本身成为泄露面 | 查询 API 做权限与脱敏；敏感查询 C0 记录；文件 0600/目录权限；**桌面端走 RPC 鉴权**」（L684）。
- 事件流现状：「`EventFeed` 有 Durable/Volatile、容量 4096、`MAX_AHEAD=1024`、drop-oldest、heartbeat 15s；**不是审计存储**」（L572）。

### 1.5 需要推送给客户端的事件/快照字段

- **模块没有定义推送事件。** 客户端可用的只有查询返回：`AuditPage{events,next_cursor?,has_more}`、status 摘要、`VerifyReport`（L446-450、L474-482、D14 L264）。
- 若 30/31 自建快照，必须能表达：`event_id`、`occurred_at_ms`、`order`（Local/Causal/Unknown）、`kind` 及其 payload、`actor`（kind/id/profile/model）、`evidence_refs`、`payload_digest`、`prev_event_digest`、`extensions`、`producer`/`producer_seq`/`producer_epoch`（L328-347）。
- 决策类必须带：`decision_id`、`verdict_source`、`verifier_separation.self_attested`、`context` 或 `context_unavailable_reason`（L377-395）。
- 成本类必须带：`cost_micro_usd`（None 语义）、`status`、`query_source`、cache 细分（D8 L209-213）。
- 完整性类必须带：`integrity`、`chain_broken_at`、`first_bad_event`、`checked_segments/events`、`anchor_status`、gap 数、unknown 数、outbox 积压、retention pending、unreported usage（L474-482、D14 L264）。
- 导出/归档：`bundle_version`、`digest`、`payload`/`manifest`、`unknown_events`（L485-498）。
- 反面约束：不能拿 `EventFeed` 当审计数据源（L572）；C2 诊断（UI 摘要、heartbeat）是 fail-open 遥测，不是审计事实（L236）。

### 1.6 与其他模块的 UI 矛盾或空白

- **无推送/订阅**：L551 只定义请求-响应查询；30/31 的实时时间线没有上游契约（跨模块 G1）。
- **未授权查询的审计**：24 D5 要求未授权统一 `NotFound`（24 L178），而 21 D13 要求「查询本身写 `access.recorded`」（L253、L561）。未授权查询是否记录、记录后如何不泄露 Work 存在性，两模块都没有规定（跨模块 C2）。
- **查询能力的归属**：21 只说「查询 API 做权限与脱敏」（L684），没有把查询映射到 24 的 `read/control/administer`；敏感查询 C0 是否要求 `administer` 也未写（跨模块 C5）。
- **未知事件的展示语义**：21 D4 说未知事件「不参与时间线语义」，但 UI 是否显示、如何显示、能否展开 raw_canonical，没有规则（L177-181）。
- **replay 的入口与确认**：执行 replay 是高危只读沙箱操作，模块未定义谁可发起、是否二次确认、UI 如何展示 `unreplayable`（D13 L255）。
- **审计事件注册表与兄弟模块事件**：21 D5 的封闭注册表不含 23 的 `IntegrationEvent`、25 的 `StorageEvent`、24 的 identity 事件；它们是进审计（vendor 扩展）还是只进各自账本，没有裁决（跨模块 C9）。

---

## 2. 模块 22：eval-and-gates

### 2.1 用户可见对象

| 对象 | 字段 | 状态/取值 | 生命周期 |
|---|---|---|---|
| `CapabilityEntry` | `id`、`title`、`spec[]`、`impls[]`、`entries[]`、`tests[]`、`evidence[]`、`accepted?`、`status`、`expires_at?`（22 L451-462） | `status: Unverified \| EntryVerified \| GateCertified \| Stale`（L449） | 证据只追加；`accepted` 可移动但每次移动必须 append `LedgerEvent`；台账脚本生成，人工不可手改（D10 L195） |
| `EntryPoint` | `{kind: Cli \| Tui \| Rpc \| E2eCase, id, command}`（L456） | 四种入口；TUI 是其中一种 | 每个能力可挂多个入口；`EntryVerified` 必须有真实 E2E case（D10 L198） |
| `GateRecord` | `schema="kiana.gate-record/v2"`、`gate`（G0..G4）、`status`、`commit`、`tree`、`branch`、`identity_digest`、`stack_inputs`、`arm_digest?`、`suite_digest?`、`scope`、`toolchain`、`environment`、`command`、`exit_code`、`counts`、`duration_ms`、`evidence[]`、`reviewer`、`certification`、`expires_at?`、`invalidated_by[]`、`log_updates[]`（L411-435） | `GateStatus: Pass \| Fail \| Unverified \| Blocked`（L408）；checker 另派生 `STALE`（commit/tree/identity 不匹配）、`BLOCKED`（依赖非 PASS）、`EXPIRED`（D9 L187） | v1 只读保留；v2 新记录必填；`log_updates` 只追加（D9 L187、L190） |
| `GateEvidence` | `path`、`sha256`、`kind`（CommandOutput/Junit/E2eArtifact/EvalReport）、`recompute?`（L437-442） | 证据可复核 | 只追加；命令覆盖窄于 gate 定义即 FAIL（D9 L187） |
| `EvalReport` | `plan_hash`、`identity`、`arms`、`contrasts`、`coverage`、`generated_at_ms`（L394-401） | `ContrastVerdict: Improved \| Degraded \| Inconclusive \| Insufficient`（L392） | 每次评测生成；`plan_hash` 必须对应预注册计划（D7 L169-175） |
| `TrialStatus` / `TrialRecord` | `Passed \| AgentFailed \| InfraError \| Invalid`（D3 L137-143） | `InfraError/Invalid` 不进分母但必须报告；`pass^k` 要求全部 k 通过，k 不足 → `None/UNVERIFIED` | 每次 trial 一条；不得把不足 k 显示成 0 或 100（D3） |
| `StackInputs` / `RunIdentity` | 二进制 digest、模型 provider/model/snapshot/params、system prompt hash、profile hash、context policy version（`WORK_CONTEXT_POLICY_VERSION=2`）、tool schema digest、permission mode、harness version、suite digest、env allowlist digest；WorkspaceSnapshot（D2 L129-135） | 缺 model snapshot → `snapshot: None` + 结论降级 | 任何一项变化使旧证据失效（L20） |
| `FlakeWaiver` | `owner`、`issue`、`expires_at`、`reason`（D14 L227） | 到期自动使 gate 回到 `UNVERIFIED` | 必须有人/issue/到期 |

### 2.2 用户可执行的操作

| 操作 | 语义 | 前置条件 | 并发/冲突 | 确认 |
|---|---|---|---|---|
| 跑评测 | `kiana-evals run --suite work-suite --plan plan.json --arm O1 --trials 3 --out .eval/<runId>`（L479） | 预注册 `EvalPlan`/`plan_hash`；身份栈固定 | 同 identity 下 trial 可重跑；trials 不能凑数（D3/D14） | 模块未定义 |
| 记录 gate | `kiana-gate record --gate G4 --status PASS --scope e2e --evidence ...`（L480） | `PASS` 只允许 `certification.kind=ci` 且 reviewer 与 author 不同上下文；本地记录只能 `UNVERIFIED`（D9 L187） | 记录不可重写；`log_updates` 追加 | 无 |
| 检查 gate | `kiana-gate check --head HEAD --base .`；退出码 `0=PASS certified, 1=FAIL, 2=UNVERIFIED/BLOCKED, 3=STALE/EXPIRED`（L481） | 依赖 gate 必须 PASS，否则 BLOCKED | 只读派生，不改记录 | 无 |
| 渲染台账 | `kiana-gate ledger --check --render capability-ledger.json`（L482） | 台账由脚本生成，人工不可手改（D10 L195） | CI 漂移检查 | 无 |
| 展示入口证据 | 能力条目按 `EntryPoint` 列出 CLI/TUI/RPC/E2E case 与命令（L456） | `EntryVerified` 的 E2E case 必须真实执行（D10 L198） | — | 无 |

**已明确不提供的操作**：作者给自己的 gate PASS、同一 workflow 静态注入 reviewer、LLM judge 直接判定高利害通过、用历史报告充抵当前 HEAD、本地记录冒充 CI 认证（D9 L187、D15 L235、D10 L195）。

### 2.3 前台必须遵守的硬规则

1. **永不在 UI 里把 gate 结果显示成 Work 已接受。**「本模块永不写 Work 的 `Accepted`」（22 边界规则 1，L19）；验收只认状态 oracle（L21）。
2. **本地结果只能是 UNVERIFIED。** `PASS` 只允许 `certification.kind=ci` 且 reviewer 与 author 不同上下文；本地记录只能 `UNVERIFIED`（D9 L187）。
3. **STALE/BLOCKED/EXPIRED 是派生状态，必须显示原因。** commit/tree/identity 不匹配 → STALE；依赖非 PASS → BLOCKED；过期 → EXPIRED（D9 L187）。
4. **命令覆盖不足即 FAIL。** gate 定义写死必须跑的命令集合，记录的命令覆盖窄于定义即 FAIL，不是 PASS（D9 L187）。
5. **不确定性不得显示成通过。** 未被覆盖的组合标 `Unverified`，不得推定为 PASS（D12 L211）；`pass^k` 的 k 不足 → `None/UNVERIFIED`，不是 0/100（D3 L137-143）。
6. **flake 不得重试到绿。** 同一 identity 允许一次 confirm rerun；两次不一致记 `flaky` 并计数；PASS 要求 `flaky==0` 或有 `FlakeWaiver`（D14 L227）。
7. **作者不能自签 PASS。** reviewer `context_id` 必须不同于 author，且不能由同一 job 静态注入；LLM judge 只做预筛/盲评/位置交换/多 judge，高利害用执行/状态 oracle（D15 L235）。
8. **能力台账不可手改。** 脚本从源码注解 + 测试清单 + gate records 生成；历史 commit 报告只能进 `history`，不能填充 `accepted`（D10 L195）。
9. **TUI/RPC 是必须被真实 E2E 覆盖的入口。** G4 绑定真实二进制；「只跑 CLI `--print` 不跑 RPC/TUI——覆盖不全，否决」（D11 L207）；`EntryPoint` 明确含 `Tui`（L456）。
10. **JSON 字节稳定。** 所有落盘 JSON 走 `kiana-json` `stringify`/`sort_js_keys`，digest 是规范化序列化后的 sha256（L485）。

### 2.4 模块已写的 TUI/desktop/interactive 落地条目

- 「答案不是文档、不是 TUI 里多了一个入口、也不是历史回归总数，而是一条可复算的证据链……」（L3）。
- U1：「不能把 Work 写进文档、挂到 TUI 或有一个入口，就等同于 Work 已经能用」（L40）。
- 「入口引用（CLI/TUI/RPC/E2E case id + 命令）」（D10 L195）。
- G4：「必须绑定真实二进制（`CARGO_BIN_EXE_kiana`）的 E2E-01..03……每个 case 产出：请求 body hash、会话/账本快照 hash、退出码、失败原因分类」（D11 L203）。
- 否决：「(b) 只跑 CLI `--print` 不跑 RPC/TUI——覆盖不全，否决」（L207）。
- 结构：「`pub entries: Vec<EntryPoint>, // {kind: Cli|Tui|Rpc|E2eCase, id, command}`」（L456）。

### 2.5 需要推送给客户端的事件/快照字段

- **无推送事件**；可展示对象是 `GateRecord`、`CapabilityEntry`、`EvalReport`（L394-462）。
- Gate 展示必须带：`gate`、`status`、派生状态与原因（STALE/BLOCKED/EXPIRED）、`commit`/`tree`、`identity_digest`、`stack_inputs`、`scope`、`command`、`exit_code`、`counts{passed,failed,skipped,flaky}`、`evidence[].sha256/recompute`、`reviewer`、`certification`、`expires_at`、`invalidated_by`、`log_updates`（L411-435、D9 L187）。
- 能力展示必须带：`id/title`、规格/实现引用、`entries[]`（kind/id/command）、`tests[]`、`evidence[]`、`accepted`、`status`、`expires_at`（L451-462）。
- 评测展示必须带：`plan_hash`、`identity`、每臂 `ArmMetrics`（含 `independent_acceptance_rate`、`false_completion`、`rework`、tokens 分列、`e2e_latency p50/p95`、`human_interventions`、`infra_error_rate`、`invalid_rate` 等，D6 L161-167）、`contrasts`（delta/ci95/mde/verdict）、`coverage`（L392-401）。
- 状态语义：`ContrastVerdict` 四档；`GateStatus` 四档 + 三个派生；`TrialStatus` 四档（L392、L408、D3）。

### 2.6 与其他模块的 UI 矛盾或空白

- **TUI 是发布门证据，却没有任何 TUI 面定义。** 22 要求 E2E 覆盖 TUI（L207），但交互、命令、显示状态均不在本模块；30 必须自定，同时满足 22 的 identity/evidence 与 24 的 client token（跨模块 C11）。
- **Desktop 没有独立入口类型。** `EntryPoint` 只有 `Cli|Tui|Rpc|E2eCase`（L456），Desktop 只能归入 `Rpc`；能力台账无法区分桌面端与一般 RPC。
- **本地绿/CI 绿的显示**：22 D9 明确本地只能 UNVERIFIED，但未给 UI 词表；30/31 若用同一个绿色对勾会违反该决策（跨模块 C3/C7）。
- **gate PASS 与 Work Accepted 的边界**：22 L19 与 16 的分工清楚，但 UI 上两者可能同屏出现；模块未规定组合展示。
- **过期/失效通知**：`expires_at`、`invalidated_by`、`FlakeWaiver` 到期都会改变状态，但没有推送/通知契约（跨模块 G11）。
- **能力台账的 UI 读取接口**：只给了 `--render capability-ledger.json`，没有查询 API；桌面端应读文件还是走 RPC，未定义（L482）。

---

## 3. 模块 23：change-integration

### 3.1 用户可见对象

| 对象 | 字段 | 状态/取值 | 生命周期 |
|---|---|---|---|
| `CompositeManifest` / `composite_id` | base（commit/tree/base_kind/workspace revision digest）、有序 `DeltaRef[]`、`recipe`（merge driver、Git 版本、顺序/批次/冲突策略、env/toolchain/policy digest、固定提交身份）、plan digest；`composite_id = sha256(canonical(manifest))`；`reproducibility: verified \| unverified`；`environment_confidence`（D1 L101-113） | dirty base 为 `DirtySnapshot{snapshot_ref, pre_snapshot_revision}` | 任一 base/member/order/recipe/env 变化 → 新 `composite_id`，旧验收不可迁移（D2 L115-125、D8 L214） |
| `CompositeRecord` | `composite_id`、`work_uid`、`base_commit`、`member_ids`、`recipe_digest`、`result_tree`、`candidate_ref`、`state`、`epoch`、`manifest_digest`、`provenance_digest?`、`conflict_report_digest?`、`integration_run_id?`、`created_at_ms`、`updated_at_ms`（23 L226） | `created → composing → composed \| conflicted \| failed \| cancelled`；`composed → submitted → accepted \| rejected \| superseded`；`conflicted\|failed → repair_requested → superseded \| abandoned`（L228） | 所有转移 `compare_and_set(record_id, expected_state, expected_epoch)`；只有 acceptance-gate 能写 `accepted/rejected`；集成最多 `composed`（L228） |
| `ComposedCandidate` / `MemberBinding` | `base`、`members[]`（`work_uid`、`run_id`、`head_sha`、`artifact_digest`）、`merge_order[]`、`compose_tree_hash`、`manifest_digest`、`candidate_ref`、`semantic_status`（L212） | 候选 ref 冻结；`tested_sha` 与 `accepted_sha` 分离（D8 L214） | 候选 ref 持久；未引用按保留期 GC；accepted 保留（L575） |
| `Conflict` / `ConflictKind` | 冲突项含 kind、路径/证据、`blocking`、`summary`（L405-407）；`ConflictKind: Text \| Tree \| Semantic \| Policy`（L409） | 任一 Conflict 阻断（D4） | 冲突报告入 CAS；候选不生成时保留记录（D5 L167） |
| `SemanticStatus` | `Clean`、`Unknown { reasons: Vec<CheckId> }`、`Conflict { checks: Vec<CheckId> }`（L411-415） | `Clean` 仅当全部适用检查 Pass 且无 Unknown（D4 L153 附近）；`Unknown` 使验收上限 `Unverified(SemanticConflictUnknown)`（D8 L214） | 每次组合计算；审查 Worker 只能降级、不能升级（D4） |
| `ProvenanceEntry` / `SpanAttribution` | `composite_id`、`path`、`result_blob`、`level`、`spans[]`（L436-442）；span：1-based 起止行、`delta_id`、`run_id`、`work_uid`、`base_blob`、`confidence`（L444-452） | `ProvenanceLevel: Hunk \| File \| Unknown`；`AttributionConfidence: Exact \| Ambiguous \| Unknown`（L454-455） | 侧表存 CAS，按 `(composite_id, result_blob)` 索引；不写进源码/commit trailer（D6 L178-190） |
| `RepairRequest` | `repair_id`、`composite_id`、`kind`、`offender_set[]`、`minimal_failure?`、`evidence[]`、`suggested_assignee?`（L426-434） | `RepairKind: ReviseDelta \| Reorder \| SplitDelta \| DropDelta \| ChangeRecipe`；`offender_set` 空 = unknown | 修复必须新 Run/新 delta；不得内联改代码（D7 L198、L554） |
| `IntegrationOutcome` | `manifest`、`result`、`provenance_digest`、`log_digest`、`usage`、`repair?`（L417-424） | 永不输出「完成/已接受」（D7 L198） | 一次集成 Run 的产物 |
| `IntegrationEvent` | `CompositionStarted`、`StepCommitted`、`ConflictFound`、`SemanticStatus`、`CompositionFinished`、`CompositionFailed`、`RepairRequested`（L532-540） | 写入 Work ledger 的 event 流，全部 kiana-json（L529） | 与 `CompositeRecord` 状态机对应 |

### 3.2 用户可执行的操作

| 操作 | 语义 | 前置条件 | 并发/冲突 | 确认 |
|---|---|---|---|---|
| `/work integration status` | 显示组合清单/状态（L558） | 对 Work 有读权（推导，模块未写） | 只读 | 无 |
| `/work integration show <composite_id>` | 显示 manifest、冲突、归属、验收状态（L558） | 候选/记录存在 | 只读 | 无 |
| `/work integration retry` | 生成新 attempt；同一 `(work_uid, composite_id, attempt_no)` 幂等，相同失败请求返回缓存、不新起 Run/不重复计费（D5 L168、D10 L244） | 失败/可重试状态 | 同一 Work 同时最多一个集成 Run（单写者 lane，D7 L194） | 模块未定义；`retry` 本身是新 attempt |
| `/work integration explain <composite_id>` | 解释归属/冲突/语义状态（L558） | 有 provenance/conflict 记录 | 只读 | 无 |
| 取消集成 | `CancellationToken` 沿调用链传递；取消后不发布候选、不写 `composed`，保留 CAS 审计，迟到完成被 fence 拒绝（D7 L196） | 有 active integration run | 单写者；fence 防迟到写 | 模块未定义 |
| 落地候选到工作区 | **另一个显式步骤**，由 work 生命周期/workspace-environment 执行，不属于本模块（D7 L196、时序 L560） | accepted + 用户批准（L560） | 落地前重新校验 workspace revision；变化则新组合（风险 L638） | 需要用户批准（L560「仅 accepted 且用户批准」） |
| 改 recipe/拆 delta/覆盖阻断 | PM 可改 recipe/拆 delta，但不能无记录地覆盖阻断；策略允许时必须记录覆盖人/原因，验收上限降为 `Unverified`（D4 L155 附近） | 策略允许 | 任何 recipe/order/batch 变化 → 新 `composite_id`（D2、D8 L214） | 覆盖必须留痕；模块未给 UI 形态 |

**已明确不提供的操作**：强制通过（L558）；把单 delta 的单独验收当组合验收（D5 L168、D8 L222）；用 `git revert -m` 回滚候选（D5 L167）；跨 `composite_id` 复用通过结果（D10 L244）。

### 3.3 前台必须遵守的硬规则

1. **只读展示，无强制通过。**「只读展示；`retry` 生成新 attempt；不提供「强制通过」」（23 L558）。
2. **必须区分单独验收与组合验收。**「UI/报告必须区分 `standalone_accepted` 与 `composite_accepted`，验收门只读组合状态」（D5 L174）；展示上明确「单独验收通过，但未进入本组合」（D5 L166）。
3. **Clean 只是「没发现已知冲突」。**「报告文案与 API 命名都要写「no known conflict」，并保留 Unknown 的原因列表」（D8 L220）；`Clean` 不是「无语义冲突」的证明（D8 L214）。
4. **Unknown 必须显式。** `semantic_status=Unknown` 使验收上限 `Unverified(SemanticConflictUnknown)`；任何 Conflict 阻断（D8 L214）。
5. **不得输出「完成/已接受」。** `IntegrationOutcome` 不输出「完成/已接受」（D7 L198）；accepted/rejected 只由验收门写（D9 L228）。
6. **展示时间用 manifest 时间。**「展示层用 manifest 的 `created_at_ms`，不用 commit date」（D1 L141）。
7. **归属不得伪精确。** 行级归属在移动/复制/生成代码上只能给候选集；`Ambiguous/Unknown` 显式；「UI 不展示伪精确」（D6、风险 L632）。
8. **归属只从侧表读，不从源码/trailer 读。** provenance 存在 CAS 侧表，不写进源码注释或 commit trailer（D6 L178-190）。
9. **任何输入变化整批失效。** base/成员/顺序/recipe/环境任一变化 → 新 `composite_id`，旧验收不可迁移；测试证据缓存键 `(composite_id, candidate_tree, receipt_digest)` 精确命中才复用（D8 L214）。
10. **失败只冻结肇事者。** `offender_set=unknown` 时冻结整批；其他成员保持 `Submitted`/单独有效，不作废、不重做、不重复计费（D5 L165-166）。
11. **落地是独立审批步骤。** 集成只写集成仓库/对象库/候选 ref，不写用户分支或工作区；落地是另一个显式步骤（D7 L196、时序 L560）。
12. **JSON 走 kiana-json。** 所有进入磁盘/模型/协议流的 JSON 必须经 `kiana-json`，禁止 `serde_json`（L256）。

### 3.4 模块已写的 TUI/desktop/interactive 落地条目

- 「CLI/TUI | 输出 | `/work integration status`、`show`、`retry`、`explain <composite_id>`；显示 manifest、冲突、归属、验收状态 | 只读展示；`retry` 生成新 attempt；不提供「强制通过」」（L558）。
- 时序：「PM 形成 Merge 计划 → `scheduler.admit(integrator)` → grant/fence → `snapshot_base` → `compose`（离树逐步）→ 冲突/语义检查 → `ComposedCandidate` → `gate.verify_composed` → `accepted/rejected` →（仅 accepted 且用户批准）workspace-environment 落地」（L560）。
- 「展示层用 manifest 的 `created_at_ms`，不用 commit date」（L141）。
- 「UI/报告必须区分 `standalone_accepted` 与 `composite_accepted`」（L174）。
- 「展示上明确「单独验收通过，但未进入本组合」」（L166）。
- 「报告文案与 API 命名都要写「no known conflict」，并保留 Unknown 的原因列表」（L220）。
- 风险：「行级归属在移动/复制/生成代码上歧义……UI 不展示伪精确」（L632）。
- 「`IntegrationOutcome ...`；**不输出「完成/已接受」**」（L198）。

### 3.5 需要推送给客户端的事件/快照字段

- **无推送事件定义**；事件是写 Work ledger 的 `IntegrationEvent`，不是客户端订阅流（L529-541）。
- `IntegrationEvent` 字段：`composition_started{composite_id, manifest_digest, run_id}`、`step_committed{composite_id, index, delta_id, tree}`、`conflict_found{composite_id, conflict}`、`semantic_status{composite_id, status}`、`composition_finished{composite_id, result_tree, candidate_ref}`、`composition_failed{composite_id, reason, offender_set}`、`repair_requested{composite_id, repair_digest}`（L532-540）。
- `CompositeRecord` 快照字段见 §3.1；状态机 11 个取值（L228）。
- 冲突展示：`ConflictKind`、`blocking`、`summary`、证据 locator（L405-409）。
- 归属展示：`level`、`confidence`、`path`、`start_line/end_line`、`base_blob`、`delta_id/run_id/work_uid`（L436-452）。
- 验收展示：`tested_sha`、`accepted_sha`、`standalone_accepted`/`composite_accepted` 的区分（D8 L214、D5 L174）。

### 3.6 与其他模块的 UI 矛盾或空白

- **事件不进 21 的封闭注册表**：`CompositionStarted` 等不在 21 D5 注册表内；UI 的统一时间线要么看不到组合事件，要么必须约定 vendor 扩展（跨模块 C9）。
- **验收状态的数据源**：23 只写到 `composed`，accepted/rejected 由 16 写；`/work integration status` 要显示「验收状态」，但跨模块字段对齐未定义（跨模块 C12）。
- **retry 的权限**：`retry` 生成新集成 Run、消耗预算；谁可点（`control` 还是 `administer`）未定义（跨模块 C5）。
- **取消后的 UI 状态**：取消不写 `composed`、不发布候选（L196），但 `CompositeRecord` 状态机有 `cancelled`；UI 如何区分「用户取消」与「失败」未规定。
- **落地审批不归 23**：L560 要求「仅 accepted 且用户批准」才落地，但审批交互归 14/19；30/31 的按钮必须分属不同能力域。
- **「no known conflict」是文案约束，不是枚举**：`SemanticStatus::Clean` 与文案要求同时存在，UI 词表需要映射（跨模块 C7）。

---

## 4. 模块 24：identity-continuity

### 4.1 用户可见对象

| 对象 | 字段 | 状态/取值 | 生命周期 |
|---|---|---|---|
| `WorkHeaderV2` | 现有字段 + `tenant_id`、`owner_principal_id`、`created_by_principal_id`、`visibility`、`owner_epoch`、`identity_event_seq`、`migration_unattributed`（24 L436-451） | `visibility: Private \| Tenant`；缺失/未知/NULL/解析失败一律按 `Private`（D5 L178） | 一次性 v1→v2 迁移；不重写历史；旧 Work 全记 local principal 并标 `migration_unattributed`（D11 L245） |
| `WorkReference` | `source_work_uid`、`owner_conversation_id`、`owner_principal_id`、`tenant_id`、`revision`、`owner_epoch`、`visibility`（L453-461） | 写路径需要 owner principal + owner conversation + owner epoch 匹配（D1 L132-141） | 随 Work 更新；引用不授予权限 |
| `WorkScopeHeader` | `work_id`、`work_uid`、`owner_conversation_id`、`owner_principal_id`、`tenant_id`、`viewer_access`、`detached`、`created_by`（L467-476） | `ViewerAccess: Owner \| TenantRead \| Granted`（L478） | 投影下发；principal 不匹配时 `detached=true`，不静默回落（L594） |
| `Client` | `client_id`、`kind`、`principal_id`、`tenant_id`、`secret_hash`、`scopes`、`created_at_ms`、`revoked_at_ms`（D7 L201） | `kind: tui \| desktop \| headless \| daemon_rpc \| extension \| test` | 安装时自动注册；撤销后路由前 401；重连重新校验撤销状态（L604） |
| `Capability` | 固定三档：`read`（内容/证据/列表）、`control`（prompt、approve、abort、resume、启停 Worker）、`administer`（转移、可见性、成员、删除、预算追加、模型切换、client 注册/撤销）（D6 L190） | owner 默认三档；tenant member 默认仅 `read`（且仅 tenant 可见 Work）；PM 在自己 Work 有 `control`，子 Work 收窄；Verifier 仅 `read` + 受控测试 | 服务端下发标志；UI 只用它隐藏按钮，服务端逐写路径复核（L190） |
| `Visibility` | `Private`（默认） \| `Tenant`（D2 L145） | 首期只有两档；`tenant` 必须 owner 显式设置并写事件 | 两阶段变更：收紧先撤索引/缓存/分享链接再改 header；放宽先改 header 再物化；事件 `intent`/`committed`（D5 L178） |
| `ApprovalRecordV2` | 现有审批字段 + `principal_id`、`client_id`、`credential_id`、`actor_chain`（L484-492） | 审批必须能回答「谁、从哪个入口、用哪份凭据」（L15） | 审批记录只追加；转移时 pending approvals 作废（D4 L167） |
| `AlwaysAllowRule` | `rule_id`、`approver_principal_id`、`client_id`、`scope`（Session/Local/Project）、`work_scope?`、`created_at_ms`、`identity_event_seq`（L494-502） | 规则只对同一 principal 生效；跨主体不复用（D12 L254-263） | 撤 link/转移不重写历史规则；repo 文件属主不同 → 降级 Ask（D12、T11 L651） |
| `Principal` / `Tenant` / `IdentityLink` | 主体 ID 不可变、tenant、状态、显示名、合并/墓碑信息；link 只存 `(provider, issuer, subject)` 与快照（L11-14） | principal: person/agent/service/system；link 合并需双方认证或一方确认 + 另一方重认证，冲突 409（D3 L156） | 合并写 `merged_into`；解绑关 `valid_to`；删除写 tombstone + PII 脱敏（D3 L156） |
| `AccessDecision` / `DenyReason` | 授权结果与拒绝原因 | 拒绝原因只写本地诊断日志（request_id、work_uid、principal，仅 owner/tenant owner 可查）（D5 L178） | 每次授权求值；不落 UI |
| `InstallIdentity` | `install_id`、`local_principal_id`、`local_tenant_id`（D11 L245） | 每安装一个；v1 每台机器一个 install principal（风险 R14 L694） | 首次生成后不可变（R2 L682） |

### 4.2 用户可执行的操作

| 操作 | 语义 | 前置条件 | 并发/冲突 | 确认 |
|---|---|---|---|---|
| 创建 Work | `/work create` 返回 `(workUid, ownerPrincipalId, ownerConversationId, tenantId, workId)`（D11 L245） | 本地 principal active；tenant 存在 | 新 Work 默认 `private`、`owner_epoch=1` | 无；但 UI 必须显示当前可见性（D2 L148） |
| 转移 owner | `TransferOwner{work_uid, from_principal_id, to_principal_id, expected_owner_epoch, expected_work_revision, reason, break_glass_approval_id?}`（D4 L167） | 仅当前 owner；或 tenant owner break-glass + 审批；跨 tenant 禁止（只能 fork） | 固定 8 步：停新写 → 中止 active Run（10s 有界，超时拒绝） → 作废 pending approvals（`SupersededByOwnerTransfer`） → 清旧 live 上下文/缓存/临时 capability → `TransferIntent` → 账本事务更新 owner/epoch/seq → `TransferCommitted` → 通知双方（L167） | 目标 principal 显式接受；拒绝/超时保持原 owner；break-glass 走审批（L170） |
| 设置可见性 | 在 `private`/`tenant` 间切换（D2 L145、D5 L178） | owner（`administer`） | 两阶段；崩溃按事件重放 | 模块未定义二次确认；R9 要求 UI 明示当前可见性（L689） |
| 批准/拒绝 | `control` 能力；审批记录带 principal/client/credential/actor_chain（D6 L190、D7 L201） | 该 Work 的 control；审批未过期 | pending 审批在 transfer 时全部作废；审批不参与 first-wins（04 接口 L595） | 审批本身即确认动作 |
| abort/resume | `control`；中止 active Run / 恢复（D6 L190） | control；Run 存在 | 与 transfer 冲突时 transfer 先中止 Run（D4 L167） | 模块未定义 |
| 授予/撤销 grant | `administer`；旧 owner 只能通过显式 `grant(read)` 保留只读（D4 L167、D6 L190） | administer | grant 绑定 principal/tenant/work/client | 模块未定义 |
| 注册/撤销 client | `administer`；每个真实入口自动注册，0600 token 或 env/FD 注入（D7 L201） | administer | 撤销后路由前 401；重连重新校验（L604） | 撤销需确认（推导；模块未写） |
| `kiana identity explain <work>` | 解释 owner/授权（D5 L181） | 仅 owner/tenant owner | 只读 | 无 |
| `/share` | 分享前检查 `read`/`administer`、确认可见性、剥离凭据/私有证据（D12 L254-263、T15 L655） | 读权/管理权 | 分享不改变 Work 可见性 | 分享前必须确认（D12） |
| 账号合并/解绑 | 双方认证或一方确认 + 另一方重认证；409 冲突；不重写历史 Work owner（D3 L156） | 身份链接存在 | 合并写 alias；解绑不删 link | 高风险，需双方证明 |

**已明确不提供的操作**：按入口分配权限（TUI 高、headless 低）——入口是攻击面不是权限来源（D6 L196）；用 `created_by` 角色字符串授权（L197）；未授权返回 403（D5 L185）；共享目录自动授予 Work 可见性（L152、L26）。

### 4.3 前台必须遵守的硬规则

1. **UI 只隐藏按钮，不承担授权。**「UI 只显示服务端下发的 capability 标志用于隐藏按钮，服务端在每条写路径独立复核；不信任 UI 状态、请求体 capability、模型输出」（D6 L190）；「不让 UI 的 capability 标志成为服务端授权依据」（L633）。
2. **高危动作只认 `administer`。** 转移、可见性、成员、删除、预算追加、模型切换只认 `administer`，不能由 `control` 推导（D6 L190）。
3. **同一个人跨入口是同一 principal。**「按入口给权限（TUI 高、headless 低）：否决。入口是攻击面，不是权限来源；同一个人的 desktop 与 TUI 应同一主体，只是 client 受限」（D6 L196）。
4. **未授权统一 NotFound。** 未授权的读、列表、搜索、导出、详情统一返回 `NotFound`；拒绝原因只写本地诊断日志；列表/搜索在存储层过滤（D5 L178）。
5. **创建/分享时明示可见性。**「UI 在创建/分享时明确显示当前可见性」（D2 L148）；默认 private，tenant 必须显式设置（D2 L145）。
6. **默认不暴露原始身份。**「UI 默认不暴露 tenant/principal（只在 `/work status --json` 和诊断中显示）」（D11 L248）。
7. **不信任请求体身份。**「绝不接受请求体/query 里的 principal_id、tenant_id、owner、capability」；未注册/已撤销 client 路由前 401；UDS 0600 + peer uid；TCP 必须显式 `--listen` + TLS 或 loopback（D7 L201）。
8. **Desktop 启动即注册 client。** 通过 env/FD 或 0600 文件拿 token；禁止在 RPC body 里传 principal/tenant/owner；断线重连重新校验 client 撤销状态（L604）。
9. **历史不是权限。** 读旧 Work/Run/证据返回历史视图与原归属，但不产生 live capability；unlink/revoke/transfer/tenant 变更/删除都不重写历史归属（D9 L221-230）。
10. **可见性变更两阶段。** 收紧先撤下游索引/缓存/分享链接再改 header；放宽先改 header 再物化；缺省/未知/NULL 一律 private（D5 L178）。
11. **transfer 先停运行、作废审批。** 中止 active Run 有界等待 10s，超时拒绝；pending approval 全部 `SupersededByOwnerTransfer`；旧 owner 默认失去读权，只能显式 `grant(read)`（D4 L167）。
12. **多端只同步同一 principal 的视图。** focus custom entry 加 `principal_id`/`tenant_id`；`viewer_access` 随投影下发；principal 不匹配标 `detached`，不静默回落（L594）。
13. **审计独立性。** 21 的查询/审批记录要能回答 actor/client/credential/actor_chain（L15、L484-492）；history 保留原始 attributed principal（D9）。
14. **敏感操作二次确认。** 风险条目要求短时 token + 撤销 + 敏感操作二次确认（R13 L693）；模块未把它上升为决策，但 30/31 应按此设计（标为风险建议，非硬决策）。

### 4.4 模块已写的 TUI/desktop/interactive 落地条目

- 范围：「入口/客户端身份：TUI、desktop、headless、daemon RPC、extension、test 各自的 client 注册、凭据与作用域；审批记录「谁、从哪个入口、用哪份凭据」」（L15）。
- 「多端视图同步、焦点收敛、客户端快照/增量：归 03-conversation-focus。本模块只保证多端看到的是同一个 principal 的同一份授权事实」（L23）。
- 「UI 只显示服务端下发的 capability 标志用于隐藏按钮，服务端在每条写路径独立复核」（L190）。
- 「按入口给权限（TUI 高、headless 低）：否决。入口是攻击面，不是权限来源；同一个人的 desktop 与 TUI 应同一主体，只是 client 受限」（L196）。
- 「UI 在创建/分享时明确显示当前可见性」（L148）。
- 「UI 默认不暴露 tenant/principal（只在 `/work status --json` 和诊断中显示）」（L248）。
- 接口：「focus custom entry 增加 `principal_id`/`tenant_id`；多端只同步同一 principal 的视图；`viewer_access` 随投影下发」（L594）。
- 接口：「kiana-host / desktop | 启动时注册 client、通过 env/FD 或 0600 文件拿 token；禁止在 RPC body 里传 principal/tenant/owner；断线重连重新校验 client 撤销状态」（L604）。
- P3：「真实入口 E2E：TUI/desktop/headless 各自 token，互相不能审批」（L629）。
- T10：「TUI token 调 daemon 的 administer 接口；desktop token 冒充 headless 的 principal；请求体伪造 principal_id | 全部 401/NotFound；请求体 principal 被忽略；未注册/已撤销 client 路由前拒绝」（L650）。
- M8：「A 在 TUI 创建、desktop 继续同一 Work；B 尝试继续 | A 成功 100%；B 0%」（L669）。
- R9：「UI 明示当前可见性；首次共享引导」（L689）。
- R14：「多设备「同一个助手」未解决：v1 每台机器一个 install principal……v1 明示 local-only」（L694）。
- R1：「身份层半实现……比没有更危险」；所有入口共用同一 `Authorizer`，每条写路径必须有负向测试（L681）。

### 4.5 需要推送给客户端的事件/快照字段

- **无推送事件定义**；多端同步归 03（L23），本模块只保证授权事实一致。
- 投影必须带：`WorkScopeHeader{work_id, work_uid, owner_conversation_id, owner_principal_id, tenant_id, viewer_access, detached, created_by}`（L467-476）；`ViewerAccess` 三档（L478）。
- 授权事实：`AccessDecision`（是否允许、有效 capability）；拒绝原因不进客户端（D5 L178）。
- 审批记录：`principal_id`、`client_id`、`credential_id`、`actor_chain` 以及原审批字段（L484-492）。
- 可见性：`visibility` 与两阶段事件 `intent`/`committed`（D5 L178）。
- 身份事件日志字段（模块 D10）：`seq`、`tenant_id`、`kind`、`actor_principal_id`、`subject_principal_id?`、`work_uid?`、`payload_hash`、`prev_hash`、`mac`、`created_at_ms`（D10 L232-241，摘其要点）。
- client 状态：`client_id/kind/revoked_at_ms`；客户端应把「已撤销」当作需重新认证/退出的信号（D7 L201、L604）。

### 4.6 与其他模块的 UI 矛盾或空白

- **显示口径自相矛盾**：D2 要求 UI 显示可见性（L148），D11 要求默认不暴露 tenant/principal（L248）。需要明确「显示可见性标签和角色，不显示原始 id」的规则（跨模块 C6）。
- **无推送/多端快照契约**：多端同步被推给 03（L23），但 03 不在本轮五模块内；30/31 的 session/焦点/快照协议仍未定义（跨模块 G1）。
- **未授权查询与审计**：统一 NotFound（D5 L178）与 21 的 `access.recorded`（21 L253）冲突点未裁决（跨模块 C2）。
- **能力映射缺 21/22/23/25 的动作**：24 定义了 `Action` 集合与「每条写路径显式映射 action」（R1 L681），但审计查询、gate 记录、集成 retry、storage migrate/restore 等动作没有映射表（跨模块 C5）。
- **v1 多设备限制**：R14 明确每台机器一个 install principal；30/31 若把「TUI 与 Desktop 是两个设备」当作同一助手，会与 v1 冲突（L694，跨模块 C10）。
- **Desktop client 存在但桌面程序不存在**：L604 定义了 kiana-host/desktop 的 token 与 RPC 约束，但当前仓库没有 desktop 目录；30/31 需要从零建立（与任务背景一致，属工程现状而非模块矛盾）。
- **账号合并/解绑的 UI**：D3 定义 409、双方认证、alias，但没有界面入口与确认流程。

---

## 5. 模块 25：data-lifecycle

### 5.1 用户可见对象

| 对象 | 字段 | 状态/取值 | 生命周期 |
|---|---|---|---|
| `StoreStamp` / `StampsFile` | `kind`、`version`、`state`、`updated_at_ms`；文件 `format="kiana.stamps.v1"`、`epoch_id`、`previous_epoch?`、`stores`、`last_plan?`、`hash`（L763-777） | `StoreState: Active \| Migrating \| Dirty`（D8；L766） | `Active → Migrating → Active \| Dirty`；`Dirty` 显式，不是隐式版本不匹配（D8） |
| `MigrationPlan` / `MigrationStep` / `MigrationJournalLine` | `plan_id`、`from_epoch`、`to_epoch`、`steps[]`、`preconditions[]`、`estimated_total_bytes`、`compensation`；step：`step_id`、`store`、`from_version`、`to_version`、`strategy`、`backup_required`、`estimated_bytes`、`idempotency_key`；journal：`seq`、`plan_id`、`step_id?`、`event`、`at_ms`、`details`、`prev_hash`、`hash`（L779-814） | `CompensationPolicy: ForwardFixOnly \| RestoreSnapshot{backup_ref}`；`JournalEvent: Started \| StepDone \| StepFailed \| Skipped \| Finished \| Aborted`（L800-809） | plan 只读；apply 重验 plan hash；每步幂等；失败留 Dirty 可 resume；回滚只能从 apply 前快照整体恢复（D2 L207-254） |
| `RetentionStamp` / `LegalHold` / `RetentionEvent` | `retain_until?`、`hold?`、`basis`；hold：`authority`、`reason`、`scope`、`created_at_ms`、`review_at_ms`；event：`seq`、`target`、`kind`、`actor`、`at_ms`（L822-853） | `RetentionEventKind: SetRetainUntil \| ExtendRetainUntil \| SetHold \| ReleaseHold \| RequestDelete \| Marked \| Collected \| Tombstoned`（L836-845）；`retain_until` 只能延长，缩短需 RequestDelete（D5 L370-435） | 事件按序应用得到有效状态；hold 阻断一切 GC；ReleaseHold 需 authority + reason + release_at |
| `Tombstone` | `target`、`digest?`、`deleted_at_ms`、`reason_code`、`request_id?`（L889-895） | 保留 tombstone；可用 `explain_acceptance` 解释 | 删除后长期保留（默认 10 年，D5） |
| `GcPlan` / `GcCandidate` | `plan_id`、`roots[]`、`candidates[]`、`pinned[]`、`estimated_bytes`、`watermark`；candidate：`target`、`reason`、`marked_at_ms`、`grace_until_ms`（L873-887） | `GcReason: RetentionExpired \| Unreferenced \| OrphanedTemp` | 三阶段 mark → grace（默认 24h） → collect；从 PinRoot 求闭包（D5） |
| `QuotaPolicy` / `Watermark` / `QuotaDecision` | `soft_pct=85`、`high_pct=92`、`critical_pct=97`、`min_free_bytes`、`reserve_bytes`、`stores`；decision：`allow`、`slowdown?`、`refuse?`（L901-928） | `Watermark: Normal \| Soft \| High \| Critical`（L916）；`QuotaError::QuotaExceeded{store, watermark, available}`（D6 L437-483） | 写前准入；critical 拒绝关键写（Work/验收/证据/迁移 journal/meta/config/owner lock），绝不丢弃（D6 L450 附近） |
| `BackupManifest` / `BackupObject` / `VerifyReport` | `format="kiana.backup.v1"`、`root_id`、`epoch_id`、`created_at_ms`、`binary_version`、`objects[]`、`excluded[]`、`contains_credentials`、`contains_personal_data`、`chain_prev`、`total_hash`；object：path/store/kind/size/sha256/store_version；verify：`ok`、`objects_checked`、`bytes_checked`、`issues[]`、`checked_at_ms`（L934-963） | 备份一致性在 MetaLock 下；quiesce 超时失败，不静默跳过（D4） | 7 daily + 4 weekly + migration snapshots；每周 restore drill；未验证备份拒绝 restore（D4） |
| `RepairRecord` | `id`、`store`、`action`（Rebuild/Restore/Quarantine/Manual）、`detected_at`、`repaired_at`、`backup_ref?`、`loss?`（L503） | `LossEstimate` 说明丢了什么 | 修复只发生在 `--repair` 或显式恢复；读路径不自动修（D7 L504-506） |
| 错误类型 | `SchemaError::{NewerThanKnown, UnknownEpoch, MissingMigration, VersionDrift}`、`StorageError::{Corrupt, DurabilityFailure, MigrationInProgress, ReadOnlyDegraded, Unsupported}`、`QuotaError::QuotaExceeded`、`BackupError::{VerifyFailed, Unverified, EpochIncompatible}`、`GcError::{Pinned, HoldActive, GraceNotElapsed}`（L1019） | 全部 typed，不吞 | 拒绝写必须带 store、watermark/version、available、policy、可操作建议（L1020） |

### 5.2 用户可执行的操作

| 操作 | 语义 | 前置条件 | 并发/冲突 | 确认 |
|---|---|---|---|---|
| `storage status` | 状态/最后迁移/hold 计数/配额（L983；D2、D5） | 本地 root | 只读 | 无 |
| `storage doctor [--all] [--repair] [--yes]` | 统一诊断；输出稳定 JSON 供测试与 UI；`--repair` 才修（D7 L504） | doctor 只读；repair 需逐项确认或 `--yes` | 读路径不自动修（L506） | **每类修复动作显式确认**（L504） |
| `storage verify [--deep]` | 校验；深度校验 checksums/SQLite integrity（D7 L485-533） | 本地 root | 只读 | 无 |
| `storage migrate --plan\|--apply\|--resume\|--abort` | 计划/应用/续跑/中止（L983-995） | `--plan` 显示预计耗时与空间区间；`--apply` 重验 plan hash；epoch 兼容 | 写屏障 MetaLock；迁移中禁止 GC/compact/新备份/新写会话/插件写（D2） | **预计耗时/空间超过 30 秒或 1 GiB 要求交互确认**（D2 L242）；取消 = 停在可续跑点，不是回滚（L242） |
| `storage backup --scope session\|work\|root [--include-credentials]` | 一致性备份（D4） | MetaLock + quiesce；quiesce 默认上限 2 秒（L354） | 迁移/备份互斥；备份中 UI 显示「备份中」（L354） | `--include-credentials` 需显式并警告（D10） |
| `storage restore --backup <dir> --verify-only\|--apply [--keep-credentials]` | 先验证再恢复；离线执行（D4 L324-331） | 无 writer；epoch 兼容；备份已验证（否则 `--force-unverified`） | 当前 root 改名 `quarantine-<ts>`；失败删新 root、改回（D4） | apply 前确认；绝不静默覆盖（L356） |
| `storage gc --dry-run\|--apply` | 标记→宽限→收集（D5） | 不在迁移/备份中；pin/hold 检查 | 三阶段；共享对象只减引用 | `--apply` 确认（推导；模块只给 dry-run/apply） |
| `storage compact` | 压缩（D6） | 不在迁移/备份中；预算 | 分批、重读水位 | 无 |
| `storage retention list\|set\|hold\|release\|delete` | 保留/法律 hold/删除请求（D5） | hold 时 RequestDelete 拒绝并显示 authority/reason/review_at；ReleaseHold 需 authority + reason | 追加事件，按序应用 | 删除/释放 hold 需确认（推导） |
| `explain_acceptance(work_uid)` | 解释验收证据是否还在：digest、删除时间、request id、reason code、hold 是否保留内容、backup ref（D5 L391-407） | 验收记录存在 | 只读；永不返回已删除内容 | 无 |

**已明确不提供的操作**：反向数据转换回滚（只能快照整体恢复）、把损坏当空、读路径自动修、物理「安全擦除」承诺（D5、D7）；迁移/GC/备份在迁移中并发执行（D2）。

### 5.3 前台必须遵守的硬规则

1. **权威存储不猜版本。** supported epoch → 打开；旧版有迁移 → 要求 migrate，普通会话拒绝写；更新/未知 → 权威 `Refuse`、派生 `Rebuild`、配置 `ReadOnly`；权威永不「先读读看」（D1 L155-205）。
2. **迁移确认阈值。**「`--plan` 必须给出预计耗时与空间的区间；超过阈值（默认 30 秒或 1 GiB）要求交互确认；迁移在后台进度可见，用户可取消到「可续跑点」，取消不是回滚」（D2 L242）。
3. **备份时 UI 状态。**「UI 显示「备份中」；单次 quiesce 上限（默认 2 秒，可配置），超时则备份失败并提示「稍后重试」，不静默跳过对象」（D4 L354）。
4. **恢复不静默覆盖。** 当前 root 改名 quarantine；`restore --diff` 输出差异；绝不静默覆盖（D4 L356）。
5. **损坏不当空。** 所有 `load`/`open` 必须区分 `NotFound`（合法空）与 `Corrupt`（typed error）；`AgentWriteLedger::load` 目前静默返回空账本是 P0 级缺陷（D7 L502）。
6. **doctor 稳定 JSON 供 UI。**「输出稳定 JSON（`kiana-json`）供测试与 UI；`doctor` 只读，`--repair` 才修，且每类修复动作都要显式确认或 `--yes`」（D7 L504）。
7. **修复必须说明损失。** `storage status` 与 doctor 必须显示「丢了什么、从哪恢复、不可恢复的是什么」（D7 L503）。
8. **hold 阻断删除。** RequestDelete 遇 hold 必须拒绝并显示 authority/reason/review_at；ReleaseHold 需 authority + reason；GC 从 pin roots 求闭包，hash 字符串不是 root（D5 L370-435）。
9. **临界水位不丢关键数据。** 退化顺序从 derived/缓存 → 可再生旧数据 → 用户可选旧数据（提示并记录） → critical 只拒绝写，绝不丢弃 Work/验收/证据/journal/meta/config/lock（D6 L437-483）。
10. **凭据默认不进备份。** 排除 `auth.json`、`mcp-auth.json`、`*.lock`、socket/临时文件、`meta/quarantine/`；manifest 的 `excluded[]` 记录原因；`--include-credentials` 显式且警告；状态只显示存在/大小，不打印凭据（D10 L635-672）。
11. **删除有顺序。** 派生数据 → 外部副作用（标记不回滚） → 引用记录 → 被引用对象 → tombstone；每步写 `DeletionRecord`；悬挂引用不自动修复/删除；读侧显示 `Missing { since }`（D3 L256-306）。
12. **长操作可取消但留痕。** 所有长操作接受 `CancellationToken`；取消后留下可续跑 journal 状态，不得留下「看起来成功」的半成品（L1021）；从 daemon 触发时在会话所属 `LocalSet` 上执行，不把 `!Send` 状态丢到多线程（L606）。
13. **JSON 与退出码。** `meta/`、备份 manifest、报告、`storage doctor --json` 走 `kiana-json`（L607）；退出码 `0/2/3/4/5`，其中 `3` 表示需要人工干预（Dirty、悬挂不可修复、hold 阻止删除、备份未验证）（L608）。
14. **拒绝写必须可行动。** 任何拒绝写都带 `store`、`watermark`/`version`、`available`、`policy` 与可操作建议，不允许只返回 `io::Error`（L1020）。

### 5.4 模块已写的 TUI/desktop/interactive 落地条目

- 「迁移在后台进度可见，用户可取消到「可续跑点」，取消不是回滚」（D2 L242）。
- 「UI 显示「备份中」」（D4 L354）。
- 「输出稳定 JSON（`kiana-json`）供测试与 UI；`doctor` 只读，`--repair` 才修，且每类修复动作都要显式确认或 `--yes`」（D7 L504）。
- 「若从 daemon 触发，在会话所属 `tokio::task::LocalSet` 上执行，不把 `!Send` 状态丢到多线程」（D9 L606）。
- 「所有命令输出稳定 JSON（可选人类可读）；事件写入 `storage` 审计流：`MigrationStarted/Finished/Failed`、`QuotaWatermark`、`WriteRefused`、`GcMarked/Collected`、`RestoreStarted/Finished`、`VerifyResult`、`Tombstoned`、`HoldReviewOverdue`」（D9 L609）。
- CLI 全套：`storage status|doctor|verify|migrate|backup|restore|gc|compact|retention`（L983-995）。
- 明确没有写 TUI/desktop 布局或交互。

### 5.5 需要推送给客户端的事件/快照字段

- **无推送协议**；事件写入 storage 审计流（L609）。
- `StorageEvent`：`root_id`、`seq`、`at_ms`、`store`、`reason_code`；落盘走 kiana-json（L1018）。
- 观测事件：`MigrationStarted/Finished/Failed`、`QuotaWatermark`、`WriteRefused`、`GcMarked/Collected`、`RestoreStarted/Finished`、`VerifyResult`、`Tombstoned`、`HoldReviewOverdue`（L609）。
- 迁移进度：`plan_id`、`step_id`、`event`、`at_ms`、`estimated_total_bytes`、`estimated_bytes`、`steps[]`（L779-814）。
- 配额：`Watermark`、`QuotaDecision{allow, slowdown, refuse}`、`QuotaExceeded{store, watermark, available, policy}`（L916-928、L1019-1020）。
- 备份/恢复：`BackupManifest`、`VerifyReport`、`RestoreRecord`（模块 D4；结构 L934-963）。
- 修复：`RepairRecord` 与 `LossEstimate`（L503）。
- hold：`LegalHold{authority, reason, scope, created_at_ms, review_at_ms}`；`storage status` 显示 hold 数量/最旧/即将 review（D5）。

### 5.6 与其他模块的 UI 矛盾或空白

- **没有 UI 面**：25 只给 CLI；迁移确认（L242）、备份中（L354）、doctor 修复确认（L504）都要求交互，但没有界面契约（跨模块 C4/G4）。
- **身份/能力不匹配**：migrate/restore/gc/retention 是安装级高危操作，24 的 `administer` 是 Work 级能力；谁能点、是否要求二次认证，空白（跨模块 C5）。
- **CLI 退出码是事实上的 UI 语义**：`3` 表示需要人工干预（L608），但桌面端如何呈现「需要人工」没有映射（跨模块 C13）。
- **无推送**：迁移进度「后台进度可见」（L242）但没有进度事件 schema 之外的客户端协议（跨模块 G1/G10）。
- **desktop host 可能触发 storage**：L603 允许 daemon/desktop host 在不依赖 `kiana-coding-agent` 时执行 `status/verify/backup`，这会触发「是否新建 `kiana-storage` crate」的条件；30/31 不应假定额外 crate 已存在。
- **备份的「已删除数据不复活」**：D10 要求把删除记录进备份索引，但 UI 没有解释入口；`explain_acceptance` 是唯一的用户解释路径（D5）。

---

## 6. 跨模块汇总：矛盾（C）与空白（G）

### 6.1 矛盾或未裁决点

| 编号 | 矛盾 | 证据 |
|---|---|---|
| C1 | **推送/订阅缺失**：21 只给请求-响应查询；23/24/25 只把事件写各自账本/审计流；22 只给记录。没有任何「哪些客户端可订阅哪些事件、如何脱敏、如何断点续传」的契约。 | 21 L551、L561；23 L529；24 L23；25 L609、L1018 |
| C2 | **未授权查询是否记审计**：24 要求统一 `NotFound` 且拒绝原因只进诊断日志；21 要求查询本身写 `access.recorded`。未授权查询的记录规则未定，存在「记录即泄露存在性」的风险。 | 24 D5 L178；21 D13 L253、L561 |
| C3 | **状态词表无统一映射**：`IntegrityLevel`（21）、`GateStatus`+派生（22）、`CompositionState`（23）、`Visibility`/`Capability`（24）、`StoreState`/`Watermark`（25）各自为政，30/31 没有展示字典。 | 21 L474-482；22 L408、D9 L187；23 L228；24 L145、L190；25 L766、L916 |
| C4 | **确认/高危动作模型不统一**：25 迁移阈值确认、repair 逐项确认；24 transfer 需目标接受/break-glass、高危只认 administer；23 落地另行审批；21 敏感查询 C0；22 无确认。没有统一的确认组件契约（按钮、二次确认、超时、审计）。 | 25 L242、L504；24 L170、L190；23 L196、L560；21 L253；22 全篇无 |
| C5 | **能力映射缺口**：24 要求每条写路径显式映射 `Action`，但 21 的查询/导出/replay、22 的 gate 记录、23 的 retry/落地、25 的 migrate/restore/gc 都没有映射到 `read/control/administer`。 | 24 D6 L190、R1 L681；21 L684；23 L558；25 L983-995 |
| C6 | **身份显示口径冲突**：24 D2 要求 UI 明示可见性，D11 要求默认不暴露 tenant/principal；21 要显示 actor/verifier；23 要显示归属。需要「显示角色/可见性，不显示原始 id」的统一规则。 | 24 L148、L248；21 L377-395；23 L436-452 |
| C7 | **「绿」的语义分裂**：22 本地只能 UNVERIFIED、PASS 只来自 CI；23 `Clean` 只能写「no known conflict」；21 断链只能 degraded；25 未验证备份拒绝恢复。UI 不能用同一个「通过」样式覆盖这些状态。 | 22 D9 L187；23 D8 L220；21 D14 L264；25 D4 |
| C8 | **取消语义按对象不同**：23 取消不发候选/不写 composed；25 取消停在可续跑点；24 transfer 先中止 Run（10s）；21 replay 不改 live。UI 不能用单一「停止」按钮。 | 23 L196；25 L242、L1021；24 L167；21 D13 L255 |
| C9 | **事件注册表不覆盖兄弟模块**：21 D5 封闭注册表不含 `IntegrationEvent`、`StorageEvent`、identity 事件；它们是否进审计、是否用 `x-<vendor>.<name>`、是否出现在统一时间线，未裁决。 | 21 D5 L185-189；23 L529-541；25 L1018；24 D10 |
| C10 | **多设备假设冲突**：24 R14 明确 v1 每台机器一个 install principal，多设备「同一助手」未解决；30/31 若按桌面+TUI 跨设备连续设计会违反 v1。 | 24 R14 L694；24 L594 |
| C11 | **TUI 是发布门证据但没有 TUI 规格**：22 要求 E2E 覆盖 TUI/RPC 且能力台账列 TUI 入口；21 明确不做 UI；23/25 只给命令名；30 必须在无上游交互规格下自定，同时满足 22/24 的证据与身份要求。 | 22 L207、L456；21 L40；23 L558；25 L983-995 |
| C12 | **组合验收状态的数据源**：23 只写到 `composed`，accepted/rejected 由 16 写；但 23 的 `status` 要显示验收状态，跨模块字段与查询接口未对齐。 | 23 L228、L558、D8 L214 |
| C13 | **CLI 退出码 vs UI 语义**：25 的 `3`（需要人工干预）、`4`（配额）、`5`（版本不兼容）是 CLI 约定；30/31 需要把它们翻译成用户可行动的界面状态，但无映射表。 | 25 L608、L994-995 |
| C14 | **「备份中/迁移中」的全局互斥与用户提示**：25 要求备份时显示「备份中」、迁移时后台进度可见；但同时禁止迁移中 GC/新备份/新写会话。UI 如何表达「暂时不可写/不可备份」未定义。 | 25 L354、D2、D6 |

### 6.2 空白（需要在 30/31 设计中补的契约）

| 编号 | 空白 | 影响 |
|---|---|---|
| G1 | **客户端快照/增量协议**：五模块都只给查询或账本事件，没有 `snapshot_seq/hash + delta + resubscribe` 契约；03 只管多端视图同步，且不在本轮。 | TUI/Desktop 的实时性、断线重连、事件顺序无法保证 |
| G2 | **统一查询 API 门面**：21 `AuditStore`、22 gate ledger、23 integration status、24 authorizer、25 storage doctor 各自独立；桌面端要分别接。 | 客户端集成成本、权限重复实现 |
| G3 | **状态/词表/颜色的展示字典**：见 C3；还需要「Unknown/Unverified/Degraded/Blocked/Stale/Expired」的中文文案与图标规则。 | 不同端显示不一致，用户误读为通过 |
| G4 | **确认组件契约**：哪些动作需要二次确认、确认文案、超时、取消、审计记录字段；见 C4。 | 高危操作可能一键执行或反复打扰 |
| G5 | **推送脱敏与可见性**：事件流里 actor/owner/evidence/tenant 字段如何按查看者裁剪；24 D5 的 NotFound 与 21 的审计可见性如何共同作用。 | 推送通道成为新的泄露面 |
| G6 | **分页/虚拟化契约**：只有 21 定义了 keyset 游标（默认 50/最大 200）；23 的冲突/归属列表、24 的 Work 列表、25 的 GC 候选列表都没有分页契约。 | 大 Work/大仓库下 UI 卡死或漏项 |
| G7 | **文案字典**：「no known conflict」「no known conflict 的原因列表」「degraded」「unverified」「self-attested」「standalone vs composite」等必须原样出现还是可翻译，未定义。 | 违反 21/23 的措辞约束 |
| G8 | **locator 展示契约**：23 的 `path:line` + blob OID、21 的 evidence_id/version/digest、25 的 backup_ref，如何在 TUI/Desktop 中可点击/可复制，未定义。 | 取证与排障体验断裂 |
| G9 | **错误呈现契约**：21/22/23/24/25 都定义了 typed error（尤其 25 L1019），但没有 UI 错误分类、重试建议、诊断详情开关。 | 用户看到原始错误或丢失可行动信息 |
| G10 | **长操作进度/取消契约**：25 迁移/备份/恢复/GC 有进度与取消；23 集成有 cancel；22 评测可能很长；没有统一的 progress/cancel 组件与状态机。 | 用户无法判断「还在跑」还是「卡死」 |
| G11 | **通知/收件箱契约**：`expires_at`（22）、`invalidated_by`（22）、`QuotaWatermark`/`HoldReviewOverdue`（25）、`SupersededByOwnerTransfer`（24）、`NeedsManualReconciliation`（21）都需要主动告知，但没有通知模型（模块 04/19 负责，非本轮）。 | 关键状态变化被淹没 |
| G12 | **跨设备连续**：24 R14 的 v1 限制与 22 M8「TUI 创建、desktop 继续」只在同机同一 install 下可行；跨机器需要账号服务，未实现。 | 产品承诺与实现不一致 |

### 6.3 对 30/31 的直接设计输入（由以上提取推导，非模块原决策）

1. **数据来源**：所有面板只读服务端查询/命令结果；禁止直接读 `main.jsonl`、`kiana.work_records`、证据文件、CAS 目录（21 L561、L551）。
2. **客户端身份**：TUI 与 Desktop 各自注册 client、各自 token，经 env/FD 或 0600 文件注入；RPC body 不得携带 principal/tenant/owner/capability（24 D7 L201、L604）。Desktop 的 Tauri 依赖放在独立 workspace，根 workspace 不引入（任务约束）。
3. **按钮显隐**：只用服务端下发的 capability 标志；点击后仍以服务端拒绝为准；未授权显示 NotFound 语义（24 D6 L190、D5 L178）。
4. **可见性**：创建/分享处必须显示「private/tenant」与当前角色；不显示原始 tenant/principal id（24 L148、L248）。
5. **状态词汇**：为 `Unverified/EntryVerified/GateCertified/Stale`、`Pass/Fail/Unverified/Blocked` + `STALE/BLOCKED/EXPIRED`、`CompositionState`、`StoreState/Watermark`、`IntegrityLevel` 建统一 badge；禁止把 UNVERIFIED/Unknown/Degraded 渲染成绿色通过（22 D9 L187、23 D8 L220、21 L47）。
6. **验收边界**：Work 的 accepted 只来自 acceptance-gate；组合页面必须同时显示 `standalone_accepted` 与 `composite_accepted`，且文案写「no known conflict」（23 D5 L174、D8 L220、22 L19）。
7. **确认矩阵**：迁移超 30 秒/1 GiB、restore apply、GC apply、hold release、transfer、敏感审计查询、执行 replay 均按高危处理；具体确认字段需在 30/31 中定义并记录到审计（25 L242、L504；24 L170、L190；21 L253）。
8. **取消矩阵**：集成取消 → 无候选；迁移/备份/GC 取消 → 可续跑；transfer → 先停 Run；replay → 无副作用。UI 不得共用一个「取消即回滚」的承诺（23 L196、25 L242、24 L167、21 D13）。
9. **分页**：审计查询用不透明 `next_cursor`（默认 50、最大 200，禁止 offset）；其他列表也需要 keyset 或等价增量契约（21 L434-450、D13 L253）。
10. **错误**：服务端 typed error 必须映射为可行动文案；25 的写拒绝必须带 store/水位/可用空间/策略；doctor/verify/repair 要显示「丢了什么、从哪恢复、不可恢复什么」（25 L1020、L503）。
11. **本地 vs CI**：本地 gate 结果一律显示 UNVERIFIED；只有 CI certification 才能显示 PASS；STALE/BLOCKED/EXPIRED 必须显示派生原因（22 D9 L187）。
12. **审计**：审计时间线显示 `order=Unknown` 的显式提示、gap/unknown/truncated 计数；导出断链显示 degraded 且不允许假装干净（21 L47、D4 L177-181、D14 L264）。
13. **推送给 30/31 的额外工作**：G1 的快照/增量协议必须自建；在上游未定义前，建议先做「查询 + 低频轮询 + 本地游标」，并在设计中标注为临时方案（这是推导，不是模块决策）。
14. **测试义务**：30/31 必须进入 22 的 `EntryPoint{kind:Tui|Rpc}` 与 G4 E2E；TUI/desktop 各自 token 的越权用例必须为 0（22 L456、L207；24 T10 L650、M1 L662）。

---

## 7. 证据、限制与未核实项

- 本文件所有引用均来自实际打开的五个模块文件；未使用外部资料，未引用任何未打开的文献或数字。
- 行号是当前文件的行号；模块文件若被修改，引用需重新核对。
- 以下内容在模块中是「风险/建议」而非决策，30/31 不应把它们当作硬契约：24 R13 的「敏感操作二次确认」（L693）、24 R9 的首次共享引导（L689）、25 的 `--apply`/`gc apply` 确认形态（模块只给命令，未给确认细节）。
- 以下内容模块未定义，本文标为推导：所有「按钮语义」、确认矩阵的具体字段、推送协议、状态 badge 词表、TUI/Desktop 布局。
- `unverified` 标注：23 的 `IntegrationEvent` 是否属于 21 审计注册表、25 的 `StorageEvent` 是否进入统一时间线、24 的 identity 事件是否被 21 消费，均无明文裁决；本文按「未裁决」处理（C9）。
