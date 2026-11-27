# Work 设计模块 11–15 交互面契约（TUI / 桌面端设计输入）

> 范围：`11-budget-governor.md`（1108 行）、`12-context-compiler.md`（784 行）、`13-fact-version-graph.md`（940 行）、`14-workspace-environment.md`（1135 行）、`15-receipt-evidence.md`（1018 行）。五个文件均已分段读完；下文行号均指这五个文件的当前版本。
>
> 引用格式：`11 D7 L319` 表示模块 11 的 D7 决策、第 319 行；没有 D 编号的接口表/结构体条目直接写 `11 L846`。行号是当前文件的物理行号，不是设计文档的章节号。
>
> 只写模块原文能支撑的内容。模块没写的 TUI/desktop 规格一律标「空白」；跨模块推断标「建议」；五个模块都使用 Rust 风格伪代码，最终 wire schema 没有一个模块定义，凡涉及字段名一律标 `unverified`。

**仓库硬约束（适用于后续 TUI/Desktop 实现，不是五个模块的设计内容）**：主程序单线程 `LocalSet`（13 D9、15 L808）；取消用 `CancellationToken` 沿调用链传递（11 D7、12 D11、13 D9、14 D13、15 L808）；落盘/协议/模型 JSON 走 `kiana-json`（11 D12 L493、13 D15/D16、14 D16、15 D5 L236）；不升级依赖；新增依赖需同步 `ARCHITECTURE.md` 附录 A；`tauri` 依赖不进根 workspace。

## 0. 五个模块在交互面上的角色（先给结论）

| 模块 | 一句话职责 | 用户可见的核心对象 | 模块里已有的交互落点 | 前台对它的硬依赖 |
|---|---|---|---|---|
| 11 budget-governor | 决定「还能不能花钱、花到哪里、为什么停」 | 预算信封树、预留、`BudgetBlocked`、预测、降级级别、追加预算请求 | `/work budget`、`/work status`、`kiana doctor --budget`、三事件（L926-L927） | 不能把预测当上限；停预算不能说成完成；必须显示在途上界与负剩余 |
| 12 context-compiler | 决定「模型这一轮能看到什么」 | 四态 scope、`ContextRevision`、`CompileReport`、`WorkerReceipt`、`EvidenceHandle`、breaker | RPC/print/interactive 统一走编译器（L592）、telemetry 报告（L588） | 不能旁路构造请求；FocusRequired 必须显式选 Work；不能静默截断 |
| 13 fact-version-graph | 决定「现在什么是真的、哪些结论要复核」 | 事实版本、三态事实、`UnknownReason`、决策七态、`NeedsReview`、冲突、准入报告 | 无 CLI；接口表规定 UI 可用的 wire（L643）与事件语义（L661-L663） | Unknown 必须可见；不能把 confidence 当 Current；高风险管理动作要确认 |
| 14 workspace-environment | 决定「在哪个工作区/环境上执行、版本是什么」 | `RevisionStamp`、root 列表、coverage、隔离级别、租约、环境身份、密钥占位、变更事件 | 多处「UI 展示/UI 标注」（L243、L277、L376、L978、L983） | 版本不能用 `+dirty`；变更事件只是提示；密钥永不显示明文 |
| 15 receipt-evidence | 决定「做了什么、证据在哪、能不能信」 | 回执、证据 manifest/record、三态 verdict、保留状态、导出/GC | `/work receipt`、`/work evidence read|export|gc`、RPC 同名、doctor（L863） | 回执不是验收；UI 只显示四个主态；展示默认脱敏 |

**总体判断（五条）**

1. 这五个模块给出的是「对象 + 状态机 + 红线」，不是界面规格。除了 11 和 15 有明确命令名，12 只规定「RPC/print/interactive 不得旁路」，13 和 14 没有任何用户命令；五个模块都没有组件、页面、布局、快捷键、桌面端或 IPC 规格。
2. 五个模块各自定义了权威源：预算账本在 11，上下文编译在 12，事实图在 13，工作区/环境在 14，证据与回执在 15。前台不能从日志或模型文本反推这些状态。
3. 五个模块之间的对象有重叠但不相等：12 的 `WorkerReceipt` 不是 15 的 `Receipt`；12 的 `EvidenceHandle` 不是 15 的 `Locator`；14 的 `RevisionStamp` 不是 15 的 `WorkspaceFingerprint`；13 的 fact 与 15 的 `facts` 段是两套账。详见 §6。
4. 所有模块都强调「事件是提示、边界要核验」（13 D6、14 D12、15 D6）；因此前台不能把事件流当作唯一数据源，关键面板打开时必须拉一次权威快照。
5. 五个模块都没有定义客户端事件信封、快照版本号、分页、错误文案表或审批中心。TUI/Desktop 需要在这些空白上做产品决策，而不是从模块里「找规格」。

## 1. 模块 11 budget-governor

### 1.1 用户可见对象

**钱与价格**

- `MicroUsd(i64)`：整数微美元，是唯一跨模型硬闸；token 只作同模型节流（11 D1 L115、L121）。UI 需要能显示负数：结算可能超过上限，`settled > limit` 时显示负剩余，负剩余阻止新派发并触发 `ReservationBreach`（11 D7 L323）。
- `Unpriced`：模型没有价格时不得当作 0 价放行；`PriceBook` 带 `price_version`；provider 返回 `Unpriced` 时进入 `BudgetBlocked` 的 `UnpricedModel` 原因（11 D1 L117、L118；D12 L494）。
- 金额展示口径（USD/微美元换算、四舍五入、负号、货币符号）模块未定义——空白。

**预算信封树**

- `Envelope { id, parent, scope, limits, allocation, criticality, policy, created_at_ms }`（11 L644-L651）。`scope` 覆盖 `Tenant/User/Work/Run/PlanNode/Worker/Purpose/System`（11 L653-L663）。
- 层级：tenant → user → Work → Run → plan-node → Worker/Sub-PM；另按用途（Plan/Execute/Verify/Recheck/Compact/Patrol/Extract）分账（11 D2 L147；L665）。`effective_remaining` 取祖先链与自身的最紧剩余；PM 只能在 Work 内调配；子分配之和可超配（11 D2 L148-L155）。
- `allocation` 是建议值，可被兄弟合计超过；真正硬闸是 `limits`（11 L648-L649；D2 L154）。
- `criticality`：`Acceptance > Execute > Explore > Patrol`；租户超配时先拒绝/延后低关键性，不抢占在途（11 D11 L464）。
- UI 需要能展示「这个 Worker 的剩余受哪几个祖先信封约束」；模块没有定义这个视图——空白（数据可从 `ancestor_path` 推）。

**预留与在途**

- `Reservation { id, dispatch_id, attempt_index, envelope, ancestor_path, purpose, estimate, holds, created_at_ms, expires_at_ms, state }`（11 L690-L703）。
- 状态机：`Reserved { expires_at_ms } → InFlight { started_at_ms, last_heartbeat_ms } → Settled { settlement_id } | Released { reason }`（11 L705-L710）。
- TTL 默认 120s；心跳续期；幂等键 `(work_uid, dispatch_id, attempt_index)`；`DispatchPermit` 是 RAII，未 commit 的 Drop 会排队释放（11 D3 L184-L187；L772-L786）。
- 预留按「最坏包络」计算，不是 p50：`CostEstimate` 含 `input_tokens_upper`、`max_output_tokens`、`cold_cache`、`price_version`、`worst_case`、`p50/p90`、`safety_margin_ratio`（默认 0.10）（11 L675-L689；D5 L248-L250）。
- UI 的「在途」不是单一数字：按信封/用途/Worker 聚合，且必须能显示 `bounded_overrun_upper = Σ(inflight reservations)`（11 D7 L322）。

**阻塞对象**

- `BudgetBlocked { scope, entity_id, dimension, limit, used, outstanding, window, reason, retry_after_ms, actions }`（11 L745-L757）。
- `reason`：`InsufficientRemaining / HardCap / ProviderCap / QuotaExhausted / UnpricedModel / CircuitOpen`（11 D12 L494）。
- `actions`：`TopUpTemporary / TopUpPermanent / AcceptPartial / Wait`（11 L756；D12 L496）。
- UI 不得只显示「预算不足」；必须展示作用域、维度、上限、已用、在途、时间窗、原因、重试时间和可选动作（11 D12 L494）。

**预测与降级**

- `WorkForecast { p50, p90, cold_start, sample_size, features, confidence }`（11 L805-L812）。Work 创建前与 `/work budget` 展示；默认上限建议 `max(p90, verification_floor)`；用户设更低上限时警告（11 D5 L253）。
- 预测必须明确写「估计，不是上限」；硬闸只认预留（11 D5 L269）。
- 降级级别 0–6：0 停非必要后台/巡逻；1 确定性 masking/裁剪；2 停新 fan-out、降并发；3 收紧 `max_output_tokens`、限付费工具；4 仅在任务边界降模型档；5 只减少额外验收重复；6 硬停新派发（11 D8 L351-L358）。
- 验收预算封存：默认 Work 金额预算的 15%，且不低于一次独立验收 p90 成本的 `verification_floor`；PM/Worker 不能花，降级 0–4 不能动；只有第 5 档可减少重复次数，不能降 Verifier 档位、不能取消首次验收、不能自验（11 D8 L359）。
- 预算连 `verification_floor` 都不够：managed 模式拒绝创建或要求显式「接受可能 Unverified」；personal 模式警告并记 `unverifiable_budget`；预算不足返回 `Unverified`，绝不自动 `Accepted`（11 D8 L360）。

**其他可见对象**

- `BudgetSnapshot` 只读投影：剩余、在途、验收封存、降级级别；不写 Work header（11 L922）。`WorkBudgetSummary` 是 Work 级摘要；`RunBudgetTerminal` 是 Run 终态（11 L840）。
- `BudgetTopUpRequest`：`Temporary`（当前 Run）、`Permanent`（Work 上限）、`AcceptPartial`、`Wait`；超时默认拒绝；PM 只能发起，用户/管理员批准（11 D12 L496）。
- `BurnCircuit`：按分支（Work/Run/节点），信号包括重试比例 > 30%、`loop_guard` 硬阈值、连续 5 次请求/10 分钟无新证据、烧钱速率 > 类别 p95 的 3×、429/5xx 风暴、同一失败码重复；动作是冻结该分支新派发、结算在途、取消排队；冷却 5 分钟起、指数退避到 60 分钟；连续 3 次跳闸后必须人工恢复（11 D9 L391-L392）。
- `DeadlineMillis` 是绝对时间，不是累计维度；`WorkingMillis` 与 `WaitingMillis` 分开（11 D10 L422-L427；D15 L593）。
- 三本账：Work 预算（准入权威）、用户/租户配额（策略执行）、provider 配额（节流/退避，不替代 USD 硬闸）（11 D11 L453-L457）。
- `ModelChoice` 影响价格与缓存重建成本；降模型要算「重建缓存最坏成本」，净节省 ≤ 0 不降（11 D13；D8 L361）。
- `budget_unavailable`：Work 创建后信封创建失败时，Work 仍存在但禁止派发（11 L923）。

### 1.2 用户可执行的操作

| 操作 | 语义 | 前置条件 | 并发/冲突/确认 |
|---|---|---|---|
| 创建 Work 时定预算 | 接受预测默认值（`max(p90, verification_floor)`）或自定义上限 | 已展示 `WorkForecast` 与「估计，不是上限」；低于建议值时警告 | 低于 `verification_floor` 需显式「接受可能 Unverified」（managed 可拒绝）（11 D5 L253；D8 L360） |
| `/work budget` | 查看已花/剩余/在途/验收封存、前三成本驱动、预测 vs 实际、降级级别、熔断、provider 配额差异 | Work 存在；预算快照可读 | 只读；每个阈值警告只报一次（11 D12 L495） |
| `/work status` 增加剩余 | 在 Work 状态里显示预算剩余 | 同上 | 只读；不得双写 Work header 余额（11 L926；D14 L561） |
| `kiana doctor --budget` | 显示价格表版本、unpriced 模型、账本校验、配额读取状态 | 本地配置可读 | 只读；诊断命令（11 L926） |
| 追加预算 | `Temporary` / `Permanent` / `AcceptPartial` / `Wait` | PM 发起；用户/管理员批准；临时追加不得超过父节点剩余（除非父级管理员转账） | 超时默认拒绝；PM 不能自批；所有追加/转移审计（11 D12 L496） |
| 接受部分结果 | 停止新派发，产出部分回执（进展 + 证据定位 + 适用版本 + 未知项），进入终态或等待追加 | 当前分支已因预算停止 | 必须展示固定解释话术；不得说成任务完成（11 D7 L319；D12 L497） |
| 等待额度 | 保持 Work 暂停，等待配额/预算恢复 | `BudgetBlocked.actions` 含 `Wait` | 不做投机性突发；恢复后重新准入（11 D11 L466） |
| 取消在途请求 | 发 `CancellationToken`，中断在途请求 | deadline、租户紧急、用户取消三者之一 | 默认不中断在途；中断后无 usage 的请求按估算结算并标 `unverified`（11 D7 L321） |
| 人工恢复熔断 | 连续 3 次跳闸后人工确认恢复 | 熔断已打开且满足人工恢复条件 | 命令/入口模块未定义——空白（11 D9 L392） |
| 修改预算配置/策略 | 配置默认上限、验收比例、TTL、熔断阈值、降级阈值等 | 配置管理员权限 | 配置变更需版本化；模块未定义 UI 表单——空白（11 L792-L802） |

- 不允许的操作：PM 给自己加预算、绕过审批直接改 Work 上限、用新 Work 规避旧 Work 硬闸。模块只写了「PM 只能发起，用户/管理员批准」，没有写 UI 如何防重复提交或并发审批——空白。
- 追加预算的批准入口在 approval-center（11 D12 L496），本模块不定义审批 UI。

### 1.3 前台必须遵守的硬规则

1. **预测不是上限。** 创建 Work 和 `/work budget` 必须显示「估计，不是上限」；硬闸只认预留（11 D5 L250、L269）。
2. **硬闸在派发前，provider 调用数必须为 0。** `effective_remaining < reservation` 时拒绝派发（11 D7 L317）。
3. **预算停止不等于任务完成。** 固定话术必须包含：不会再有新请求；在途请求仍可能产生费用，上界为 X；当前产物/证据如下；未知项如下；可选动作如下（11 D12 L497）。
4. **不能只显示「预算不足」。** `BudgetBlocked` 必含作用域、实体、维度、上限、已用、在途、时间窗、原因、`retry_after`、可选动作（11 D12 L494）。
5. **必须显示在途上界。** UI 显示 `bounded_overrun_upper`，不承诺「账单绝对 ≤ X」（11 D7 L322）。
6. **负剩余必须可见。** 允许 `settled > limit`；负剩余阻止新派发并告警（11 D7 L323）。
7. **验收封存不可挪用。** 默认 15% 且不低于 `verification_floor`；PM/Worker 不能花；降级 0–4 不能动；第 5 档只能减少重复次数（11 D8 L359）。
8. **预算不足不能自动 Accepted。** 返回 `Unverified`；managed 模式可拒绝创建或要求显式接受可能 Unverified（11 D8 L360）。
9. **追加预算不能 PM 自批。** 超时默认拒绝；临时追加受父节点剩余约束；全部审计（11 D12 L496）。
10. **阈值警告每个只报一次。** `[0.5, 0.8]` 两个阈值各只报一次；不展示 prompt 正文；明确「在途上界」（11 D12 L495；L846）。
11. **Work header 不放余额。** 余额只能来自账本/快照投影，Work 状态仍由 WorkStore 权威（11 D14 L561；L840）。
12. **预算阻塞映射为 Run 状态而非 Work 成功。** 映射为 `awaiting_approval` 或终态 `BudgetExhausted`，不得自动 Accepted（11 L840）。
13. **在途默认不杀。** 只有 deadline、租户紧急、用户取消才取消；其余情况结算在途（11 D7 L321）。
14. **失败/重试/缓存/压缩/巡检都要归属。** 不能把失败尝试算成 0 成本；缓存命中按 provider 口径归属（11 D6 L282-L285）。
15. **配额读取失败 fail-closed。** 拒绝新派发或只给 60s 租约并标 `quota_unverified`；不得静默无限（11 D11 L463）。
16. **关键性不抢占在途。** 租户超配时拒绝/延后低关键性，不取消在途（11 D11 L464）。

### 1.4 模块已写的 TUI/desktop/interactive 落地条目（原文）

- 11 L846（接口表 human-attention/UI 行）：
  > `| human-attention / UI | `BudgetBlocked`、`WorkBudgetSummary`、`/work budget`、警告 | 展示位、通知策略、用户选择 | 每个阈值只报一次；不展示 prompt 正文；明确“在途上界” |`
- 11 L922（阶段 2）：
  > `crates/kiana-session/src/work_context.rs`：增加只读 `BudgetSnapshot` 投影（剩余、在途、验收封存、降级级别），不写 Work header；PM 的上下文里能看到“还能花多少”，但看不到原始 provider 账单。
- 11 L926（阶段 2）：
  > CLI/TUI：`/work budget`、`/work status` 增加剩余；`kiana doctor --budget` 显示价格表版本、unpriced 模型、账本校验、配额读取状态。
- 11 L927（阶段 2）：
  > 事件：先落 `BudgetBlocked`/`UsageSettled`/`DegradationApplied`，UI 消费；telemetry 镜像。
- 11 D12 L495（展示要求）：
  > `/work budget` 展示：已花/剩余/在途预留/验收封存；按用途（执行/验收/压缩/巡检）、模型、Worker 的前三成本驱动；预测 vs 实际；降级级别；熔断状态；provider 配额与本地账单的差异。警告沿用 `[0.5, 0.8]`，每个阈值只报一次。
- 11 D12 L497（解释话术）：
  > 解释话术固定包含：“不会再有新请求发出；已发出的在途请求仍可能产生费用，上界为 X；当前产物/证据如下；未知项如下；可选动作如下。” 禁止把预算停止说成任务完成。

模块没有 desktop、图形组件、布局、通知渠道或审批 UI 规格——空白。

### 1.5 需要推送给客户端的事件/快照字段

**事件信封**：所有预算事件用 `kiana-json` 序列化，带 `schemaVersion`、`work_uid`、`run_id`、时间、金额/token、来源（11 D12 L493）。

**`BudgetEvent` 12 种**（11 L820-L831）：

| 事件 | 关键字段 |
|---|---|
| `EnvelopeCreated` | `schema_version`、`envelope` |
| `BudgetTransferred` | `schema_version`、`transfer` |
| `DispatchReserved` | `schema_version`、`reservation` |
| `ReservationInflight` | `schema_version`、`reservation_id`、`at_ms` |
| `UsageSettled` | `schema_version`、`usage`、`settlement` |
| `ReservationReleased` | `schema_version`、`reservation_id`、`reason` |
| `DegradationApplied` | `schema_version`、`plan`、`actual_savings` |
| `WarningRaised` | `schema_version`、`scope`、`ratio` |
| `BudgetBlocked` | `schema_version`、`blocked` |
| `CircuitOpened` | `schema_version`、`branch`、`signals` |
| `CircuitClosed` | `schema_version`、`branch`、`reason` |
| `ReconciliationRecorded` | `schema_version`、`record` |

**快照/对象字段**：

- `BudgetBlocked`：见 1.1；这是客户端最重要的「为什么停」载荷（11 L745-L757）。
- `UsageRecord`：`attempt_id`、`reservation_id`、`dispatch_id`、`work_uid`、`run_id`、`node_id`、`worker_id`、`purpose`、`retry_index`、`model`、`provider`、`tokenizer_version`、`tokens`、`cost`、`latency_ms`、`waiting_ms`、`failed`、`usage_status`（11 L711-L734）。
- `CostBreakdown`：input/cache_read/cache_write_5m/cache_write_1h/output/tools/total、`source`（ProviderReported/PriceBook/Unpriced）、`price_version`、`rounding_micro_usd`（11 L736-L742）。
- `Reservation` / `ReservationState`：见 1.1；客户端据此画预留生命周期与 TTL（11 L690-L710）。
- `WorkForecast`：`p50`、`p90`、`cold_start`、`sample_size`、`features`、`confidence`（11 L805-L812）。
- `BudgetSnapshot`：剩余、在途、验收封存、降级级别（11 L922）。
- `WorkBudgetSummary` / `RunBudgetTerminal`：Work/Run 级摘要与终态（11 L840）。
- 熔断：`CircuitOpened { branch, signals }`、`CircuitClosed { branch, reason }`；连续 3 次跳闸需人工恢复（11 D9 L392）。
- 对账：`ReconciliationRecorded { record }`；偏差超过金额 5% 或 $1（先取小者）告警（11 D12 L498）。
- 推送策略：模块只写「先落 `BudgetBlocked`/`UsageSettled`/`DegradationApplied`，UI 消费」，没有定义优先级、去重键、重连补发或跨端同步——空白（11 L927）。
- telemetry 只带 scope/任务类别/模型等低基数标签，不带 `work_uid`/用户文本；日志不记 prompt 正文与密钥（11 D12 L499）。这条约束不影响 UI 展示，但影响可观测性数据面。

### 1.6 与其他模块的 UI 矛盾/空白（摘要，详见 §6）

- Work/Run 状态机没有预算状态；UI 必须自己合成 `awaiting_approval`/`BudgetExhausted`，与 15 的结论状态没有映射（C7）。
- 追加预算走 approval-center，但模块没有定义审批 TTL、版本/CAS、重复提交处理（C9）。
- 「每个阈值只报一次」没有去重键、持久化和跨 TUI/Desktop 同步（C10）。
- 预测置信度、负金额、微美元换算、货币格式没有展示规格（C22）。
- 没有预算面板布局、图表、通知渠道、desktop/IPC 规格（C14/C15）。
- 验收封存 15% 与 15 的 acceptance verdict 之间没有 UI 对象；验收结论属于 10 acceptance-gate，不在本组（C8）。

## 2. 模块 12 context-compiler

### 2.1 用户可见对象

**作用域四态**

- `ScopeStatus`：`LegacyChat | FocusRequired | Applied | Degraded`（12 D2 L176；L491 注释）。`Degraded` 只能在 Work 显式 `allow_degraded` 时进入；否则必须 typed error（12 D2 L176）。
- `LegacyChat`：没有 Work 的显式 `legacy on` 完整投影；`FocusRequired`：有 Work 但当前会话没有显式聚焦，必须由用户选择；`Applied`：正常编译；`Degraded`：显式允许降级后的有损编译。
- `focus_applied: bool`、`scope_status` 进入 `ContextRevision`（12 L482-L499）。

**编译产物**

- `CompiledRequest { context, revision, attestation, report }`（12 L380-L384）。`attestation` 是一次性令牌，编译时签发，provider 适配器校验并消费；缺失/不匹配 → 零请求（12 D1 L164-L166；D9 L301-L305）。
- `ContextRevision` 字段：`revision_id`、`conversation_id`、`purpose`、`role`、`profile_version`、`work_uid`、`run_id`、`focus_applied`、`scope_status`、`source_entry_ids`、`excluded_entries`、`checkpoint`、`fact_revisions`、`ephemerals`、`token_estimate`、`final_digest`、`created_at_ms`（12 L482-L499）。
- `CompileReport`：各阶段耗时、策略、输入/输出 token 估算、pin 数、掩码数、按原因分类的丢弃数、checkpoint id、模型调用次数、cache 指标、错误；只含元数据，不含正文/PII；写入 telemetry，模型不可见（12 D12 L337-L339）。
- `ContextCompileError`：typed error，必须带 next steps（`/work use`、`/compact`、切换模型等）与 diagnostics（12 D2 L182；D9 L305）。
- 角色分区：PM / Worker / Sub-PM / Reviewer / Compaction，各自可见的 section 固定；Worker 看不到全局聊天、其它 Sub-PM 私有历史；Reviewer 只看验收标准、产物版本、证据定位、verifier data（12 D5 L229-L235）。

**回执与证据句柄**

- `WorkerReceipt`：语义上固定 `{结论, 证据定位, 适用版本, 未知项, 预算}`，默认上限 2,000 tokens；结构体还有 `worker_id`、`work_uid`、`run_id`、`conclusion`、`evidence`、`applicable_version`、`unknowns`、`budget_used`、`produced_at_ms`（12 D5 L237；L444-L454）。
- 回执不是验收，提交不等于接受（12 D5 L237）。
- `EvidenceHandle { id, kind, locator, content_hash, work_uid, run_id, trust, valid_at, redaction }`（12 D8 L289；L436-L444）。定位符支持 `session://`、`file://...@oid#Lx-Ly`、`test://`、`tool://`。
- `context_expand`：模型工具，默认每轮最多 2 次、每次最多 8k tokens；结果作为新的 ephemeral 重新进入信任标注与预算，不挤占主预算；只读，不执行工具，不接管 Worker；hash/revision 不匹配返回 `unknown`（12 D8 L289-L293）。
- `TrustLabel { integrity: Integrity, authority: Authority, scope: DataScope }`；`Integrity` 五值、`Authority` 三值、`DataScope` 两值；摘要 join 时完整性取最小、scope 取最大、authority 一律 None（12 L456-L479）。
- `WorkCheckpointV3`：v3 checkpoint；v2 作为 `LegacySummary` 只读；失效规则见 D4（12 D4 L207-L215）。
- 压缩级别 L0–L3：L0 默认（确定性裁剪/掩码）；L1/L2 需要模型参与；L3 最重；没有报告不允许上线新策略（12 D3 L188-L195；D12 L337）。

**窗口与熔断**

- `effective_window`、`warn_at`、`compact_at`、10% 迟滞、breaker 3 次失败；`warn_at` 只在后台 L0 触发，`compact_at` 阻塞；breaker 打开后转 L0 skeleton + typed error，绝不静默截断；重置方式 `/compact`、切模型、连续 N 次成功（12 D6 L249-L262）。
- 批式清理会清消息但保留 pins；pins 不被裁剪（12 D6 L256）。

### 2.2 用户可执行的操作

| 操作 | 语义 | 前置条件 | 并发/冲突/确认 |
|---|---|---|---|
| `/work use <work>` | 显式聚焦一个 Work，使 `FocusRequired → Applied` | 存在可写/可聚焦的 Work；用户明确选择 | 禁止自动选最近的 Work；模块没有定义选择列表字段——空白（12 D2 L184） |
| `legacy on` | 进入无 Work 的 LegacyChat 完整投影 | 用户显式开启 | 只能显式；不能由系统自动降级（12 D2 L176） |
| 允许降级 | 在 Work 上设置 `allow_degraded`，允许 `Degraded` | 用户显式 | 不设置则必须 typed error（12 D2 L176） |
| `/compact` | 手动压缩，重置 breaker | 当前有可压缩上下文 | 阻塞式 `compact_at`；pins 保留（12 D6 L252-L256） |
| 切换模型 | 改变模型档位；重置 breaker 的路径之一 | 模型可用；预算允许 | 模型切换会破坏缓存，需计重建成本（12 D10；11 D8 L361） |
| 查看编译报告/诊断 | 看 `CompileReport`、scope 状态、丢弃原因、breaker、cache | 报告存在 | 只读；报告不含正文/PII（12 D12 L339） |
| 查看豁免清单 | `doctor` 显示哪些入口/来源豁免了编译 | 诊断权限 | 只读；模块要求 exemption list visible in doctor（12 D1 L167） |
| `context_expand` | 模型按需展开证据句柄 | 句柄存在；hash/revision 匹配；未超每轮次数/token | 只读；每轮 2 次/8k；不匹配返回 unknown（12 D8 L289） |
| 查看 WorkerReceipt | 看 Worker 的结论、证据、适用版本、未知项、预算 | 回执已产生 | 只读；回执不是验收（12 D5 L237） |

- 不允许的操作：RPC/print/interactive 直接构造 provider 请求；自定义 `stream_fn` 绕过 wrapper；在没有 attestation 时发请求；自动选择最近 Work；静默回退全量对话（12 D1、D2、D9）。
- 并发：同一 Work 只有一个可写 owner；`fork_copy` 生成新 uid，不自动继承旧 checkpoint；`fork_reference` 只读；detached 引用不注入；import 必须重绑或显式 detached（12 L590-L592）。
- 取消：每个请求独立 token；Work 切换取消旧请求；晚到结果丢弃，不写入新 Work（12 D11 L325-L327）。

### 2.3 前台必须遵守的硬规则

1. **所有 provider 请求必须经过编译器。** 不允许入口自行拼请求；旁路必须因 attestation missing 失败（12 D1 L164；D9 L305；L592）。
2. **attestation 一次性、每请求。** 缺失/不匹配 → 零请求；token 不能被复用（12 D1 L165-L166）。
3. **豁免必须可见。** `doctor` 显示豁免清单；不能有隐藏旁路（12 D1 L167）。
4. **四态作用域。** `FocusRequired` 必须由用户显式选 Work；`Degraded` 只能在显式 `allow_degraded` 下出现（12 D2 L176）。
5. **禁止自动选最近的 Work。** 该备选被明确否决（12 D2 L184）。
6. **不回退全量对话。** 压缩失败不能把完整 transcript 重新塞回去；breaker 打开后转 L0 skeleton + typed error（12 D2 L176；D6 L262）。
7. **typed error 必须带下一步。** 至少给出 `/work use`、`/compact`、切换模型等可执行动作与 diagnostics（12 D2 L182）。
8. **`warn_at` 不阻塞，`compact_at` 阻塞。** `warn_at` 只在后台 L0 触发；`compact_at` 是同步阻塞点；有 10% 迟滞（12 D6 L251-L253）。
9. **breaker 3 次失败后打开。** 重置只能 `/compact`、切模型或连续 N 次成功；不能靠时间自动恢复（12 D6 L254）。
10. **pins 不被裁剪。** 批式清理保留 pins；不能为了省 token 删 pin（12 D6 L256）。
11. **WorkerReceipt 不是验收。** 提交不等于接受；UI 不能把回执显示成「已完成」（12 D5 L237）。
12. **摘要不是事实源。** 压缩摘要不能作为事实依据；事实必须来自 13；摘要要带 `TrustLabel`（12 D3 L195；D7 L268-L277）。
13. **证据句柄只读。** `context_expand` 每轮 2 次/8k，不执行工具、不接管 Worker、不挤占主预算；hash/revision 不匹配返回 unknown（12 D8 L289-L293）。
14. **CompileReport 只含元数据。** 不含消息正文/PII，模型不可见；没有报告不允许上线新压缩策略（12 D12 L337-L339）。
15. **取消和晚到结果。** 请求取消用 `CancellationToken`；Work 切换后晚到结果丢弃，不合并进新 Work（12 D11 L325-L327）。
16. **RPC/print/interactive 同一编译器。** 自定义 `stream_fn` 必须经过同一 wrapper；旁路因 attestation missing 失败（12 D9 L305；L592）。
17. **角色分区。** PM/Worker/Sub-PM/Reviewer/Compaction 各自只拿声明的 section；Reviewer 不看 PM 自述/Worker 自报「已完成」（12 D5 L229-L235）。

### 2.4 模块已写的 TUI/desktop/interactive 落地条目（原文）

- 12 D5 L237：
  > Worker 回执固定为 `{结论, 证据定位, 适用版本, 未知项, 预算}`，默认上限 2,000 tokens，证据句柄可展开；回执不是验收，提交不等于接受。
- 12 D8 L289：
  > 被压缩/掩码的内容必须留下 `EvidenceHandle { id, kind, locator, content_hash, work_uid, run_id, trust, valid_at, redaction }`。定位符支持 `session://`、`file://...@oid#Lx-Ly`、`test://`、`tool://`。编译器默认只注入句柄、摘要和很小的一段原文；展开通过受控的 `context_expand` 工具完成，默认每轮最多 2 次、每次最多 8k tokens，结果作为新的 ephemeral 重新进入信任标注与预算，不挤占主预算。展开只读，不执行工具，不允许借此接管 Worker。hash/revision 不匹配时返回 `unknown`，不静默使用旧内容。
- 12 D12 L339：
  > 每次编译产出 `CompileReport`：各阶段耗时、策略、输入/输出 token 估算、pin 数、掩码数、按原因分类的丢弃数、checkpoint id、模型调用次数、cache 指标、错误。报告只含元数据，不含消息正文或 PII；写入 telemetry，模型不可见。评测与 doctor 共用该报告。没有报告就不允许上线新的压缩策略。
- 12 L588（接口表 telemetry/eval 行）：
  > `| telemetry/eval | 编译器写 | `CompileReport` 只含元数据，不含正文/PII | 采样/脱敏 |`
- 12 L592：
  > RPC/print/interactive 不直接构造请求：它们调用同一个编译器，或在没有 Work 的 LegacyChat 下走显式 `legacy on` 的完整投影。自定义 `stream_fn` 必须经过同一 wrapper；旁路必须因 attestation missing 而失败。
- 12 L612（G13 差距，说明四态尚未落地）：
  > `| G13 | 四态 | [2] `ScopeStatus` 只有 `LegacyChat/Applied/Degraded`，`FocusRequired` 由 `ContextScopeError` 表达 | revision 无法记录 FocusRequired；四态需统一 | `kiana-context` |`

模块没有 desktop、页面、按钮、选择器、错误文案或通知规格——空白。

### 2.5 需要推送给客户端的事件/快照字段

- `ScopeStatus`：五值？不是，四态 `LegacyChat/FocusRequired/Applied/Degraded`；必须随 `ContextRevision` 推送（12 D2 L176；L491）。
- `ContextRevision`：上述 17 个字段；客户端做「当前上下文版本/丢弃了哪些 entry/哪些 ephemeral/哪些 fact revision」展示（12 L482-L499）。
- `CompileReport`：`各阶段耗时、策略、输入/输出 token、pin 数、掩码数、按原因丢弃数、checkpoint id、模型调用次数、cache 指标、错误`；元数据 only（12 D12 L339）。
- `ContextCompileError`：typed 变体 + next steps + diagnostics（12 D2 L182；D9 L305）。模块没有给错误码清单——空白。
- `WorkerReceipt`：`worker_id`、`work_uid`、`run_id`、`conclusion`、`evidence`、`applicable_version`、`unknowns`、`budget_used`、`produced_at_ms`（12 L444-L454）。
- `EvidenceHandle`：`id`、`kind`、`locator`、`content_hash`、`work_uid`、`run_id`、`trust`、`valid_at`、`redaction`（12 L436-L444）。
- `TrustLabel`：`integrity`、`authority`、`scope`（12 L456-L479）。
- 窗口：`effective_window`、`warn_at`、`compact_at`、`hysteresis`、`breaker` 状态（12 D6 L249-L256）。模块没有给这些字段的精确类型/单位——`unverified`。
- 缓存与压缩：cache 指标、L0–L3 策略、checkpoint id（12 D10；D12 L339）。
- 约束：CompileReport 不含正文/PII，模型不可见；telemetry 采样/脱敏（12 L588）。客户端不能期望从报告拿到原始 prompt。

### 2.6 与其他模块的 UI 矛盾/空白（摘要，详见 §6）

- 12 的 `WorkerReceipt`（5 个语义槽位、≤2000 tokens）与 15 的 `Receipt`（12 个字段、无 token 上限、7 种 conclusion）是两套回执，映射未定义（C1）。
- 12 的 `EvidenceHandle` + `context_expand`（2/轮、8k）与 15 的 `Locator` + `read_evidence`（4KiB/64KiB/32KiB）是两套证据句柄/预算/权限（C2）。
- FocusRequired 没有定义「可选 Work 列表」的字段、排序、过滤；UI 无法从模块拿到候选集（空白）。
- breaker/窗口状态没有 UI 展示规格；没有「哪些 section 被丢弃」的逐条预览，只有报告计数（空白）。
- `context_expand` 是模型工具，不是用户操作；用户是否能看到/干预展开没有定义（空白）。
- 没有 wire schema、RPC 方法名、desktop 规格（C14）。
- 模块自认四态尚未落地（G13，L612）；TUI 设计不能假设 `FocusRequired` 已可持久化（C15）。

## 3. 模块 13 fact-version-graph

### 3.1 用户可见对象

**三层图**

- Observation / Claim / Decision 三层；事实账本独立存放，复用 durable store 与 owner lease（13 D1、D2 L137）。
- `FactVersion { fact_id, no, claim, workspace, observation, evidence, dependencies, deps_complete, provenance, confidence, score, state, valid_from_ms, valid_to_ms, valid_to_estimated, recorded_at_ms, superseded_at_ms, conflict_ids, check }`（13 L483-L504）。
- `FactBinding { fact_id, version, claim_digest }`：所有决策/证据引用必须带版本，禁止裸 `id` 指向最新（13 L505-L506；L666 ②）。
- `FactRecord { id, work_uid, subject_key, versions, head }`；版本 append-only（13 L507-L513）。
- `FactClaim`：`subject/predicate/value/scope/text/kind`；`FactKind = Observed/Derived/Assumed`（13 L459-L466）。
- `WorkspaceVersion` 来自 14 的 `RevisionStamp` + 模型状态 + 事实作用域（13 D4 L169-L178）；模型状态单独字段，不混入工作区版本（13 D4 L178）。

**事实状态与未知**

- `FactState = Current { checked_at_ms } | Historical { valid_to_ms, superseded_by } | Unknown { reason, checked_at_ms }`（13 L471-L475）。
- `UnknownReason` 12 值：`NoAnchor, AnchorIncomplete, CaptureOpaque, Conflict(ConflictId), ExternalExpired, ExternalGone, CheckFailed, GrantMissing, BudgetExhausted, ModelChanged, NotVerified, EventGap`（13 L476-L480）。
- `Confidence = Verified | Observed | Inferred | Assumed | Disputed`；`score` 只用于排序，不作为 Current 依据（13 L481、L500）。
- 三态之外没有第四态；`Historical` 不是删除；`Unknown` 不是「没有」（13 D3 L149-L163）。
- 软失效：不覆盖旧版本；`valid_to` 可估计；`superseded_by` 指向新版本（13 D3 L159-L161）。

**决策**

- `DecisionState = Proposed | Ready | Executing | Done | NeedsReview | Superseded | Abandoned`（13 L529-L531）。
- `DecisionNode`：`id/work_uid/objective/.../basis/plan_ref/executed_run/superseded_by/created_at_ms/updated_at_ms`；`basis` 固定到 `(fact_id, version, claim_digest)`（13 D8 L270-L272；L527-L548）。
- 规则：任一 basis 失效/冲突/Unknown → `NeedsReview`，保留原决策文本与旧 basis，不自动替换；进入 `Executing` 前必须 preflight；执行中 basis 变化 → 执行结束标 `StaleExecution`；`Done` 只在验收/证据落盘后；用户改事实后默认不自动重绑（13 D8 L272）。
- `NeedsReview` 必须给出「哪条事实变了、旧值/新值、建议动作」；低风险只读决策可 `Annotate` 后继续；支持批量 preflight；支持显式 `override` 并记录理由（13 D8 L276-L278）。
- `Done` 的状态含义不是「验收通过」；验收 verdict 属于 10 acceptance-gate（13 接口表 L645）。

**冲突与准入**

- `ConflictSet { id, work_uid, subject_key, facts, reason, resolution, detected_at_ms }`；`ConflictResolution { winner, reason, by, at_ms }`（13 L516-L528）。
- 冲突时两个值都 `Annotate`，不自动选一个；`Unknown{Conflict}` 仍可 Annotate；高风险的写入/删除/安全动作强制用户确认；展示两个来源与时间（13 D10 L304-L309）。
- `AdmissionEngine` 四动作：`Admit / Annotate / Suppress / ForceReRead`；顺序固定；默认值见 D7（13 D7 L251-L257）。
- `AdmissionReport`：`admit/annotate/suppress/force_reread/unknown_visible` 等计数（13 L626-L629）。`unknown_visible > 0` 是「Unknown 没有被静默丢弃」的验收指标（13 L736）。
- `InvalidationReport`：失效候选、闭包、预算、早停/剪枝（13 D6 L225-L245）。
- 重检 T0/T1/T2；预算 200/Work、20/决策、20k tokens、120s；耗尽 → `Unknown{BudgetExhausted}` + 依赖决策 `NeedsReview`（13 D9 L282-L298）。
- `FactGrant { ... epoch ... }`；跨 Work 默认私有，显式 grant，epoch 撤销；撤销后跨 Work 事实需重验（13 D12 L324-L328）。
- `FactCandidate`：Worker 只能提交候选，不能写图；晋升顺序固定；不合格进 Quarantine（13 D11 L314-L323）。
- `ModelState` 是 `WorkspaceVersion` 的一部分；模型/提示/工具版本变化是依赖；模型重答不是验证；变更后 `Inferred → Unknown`，批量接受结果（13 D14 L350-L356）。
- `ChangeSet { from, to, classes, paths, coverage, observed_at_ms }` 与 `RevisionView.diff`；13 自己可以给出 path 级 diff，但事件本身仍只是提示（13 L554-L565；D6）。

### 3.2 用户可执行的操作

| 操作 | 语义 | 前置条件 | 并发/冲突/确认 |
|---|---|---|---|
| 查看事实/历史 | 看 fact head、所有版本、旧值/新值、证据、依赖、`deps_complete` | 事实存在 | 只读；历史版本不能当 Current（13 D3、D7 L280-L281） |
| 查看 `NeedsReview` | 看哪条事实变了、旧值/新值、建议动作 | 决策进入 NeedsReview | 只读；必须显示变更事实与建议（13 D8 L276） |
| 批量 preflight | 合并多个决策的执行前校验 | 决策进入 Executing 前 | 批量结果可能包含多个 NeedsReview（13 D8 L277） |
| 显式 override | 用户确认在事实非 Current 时继续执行 | 决策 preflight 未全 Current；用户显式 | 必须记录理由；高风险动作强制确认（13 D8 L272、L278） |
| 解决冲突 | 选择 winner + 理由 | 存在 ConflictSet | 展示两个来源与时间；高风险的写入/删除/安全操作强制确认（13 D10 L304-L309） |
| 接受模型结果 | 批量接受模型重答产生的 `Inferred` 结果 | 模型/提示/工具版本变化后 | 批量；不能把 `Inferred` 直接当 `Current`（13 D14 L350-L356） |
| 撤销 grant | 撤销跨 Work 事实共享 | 存在 FactGrant | epoch 撤销；跨 Work 需重验（13 D12 L326-L328） |
| 显式刷新 | 触发重检（T0/T1/T2） | 事实存在；预算允许 | T2 昂贵；预算耗尽 → Unknown + NeedsReview（13 D9 L282-L298） |
| 查看 `unknown_visible`/准入报告 | 看 Unknown 是否被展示、Admit/Annotate/Suppress 计数 | 有编译/准入 | 只读；`unknown_visible > 0` 是验收指标（13 L736） |

- 不允许的操作：模型直接写事实图；Worker 直接读全图；把 `Confidence` 当 Current 依据；自动改写决策；用「最新事实」替代版本引用；把事件的丢失当成「没变化」。
- 并发：所有重检/失效/决策迁移在 Work 主循环的同一 `LocalSet` 流程；可被 `CancellationToken` 取消；相同 `(fact, version)` 的并发请求合并（13 D9 L298）。
- 冲突：冲突不被自动解决；高风险冲突必须用户确认；低风险可 Annotate 继续（13 D10 L304-L309）。

### 3.3 前台必须遵守的硬规则

1. **Unknown 必须可表达、可见。** 协议里任何 Unknown 不能退化成「没有」；注入块要出现「未知」；`AdmissionReport.unknown_visible > 0`（13 L666 ⑤；L736）。
2. **禁止裸 id 指向最新。** 所有跨模块引用带版本/摘要；决策用 `FactBinding`（13 L666 ②；L643）。
3. **执行前必须 preflight。** 进入 `Executing` 前重新校验 basis；全部 Current 或用户显式 override 才允许（13 D8 L272）。
4. **失效不自动改写决策。** 只触发 `NeedsReview`，保留原文本与旧 basis；默认不自动重绑（13 D8 L272）。
5. **`NeedsReview` 必须给出变更事实、旧值/新值、建议动作。** 不能只显示「有变化」（13 D8 L276）。
6. **高风险动作强制确认。** 写入/删除/安全相关的高风险冲突或决策，必须用户确认；低风险只读可 Annotate 继续（13 D8 L278；D10 L308）。
7. **冲突两边都展示。** 两个来源、两个时间都展示；不能只显示 winner；`Confidence` 只作排序（13 D10 L304-L309）。
8. **Worker 不能写图。** Worker 只能提交 `FactCandidate`；协调侧按固定顺序晋升；不合格进 Quarantine（13 D11 L314-L323）。
9. **事实只有两条写路径。** 通过 Observation/证据晋升，或显式用户操作；上下文只注入 Current（13 D7 L280-L281）。
10. **`deps_complete` 是显式枚举，不是布尔。** UI 要能解释为什么不完整（13 D5 L216）。
11. **模型/工具/提示版本变化是依赖。** 变化后相关 `Inferred` 失效为 Unknown；模型重答不是验证；批量接受要显式（13 D14 L350-L356）。
12. **变更事件只是提示。** 不能仅凭 `WorkspaceChangeEvent` 把事实置 Historical；必须 `Verify`（13 D6；接口表 L640、L663）。
13. **注入必须 fail-closed。** 只有 `Admit/Annotate` 能进入上下文；`Suppress` 不能静默变成「没有」；Unknown 不能被静默丢弃（13 D7 L256-L257；L666 ③）。
14. **同一 LocalSet、可取消。** 重检/失效不新起后台 daemon；T2 大任务走有界 blocking 线程池，只传 `Send` 数据（13 D9 L298）。
15. **事实图不改别的模块。** 不修改 15 的证据、10 的验收 verdict、14 的 revision（13 L666 ①）。
16. **UI 展示用 wire。** `FactRefWire` 可用于展示；决策必须用内部 `FactBinding`，避免「最新事实」竞态（13 L643）。
17. **验收不由事实图决定。** 事实图只记录验收证据/未知；verdict 由 acceptance-gate 产生（13 接口表 L645）。

### 3.4 模块已写的 TUI/desktop/interactive 落地条目（原文）

- 13 L640（接口表 14 workspace-environment 行）：
  > `| 14 workspace-environment | `RevisionStamp`、`WorkspaceRevision`、`WorkspaceChangeEvent`、`ChangeClass`、`Coverage`、`EnvironmentId`、`ContentTree.merkle_root` | 无（只读消费）；可选回报「事实依赖的路径/范围」用于预取，但不要求 14 实现 | 事实层不自己算工作区哈希；事件只作提示，边界必须 Verify；14 不做语义失效，`FactValidity` 归本模块。 |`
- 13 L643（接口表 03 conversation-focus 行）：
  > `| 03 conversation-focus | `ReturnView.stale_facts`、`ReceiptRef.applies_to`、`EvidenceHandle` | `FactRefWire`（兼容字段）；`stale_facts` 的填充；`DecisionRef` 的版本 | 03 的 `FactRef` 是粗视图；决策必须用内部 `FactBinding`（带 version），UI 展示可用 wire；两者转换时保留 `id/claim/source/anchor/confidence/as_of_ms`。 |`
- 13 L647（接口表 12 context compiler 行）：
  > `| 12 context compiler / `work_context.rs` | 当前 `WORK_CONTEXT_POLICY_VERSION`、`ContextRevision`、`work_context_attachment_with_header` | `<work-facts>` 有界块、`ContextRevision` 新增 `fact_version_set_digest`/`injected_fact_ids`/`stale_fact_ids` | 注入必须 fail-closed；`ContextRevision` 变更需升 policy version（v3）并保持旧字段可反序列化；事实块按信任级别转义。 |`
- 13 L656（关键映射表 15 行）：
  > `| 15 `WorkspaceFingerprint { fingerprint_id, vcs, diff_digest, config_digest, env_digest, toolchain_digest }` | `RevisionStamp`（新写路径）；旧回执只读兼容 | `WorkspaceFingerprint` 是 15 的旧视图，字段少于 14 的 per-root 内容树/search scope；新回执应写 `RevisionStamp`，旧数据迁移时保留 `fingerprint_id` 作为兼容别名。 |`
- 13 L661（关键映射表 14 行）：
  > `| 14 `WorkspaceChangeEvent` | `ChangeSet`（经 `RevisionView.diff` 验证） | 事件可能丢失/合并；不能仅凭事件把事实置 `Historical`。 |`
- 13 L663（关键映射表 05 行）：
  > `| 05 `WorkRecord`/`WorkHeader` | `work_uid` 作用域 + `fact_graph_watermark` | 不改变 Work v2 schema；事实图独立文档。 |`
- 13 L666（接口不变量）：
  > **接口不变量：** ① 事实图不修改 15 的证据、不修改 10 的验收 verdict、不修改 14 的 revision；② 所有跨模块引用带版本/摘要，禁止裸 `id` 指向「最新」；③ 注入上下文的事实必须经过 `AdmissionEngine`；④ worker 只能读 `FactSnapshot`（已准入）和提交候选，不能直接读全图；⑤ 任何 `Unknown` 在协议里必须可表达，不能退化成「没有」；⑥ `ContextRevision` 的 fact 字段参与 digest，保证同一请求字节稳定。
- 13 L736（测试 T13）：
  > `| T13 | Unknown 可见 | 缺失锚点/`CaptureOpaque` | 注入块出现「未知」；`AdmissionReport.unknown_visible>0`；不被静默丢弃 |`
- 13 L777（指标）：
  > `Unknown` 可见率：`Unknown` 事实在上下文/决策中被表达的比例。

模块没有 CLI 命令、桌面组件、事实卡片布局、冲突对比视图或 `NeedsReview` 交互流程——空白。

### 3.5 需要推送给客户端的事件/快照字段

`FactEvent` 11 种（13 L582-L593）：

| 事件 | 关键字段 |
|---|---|
| `FactAsserted` | `version: FactVersion` |
| `FactSuperseded` | `id`、`by: FactBinding`、`at_ms` |
| `FactInvalidated` | `id`、`version`、`reason: UnknownReason`、`changed: Vec<DepKey>`、`at_ms` |
| `FactChecked` | `id`、`version`、`state: FactState`、`cost_ms`、`at_ms` |
| `ConflictDetected` | `conflict: ConflictSet` |
| `ConflictResolved` | `id: ConflictId`、`resolution: ConflictResolution` |
| `DecisionProposed` | `decision: DecisionNode` |
| `DecisionTransitioned` | `id`、`from`、`to`、`reason`、`at_ms` |
| `GrantIssued` | `grant: FactGrant` |
| `GrantRevoked` | `id: GrantId`、`at_ms` |
| `GraphCompacted` | `through: EventId`、`snapshot_digest` |

**快照/对象**：

- `FactVersion`：1.1 所列 18 个字段；UI 的事实卡片至少要 `fact_id/no/claim/state/unknown_reason/confidence/as_of/evidence/dependencies/deps_complete/conflict_ids`（13 L483-L504）。
- `FactState` 三态 + `UnknownReason` 12 值；`Confidence` 五值只排序（13 L471-L481）。
- `DecisionNode`：`state` 七值、`basis`、`plan_ref`、`executed_run`、`superseded_by`、时间戳（13 L527-L548）。
- `NeedsReview` 载荷：哪条事实变了、旧值/新值、建议动作；批量 preflight 结果（13 D8 L276-L277）。
- `ConflictSet` / `ConflictResolution`：双方 FactBinding、reason、winner、by、at_ms（13 L516-L528）。
- `AdmissionReport`：`admit/annotate/suppress/force_reread/unknown_visible` 计数（13 L626-L629）。
- `InvalidationReport`：候选、闭包、预算、早停/剪枝（13 D6 L225-L245）。
- `PreflightResult`：每个 basis 的 Current/Unknown/Conflict、是否允许执行（13 D8 L272；L606-L631）。
- `FactSnapshot`：版本集合 + 准入结果，供 Worker 只读（13 D11；接口表）。
- `ChangeSet`：from/to/classes/paths/coverage/observed_at_ms；13 可通过 `RevisionView.diff` 给出 path 级信息（13 L554-L565）。
- `FactGraphDoc`：`version`、`next_*_seq`、`snapshot_digest` 等（13 L595-L605）。
- 事件不保证实时；可能丢失/合并；客户端打开面板必须 `observe/verify_scope` 拉权威（13 D6 L225-L245；L661/L663）。

### 3.6 与其他模块的 UI 矛盾/空白（摘要，详见 §6）

- 13 的 fact 账本与 15 的 `facts` 段（15 D7 L278-L291）是两套账；没有统一的 fact 卡片/状态映射（C4）。
- 13 的 `Confidence` 五值、`FactState` 三态、`UnknownReason` 12 值与 15 的 `EvidenceVerdict` 三态、12 的 `ScopeStatus` 四态没有统一视觉语言（C16）。
- 13 没有 CLI/桌面入口；`NeedsReview` 的确认/批量/override 流程没有命令或组件规格（空白）。
- 13 的 `ChangeSet` 有 path 级 diff，但 14 的 `WorkspaceChangeEvent` 没有；UI 若同时消费会看到粒度不一致（C13）。
- 13 接口表承认 03 的 `FactRef` 是粗视图、15 的 fingerprint 是旧视图；UI 必须选新类型，但旧数据仍可能存在（C3）。
- 没有 RPC 方法名、wire schema、分页、事实搜索规格（C14/C19）。

## 4. 模块 14 workspace-environment

### 4.1 用户可见对象

**版本与根**

- `WorkspaceRevision` 是显式输入集的规范 Merkle 根；`RevisionStamp { schema, workspace, environment }`（14 D1 L146-L148；L485-L493）。禁止把 `+dirty` 拼进版本号；dirty/untracked 是内容输入而不是版本后缀（14 D1 L147）。
- `RootSet` / `RootId`：每个 root 独立归属；子模块、嵌套仓库、符号链接分别处理；跨 root 移动是 delete+add（14 D5 L231-L237）。
- `Coverage { gaps, verified }`：覆盖缺口必须显示；`Opaque` 不等于「已检查」（14 D3 L169-L175）。
- `RevisionObservation`：Hint/Probe/Verify 三级扫描；只有 `Verify` 产生权威 revision（14 D2 L165-L171）。
- `SearchScope` 是版本输入，不是 UI 偏好；搜索范围进入 digest；范围不匹配 → `Unknown{scope_mismatch}`（14 D15 L438-L450；R13 L983）。

**隔离与环境**

- `IsolationTier` L0–L4；默认 L2/worktree/CowClone probe；worktree 共享对象库、合并走 integration workspace；容器不冒充安全边界（14 D4 L205-L219）。
- `IsolationCapabilities`：后端能力探测；不可用应拒绝而非共享（14 D4 L219；R5 L977）。
- `EnvironmentIdentity` 是元组 digest：镜像 digest、锁文件、工具链、网络策略等；镜像 tag 只用于展示，不是身份（14 D6 L249-L255）。
- `ignored_fields` 必须在验收 UI 显示；可变远程服务标 `reproducible=false`（14 D6 L255、L277）。
- `per-root environment_override`：某 root 可在远程/异构环境执行；任一 root 环境变化都改变复合 revision（14 D6 L269-L275）。
- `NetworkPolicy = None | ProxyOnly | Full`；元数据端点永久拒绝；私有网段/本地绑定需审批；reason codes（14 D7 L283-L292）。
- 密钥：`KIANA_SECRET_<NAME>=ksh:<handle_id>:<nonce>` 占位；明文不进环境/argv/工作区/证据；`SecretFile` 用 keyed_digest；`secret_exposure_suspected` fail-closed；`SecretAccessEvent` 审计（14 D8 L304-L310）。
- `SetupPhase`：依赖安装/工具链/浏览器/远程机器先冻结再执行；阶段边界（14 D9 L323-L330）。

**写者、产物与保留**

- `WorkspaceLease { lease_id, work_uid, run_id, root_id, mode(Writable|ReadOnly), backend, isolated_root, base_revision, expires_at }`；同一 root 同时至多一个 Writable；只读任意多；任何 Writable 还必须持有该 Work 的 `WriterToken`；一个 Work 同时至多一个 WriterToken（14 D13 L403-L406）。
- 租约心跳续期；崩溃后宽限期回收；回收前检查 pid/进程启动时间/relay；写前乐观检查 `base_revision`；不一致拒绝并要求重取/合并（14 D13 L404-L405）。
- `MergeOutcome { conflicts }`；合并只在 integration workspace；不自动解决；合并后产生新 revision，必须重新验收（14 D13 L406；D11 L368）。
- `ArtifactManifest` / `ArtifactId`：CAS + manifest + 最后写 commit marker；GC 按 Work 可达性；证据叶永不删除；配额 typed error；`FailureBundle` 保留最小可复核集（14 D10 L342-L347；D14 L420-L426）。
- `ReleaseDisposition`：Run 结束默认 `Salvage`；需要人工复核时 `Retain{pin_ttl, reason}`；到期再 salvage + 删除；活动租约不删（14 D14 L420-L424）。
- `BindingScope = WholeWorkspace | DeclaredRoots(Vec<RootId>) | PathScope(Vec<String>)`；Work 创建/提交时冻结；运行期只能保持或收紧，不能放宽（14 D11 L363-L367；L496-L500）。
- `BindingMismatch { kind, root, detail }`；`MismatchKind = Workspace | Environment | SearchScope | Config | Artifact | MissingEvidence | LegacySchema`；`BindingVerification { matches, current, mismatches }`；`ScopeVerification` 类似（14 L501-L527）。
- `WorkspaceChangeEvent { schema, work_uid, previous_revision, current_revision, changed_roots, classes, cause, coverage, observed_at_ms }`；`ChangeClass` 11 值；`WorkspaceHint { root, suspected_classes }`（14 D12 L384-L386）。
- 事件只是通知，不保证实时；可丢失/重复；消费者随时可 `observe/verify_scope` 拉权威；重复必须幂等；不发事实失效事件（14 D12 L386-L389）。
- `ExecutableVcsInput` 变化同时发风险事件，交 approval/audit（14 D12 L388）。

### 4.2 用户可执行的操作

| 操作 | 语义 | 前置条件 | 并发/冲突/确认 |
|---|---|---|---|
| 声明 RootSet / SearchScope | 显式纳入 root、子模块、外部路径、搜索范围 | Work 创建/配置时 | SearchScope 进入 digest；不能当 UI 偏好；范围不匹配 → Unknown（14 D5 L237；D15 L438-L450） |
| 选择/收紧 BindingScope | WholeWorkspace / DeclaredRoots / PathScope | Work 创建/提交时冻结 | 运行期只能收紧；放宽需新 Work/显式审计（14 D11 L363-L367） |
| 选择隔离级别 | L0–L4；默认 L2/worktree | 后端能力探测通过 | 不可用应拒绝而非共享；L3 才宣称防恶意（14 D4 L219；R6 L978） |
| 申请写租约 | 获取某 root 的 Writable 租约 + WriterToken | 无其它 Writable；持有该 Work WriterToken | 同一 root 串行；同一 Work 单写者；心跳续期（14 D13 L403-L405） |
| 释放租约 | 按处置释放：Salvage / Retain 等 | 活动租约；无进行中写 | 删除前检查租约/进程；活动租约不删（14 D14 L420-L424） |
| 合并 Worker 分支 | 在 integration workspace cherry-pick/merge | Worker 已提交到自己的分支 | 冲突返回 MergeOutcome，不自动解决；合并后重新验收（14 D13 L406） |
| 审批网络 | 私有网段/本地绑定/Full 网络 | 默认 None/ProxyOnly；元数据永久 deny | 需审批；reason codes；代理 ready 后进入下一阶段（14 D7 L283-L292） |
| 审批密钥访问 | broker 发放 handle；Worker 只见占位 | 无明文暴露 | 发现疑似暴露 fail-closed；审计事件（14 D8 L304-L310） |
| 变更依赖/工具链 | 安装依赖、切换工具链、启动浏览器/远程机 | SetupPhase 冻结前 | 先冻结再执行；阶段边界（14 D9 L323-L330） |
| 查看/核验 revision | 看 roots、每 root digest、coverage、环境身份 | 有 revision | 只有 Verify 权威；Hint/Probe 不是 revision（14 D2 L165-L171） |
| 保留/打捞工作区 | Retain pin、Salvage FailureBundle | Run 结束或人工复核 | 配额预检；删除审计；不静默删（14 D14 L420-L426） |
| 显式刷新/重扫 | 重新 probe/verify scope | 工作区存在 | 与 watcher 事件去抖/合并；事件丢失不影响（14 D12 L386-L389） |

- 不允许的操作：把 `+dirty` 当版本；把镜像 tag 当环境身份；把 watcher 事件当权威；两个会话同时写同一 root；直接在主工作区 apply 未验收补丁；自动解决 merge 冲突；把容器当安全边界；把 `retained` 无限保留。
- 模块没有定义 CLI 命令名（不像 11/15）；上述操作在 TUI/Desktop 的入口是空白。
- 并发：同一 root 串行写；不同 Work 的不同 root 可并行；同一 Work 内写串行；只读不受限（14 D13 L403-L406）。

### 4.3 前台必须遵守的硬规则

1. **版本是显式输入的 Merkle 根，禁止 `+dirty`。** dirty/untracked 是内容输入，不是版本后缀（14 D1 L146-L147）。
2. **只有 Verify 权威。** Hint 只是提示，Probe 只是探测，均不产生 revision；边界必须内容核验（14 D2 L165-L171）。
3. **Coverage 缺口必须可见。** 未覆盖/`Opaque` 不能显示成「已验证」（14 D3 L169-L175）。
4. **UI 展示 root 列表与各自 digest。** 复合 digest 只用于整 Work 绑定；事实可用 `RootId + path` 精确绑定（14 D5 L243）。
5. **环境身份是元组 digest，不是镜像 tag。** tag 只用于展示；`ignored_fields` 在验收 UI 显示（14 D6 L249-L255、L277）。
6. **网络元数据端点永久拒绝。** 私有网段/本地绑定需审批；默认拒绝；reason codes 可见（14 D7 L283-L292）。
7. **密钥永不显示明文。** Worker 环境只有 `ksh:<handle_id>:<nonce>` 占位；明文不进环境/argv/工作区/证据；疑似暴露 fail-closed（14 D8 L304-L310）。
8. **依赖/工具链先冻结再执行。** SetupPhase 阶段边界；代理 ready 后才进入下一阶段（14 D9 L323-L330）。
9. **产物 CAS + commit marker。** GC 按 Work 可达性；证据叶永不删除；配额不足返回 typed error（14 D10 L342-L347）。
10. **单写者。** 同一 root 至多一个 Writable；同一 Work 至多一个 WriterToken；租约心跳/过期/回收（14 D13 L403-L405）。
11. **合并只走 integration workspace。** 不自动解决冲突；合并后必须重新验收（14 D13 L406；D11 L368）。
12. **BindingScope 冻结，只能收紧。** 运行期不能放宽；mismatch → `Unverified`；旧 schema → `LegacySchema`（14 D11 L363-L367；L526）。
13. **组合 Work 必须重新核验。** 合并后/组合 Work 要按新的 revision + environment 重验；晚到 Run 标 Historical；14 不做 FactValidity（14 D11 L368-L370）。
14. **变更事件不是权威。** 事件可丢失/重复；必须能 `observe/verify_scope`；重复幂等；不发事实失效事件（14 D12 L386-L389）。
15. **隔离级别要标注。** L3 才宣称防恶意；容器不冒充安全边界；无后端拒绝（14 D4 L218-L219；R6 L978）。
16. **搜索范围是一等输入。** 进入 digest；工具必须报告实际 scope；scope mismatch → Unknown（14 D15 L438-L450；R13 L983）。
17. **UI 要能显示「哪些组件变了」。** 但 WorkspaceChangeEvent 只有 changed_roots/classes，没有 paths；需要 Verify/diff 才能给出文件级信息（14 D11 L376；D12 L384）。
18. **失败现场保留最小集。** diff、失败命令、退出码、无密钥日志、revision/env stamp、产物 manifest；不打包整个可写工作区（14 D14 L424）。

### 4.4 模块已写的 TUI/desktop/interactive 落地条目（原文）

- 14 D5 L243：
  > 归属复杂、用户可能不理解（N12）。应对：UI 展示 root 列表与各自 digest；复合 digest 只用于整 Work 绑定，事实可用 `RootId + path` 精确绑定。跨 root 移动文件是 delete+add，不做“重命名推断”。外部符号链接默认 Unknown 会让一些仓库一直 partial：用 `DeclaredInput` 显式纳入，或把目标 root 加入 RootSet。子模块未初始化时验收不能依赖其内容：明确 `Unknown`。
- 14 D6 L277：
  > 字段太多会让每次内核小版本升级都使证据过期（N8）。应对：`identity_policy` 分层——acceptance-critical 字段（镜像 digest、锁文件、工具链、网络策略）必须严格；低风险字段（locale、内核 patch）可声明忽略但记录 `ignored_fields` 并在验收 UI 显示。可变远程服务无法冻结：标 `reproducible=false`，验收要求同一快照 id 或现场探针。过度严格的 env id 也可能把无关 Work 分开缓存：按 Work 比较，不做全局缓存键。
- 14 D11 L376：
  > WholeWorkspace 过严，用户改一个无关 README 就让旧证据失效（N10）。应对：`DeclaredRoots/PathScope` + Work 创建时冻结范围；事实层按依赖只失效相关项；UI 显示“哪些组件变了”。范围过宽会让验收漏检：默认 WholeWorkspace，收窄需要显式声明并审计。模型/工具可能不报告依赖：未声明路径一律视为 outside scope，验收需 `Unknown` 保守处理。
- 14 L488（`RevisionStamp` 文档注释）：
  > 对外暴露的完整锚点。environment_id 已包含在 revision digest 中，单独列出便于验收比较与 UI 展示，不变量：revision.environment_id == stamp.environment。
- 14 R6 L978：
  > `| R6 | bwrap/Landlock/容器共享内核；microVM 不可用 | “隔离”被误解为安全边界 | 分级与 UI 标注；L3 才宣称防恶意；无后端拒绝 | 本地单用户仍可能运行不可信代码；需默认拒绝外网 |`
- 14 R11 L983：
  > `| R11 | 多 root/子模块/嵌套仓库归属歧义 | 版本不一致/事实错误 | 每 root id、父排除嵌套、显式声明、UI 展示 | 跨 root 移动/重命名仍是 delete+add |`

模块没有 CLI 命令、桌面组件、root 选择器、租约面板、合并冲突 UI、密钥审批 UI 或通知规格——空白。

### 4.5 需要推送给客户端的事件/快照字段

- `WorkspaceChangeEvent`：`schema`、`work_uid`、`previous_revision`、`current_revision`、`changed_roots`、`classes`、`cause`、`coverage`、`observed_at_ms`（14 D12 L384）。
- `ChangeClass` 11 值：`VcsHead`、`VcsIndex`、`WorktreeContent`、`Untracked`、`IgnoredDeclared`、`SearchScope`、`BehaviorConfig`、`Environment`、`OpaqueInput`、`ExecutableVcsInput`、`Lease`（14 D12 L385）。
- `WorkspaceHint { root, suspected_classes }`：Hint/Probe 只发这个，不进入 revision（14 D12 L386）。
- `Coverage { gaps, verified }`、`RevisionObservation`：版本观测与缺口（14 D3 L169-L175）。
- `WorkspaceLease`：1.1 所列 10 个字段；`WriterToken`；租约状态/心跳/过期（14 D13 L403-L405）。
- `MergeOutcome { conflicts }`：冲突列表；不自动解决（14 D13 L406）。
- `RevisionStamp { schema, workspace, environment }`；`WorkspaceRevision` 的每 root 内容树/merkle 根（14 L485-L493；D1 L146）。
- `EnvironmentIdentity` 元组 digest；`EnvironmentId`；`ignored_fields`；`reproducible`（14 D6 L249-L277）。
- `ArtifactManifest` / `ArtifactId` / commit marker；`FailureBundle`；`ReleaseDisposition`（14 D10、D14）。
- `SecretAccessEvent`；`secret_exposure_suspected`；`keyed_digest`（14 D8 L308-L310）。
- `BindingVerification { matches, current, mismatches }`；`ScopeVerification`；`MismatchKind` 7 值（14 L501-L527）。
- `SearchScope` 摘要；`scope_mismatch` Unknown（14 D15；R13 L983）。
- 风险事件：`ExecutableVcsInput` 变化（14 D12 L388）。
- 事件不保证实时、可丢失/重复、必须幂等；客户端打开面板应拉权威 `observe/verify_scope`（14 D12 L386-L389）。

### 4.6 与其他模块的 UI 矛盾/空白（摘要，详见 §6）

- `RevisionStamp`（14）与 `WorkspaceFingerprint`（15）是两代版本锚点；13 明确说 fingerprint 是旧视图，但 15 旧回执仍可能带它；UI 必须选一个并标 legacy（C3）。
- `WorkspaceChangeEvent` 只有 roots/classes，没有 paths；14 又要求 UI 显示「哪些组件变了」；需要 13 的 `ChangeSet` 或额外 Verify/diff（C13）。
- 14 没有 CLI/命令名、桌面组件、租约/合并/密钥审批 UI；无法直接映射到 TUI 命令（C14）。
- 隔离级别、coverage、binding mismatch、secret exposure 没有统一的视觉语言/图标/文案（C16）。
- 三个审批域（网络、密钥、跨 Work 证据）没有统一 approval center 契约（C18）。
- 没有客户端事件信封/快照版本；与 11/13/15 的事件无法对齐到同一时刻（C17）。

## 5. 模块 15 receipt-evidence

### 5.1 用户可见对象

**回执**

- `Receipt { schema, work_uid, run_id, base_revision, conclusion, claims, unknowns, unknown_search_evidence, blockers, next_steps, consumption, limitations }`（15 L574-L586）。
- `ConclusionKind` 7 值：`Delivered, PartiallyDelivered, Blocked, NeedsInput, Failed, Reverted, Cancelled`（15 L552-L555）。
- `conclusion` 是结构化对象，不是自由文本；有 summary（≤2KiB）与固定 kind；UI 只显示四个主态（完成/部分/阻塞/失败）加详情（15 D2 L157-L166；D8 L315）。
- `claims` 三态：fact / assumption / unverified；每条 claim 可带证据、`applies_to`、`depends_on`、`falsification`（15 D2；D11 L363）。
- `unknowns` + `unknown_search_evidence`；空 unknowns 必须有一次检索证据，否则 Incomplete（15 D11 L361）。
- `blockers` + `needs`；blocker 必须有证据与 `needs`（15 D8 L309）。
- `next_steps`；`consumption` 由 runtime 填；`limitations` 固定枚举 9 值：`NoExecution, PartialView, SamplingOnly, Timeout, ContextTruncated, ToolUnavailable, TestSourceModified, ExternalStateUnverified, Other(String)`（15 L557-L561；D2）。
- 回执不是验收；提交不等于接受；独立验收由 acceptance-gate 复跑（15 D10 L343-L345）。

**证据**

- `EvidenceId = sha256:<hex>`；内容寻址、不可变；manifest 与 payload 分离；写入幂等（15 D3 L180-L184）。
- `EvidenceManifest { schema, evidence_id, digest_algo, media_type, byte_len, captured_at_ms, source, provenance, capture_status, sensitivity, artifacts, test_sources, prev_manifest_digest, chain_seq }`（15 L467-L482）。
- `CaptureStatus = Complete | Truncated { omitted_bytes } | Partial { missing_ranges } | Opaque | Collected { collected_at_ms }`（15 L459-L465）。
- `EvidenceRecord`：运行时盖章字段 + 哈希链；模型不能写 digest/time/exit/token；`invalid_receipt_fields` 记录模型越权字段（15 D1、D5 L224-L238）。
- 定位符只有三种：Evidence locator、Source locator、Claim locator；不允许裸 `file:line`；外部 URL 有单独规则（15 D4 L192-L212）。
- `WorkspaceFingerprint { fingerprint_id, vcs, diff_digest, config_digest, env_digest, toolchain_digest }`（15 L452-L457）；13 说它是旧视图，新写路径应用 `RevisionStamp`（13 L656）。
- `EvidenceVerdict = Verified | Mismatch { expected, actual } | Unverifiable { reason }`；`UnverifiableReason = MissingRaw | Collected | Legacy | Opaque | Unparsable`（15 L596-L610）。
- `ReceiptVerdict = Complete | Incomplete { findings } | Contradicted { findings }`；`ReceiptFinding { code, claim_id, detail, is_contradiction }`（15 L588-L607）。
- 只有确定性矛盾才是 Mismatch；已回收/未采集/旧格式/无法解析一律 Unverifiable；「没做」不能从缺失推出（15 D10 L343-L347）。

**保留与导出**

- 保留状态机：`PINNED → RETIRING → DELETING → COLLECTED`；任何状态可重新 PIN；COLLECTED 永久保留 tombstone（manifest + collected_at_ms + 原因）（15 D9 L324）。
- 默认不自动 GC；v1 只提供显式 `gc --dry-run`（默认）与 `gc --apply`；apply 前 24h 宽限；开启自动 GC 必须显式设置 retention 天数（15 D9 L325）。
- 导出 `kiana.evidence-export.v1`：自包含目录，含 `manifest.json`、`receipts/`、`evidence/manifests/`、`evidence/payloads/`（可选）、`facts.json`、`tombstones/`、`VERIFY.md`；只读快照，不改变 store（15 D9 L326）。
- `--raw` 保留原始字节与 digest；`--redacted` 只导出脱敏视图，manifest 标明「digest 指向原文，视图不可重算」（15 D9 L326-L327）。
- 读取：`read_evidence` 返回 manifest 优先、truncation 注解、untrusted wrapper、redaction `[REDACTED:<prefix>]`、provenance、cost/read_bytes；默认 4096 字节、硬上限 65536、每轮 32KiB；不创建事实；受权限与 `CancellationToken` 约束（15 D6 L248-L260）。
- `LegacyEvidence`：旧格式/旧摘要算法，永久 `Unverifiable`；UI 不得显示成「已通过」（15 D12 L390；D10）。

### 5.2 用户可执行的操作

| 操作 | 语义 | 前置条件 | 并发/冲突/确认 |
|---|---|---|---|
| `/work receipt` | 查看 Work/Run 回执、claims、unknowns、blockers、next_steps、limitations | 回执存在 | 只读；展示默认脱敏；回执不是验收（15 L806；D10） |
| `/work evidence read` | 按 id/selector 读证据 | 权限允许；预算允许 | 默认 4KiB、硬 64KiB、每轮 32KiB；manifest 优先；返回截断注解（15 D6 L250-L252） |
| `/work evidence export` | 导出 Work 证据包 | 跨 Work 导出需审批 | 默认 `--raw`；分享用 `--redacted`；显示根摘要（15 D9 L327；L806） |
| `/work evidence gc` | 回收证据 | 默认 dry-run；apply 需 24h 宽限 | 默认 dry-run；`--apply` 需显式；Worker 不能调用（15 D9 L325；L806） |
| pin / 重新 PIN | 固定证据/回执/fact 引用 | 对象存在 | 非终态 Work、当前 fact/回执引用一律 PINNED（15 D9 L324） |
| `--purge-tombstone` | 彻底删除 tombstone | 合规要求；显式 | 会破坏可验证性；必须审计（15 D9 L335） |
| 跨 Work 读取/导出审批 | 申请跨 Work 访问 | 默认同 Work 可读 | 需 `authorize_cross_work_read` / `authorize_export` / `authorize_gc`；Worker 不能 gc/export（15 L805-L806） |
| `request_counterexample` | 让独立 Run 找能推翻 claim 的最小实验 | PM 发起；claim 存在 | 不是让 PM 接管 Bash；返回尝试过的反例与证据（15 D11 L365） |
| 独立验收复跑 | acceptance-gate 复跑受保护测试，绑定 revision+artifact digest | 有回执/产物 | 不能只读回执就 Accepted；无法复跑 → Unverified（15 D10 L343-L345） |

- 不允许的操作：Worker 调 gc/export；读取改变 Work 状态；读取创建事实；模型写 digest/time/exit/token；用自由文本 status；用 confidence 字段；把 LegacyEvidence 显示成通过。
- 并发：`EvidenceStore` 必须 `Send + Sync`；不持有 `Rc/RefCell`；大文件分块 + `CancellationToken`；不在 `LocalSet` 上长时间阻塞（15 L808）。
- 冲突/确认：gc apply、export raw、跨 Work 读取/导出、purge tombstone 都需要显式确认或审批；模块没有定义审批 UI/超时——空白。

### 5.3 前台必须遵守的硬规则

1. **回执不是验收。** acceptance-gate 必须自己复跑受保护测试，并绑定 `workspaceRevision + artifactDigest`；不能只读回执就 Accepted；无法复跑 → Unverified（保持 Submitted）（15 D10 L343-L345）。
2. **Mismatch 只给确定性矛盾。** 已回收/未采集/旧格式/无法解析 → Unverifiable；缺失不是否定证据（15 D10 L343-L347）。
3. **UI 只显示四个主态。** 完成/部分/阻塞/失败 + 详情；7 种 kind 固定，禁止自由文本 status（15 D8 L315；D2）。
4. **空 unknowns 必须有检索证据。** 没有检索证据 → Incomplete；assumption 必须有 falsification；完成词无测试证据 → Incomplete；连续两次 Incomplete → Unverified + `receipt_validation_failed`；禁止 confidence（15 D11 L361-L366）。
5. **展示默认脱敏；导出默认 raw。** 分享用 `--redacted`；UI 必须明示 sensitivity 扫描不保证 100%（15 D9 L327、L335）。
6. **Worker 不能 gc/export。** 跨 Work 读取/导出/GC 需审批；读取日志进 audit-trace（15 D9 L328；L805）。
7. **GC 默认 dry-run。** apply 前 24h 宽限；v1 不自动 GC；COLLECTED 永久 tombstone；purge 需审计且破坏可验证性（15 D9 L325、L335）。
8. **读取预算固定。** 默认 4096 字节、硬上限 65536、每轮 32KiB；manifest 优先；截断要注解；内容按不可信包裹；脱敏 `[REDACTED:<prefix>]`（15 D6 L250-L254）。
9. **读取不创建事实。** 读取受权限限制；可取消；provenance 必须保留（15 D6 L255-L260）。
10. **事实只有两条写路径。** context-builder 只给 Current；Historical 仅显式请求；不得把 Unknown 当 Current（15 D7 L280-L281）。
11. **LegacyEvidence 永久 Unverifiable。** 不得显示为「已通过」；迁移前备份；回滚会丢新数据（15 D12 L380-L390）。
12. **协议版本显式。** `WORK_PROTOCOL_VERSION` 1→2；`digest_algo` 分派集中；未知字段按版本处理（15 D12 L378-L384）。
13. **JSON 走 `kiana-json`。** 落盘/协议/模型 JSON 必须稳定字节；大文件分块，不阻塞 LocalSet（15 D5 L236；L808）。
14. **采集失败不阻断工具。** 但必须记 `capture_status=unavailable`，相关 claim 变 `Unverifiable`（15 L797）。
15. **外部内容只在具体工具调用证据链下入库。** 带 provenance 与不可信标记；不自动写 Memory/RAG（15 D9 L329）。
16. **导出是只读快照。** 不改 store；manifest 列文件与根摘要；`--redacted` 视图 digest 不可重算（15 D9 L326-L327）。

### 5.4 模块已写的 TUI/desktop/interactive 落地条目（原文）

- 15 D8 L315：
  > 状态机膨胀、PM 难以消费——应对：固定七个 kind，禁止自由文本 kind；UI 只显示四个主态（完成／部分／阻塞／失败）加详情。
- 15 D9 L327：
  > payload 原样存储（0600、目录 0700）；manifest 记 `sensitivity` 与命中位置，不记命中的值；读取／展示默认脱敏；导出默认 `--raw`，需要分享时用 `--redacted`。
- 15 D9 L335：
  > (a) 本地存储会存密钥——应对：sensitivity 扫描 + 读取／导出脱敏 + 0600；不保证 100% 检出，需在文档与 UI 明示。
- 15 D12 L390：
  > (a) 迁移遗漏导致旧回执永久不可验证——应对：LegacyEvidence 显式标注，UI 不显示为「已通过」。
- 15 L806（接口表 CLI/TUI 行）：
  > `| CLI／TUI（`kiana` 二进制） | → 本模块 | `/work receipt`、`/work evidence read`、`/work evidence export`、`/work evidence gc` | 展示默认脱敏；`gc` 默认 dry-run；导出显示根摘要 |`
- 15 L808（补充约束）：
  > 补充约束：`EvidenceStore` 必须 `Send + Sync`，不持有 `Rc`／`RefCell`；大文件哈希与读取用分块 + `CancellationToken` 检查，不能在 `LocalSet` 上做长时间阻塞；`kiana-session` 的 `!Send` 会话状态不进入 store。
- 15 L862（配置）：
  > `kiana-config`：新增 `[evidence]`（root、read_default_bytes、read_hard_bytes、per_turn_bytes、gc_enabled、retention_days、export_include_raw）；默认 `gc_enabled=false`。
- 15 L863（入口）：
  > `kiana-coding-agent`：`/work receipt`、`/work evidence read|export|gc`；RPC 同名方法；`doctor` 显示证据根、字节数、悬空引用数。
- 15 L896（测试 T13，取消三态）：
  > `| T13 | 取消三态 | 取消时有／无证据 | `committed`／`unknown`；永不推断 `not_committed` |`

模块没有 desktop、证据浏览器、回执卡片、verdict 时间线、保留状态视图或导出向导——空白。

### 5.5 需要推送给客户端的事件/快照字段

- `Receipt`：1.1 所列 12 个字段（15 L574-L586）。
- `ConclusionKind` 7 值；`Limitation` 9 值；`Consumption` 8 字段；`Claim`/`Unknown`/`Blocker`/`NextStep`（15 L552-L586）。
- `ReceiptFinding`：`code`、`claim_id`、`detail`、`is_contradiction`；`invalid_receipt_fields`（15 L588-L594；D1）。
- `ReceiptVerdict`：`Complete | Incomplete { findings } | Contradicted { findings }`（15 L596-L604）。
- `EvidenceVerdict`：`Verified | Mismatch { expected, actual } | Unverifiable { reason }`（15 L605-L610）。
- `EvidenceManifest`：1.1 所列 16 个字段；`EvidenceRecord` 的运行时盖章字段、`chain_seq`、`prev_manifest_digest`（15 L467-L482；D5 L224-L238）。
- `CaptureStatus` 5 值；`sensitivity` 只记命中位置/数量，不记值（15 L459-L465；D9 L327）。
- 保留状态：`PINNED/RETIRING/DELETING/COLLECTED` + tombstone；`GcPlan` / `GcReport` / `ExportOptions`（15 L616-L634；D9 L324-L326）。
- 读取结果：manifest、`returned_bytes`、`total_bytes`、`truncated`、`omitted_ranges`、untrusted wrapper、redaction、provenance、cost/read_bytes（15 D6 L248-L260）。模块没有给这些字段的正式结构——`unverified`。
- `base_revision`、`consumption` 由 runtime 填；模型不能写 digest/time/exit/token（15 D1 L146；D5 L224-L238）。
- 模块没有定义事件名/事件流；命令是拉取式（`/work receipt`、`/work evidence ...`）或 RPC 同名方法（15 L806、L863）。客户端需要自己决定轮询/订阅——空白。
- 证据导出是只读快照；导出根摘要要显示；`--redacted` 不可重算 digest（15 D9 L326-L327）。

### 5.6 与其他模块的 UI 矛盾/空白（摘要，详见 §6）

- 15 的 `Receipt` 12 字段与 12 的 `WorkerReceipt` 5 槽位/≤2000 tokens 是两套回执；没有映射（C1）。
- 15 的 `Locator`/`read_evidence` 与 12 的 `EvidenceHandle`/`context_expand` 是两套证据句柄/预算/权限（C2）。
- 15 的 `WorkspaceFingerprint` 与 14 的 `RevisionStamp` 是两代锚点；13 已判旧视图，但旧回执仍存在（C3）。
- 15 的 `facts` 段与 13 的 fact 图是两套事实账；没有统一 fact 卡片（C4）。
- 15 的 7 种 conclusion 与 UI 4 主态之间没有映射表；12 的回执没有 conclusion（C5）。
- 展示默认脱敏 vs 导出默认 raw vs 14 「密钥永不进证据」之间没有统一策略；sensitivity 不保证 100%（C6）。
- acceptance verdict/tri-state 不在 15（归 10）；UI 没有「验收结论」对象（C8）。
- 没有事件信封、快照版本、分页、证据浏览器、审批 UI、desktop 规格（C14/C17/C18/C19）。

## 6. 跨模块 UI 矛盾与空白（合并）

> 本节把五个模块放在一起看。每条都注明原文依据；「建议」是跨模块推断，不是模块原文。

### C1 两套回执：12 的 `WorkerReceipt` vs 15 的 `Receipt`

- 12 D5 L237：Worker 回执固定 `{结论, 证据定位, 适用版本, 未知项, 预算}`，默认上限 2,000 tokens；回执不是验收。
- 15 D2 L157-L166 / L574-L586：`Receipt` 有 12 个顶层字段（schema/work_uid/run_id/base_revision/conclusion/claims/unknowns/unknown_search_evidence/blockers/next_steps/consumption/limitations），7 种 conclusion，无 token 上限。
- 矛盾：两者都叫 receipt，但字段、生命周期、校验规则不同；12 的 receipt 是上下文压缩的产物，15 的 receipt 是 Work/Run 的交付物。模块没有给映射（12 的 5 槽位对应 15 的哪些字段、`applicable_version` 对应 `base_revision` 还是 `RevisionStamp`）。
- UI 后果：不能把两个都显示成「回执」；不能把 12 的「提交」当成 15 的「Delivered」；不能把 12 的 2,000-token 摘要当成完整交付证据。
- 建议：TUI/Desktop 用「Worker 摘要（12）」与「Run 回执（15）」两个名字；详情页以 15 为权威，12 作为上下文/证据展开的子视图；映射表由后续实现补，标 `unverified`。

### C2 两套证据句柄/读取预算：12 的 `EvidenceHandle`/`context_expand` vs 15 的 `Locator`/`read_evidence`

- 12 D8 L289：`EvidenceHandle { id, kind, locator, content_hash, work_uid, run_id, trust, valid_at, redaction }`；`context_expand` 每轮 2 次、每次 8k tokens；只读；hash/revision 不匹配返回 unknown。
- 15 D4 L192-L200、D6 L248-L260：定位符只有 Evidence/Source/Claim 三种，不允许裸 `file:line`；`read_evidence` 默认 4096、硬 65536、每轮 32KiB；manifest 优先、截断注解、untrusted wrapper、redaction。
- 矛盾：两套 handle、两套预算（8k tokens vs 4KiB/64KiB/32KiB）、两套权限（12 的 context_expand 是模型工具；15 的 read_evidence 是 PM 专用、跨 Work 需审批）。模块没有说明 12 的 handle 是否指向 15 的 EvidenceId。
- UI 后果：同一份证据可能出现两个 id/两个读取按钮/两个额度；用户不知道哪个是权威；不能把 12 的「展开」当成 15 的「读取审计」。
- 建议：UI 只暴露 15 的证据 id 与读取动作；12 的 handle 作为内部上下文引用，显示为「上下文引用」而非独立证据；两者映射由实现层补，标 `unverified`。

### C3 两代版本锚点：14 的 `RevisionStamp` vs 15 的 `WorkspaceFingerprint`

- 14 D11 L362-L367：`RevisionStamp { schema, workspace, environment }`；L488 注释说明 environment 已包含在 revision digest 中，单独列出便于验收比较与 UI 展示。
- 15 D4 L200：`WorkspaceFingerprint { fingerprint_id, vcs, diff_digest, config_digest, env_digest, toolchain_digest }`。
- 13 L656：`WorkspaceFingerprint` 是 15 的旧视图，字段少于 14 的 per-root 内容树/search scope；新回执应写 `RevisionStamp`，旧数据迁移时保留 `fingerprint_id` 作为兼容别名。
- 矛盾：15 仍定义 fingerprint，14/13 要求新写路径用 RevisionStamp；旧回执/旧证据可能只有 fingerprint。UI 没有统一的「版本卡片」。
- UI 后果：同一 Work 可能同时显示两个版本号；不能把 fingerprint 当 revision；旧证据只能标 `LegacySchema`/Unverifiable，不能显示为「已验证」。
- 建议：UI 主显示 `RevisionStamp.workspace + environment`；旧 fingerprint 放到「旧格式」折叠区；用 `MismatchKind::LegacySchema`（14 L526）标记；不要做跨代相等推断。

### C4 两套事实账：13 的 fact graph vs 15 的 `facts` 段

- 13 D1/D7：事实图是独立文档，`FactVersion` 三态、版本 append-only、准入引擎、`FactSnapshot`；上下文只注入 Current。
- 15 D7 L278-L291：`kiana.work_records` 同文档存回执摘要、引用与 `facts` 段；`work_context.rs` 投影 Work 文档中的 `facts` 段，`WORK_CONTEXT_POLICY_VERSION` 升到 3，`ScopedProjection` 只取 Current；15 L797 也说 `kiana.work_records` 存 `facts` 段。
- 矛盾：两套 fact 持久化/投影路径；13 说事实图独立文档，15 说 Work 文档里有 `facts` 段；没有说明谁是权威、如何同步、UI 读哪个。
- UI 后果：可能出现「事实卡片」与「Work 文档 facts」两个列表，状态/版本不一致；`NeedsReview` 引用的 fact 可能不在当前投影里。
- 建议：UI 以 13 的 fact graph 为权威；15 的 `facts` 段只作 Work 文档的只读摘要/兼容视图；显示 `fact_graph_watermark`（13 L663）与投影 revision，禁止跨源拼接。

### C5 七种 conclusion vs 四个主态 vs 12 无 conclusion

- 15 D8 L303-L309：`ConclusionKind` 7 值（Delivered/PartiallyDelivered/Blocked/NeedsInput/Failed/Reverted/Cancelled）；D8 L315：UI 只显示四个主态（完成/部分/阻塞/失败）加详情。
- 12 D5 L237：`WorkerReceipt` 只有 `conclusion: String`，没有 7 种枚举。
- 矛盾：7→4 的映射没有定义（NeedsInput 归阻塞？Reverted 归失败？Cancelled 归失败还是单独？）；12 的自由文本 conclusion 不能直接映射到 15 的 kind。
- UI 后果：不同页面可能给同一 Run 不同的主态；颜色/图标/筛选不一致；用户无法按 15 的 7 种 kind 精确筛选。
- 建议：UI 以 15 的 7 kind 为数据，主态按「完成=Delivered；部分=PartiallyDelivered；阻塞=Blocked/NeedsInput；失败=Failed/Reverted/Cancelled」做固定映射，详情页显示原 kind；12 的 text 只作为摘要，不参与主态判定。此映射是建议，模块未定义。

### C6 脱敏/导出/密钥的三处口径

- 15 D9 L327：读取/展示默认脱敏；导出默认 `--raw`，分享用 `--redacted`；D9 L335：sensitivity 扫描不保证 100%，需在文档与 UI 明示。
- 14 D8 L304-L310：Worker 环境只放 `ksh:<handle_id>:<nonce>` 占位；明文不进环境/argv/工作区/证据；`secret_exposure_suspected` fail-closed。
- 15 D9 L329：外部内容只在具体工具调用证据链下入库，带 provenance 与不可信标记。
- 矛盾：默认展示脱敏，但默认导出 raw；UI 若提供「一键导出」会把原始敏感字节带出；sensitivity 不保证 100%，不能承诺「导出一定安全」。
- UI 后果：导出按钮必须区分 raw/redacted，默认不能静默 raw；需要显示 sensitivity 命中位置（不含值）与「可能漏检」警告；跨 Work 导出还要审批。
- 建议：TUI/Desktop 把「导出 raw」放在二次确认+权限检查后；默认分享用 redacted；在导出页固定显示「扫描不保证 100%」；与 14 的密钥 fail-closed 状态联动。

### C7 预算状态不在 Work/Run 状态机里

- 11 D7 L319：预算停止让 PM 产出部分回执，然后进入 `awaiting_approval` 申请追加，或终态 `BudgetExhausted`。
- 11 L840：预算阻塞映射为 Run 的 `awaiting_approval` 或终态 `BudgetExhausted`，不得自动 Accepted。
- 11 D8 L359-L360：15% 验收封存、`verification_floor`、预算不足返回 Unverified。
- 矛盾：Work/Run 的权威状态在 WorkStore（11 L840），预算模块不拥有状态机；15 的 conclusion 只有 7 种，没有「预算耗尽」；UI 需要自己合成「预算阻塞」视图。
- UI 后果：工作列表的筛选/排序没有统一的「预算状态」；同一 Run 可能显示「运行中」但在等预算；不能把 BudgetExhausted 显示成 Failed 或 Delivered。
- 建议：UI 在 Run 状态旁加独立的「预算」徽标（正常/警告/阻塞/耗尽/熔断），不改写 Work/Run 主状态；预算阻塞详情用 `BudgetBlocked`；部分回执用 15 的 `PartiallyDelivered`，两者并列显示。

### C8 验收三态/verdict 不在本组

- 15 D10 L343-L345：接受独立复跑绑定 `workspaceRevision + artifactDigest`；无法复跑 → Unverified；监控只作信号；缺失不是否定。
- 13 接口表 L645：事实图不决定验收；验收 verdict 由 acceptance-gate 产生。
- 11 D8 L359：验收预算封存；15 的 ReceiptVerdict 只有 Complete/Incomplete/Contradicted，EvidenceVerdict 只有 Verified/Mismatch/Unverifiable。
- 矛盾：任务要求里的「acceptance tri-state」不是 11–15 定义的；本组只有完整性/真假 verdict，没有 Accepted/Rejected/Unverified 的验收对象。验收属于模块 10，不在本次五个文件内。
- UI 后果：不能把 ReceiptVerdict=Complete 显示成「验收通过」；不能把 EvidenceVerdict=Verified 显示成「已接受」；需要单独的验收面板（来自 10）。
- 建议：TUI/Desktop 把「回执完整性」「证据真假」「验收结论」分成三列/三个徽标；本组只提供前两者；验收列标「待 10 模块接入」，不要伪造。

### C9 审批 TTL/CAS 未定义

- 11 D12 L496：BudgetTopUpRequest 超时默认拒绝；PM 只能发起，用户/管理员批准；临时追加受父节点剩余约束；审计。
- 15 L805-L806：跨 Work 读取/导出/GC 需审批。
- 14 D7/D8：网络私网/本地绑定、密钥访问需审批/fail-closed。
- 矛盾：四个审批域（预算、跨 Work 证据、网络、密钥）没有统一的 approval id、TTL、版本/CAS、重复提交、过期展示、并发批准规则；模块只给了「需审批」。
- UI 后果：无法安全渲染「待审批」列表；无法处理同一请求被两个客户端同时批准；无法显示过期倒计时；无法撤销。
- 建议：TUI/Desktop 先做统一 approval-center 契约（id、kind、subject、payload digest、expires_at、version/CAS、decision），再映射四个域；本组之外，标 `unverified`/待 10/16 模块。

### C10 通知去重/持久化未定义

- 11 D12 L495：警告 `[0.5, 0.8]` 每个阈值只报一次。
- 11 L846：每个阈值只报一次；不展示 prompt 正文；明确「在途上界」。
- 矛盾：没有去重键（work_uid + threshold + window？）、没有跨重启持久化、没有跨 TUI/Desktop 同步；多客户端会各报一次或漏报。
- UI 后果：用户可能收到重复预算警告；或换端后看不到已报过的警告；无法审计「是否已告知」。
- 建议：通知中心以 `(work_uid, scope, threshold, window)` 为幂等键，落盘已通知状态；TUI/Desktop 共享；模块未定义，属产品补齐。

### C11 交接包（handoff package）对象不存在

- 12 D4 L207：`WorkCheckpointV3` 是上下文 checkpoint；13 D11/D16：`FactSnapshot` 是事实版本集合 + 准入结果；15 D2：`Receipt` 是交付回执。
- 矛盾：任务背景里的「handoff packages」在本组没有定义；三块只是零件，没有组合对象、生命周期、校验、UI 卡片。
- UI 后果：无法显示「交接包」的完整性（含哪些事实/证据/回执/checkpoint）；无法判断接收方是否能看到同一版本。
- 建议：UI 暂不造「交接包」对象；分别显示 checkpoint、FactSnapshot、Receipt 三个引用；等后续模块定义组合契约。

### C12 零模型调用 ReturnView 不在本组

- 13 L643：03 的 `ReturnView.stale_facts`、`ReceiptRef.applies_to`、`EvidenceHandle` 是消费字段；13 提供 `FactRefWire` 填充。
- 矛盾：任务背景里的「zero-model-call ReturnView」由 03/08 定义，不在 11–15；本组只出现 `ReturnView.stale_facts` 字段，没有「不调用模型即可返回」的流程/按钮/TTL。
- UI 后果：不能从本组推出「刷新不花钱」；不能把 stale_facts 的展示当成一次重新编译。
- 建议：UI 把 stale 标记与「重新编译」分开；零模型刷新由 03/08 接入；本组只保证 `stale_facts` 可见。

### C13 变更事件粒度不一致：14 只有 roots/classes，13 有 paths

- 14 D12 L384-L386：`WorkspaceChangeEvent` 只有 `changed_roots`、`classes`、`coverage`；`WorkspaceHint` 只有 root + suspected_classes。
- 14 D11 L376：UI 要显示「哪些组件变了」。
- 13 L554-L565：`ChangeSet` 有 `paths: Vec<PathChange>`，经 `RevisionView.diff` 验证。
- 矛盾：14 的事件不带文件路径，13 的 diff 带；UI 若只订阅 14 事件，无法显示文件级变化；若调 13 diff，又依赖事实图。
- UI 后果：变更面板可能只能显示「root X 变了」，不能显示具体文件；用户会以为信息丢失。
- 建议：变更面板以 14 的 revision + coverage 为主，文件级 diff 通过显式 `diff` 操作获取（14 D2/13 L554），标注「需核验」；不要从 event 猜路径。

### C14 没有 desktop/IPC/wire schema

- 11 L926、15 L806/L863：只有 CLI/TUI 命令与 RPC 同名方法；12 L592：RPC/print/interactive 走同一编译器；13/14 没有命令。
- 矛盾：五个模块都没有 desktop 组件、IPC 协议、方法参数/返回值、快照 JSON schema、分页、订阅/重连语义；RPC 只出现「同名方法」。
- UI 后果：TUI 可以先包 CLI；Desktop 不能直接实现，需要额外的 host/RPC 契约；字段名全部是伪代码，不能当 wire 契约。
- 建议：TUI 先做 CLI 包装；Desktop 等 `kiana-host`/RPC schema 定型；本文件只作为「必须能展示什么」的输入，不作为协议文档。

### C15 五套状态词汇，没有统一快照

- 12 的 `ScopeStatus` 四态、13 的 `FactState` 三态 + `DecisionState` 七态、14 的 `IsolationTier` 五级 + 租约状态、15 的 `CaptureStatus` 五态 + `ReceiptVerdict` 三态、11 的 `ReservationState` 四态 + 降级 0–6。
- 矛盾：没有统一的「Work 健康度」或「客户端快照版本」；每个模块的 revision 不同（ContextRevision、WorkspaceRevision、FactGraphDoc version、Receipt schema、BudgetEvent schema）。
- UI 后果：多个面板可能显示不同时刻的状态；无法判断「预算面板的 Work 版本」与「事实面板的 Work 版本」是否一致；无法做全局刷新。
- 建议：客户端自建 `WorkViewSnapshot { work_uid, work_revision, budget_event_seq, context_revision, fact_graph_watermark, workspace_revision, receipt_id }`，所有面板带版本；跨版本不拼接；这是建议，模块未定义。

### C16 Unknown/降级/不可验证没有统一视觉语言

- 13 的 `UnknownReason` 12 值、`Confidence` 5 值；15 的 `UnverifiableReason` 5 值、`LegacyEvidence`；11 的 `Unpriced`/`quota_unverified`；14 的 `Coverage` gaps/`Opaque`/`LegacySchema`；12 的 `Degraded`。
- 矛盾：同样是「不知道」，来源/严重性/可否恢复不同；模块没有统一图标、颜色、排序、筛选、文案。
- UI 后果：用户无法区分「未检查」「检查失败」「证据已回收」「旧格式」「预算耗尽」「范围不匹配」；容易把 Unknown 当「没问题」。
- 建议：建立统一的「未知/降级」视觉族：原因码、可恢复动作、是否阻塞验收、证据链接；至少区分「未知但可重试」「未知且不可恢复」「旧格式」「范围外」四类。

### C17 跨模块事件没有统一信封/顺序

- 11 的 `BudgetEvent` 有 `schemaVersion`/work_uid/run_id；13 的 `FactEvent` 没有统一 schema 字段；14 的 `WorkspaceChangeEvent` 有 `schema`/work_uid；15 没有事件；12 只有 `CompileReport`。
- 矛盾：无法按 work_uid 合并成一条时间线；无法判断事件先后；无法做「打开 Work 后补发」；没有全局 event id。
- UI 后果：Work 详情页的时间线会缺块/乱序；多客户端重连后状态不一致。
- 建议：host 层统一 `ClientEvent { event_id, schema_version, work_uid, run_id, at_ms, source, payload }`；各模块事件作为 payload；模块未定义。

### C18 四套审批域没有统一 UI

- 11 预算追加、15 跨 Work 证据读取/导出/GC、14 网络私网/本地绑定、14 密钥访问；四者都有「需审批/需确认」，但没有统一 approval 对象。
- 矛盾：审批入口、权限主体、TTL、审计、拒绝理由、UI 状态都不同；用户可能在四个地方看到四种「待批准」。
- UI 后果：审批中心无法聚合；无法批量批准；无法一致地显示「谁批准了什么」。
- 建议：先做 approval-center 聚合层（见 C9）；TUI/Desktop 只消费统一对象；各域保留自己的策略校验。

### C19 分页/容量/搜索未定义

- 13 的事实图可能有大量版本/冲突；15 的证据/回执可能很多；14 的 roots/paths 可能很多；11 的事件 append-only。
- 矛盾：模块没有定义分页、窗口化、虚拟列表、搜索、排序、截断提示；只给了读取预算（15）和注入上限（13）。
- UI 后果：大 Work 会卡顿或一次性拉太多；用户找不到旧版本/旧证据；截断后不知道还有多少。
- 建议：所有列表服务端分页 + 总数；事实/证据/事件按时间倒序；提供 id/claim/路径搜索；显示「已截断/还有 N 条」；模块未定义。

### C20 错误文案/下一步没有统一表

- 11 D12 L497 只给预算停止固定话术；12 D2 L182 要求 typed error + next steps；13 有 `UnknownReason`/`NeedsReview`；14 有 reason codes/mismatch kinds；15 有 verdict/finding codes。
- 矛盾：同一类「不能继续」在不同模块有不同文案/动作；没有统一的错误展示组件；没有中英文/术语表。
- UI 后果：用户看到「预算不足」「Scope Degraded」「Unknown{AnchorIncomplete}」「BindingMismatch」「Unverifiable{Legacy}」时不知道下一步。
- 建议：建立错误/原因码 → 标题/说明/下一步/是否可重试的映射表；至少覆盖本组所有枚举；模块未定义。

### 6.21 合并后的前台红线（跨模块，按严重度排序）

1. **不要把预测当上限，也不要把预算停止当完成。** 预测只用于建议；硬闸只认预留；停止必须给固定话术与部分回执（11 D5 L250/L269；D7 L319；D12 L497）。
2. **不要隐藏 Unknown。** 任何面板都不能把 Unknown 显示成「没有」；`unknown_visible` 必须是可见指标（13 L666 ⑤；L736；15 D10 L347）。
3. **不要把回执当验收。** 12 的 WorkerReceipt 与 15 的 Receipt 都不是验收结论；验收必须独立复跑并绑定 revision+artifact digest（12 D5 L237；15 D10 L343-L345）。
4. **不要让用户在没有显式选择的情况下进入某个 Work。** FocusRequired 必须由用户选；禁止自动选最近 Work（12 D2 L184）。
5. **不要旁路编译器。** RPC/print/interactive/自定义 stream_fn 都必须走同一编译器 + attestation；旁路必须失败（12 D1 L164；D9 L305；L592）。
6. **不要把版本显示成 `+dirty` 或镜像 tag。** 版本用显式输入 Merkle 根/RevisionStamp；环境身份用元组 digest；tag 只展示（14 D1 L147；D6 L255）。
7. **不要把变更事件当权威。** 事件只是提示，可能丢失/重复；打开面板要拉 Verify/observe（14 D12 L386-L389；13 D6）。
8. **不要显示密钥明文。** 只显示 `ksh:<handle_id>:<nonce>` 占位；导出/展示默认脱敏；sensitivity 不保证 100% 要明示（14 D8 L304-L310；15 D9 L327/L335）。
9. **不要把 confidence 当事实。** `Confidence` 只排序；不得作为 Current 或验收依据；15 禁止 confidence 字段（13 D10 L309；15 D11 L366）。
10. **不要在冲突中只显示 winner。** 两边来源/时间都要展示；高风险写入/删除/安全动作必须用户确认（13 D10 L304-L309）。
11. **不要自动改写决策或自动重绑。** 失效只触发 NeedsReview，保留原文本/旧 basis；用户显式确认才继续（13 D8 L272-L278）。
12. **不要动验收封存。** 15% / `verification_floor` 不能被 PM/Worker 花；降级 0–4 不能动；第 5 档只能减重复次数（11 D8 L359）。
13. **不要让 Worker 调用 gc/export 或跨 Work 读取。** 这些需要审批；Worker 不能 gc/export（15 D9 L328；L805-L806）。
14. **不要把 Mismatch 扩大成「失败」。** 只有确定性矛盾才是 Mismatch；已回收/未采集/旧格式/无法解析是 Unverifiable；缺失不是否定（15 D10 L343-L347）。
15. **不要把 LegacyEvidence 显示成「已通过」。** 旧格式/旧摘要永久 Unverifiable，放折叠区（15 D12 L390；13 L656）。
16. **不要让 UI 自行拼 JSON/时间/金额格式。** 落盘/协议/模型 JSON 走 `kiana-json`；金额 `MicroUsd` 整数；时间/单位按模块字段，不要自造（仓库硬约束；11 D1 L115）。
17. **不要假设桌面端协议已存在。** 本组只有 CLI/TUI 命令与 RPC 同名方法；wire schema、方法名、分页、订阅都未定义（C14/C19）。
18. **不要跨版本拼接面板。** 每个面板带自己的 revision/seq；没有统一快照版本，跨版本只能并列显示「不同时刻」，不能合成一个状态（C15）。

### 6.22 给 TUI/Desktop 的最小数据面（建议，非模块原文）

| 层 | 最小字段 | 来源 |
|---|---|---|
| Work 头 | `work_uid`、生命周期、标题/objective、`budget_unavailable`、当前 Run 列表 | 11 L923；11 L840；13 L663 |
| 预算 | 剩余、在途、`bounded_overrun_upper`、验收封存、降级级别、熔断状态、`BudgetBlocked`、`WorkForecast`、price_version、unpriced | 11 D12 L493-L495；L745-L757；L805-L812 |
| 上下文 | `ScopeStatus`、`ContextRevision`（revision_id/focus_applied/scope_status/token_estimate/final_digest）、breaker、CompileReport 计数、WorkerReceipt 摘要 | 12 L482-L499；D12 L339；L444-L454 |
| 事实 | 每个 fact 的 id/no/claim/state/unknown_reason/confidence/as_of/evidence/deps_complete/conflict_ids；NeedsReview 列表；AdmissionReport 计数 | 13 L483-L504；L626-L629；D8 L276 |
| 工作区 | `RevisionStamp`、roots + 每 root digest、coverage gaps、isolation tier、BindingScope/BindingVerification、lease、最近 WorkspaceChangeEvent | 14 L485-L493；D5 L243；L501-L527；D12 L384 |
| 证据 | `EvidenceId`、manifest（media_type/byte_len/capture_status/sensitivity/chain_seq）、EvidenceVerdict、retention 状态、tombstone | 15 L467-L482；L596-L610；D9 L324 |
| 交付 | `Receipt` 12 字段、`ConclusionKind`、`ReceiptVerdict`、findings、base_revision、consumption、limitations | 15 L574-L586；L588-L607 |
| 事件 | 统一信封（建议）：`event_id/schema_version/work_uid/run_id/at_ms/source/payload`；payload 为 11/13/14 的事件；15 暂无事件，12 只有报告 | 11 L820-L831；13 L582-L593；14 D12 L384 |
| 版本规则 | 每个面板带 `work_uid + 自身 revision/seq`；跨面板只按 `work_uid` 关联，不按「最新」拼接；旧 fingerprint/legacy evidence 放「旧格式」区 | 13 L666；14 D12；15 D12 |

**最小交互顺序（建议）**：打开 Work → 拉 Work 头 + 预算快照 + 当前 Run → 拉事实 NeedsReview + 工作区 revision/coverage → 拉最近回执/verdict。预算/事实/工作区/证据四个面板各自显示自己的版本；任何「为什么停/为什么变/能不能信」都跳到对应模块的详情，而不是用一段模型文本解释。

## 附：本次引用的模块文件

- `/tmp/kplan/work-design/modules/11-budget-governor.md`（1108 行）
- `/tmp/kplan/work-design/modules/12-context-compiler.md`（784 行）
- `/tmp/kplan/work-design/modules/13-fact-version-graph.md`（940 行）
- `/tmp/kplan/work-design/modules/14-workspace-environment.md`（1135 行）
- `/tmp/kplan/work-design/modules/15-receipt-evidence.md`（1018 行）

**未验证项/边界**

- 五个模块的结构体/枚举都是 Rust 风格伪代码；字段名、类型、serde 表示、RPC 方法/参数/返回值均未定义，不能当 wire schema。
- 五个模块都没有 desktop/IPC/组件/布局/快捷键/通知渠道规格；本文件中的「建议」均为跨模块推断，不是原文。
- approval TTL/CAS、acceptance tri-state、handoff package、zero-model-call ReturnView 不在本组五个文件内；涉及 03/08/10/16 的内容只在交叉引用中出现，未展开，标 `unverified`。
- 11 的人工恢复熔断命令、12 的 Work 选择列表字段、13 的 NeedsReview 确认命令、14 的 CLI 命令名、15 的读取结果正式结构均未定义。
- 本文件没有使用 WebSearch/WebFetch；没有外部来源，也没有引用任何论文/标题/编号。所有行号来自上述五个文件的当前版本。
